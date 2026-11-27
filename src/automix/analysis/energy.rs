//! Frequency-band energy tracking, RMS/Peak loudness, and silence/fade detection.
//!
//! Tracks energy distribution across Low (20-250 Hz), Mid (250-4000 Hz), and High (4000+ Hz)
//! spectral bands, computes short-term dBFS loudness, and locates intro/outro boundaries.

use crate::automix::analysis::stft::StftConfig;

/// Frequency band energy distribution and loudness for a single analysis frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EnergyFrame {
    /// Time-domain Root Mean Square energy.
    pub rms: f32,
    /// Peak absolute sample value in frame.
    pub peak: f32,
    /// Short-term loudness in decibels relative to full scale (dBFS).
    pub loudness_db: f32,
    /// Low-band power (20 Hz - 250 Hz, sub-bass & bass).
    pub low_band_energy: f32,
    /// Mid-band power (250 Hz - 4000 Hz, vocals & instruments).
    pub mid_band_energy: f32,
    /// High-band power (4000 Hz - Nyquist, cymbals & treble).
    pub high_band_energy: f32,
    /// Total spectral power across all bins.
    pub total_spectral_energy: f32,
    /// Ratio of low-band energy to total energy [0.0, 1.0].
    pub bass_ratio: f32,
}

/// Boundary and silence structure identified during track energy analysis.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EnergyBoundaries {
    /// Lead-in silence duration in seconds from the start of the audio.
    pub lead_in_silence_secs: f32,
    /// Lead-out silence duration in seconds at the end of the audio.
    pub lead_out_silence_secs: f32,
    /// Timestamp (seconds) where musical content first reliably starts.
    pub content_start_secs: f32,
    /// Timestamp (seconds) where musical content finishes before trailing silence/fade.
    pub content_end_secs: f32,
    /// Detected fade-in duration in seconds (0.0 if abrupt start).
    pub fade_in_secs: f32,
    /// Detected fade-out duration in seconds (0.0 if abrupt end).
    pub fade_out_secs: f32,
}

/// Energy tracking and silence/fade analysis engine.
pub struct EnergyTracker {
    low_bin_start: usize,
    low_bin_end: usize,
    mid_bin_start: usize,
    mid_bin_end: usize,
    high_bin_start: usize,
    high_bin_end: usize,
    silence_threshold_db: f32,
}

impl EnergyTracker {
    pub fn new(config: &StftConfig) -> Self {
        let bin_res = config.bin_resolution();
        let bins = config.spectrum_bins();

        let hz_to_bin = |hz: f32| -> usize {
            ((hz / bin_res).round() as usize).min(bins.saturating_sub(1))
        };

        let low_bin_start = hz_to_bin(20.0);
        let low_bin_end = hz_to_bin(250.0).max(low_bin_start + 1);

        let mid_bin_start = low_bin_end;
        let mid_bin_end = hz_to_bin(4_000.0).max(mid_bin_start + 1);

        let high_bin_start = mid_bin_end;
        let high_bin_end = bins;

        Self {
            low_bin_start,
            low_bin_end,
            mid_bin_start,
            mid_bin_end,
            high_bin_start,
            high_bin_end,
            silence_threshold_db: -54.0, // Default silence floor: -54 dBFS
        }
    }

    pub fn silence_threshold_db(&self) -> f32 {
        self.silence_threshold_db
    }

    pub fn set_silence_threshold_db(&mut self, db: f32) {
        self.silence_threshold_db = db;
    }

