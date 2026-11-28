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

        // 3. Deterministic sort descending by composite overall score, breaking ties by higher confidence
        candidates.sort_by(|a, b| {
            b.scores
                .overall_score
                .partial_cmp(&a.scores.overall_score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| {
                    b.scores
                        .confidence
                        .partial_cmp(&a.scores.confidence)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        });

        candidates.into_iter().next()
    }
}
