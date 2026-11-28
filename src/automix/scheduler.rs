//! Phase 6.3 proactive, deadline-aware preparation scheduler for AutoMix.
//!
//! Coordinates next-track discovery, bounded prefetch analysis, compact structural coverage,
//! detailed window refinement, secondary decoder staging, and transition arming against
//! *musical* exit deadlines (including early structural exits 35-60 s before physical EOS)
//! rather than fixed physical-EOS lead times.
//!
//! All state in this module lives strictly on the non-RT control plane (`AutoMixController`).
//! Zero locks, I/O, or heap allocations ever occur on the real-time audio callback thread.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Coarse lifecycle stage of next-track preparation for the active transition pair.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PreparationStage {
    #[default]
    Idle,
    NextTrackDiscovered,
    PrefetchAvailable,
    CompactStructuralReady,
    DetailedWindowReady,
    DecoderSeekRequested,
    PcmReady,
    TransitionArmed,
    DeadlineMissed,
}

impl PreparationStage {
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::NextTrackDiscovered => "next_track_discovered",
            Self::PrefetchAvailable => "prefetch_available",
            Self::CompactStructuralReady => "compact_structural_ready",
            Self::DetailedWindowReady => "detailed_window_ready",
            Self::DecoderSeekRequested => "decoder_seek_requested",
            Self::PcmReady => "pcm_ready",
            Self::TransitionArmed => "transition_armed",
            Self::DeadlineMissed => "deadline_missed",
        }
    }

    #[inline]
    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::TransitionArmed | Self::DeadlineMissed)
    }

    #[inline]
    pub const fn has_analysis_ready(self) -> bool {
        matches!(
            self,
            Self::CompactStructuralReady
                | Self::DetailedWindowReady
                | Self::DecoderSeekRequested
                | Self::PcmReady
                | Self::TransitionArmed
        )
    }
}

/// Per-generation preparation timestamps and computed deadline budgets for diagnostics
/// and deadline-miss auditing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeadlineMetrics {
    pub generation: u64,
    pub analysis_epoch: u64,
    pub discovered_at: Option<Instant>,
    pub analysis_submitted_at: Option<Instant>,
    pub analysis_started_at: Option<Instant>,
    pub level1_ready_at: Option<Instant>,
    pub level2_ready_at: Option<Instant>,
    pub structural_coverage_ready_at: Option<Instant>,
    pub earliest_feasible_exit_secs: Option<f32>,
    pub decoder_prep_deadline_secs: Option<f32>,
    pub arming_deadline_secs: Option<f32>,
    pub transition_started_at: Option<Instant>,
    pub missed_deadline_reason: Option<String>,
}

impl DeadlineMetrics {
    pub fn new(generation: u64, analysis_epoch: u64) -> Self {
        Self { generation, analysis_epoch, ..Self::default() }
    }

    /// Wall-clock latency from next-track discovery to Level-2 analysis completion.
    pub fn discovery_to_l2_latency(&self) -> Option<Duration> {
        let start = self.discovered_at?;
        let end = self.level2_ready_at?;
        end.checked_duration_since(start)
    }

    /// Wall-clock time spent waiting in the analysis worker queue before processing began.
    pub fn analysis_queue_wait(&self) -> Option<Duration> {
        let submitted = self.analysis_submitted_at?;
        let started = self.analysis_started_at?;
        started.checked_duration_since(submitted)
    }

    /// One-line non-RT diagnostic summary for `YTM_AUTOMIX_DIAG=1` logging.
    pub fn summary_line(&self) -> String {
        let l2_ms = self.discovery_to_l2_latency().map(|d| d.as_millis());
        let queue_ms = self.analysis_queue_wait().map(|d| d.as_millis());
        format!(
            "sched[gen={} epoch={} exit={:?}s dec_dl={:?}s arm_dl={:?}s l2_ms={:?} q_ms={:?} missed={:?}]",
            self.generation,
            self.analysis_epoch,
            self.earliest_feasible_exit_secs,
            self.decoder_prep_deadline_secs,
            self.arming_deadline_secs,
            l2_ms,
            queue_ms,
            self.missed_deadline_reason,
        )
    }
}

/// Inputs used to calculate the dynamic outgoing source position at which secondary
/// decoder staging and transition preparation must begin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PrepBudgetInputs {
    pub outgoing_duration_secs: f32,
    pub current_pos_secs: f32,
    pub earliest_feasible_exit_secs: Option<f32>,
    pub estimated_incoming_analysis_secs: f32,
    pub estimated_decoder_seek_secs: f32,
    pub pcm_buffer_target_secs: f32,
    pub safety_margin_secs: f32,
}

