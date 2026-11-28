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

        // 2. Select the optimal executable candidate
        if let Some(best) = CandidateSelector::select_best(candidates, context) {
            return best;
        }

        // 3. If no candidate satisfied constraints or execution requirements, fallback cleanly
        FallbackPlanner::create_fallback(context, "No candidate met constraints; using safe fallback")
    }
}
