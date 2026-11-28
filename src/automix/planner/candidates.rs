//! Generation of candidate transition plans up to the search budget cap.

use crate::automix::planner::alignment::AlignmentEvaluator;
use crate::automix::planner::context::TransitionContext;
use crate::automix::planner::duration::DurationSelector;
use crate::automix::planner::energy::EnergyCompatibilityScorer;
use crate::automix::planner::harmony::HarmonicCompatibilityScorer;
use crate::automix::planner::scoring::TransitionScorer;
use crate::automix::planner::styles::TransitionStyle;
use crate::automix::planner::types::{AdvisoryTempoPlan, PlanId, PlanStatus, TransitionPlan};
use crate::automix::planner::vocals::VocalCompatibilityScorer;
use crate::automix::planner::windows::WindowFinder;
use crate::automix::{DeckId, EnvelopeKind};

/// Candidate plan generator.
pub struct CandidateGenerator;

impl CandidateGenerator {
    /// Generates candidate transition plans up to the specified search budget.
    pub fn generate_candidates(context: &TransitionContext) -> Vec<TransitionPlan> {
        let max_candidates = context.search_budget.max_candidates();
        let mut candidates = Vec::with_capacity(max_candidates);

        let out_dur_secs = context.outgoing_duration_ms as f32 / 1000.0;
        let in_dur_secs = context.incoming_duration_ms as f32 / 1000.0;

        if out_dur_secs <= 1.0 || in_dur_secs <= 1.0 {
            return candidates;
        }

        let out_windows = WindowFinder::find_outgoing_windows(context.outgoing_timeline.as_deref(), out_dur_secs);
        let in_windows = WindowFinder::find_incoming_windows(context.incoming_timeline.as_deref(), in_dur_secs);

        let bpm_a = context
            .outgoing_timeline
            .as_deref()
            .and_then(|t| t.rhythm())
            .map(|r| r.primary_bpm);
        let bpm_b = context
            .incoming_timeline
            .as_deref()
            .and_then(|t| t.rhythm())
            .map(|r| r.primary_bpm);

        let avg_bpm = match (bpm_a, bpm_b) {
            (Some(a), Some(b)) => Some((a + b) * 0.50),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        let candidate_durations = DurationSelector::select_durations(avg_bpm, 16.0);

        let mut plan_counter = 1u64;

        // Iterate over discovered exit and entry windows
        for out_w in &out_windows {
            for in_w in &in_windows {
                for &dur in &candidate_durations {
                    if candidates.len() >= max_candidates {
                        return candidates;
                    }

                    // Proposed overlap endpoints
                    let out_end = out_w.end_secs.min(out_dur_secs);
                    let out_start = (out_end - dur).max(0.0);
                    let in_start = in_w.start_secs;
                    let in_end = (in_start + dur).min(in_dur_secs);
                    let actual_dur = (out_end - out_start).min(in_end - in_start);

                    let current_out_secs = context.current_outgoing_source_ms as f32 / 1000.0;
                    if actual_dur < 1.00 || out_start < current_out_secs {
                        continue;
                    }

                    // Evaluate alignment & musical dimensions
                    let alignment = AlignmentEvaluator::evaluate(
                        context.outgoing_timeline.as_deref(),
                        context.incoming_timeline.as_deref(),
                        out_start,
                        in_start,
                        actual_dur,
                    );

                    let (regime, vocal_score) = VocalCompatibilityScorer::evaluate(
                        context.outgoing_timeline.as_deref(),
                        context.incoming_timeline.as_deref(),
                        (out_start, out_end),
                        (in_start, in_end),
                    );

                    let (harmonic_score, bass_score, _) = HarmonicCompatibilityScorer::evaluate(
                        context.outgoing_timeline.as_deref(),
                        context.incoming_timeline.as_deref(),
                        (out_start, out_end),
                        (in_start, in_end),
                    );

                    let (energy_score, loudness_score) = EnergyCompatibilityScorer::evaluate(
                        context.outgoing_timeline.as_deref(),
                        context.incoming_timeline.as_deref(),
                        (out_start, out_end),
                        (in_start, in_end),
                    );

                    // Candidate styles for this timing
                    let styles = if actual_dur <= 2.50 {
                        vec![TransitionStyle::ShortSmoothFade]
                    } else if actual_dur <= 5.00 {
                        vec![TransitionStyle::ShortSmoothFade, TransitionStyle::EnergyAlignedFade]
                    } else if alignment.cumulative_drift_beats <= 0.25 {
                        vec![
                            TransitionStyle::BeatAlignedBlend,
                            TransitionStyle::DownbeatAlignedBlend,
                            TransitionStyle::PhraseAlignedBlend,
                            TransitionStyle::VocalAwareHandoff,
                            TransitionStyle::InstrumentalBedBlend,
                        ]
                    } else {
                        // High tempo drift at native speed: advise tempo-sync or use energy fade
                        vec![
                            TransitionStyle::EnergyAlignedFade,
                            TransitionStyle::ShortSmoothFade,
                            TransitionStyle::TempoSynchronizedTransition, // Advisory
                        ]
                    };

                    for style in styles {
                        if candidates.len() >= max_candidates {
                            return candidates;
                        }

                        let scores = TransitionScorer::score(
                            style,
                            regime,
                            &alignment,
                            vocal_score,
                            harmonic_score,
                            bass_score,
                            energy_score,
                            loudness_score,
                            context,
                        );

                        // Advisory tempo plan for Phase 7 if BPM delta is significant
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

                        let output_dur_frames = (actual_dur * context.sample_rate as f32) as u64;
                        // Calculate output start frame relative to outgoing track remaining position
                        let current_out_secs = context.current_outgoing_source_ms as f32 / 1000.0;
                        let lead_time_secs = (out_start - current_out_secs).max(0.05);
                        let output_start_frame = context.current_output_frame
                            + (lead_time_secs * context.sample_rate as f32) as u64;

                        let envelope = match style {
                            TransitionStyle::GaplessHandoff => EnvelopeKind::Linear,
                            TransitionStyle::ShortSmoothFade => EnvelopeKind::SmoothFadeIn,
                            _ => EnvelopeKind::EqualPower,
                        };

                        let rationale = format!(
                            "{}: dur={:.1}s, vocal_regime={:?}, score={:.2}",
                            style.as_str(),
                            actual_dur,
                            regime,
                            scores.overall_score
                        );

                        candidates.push(TransitionPlan {
                            plan_id: PlanId(plan_counter),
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
                        });

                        plan_counter += 1;
                    }
                }
            }
        }

        candidates
    }
}
