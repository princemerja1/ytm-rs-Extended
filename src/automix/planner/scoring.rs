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
        // Handle GaplessHandoff separately: instantaneous cut provides zero blending/alignment utility
        if style == TransitionStyle::GaplessHandoff {
            let confidence = (context.overall_evidence_coverage() * 0.50 + 0.50).clamp(0.0, 1.0);
            let naturalness_score = 0.45;
            let raw_score = 0.46;
            let overall = raw_score * (0.70 + 0.30 * confidence);

            return TransitionScoreDecomposition {
                rhythm_score: 0.40,
                phrase_score: 0.40,
                vocal_score: 0.50,
                harmonic_score: 0.50,
                bass_score: 0.50,
                energy_score: 0.50,
                loudness_score: 0.50,
                naturalness_score,
                confidence,
                feasibility_score: 1.00,
                overall_score: overall.clamp(0.0, 1.0),
            };
        }

        // 1. Rhythm score (for actual overlapping blends)
        let rhythm_score = if context.has_rhythm_evidence() {
            if alignment.cumulative_drift_beats <= 0.10 {
                1.00 - (alignment.beat_phase_error_secs * 2.0).clamp(0.0, 0.35)
            } else if alignment.cumulative_drift_beats <= 0.25 {
                0.80 - (alignment.beat_phase_error_secs * 2.0).clamp(0.0, 0.30)
            } else if alignment.cumulative_drift_beats <= 0.50 {
                0.60 - (alignment.cumulative_drift_beats - 0.25) * 0.60
            } else {
                // High phase drift at native speeds without tempo stretch
                (0.45 - (alignment.cumulative_drift_beats - 0.50) * 0.40).max(0.10)
            }
        } else {
            0.50 // Neutral when rhythm evidence not yet available
        };

        // 2. Phrase alignment score
        let phrase_score = if alignment.downbeat_error_secs < 0.05 {
            1.00
        } else if alignment.downbeat_error_secs < 0.20 {
            0.85
        } else {
            0.60
        };

        // 3. Musical naturalness heuristic (Transition Utility & Flow)
        let naturalness_score = match (style, regime) {
            (TransitionStyle::DownbeatAlignedBlend | TransitionStyle::PhraseAlignedBlend, VocalRegime::InstrumentalToInstrumental) => 0.98,
            (TransitionStyle::DownbeatAlignedBlend | TransitionStyle::PhraseAlignedBlend, _) => 0.92,
            (TransitionStyle::VocalAwareHandoff | TransitionStyle::InstrumentalBedBlend, _) => 0.94,
            (TransitionStyle::BeatAlignedBlend, _) => 0.90,
            (TransitionStyle::EnergyAlignedFade, _) => 0.88,
            (TransitionStyle::ShortSmoothFade, _) => 0.82,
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

        // 6. Context-adaptive normalized weighting (strictly sum to 1.00)
        let (w_rhythm, w_phrase, w_vocal, w_harm, w_bass, w_energy, w_loudness, w_nat) =
            if context.has_rhythm_evidence() {
                (0.24, 0.18, 0.18, 0.15, 0.10, 0.05, 0.05, 0.05)
            } else {
                (0.04, 0.14, 0.28, 0.20, 0.10, 0.10, 0.08, 0.06)
            };

        let raw_score = w_rhythm * rhythm_score
            + w_phrase * phrase_score
            + w_vocal * vocal_score
            + w_harm * harmonic_score
            + w_bass * bass_score
            + w_energy * energy_score
            + w_loudness * loudness_score
            + w_nat * naturalness_score;

        let overall = raw_score * (0.70 + 0.30 * confidence);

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
