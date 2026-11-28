//! Dominant pitch estimation and vibrato detection.

/// Pitch and vibrato detector for vocal analysis.
pub struct PitchTracker {
    sample_rate: u32,
}

impl PitchTracker {
    pub fn new(sample_rate: u32) -> Self {
        Self { sample_rate }
    }

    /// Convert optimal lag to frequency in Hz.
    pub fn lag_to_hz(&self, lag: usize) -> f32 {
        if lag > 0 {
            self.sample_rate as f32 / lag as f32
        } else {
            0.0
        }
    }

    /// Detect human vocal vibrato (4.0 Hz - 7.5 Hz periodic pitch modulation).
    ///
    /// Evaluates pitch contour buffer of recent frames.
    /// Returns (has_vibrato, vibrato_rate_hz, vibrato_depth_semitones).
    #[allow(clippy::needless_range_loop)]
    pub fn detect_vibrato(
        pitch_history: &[f32],
        hop_duration_secs: f32,
    ) -> (bool, f32, f32) {
        if pitch_history.len() < 16 || hop_duration_secs <= 0.0 {
            return (false, 0.0, 0.0);
        }

        // Filter out unvoiced / zero-pitch frames
        let voiced_pitches: Vec<f32> = pitch_history.iter().copied().filter(|&p| (80.0..=800.0).contains(&p)).collect();
        if voiced_pitches.len() < pitch_history.len() * 3 / 4 {
            return (false, 0.0, 0.0);
        }

        // Compute mean pitch in semitones
        let semitones: Vec<f32> = voiced_pitches.iter().map(|&hz| 12.0 * (hz / 440.0).log2()).collect();
        let mean_semi = semitones.iter().sum::<f32>() / semitones.len() as f32;

        // Detrended semitone deviation
        let detrended: Vec<f32> = semitones.iter().map(|&s| s - mean_semi).collect();

        // Autocorrelation of detrended semitones
        let n = detrended.len();
        let mut acf = Vec::with_capacity(n / 2);
        for lag in 0..n / 2 {
            let mut sum = 0.0f32;
            let count = n - lag;
            for i in 0..count {
                sum += detrended[i] * detrended[i + lag];
            }
            acf.push(sum / count as f32);
        }

        let r0 = acf.first().copied().unwrap_or(1.0).max(1e-6);

        // Search for vibrato periodicity between 4.0 Hz and 7.5 Hz
        let min_vib_lag = ((1.0 / 7.5) / hop_duration_secs).floor() as usize;
        let max_vib_lag = ((1.0 / 4.0) / hop_duration_secs).ceil() as usize;

        let mut best_vib_lag = 0usize;
        let mut best_norm_acf = 0.0f32;

        for lag in min_vib_lag..=max_vib_lag.min(acf.len().saturating_sub(1)) {
            let norm = acf[lag] / r0;
            if norm > best_norm_acf {
                best_norm_acf = norm;
                best_vib_lag = lag;
            }
        }

        if best_norm_acf > 0.45 && best_vib_lag > 0 {
            let vib_rate = 1.0 / (best_vib_lag as f32 * hop_duration_secs);
            let max_dev = detrended.iter().map(|&d| d.abs()).fold(0.0f32, f32::max);
            let vib_depth = max_dev * 2.0; // Peak-to-peak depth

            if (0.25..=2.0).contains(&vib_depth) {
                return (true, vib_rate, vib_depth);
            }
        }

        (false, 0.0, 0.0)
    }
}
