//! Deterministic candidate selection with tie-breaking.

use crate::automix::planner::constraints::ConstraintValidator;
use crate::automix::planner::context::TransitionContext;
use crate::automix::planner::types::TransitionPlan;

/// Selects the optimal executable transition plan from generated candidates.
pub struct CandidateSelector;

impl CandidateSelector {
    /// Selects the best valid, executable transition plan.
    pub fn select_best(
        mut candidates: Vec<TransitionPlan>,
        context: &TransitionContext,
    ) -> Option<TransitionPlan> {
        // 1. Filter strictly by hard physical and execution constraints
        candidates.retain(|plan| ConstraintValidator::validate(plan, context).is_ok());

        // 2. Filter to currently executable plans (supported by Phase 1-5 engine)
        candidates.retain(|plan| plan.is_currently_executable());

        if candidates.is_empty() {
            return None;
        }

        // 3. Sort descending by composite overall score
        candidates.sort_by(|a, b| {
            b.scores
                .overall_score
                .partial_cmp(&a.scores.overall_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        // 4. Deterministic tie-breaking: if top two candidates have nearly identical scores (delta < 0.02),
        // if one has high tempo drift (> 0.35 beats), prefer the shorter/simpler style to avoid audible drift.
        // Otherwise, prefer the richer musical blend.
        if candidates.len() >= 2 {
            let score_top = candidates[0].scores.overall_score;
            let score_second = candidates[1].scores.overall_score;

            if (score_top - score_second).abs() < 0.02
                && candidates[0].alignment.cumulative_drift_beats > 0.35
                && candidates[1].duration_secs < candidates[0].duration_secs
            {
                return Some(candidates.remove(1));
            }
        }

        candidates.into_iter().next()
    }
}