impl Default for PrepBudgetInputs {
    fn default() -> Self {
        Self {
            outgoing_duration_secs: 0.0,
            current_pos_secs: 0.0,
            earliest_feasible_exit_secs: None,
            estimated_incoming_analysis_secs: 4.0,
            estimated_decoder_seek_secs: 1.5,
            pcm_buffer_target_secs: 3.0,
            safety_margin_secs: 2.0,
        }
    }
}

impl PrepBudgetInputs {
    /// Total preparation lead time required ahead of the target exit (seconds).
    #[inline]
    pub fn total_prep_lead_secs(&self) -> f32 {
        sanitize_nonneg(self.estimated_incoming_analysis_secs)
            + sanitize_nonneg(self.estimated_decoder_seek_secs)
            + sanitize_nonneg(self.pcm_buffer_target_secs)
            + sanitize_nonneg(self.safety_margin_secs)
    }

    /// Lead time required specifically for decoder seek + PCM priming + arming margin (seconds).
    #[inline]
    pub fn decoder_prep_lead_secs(&self) -> f32 {
        sanitize_nonneg(self.estimated_decoder_seek_secs)
            + sanitize_nonneg(self.pcm_buffer_target_secs)
            + sanitize_nonneg(self.safety_margin_secs)
    }
}

/// Proactive, deadline-aware preparation scheduler for Phase 6.3.
///
/// Tracks monotonic analysis epochs (preventing stale out-of-order jobs even for the
/// same generation), dynamically pulls secondary decoder staging earlier when an early
/// musical exit is feasible, tightens analysis deadlines to real time-until-transition
/// budgets, and arbitrates L1-vs-L2 arming hold-off.
pub struct ProactiveScheduler {
    epoch_counter: AtomicU64,
    current_epoch: u64,
    stage: PreparationStage,
    metrics: DeadlineMetrics,
    min_lead_secs: f32,
    post_analysis_reserve_secs: f32,
    last_seek_pos_secs: Option<f32>,
}

impl Default for ProactiveScheduler {
    fn default() -> Self {
        Self::new()
    }
}

impl ProactiveScheduler {
    /// Minimum analysis deadline (gives L1/fast extraction a realistic completion floor).
    pub const MIN_ANALYSIS_DEADLINE_SECS: f32 = 1.5;
    /// Maximum analysis deadline (replaces legacy hardcoded 45 s timeout).
    pub const MAX_ANALYSIS_DEADLINE_SECS: f32 = 30.0;
    /// Default minimum lead before physical EOS when clamping stage triggers.
    pub const DEFAULT_MIN_LEAD_SECS: f32 = 4.0;
    /// Default time reserved after analysis for planning, decoder seek, and arming.
    pub const DEFAULT_POST_ANALYSIS_RESERVE_SECS: f32 = 2.0;
    /// Candidate confidence threshold below which L1 arming holds off while L2 is pending.
    pub const L1_HOLD_OFF_CONFIDENCE_THRESHOLD: f32 = 0.35;
    /// Minimum time remaining before earliest exit required to hold off L1 arming for L2.
    pub const L1_HOLD_OFF_MIN_TIME_REMAINING_SECS: f32 = 3.0;

    pub fn new() -> Self {
        Self::with_min_lead_secs(Self::DEFAULT_MIN_LEAD_SECS)
    }

    pub fn with_min_lead_secs(min_lead_secs: f32) -> Self {
        Self {
            epoch_counter: AtomicU64::new(1),
            current_epoch: 0,
            stage: PreparationStage::Idle,
            metrics: DeadlineMetrics::default(),
            min_lead_secs: sanitize_nonneg(min_lead_secs),
            post_analysis_reserve_secs: Self::DEFAULT_POST_ANALYSIS_RESERVE_SECS,
            last_seek_pos_secs: None,
        }
    }

    /// Allocate a strictly increasing analysis epoch so every submitted job has a unique
    /// identity, preventing stale out-of-order jobs even for the same track generation.
    pub fn next_epoch(&mut self) -> u64 {
        let epoch = self.epoch_counter.fetch_add(1, Ordering::Relaxed);
        self.current_epoch = epoch;
        self.metrics.analysis_epoch = epoch;
        epoch
    }

    /// Allocate a strictly increasing auxiliary epoch for primary-track background scans
    /// (outgoing outro, Layer-A structural, early-window Layer-B) WITHOUT overwriting
    /// `self.current_epoch` used by the active upcoming-track transition preparation (REV-08).
    pub fn allocate_auxiliary_epoch(&self) -> u64 {
        self.epoch_counter.fetch_add(1, Ordering::Relaxed)
    }

