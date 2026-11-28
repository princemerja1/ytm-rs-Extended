//! Human-readable diagnostic breakdown, candidate comparison, and dry-run reporting.

use crate::automix::planner::types::TransitionPlan;

/// Formats human-readable diagnostic reports for transition plans.
pub struct PlannerDiagnostics;

impl PlannerDiagnostics {
    /// Formats a complete single-line summary of a transition plan.
    pub fn format_summary(plan: &TransitionPlan) -> String {
        format!(
            "[{}] Style: {} | Dur: {:.2}s | Scores: [Rhythm: {:.2}, Phrase: {:.2}, Vocal: {:.2}, Harm: {:.2}, Bass: {:.2}, Energy: {:.2}] -> Overall: {:.2} | Timing: Out[{:.1}s..{:.1}s] In[{:.1}s..{:.1}s] | Rationale: {}",
            if plan.is_currently_executable() { "EXECUTABLE" } else { "ADVISORY" },
            plan.style.as_str(),
            plan.duration_secs,
            plan.scores.rhythm_score,
            plan.scores.phrase_score,
            plan.scores.vocal_score,
            plan.scores.harmonic_score,
            plan.scores.bass_score,
            plan.scores.energy_score,
            plan.scores.overall_score,
            plan.outgoing_start_secs,
            plan.outgoing_end_secs,
            plan.incoming_start_secs,
            plan.incoming_end_secs,
            plan.rationale
        )
    }

    /// Formats a multi-line diagnostic inspection report.
    pub fn format_inspection(plan: &TransitionPlan) -> String {
        let mut out = String::with_capacity(512);
        out.push_str("=== AUTO MIX TRANSITION PLAN DIAGNOSTICS ===\n");
        out.push_str(&format!("Plan ID: {:?} | Status: {:?}\n", plan.plan_id, plan.status));
        out.push_str(&format!("Style: {} (Executable: {})\n", plan.style.as_str(), plan.is_currently_executable()));
        out.push_str(&format!("Vocal Regime: {}\n", plan.vocal_regime.as_str()));
        out.push_str(&format!("Overlap Duration: {:.2} seconds ({:?} envelope)\n", plan.duration_secs, plan.envelope));
        out.push_str(&format!("Outgoing Source: {:.2}s -> {:.2}s\n", plan.outgoing_start_secs, plan.outgoing_end_secs));
        out.push_str(&format!("Incoming Source: {:.2}s -> {:.2}s\n", plan.incoming_start_secs, plan.incoming_end_secs));
        out.push_str(&format!("Output Clock: frame {} for {} frames\n", plan.output_start_frame, plan.output_duration_frames));
        out.push_str(&format!("Alignment: Beat error: {:.3}s, Downbeat error: {:.3}s, Cumulative drift: {:.2} beats, BPM delta: {:.1}\n",
            plan.alignment.beat_phase_error_secs,
            plan.alignment.downbeat_error_secs,
            plan.alignment.cumulative_drift_beats,
            plan.alignment.bpm_delta
        ));
        out.push_str(&format!("Scores: Rhythm={:.2}, Phrase={:.2}, Vocal={:.2}, Harm={:.2}, Bass={:.2}, Energy={:.2}, Natural={:.2}\n",
            plan.scores.rhythm_score,
            plan.scores.phrase_score,
            plan.scores.vocal_score,
            plan.scores.harmonic_score,
            plan.scores.bass_score,
            plan.scores.energy_score,
            plan.scores.naturalness_score
        ));
        out.push_str(&format!("Composite Score: {:.2} (Confidence: {:.2})\n", plan.scores.overall_score, plan.scores.confidence));
        if let Some(tempo_plan) = &plan.advisory_tempo_plan {
            out.push_str(&format!("Advisory Tempo Stretch: target={:.1} BPM, ratio={:.3}, deck={:?}, artifact_risk={:.2}\n",
                tempo_plan.target_bpm,
                tempo_plan.stretch_ratio,
                tempo_plan.stretch_deck,
                tempo_plan.artifact_risk
            ));
        }
        out.push_str(&format!("Rationale: {}\n", plan.rationale));
        out.push_str("============================================");
        out
    }
}
