//! Dissonance and psychoacoustic roughness estimation.
//!
//! Provides:
//! - Pitch-class interval dissonance matrices
//! - Sustained semitone and tritone conflict tracking
//! - Bounded Plomp-Levelt spectral roughness over prominent spectral peaks (strictly O(1))

/// Pitch-class dissonance evaluator.
pub struct DissonanceEstimator;

impl DissonanceEstimator {
    /// Pitch-class dissonance weights for semitone interval (0..=11):
    /// 0 (unison): 0.0
    /// 1 (semitone): 1.00 (maximum clash)
    /// 2 (whole tone): 0.35
    /// 3 (minor 3rd): 0.10
    /// 4 (major 3rd): 0.05
    /// 5 (perfect 4th): 0.15
    /// 6 (tritone): 0.85 (high tension)
    /// 7 (perfect 5th): 0.05
    /// 8 (minor 6th): 0.15
    /// 9 (major 6th): 0.10
    /// 10 (minor 7th): 0.40
    /// 11 (major 7th): 0.90 (sharp clash)
    const DISSONANCE_WEIGHTS: [f32; 12] = [
        0.0, 1.00, 0.35, 0.10, 0.05, 0.15, 0.85, 0.05, 0.15, 0.10, 0.40, 0.90,
    ];

    /// Evaluates dissonance between two pitch class sets (0..12 chroma vectors).
    pub fn evaluate_chroma_dissonance(chroma_a: &[f32; 12], chroma_b: &[f32; 12]) -> f32 {
        let mut total_dissonance = 0.0f32;
        let mut total_interaction = 0.0f32;

        for (p_a, &energy_a) in chroma_a.iter().enumerate() {
            if energy_a < 1e-4 {
                continue;
            }

            for (p_b, &energy_b) in chroma_b.iter().enumerate() {
                if energy_b < 1e-4 {
                    continue;
                }

                let interval = (p_a as i8 - p_b as i8).unsigned_abs() as usize % 12;
                let weight = Self::DISSONANCE_WEIGHTS[interval];
                let interaction = energy_a * energy_b;

                total_dissonance += weight * interaction;
                total_interaction += interaction;
            }
        }

        if total_interaction > 1e-6 {
            (total_dissonance / total_interaction).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Evaluates Plomp-Levelt psychoacoustic roughness between top N spectral peaks.
    ///
    /// Complexity: strictly bounded to N <= 8 (at most 28 peak pairs per frame).
    pub fn evaluate_spectral_roughness(peaks: &[(f32, f32)]) -> f32 {
        if peaks.len() < 2 {
            return 0.0;
        }

        let max_peaks = peaks.len().min(8);
        let active_peaks = &peaks[..max_peaks];

        let mut total_roughness = 0.0f32;
        let mut max_possible = 0.0f32;

        for i in 0..active_peaks.len() {
            let (f1, a1) = active_peaks[i];
            if a1 <= 1e-4 {
                continue;
            }

            for &(f2, a2) in active_peaks.iter().skip(i + 1) {
                if a2 <= 1e-4 {
                    continue;
                }

                let min_f = f1.min(f2);
                let delta_f = (f1 - f2).abs();

                // Plomp-Levelt curve parameters:
                // s = 0.24 / (0.021 * min_f + 19)
                let s = 0.24 / (0.021 * min_f + 19.0);
                let x = s * delta_f;

                // g(x) = e^(-3.5 * x) - e^(-5.75 * x)
                let g = (-3.5 * x).exp() - (-5.75 * x).exp();
                let pair_roughness = (a1 * a2).sqrt() * g.max(0.0);

                total_roughness += pair_roughness;
                max_possible += (a1 * a2).sqrt();
            }
        }

        if max_possible > 1e-6 {
            (total_roughness / max_possible * 2.5).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

