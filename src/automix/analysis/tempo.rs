//! Preliminary tempo estimation using onset envelope autocorrelation and comb filterbanks.
//!
//! Evaluates candidate tempi between 60.0 and 200.0 BPM, performs octave disambiguation,
//! and computes tempo confidence and consistency scores.

/// Ranked tempo candidate from preliminary rhythmic analysis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BpmCandidate {
    /// Estimated tempo in Beats Per Minute.
    pub bpm: f32,
    /// Estimation confidence score [0.0, 1.0].
    pub confidence: f32,
    /// Period in seconds corresponding to this tempo (`60.0 / bpm`).
    pub period_secs: f32,
}

/// Overall tempo estimation outcome containing primary candidate, alternative octave, and stability.
#[derive(Clone, Debug, PartialEq)]
pub struct TempoEstimation {
    /// Primary estimated BPM candidate.
    pub primary: BpmCandidate,
    /// Secondary candidate (e.g. octave alternative or second distinct peak).
    pub secondary: Option<BpmCandidate>,
    /// Rhythmic stability score [0.0, 1.0] indicating periodicity sharpness across windows.
    pub stability: f32,
    /// Top candidate list sorted by confidence descending.
    pub candidates: Vec<BpmCandidate>,
}

/// Tempo estimator operating on onset strength envelopes.
pub struct TempoEstimator {
    min_bpm: f32,
    max_bpm: f32,
    bpm_step: f32,
}

impl Default for TempoEstimator {
    fn default() -> Self {
        Self {
            min_bpm: 60.0,
            max_bpm: 200.0,
            bpm_step: 0.5,
        }
    }
}

impl TempoEstimator {
    pub fn new(min_bpm: f32, max_bpm: f32, bpm_step: f32) -> Self {
        Self {
            min_bpm: min_bpm.clamp(40.0, 100.0),
            max_bpm: max_bpm.clamp(140.0, 260.0),
            bpm_step: bpm_step.clamp(0.1, 2.0),
        }
    }

