//! Generation of music-anchored candidate transition plans up to the search budget cap.
//!
//! Jointly searches `(outgoing_exit, incoming_entry, duration, style)` anchored to actual
//! musical events rather than arbitrary `track_duration - overlap_duration`:
//! - Eligible future redundant repetition exits (2nd/3rd/Nth chorus/loop with low unique-content risk)
//! - Outgoing beat & downbeat anchors snapped to align incoming Track B's first beat/downbeat after `in_start`
//! - Outgoing final vocal phrase exit (post-vocal tail)
//! - Outgoing effective musical content end (avoiding dead trailing silence)
//! - Context-aware incoming entry points (`TrackStart`, `AfterLeadingSilence`, `FirstMeaningfulOnset`,
//!   and — strictly when intro is genuinely redundant — `AfterRedundantIntro` / `IntroPhraseBoundary` / `PreVocalDownbeat`)
//! - Sub-second transitions and intentional GaplessHandoff evaluated on equal footing

use std::cmp::Ordering;

use crate::automix::analysis::rhythm::RhythmAnalysis;
use crate::automix::analysis::structure::{IncomingEntryKind, RepetitionSectionKind};
use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::planner::alignment::AlignmentEvaluator;
use crate::automix::planner::context::TransitionContext;
use crate::automix::planner::duration::DurationSelector;
use crate::automix::planner::energy::EnergyCompatibilityScorer;
use crate::automix::planner::harmony::HarmonicCompatibilityScorer;
use crate::automix::planner::scoring::{SequencingScoringContext, TransitionScorer};
use crate::automix::planner::styles::TransitionStyle;
use crate::automix::planner::types::{
    AdvisoryTempoPlan, PlanId, PlanStatus, PredictedOverlapMetrics, TransitionPlan, VocalRegime,
};
use crate::automix::planner::vocals::VocalCompatibilityScorer;
use crate::automix::planner::windows::{WindowFinder, WindowType};
use crate::automix::{DeckId, EnvelopeKind};

