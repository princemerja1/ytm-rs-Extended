//! Fundamental types, schemas, and identifiers for the transition planner.

use crate::automix::planner::styles::{ExecutionCapabilities, TransitionStyle};
use crate::automix::{DeckId, EnvelopeKind};

/// Monotonic identifier for a generated transition plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PlanId(pub u64);

/// Lifecycle status of a transition plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum PlanStatus {
    /// In process of evaluation.
    #[default]
    Draft,
    /// Fully evaluated, satisfies hard constraints, ready to arm.
    Ready,
    /// Armed on `DualDeckMixer` clock.
    Armed,
    /// Currently actively rendering overlap.
    Executing,
    /// Transition successfully committed to next track.
    Completed,
    /// Cancelled due to user seek, skip, or buffer exhaustion.
    Cancelled,
    /// Fell back to simpler or gapless transition.
    Fallback,
}

/// Four musical vocal regimes between consecutive tracks (plus Ambiguous when vocal evidence is uncertain/missing).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum VocalRegime {
    /// Both outgoing and incoming overlap regions are instrumental.
    #[default]
    InstrumentalToInstrumental,
    /// Outgoing region has active vocals; incoming is instrumental.
    VocalToInstrumental,
    /// Outgoing is instrumental; incoming introduces vocals during overlap.
    InstrumentalToVocal,
    /// Both tracks feature active vocals during the proposed overlap.
    VocalToVocal,
    /// Vocal evidence is ambiguous or unavailable across part of the overlap.
    Ambiguous,
}

impl VocalRegime {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::InstrumentalToInstrumental => "Instrumental -> Instrumental",
            Self::VocalToInstrumental => "Vocal -> Instrumental",
            Self::InstrumentalToVocal => "Instrumental -> Vocal",
            Self::VocalToVocal => "Vocal -> Vocal (Simultaneous)",
            Self::Ambiguous => "Ambiguous / Partial Coverage",
        }
    }
}

/// Metrics describing beat, downbeat, and metric alignment across an overlap.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct AlignmentMetrics {
    /// Beat phase offset in seconds at transition trigger (signed circular distance, >= 0.0).
    pub beat_phase_error_secs: f32,
    /// Downbeat (bar boundary) error in seconds.
    pub downbeat_error_secs: f32,
    /// Expected cumulative phase drift in beats across the entire overlap duration at native playback speeds.
    pub cumulative_drift_beats: f32,
    /// Local tempo ratio (incoming BPM / outgoing BPM).
    pub tempo_ratio: f32,
    /// Difference in BPM (|BPM_B - BPM_A|, octave-aware effective delta).
    pub bpm_delta: f32,
    /// Whether both tracks share compatible meter (e.g. 4/4 to 4/4).
    pub meter_compatible: bool,
    /// Combined rhythmic feature confidence covering the overlap window [0.0, 1.0].
    pub rhythm_confidence: f32,
    /// Explicit availability flag: true ONLY when both outgoing and incoming rhythm were actually measured (Phase 6.3).
    pub rhythm_available: bool,
    /// Measured outgoing BPM if available (never 0.0 sentinel; Phase 6.3).
    pub measured_outgoing_bpm: Option<f32>,
    /// Measured incoming BPM if available (never 0.0 sentinel; Phase 6.3).
    pub measured_incoming_bpm: Option<f32>,
}

/// Predicted audible overlap, energy continuity, and structural sequencing metadata (Phase 6.3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PredictedOverlapMetrics {
    /// Mean pre-gain outgoing RMS in dBFS over the proposed overlap window (None if unavailable).
    pub outgoing_pre_gain_rms_db: Option<f32>,
    /// Mean pre-gain incoming RMS in dBFS over the proposed overlap window (None if unavailable).
    pub incoming_pre_gain_rms_db: Option<f32>,
    /// Estimated seconds of simultaneous non-silent post-gain overlap.
    pub predicted_post_gain_overlap_secs: f32,
    /// Estimated energy dip during overlap in dB (negative means dip).
    pub energy_dip_db: f32,
    /// Estimated gain buildup during overlap in dB (positive means buildup).
    pub gain_buildup_db: f32,
    /// Outgoing audio skipped after `outgoing_end_secs` (seconds before physical duration).
    pub outgoing_skipped_secs: f32,
    /// Incoming audio skipped before `incoming_start_secs` (nonzero entry offset).
    pub incoming_skipped_secs: f32,
    /// Repetition family identifier if outgoing exit anchors on a repeated section.
    pub repetition_family_id: Option<u32>,
    /// Redundancy likelihood of skipped outgoing material [0.0, 1.0].
    pub redundancy_confidence: f32,
    /// Risk [0.0, 1.0] of skipping unique or important later outgoing material.
    pub unique_content_risk: f32,
    /// Estimated musical importance of incoming introduction [0.0, 1.0].
    pub intro_importance: f32,
    /// Selected incoming entry classification.
    pub incoming_entry_kind: crate::automix::analysis::structure::IncomingEntryKind,
}

