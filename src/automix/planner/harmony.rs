//! Harmonic and melodic compatibility evaluation for transition candidates (local overlap prioritized).

use crate::automix::analysis::harmony::compatibility::PairwiseCompatibilityEvaluator;
use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::EnvelopeKind;

/// Detailed local harmonic evaluation for a candidate transition overlap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LocalHarmonicEvaluation {
    pub harmonic_score: f32,
    pub bass_score: f32,
    pub dissonance_risk: f32,
    pub confidence: f32,
    pub coverage: f32,
}

/// Evaluator of harmonic and melodic consonance across proposed transition intervals.
pub struct HarmonicCompatibilityScorer;

impl HarmonicCompatibilityScorer {
    /// Evaluates harmonic compatibility, returning `(harmonic_score, bass_score, dissonance_risk)`.
    pub fn evaluate(
        timeline_a: Option<&FeatureTimeline>,
        timeline_b: Option<&FeatureTimeline>,
        window_a: (f32, f32),
        window_b: (f32, f32),
    ) -> (f32, f32, f32) {
        let ev = Self::evaluate_with_envelope(timeline_a, timeline_b, window_a, window_b, EnvelopeKind::EqualPower);
        (ev.harmonic_score, ev.bass_score, ev.dissonance_risk)
    }

    /// Gain-weighted local overlap harmonic compatibility evaluation.
    /// Prioritizes local chord progression, local chroma, and window-sliced melody over global key.
    pub fn evaluate_with_envelope(
        timeline_a: Option<&FeatureTimeline>,
        timeline_b: Option<&FeatureTimeline>,
        window_a: (f32, f32),
        window_b: (f32, f32),
        envelope: EnvelopeKind,
    ) -> LocalHarmonicEvaluation {
        match (timeline_a, timeline_b) {
            (Some(tl_a), Some(tl_b)) => {
                let res = PairwiseCompatibilityEvaluator::evaluate_with_envelope(tl_a, tl_b, window_a, window_b, envelope);
                // Local overlap harmony (85%) takes precedence over global key (15%)!
                let local_harm = res.chord_compatibility * 0.35
                    + res.local_chroma_compatibility * 0.30
                    + res.melodic_compatibility * 0.20
                    + res.global_key_compatibility * 0.15;
                // Modulate slightly by dissonance risk so strong local clash lowers score decisively
                let harmonic_score = (local_harm * (1.0 - 0.35 * res.dissonance_risk)).clamp(0.05, 1.0);
                LocalHarmonicEvaluation {
                    harmonic_score,
                    bass_score: res.bass_compatibility,
                    dissonance_risk: res.dissonance_risk,
                    confidence: res.confidence,
                    coverage: res.coverage,
                }
            }
            _ => LocalHarmonicEvaluation {
                harmonic_score: 0.55,
                bass_score: 0.60,
                dissonance_risk: 0.25,
                confidence: 0.0,
                coverage: 0.0,
            },
        }
    }
}
