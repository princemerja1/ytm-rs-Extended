//! Fallback hierarchy for degraded, tight, or failed transition conditions.

use crate::automix::planner::context::{BufferHealth, TransitionContext};
use crate::automix::planner::styles::{ExecutionCapabilities, TransitionStyle};
use crate::automix::planner::types::{
    AlignmentMetrics, PlanId, PlanStatus, TransitionPlan, TransitionScoreDecomposition, VocalRegime,
};
use crate::automix::EnvelopeKind;

/// Fallback planner enforcing safe degradation hierarchy.
pub struct FallbackPlanner;

impl FallbackPlanner {
    /// Constructs a safe fallback plan according to the 5-level hierarchy:
    /// 1. Energy-aligned fade (2.0 - 4.0s)
    /// 2. Short smooth fade (1.0 - 2.0s)
    /// 3. Near-gapless handoff (0.25 - 0.50s)
    pub fn create_fallback(context: &TransitionContext, reason: &'static str) -> TransitionPlan {
        let out_dur_secs = context.outgoing_duration_ms as f32 / 1000.0;
        let in_dur_secs = context.incoming_duration_ms as f32 / 1000.0;

        let cur_out_secs = context.current_outgoing_source_ms as f32 / 1000.0;
        let remaining_secs = (out_dur_secs - cur_out_secs).max(0.10);

        // Select fallback style and duration based on buffer health and remaining time
        let (style, dur_secs, envelope) = if matches!(context.buffer_health, BufferHealth::Starved)
            || remaining_secs < 1.0
            || in_dur_secs < 2.0
        {
            // Level 3: Instantaneous direct handoff with anti-click micro-ramp (<= 10ms)
            (TransitionStyle::GaplessHandoff, 0.01f32.min(remaining_secs), EnvelopeKind::Linear)
        } else if matches!(context.buffer_health, BufferHealth::Marginal) || remaining_secs < 3.0 {
            // Level 2: Short smooth fade
            (TransitionStyle::ShortSmoothFade, 1.50f32.min(remaining_secs), EnvelopeKind::SmoothFadeIn)
        } else {
            // Level 1: Energy-aligned standard fade
            (TransitionStyle::EnergyAlignedFade, 3.00f32.min(remaining_secs), EnvelopeKind::EqualPower)
        };

        let out_end = out_dur_secs;
        let out_start = (out_end - dur_secs).max(0.0);
        let in_start = 0.0;
        let in_end = dur_secs.min(in_dur_secs);
        let actual_dur = (out_end - out_start).min(in_end - in_start).max(0.01);

        let dur_frames = (actual_dur * context.sample_rate as f32) as u64;
        let lead_secs = (out_start - cur_out_secs).max(0.05);
        let output_start_frame = context.current_output_frame + (lead_secs * context.sample_rate as f32) as u64;

        let has_evidence = context.outgoing_timeline.is_some() || context.incoming_timeline.is_some();

        TransitionPlan {
            plan_id: PlanId(0),
            outgoing_generation: context.outgoing_generation,
            incoming_generation: context.incoming_generation,
            outgoing_start_secs: out_start,
            outgoing_end_secs: out_end,
            incoming_start_secs: in_start,
            incoming_end_secs: in_end,
            output_start_frame,
            output_duration_frames: dur_frames,
            duration_secs: actual_dur,
            style,
            vocal_regime: if has_evidence { VocalRegime::InstrumentalToInstrumental } else { VocalRegime::Ambiguous },
            alignment: AlignmentMetrics::default(),
            advisory_tempo_plan: None,
            envelope,
            scores: TransitionScoreDecomposition {
                rhythm_score: 0.50,
                phrase_score: 0.50,
                vocal_score: 0.50,
                harmonic_score: 0.50,
                bass_score: 0.50,
                energy_score: if has_evidence { 0.58 } else { 0.50 },
                loudness_score: if has_evidence { 0.62 } else { 0.50 },
                naturalness_score: match style {
                    TransitionStyle::GaplessHandoff => 0.45,
                    TransitionStyle::ShortSmoothFade => 0.58,
                    _ => 0.62,
                },
                confidence: if has_evidence { 0.30 } else { 0.15 },
                feasibility_score: 1.00,
                overall_score: match style {
                    TransitionStyle::GaplessHandoff => 0.45,
                    TransitionStyle::ShortSmoothFade => 0.54,
                    _ => 0.56,
                },
            },
            required_capabilities: ExecutionCapabilities::phase1_5_baseline(),
            status: PlanStatus::Fallback,
            predicted_overlap: Default::default(),
            rationale: format!("Fallback plan: {}", reason),
        }
    }
}
