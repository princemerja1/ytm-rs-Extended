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

    /// Plans a music-dependent transition for the given contextual conditions.
    ///
    /// Evaluates candidate opportunities, scores all musical dimensions, enforces
    /// hard execution constraints, and selects the optimal plan or clean fallback.
    pub fn plan(&self, context: &TransitionContext) -> TransitionPlan {
        // 1. Generate bounded candidate plans
        let candidates = CandidateGenerator::generate_candidates(context);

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

        for (idx, cand) in candidates.iter().take(5).enumerate() {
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
