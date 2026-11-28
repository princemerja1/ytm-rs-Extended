//! Multi-band rhythmic evidence extraction, periodicity analysis, and tempo estimation across 50–220 BPM.

use crate::automix::analysis::tempo::BpmCandidate;
use crate::automix::analysis::timeline::FeatureTimeline;

/// Rhythmic periodicity analysis results.
#[derive(Clone, Debug, PartialEq)]
pub struct RhythmPeriodicity {
    pub primary_bpm: f32,
    pub primary_confidence: f32,
    pub primary_period_frames: f32,
    pub candidates: Vec<BpmCandidate>,
    pub stability: f32,
    pub comb_spectrum: Vec<f32>,
    pub acf: Vec<f32>,
    pub acf_peak_ratio: f32,
    pub combined_envelope: Vec<f32>,
}

/// Periodicity estimator evaluating onset evidence across multiple frequency bands.
pub struct PeriodicityEstimator {
    min_bpm: f32,
    max_bpm: f32,
    bpm_step: f32,
}

impl Default for PeriodicityEstimator {
    fn default() -> Self {
        Self {
            min_bpm: 50.0,
            max_bpm: 220.0,
            bpm_step: 0.5,
        }
    }
}

impl PeriodicityEstimator {
    pub fn new(min_bpm: f32, max_bpm: f32, bpm_step: f32) -> Self {
        Self {
            min_bpm: min_bpm.clamp(40.0, 90.0),
            max_bpm: max_bpm.clamp(140.0, 260.0),
            bpm_step: bpm_step.clamp(0.1, 2.0),
        }
    }

