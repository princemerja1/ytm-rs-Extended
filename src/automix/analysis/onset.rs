//! Onset Detection Function (ODF) and transient characterization.
//!
//! Combines normalized half-wave rectified spectral flux and High Frequency Content (HFC)
//! with adaptive moving-window thresholding and a refractory period for robust transient picking.

use crate::automix::analysis::stft::SpectralFeatures;

/// Detected musical transient or rhythmic onset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transient {
    /// Timestamp in seconds from audio stream start.
    pub timestamp_secs: f32,
    /// Frame index corresponding to the onset.
    pub frame_index: usize,
    /// Normalized onset strength above adaptive threshold [0.0, 1.0].
    pub strength: f32,
    /// Transient rise sharpness (energy growth rate leading to peak).
    pub sharpness: f32,
}

/// Configuration for the onset detector and peak picker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OnsetDetectorConfig {
    /// Moving average window size in frames for adaptive thresholding.
    pub threshold_window: usize,
    /// Threshold multiplier above moving average baseline.
    pub threshold_multiplier: f32,
    /// Minimum absolute strength required to qualify as an onset.
    pub min_threshold: f32,
    /// Refractory period in seconds (minimum time between adjacent onsets).
    pub refractory_secs: f32,
    /// Weight given to spectral flux vs HFC [0.0 = pure HFC, 1.0 = pure flux].
    pub flux_weight: f32,
}

impl Default for OnsetDetectorConfig {
    fn default() -> Self {
        Self {
            threshold_window: 11,
            threshold_multiplier: 1.4,
            min_threshold: 0.05,
            refractory_secs: 0.065, // ~65 ms refractory period (~920 BPM max burst)
            flux_weight: 0.7,
        }
    }
}

/// Onset detection engine maintaining rolling detection functions.
pub struct OnsetDetector {
    config: OnsetDetectorConfig,
    hop_duration_secs: f32,
    time_offset_secs: f32,
    envelope: Vec<f32>,
    transients: Vec<Transient>,
    prev_hfc: f32,
}

impl OnsetDetector {
    pub fn new(config: OnsetDetectorConfig, hop_duration_secs: f32) -> Self {
        Self {
            config,
            hop_duration_secs,
            time_offset_secs: 0.0,
            envelope: Vec::with_capacity(2048),
            transients: Vec::with_capacity(256),
            prev_hfc: 0.0,
        }
    }

    pub fn set_time_offset(&mut self, offset_secs: f32) {
        self.time_offset_secs = offset_secs.max(0.0);
    }

    pub fn envelope(&self) -> &[f32] {
        &self.envelope
    }

    pub fn transients(&self) -> &[Transient] {
        &self.transients
    }

    pub fn reset(&mut self) {
        self.envelope.clear();
        self.transients.clear();
        self.prev_hfc = 0.0;
    }

    /// Feed a frame's spectral features into the onset novelty function.
    /// Returns the combined instantaneous onset novelty value.
    pub fn feed_frame(&mut self, features: &SpectralFeatures) -> f32 {
        // Half-wave rectified derivative of normalized HFC
        let hfc_diff = if features.high_frequency_content > self.prev_hfc {
            features.high_frequency_content - self.prev_hfc
        } else {
            0.0
        };
        self.prev_hfc = features.high_frequency_content;

        // Multi-band log-compressed flux prevents hi-hats/sibilants from drowning kicks & snares.
        // Normalize contributions by approximate band bin count (~10 low bins vs ~105 mid bins vs
        // ~513 full-spectrum bins) so kick fundamentals and snares outweigh 16th-note hi-hat noise.
        let novelty = if features.log_spectral_flux > 0.0 || features.low_band_flux > 0.0 || features.mid_band_flux > 0.0 {
            let low_norm = features.low_band_flux * 0.55;
            let mid_norm = features.mid_band_flux * 0.035;
            let full_norm = features.log_spectral_flux * 0.005;
            let hfc_norm = (1.0 + hfc_diff).ln() * 0.08;
            low_norm + mid_norm + full_norm + hfc_norm
        } else {
            // Backwards-compatible fallback for synthetic SpectralFeatures populating only spectral_flux/HFC
            let w_flux = self.config.flux_weight;
            let w_hfc = 1.0 - w_flux;
            w_flux * features.spectral_flux + w_hfc * (1.0 + hfc_diff).ln()
        };

        self.envelope.push(novelty);
        novelty
    }

    /// Finalize peak-picking across the accumulated envelope and extract transients.
    pub fn detect_peaks(&mut self) -> &[Transient] {
        self.transients.clear();
        let env = &self.envelope;
        let n = env.len();
        if n < 3 {
            return &self.transients;
        }

        let w = self.config.threshold_window / 2;
        let mult = self.config.threshold_multiplier;
        let min_t = self.config.min_threshold;
        let refractory_frames = ((self.config.refractory_secs / self.hop_duration_secs).ceil() as usize).max(1);

        let mut last_peak_frame = 0usize;

        // Normalize envelope scale for consistent thresholding
        let max_val = env.iter().copied().fold(0.0f32, f32::max);
        let scale = if max_val > 1e-6 { 1.0 / max_val } else { 1.0 };

        for i in 1..n - 1 {
            let val = env[i] * scale;

            // Must be a local maximum
            let prev = env[i - 1] * scale;
            let next = env[i + 1] * scale;
            if val <= prev || val < next {
                continue;
            }

            // Calculate local moving baseline
            let start = i.saturating_sub(w);
            let end = (i + w + 1).min(n);
            let local_sum: f32 = env[start..end].iter().map(|&x| x * scale).sum();
            let local_mean = local_sum / (end - start) as f32;
            let threshold = (local_mean * mult).max(min_t);

            if val > threshold {
                // Check refractory window
                if self.transients.is_empty() || i.saturating_sub(last_peak_frame) >= refractory_frames {
                    let strength = (val - threshold).clamp(0.0, 1.0);
                    let rise = val - prev;
                    let sharpness = (rise / (val + 1e-6)).clamp(0.0, 1.0);

                    self.transients.push(Transient {
                        timestamp_secs: self.time_offset_secs + i as f32 * self.hop_duration_secs,
                        frame_index: i,
                        strength,
                        sharpness,
                    });
                    last_peak_frame = i;
                }
            }
        }

        &self.transients
    }
}
