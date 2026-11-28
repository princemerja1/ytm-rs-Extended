//! Phase 6 Intelligent Transition Planner subsystem.
//!
//! Synthesizes musical features from Phases 2-5 (beats, downbeats, musical phrases,
//! vocal activity, harmonic key, chord progression, and energy trajectories) to discover,
//! score, and select optimal, music-dependent DJ transition plans.

pub mod alignment;
pub mod candidates;
pub mod confidence;
pub mod constraints;
pub mod context;
pub mod diagnostics;
pub mod duration;
pub mod energy;
pub mod fallback;
pub mod harmony;
pub mod scoring;
pub mod selection;
pub mod styles;
pub mod types;
pub mod vocals;
pub mod windows;

#[cfg(test)]
pub mod tests;

use crate::automix::planner::candidates::CandidateGenerator;
use crate::automix::planner::context::TransitionContext;
use crate::automix::planner::fallback::FallbackPlanner;
use crate::automix::planner::selection::CandidateSelector;
use crate::automix::planner::types::TransitionPlan;

/// Coordinator of intelligent transition planning.
#[derive(Default)]
pub struct TransitionPlanner;

impl TransitionPlanner {
    pub fn new() -> Self {
        Self
    }

    /// Re-evaluates an existing incumbent plan using newly arrived musical features in `context`,
    /// ensuring fair apple-to-apple comparison between the incumbent and replacement candidates.
    pub fn reevaluate_plan(&self, incumbent: &TransitionPlan, context: &TransitionContext) -> TransitionPlan {
        let out_dur_secs = context.outgoing_duration_ms as f32 / 1000.0;
        let out_tl = context.outgoing_timeline.as_deref();
        let in_tl = context.incoming_timeline.as_deref();
        let effective_out_end = windows::WindowFinder::effective_outgoing_end(out_tl, out_dur_secs);
        let is_cold_ending = out_tl
            .and_then(|t| t.boundaries())
            .is_some_and(|b| b.fade_out_secs < 0.8 && b.lead_out_silence_secs >= 0.35);
        let bpm_a = out_tl.and_then(|t| t.rhythm()).filter(|r| r.confidence.is_rhythmic).map(|r| r.primary_bpm);
        let bpm_b = in_tl.and_then(|t| t.rhythm()).filter(|r| r.confidence.is_rhythmic).map(|r| r.primary_bpm);
        let avg_bpm = match (bpm_a, bpm_b) {
            (Some(a), Some(b)) => Some((a + b) * 0.50),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        let mut reeval = CandidateGenerator::build_and_score_plan(
            incumbent.plan_id,
            incumbent.style,
            incumbent.envelope,
            incumbent.outgoing_start_secs,
            incumbent.outgoing_end_secs,
            incumbent.incoming_start_secs,
            incumbent.incoming_end_secs,
            effective_out_end,
            is_cold_ending,
            bpm_a,
            bpm_b,
            avg_bpm,
            "incumbent-reeval",
            context,
        );
        // Preserve original armed output start frame so re-evaluation doesn't jitter clock anchors
        reeval.output_start_frame = incumbent.output_start_frame;
        if constraints::ConstraintValidator::validate(&reeval, context).is_err() {
            reeval.scores.feasibility_score = 0.0;
            reeval.status = types::PlanStatus::Cancelled;
        }
        reeval
    }

    /// Plans a music-dependent transition for the given contextual conditions.
    ///
    /// Evaluates candidate opportunities, scores all musical dimensions, enforces
    /// hard execution constraints, and selects the optimal plan or clean fallback.
    pub fn plan(&self, context: &TransitionContext) -> TransitionPlan {
        // 1. Generate bounded candidate plans
        let mut candidates = CandidateGenerator::generate_candidates(context);

        // Sort descending for clean top-5 diagnostic reporting
        candidates.sort_by(|a, b| {
            b.scores
                .overall_score
                .partial_cmp(&a.scores.overall_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        log::info!(
            "automix: [PLANNER_EVAL] Evaluated {} candidates (out_gen={}, in_gen={}, out_pos={:.1}s/{:.1}s, in_dur={:.1}s, budget={:?})",
            candidates.len(),
            context.outgoing_generation,
            context.incoming_generation,
            context.current_outgoing_source_ms as f32 / 1000.0,
            context.outgoing_duration_ms as f32 / 1000.0,
            context.incoming_duration_ms as f32 / 1000.0,
            context.search_budget
        );

        for (idx, cand) in candidates
            .iter()
            .filter(|c| constraints::ConstraintValidator::validate(c, context).is_ok() && c.is_currently_executable())
            .take(5)
            .enumerate()
        {
            log::info!("automix: [CANDIDATE #{}] {}", idx + 1, diagnostics::PlannerDiagnostics::format_summary(cand));
        }

        // 2. Select the optimal executable candidate
        if let Some(best) = CandidateSelector::select_best(candidates, context) {
            log::info!(
                "automix: [SELECTED_PLAN] style={}, dur={:.2}s, score={:.2} | rationale: {}",
                best.style.as_str(),
                best.duration_secs,
                best.scores.overall_score,
                best.rationale
            );
            return best;
        }

        // 3. If no candidate satisfied constraints or execution requirements, fallback cleanly
        let fallback = FallbackPlanner::create_fallback(context, "No candidate met constraints; using safe fallback");
        log::warn!(
            "automix: [FALLBACK_PLAN] style={}, dur={:.2}s | rationale: {}",
            fallback.style.as_str(),
            fallback.duration_secs,
            fallback.rationale
        );
        fallback
    }
}
