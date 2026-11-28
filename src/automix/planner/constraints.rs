//! Hard constraint verification for candidate transition plans.
//!
//! Enforces physical and execution preconditions:
//! - Valid generations
//! - Positive, non-zero timestamps and durations
//! - Playback buffer health and preparation deadlines
//! - Supported execution capabilities

use crate::automix::planner::context::{BufferHealth, TransitionContext};
use crate::automix::planner::types::TransitionPlan;

/// Reason a candidate transition plan was rejected by hard constraints.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ConstraintRejection {
    InvalidTimestamps,
    ZeroOrNegativeDuration,
    DurationExceedsSource,
    BufferStarvation,
    MissedPreparationDeadline,
    UnsupportedCapability,
    GenerationMismatch,
}

impl ConstraintRejection {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::InvalidTimestamps => "Invalid or non-monotonic timestamps",
            Self::ZeroOrNegativeDuration => "Zero or negative overlap duration",
            Self::DurationExceedsSource => "Overlap duration exceeds available source audio",
            Self::BufferStarvation => "Playback buffer starved / insufficient fill",
            Self::MissedPreparationDeadline => "Preparation deadline exceeded",
            Self::UnsupportedCapability => "Requires capability not yet supported by executor",
            Self::GenerationMismatch => "Track generation does not match current queue",
        }
    }
}

/// Hard constraint validator.
pub struct ConstraintValidator;

impl ConstraintValidator {
    /// Validates a proposed plan against hard physical and execution constraints.
    pub fn validate(
        plan: &TransitionPlan,
        context: &TransitionContext,
    ) -> Result<(), ConstraintRejection> {
        // 1. Generation check
        if plan.outgoing_generation != context.outgoing_generation
            || plan.incoming_generation != context.incoming_generation
        {
            return Err(ConstraintRejection::GenerationMismatch);
        }

        // 2. Timestamps and duration checks (allow intentional GaplessHandoff >= 5ms micro-ramp and sub-second transitions)
        let min_dur = if plan.style == crate::automix::planner::styles::TransitionStyle::GaplessHandoff {
            0.005
        } else {
            0.20
        };
        if plan.duration_secs < min_dur || plan.output_duration_frames == 0 {
            return Err(ConstraintRejection::ZeroOrNegativeDuration);
        }

        if plan.outgoing_start_secs < 0.0
            || plan.incoming_start_secs < 0.0
            || plan.outgoing_start_secs >= plan.outgoing_end_secs
            || plan.incoming_start_secs >= plan.incoming_end_secs
        {
            return Err(ConstraintRejection::InvalidTimestamps);
        }

        let out_dur_secs = context.outgoing_duration_ms as f32 / 1000.0;
        let in_dur_secs = context.incoming_duration_ms as f32 / 1000.0;

        // Nonzero incoming entry points must leave at least 5.0s of incoming track audio remaining
        if plan.incoming_start_secs > 0.0 && plan.incoming_start_secs >= in_dur_secs - 5.0 {
            return Err(ConstraintRejection::InvalidTimestamps);
        }

        if plan.outgoing_end_secs > out_dur_secs + 0.10 || plan.incoming_end_secs > in_dur_secs + 0.10 {
            return Err(ConstraintRejection::DurationExceedsSource);
        }

        // 2b. Preparation deadline enforcement (REV-17b): reject plans already in the past.
        let cur_out_secs = context.current_outgoing_source_ms as f32 / 1000.0;
        if plan.output_start_frame < context.current_output_frame
            || plan.outgoing_end_secs <= cur_out_secs + 0.05
        {
            return Err(ConstraintRejection::MissedPreparationDeadline);
        }

        // 3. Playback buffer health check: if buffer is starved, only instantaneous GaplessHandoff is allowed
        if matches!(context.buffer_health, BufferHealth::Starved)
            && plan.style != crate::automix::planner::styles::TransitionStyle::GaplessHandoff
        {
            return Err(ConstraintRejection::BufferStarvation);
        }

        // 4. Capabilities enforcement
        if !plan.required_capabilities.is_subset_of(&context.supported_capabilities) {
            return Err(ConstraintRejection::UnsupportedCapability);
        }

        Ok(())
    }
}
