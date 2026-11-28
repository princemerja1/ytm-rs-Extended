//! Generation of music-anchored candidate transition plans up to the search budget cap.
//!
//! Anchors transition opportunities to actual musical events rather than arbitrary
//! `track_duration - overlap_duration`:
//! - Outgoing beat & downbeat anchors snapped to align incoming Track B's first beat/downbeat
//! - Outgoing final vocal phrase exit (post-vocal tail)
//! - Outgoing effective musical content end (avoiding dead trailing silence)
//! - Incoming first sustained main vocal entry (pre-vocal intro blending)
//! - Sub-second transitions and intentional GaplessHandoff evaluated on equal footing

use crate::automix::planner::alignment::AlignmentEvaluator;
use crate::automix::planner::context::TransitionContext;
use crate::automix::planner::duration::DurationSelector;
use crate::automix::planner::energy::EnergyCompatibilityScorer;
use crate::automix::planner::harmony::HarmonicCompatibilityScorer;
use crate::automix::planner::scoring::TransitionScorer;
use crate::automix::planner::styles::TransitionStyle;
use crate::automix::planner::types::{AdvisoryTempoPlan, PlanId, PlanStatus, TransitionPlan, VocalRegime};
use crate::automix::planner::vocals::VocalCompatibilityScorer;
use crate::automix::planner::windows::{WindowFinder, WindowType};
use crate::automix::{DeckId, EnvelopeKind};

/// Candidate plan generator.
pub struct CandidateGenerator;

