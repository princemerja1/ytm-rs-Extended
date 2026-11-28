//! Evidence confidence and coverage weighting.

use crate::automix::planner::context::TransitionContext;

/// Evaluator of statistical confidence and feature evidence coverage.
pub struct ConfidenceEvaluator;

impl ConfidenceEvaluator {
    /// Evaluates overall confidence and evidence coverage across proposed transition overlap.
    pub fn evaluate(context: &TransitionContext) -> (f32, f32) {
        let coverage = context.overall_evidence_coverage();

        let mut conf_sum = 0.0f32;
        let mut conf_count = 0.0f32;

        if let Some(tl_a) = &context.outgoing_timeline {
            if let Some(r) = tl_a.rhythm() {
                conf_sum += r.confidence.composite();
                conf_count += 1.0;
            }
            if let Some(v) = tl_a.vocals() {
                conf_sum += v.confidence.overall_confidence;
                conf_count += 1.0;
            }
            if let Some(s) = tl_a.structure() {
                conf_sum += s.overall_confidence;
                conf_count += 1.0;
            }
            if let Some(h) = tl_a.harmony() {
                conf_sum += h.confidence.overall_confidence;
                conf_count += 1.0;
            }
        }

        if let Some(tl_b) = &context.incoming_timeline {
            if let Some(r) = tl_b.rhythm() {
                conf_sum += r.confidence.composite();
                conf_count += 1.0;
            }
            if let Some(v) = tl_b.vocals() {
                conf_sum += v.confidence.overall_confidence;
                conf_count += 1.0;
            }
            if let Some(s) = tl_b.structure() {
                conf_sum += s.overall_confidence;
                conf_count += 1.0;
            }
            if let Some(h) = tl_b.harmony() {
                conf_sum += h.confidence.overall_confidence;
                conf_count += 1.0;
            }
        }

        let mean_conf = if conf_count > 0.0 {
            conf_sum / conf_count
        } else {
            0.50
        };

        // Final confidence scales with both feature reliability and evidence completeness
        let overall_confidence = (mean_conf * 0.70 + coverage * 0.30).clamp(0.10, 1.0);

        (overall_confidence, coverage)
    }
}