    /// Rebind proactive preparation metrics keyed by `after_generation` (outgoing track) to
    /// the newly assigned `secondary_generation` when Deck B stages (REV-08), preserving all
    /// proactive discovery/analysis timestamps and epochs.
    pub fn bind_secondary_generation(&mut self, after_generation: u64, secondary_generation: u64) {
        if secondary_generation == 0 {
            return;
        }
        if self.metrics.generation == 0 || self.metrics.generation == after_generation {
            self.metrics.generation = secondary_generation;
        } else if self.metrics.generation != secondary_generation {
            let epoch = if self.current_epoch == 0 { self.next_epoch() } else { self.current_epoch };
            self.metrics = DeadlineMetrics::new(secondary_generation, epoch);
        }
    }

    /// Adopt a proactive incoming preparation that started during a prior transition's
    /// `Committed` tail (NEW-01), installing its already-allocated epoch and readiness cleanly
    /// without colliding with the previous transition's epoch.
    pub fn adopt_proactive_at(&mut self, after_generation: u64, epoch: u64, l2_ready: bool, at: Instant) {
        if after_generation == 0 || epoch == 0 {
            return;
        }
        self.current_epoch = epoch;
        self.metrics = DeadlineMetrics::new(after_generation, epoch);
        self.metrics.discovered_at = Some(at);
        self.metrics.analysis_submitted_at = Some(at);
        if l2_ready {
            self.metrics.level2_ready_at = Some(at);
            self.stage = PreparationStage::DetailedWindowReady;
        } else {
            self.stage = PreparationStage::PrefetchAvailable;
        }
    }

    pub fn adopt_proactive(&mut self, after_generation: u64, epoch: u64, l2_ready: bool) {
        self.adopt_proactive_at(after_generation, epoch, l2_ready, Instant::now());
    }

    /// Most recently issued analysis epoch (`0` before any epoch has been allocated).
    #[inline]
    pub const fn current_epoch(&self) -> u64 {
        self.current_epoch
    }

    /// Returns `true` iff `epoch` matches the currently active non-zero epoch.
    #[inline]
    pub const fn is_epoch_current(&self, epoch: u64) -> bool {
        epoch != 0 && epoch == self.current_epoch
    }

    #[inline]
    pub const fn stage(&self) -> PreparationStage {
        self.stage
    }

    #[inline]
    pub const fn metrics(&self) -> &DeadlineMetrics {
        &self.metrics
    }

    #[inline]
    pub const fn last_seek_pos_secs(&self) -> Option<f32> {
        self.last_seek_pos_secs
    }