    /// Extract multi-band combined novelty envelope and evaluate tempo periodicity.
    pub fn analyze(
        &self,
        broadband_envelope: &[f32],
        timeline: &FeatureTimeline,
        hop_duration_secs: f32,
    ) -> RhythmPeriodicity {
        if broadband_envelope.len() < 32 || hop_duration_secs <= 0.0 {
            return RhythmPeriodicity {
                primary_bpm: 120.0,
                primary_confidence: 0.0,
                primary_period_frames: (60.0 / 120.0 / hop_duration_secs).max(1.0),
                candidates: Vec::new(),
                stability: 0.0,
                comb_spectrum: Vec::new(),
                acf: Vec::new(),
                acf_peak_ratio: 1.0,
                combined_envelope: broadband_envelope.to_vec(),
            };
        }

        let n = broadband_envelope.len();
        let frames = timeline.frames();

        // 1. Synthesize multi-band rhythmic novelty envelope:
        // Moderate bass emphasis retains balance across kicks and snares without re-injecting raw linear hi-hat flux
        let mut combined_envelope = Vec::with_capacity(n);
        for (i, &base_novelty) in broadband_envelope.iter().enumerate().take(n) {
            let bass_boost = if let Some(frame) = frames.get(i) {
                1.0 + frame.bass_ratio * 0.35
            } else {
                1.0
            };
            let combined = base_novelty * bass_boost;
            combined_envelope.push(combined);
        }

        // 2. Normalized zero-mean autocorrelation
        // Extend ACF lag horizon to 4x the slowest beat period so 2x/3x/4x comb harmonics
        // (half-bar and full-bar resonance) are actually evaluated across the full 50-220 BPM range.
        let mean_env: f32 = combined_envelope.iter().sum::<f32>() / n as f32;
        let max_lag = ((60.0 / self.min_bpm / hop_duration_secs).ceil() as usize).min(n / 2);
        let acf_max_lag = (max_lag * 4).min(n / 2);
        let min_lag = ((60.0 / self.max_bpm / hop_duration_secs).floor() as usize).max(2);

        let mut acf = Vec::with_capacity(acf_max_lag + 1);
        for lag in 0..=acf_max_lag {
            let mut sum = 0.0f32;
            let count = n - lag;
            for i in 0..count {
                sum += (combined_envelope[i] - mean_env) * (combined_envelope[i + lag] - mean_env);
            }
            acf.push(sum / count as f32);
        }

        let r0 = acf.first().copied().unwrap_or(1.0).max(1e-6);

        // 3. Comb filterbank resonance evaluation with octave disambiguation
        let mut candidates = Vec::new();
        let mut comb_spectrum = Vec::new();
        let mut curr_bpm = self.min_bpm;

        // Comb harmonic weights: fundamental, 2x half-bar, 3x, 4x full-bar resonance, and 0.5x subharmonic
        let harmonics = [1.0f32, 2.0, 3.0, 4.0, 0.5];
        let weights = [1.0f32, 0.55, 0.20, 0.35, 0.30];

        let mut max_comb_val = 0.0f32;
        let mut sum_comb_val = 0.0f32;
        let mut count_comb_val = 0usize;

        while curr_bpm <= self.max_bpm {
            let period_secs = 60.0 / curr_bpm;
            let lag_f = period_secs / hop_duration_secs;

            let mut comb_energy = 0.0f32;
            let mut comb_w_sum = 0.0f32;

            for (&h, &w) in harmonics.iter().zip(weights.iter()) {
                let lag_val = lag_f * h;
                let idx0 = lag_val.floor() as usize;
                let idx1 = idx0 + 1;
                if idx0 >= 2 && idx1 < acf.len() {
                    let frac = lag_val - idx0 as f32;
                    let interp = acf[idx0] * (1.0 - frac) + acf[idx1] * frac;
                    let val = (interp / r0).max(0.0);
                    comb_energy += val * w;
                    comb_w_sum += w;
                }
            }

            let raw_score = if comb_w_sum > 0.0 {
                comb_energy / comb_w_sum
            } else {
                0.0
            };

            // Flat-top super-Gaussian musical tactus prior centered around 120 BPM:
            // Keeps the core musical tempo plateau (85-160 BPM, including 90-95 BPM hip-hop) nearly flat
            // while strongly suppressing half-time (55-68 BPM) and extreme double-time octave collapses.
            let log_ratio = (curr_bpm / 120.0).log2();
            let octave_prior = (-0.5 * (log_ratio / 0.52).powi(4)).exp();
            let score = raw_score * (0.25 + 0.75 * octave_prior);

            max_comb_val = max_comb_val.max(score);
            sum_comb_val += score;
            count_comb_val += 1;

            comb_spectrum.push(score);

            candidates.push(BpmCandidate {
                bpm: curr_bpm,
                confidence: score,
                period_secs,
            });

            curr_bpm += self.bpm_step;
        }

        // Peak picking on comb spectrum
        candidates.sort_by(|a, b| b.confidence.partial_cmp(&a.confidence).unwrap_or(std::cmp::Ordering::Equal));

        // Evaluate peak normalized ACF in tempo lag range
        let mut lag_peak = 0.0f32;
        for &val in acf.iter().skip(min_lag).take(max_lag.saturating_sub(min_lag)) {
            lag_peak = lag_peak.max(val);
        }
        let norm_acf_peak = (lag_peak / r0).max(0.0);

        let mean_comb = if count_comb_val > 0 { sum_comb_val / count_comb_val as f32 } else { 0.0 };
        let stability = if mean_comb > 1e-6 {
            ((max_comb_val - mean_comb) / max_comb_val.max(1e-6)).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let primary_cand = candidates.first().copied().unwrap_or(BpmCandidate {
            bpm: 120.0,
            confidence: 0.0,
            period_secs: 0.5,
        });

        let primary_period_frames = (primary_cand.period_secs / hop_duration_secs).max(1.0);

        RhythmPeriodicity {
            primary_bpm: primary_cand.bpm,
            primary_confidence: primary_cand.confidence.clamp(0.0, 1.0),
            primary_period_frames,
            candidates,
            stability,
            comb_spectrum,
            acf,
            acf_peak_ratio: norm_acf_peak,
            combined_envelope,
        }
    }
}