impl CandidateGenerator {
    /// Generates bounded, musically anchored candidate transition plans.
    pub fn generate_candidates(context: &TransitionContext) -> Vec<TransitionPlan> {
        let max_candidates = context.search_budget.max_candidates();
        let mut candidates = Vec::with_capacity(max_candidates);

        let out_dur_secs = context.outgoing_duration_ms as f32 / 1000.0;
        let in_dur_secs = context.incoming_duration_ms as f32 / 1000.0;
        let current_out_secs = context.current_outgoing_source_ms as f32 / 1000.0;

        if out_dur_secs <= 1.0 || in_dur_secs <= 1.0 {
            return candidates;
        }

        let out_tl = context.outgoing_timeline.as_deref();
        let in_tl = context.incoming_timeline.as_deref();
        let effective_out_end = WindowFinder::effective_outgoing_end(out_tl, out_dur_secs);

        // Detect cold ending (short fade-out + abrupt drop to silence)
        let is_cold_ending = out_tl
            .and_then(|t| t.boundaries())
            .is_some_and(|b| b.fade_out_secs < 0.8 && b.lead_out_silence_secs >= 0.35);

        let out_windows = WindowFinder::find_outgoing_windows(out_tl, out_dur_secs);
        let in_windows = WindowFinder::find_incoming_windows(in_tl, in_dur_secs);

        let incoming_pre_vocal_intro = in_windows
            .iter()
            .find(|w| w.window_type == WindowType::PreVocalIntro)
            .map(|w| w.end_secs);

        let bpm_a = out_tl.and_then(|t| t.rhythm()).filter(|r| r.confidence.is_rhythmic).map(|r| r.primary_bpm);
        let bpm_b = in_tl.and_then(|t| t.rhythm()).filter(|r| r.confidence.is_rhythmic).map(|r| r.primary_bpm);
        let avg_bpm = match (bpm_a, bpm_b) {
            (Some(a), Some(b)) => Some((a + b) * 0.50),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        let max_allowed_dur = 16.0f32.min((effective_out_end - current_out_secs).max(0.5)).min(in_dur_secs * 0.45);
        let candidate_durations = DurationSelector::select_durations_with_intro(
            avg_bpm,
            incoming_pre_vocal_intro,
            max_allowed_dur.max(0.5),
        );

        // Collect unique (out_start, dur, anchor_label) timing proposals from actual musical opportunities
        // Note: `in_start` is always 0.0 so planned incoming source matches DualDeckMixer execution exactly.
        let mut proposals: Vec<(f32, f32, &'static str)> = Vec::with_capacity(48);

        // 1. Beat- & downbeat-snapped anchors: align Deck B's first confident beat/downbeat directly onto Deck A's beat/downbeat!
        if let (Some(ra), Some(rb)) = (
            out_tl.and_then(|t| t.rhythm()).filter(|r| r.confidence.is_rhythmic && !r.beats.is_empty()),
            in_tl.and_then(|t| t.rhythm()).filter(|r| r.confidence.is_rhythmic && !r.beats.is_empty()),
        ) {
            let b_first_beat = rb
                .beats
                .iter()
                .find(|b| !b.is_inferred)
                .or_else(|| rb.beats.first())
                .map(|b| b.time_secs)
                .unwrap_or(0.0);
            let b_first_db = rb.downbeats.first().map(|d| d.time_secs).unwrap_or(b_first_beat);

            // Search downbeats in the final 24s of outgoing musical content
            let anchor_min = (effective_out_end - 24.0).max(current_out_secs + 0.10);
            for db in ra.downbeats.iter().rev() {
                if db.time_secs < anchor_min || db.time_secs > effective_out_end - 0.5 {
                    continue;
                }
                let snapped_start = db.time_secs - b_first_db;
                if snapped_start >= current_out_secs + 0.05 && snapped_start < effective_out_end - 0.4 {
                    let avail = (effective_out_end - snapped_start).min(in_dur_secs);
                    // Prefer pre-vocal intro duration if available, plus natural bar durations that fit
                    if let Some(intro) = incoming_pre_vocal_intro
                        && intro >= 0.45
                        && intro <= avail + 0.15
                    {
                        proposals.push((snapped_start, intro.min(avail), "downbeat+prevocal"));
                    }
                    proposals.push((snapped_start, avail.min(16.0), "downbeat-aligned"));
                }
                if proposals.len() >= 12 {
                    break;
                }
            }

            // Also test beat-snapped triggers near effective_out_end - dur
            for &dur in &candidate_durations {
                let target_start = (effective_out_end - dur).max(current_out_secs + 0.05);
                let target_a_beat = target_start + b_first_beat;
                if let Some(nearest_a) = ra
                    .beats
                    .iter()
                    .filter(|b| !b.is_inferred || ra.beats.len() < 8)
                    .min_by(|x, y| {
                        (x.time_secs - target_a_beat)
                            .abs()
                            .partial_cmp(&(y.time_secs - target_a_beat).abs())
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                {
                    let snapped = nearest_a.time_secs - b_first_beat;
                    if snapped >= current_out_secs + 0.05 && snapped + 0.40 <= effective_out_end {
                        let actual_d = dur.min(effective_out_end - snapped).min(in_dur_secs);
                        proposals.push((snapped, actual_d, "beat-snapped"));
                    }
                }
            }
        }

        // 2. Post-vocal tail anchor: start transition cleanly after final outgoing vocal phrase finishes!
        if let Some(voc_a) = out_tl.and_then(|t| t.vocals())
            && let Some(exit) = &voc_a.final_exit
        {
            let tail_start = exit.decay_end_secs;
            if tail_start >= current_out_secs + 0.05 && tail_start < effective_out_end - 0.35 {
                let tail_avail = (effective_out_end - tail_start).min(in_dur_secs);
                proposals.push((tail_start, tail_avail.min(12.0), "post-vocal-tail"));
                if let Some(intro) = incoming_pre_vocal_intro
                    && intro >= 0.45
                    && intro < tail_avail
                {
                    proposals.push((tail_start, intro, "post-vocal+prevocal"));
                }
            }
        }

        // 3. Structural / Fade-out / Natural end anchors (including sub-second fades)
        for out_w in &out_windows {
            let win_end = out_w.end_secs.min(effective_out_end);
            // Anchor at window start (e.g., start of fade-out or outro)
            if out_w.start_secs >= current_out_secs + 0.05 && out_w.start_secs < win_end - 0.40 {
                let w_dur = (win_end - out_w.start_secs).min(16.0).min(in_dur_secs);
                proposals.push((out_w.start_secs, w_dur, "window-start"));
            }
            // Anchor ending at win_end across candidate durations
            for &dur in &candidate_durations {
                let out_start = (win_end - dur).max(0.0);
                if out_start >= current_out_secs + 0.05 && win_end - out_start >= 0.35 {
                    let actual_d = (win_end - out_start).min(in_dur_secs);
                    proposals.push((out_start, actual_d, "window-end"));
                }
            }
        }

        // Deduplicate closely spaced (out_start, dur) proposals to maximize search budget diversity
        let mut unique_proposals: Vec<(f32, f32, &'static str)> = Vec::with_capacity(proposals.len());
        for p in proposals {
            if !unique_proposals
                .iter()
                .any(|u| (u.0 - p.0).abs() < 0.12 && (u.1 - p.1).abs() < 0.20)
            {
                unique_proposals.push(p);
            }
        }

        let mut plan_counter = 1u64;

        // Always reserve 1 slot for intentional GaplessHandoff so it competes fairly on musical merit!
        let blend_cap = max_candidates.saturating_sub(1);

        for (out_start, actual_dur, anchor_label) in unique_proposals {
            if candidates.len() >= blend_cap {
                break;
            }
            let out_end = (out_start + actual_dur).min(out_dur_secs);
            let in_start = 0.0f32;
            let in_end = (in_start + actual_dur).min(in_dur_secs);
            let actual_dur = (out_end - out_start).min(in_end - in_start);
            if actual_dur < 0.35 || out_start < current_out_secs {
                continue;
            }

            let alignment = AlignmentEvaluator::evaluate(out_tl, in_tl, out_start, in_start, actual_dur);

            // Evidence-gated candidate style assignment (never falsely label BeatAlignedBlend!)
            let beat_aligned_ok = alignment.rhythm_confidence >= 0.40
                && alignment.beat_phase_error_secs <= 0.055
                && alignment.cumulative_drift_beats <= 0.30;
            let downbeat_aligned_ok = beat_aligned_ok
                && alignment.meter_compatible
                && alignment.downbeat_error_secs <= 0.08;

            let styles = if actual_dur <= 1.20 {
                vec![TransitionStyle::ShortSmoothFade]
            } else if downbeat_aligned_ok && actual_dur >= 2.50 {
                vec![
                    TransitionStyle::DownbeatAlignedBlend,
                    TransitionStyle::BeatAlignedBlend,
                    TransitionStyle::VocalAwareHandoff,
                ]
            } else if beat_aligned_ok && actual_dur >= 2.00 {
                vec![
                    TransitionStyle::BeatAlignedBlend,
                    TransitionStyle::VocalAwareHandoff,
                    TransitionStyle::EnergyAlignedFade,
                ]
            } else if actual_dur <= 4.50 {
                vec![TransitionStyle::ShortSmoothFade, TransitionStyle::EnergyAlignedFade, TransitionStyle::VocalAwareHandoff]
            } else {
                vec![
                    TransitionStyle::EnergyAlignedFade,
                    TransitionStyle::VocalAwareHandoff,
                    TransitionStyle::TempoSynchronizedTransition, // Advisory for Phase 7
                ]
            };

            for style in styles {
                if candidates.len() >= blend_cap {
                    break;
                }
                let envelope = Self::envelope_for_style(style);
                let plan = Self::build_and_score_plan(
                    PlanId(plan_counter),
                    style,
                    envelope,
                    out_start,
                    out_end,
                    in_start,
                    in_end,
                    effective_out_end,
                    is_cold_ending,
                    bpm_a,
                    bpm_b,
                    avg_bpm,
                    anchor_label,
                    context,
                );
                candidates.push(plan);
                plan_counter += 1;
            }
        }

        // Always evaluate intentional GaplessHandoff at effective musical end (10ms anti-click micro-ramp)
        if candidates.len() < max_candidates {
            let gap_dur = 0.010f32.min(in_dur_secs);
            let gap_start = (effective_out_end - gap_dur).max(current_out_secs + 0.05).min(out_dur_secs - 0.010).max(0.0);
            let gap_end = (gap_start + gap_dur).min(out_dur_secs);
            if gap_end > gap_start {
                let plan = Self::build_and_score_plan(
                    PlanId(plan_counter),
                    TransitionStyle::GaplessHandoff,
                    EnvelopeKind::Linear,
                    gap_start,
                    gap_end,
                    0.0,
                    gap_dur,
                    effective_out_end,
                    is_cold_ending,
                    bpm_a,
                    bpm_b,
                    avg_bpm,
                    "gapless-boundary",
                    context,
                );
                candidates.push(plan);
            }
        }

        candidates
    }

    pub fn envelope_for_style(style: TransitionStyle) -> EnvelopeKind {
        match style {
            TransitionStyle::GaplessHandoff => EnvelopeKind::Linear,
            TransitionStyle::ShortSmoothFade => EnvelopeKind::SmoothFadeIn,
            _ => EnvelopeKind::EqualPower,
        }
    }

    /// Evaluates and scores a specific transition timing + style under the given `TransitionContext`.
    /// Shared by both `generate_candidates` and `TransitionPlanner::reevaluate_plan` so incumbent
    /// re-evaluation and new candidate evaluation use the exact same scoring pipeline!
    #[allow(clippy::too_many_arguments)]
    pub fn build_and_score_plan(
        plan_id: PlanId,
        style: TransitionStyle,
        envelope: EnvelopeKind,
        out_start: f32,
        out_end: f32,
        in_start: f32,
        in_end: f32,
        effective_out_end: f32,
        is_cold_ending: bool,
        bpm_a: Option<f32>,
        bpm_b: Option<f32>,
        avg_bpm: Option<f32>,
        anchor_label: &str,
        context: &TransitionContext,
    ) -> TransitionPlan {
        let out_tl = context.outgoing_timeline.as_deref();
        let in_tl = context.incoming_timeline.as_deref();
        let actual_dur = (out_end - out_start).min(in_end - in_start).max(0.005);

        let alignment = AlignmentEvaluator::evaluate(out_tl, in_tl, out_start, in_start, actual_dur);
        let harmonic_eval = HarmonicCompatibilityScorer::evaluate_with_envelope(
            out_tl,
            in_tl,
            (out_start, out_end),
            (in_start, in_end),
            envelope,
        );
        let vocal_eval = VocalCompatibilityScorer::evaluate_detailed(
            out_tl,
            in_tl,
            (out_start, out_end),
            (in_start, in_end),
            envelope,
            harmonic_eval.harmonic_score,
        );
        let (energy_score, loudness_score) = EnergyCompatibilityScorer::evaluate(
            out_tl,
            in_tl,
            (out_start, out_end),
            (in_start, in_end),
        );

        let truncated_outgoing_secs = (effective_out_end - out_end).max(0.0);
        let scores = TransitionScorer::score_detailed(
            style,
            &vocal_eval,
            &alignment,
            &harmonic_eval,
            energy_score,
            loudness_score,
            truncated_outgoing_secs,
            is_cold_ending,
            context,
        );

        let advisory_tempo_plan = if alignment.bpm_delta > 1.5 && alignment.bpm_delta <= 30.0 {
            Some(AdvisoryTempoPlan {
                target_bpm: avg_bpm.unwrap_or(120.0),
                stretch_ratio: alignment.tempo_ratio,
                stretch_deck: DeckId::B,
                ramp_in_bars: 2.0,
                ramp_out_bars: 2.0,
                artifact_risk: (alignment.bpm_delta / 25.0).clamp(0.0, 1.0),
                rationale: format!(
                    "Advisory tempo stretch: Deck B ({:.1} BPM) -> Deck A ({:.1} BPM)",
                    bpm_b.unwrap_or(120.0),
                    bpm_a.unwrap_or(120.0)
                ),
            })
        } else {
            None
        };

        let output_dur_frames = ((actual_dur * context.sample_rate as f32).round() as u64).max(1);
        let current_out_secs = context.current_outgoing_source_ms as f32 / 1000.0;
        let lead_time_secs = (out_start - current_out_secs).max(0.05);
        let output_start_frame = context.current_output_frame + (lead_time_secs * context.sample_rate as f32).round() as u64;

        let regime = if style == TransitionStyle::GaplessHandoff {
            VocalRegime::InstrumentalToInstrumental
        } else {
            vocal_eval.regime
        };

        let rationale = format!(
            "{} [{}]: dur={:.2}s, phase_err={:.3}s, drift={:.2}b, vocal={:?}, harm={:.2}, score={:.2}",
            style.as_str(),
            anchor_label,
            actual_dur,
            alignment.beat_phase_error_secs,
            alignment.cumulative_drift_beats,
            regime,
            harmonic_eval.harmonic_score,
            scores.overall_score
        );

        TransitionPlan {
            plan_id,
            outgoing_generation: context.outgoing_generation,
            incoming_generation: context.incoming_generation,
            outgoing_start_secs: out_start,
            outgoing_end_secs: out_end,
            incoming_start_secs: in_start,
            incoming_end_secs: in_end,
            output_start_frame,
            output_duration_frames: output_dur_frames,
            duration_secs: actual_dur,
            style,
            vocal_regime: regime,
            alignment,
            advisory_tempo_plan,
            envelope,
            scores,
            required_capabilities: style.required_capabilities(),
            status: PlanStatus::Ready,
            rationale,
        }
    }
}