impl Default for PredictedOverlapMetrics {
    fn default() -> Self {
        Self {
            outgoing_pre_gain_rms_db: None,
            incoming_pre_gain_rms_db: None,
            predicted_post_gain_overlap_secs: 0.0,
            energy_dip_db: 0.0,
            gain_buildup_db: 0.0,
            outgoing_skipped_secs: 0.0,
            incoming_skipped_secs: 0.0,
            repetition_family_id: None,
            redundancy_confidence: 0.0,
            unique_content_risk: 0.0,
            intro_importance: 0.5,
            incoming_entry_kind: crate::automix::analysis::structure::IncomingEntryKind::TrackStart,
        }
    }
}

/// Detailed score breakdown of a transition candidate.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct TransitionScoreDecomposition {
    /// Beat and downbeat rhythmic alignment score [0.0, 1.0].
    pub rhythm_score: f32,
    /// Phrase and structural boundary alignment score [0.0, 1.0].
    pub phrase_score: f32,
    /// Vocal conflict avoidance score [0.0, 1.0] (1.0 = clean, 0.0 = clashing).
    pub vocal_score: f32,
    /// Harmonic, chord, and melodic consonance score [0.0, 1.0].
    pub harmonic_score: f32,
    /// Low-end bassline compatibility score [0.0, 1.0].
    pub bass_score: f32,
    /// Dynamic and energy continuity score [0.0, 1.0].
    pub energy_score: f32,
    /// Loudness delta and headroom compatibility score [0.0, 1.0].
    pub loudness_score: f32,
    /// Musical naturalness heuristic score [0.0, 1.0].
    pub naturalness_score: f32,
    /// Evidence confidence across available features [0.0, 1.0].
    pub confidence: f32,
    /// Execution feasibility score [0.0, 1.0] (1.0 = executable now, 0.0 = impossible).
    pub feasibility_score: f32,
    /// Weighted composite score [0.0, 1.0].
    pub overall_score: f32,
}

/// Advisory tempo synchronization plan for Phase 7.
#[derive(Clone, Debug, PartialEq)]
pub struct AdvisoryTempoPlan {
    /// Target tempo in BPM to synchronize to.
    pub target_bpm: f32,
    /// Time-stretch ratio required (e.g. 1.03 for +3% speedup).
    pub stretch_ratio: f32,
    /// Which deck should receive stretch processing.
    pub stretch_deck: DeckId,
    /// Ramp-in duration in musical bars.
    pub ramp_in_bars: f32,
    /// Ramp-out duration in musical bars.
    pub ramp_out_bars: f32,
    /// Estimated transient/vocal smear risk [0.0, 1.0].
    pub artifact_risk: f32,
    /// Advisory notes for diagnostics.
    pub rationale: String,
}

/// A comprehensive, fully resolved transition plan.
#[derive(Clone, Debug, PartialEq)]
pub struct TransitionPlan {
    /// Unique plan identifier.
    pub plan_id: PlanId,
    /// Generation of the outgoing track.
    pub outgoing_generation: u64,
    /// Generation of the incoming track.
    pub incoming_generation: u64,
    /// Outgoing track source audio start timestamp in seconds.
    pub outgoing_start_secs: f32,
    /// Outgoing track source audio end timestamp in seconds.
    pub outgoing_end_secs: f32,
    /// Incoming track source audio start timestamp in seconds (typically 0.0s).
    pub incoming_start_secs: f32,
    /// Incoming track source audio end timestamp in seconds.
    pub incoming_end_secs: f32,
    /// Output-clock frame index where crossfade begins.
    pub output_start_frame: u64,
    /// Output-clock duration in frames.
    pub output_duration_frames: u64,
    /// Overlap duration in seconds.
    pub duration_secs: f32,
    /// Selected transition style.
    pub style: TransitionStyle,
    /// Vocal regime of the transition.
    pub vocal_regime: VocalRegime,
    /// Alignment metrics between tracks.
    pub alignment: AlignmentMetrics,
    /// Advisory tempo correction plan for Phase 7, if applicable.
    pub advisory_tempo_plan: Option<AdvisoryTempoPlan>,
    /// Gain envelope shape to apply during transition.
    pub envelope: EnvelopeKind,
    /// Detailed score breakdown.
    pub scores: TransitionScoreDecomposition,
    /// Capabilities required to execute this plan.
    pub required_capabilities: ExecutionCapabilities,
    /// Current plan lifecycle status.
    pub status: PlanStatus,
    /// Predicted audible overlap, energy continuity, and structural sequencing metadata (Phase 6.3).
    pub predicted_overlap: PredictedOverlapMetrics,
    /// Human-readable explanation of why this plan was chosen.
    pub rationale: String,
}

impl TransitionPlan {
    /// Whether this plan is executable by the current Phase 1-5 engine.
    #[inline]
    pub fn is_currently_executable(&self) -> bool {
        self.style.is_currently_executable()
            && self.scores.feasibility_score >= 0.50
            && self.required_capabilities.is_subset_of(&ExecutionCapabilities::phase1_5_baseline())
    }

    /// Convert this plan into an armed `TransitionSchedule` for the RT mixer.
    #[inline]
    pub fn to_schedule(&self) -> crate::automix::TransitionSchedule {
        crate::automix::TransitionSchedule::new(
            self.outgoing_generation,
            self.incoming_generation,
            self.output_start_frame,
            self.output_duration_frames,
            self.envelope,
        )
    }
}
