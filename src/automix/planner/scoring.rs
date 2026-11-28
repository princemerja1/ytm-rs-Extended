//! Multi-objective scoring model for transition candidates.

use crate::automix::planner::context::TransitionContext;
use crate::automix::planner::styles::TransitionStyle;
use crate::automix::planner::types::{AlignmentMetrics, TransitionScoreDecomposition, VocalRegime};

/// Multi-objective transition scorer.
pub struct TransitionScorer;

impl TransitionScorer {
    /// Computes multi-objective score decomposition and composite score.
    #[allow(clippy::too_many_arguments)]
    pub fn score(
        style: TransitionStyle,
        regime: VocalRegime,
        alignment: &AlignmentMetrics,
        vocal_score: f32,
        harmonic_score: f32,
        bass_score: f32,
        energy_score: f32,
        loudness_score: f32,
        context: &TransitionContext,
    ) -> TransitionScoreDecomposition {
        // 1. Rhythm score
        let rhythm_score = if alignment.cumulative_drift_beats <= 0.10 {
            1.00 - (alignment.beat_phase_error_secs * 2.0).clamp(0.0, 0.40)
        } else if alignment.cumulative_drift_beats <= 0.25 {
            0.75 - (alignment.beat_phase_error_secs * 2.0).clamp(0.0, 0.30)
        } else {
            // High phase drift at native speeds without tempo stretch
            (0.50 - (alignment.cumulative_drift_beats - 0.25) * 0.50).max(0.10)
        };

        // 2. Phrase alignment score
        let phrase_score = if alignment.downbeat_error_secs < 0.05 {
            1.00
        } else if alignment.downbeat_error_secs < 0.20 {
            0.80
        } else {
            0.55
        };

        // 3. Musical naturalness heuristic
        let naturalness_score = match (style, regime) {
            (TransitionStyle::DownbeatAlignedBlend | TransitionStyle::PhraseAlignedBlend, VocalRegime::InstrumentalToInstrumental) => 0.98,
            (TransitionStyle::DownbeatAlignedBlend | TransitionStyle::PhraseAlignedBlend, _) => 0.92,
            (TransitionStyle::VocalAwareHandoff | TransitionStyle::InstrumentalBedBlend, _) => 0.94,
            (TransitionStyle::BeatAlignedBlend, _) => 0.88,
            (TransitionStyle::EnergyAlignedFade, _) => 0.85,
            (TransitionStyle::ShortSmoothFade, _) => 0.80,
            (TransitionStyle::GaplessHandoff, _) => 0.75,
            _ => 0.60,
        };

        // 4. Evidence confidence
        let confidence = (context.overall_evidence_coverage() * 0.50 + 0.50).clamp(0.0, 1.0);

        // 5. Execution feasibility
        let feasibility_score = if style.is_currently_executable() {
            1.00
        } else {
            0.00
        };

        // 6. Context-adaptive weighting
        let (w_rhythm, w_phrase, w_vocal, w_harm, w_energy) = if context.has_rhythm_evidence() {
            (0.25, 0.20, 0.25, 0.15, 0.15)
        } else {
            (0.05, 0.15, 0.35, 0.20, 0.25)
        };

        let overall = (w_rhythm * rhythm_score
            + w_phrase * phrase_score
            + w_vocal * vocal_score
            + w_harm * (harmonic_score * 0.60 + bass_score * 0.40)
            + w_energy * (energy_score * 0.60 + loudness_score * 0.40))
            * (0.80 + 0.20 * naturalness_score)
            * (0.60 + 0.40 * confidence);

        TransitionScoreDecomposition {
            rhythm_score,
            phrase_score,
            vocal_score,
            harmonic_score,
            bass_score,
            energy_score,
            loudness_score,
            naturalness_score,
            confidence,
            feasibility_score,
            overall_score: overall.clamp(0.0, 1.0),
        }
    }
}