    /// Compute the dynamic outgoing source position (in seconds) at which secondary decoder
    /// staging should begin so that an early musical exit (e.g. a redundant chorus 35-60 s
    /// before physical EOS) is prepared on time.
    ///
    /// Bounded safely by `[current_pos, outgoing_duration - min_lead]`. When `current_pos`
    /// has already passed `outgoing_duration - min_lead` (or duration is unknown/very short),
    /// returns `current_pos` (clamped to `outgoing_duration` when known) to signal immediate
    /// staging without ever panicking.
    pub fn compute_stage_trigger_secs(&self, inputs: &PrepBudgetInputs) -> f32 {
        let dur = sanitize_nonneg(inputs.outgoing_duration_secs);
        let pos = sanitize_nonneg(inputs.current_pos_secs);
        if dur <= 0.0 {
            return pos;
        }

        let target_exit = inputs
            .earliest_feasible_exit_secs
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.0, dur))
            .unwrap_or(dur);

        let total_lead = inputs.total_prep_lead_secs();
        let raw_trigger = (target_exit - total_lead).max(0.0);

        let low = pos.min(dur);
        let upper_eos = (dur - self.min_lead_secs).max(0.0);
        if low >= upper_eos {
            // Already within or past the minimum EOS lead window: trigger immediately.
            return low;
        }
        raw_trigger.clamp(low, upper_eos)
    }

    /// Returns `true` when outgoing playback has reached or passed the dynamic stage trigger.
    #[inline]
    pub fn is_stage_trigger_reached(&self, inputs: &PrepBudgetInputs) -> bool {
        let pos = sanitize_nonneg(inputs.current_pos_secs);
        pos >= self.compute_stage_trigger_secs(inputs)
    }

    /// Compute the actual time-until-transition analysis deadline for an outgoing position
    /// and target exit timestamp, replacing the legacy hardcoded 45 s analysis timeout.
    ///
    /// Subtracts post-analysis headroom so planning/arming still fits before the exit, and
    /// clamps safely to `[1.5 s, 30.0 s]`.
    pub fn compute_analysis_deadline(&self, outgoing_pos_secs: f32, target_exit_secs: f32) -> Duration {
        if !outgoing_pos_secs.is_finite() || !target_exit_secs.is_finite() {
            return Duration::from_secs_f32(Self::MAX_ANALYSIS_DEADLINE_SECS * 0.5);
        }
        let remaining = (target_exit_secs - outgoing_pos_secs).max(0.0);
        let budget = (remaining - self.post_analysis_reserve_secs)
            .clamp(Self::MIN_ANALYSIS_DEADLINE_SECS, Self::MAX_ANALYSIS_DEADLINE_SECS);
        Duration::from_secs_f32(budget)
    }

    /// Record a preparation stage transition at `Instant::now()`.
    ///
    /// Returns `true` if the transition was accepted for the active (or newly discovered)
    /// generation, or `false` if rejected as belonging to a stale generation.
    pub fn record_stage(&mut self, generation: u64, stage: PreparationStage) -> bool {
        self.record_stage_at(generation, stage, Instant::now())
    }

    /// Deterministic timestamped variant of [`Self::record_stage`] for unit tests and replay.
    pub fn record_stage_at(&mut self, generation: u64, stage: PreparationStage, at: Instant) -> bool {
        if stage == PreparationStage::Idle {
            self.stage = PreparationStage::Idle;
            self.metrics = DeadlineMetrics::new(0, self.current_epoch);
            return true;
        }

        if stage == PreparationStage::NextTrackDiscovered {
            // NEW-01: Every new next-track discovery MUST allocate a fresh monotonic epoch so it
            // can never collide with an active or prior transition's epoch.
            let epoch = self.next_epoch();
            self.metrics = DeadlineMetrics::new(generation, epoch);
            self.metrics.discovered_at = Some(at);
            self.stage = stage;
            return true;
        }

        if self.metrics.generation == 0 {
            let epoch = if self.current_epoch == 0 { self.next_epoch() } else { self.current_epoch };
            self.metrics = DeadlineMetrics::new(generation, epoch);
        } else if self.metrics.generation != generation {
            return false;
        }

        match stage {
            PreparationStage::PrefetchAvailable => {
                self.metrics.discovered_at.get_or_insert(at);
            }
            PreparationStage::CompactStructuralReady => {
                self.metrics.discovered_at.get_or_insert(at);
                self.metrics.structural_coverage_ready_at = Some(at);
                self.metrics.level1_ready_at.get_or_insert(at);
                // NEW-04: Never regress `self.stage` backwards when late structural coverage
                // finishes after DetailedWindowReady / DecoderSeekRequested / PcmReady / TransitionArmed.
                if matches!(
                    self.stage,
                    PreparationStage::Idle | PreparationStage::NextTrackDiscovered | PreparationStage::PrefetchAvailable
                ) {
                    self.stage = PreparationStage::CompactStructuralReady;
                }
                return true;
            }
            PreparationStage::DetailedWindowReady => {
                self.metrics.discovered_at.get_or_insert(at);
                self.metrics.level2_ready_at = Some(at);
            }
            PreparationStage::DecoderSeekRequested
            | PreparationStage::PcmReady
            | PreparationStage::TransitionArmed => {}
            PreparationStage::DeadlineMissed => {
                if self.metrics.missed_deadline_reason.is_none() {
                    self.metrics.missed_deadline_reason = Some("preparation deadline missed".to_owned());
                }
            }
            PreparationStage::Idle | PreparationStage::NextTrackDiscovered => unreachable!(),
        }

        self.stage = stage;
        true
    }

    /// Record when an analysis job was submitted for `(generation, epoch)`.
    pub fn record_analysis_submitted(&mut self, generation: u64, epoch: u64) -> bool {
        self.record_analysis_submitted_at(generation, epoch, Instant::now())
    }

    pub fn record_analysis_submitted_at(&mut self, generation: u64, epoch: u64, at: Instant) -> bool {
        if !self.matches_active(generation, epoch) {
            return false;
        }
        self.metrics.analysis_submitted_at = Some(at);
        true
    }

    /// Record when the analysis worker started executing `(generation, epoch)`.
    pub fn record_analysis_started(&mut self, generation: u64, epoch: u64) -> bool {
        self.record_analysis_started_at(generation, epoch, Instant::now())
    }

    pub fn record_analysis_started_at(&mut self, generation: u64, epoch: u64, at: Instant) -> bool {
        if !self.matches_active(generation, epoch) {
            return false;
        }
        self.metrics.analysis_started_at = Some(at);
        true
    }

    /// Record Level-1 analysis readiness for `(generation, epoch)`.
    pub fn record_level1_ready(&mut self, generation: u64, epoch: u64) -> bool {
        self.record_level1_ready_at(generation, epoch, Instant::now())
    }

    pub fn record_level1_ready_at(&mut self, generation: u64, epoch: u64, at: Instant) -> bool {
        if !self.matches_active(generation, epoch) {
            return false;
        }
        self.metrics.level1_ready_at = Some(at);
        if matches!(
            self.stage,
            PreparationStage::Idle | PreparationStage::NextTrackDiscovered | PreparationStage::PrefetchAvailable
        ) {
            self.stage = PreparationStage::CompactStructuralReady;
        }
        true
    }

    /// Record Level-2 analysis readiness for `(generation, epoch)`.
    pub fn record_level2_ready(&mut self, generation: u64, epoch: u64) -> bool {
        self.record_level2_ready_at(generation, epoch, Instant::now())
    }

    pub fn record_level2_ready_at(&mut self, generation: u64, epoch: u64, at: Instant) -> bool {
        if !self.matches_active(generation, epoch) {
            return false;
        }
        self.metrics.level2_ready_at = Some(at);
        if !matches!(
            self.stage,
            PreparationStage::DecoderSeekRequested
                | PreparationStage::PcmReady
                | PreparationStage::TransitionArmed
        ) {
            self.stage = PreparationStage::DetailedWindowReady;
        }
        true
    }

    /// Record the wall-clock instant when the armed transition began rendering audio.
    pub fn record_transition_started(&mut self, generation: u64) -> bool {
        self.record_transition_started_at(generation, Instant::now())
    }

    pub fn record_transition_started_at(&mut self, generation: u64, at: Instant) -> bool {
        if self.metrics.generation != generation || generation == 0 {
            return false;
        }
        self.metrics.transition_started_at = Some(at);
        true
    }

    /// Record a deadline miss with a human-readable diagnostic reason.
    pub fn record_deadline_missed(&mut self, generation: u64, reason: impl Into<String>) -> bool {
        if self.metrics.generation != 0 && self.metrics.generation != generation {
            return false;
        }
        if self.metrics.generation == 0 {
            self.metrics.generation = generation;
        }
        self.metrics.missed_deadline_reason = Some(reason.into());
        self.stage = PreparationStage::DeadlineMissed;
        true
    }

    /// Update the computed earliest feasible exit, decoder prep deadline, and arming deadline
    /// stored in [`DeadlineMetrics`] from the current budget inputs.
    pub fn update_deadlines(&mut self, generation: u64, inputs: &PrepBudgetInputs) -> bool {
        if self.metrics.generation != 0 && self.metrics.generation != generation {
            return false;
        }
        if self.metrics.generation == 0 {
            self.metrics.generation = generation;
        }
        let dur = sanitize_nonneg(inputs.outgoing_duration_secs);
        let exit = inputs
            .earliest_feasible_exit_secs
            .filter(|v| v.is_finite())
            .map(|v| if dur > 0.0 { v.clamp(0.0, dur) } else { v.max(0.0) });

        self.metrics.earliest_feasible_exit_secs = exit;
        if let Some(target_exit) = exit.or_else(|| (dur > 0.0).then_some(dur)) {
            let dec_dl = (target_exit - inputs.decoder_prep_lead_secs()).max(0.0);
            let arm_dl = (target_exit - sanitize_nonneg(inputs.safety_margin_secs)).max(0.0);
            self.metrics.decoder_prep_deadline_secs = Some(dec_dl);
            self.metrics.arming_deadline_secs = Some(arm_dl);
        } else {
            self.metrics.decoder_prep_deadline_secs = None;
            self.metrics.arming_deadline_secs = None;
        }
        true
    }

    /// Invalidate outgoing-dependent deadlines and in-flight analysis epoch when the user
    /// seeks on the primary track.
    ///
    /// Bumps the monotonic epoch so any pre-seek analysis/planning results are rejected,
    /// clears stale exit deadlines, and rolls back decoder/arming stages while preserving
    /// already-completed incoming track discovery/analysis state when applicable.
    /// Returns the newly allocated epoch.
    pub fn invalidate_on_seek(&mut self, new_pos_secs: f32) -> u64 {
        let epoch = self.next_epoch();
        self.last_seek_pos_secs = new_pos_secs.is_finite().then_some(new_pos_secs.max(0.0));
        self.metrics.earliest_feasible_exit_secs = None;
        self.metrics.decoder_prep_deadline_secs = None;
        self.metrics.arming_deadline_secs = None;
        self.metrics.transition_started_at = None;
        self.metrics.missed_deadline_reason = None;

        // Roll back decoder staging / armed state because outgoing timing changed; preserve
        // incoming track analysis readiness if it already finished for the still-valid next track.
        if matches!(
            self.stage,
            PreparationStage::DecoderSeekRequested
                | PreparationStage::PcmReady
                | PreparationStage::TransitionArmed
                | PreparationStage::DeadlineMissed
        ) {
            self.stage = if self.metrics.level2_ready_at.is_some() {
                PreparationStage::DetailedWindowReady
            } else if self.metrics.structural_coverage_ready_at.is_some()
                || self.metrics.level1_ready_at.is_some()
            {
                PreparationStage::CompactStructuralReady
            } else if self.metrics.discovered_at.is_some() {
                PreparationStage::NextTrackDiscovered
            } else {
                PreparationStage::Idle
            };
        }
        epoch
    }

    /// Fully invalidate all next-track preparation state when the playback queue changes
    /// (next track replaced, removed, reordered, or skipped).
    ///
    /// Bumps the monotonic epoch, resets stage to [`PreparationStage::Idle`], and clears
    /// all tracked generation metrics. Returns the newly allocated epoch.
    pub fn invalidate_on_queue_change(&mut self) -> u64 {
        let epoch = self.next_epoch();
        self.stage = PreparationStage::Idle;
        self.last_seek_pos_secs = None;
        self.metrics = DeadlineMetrics::new(0, epoch);
        epoch
    }

    /// Decide whether to briefly hold off arming a low-confidence Level-1 transition plan
    /// while Level-2 detailed analysis for the incoming track is still pending.
    ///
    /// Returns `true` iff:
    /// - `incoming_l2_pending` is `true`,
    /// - `candidate_confidence < 0.35`, and
    /// - `time_remaining_before_exit_secs > 3.0`.
    #[inline]
    pub fn should_hold_off_l1_arm(
        &self,
        incoming_l2_pending: bool,
        candidate_confidence: f32,
        time_remaining_before_exit_secs: f32,
    ) -> bool {
        if !incoming_l2_pending {
            return false;
        }
        if !candidate_confidence.is_finite() || !time_remaining_before_exit_secs.is_finite() {
            return false;
        }
        candidate_confidence < Self::L1_HOLD_OFF_CONFIDENCE_THRESHOLD
            && time_remaining_before_exit_secs > Self::L1_HOLD_OFF_MIN_TIME_REMAINING_SECS
    }

    #[inline]
    fn matches_active(&self, generation: u64, epoch: u64) -> bool {
        generation != 0 && self.metrics.generation == generation && self.is_epoch_current(epoch)
    }
}

