//! Multi-objective scoring model for transition candidates.
//!
//! Separates:
//! 1. Musical compatibility (gain-weighted local harmony, bass, vocal, rhythm, audible overlap, loudness)
//! 2. Musical utility / naturalness (derived strictly from musical fit — ZERO artificial duration bias!)
//! 3. Feature confidence (actual confidence × window coverage — missing data never inflates scores)
//! 4. Structural repetition & content preservation (protecting unique bridges/climax/intros; never rewarding skipped seconds)
//! 5. Physical feasibility and playback safety

use crate::automix::analysis::structure::IncomingEntryKind;
use crate::automix::planner::context::TransitionContext;
use crate::automix::planner::energy::AudibleOverlapEvaluation;
use crate::automix::planner::harmony::LocalHarmonicEvaluation;
use crate::automix::planner::styles::TransitionStyle;
use crate::automix::planner::types::{AlignmentMetrics, TransitionScoreDecomposition, VocalRegime};
use crate::automix::planner::vocals::VocalEvaluation;

/// Phase 6.3 audible-overlap and structural-sequencing context for transition scoring.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SequencingScoringContext {
    /// Post-gain audible overlap, energy continuity, and loudness evaluation.
    pub audible_overlap: AudibleOverlapEvaluation,
    /// Outgoing musical audio truncated after `outgoing_end_secs` (relative to `effective_out_end`).
    pub truncated_outgoing_secs: f32,
    /// Incoming audio skipped prior to `incoming_start_secs`.
    pub incoming_skipped_secs: f32,
    /// Detected leading silence duration on the incoming track (seconds).
    pub incoming_leading_silence_secs: f32,
    /// Redundancy likelihood [0.0, 1.0] of the outgoing window / skipped tail.
    pub redundancy_confidence: f32,
    /// Risk [0.0, 1.0] of skipping unique or important later outgoing material.
    pub unique_content_risk: f32,
    /// Estimated musical importance [0.0, 1.0] of the incoming introduction.
    pub intro_importance: f32,
    /// Confidence [0.0, 1.0] in the incoming intro importance estimate.
    pub intro_confidence: f32,
    /// Classification of the selected incoming entry point.
    pub incoming_entry_kind: IncomingEntryKind,
    /// Proposed transition overlap duration in seconds.
    pub duration_secs: f32,
}