/// Internal timing proposal for joint `(out_start, in_start, dur)` search.
#[derive(Clone, Copy, Debug)]
struct TimingProposal {
    out_start: f32,
    in_start: f32,
    dur: f32,
    entry_kind: IncomingEntryKind,
    anchor_label: &'static str,
    /// Lower tier = evaluated earlier so every exit/entry stratum fits inside `SearchBudget`.
    priority_tier: u8,
}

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

        // Enforce >= 200ms replanning headroom unless < 300ms remains (Phase 6.3 D-63-09 fix)
        let remaining_out = (out_dur_secs - current_out_secs).max(0.0);
        let min_lead = if remaining_out < 0.30 { 0.05 } else { 0.20 };
        let min_out_start = current_out_secs + min_lead;

        // Detect cold ending (short fade-out + abrupt drop to silence)
        let is_cold_ending = out_tl
            .and_then(|t| t.boundaries())
            .is_some_and(|b| b.fade_out_secs < 0.8 && b.lead_out_silence_secs >= 0.35);

        let out_windows = WindowFinder::find_outgoing_windows(out_tl, out_dur_secs);
        let redundant_exits = WindowFinder::find_redundant_outgoing_exits(out_tl, current_out_secs, effective_out_end);
        let entry_points = WindowFinder::find_incoming_entry_points(in_tl, in_dur_secs);

        let first_main_vocal_b = in_tl.and_then(|tl| {
            tl.vocals().and_then(|v| {
                v.first_main_entry
                    .as_ref()
                    .or(v.first_entry.as_ref())
                    .map(|e| e.timestamp_secs)
                    .or_else(|| v.phrases.first().map(|p| p.start_time_secs))
            })
        });

        let bpm_a = out_tl
            .and_then(|t| t.rhythm())
            .filter(|r| r.confidence.is_rhythmic)
            .map(|r| r.primary_bpm);
        let bpm_b = in_tl
            .and_then(|t| t.rhythm())
            .filter(|r| r.confidence.is_rhythmic)
            .map(|r| r.primary_bpm);
        let avg_bpm = match (bpm_a, bpm_b) {
            (Some(a), Some(b)) => Some((a + Self::fold_bpm_octave(a, b)) * 0.50),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        let rhythm_a = out_tl
            .and_then(|t| t.rhythm())
            .filter(|r| r.confidence.is_rhythmic && !r.beats.is_empty());
        let rhythm_b = in_tl
            .and_then(|t| t.rhythm())
            .filter(|r| r.confidence.is_rhythmic && !r.beats.is_empty());

        let mut proposals: Vec<TimingProposal> = Vec::with_capacity(64);

        // Generate proposals across all valid incoming entry points (bounded <= 4)
        for (entry_idx, entry) in entry_points.iter().enumerate() {
            let in_start = entry.timestamp_secs.max(0.0);
            if in_start > 0.0 && in_start >= in_dur_secs - 5.0 {
                continue;
            }
            let avail_in = (in_dur_secs - in_start).max(0.0);
            if avail_in < 0.40 {
                continue;
            }

            let pre_vocal_from_entry = first_main_vocal_b.and_then(|v| {
                let d = v - in_start;
                (d >= 0.50 && d <= 30.0f32.min(avail_in * 0.50)).then_some(d)
            });

            let max_allowed_dur = 16.0f32
                .min((effective_out_end - current_out_secs).max(0.5))
                .min((avail_in * 0.45).max(0.5));
            let candidate_durations = DurationSelector::select_durations_with_intro(
                avg_bpm,
                pre_vocal_from_entry,
                max_allowed_dur.max(0.5),
            );

            // Relative offset from `in_start` to Track B's first confident beat/downbeat after `in_start`
            let (b_beat_rel, b_db_rel) = match rhythm_b {
                Some(rb) => {
                    let b_beat = Self::first_beat_at_or_after(rb, in_start);
                    let b_db = Self::first_downbeat_at_or_after(rb, in_start).unwrap_or(b_beat);
                    ((b_beat - in_start).max(0.0), (b_db - in_start).max(0.0))
                }
                None => (0.0, 0.0),
            };

            let entry_tier_bump: u8 = if entry_idx < 2 { 0 } else { 1 };

            // =========================================================================
            // GROUP A: Eligible future redundant repetition exits (unrestricted by 45s cap!)
            // =========================================================================
            for (r_idx, exit) in redundant_exits.iter().take(3).enumerate() {
                let occ_start = exit.start_secs.max(min_out_start);
                let occ_end = exit.end_secs.min(effective_out_end);
                if occ_start >= occ_end - 0.50 {
                    continue;
                }
                let occ_dur = (occ_end - occ_start).min(avail_in);
                let rep_tier = entry_tier_bump + if r_idx == 0 { 0 } else { 1 };

                // Choose primary musical overlap duration for this redundant exit
                let primary_dur = pre_vocal_from_entry
                    .filter(|&d| d >= 1.0 && d <= occ_dur + 2.0)
                    .unwrap_or_else(|| {
                        if let Some(bpm) = avg_bpm
                            && (50.0..=220.0).contains(&bpm)
                        {
                            let bar = (60.0 / bpm) * 4.0;
                            if bar * 4.0 <= occ_dur.min(12.0) {
                                bar * 4.0
                            } else if bar * 2.0 <= occ_dur.min(12.0) {
                                bar * 2.0
                            } else {
                                bar.min(occ_dur)
                            }
                        } else {
                            occ_dur.min(8.0)
                        }
                    })
                    .clamp(0.45, 16.0f32.min(avail_in).min(effective_out_end - occ_start));

                // A1. Beat/downbeat-snapped anchor right at or inside the redundant repetition start!
                if let (Some(ra), Some(_)) = (rhythm_a, rhythm_b) {
                    // Try downbeat inside [occ_start .. occ_start + 6s]
                    if let Some(db) = ra
                        .downbeats
                        .iter()
                        .find(|d| d.time_secs >= occ_start + b_db_rel - 0.05 && d.time_secs <= occ_end - 0.5)
                    {
                        let snapped = db.time_secs - b_db_rel;
                        if snapped >= min_out_start && snapped + 0.40 <= effective_out_end {
                            let d = primary_dur.min(effective_out_end - snapped).min(avail_in);
                            proposals.push(TimingProposal {
                                out_start: snapped,
                                in_start,
                                dur: d,
                                entry_kind: entry.kind,
                                anchor_label: "rep-downbeat",
                                priority_tier: rep_tier,
                            });
                        }
                    }

                    // Also try nearest beat to `occ_start + b_beat_rel`
                    let target_a_beat = occ_start + b_beat_rel;
                    if let Some(nearest_a) = Self::nearest_beat(ra, target_a_beat) {
                        let snapped = nearest_a - b_beat_rel;
                        if snapped >= min_out_start
                            && snapped < occ_end - 0.50
                            && snapped + 0.40 <= effective_out_end
                        {
                            let d = primary_dur.min(effective_out_end - snapped).min(avail_in);
                            proposals.push(TimingProposal {
                                out_start: snapped,
                                in_start,
                                dur: d,
                                entry_kind: entry.kind,
                                anchor_label: "rep-beat-snapped",
                                priority_tier: rep_tier,
                            });
                        }
                    }
                }

                // A2. Direct structural start of redundant repetition (works even without rhythm)
                if occ_start >= min_out_start && occ_start + 0.40 <= effective_out_end {
                    proposals.push(TimingProposal {
                        out_start: occ_start,
                        in_start,
                        dur: primary_dur,
                        entry_kind: entry.kind,
                        anchor_label: "rep-section-start",
                        priority_tier: rep_tier,
                    });
                    // Also try a shorter clean blend at the repetition start for tempo-mismatched pairs
                    let short_d = 3.0f32.min(occ_dur).min(avail_in);
                    if short_d >= 0.45 && (short_d - primary_dur).abs() >= 1.0 {
                        proposals.push(TimingProposal {
                            out_start: occ_start,
                            in_start,
                            dur: short_d,
                            entry_kind: entry.kind,
                            anchor_label: "rep-short",
                            priority_tier: rep_tier + 1,
                        });
                    }
                }

                // A3. Anchor finishing at `occ_end`
                let end_anchor_start = (occ_end - primary_dur).max(occ_start);
                if end_anchor_start >= min_out_start && occ_end - end_anchor_start >= 0.45 {
                    let d = (occ_end - end_anchor_start).min(avail_in);
                    proposals.push(TimingProposal {
                        out_start: end_anchor_start,
                        in_start,
                        dur: d,
                        entry_kind: entry.kind,
                        anchor_label: "rep-section-end",
                        priority_tier: rep_tier + 1,
                    });
                }
            }

            // =========================================================================
            // GROUP B: Natural end-of-track anchors (beat/downbeat snapped, post-vocal, outro/fade)
            // =========================================================================
            // 1. Beat- & downbeat-snapped anchors aligning Deck B's first beat/downbeat after `in_start`
            if let (Some(ra), Some(_)) = (rhythm_a, rhythm_b) {
                let anchor_min = (effective_out_end - 24.0).max(min_out_start);
                let mut db_added = 0usize;
                for db in ra.downbeats.iter().rev() {
                    if db.time_secs < anchor_min || db.time_secs > effective_out_end - 0.5 {
                        continue;
                    }
                    let snapped_start = db.time_secs - b_db_rel;
                    if snapped_start >= min_out_start && snapped_start < effective_out_end - 0.4 {
                        let avail = (effective_out_end - snapped_start).min(avail_in);
                        let tier = entry_tier_bump + if db_added < 2 { 0 } else { 1 };
                        if let Some(intro) = pre_vocal_from_entry
                            && intro >= 0.45
                            && intro <= avail + 0.15
                        {
                            proposals.push(TimingProposal {
                                out_start: snapped_start,
                                in_start,
                                dur: intro.min(avail),
                                entry_kind: entry.kind,
                                anchor_label: "downbeat+prevocal",
                                priority_tier: tier,
                            });
                            db_added += 1;
                        }
                        proposals.push(TimingProposal {
                            out_start: snapped_start,
                            in_start,
                            dur: avail.min(16.0),
                            entry_kind: entry.kind,
                            anchor_label: "downbeat-aligned",
                            priority_tier: tier,
                        });
                        db_added += 1;
                    }
                    if db_added >= 6 {
                        break;
                    }
                }

                // Beat-snapped triggers near `effective_out_end - dur`
                for (d_idx, &dur) in candidate_durations.iter().enumerate() {
                    let target_start = (effective_out_end - dur).max(min_out_start);
                    let target_a_beat = target_start + b_beat_rel;
                    if let Some(nearest_a) = Self::nearest_beat(ra, target_a_beat) {
                        let snapped = nearest_a - b_beat_rel;
                        if snapped >= min_out_start && snapped + 0.40 <= effective_out_end {
                            let actual_d = dur.min(effective_out_end - snapped).min(avail_in);
                            let tier = entry_tier_bump + if dur <= 1.0 || d_idx == candidate_durations.len() / 2 { 0 } else { 1 };
                            proposals.push(TimingProposal {
                                out_start: snapped,
                                in_start,
                                dur: actual_d,
                                entry_kind: entry.kind,
                                anchor_label: "beat-snapped",
                                priority_tier: tier,
                            });
                        }
                    }
                }
            }

            // 2. Post-vocal tail anchor: start transition cleanly after final outgoing vocal phrase finishes!
            if let Some(voc_a) = out_tl.and_then(|t| t.vocals())
                && let Some(exit) = &voc_a.final_exit
            {
                let tail_start = exit.decay_end_secs;
                if tail_start >= min_out_start && tail_start < effective_out_end - 0.35 {
                    let tail_avail = (effective_out_end - tail_start).min(avail_in);
                    proposals.push(TimingProposal {
                        out_start: tail_start,
                        in_start,
                        dur: tail_avail.min(12.0),
                        entry_kind: entry.kind,
                        anchor_label: "post-vocal-tail",
                        priority_tier: entry_tier_bump,
                    });
                    if let Some(intro) = pre_vocal_from_entry
                        && intro >= 0.45
                        && intro < tail_avail
                    {
                        proposals.push(TimingProposal {
                            out_start: tail_start,
                            in_start,
                            dur: intro,
                            entry_kind: entry.kind,
                            anchor_label: "post-vocal+prevocal",
                            priority_tier: entry_tier_bump,
                        });
                    }
                }
            }

            // 3. Structural / Fade-out / Natural end anchors (including sub-second fades)
            for out_w in &out_windows {
                if out_w.window_type == WindowType::RedundantRepetition {
                    continue; // Already handled with priority in Group A
                }
                let win_end = out_w.end_secs.min(effective_out_end);
                // Anchor at window start (e.g., start of fade-out or outro)
                if out_w.start_secs >= min_out_start && out_w.start_secs < win_end - 0.40 {
                    let w_dur = (win_end - out_w.start_secs).min(16.0).min(avail_in);
                    proposals.push(TimingProposal {
                        out_start: out_w.start_secs,
                        in_start,
                        dur: w_dur,
                        entry_kind: entry.kind,
                        anchor_label: "window-start",
                        priority_tier: entry_tier_bump + 1,
                    });
                }
                // Anchor ending at win_end across candidate durations
                for &dur in &candidate_durations {
                    let out_start = (win_end - dur).max(0.0);
                    if out_start >= min_out_start && win_end - out_start >= 0.35 {
                        let actual_d = (win_end - out_start).min(avail_in);
                        let is_subsecond = actual_d <= 0.90;
                        let is_natural_mid = (actual_d - 4.0).abs() <= 2.0;
                        let tier = if (is_subsecond || is_natural_mid) && (win_end - effective_out_end).abs() < 1.0 {
                            entry_tier_bump
                        } else {
                            entry_tier_bump + 2
                        };
                        proposals.push(TimingProposal {
                            out_start,
                            in_start,
                            dur: actual_d,
                            entry_kind: entry.kind,
                            anchor_label: "window-end",
                            priority_tier: tier,
                        });
                    }
                }
            }
        }

        // Stable sort by priority tier so top anchors from every exit/entry stratum evaluate first
        proposals.sort_by_key(|p| p.priority_tier);

        // Deduplicate closely spaced (out_start, in_start, dur) proposals to maximize search budget diversity
        let mut unique_proposals: Vec<TimingProposal> = Vec::with_capacity(proposals.len());
        for p in proposals {
            if !unique_proposals.iter().any(|u| {
                (u.out_start - p.out_start).abs() < 0.12
                    && (u.in_start - p.in_start).abs() < 0.12
                    && (u.dur - p.dur).abs() < 0.20
            }) {
                unique_proposals.push(p);
            }
        }

        let mut plan_counter = 1u64;

        // Reserve slot(s) for intentional GaplessHandoff so it competes fairly on musical merit
        // (1 slot normally, or 2 slots when a leading-silence-trimmed entry exists and budget allows).
        let has_trimmed_silence_entry = entry_points
            .first()
            .is_some_and(|e| e.timestamp_secs >= 0.25 && matches!(e.kind, IncomingEntryKind::AfterLeadingSilence | IncomingEntryKind::FirstMeaningfulOnset));
        let gapless_slots = if has_trimmed_silence_entry && max_candidates >= 4 { 2 } else { 1 };
        let blend_cap = max_candidates.saturating_sub(gapless_slots);

        for prop in unique_proposals {
            if candidates.len() >= blend_cap {
                break;
            }
            let out_start = prop.out_start;
            let in_start = prop.in_start;
            let out_end = (out_start + prop.dur).min(out_dur_secs);
            let in_end = (in_start + prop.dur).min(in_dur_secs);
            let actual_dur = (out_end - out_start).min(in_end - in_start);
            if actual_dur < 0.35 || out_start < current_out_secs {
                continue;
            }
            if in_start > 0.0 && in_start >= in_dur_secs - 5.0 {
                continue;
            }
            // Keep out_end and in_end duration-locked to actual_dur
            let out_end = out_start + actual_dur;
            let in_end = in_start + actual_dur;

            let alignment = AlignmentEvaluator::evaluate(out_tl, in_tl, out_start, in_start, actual_dur);

            // Evidence-gated candidate style assignment (never falsely label BeatAlignedBlend without measured rhythm!)
            let beat_aligned_ok = alignment.rhythm_available
                && alignment.rhythm_confidence >= 0.40
                && alignment.beat_phase_error_secs <= 0.055
                && alignment.cumulative_drift_beats <= 0.30;
            let downbeat_aligned_ok = beat_aligned_ok
                && alignment.meter_compatible
                && alignment.downbeat_error_secs <= 0.08;

            let styles: &[TransitionStyle] = if actual_dur <= 1.20 {
                &[TransitionStyle::ShortSmoothFade]
            } else if downbeat_aligned_ok && actual_dur >= 2.50 {
                &[
                    TransitionStyle::DownbeatAlignedBlend,
                    TransitionStyle::BeatAlignedBlend,
                    TransitionStyle::VocalAwareHandoff,
                ]
            } else if beat_aligned_ok && actual_dur >= 2.00 {
                &[
                    TransitionStyle::BeatAlignedBlend,
                    TransitionStyle::VocalAwareHandoff,
                    TransitionStyle::EnergyAlignedFade,
                ]
            } else if actual_dur <= 4.50 {
                &[
                    TransitionStyle::ShortSmoothFade,
                    TransitionStyle::EnergyAlignedFade,
                    TransitionStyle::VocalAwareHandoff,
                ]
            } else {
                &[
                    TransitionStyle::EnergyAlignedFade,
                    TransitionStyle::VocalAwareHandoff,
                    TransitionStyle::TempoSynchronizedTransition, // Advisory for Phase 7
                ]
            };

            for &style in styles {
                if candidates.len() >= blend_cap {
                    break;
                }
                let envelope = Self::envelope_for_style(style);
                let plan = Self::build_and_score_plan_with_entry(
                    PlanId(plan_counter),
                    style,
                    envelope,
                    out_start,
                    out_end,
                    in_start,
                    in_end,
                    prop.entry_kind,
                    effective_out_end,
                    is_cold_ending,
                    bpm_a,
                    bpm_b,
                    avg_bpm,
                    prop.anchor_label,
                    context,
                );
                candidates.push(plan);
                plan_counter += 1;
            }
        }

        // Always evaluate intentional GaplessHandoff at effective musical end (10ms anti-click micro-ramp)
        let gap_dur = 0.010f32.min(in_dur_secs);
        let gap_start = (effective_out_end - gap_dur)
            .max(min_out_start)
            .min(out_dur_secs - 0.010)
            .max(0.0);
        let gap_end = (gap_start + gap_dur).min(out_dur_secs);
        if gap_end > gap_start {
            // If a trimmed leading-silence entry exists, evaluate GaplessHandoff at that entry too
            if has_trimmed_silence_entry && candidates.len() < max_candidates {
                let sil_entry = entry_points[0];
                let in_s = sil_entry.timestamp_secs;
                if in_s < in_dur_secs - 5.0 && in_s + gap_dur <= in_dur_secs {
                    let plan = Self::build_and_score_plan_with_entry(
                        PlanId(plan_counter),
                        TransitionStyle::GaplessHandoff,
                        EnvelopeKind::Linear,
                        gap_start,
                        gap_end,
                        in_s,
                        in_s + gap_dur,
                        sil_entry.kind,
                        effective_out_end,
                        is_cold_ending,
                        bpm_a,
                        bpm_b,
                        avg_bpm,
                        "gapless-trimmed-silence",
                        context,
                    );
                    candidates.push(plan);
                    plan_counter += 1;
                }
            }
            if candidates.len() < max_candidates {
                let plan = Self::build_and_score_plan_with_entry(
                    PlanId(plan_counter),
                    TransitionStyle::GaplessHandoff,
                    EnvelopeKind::Linear,
                    gap_start,
                    gap_end,
                    0.0,
                    gap_dur,
                    IncomingEntryKind::TrackStart,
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

    /// Backwards-compatible plan evaluation & scoring entry point.
    /// Infers `IncomingEntryKind` from `incoming_timeline` and `in_start` and delegates to
    /// `build_and_score_plan_with_entry`.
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
        let entry_kind = Self::infer_entry_kind(context.incoming_timeline.as_deref(), in_start, None);
        Self::build_and_score_plan_with_entry(
            plan_id,
            style,
            envelope,
            out_start,
            out_end,
            in_start,
            in_end,
            entry_kind,
            effective_out_end,
            is_cold_ending,
            bpm_a,
            bpm_b,
            avg_bpm,
            anchor_label,
            context,
        )
    }

    /// Evaluates and scores a specific transition timing, incoming entry kind, and style
    /// under `TransitionContext`. Shared by `generate_candidates` and `TransitionPlanner::reevaluate_plan`
    /// so incumbent re-evaluation and new candidate evaluation use the exact same scoring pipeline.
    #[allow(clippy::too_many_arguments)]
    pub fn build_and_score_plan_with_entry(
        plan_id: PlanId,
        style: TransitionStyle,
        envelope: EnvelopeKind,
        out_start: f32,
        out_end: f32,
        in_start: f32,
        in_end: f32,
        incoming_entry_kind: IncomingEntryKind,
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
        let out_dur_secs = context.outgoing_duration_ms as f32 / 1000.0;
        let actual_dur = (out_end - out_start).min(in_end - in_start).max(0.005);

        // Extract outgoing repetition & future-unique-content metrics for this exact window
        let (repetition_family_id, redundancy_confidence, unique_content_risk) =
            Self::outgoing_repetition_metrics(out_tl, out_start, out_end, effective_out_end);

        // Extract incoming intro importance & leading silence metadata
        let incoming_leading_silence_secs = WindowFinder::incoming_leading_silence_secs(in_tl);
        let (intro_importance, intro_confidence) = in_tl
            .and_then(|t| t.structure())
            .and_then(|s| s.repetition.as_ref())
            .map(|r| (r.intro_importance.importance_score, r.intro_importance.confidence))
            .unwrap_or((0.5, 0.0));

        // Evaluate ALL local musical scorers over the ACTUAL proposed windows `(out_start..out_end)` & `(in_start..in_end)`
        let alignment = AlignmentEvaluator::evaluate(out_tl, in_tl, out_start, in_start, actual_dur);
        let harmonic_eval = HarmonicCompatibilityScorer::evaluate_with_envelope(
            out_tl,
            in_tl,
            (out_start, out_end),
            (in_start, in_end),
            envelope,
        );
        let vocal_eval = VocalCompatibilityScorer::evaluate_detailed_with_redundancy(
            out_tl,
            in_tl,
            (out_start, out_end),
            (in_start, in_end),
            envelope,
            harmonic_eval.harmonic_score,
            redundancy_confidence,
        );
        let audible_overlap = EnergyCompatibilityScorer::evaluate_audible_overlap(
            out_tl,
            in_tl,
            (out_start, out_end),
            (in_start, in_end),
            envelope,
        );

        let truncated_outgoing_secs = (effective_out_end - out_end).max(0.0);
        let seq_ctx = SequencingScoringContext {
            audible_overlap,
            truncated_outgoing_secs,
            incoming_skipped_secs: in_start.max(0.0),
            incoming_leading_silence_secs,
            redundancy_confidence,
            unique_content_risk,
            intro_importance,
            intro_confidence,
            incoming_entry_kind,
            duration_secs: actual_dur,
        };
        let scores = TransitionScorer::score_with_sequencing(
            style,
            &vocal_eval,
            &alignment,
            &harmonic_eval,
            &seq_ctx,
            is_cold_ending,
            context,
        );

        let advisory_tempo_plan =
            if alignment.rhythm_available && alignment.bpm_delta > 1.5 && alignment.bpm_delta <= 30.0 {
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
        // Phase 6.3 D-63-09 fix: keep lead_time >= 0.20s unless < 0.30s remains so armed plans
        // don't accidentally sit inside the 150ms replanning lockout margin.
        let remaining_out = (out_dur_secs - current_out_secs).max(0.0);
        let min_lead = if remaining_out < 0.30 { 0.05 } else { 0.20 };
        let lead_time_secs = (out_start - current_out_secs).max(min_lead);
        let output_start_frame =
            context.current_output_frame + (lead_time_secs * context.sample_rate as f32).round() as u64;

        let regime = if style == TransitionStyle::GaplessHandoff {
            VocalRegime::InstrumentalToInstrumental
        } else {
            vocal_eval.regime
        };

        let predicted_overlap = PredictedOverlapMetrics {
            outgoing_pre_gain_rms_db: audible_overlap.outgoing_pre_gain_rms_db,
            incoming_pre_gain_rms_db: audible_overlap.incoming_pre_gain_rms_db,
            predicted_post_gain_overlap_secs: audible_overlap.predicted_post_gain_overlap_secs,
            energy_dip_db: audible_overlap.energy_dip_db,
            gain_buildup_db: audible_overlap.gain_buildup_db,
            outgoing_skipped_secs: (out_dur_secs - out_end).max(0.0),
            incoming_skipped_secs: in_start.max(0.0),
            repetition_family_id,
            redundancy_confidence,
            unique_content_risk,
            intro_importance,
            incoming_entry_kind,
        };

        let rationale = format!(
            "{} [{}|{}]: dur={:.2}s, in={:.2}s, phase_err={:.3}s, drift={:.2}b, vocal={:?}, harm={:.2}, aud_ov={:.2}s, red={:.2}, risk={:.2}, score={:.2}",
            style.as_str(),
            anchor_label,
            incoming_entry_kind.as_str(),
            actual_dur,
            in_start,
            alignment.beat_phase_error_secs,
            alignment.cumulative_drift_beats,
            regime,
            harmonic_eval.harmonic_score,
            audible_overlap.predicted_post_gain_overlap_secs,
            redundancy_confidence,
            unique_content_risk,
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
            predicted_overlap,
            rationale,
        }
    }

    /// Infers `IncomingEntryKind` for a given `in_start` timestamp and optional incumbent hint.
    pub fn infer_entry_kind(
        in_tl: Option<&FeatureTimeline>,
        in_start: f32,
        hint: Option<IncomingEntryKind>,
    ) -> IncomingEntryKind {
        if in_start <= 0.05 {
            return IncomingEntryKind::TrackStart;
        }
        if let Some(intro) = in_tl
            .and_then(|t| t.structure())
            .and_then(|s| s.repetition.as_ref())
            .map(|r| &r.intro_importance)
            && let Some(cand) = intro
                .recommended_entry_candidates
                .iter()
                .find(|c| (c.timestamp_secs - in_start).abs() <= 0.20)
        {
            return cand.kind;
        }
        let sil = WindowFinder::incoming_leading_silence_secs(in_tl);
        if sil >= 0.25 && (in_start - sil).abs() <= 0.35 {
            return IncomingEntryKind::AfterLeadingSilence;
        }
        hint.unwrap_or(IncomingEntryKind::IntroPhraseBoundary)
    }

    /// Fold `bpm_b` into `bpm_a`'s octave (half/double-time aware, REV-17a) so 70 BPM <-> 140 BPM
    /// averages cleanly instead of producing a corrupted 105 BPM grid.
    pub(crate) fn fold_bpm_octave(bpm_a: f32, bpm_b: f32) -> f32 {
        if !bpm_a.is_finite() || !bpm_b.is_finite() || bpm_a <= 1.0 || bpm_b <= 1.0 {
            return bpm_b;
        }
        let candidates = [bpm_b, bpm_b * 0.5, bpm_b * 2.0];
        candidates
            .into_iter()
            .min_by(|x, y| {
                (x - bpm_a)
                    .abs()
                    .partial_cmp(&(y - bpm_a).abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .unwrap_or(bpm_b)
    }

    /// Computes `(repetition_family_id, redundancy_confidence, unique_content_risk)` for an outgoing window,
    /// including defense-in-depth checks against any later unique or high-importance section after `out_end`.
    fn outgoing_repetition_metrics(
        out_tl: Option<&FeatureTimeline>,
        out_start: f32,
        out_end: f32,
        effective_out_end: f32,
    ) -> (Option<u32>, f32, f32) {
        let Some(tl) = out_tl else {
            return (None, 0.0, 0.0);
        };
        let Some(rep) = tl.structure().and_then(|s| s.repetition.as_ref()) else {
            return (None, 0.0, 0.0);
        };

        let win_dur = (out_end - out_start).max(0.01);
        let mut best_occ: Option<(f32, f32, u32, f32, f32)> = None; // (overlap, occ_dur, family_id, redundancy, risk)

        for fam in &rep.families {
            if matches!(
                fam.kind,
                RepetitionSectionKind::VerseLike
                    | RepetitionSectionKind::Intro
                    | RepetitionSectionKind::BridgeOrUnique
            ) {
                continue;
            }
            for occ in &fam.occurrences {
                let ov_start = out_start.max(occ.start_secs);
                let ov_end = out_end.min(occ.end_secs);
                let ov = (ov_end - ov_start).max(0.0);
                if ov > 0.0 {
                    let better = best_occ.is_none_or(|(prev_ov, _, _, _, _)| ov > prev_ov);
                    if better {
                        let eligible_occ = occ.occurrence_index >= 3
                            || (occ.occurrence_index >= 2
                                && matches!(
                                    fam.kind,
                                    RepetitionSectionKind::FadeOutRepetition | RepetitionSectionKind::InstrumentalLoop
                                ));
                        let red = if eligible_occ {
                            occ.redundancy_likelihood
                        } else {
                            0.0
                        };
                        let occ_dur = (occ.end_secs - occ.start_secs).max(0.5);
                        best_occ = Some((ov, occ_dur, occ.family_id, red, occ.future_unique_content_risk));
                    }
                }
            }
        }

        // REV-13: Require substantial fractional overlap (>= 35% of min(win_dur, occ_dur))
        // instead of `win_dur.min(1.0)` which allowed a 0.25s edge touch to mark a 12s window redundant.
        let (family_id, mut redundancy, mut unique_risk) = match best_occ {
            Some((ov, occ_dur, fid, red, risk)) if ov >= 0.35 * win_dur.min(occ_dur) => (Some(fid), red, risk),
            Some((_, _, fid, _, risk)) => (Some(fid), 0.0, risk),
            None => (None, 0.0, 0.0),
        };

        // Defense-in-depth future unique-content protection whenever exiting meaningfully before track end
        if effective_out_end - out_end > 4.0 {
            for fam in &rep.families {
                for later in &fam.occurrences {
                    if later.start_secs < out_end - 0.50 {
                        continue;
                    }
                    let is_unique_body = later.known_occurrence_count == 1
                        && !matches!(fam.kind, RepetitionSectionKind::Outro | RepetitionSectionKind::Intro);
                    if is_unique_body || later.musical_importance >= 0.72 {
                        let r = (0.75 + 0.20 * later.musical_importance).clamp(0.75, 0.98);
                        unique_risk = unique_risk.max(r);
                    }
                }
            }

            if rep.coverage_completeness < 0.70 && tl.coverage_ratio(out_end, effective_out_end) < 0.70 {
                unique_risk = unique_risk.max(0.75);
            }

            if unique_risk >= 0.45 {
                redundancy = (redundancy * (1.0 - unique_risk)).clamp(0.0, 1.0);
            }
        }

        (family_id, redundancy.clamp(0.0, 1.0), unique_risk.clamp(0.0, 1.0))
    }

    fn first_beat_at_or_after(rb: &RhythmAnalysis, in_start: f32) -> f32 {
        rb.beats
            .iter()
            .find(|b| !b.is_inferred && b.time_secs >= in_start - 0.005)
            .or_else(|| rb.beats.iter().find(|b| b.time_secs >= in_start - 0.005))
            .or_else(|| rb.beats.iter().find(|b| !b.is_inferred))
            .or_else(|| rb.beats.first())
            .map(|b| b.time_secs)
            .unwrap_or(in_start)
    }

    fn first_downbeat_at_or_after(rb: &RhythmAnalysis, in_start: f32) -> Option<f32> {
        rb.downbeats
            .iter()
            .find(|d| d.time_secs >= in_start - 0.005)
            .or_else(|| rb.downbeats.first())
            .map(|d| d.time_secs)
    }

    fn nearest_beat(ra: &RhythmAnalysis, target_time: f32) -> Option<f32> {
        ra.beats
            .iter()
            .filter(|b| !b.is_inferred || ra.beats.len() < 8)
            .min_by(|x, y| {
                (x.time_secs - target_time)
                    .abs()
                    .partial_cmp(&(y.time_secs - target_time).abs())
                    .unwrap_or(Ordering::Equal)
            })
            .map(|b| b.time_secs)
    }
}
