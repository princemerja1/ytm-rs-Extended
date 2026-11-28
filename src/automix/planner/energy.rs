//! Energy, loudness, and dynamic continuity evaluation for transition candidates.

use crate::automix::analysis::timeline::FeatureTimeline;

/// Evaluator of energy and loudness compatibility.
pub struct EnergyCompatibilityScorer;

impl EnergyCompatibilityScorer {
    /// Evaluates energy continuity and loudness balance, returning (energy_score, loudness_score).
    pub fn evaluate(
        timeline_a: Option<&FeatureTimeline>,
        timeline_b: Option<&FeatureTimeline>,
        window_a: (f32, f32),
        window_b: (f32, f32),
    ) -> (f32, f32) {
        let (start_a, end_a) = window_a;
        let (start_b, end_b) = window_b;

        let (loudness_a, energy_a) = Self::window_energy(timeline_a, start_a, end_a);
        let (loudness_b, energy_b) = Self::window_energy(timeline_b, start_b, end_b);

        // Loudness delta: within 3 dB is ideal; > 6 dB difference incurs penalty
        let loudness_delta = (loudness_a - loudness_b).abs();
        let loudness_score = (1.0 - (loudness_delta / 12.0)).clamp(0.20, 1.0);

        // Energy continuity: smooth progression is preferred
        let energy_ratio = if energy_a > 1e-4 {
            energy_b / energy_a
        } else {
            1.0
        };
        let energy_score = (1.0 - (energy_ratio - 1.0).abs() * 0.40).clamp(0.30, 1.0);

        (energy_score, loudness_score)
    }

    fn window_energy(timeline: Option<&FeatureTimeline>, start: f32, end: f32) -> (f32, f32) {
        let Some(tl) = timeline else { return (-14.0, 0.5) };
        let frames = tl.frames_in_range(start, end);
        if frames.is_empty() {
            return (-14.0, 0.5);
        }

        let mean_loudness: f32 = frames.iter().map(|f| f.loudness_db).sum::<f32>() / frames.len() as f32;
        let mean_energy: f32 = frames.iter().map(|f| f.rms).sum::<f32>() / frames.len() as f32;

        (mean_loudness, mean_energy)
    }
}