    /// Estimate tempo from an onset novelty envelope and known hop duration.
    pub fn estimate(&self, envelope: &[f32], hop_duration_secs: f32) -> TempoEstimation {
        if envelope.len() < 32 || hop_duration_secs <= 0.0 {
            return TempoEstimation {
                primary: BpmCandidate {
                    bpm: 120.0,
                    confidence: 0.0,
                    period_secs: 0.5,
                },
                secondary: None,
                stability: 0.0,
                candidates: Vec::new(),
            };
        }

        // 1. Compute zero-mean normalized autocorrelation
        let n = envelope.len();
        let mean: f32 = envelope.iter().sum::<f32>() / n as f32;
        let mut acf = Vec::with_capacity(n / 2);

        let max_lag = ((60.0 / self.min_bpm / hop_duration_secs).ceil() as usize).min(n / 2);
        let min_lag = ((60.0 / self.max_bpm / hop_duration_secs).floor() as usize).max(2);

        for lag in 0..=max_lag {
            let mut sum = 0.0f32;
            let count = n - lag;
            for i in 0..count {
                sum += (envelope[i] - mean) * (envelope[i + lag] - mean);
            }
            acf.push(sum / count as f32);
        }

        let r0 = acf.first().copied().unwrap_or(1.0).max(1e-6);

        // 2. Evaluate comb filterbank resonance over BPM range
        let mut candidates = Vec::new();
        let mut curr_bpm = self.min_bpm;

        while curr_bpm <= self.max_bpm {
            let period_secs = 60.0 / curr_bpm;
            let lag_f = period_secs / hop_duration_secs;

            // Multi-harmonic comb energy: lag, 2*lag, 3*lag
            let mut comb_energy = 0.0f32;
            let mut comb_weights = 0.0f32;
            let harmonics = [1.0f32, 2.0, 0.5];
            let harmonic_weights = [1.0f32, 0.5, 0.35];

            for (&h, &w) in harmonics.iter().zip(harmonic_weights.iter()) {
                let h_lag = (lag_f * h).round() as usize;
                if h_lag >= min_lag && h_lag < acf.len() {
                    let val = (acf[h_lag] / r0).max(0.0);
                    comb_energy += val * w;
                    comb_weights += w;
                }
            }

            let score = if comb_weights > 0.0 {
                comb_energy / comb_weights
            } else {
                0.0
            };

            // Octave prior: popular electronic and dance music centers around 120-135 BPM
            // Mild Gaussian prior to break ties between 65 and 130 BPM
            let prior_center = 125.0f32;
            let prior_sigma = 35.0f32;
            let gaussian_prior = (-0.5 * ((curr_bpm - prior_center) / prior_sigma).powi(2)).exp();
            let final_score = score * (0.8 + 0.2 * gaussian_prior);

            candidates.push(BpmCandidate {
                bpm: curr_bpm,
                confidence: final_score,
                period_secs,
            });

            curr_bpm += self.bpm_step;
        }

        // 3. Find top peaks and normalize confidence
        candidates.sort_by(|a, b| b.confidence.partial_cmp(&a.confidence).unwrap_or(std::cmp::Ordering::Equal));

        let max_conf = candidates.first().map_or(0.0, |c| c.confidence);
        if max_conf > 1e-6 {
            let inv_max = 1.0 / max_conf;
            for c in candidates.iter_mut() {
                c.confidence *= inv_max;
            }
        }

        let primary = candidates.first().copied().unwrap_or(BpmCandidate {
            bpm: 120.0,
            confidence: 0.0,
            period_secs: 0.5,
        });

        // Find secondary candidate that is not a trivial neighboring BPM bin
        let secondary = candidates.iter().find(|c| {
            let diff = (c.bpm - primary.bpm).abs();
            let ratio = c.bpm / primary.bpm;
            diff > 4.0 && !(0.95..=1.05).contains(&ratio)
        }).copied();

        // 4. Calculate tempo stability across halves
        let stability = if envelope.len() >= 64 {
            let mid = envelope.len() / 2;
            let left_est = self.estimate_simple(&envelope[..mid], hop_duration_secs);
            let right_est = self.estimate_simple(&envelope[mid..], hop_duration_secs);
            let diff = (left_est - right_est).abs();
            if diff < 1.5 {
                1.0
            } else if diff < 4.0 {
                0.8
            } else if (diff - primary.bpm * 0.5).abs() < 1.5 {
                // Octave-stable
                0.7
            } else {
                (1.0 - (diff / 20.0)).clamp(0.1, 0.6)
            }
        } else {
            0.5
        };

        // Retain top 5 candidates
        candidates.truncate(5);

        TempoEstimation {
            primary,
            secondary,
            stability,
            candidates,
        }
    }

    /// Fast single-pass tempo helper for window splitting without recursion.
    fn estimate_simple(&self, envelope: &[f32], hop_duration_secs: f32) -> f32 {
        let n = envelope.len();
        if n < 16 {
            return 120.0;
        }
        let mean: f32 = envelope.iter().sum::<f32>() / n as f32;
        let mut best_bpm = 120.0f32;
        let mut best_val = -1.0f32;

        let max_lag = ((60.0 / self.min_bpm / hop_duration_secs).ceil() as usize).min(n / 2);
        let min_lag = ((60.0 / self.max_bpm / hop_duration_secs).floor() as usize).max(2);

        let mut curr_bpm = self.min_bpm;
        while curr_bpm <= self.max_bpm {
            let period_secs = 60.0 / curr_bpm;
            let lag = (period_secs / hop_duration_secs).round() as usize;
            if lag >= min_lag && lag <= max_lag {
                let mut sum = 0.0f32;
                let count = n - lag;
                for i in 0..count {
                    sum += (envelope[i] - mean) * (envelope[i + lag] - mean);
                }
                let val = sum / count as f32;
                if val > best_val {
                    best_val = val;
                    best_bpm = curr_bpm;
                }
            }
            curr_bpm += 1.0;
        }
        best_bpm
    }
}
