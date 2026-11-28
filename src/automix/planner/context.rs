//! Planning context assembling track metadata, analysis coverage, and buffer health.

use std::sync::Arc;

use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::planner::styles::ExecutionCapabilities;

/// Operating buffer health of the playback engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum BufferHealth {
    /// Buffer well populated (> 2.0s headroom), safe for complex analysis and transitions.
    #[default]
    Healthy,
    /// Buffer limited (0.8s - 2.0s headroom), recommend conservative or short transitions.
    Marginal,
    /// Buffer starved (< 0.8s headroom), emergency fallback to short fade or gapless required.
    Starved,
}

/// Search complexity budget for candidate generation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum SearchBudget {
    /// Fast planning: <= 16 candidates, < 10ms execution budget.
    Lightweight,
    /// Standard planning: <= 64 candidates, < 30ms execution budget.
    #[default]
    Standard,
    /// Exhaustive planning: <= 128 candidates, < 100ms execution budget.
    Extended,
}

impl SearchBudget {
    pub const fn max_candidates(&self) -> usize {
        match self {
            Self::Lightweight => 16,
            Self::Standard => 64,
            Self::Extended => 128,
        }
    }
}

/// Complete contextual input supplied to the transition planner.
#[derive(Clone, Debug)]
pub struct TransitionContext {
    pub outgoing_generation: u64,
    pub incoming_generation: u64,
    pub outgoing_duration_ms: u64,
    pub incoming_duration_ms: u64,
    pub current_outgoing_source_ms: u64,
    pub current_output_frame: u64,
    pub sample_rate: u32,
    pub channels: u16,
    pub outgoing_timeline: Option<Arc<FeatureTimeline>>,
    pub incoming_timeline: Option<Arc<FeatureTimeline>>,
    pub buffer_health: BufferHealth,
    pub available_prep_time_ms: u64,
    pub supported_capabilities: ExecutionCapabilities,
    pub search_budget: SearchBudget,
}

impl TransitionContext {
    /// Remaining playable time on the outgoing track in milliseconds.
    #[inline]
    pub fn remaining_outgoing_ms(&self) -> u64 {
        self.outgoing_duration_ms.saturating_sub(self.current_outgoing_source_ms)
    }

    /// Whether rhythmic feature evidence is available for both tracks.
    pub fn has_rhythm_evidence(&self) -> bool {
        self.outgoing_timeline.as_ref().is_some_and(|t| t.availability().rhythm)
            && self.incoming_timeline.as_ref().is_some_and(|t| t.availability().rhythm)
    }

    /// Whether vocal feature evidence is available for both tracks.
    pub fn has_vocal_evidence(&self) -> bool {
        self.outgoing_timeline.as_ref().is_some_and(|t| t.availability().vocals)
            && self.incoming_timeline.as_ref().is_some_and(|t| t.availability().vocals)
    }

    /// Whether musical structure evidence is available for both tracks.
    pub fn has_structure_evidence(&self) -> bool {
        self.outgoing_timeline.as_ref().is_some_and(|t| t.availability().structure)
            && self.incoming_timeline.as_ref().is_some_and(|t| t.availability().structure)
    }

    /// Whether harmonic feature evidence is available for both tracks.
    pub fn has_harmonic_evidence(&self) -> bool {
        self.outgoing_timeline.as_ref().is_some_and(|t| t.availability().harmony)
            && self.incoming_timeline.as_ref().is_some_and(|t| t.availability().harmony)
    }

    /// Whether outgoing Level 2 musical features (at least rhythm or vocals or harmony) are ready.
    pub fn is_outgoing_l2_ready(&self) -> bool {
        self.outgoing_timeline
            .as_ref()
            .is_some_and(|t| {
                let a = t.availability();
                a.rhythm || a.vocals || a.structure || a.harmony
            })
    }

    /// Whether incoming Level 2 musical features are ready.
    pub fn is_incoming_l2_ready(&self) -> bool {
        self.incoming_timeline
            .as_ref()
            .is_some_and(|t| {
                let a = t.availability();
                a.rhythm || a.vocals || a.structure || a.harmony
            })
    }

    /// Calculates overall evidence coverage ratio in [0.0, 1.0] across BOTH tracks (fixed denominator = 8).
    /// Never inflates coverage to 1.00 when `incoming_timeline` is `None` (Phase 6.3 fix D-63-05).
    pub fn overall_evidence_coverage(&self) -> f32 {
        let mut available = 0.0f32;

        if let Some(tl) = &self.outgoing_timeline {
            let a = tl.availability();
            if a.rhythm { available += 1.0; }
            if a.vocals { available += 1.0; }
            if a.structure { available += 1.0; }
            if a.harmony { available += 1.0; }
        }

        if let Some(tl) = &self.incoming_timeline {
            let a = tl.availability();
            if a.rhythm { available += 1.0; }
            if a.vocals { available += 1.0; }
            if a.structure { available += 1.0; }
            if a.harmony { available += 1.0; }
        }

        (available / 8.0).clamp(0.0, 1.0)
    }
}
