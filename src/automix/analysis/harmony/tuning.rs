//! Automatic tuning-offset estimation relative to standard concert pitch A4 = 440.0 Hz.
//!
//! Computes sub-bin parabolic peak deviations across harmonic spectral frames,
//! aggregating circular pitch-class statistics to determine detuning in cents [-50.0, +50.0].

use std::f32::consts::PI;

/// Result of automatic tuning offset estimation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TuningEstimate {
    /// Estimated deviation from 440 Hz in cents [-50.0, +50.0].
    /// Positive = sharp, negative = flat.
    pub offset_cents: f32,
    /// Statistical confidence in [0.0, 1.0].
    pub confidence: f32,
    /// Number of supporting harmonic observations.
    pub observations: usize,
    /// Circular variance / temporal stability measure in [0.0, 1.0] (1.0 = highly stable).
    pub stability: f32,
    /// Whether tuning evidence is considered valid and available.
    pub is_valid: bool,
}

impl Default for TuningEstimate {
    fn default() -> Self {
        Self {
            offset_cents: 0.0,
            confidence: 0.0,
            observations: 0,
            stability: 0.0,
            is_valid: false,
        }
    }
}

/// Tuning estimator utilizing circular statistics on spectral peaks.
pub struct TuningEstimator {
    min_freq_hz: f32,
    max_freq_hz: f32,
}

impl Default for TuningEstimator {
    fn default() -> Self {
        Self::new(100.0, 2000.0)
    }
}

impl TuningEstimator {
    pub fn new(min_freq_hz: f32, max_freq_hz: f32) -> Self {
        Self {
            min_freq_hz,
            max_freq_hz,
        }
    }

    /// Converts frequency in Hz to fractional MIDI note number.
    #[inline]
    pub fn hz_to_midi(freq_hz: f32) -> f32 {
        if freq_hz <= 0.0 {
            0.0
        } else {
            69.0 + 12.0 * (freq_hz / 440.0).log2()
        }
    }

    /// Converts fractional MIDI note to deviation in cents from nearest equal-tempered semitone [-50.0, +50.0].
    #[inline]
    pub fn midi_to_cents_deviation(midi: f32) -> f32 {
        let nearest = midi.round();
        (midi - nearest) * 100.0
    }

    /// Estimates tuning offset from extracted spectral peak frequencies across frames.
    ///
    /// `peaks_per_frame`: slice of vectors containing (frequency_hz, magnitude) for each frame.
    /// `harmonicity_weights`: per-frame weighting (e.g. harmonicity or tonal confidence).
    pub fn estimate(
        &self,
        peaks_per_frame: &[Vec<(f32, f32)>],
        harmonicity_weights: &[f32],
    ) -> TuningEstimate {
        let mut sum_cos = 0.0f32;
        let mut sum_sin = 0.0f32;
        let mut total_weight = 0.0f32;
        let mut valid_observations = 0usize;

        for (frame_idx, peaks) in peaks_per_frame.iter().enumerate() {
            let h_weight = harmonicity_weights
                .get(frame_idx)
                .copied()
                .unwrap_or(1.0)
                .clamp(0.0, 1.0);

            // Skip unvoiced / noisy frames with very low harmonicity
            if h_weight < 0.20 {
                continue;
            }

            for &(freq, mag) in peaks {
                if freq < self.min_freq_hz || freq > self.max_freq_hz || mag <= 1e-4 {
                    continue;
                }

                let midi = Self::hz_to_midi(freq);
                let cents_dev = Self::midi_to_cents_deviation(midi); // [-50, +50]

                // Map [-50, +50] cents to circular angle [-pi, +pi]
                let angle = (cents_dev / 50.0) * PI;

                // Weight by peak magnitude and frame harmonicity
                let w = mag * h_weight;
                sum_cos += w * angle.cos();
                sum_sin += w * angle.sin();
                total_weight += w;
                valid_observations += 1;
            }
        }

        if total_weight < 1e-5 || valid_observations < 5 {
            return TuningEstimate::default();
        }

        let mean_cos = sum_cos / total_weight;
        let mean_sin = sum_sin / total_weight;

        // Circular mean resultant length R in [0.0, 1.0]
        let r = (mean_cos * mean_cos + mean_sin * mean_sin).sqrt().min(1.0);
        let mean_angle = mean_sin.atan2(mean_cos);

        let mean_cents = (mean_angle / PI) * 50.0;
        let stability = r;
        let confidence = (r * (valid_observations as f32 / 50.0).min(1.0)).clamp(0.0, 1.0);

        TuningEstimate {
            offset_cents: mean_cents.clamp(-50.0, 50.0),
            confidence,
            observations: valid_observations,
            stability,
            is_valid: confidence >= 0.25 && valid_observations >= 8,
        }
    }
}
