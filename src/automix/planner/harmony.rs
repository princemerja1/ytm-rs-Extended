//! Harmonic and melodic compatibility evaluation for transition candidates.

use crate::automix::analysis::harmony::compatibility::PairwiseCompatibilityEvaluator;
use crate::automix::analysis::timeline::FeatureTimeline;

/// Evaluator of harmonic and melodic consonance across proposed transition intervals.
pub struct HarmonicCompatibilityScorer;

impl HarmonicCompatibilityScorer {
    /// Evaluates harmonic compatibility, returning (harmonic_score, bass_score, dissonance_risk).
    pub fn evaluate(
        timeline_a: Option<&FeatureTimeline>,
        timeline_b: Option<&FeatureTimeline>,
        window_a: (f32, f32),
        window_b: (f32, f32),
    ) -> (f32, f32, f32) {
        match (timeline_a, timeline_b) {
            (Some(tl_a), Some(tl_b)) => {
                let res = PairwiseCompatibilityEvaluator::evaluate(tl_a, tl_b, window_a, window_b);
                (
                    res.chord_compatibility * 0.40
                        + res.global_key_compatibility * 0.40
                        + res.melodic_compatibility * 0.20,
                    res.bass_compatibility,
                    res.dissonance_risk,
                )
            }
            _ => (0.60, 0.60, 0.20), // Neutral fallback score when evidence unavailable
        }
    }
}