#[inline]
fn sanitize_nonneg(v: f32) -> f32 {
    if v.is_finite() && v > 0.0 { v } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_exit_pulls_stage_trigger_well_before_physical_eos() {
        let sched = ProactiveScheduler::new();
        // 210 s track with a redundant final chorus enabling an early exit at 155 s (55 s before EOS).
        let inputs = PrepBudgetInputs {
            outgoing_duration_secs: 210.0,
            current_pos_secs: 40.0,
            earliest_feasible_exit_secs: Some(155.0),
            estimated_incoming_analysis_secs: 5.0,
            estimated_decoder_seek_secs: 2.0,
            pcm_buffer_target_secs: 3.0,
            safety_margin_secs: 2.0,
        };
        // Total prep lead = 12.0 s -> stage trigger = 155.0 - 12.0 = 143.0 s.
        let trigger = sched.compute_stage_trigger_secs(&inputs);
        assert!((trigger - 143.0).abs() < 1e-4, "expected 143.0s, got {trigger}");
        assert!(!sched.is_stage_trigger_reached(&inputs));

        // Once playback reaches 143.0 s, staging triggers immediately (52 s ahead of naive EOS-15s).
        let mut at_trigger = inputs;
        at_trigger.current_pos_secs = 143.0;
        assert!(sched.is_stage_trigger_reached(&at_trigger));
    }

    #[test]
    fn stage_trigger_clamps_safely_within_current_pos_and_min_eos_lead() {
        let sched = ProactiveScheduler::with_min_lead_secs(4.0);

        // 1. Ideal trigger in the past -> clamps up to current_pos_secs (immediate stage).
        let late = PrepBudgetInputs {
            outgoing_duration_secs: 200.0,
            current_pos_secs: 150.0,
            earliest_feasible_exit_secs: Some(155.0),
            estimated_incoming_analysis_secs: 5.0,
            estimated_decoder_seek_secs: 2.0,
            pcm_buffer_target_secs: 3.0,
            safety_margin_secs: 2.0,
        };
        assert!((sched.compute_stage_trigger_secs(&late) - 150.0).abs() < 1e-4);
        assert!(sched.is_stage_trigger_reached(&late));

        // 2. Tiny prep budget with no early exit -> clamps down to outgoing_duration - min_lead.
        let tiny_budget = PrepBudgetInputs {
            outgoing_duration_secs: 200.0,
            current_pos_secs: 20.0,
            earliest_feasible_exit_secs: None,
            estimated_incoming_analysis_secs: 0.2,
            estimated_decoder_seek_secs: 0.1,
            pcm_buffer_target_secs: 0.2,
            safety_margin_secs: 0.1,
        };
        assert!((sched.compute_stage_trigger_secs(&tiny_budget) - 196.0).abs() < 1e-4);

        // 3. Current pos already past outgoing_duration - min_lead -> never panics, returns pos.
        let near_eos = PrepBudgetInputs {
            outgoing_duration_secs: 200.0,
            current_pos_secs: 198.5,
            earliest_feasible_exit_secs: None,
            ..PrepBudgetInputs::default()
        };
        assert!((sched.compute_stage_trigger_secs(&near_eos) - 198.5).abs() < 1e-4);

        // 4. Very short track shorter than min_lead -> never panics, returns current_pos.
        let short_track = PrepBudgetInputs {
            outgoing_duration_secs: 3.0,
            current_pos_secs: 0.5,
            earliest_feasible_exit_secs: None,
            ..PrepBudgetInputs::default()
        };
        assert!((sched.compute_stage_trigger_secs(&short_track) - 0.5).abs() < 1e-4);
    }

    #[test]
    fn analysis_deadline_tightens_monotonically_and_clamps_to_safe_bounds() {
        let sched = ProactiveScheduler::new();

        // Far from exit -> capped at 30.0 s (replaces hardcoded 45 s).
        assert_eq!(sched.compute_analysis_deadline(10.0, 180.0), Duration::from_secs(30));

        // Mid-distance -> strictly tighter than 30 s and shrinks as playback approaches exit.
        let d_far = sched.compute_analysis_deadline(130.0, 155.0); // remaining 25 s -> 23 s
        let d_mid = sched.compute_analysis_deadline(145.0, 155.0); // remaining 10 s -> 8 s
        let d_close = sched.compute_analysis_deadline(151.0, 155.0); // remaining 4 s -> 2 s
        assert!(d_far < Duration::from_secs(30));
        assert!(d_far > d_mid);
        assert!(d_mid > d_close);
        assert!(d_close >= Duration::from_secs_f32(1.5));

        // Very close or already past exit -> floored at 1.5 s.
        assert_eq!(sched.compute_analysis_deadline(154.0, 155.0), Duration::from_secs_f32(1.5));
        assert_eq!(sched.compute_analysis_deadline(160.0, 155.0), Duration::from_secs_f32(1.5));

        // Non-finite inputs never panic and stay inside [1.5 s, 30.0 s].
        let d_nan = sched.compute_analysis_deadline(f32::NAN, 155.0);
        assert!(d_nan >= Duration::from_secs_f32(1.5) && d_nan <= Duration::from_secs(30));
    }

    #[test]
    fn epochs_are_strictly_monotonic_even_for_same_generation() {
        let mut sched = ProactiveScheduler::new();
        assert_eq!(sched.current_epoch(), 0);
        assert!(!sched.is_epoch_current(0));

        let e1 = sched.next_epoch();
        let e2 = sched.next_epoch();
        let e3 = sched.next_epoch();
        assert!(e1 >= 1);
        assert!(e2 > e1);
        assert!(e3 > e2);
        assert!(!sched.is_epoch_current(e1));
        assert!(!sched.is_epoch_current(e2));
        assert!(sched.is_epoch_current(e3));

        // Recording for same generation with stale epoch is rejected.
        assert!(sched.record_stage(42, PreparationStage::NextTrackDiscovered));
        let active_epoch = sched.current_epoch();
        let newer_epoch = sched.next_epoch();
        assert!(newer_epoch > active_epoch);
        assert!(!sched.record_level1_ready(42, active_epoch));
        assert!(sched.record_level1_ready(42, newer_epoch));
    }

    #[test]
    fn seek_invalidation_bumps_epoch_clears_exit_deadlines_and_rolls_back_arming() {
        let mut sched = ProactiveScheduler::new();
        let t0 = Instant::now();
        assert!(sched.record_stage_at(10, PreparationStage::NextTrackDiscovered, t0));
        let epoch_before = sched.current_epoch();
        assert!(sched.record_analysis_submitted_at(10, epoch_before, t0));
        assert!(sched.record_analysis_started_at(10, epoch_before, t0 + Duration::from_millis(20)));
        assert!(sched.record_level2_ready_at(10, epoch_before, t0 + Duration::from_millis(500)));

        let inputs = PrepBudgetInputs {
            outgoing_duration_secs: 200.0,
            current_pos_secs: 100.0,
            earliest_feasible_exit_secs: Some(150.0),
            ..PrepBudgetInputs::default()
        };
        assert!(sched.update_deadlines(10, &inputs));
        assert!(sched.record_stage_at(10, PreparationStage::TransitionArmed, t0 + Duration::from_secs(1)));
        assert_eq!(sched.stage(), PreparationStage::TransitionArmed);
        assert_eq!(sched.metrics().earliest_feasible_exit_secs, Some(150.0));

        // User seeks backward to 35.0 s: must bump epoch, clear outgoing deadlines, and un-arm,
        // while retaining already-finished incoming L2 readiness.
        let epoch_after = sched.invalidate_on_seek(35.0);
        assert!(epoch_after > epoch_before);
        assert!(!sched.is_epoch_current(epoch_before));
        assert!(sched.is_epoch_current(epoch_after));
        assert_eq!(sched.stage(), PreparationStage::DetailedWindowReady);
        assert_eq!(sched.last_seek_pos_secs(), Some(35.0));
        assert_eq!(sched.metrics().earliest_feasible_exit_secs, None);
        assert_eq!(sched.metrics().decoder_prep_deadline_secs, None);
        assert_eq!(sched.metrics().arming_deadline_secs, None);

        // Stale pre-seek epoch completion is rejected.
        assert!(!sched.record_level1_ready(10, epoch_before));
    }

    #[test]
    fn queue_change_invalidation_resets_stage_and_clears_metrics() {
        let mut sched = ProactiveScheduler::new();
        assert!(sched.record_stage(7, PreparationStage::NextTrackDiscovered));
        let e1 = sched.current_epoch();
        assert!(sched.record_stage(7, PreparationStage::PcmReady));
        assert_eq!(sched.stage(), PreparationStage::PcmReady);
        assert_eq!(sched.metrics().generation, 7);

        let e2 = sched.invalidate_on_queue_change();
        assert!(e2 > e1);
        assert_eq!(sched.stage(), PreparationStage::Idle);
        assert_eq!(sched.metrics().generation, 0);
        assert_eq!(sched.metrics().analysis_epoch, e2);
        assert!(sched.metrics().discovered_at.is_none());
        assert!(sched.metrics().level2_ready_at.is_none());
        assert!(!sched.record_level2_ready(7, e1));
    }

    #[test]
    fn l1_hold_off_requires_pending_l2_low_confidence_and_sufficient_time_remaining() {
        let sched = ProactiveScheduler::new();

        // All three conditions met -> hold off!
        assert!(sched.should_hold_off_l1_arm(true, 0.20, 5.0));
        assert!(sched.should_hold_off_l1_arm(true, 0.349, 3.01));

        // Confidence >= 0.35 -> do not hold off.
        assert!(!sched.should_hold_off_l1_arm(true, 0.35, 10.0));
        assert!(!sched.should_hold_off_l1_arm(true, 0.80, 10.0));

        // Time remaining <= 3.0 s -> do not hold off (must arm before exit passes).
        assert!(!sched.should_hold_off_l1_arm(true, 0.10, 3.0));
        assert!(!sched.should_hold_off_l1_arm(true, 0.10, 1.2));

        // L2 not pending -> do not hold off.
        assert!(!sched.should_hold_off_l1_arm(false, 0.10, 15.0));

        // Non-finite values -> fail safe (do not hold off indefinitely).
        assert!(!sched.should_hold_off_l1_arm(true, f32::NAN, 10.0));
        assert!(!sched.should_hold_off_l1_arm(true, 0.10, f32::NAN));
    }

    #[test]
    fn stale_generation_stage_updates_are_rejected_and_metrics_track_latency() {
        let mut sched = ProactiveScheduler::new();
        let t0 = Instant::now();
        assert!(sched.record_stage_at(100, PreparationStage::NextTrackDiscovered, t0));
        let epoch = sched.current_epoch();
        assert!(sched.record_analysis_submitted_at(100, epoch, t0 + Duration::from_millis(10)));
        assert!(sched.record_analysis_started_at(100, epoch, t0 + Duration::from_millis(40)));
        assert!(sched.record_stage_at(100, PreparationStage::CompactStructuralReady, t0 + Duration::from_millis(150)));
        assert!(sched.record_stage_at(100, PreparationStage::DetailedWindowReady, t0 + Duration::from_millis(600)));

        // Stale generation 99 cannot overwrite generation 100.
        assert!(!sched.record_stage_at(99, PreparationStage::PcmReady, t0 + Duration::from_millis(700)));
        assert_eq!(sched.stage(), PreparationStage::DetailedWindowReady);
        assert_eq!(sched.metrics().generation, 100);
        assert_eq!(sched.metrics().analysis_queue_wait(), Some(Duration::from_millis(30)));
        assert_eq!(sched.metrics().discovery_to_l2_latency(), Some(Duration::from_millis(600)));

        // Recording deadline missed updates stage and reason cleanly.
        assert!(sched.record_deadline_missed(100, "network stall before early exit"));
        assert_eq!(sched.stage(), PreparationStage::DeadlineMissed);
        assert_eq!(
            sched.metrics().missed_deadline_reason.as_deref(),
            Some("network stall before early exit")
        );
    }
}