impl Default for SequencingScoringContext {
    fn default() -> Self {
        Self {
            audible_overlap: AudibleOverlapEvaluation::default(),
            truncated_outgoing_secs: 0.0,
            incoming_skipped_secs: 0.0,
            incoming_leading_silence_secs: 0.0,
            redundancy_confidence: 0.0,
            unique_content_risk: 0.0,
            intro_importance: 0.5,
            intro_confidence: 0.0,
            incoming_entry_kind: IncomingEntryKind::TrackStart,
            duration_secs: 0.0,
        }
    }
}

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

    /// Backwards-compatible detailed scoring entry point (delegates to `score_with_sequencing`).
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
        let seq = SequencingScoringContext {
            audible_overlap: AudibleOverlapEvaluation {
                energy_score,
                loudness_score,
                ..Default::default()
            },
            truncated_outgoing_secs,
            ..Default::default()
        };
        Self::score_with_sequencing(style, vocal_eval, alignment, harmonic_eval, &seq, is_cold_ending, context)
    }

    /// Context-aware multi-objective scoring integrating audible overlap continuity,
    /// repetition redundancy, future-unique-content protection, intro importance protection,
    /// feature confidence, and execution feasibility (Phase 6.3).
    #[allow(clippy::too_many_arguments)]
    pub fn score_with_sequencing(
        style: TransitionStyle,
        vocal_eval: &VocalEvaluation,
        alignment: &AlignmentMetrics,
        harmonic_eval: &LocalHarmonicEvaluation,
        seq: &SequencingScoringContext,
        is_cold_ending: bool,
        context: &TransitionContext,
    ) -> TransitionScoreDecomposition {
        let feasibility_score = if style.is_currently_executable() { 1.00 } else { 0.00 };
        let energy_score = seq.audible_overlap.energy_score;
        let loudness_score = seq.audible_overlap.loudness_score;

        // Evidence confidence derived from actual feature confidence & coverage (no false inflation!)
        let effective_rhythm_conf = if alignment.rhythm_available {
            alignment.rhythm_confidence
        } else {
            0.0
        };
        let feature_conf = (effective_rhythm_conf * 0.35
            + vocal_eval.confidence * 0.35
            + harmonic_eval.confidence * 0.30)
            .clamp(0.0, 1.0);
        // REV-16a: Gate `overall_evidence_coverage` contribution by actual window feature confidence
        // so an uncovered window (feature_conf == 0) never inflates confidence past 0.25!
        let cov_contrib = context.overall_evidence_coverage() * 0.30 * (0.20 + 0.80 * feature_conf.min(1.0));
        let confidence = (feature_conf * 0.70 + cov_contrib).clamp(0.10, 1.0);

        // Content preservation & repetition utility (Phase 6.3):
        // - Never reward skipped seconds directly.
        // - Only waive truncation penalty & allow modest redundancy utility when redundancy >= 0.45
        //   AND unique_content_risk < 0.40.
        // - Strongly penalize skipping unique bridges/solos/climaxes or important incoming intros.
        let safe_redundant_exit = seq.redundancy_confidence >= 0.45 && seq.unique_content_risk < 0.40;
        let truncation_penalty = if safe_redundant_exit {
            0.0
        } else if seq.truncated_outgoing_secs > 12.0 {
            ((seq.truncated_outgoing_secs - 12.0) * 0.015).clamp(0.0, 0.25)
        } else {
            0.0
        };

        let unique_protection_penalty = if seq.truncated_outgoing_secs > 4.0 && seq.unique_content_risk >= 0.40 {
            ((seq.unique_content_risk - 0.35).max(0.0) * 0.45).clamp(0.0, 0.30)
        } else {
            0.0
        };

        // Modest flat utility bonus (never proportional to skipped seconds!) for cleanly avoiding
        // genuinely redundant fade-out/repeated-chorus bloat when unique content risk is low.
        let redundancy_bonus = if safe_redundant_exit && seq.truncated_outgoing_secs >= 2.0 {
            (0.08 * seq.redundancy_confidence * (1.0 - seq.unique_content_risk)).clamp(0.0, 0.08)
        } else {
            0.0
        };

        // Protect distinctive incoming introductions from being skipped
        let intro_skip_penalty = if seq.incoming_skipped_secs > seq.incoming_leading_silence_secs + 0.5 {
            if seq.intro_importance >= 0.55 || seq.intro_confidence < 0.35 {
                (0.18 + (seq.intro_importance - 0.55).max(0.0) * 0.35).clamp(0.18, 0.35)
            } else if seq.intro_importance >= 0.45 {
                0.06
            } else {
                0.0
            }
        } else {
            0.0
        };

        // Gently penalize leaving known dead leading silence (>= 0.25s) untrimmed on Track B
        let leading_silence_penalty = if seq.incoming_leading_silence_secs >= 0.25
            && seq.incoming_skipped_secs + 0.15 < seq.incoming_leading_silence_secs
        {
            let untrimmed = (seq.incoming_leading_silence_secs - seq.incoming_skipped_secs).clamp(0.0, 3.0);
            0.025 + (untrimmed / 3.0) * 0.04
        } else {
            0.0
        };

        let total_content_penalty = truncation_penalty + unique_protection_penalty + intro_skip_penalty;

        // 1. Intentional GaplessHandoff:
        // Avoids all overlap-induced clash (vocal collision, harmonic dissonance, tempo drift),
        // so it legitimately wins when tracks are incompatible, cold-ending, or low-confidence.
        // Does NOT win merely by escaping overlap penalties when a genuinely compatible blend exists!
        if style == TransitionStyle::GaplessHandoff {
            let continuity = if is_cold_ending { 0.78 } else { 0.56 };
            let energy_blend = (energy_score * 0.60 + loudness_score * 0.40).clamp(0.30, 0.90);
            let gap_penalty = total_content_penalty + leading_silence_penalty;
            let naturalness_score =
                (continuity * 0.75 + energy_blend * 0.25 - gap_penalty + redundancy_bonus * 0.5).clamp(0.10, 0.85);
            let raw_score = 0.56 * continuity + 0.24 * energy_blend + 0.20 * naturalness_score;
            // Gapless does not depend strongly on deep MIR confidence, giving a stable ~0.55..0.72 baseline
            let overall =
                (raw_score * (0.85 + 0.15 * confidence) - gap_penalty * 0.5 + redundancy_bonus * 0.4).clamp(0.0, 1.0);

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

        // 2. Rhythm score (strictly requires real measured rhythm availability & confidence)
        let rhythm_measured = alignment.rhythm_available && alignment.rhythm_confidence >= 0.30;
        let rhythm_score = if rhythm_measured {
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
        let phrase_score = if rhythm_measured && alignment.meter_compatible {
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

        // 4. Audible overlap continuity penalties & rewards (Phase 6.3)
        let (silent_overlap_penalty, continuity_bonus, dip_or_buildup_penalty) =
            if seq.audible_overlap.evidence_available {
                let silent_pen = if seq.audible_overlap.mostly_silent_overlap {
                    (0.10 + (0.35 - seq.audible_overlap.overlap_audibility_ratio).max(0.0) * 0.25).clamp(0.08, 0.20)
                } else if seq.duration_secs >= 1.0 && seq.audible_overlap.overlap_audibility_ratio < 0.55 {
                    ((0.55 - seq.audible_overlap.overlap_audibility_ratio) / 0.55 * 0.06).clamp(0.0, 0.06)
                } else {
                    0.0
                };

                let cont_bonus = if !seq.audible_overlap.mostly_silent_overlap
                    && seq.audible_overlap.overlap_audibility_ratio >= 0.65
                    && seq.audible_overlap.energy_dip_db > -3.5
                    && seq.audible_overlap.gain_buildup_db < 3.0
                {
                    0.02
                } else {
                    0.0
                };

                let dip_pen = ((-seq.audible_overlap.energy_dip_db - 6.0).max(0.0) * 0.01).clamp(0.0, 0.08);
                let buildup_pen = ((seq.audible_overlap.gain_buildup_db - 4.0).max(0.0) * 0.015).clamp(0.0, 0.08);
                (silent_pen, cont_bonus, dip_pen + buildup_pen)
            } else {
                (0.0, 0.0, 0.0)
            };

        let total_overlap_penalty = silent_overlap_penalty + leading_silence_penalty + dip_or_buildup_penalty;

        // 5. Musical Utility / Naturalness — driven purely by musical suitability, NOT duration buckets!
        let vocal_preservation =
            (1.0 - vocal_eval.outgoing_cutoff_penalty - vocal_eval.incoming_entry_penalty).clamp(0.15, 1.0);
        let style_fit = match style {
            TransitionStyle::DownbeatAlignedBlend | TransitionStyle::PhraseAlignedBlend => {
                if alignment.rhythm_available
                    && alignment.rhythm_confidence >= 0.40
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
                if alignment.rhythm_available
                    && alignment.rhythm_confidence >= 0.40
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
            TransitionStyle::EnergyAlignedFade => (0.55 + energy_score * 0.35).clamp(0.45, 0.90),
            TransitionStyle::ShortSmoothFade => {
                // Phase 6.3 D-63-05 fix: ONLY treat cumulative_drift_beats > 0.30 as drift when
                // rhythm was actually measured (`alignment.rhythm_available == true`)!
                let drift_needs_short = alignment.rhythm_available && alignment.cumulative_drift_beats > 0.30;
                let needs_short =
                    is_cold_ending || drift_needs_short || vocal_eval.regime == VocalRegime::VocalToVocal;
                if needs_short { 0.86 } else { 0.74 }
            }
            _ => 0.50,
        };

        let naturalness_score = (style_fit * 0.55 + vocal_preservation * 0.45 + continuity_bonus
            - total_content_penalty
            - total_overlap_penalty * 0.5)
            .clamp(0.10, 1.0);

        // 6. Context-adaptive normalized weights (strictly sum to 1.00)
        let (w_rhythm, w_phrase, w_vocal, w_harm, w_bass, w_energy, w_loudness, w_nat) = if rhythm_measured {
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
        let clash_damper =
            if vocal_eval.score < 0.30 || (harmonic_eval.harmonic_score < 0.32 && harmonic_eval.confidence >= 0.35) {
                0.78
            } else {
                1.0
            };

        let overall = (raw_score * clash_damper * (0.72 + 0.28 * confidence)
            + continuity_bonus * 0.5
            + redundancy_bonus
            - total_content_penalty * 0.5
            - total_overlap_penalty)
            .clamp(0.0, 1.0);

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
