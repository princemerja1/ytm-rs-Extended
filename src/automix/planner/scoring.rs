//! Multi-objective scoring model for transition candidates.
//!
//! Separates:
//! 1. Musical compatibility (gain-weighted local harmony, bass, vocal, rhythm, energy, loudness)
//! 2. Musical utility / naturalness (derived strictly from musical fit — ZERO artificial duration bias!)
//! 3. Feature confidence (actual confidence × window coverage — missing data never inflates scores)
//! 4. Physical feasibility and playback safety

use crate::automix::planner::context::TransitionContext;
use crate::automix::planner::harmony::LocalHarmonicEvaluation;
use crate::automix::planner::styles::TransitionStyle;
use crate::automix::planner::types::{AlignmentMetrics, TransitionScoreDecomposition, VocalRegime};
use crate::automix::planner::vocals::VocalEvaluation;

/// Multi-objective transition scorer.
pub struct TransitionScorer;

impl TransitionScorer {
    /// Backwards-compatible scoring entry point.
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
        let vocal_eval = VocalEvaluation {
            regime,
            score: vocal_score,
            simultaneous_vocal_secs: if regime == VocalRegime::VocalToVocal { 2.0 } else { 0.0 },
            outgoing_cutoff_penalty: 0.0,
            incoming_entry_penalty: 0.0,
            confidence: if context.has_vocal_evidence() { 0.80 } else { 0.25 },
        };
        let harmonic_eval = LocalHarmonicEvaluation {
            harmonic_score,
            bass_score,
            dissonance_risk: (1.0 - harmonic_score).clamp(0.0, 1.0),
            confidence: if context.has_harmonic_evidence() { 0.80 } else { 0.25 },
            coverage: context.overall_evidence_coverage(),
        };
        Self::score_detailed(
            style,
            &vocal_eval,
            alignment,
            &harmonic_eval,
            energy_score,
            loudness_score,
            0.0,
            false,
            context,
        )
    }

    /// Context-aware multi-objective scoring separating compatibility, musical utility,
    /// feature confidence, content preservation, and execution feasibility.
    #[allow(clippy::too_many_arguments)]
    pub fn score_detailed(
        style: TransitionStyle,
        vocal_eval: &VocalEvaluation,
        alignment: &AlignmentMetrics,
        harmonic_eval: &LocalHarmonicEvaluation,
        energy_score: f32,
        loudness_score: f32,
        truncated_outgoing_secs: f32,
        is_cold_ending: bool,
        context: &TransitionContext,
    ) -> TransitionScoreDecomposition {
        let feasibility_score = if style.is_currently_executable() { 1.00 } else { 0.00 };

        // Evidence confidence derived from actual feature confidence & coverage (no false inflation!)
        let feature_conf = (alignment.rhythm_confidence * 0.35
            + vocal_eval.confidence * 0.35
            + harmonic_eval.confidence * 0.30)
            .clamp(0.0, 1.0);
        let confidence = (feature_conf * 0.70 + context.overall_evidence_coverage() * 0.30).clamp(0.10, 1.0);

        // Content preservation penalty: penalize arbitrarily cutting off > 12s of active outgoing music
        // solely to force a longer overlap earlier in the track.
        let truncation_penalty = if truncated_outgoing_secs > 12.0 {
            ((truncated_outgoing_secs - 12.0) * 0.015).clamp(0.0, 0.25)
        } else {
            0.0
        };

        // 1. Intentional GaplessHandoff:
        // Avoids all overlap-induced clash (vocal collision, harmonic dissonance, tempo drift),
        // so it legitimately wins when tracks are incompatible, cold-ending, or low-confidence.
        // Does NOT win merely by escaping overlap penalties when a genuinely compatible blend exists!
        if style == TransitionStyle::GaplessHandoff {
            let continuity = if is_cold_ending { 0.78 } else { 0.56 };
            let energy_blend = (energy_score * 0.60 + loudness_score * 0.40).clamp(0.30, 0.90);
            let naturalness_score = (continuity * 0.75 + energy_blend * 0.25 - truncation_penalty).clamp(0.20, 0.85);
            let raw_score = 0.56 * continuity + 0.24 * energy_blend + 0.20 * naturalness_score;
            // Gapless does not depend strongly on deep MIR confidence, giving a stable ~0.55..0.72 baseline
            let overall = (raw_score * (0.85 + 0.15 * confidence)).clamp(0.0, 1.0);

            return TransitionScoreDecomposition {
                rhythm_score: 0.55,
                phrase_score: if is_cold_ending { 0.80 } else { 0.55 },
                vocal_score: if is_cold_ending { 0.82 } else { 0.68 },
                harmonic_score: 0.58,
                bass_score: 0.75,
                energy_score,
                loudness_score,
                naturalness_score,
                confidence,
                feasibility_score,
                overall_score: overall,
            };
        }

        // 2. Rhythm score (strictly requires real rhythm confidence & true phase/drift quality)
        let rhythm_score = if alignment.rhythm_confidence >= 0.30 {
            let phase_score = (1.0 - (alignment.beat_phase_error_secs / 0.12)).clamp(0.15, 1.0);
            let drift_score = if alignment.cumulative_drift_beats <= 0.12 {
                1.00
            } else if alignment.cumulative_drift_beats <= 0.30 {
                0.85 - (alignment.cumulative_drift_beats - 0.12) * 1.1
            } else if alignment.cumulative_drift_beats <= 0.60 {
                0.65 - (alignment.cumulative_drift_beats - 0.30) * 1.1
            } else {
                (0.32 - (alignment.cumulative_drift_beats - 0.60) * 0.35).max(0.08)
            };
            let meter_mult = if alignment.meter_compatible { 1.0 } else { 0.82 };
            let raw_r = (phase_score * 0.50 + drift_score * 0.50) * meter_mult;
            // Blend toward neutral 0.50 as rhythm confidence decreases
            0.50 * (1.0 - alignment.rhythm_confidence) + raw_r * alignment.rhythm_confidence
        } else {
            0.50 // Neutral when rhythm evidence is unavailable/unreliable
        };

        // 3. Phrase alignment score
        let phrase_score = if alignment.rhythm_confidence >= 0.30 && alignment.meter_compatible {
            if alignment.downbeat_error_secs <= 0.06 {
                0.98
            } else if alignment.downbeat_error_secs <= 0.18 {
                0.82
            } else if alignment.downbeat_error_secs <= 0.45 {
                0.62
            } else {
                0.45
            }
        } else {
            0.52
        };

        // 4. Musical Utility / Naturalness — driven purely by musical suitability, NOT duration buckets!
        // Rewards:
        // - Clean vocal preservation & pre-vocal entry (low cutoff & entry penalties)
        // - Style-evidence match (e.g. BeatAligned only gets high utility when beats actually align!)
        // - Smooth musical continuity & content preservation
        let vocal_preservation = (1.0 - vocal_eval.outgoing_cutoff_penalty - vocal_eval.incoming_entry_penalty).clamp(0.15, 1.0);
        let style_fit = match style {
            TransitionStyle::DownbeatAlignedBlend | TransitionStyle::PhraseAlignedBlend => {
                if alignment.rhythm_confidence >= 0.40
                    && alignment.meter_compatible
                    && alignment.beat_phase_error_secs <= 0.055
                    && alignment.downbeat_error_secs <= 0.08
                    && alignment.cumulative_drift_beats <= 0.30
                {
                    0.96
                } else {
                    0.40
                }
            }
            TransitionStyle::BeatAlignedBlend => {
                if alignment.rhythm_confidence >= 0.40
                    && alignment.beat_phase_error_secs <= 0.055
                    && alignment.cumulative_drift_beats <= 0.30
                {
                    0.92
                } else {
                    0.42
                }
            }
            TransitionStyle::VocalAwareHandoff => {
                if vocal_eval.confidence >= 0.30
                    && vocal_eval.outgoing_cutoff_penalty < 0.08
                    && vocal_eval.incoming_entry_penalty < 0.08
                {
                    0.94
                } else {
                    0.55
                }
            }
            TransitionStyle::InstrumentalBedBlend => {
                if vocal_eval.regime == VocalRegime::InstrumentalToInstrumental && vocal_eval.confidence >= 0.30 {
                    0.93
                } else {
                    0.52
                }
            }
            TransitionStyle::EnergyAlignedFade => {
                (0.55 + energy_score * 0.35).clamp(0.45, 0.90)
            }
            TransitionStyle::ShortSmoothFade => {
                // Short smooth fades excel when tempos diverge, endings are cold, or vocal intros are tight
                let needs_short = is_cold_ending || alignment.cumulative_drift_beats > 0.30 || vocal_eval.regime == VocalRegime::VocalToVocal;
                if needs_short { 0.86 } else { 0.74 }
            }
            _ => 0.50,
        };

        let naturalness_score = (style_fit * 0.55 + vocal_preservation * 0.45 - truncation_penalty).clamp(0.10, 1.0);

        // 5. Context-adaptive normalized weights (strictly sum to 1.00)
        let (w_rhythm, w_phrase, w_vocal, w_harm, w_bass, w_energy, w_loudness, w_nat) =
            if alignment.rhythm_confidence >= 0.30 {
                (0.22, 0.14, 0.22, 0.16, 0.08, 0.05, 0.04, 0.09)
            } else {
                (0.04, 0.10, 0.28, 0.20, 0.10, 0.09, 0.07, 0.12)
            };

        let raw_score = w_rhythm * rhythm_score
            + w_phrase * phrase_score
            + w_vocal * vocal_eval.score
            + w_harm * harmonic_eval.harmonic_score
            + w_bass * harmonic_eval.bass_score
            + w_energy * energy_score
            + w_loudness * loudness_score
            + w_nat * naturalness_score;

        // Severe clash damper: if vocal collision OR local harmonic dissonance is extreme, damp composite score
        // so incompatible tracks naturally prefer very short transitions or intentional GaplessHandoff!
        let clash_damper = if vocal_eval.score < 0.30 || (harmonic_eval.harmonic_score < 0.32 && harmonic_eval.confidence >= 0.35) {
            0.78
        } else {
            1.0
        };

        let overall = (raw_score * clash_damper * (0.72 + 0.28 * confidence) - truncation_penalty * 0.5).clamp(0.0, 1.0);

        TransitionScoreDecomposition {
            rhythm_score,
            phrase_score,
            vocal_score: vocal_eval.score,
            harmonic_score: harmonic_eval.harmonic_score,
            bass_score: harmonic_eval.bass_score,
            energy_score,
            loudness_score,
            naturalness_score,
            confidence,
            feasibility_score,
            overall_score: overall,
        }
    }
}