    /// Compute energy metrics for a single analysis window given time-domain samples
    /// and precomputed STFT magnitude spectrum.
    ///
    /// Zero heap allocations.
    pub fn process_frame(&self, time_samples: &[f32], magnitude_spectrum: &[f32]) -> EnergyFrame {
        // 1. Time-domain RMS & Peak
        let mut sum_sq = 0.0f32;
        let mut peak = 0.0f32;
        for &s in time_samples {
            let abs_s = s.abs();
            if abs_s > peak {
                peak = abs_s;
            }
            sum_sq += s * s;
        }

        let rms = if !time_samples.is_empty() {
            (sum_sq / time_samples.len() as f32).sqrt()
        } else {
            0.0
        };

        let loudness_db = if rms > 1e-6 {
            20.0 * (rms.min(1.0)).log10()
        } else {
            -120.0
        };

        // 2. Frequency-band energy summation
        let sum_power = |start: usize, end: usize| -> f32 {
            let end = end.min(magnitude_spectrum.len());
            let start = start.min(end);
            magnitude_spectrum[start..end]
                .iter()
                .map(|&m| m * m)
                .sum()
        };

        let low = sum_power(self.low_bin_start, self.low_bin_end);
        let mid = sum_power(self.mid_bin_start, self.mid_bin_end);
        let high = sum_power(self.high_bin_start, self.high_bin_end);
        let total = low + mid + high;

        let bass_ratio = if total > 1e-9 {
            (low / total).clamp(0.0, 1.0)
        } else {
            0.0
        };

        EnergyFrame {
            rms,
            peak,
            loudness_db,
            low_band_energy: low,
            mid_band_energy: mid,
            high_band_energy: high,
            total_spectral_energy: total,
            bass_ratio,
        }
    }

    /// Analyze a sequence of energy frames to detect silence boundaries, active content boundaries,
    /// and introductory/outro fades.
    pub fn detect_boundaries(
        &self,
        frames: &[EnergyFrame],
        hop_duration_secs: f32,
    ) -> EnergyBoundaries {
        if frames.is_empty() {
            return EnergyBoundaries::default();
        }

        let total_duration = frames.len() as f32 * hop_duration_secs;
        let silence_thresh = self.silence_threshold_db;

        // 1. Lead-in silence (scan from start)
        let mut start_idx = 0;
        while start_idx < frames.len() && frames[start_idx].loudness_db < silence_thresh {
            start_idx += 1;
        }

        let lead_in_silence_secs = start_idx as f32 * hop_duration_secs;
        let content_start_secs = lead_in_silence_secs;

        // 2. Lead-out silence (scan from end)
        let mut end_idx = frames.len();
        while end_idx > start_idx && frames[end_idx - 1].loudness_db < silence_thresh {
            end_idx -= 1;
        }

        let lead_out_silence_secs = (frames.len() - end_idx) as f32 * hop_duration_secs;
        let content_end_secs = end_idx as f32 * hop_duration_secs;

        // 3. Fade-in detection: look for monotonic or near-monotonic rise over first 1-10s
        let mut fade_in_secs = 0.0f32;
        if start_idx < end_idx {
            let max_fade_frames = ((10.0 / hop_duration_secs) as usize).min(end_idx - start_idx);
            let mut rise_count = 0;
            let mut peak_in_intro = frames[start_idx].loudness_db;
            for (i, f) in frames.iter().enumerate().skip(start_idx).take(max_fade_frames) {
                if f.loudness_db > peak_in_intro {
                    peak_in_intro = f.loudness_db;
                    rise_count = i - start_idx;
                }
            }
            if peak_in_intro - frames[start_idx].loudness_db > 12.0 && rise_count > 3 {
                fade_in_secs = rise_count as f32 * hop_duration_secs;
            }
        }

        // 4. Fade-out detection: look for monotonic decline over the tail
        let mut fade_out_secs = 0.0f32;
        if end_idx > start_idx {
            let max_fade_frames = ((15.0 / hop_duration_secs) as usize).min(end_idx - start_idx);
            let fade_window_start = end_idx.saturating_sub(max_fade_frames);
            let peak_before_fade = frames[fade_window_start].loudness_db;
            let tail_loudness = frames[end_idx.saturating_sub(1)].loudness_db;

            if peak_before_fade - tail_loudness > 15.0 {
                fade_out_secs = (end_idx - fade_window_start) as f32 * hop_duration_secs;
            }
        }

        EnergyBoundaries {
            lead_in_silence_secs: lead_in_silence_secs.min(total_duration),
            lead_out_silence_secs: lead_out_silence_secs.min(total_duration),
            content_start_secs: content_start_secs.min(total_duration),
            content_end_secs: content_end_secs.min(total_duration),
            fade_in_secs,
            fade_out_secs,
        }
    }
}
