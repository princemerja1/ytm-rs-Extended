//! Control-plane coordinator (`AutoMixController`) owned by the `"audio"` thread.
//!
//! Instantiated ONLY when experimental dual-deck mode is enabled (`YTM_AUTOMIX_DEV`).
//! Coordinates:
//! - Two bounded, reusable `DecodeWorker`s (`automix-dec-a`, `automix-dec-b`) with nonzero entry support.
//! - Preallocated bounded SPSC PCM ring buffers (~3-4 s per deck) with off-callback seek/start priming.
//! - Proactive prefetch-time incoming analysis via `stream::bounded_decoder` (never lifts prefetch limit).
//! - Multi-resolution Layer-A compact structural fingerprints merged across track lifetime and seeks.
//! - `ProactiveScheduler` deadline tracking, monotonic `analysis_epoch` rejection, and L1 hold-off gating.
//! - `TransitionStateMachine` (strict generation checking & exactly-once commit).
//! - Sample-accurate transition arming on `DualDeckMixer`'s `SharedClock`.
//! - Non-RT deferred destruction of retired `PcmConsumer`s.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded};

use crate::audio::AudioStatus;
use crate::stream::Shared;

use super::analysis::structure::{CompactStructuralContext, StructureAnalyzer};
use super::analysis::{AnalysisLevel, AnalysisWorker, FeatureTimeline, PlaybackProtectionMonitor};
use super::buffer::pcm_ring;
use super::deck::DeckControl;
use super::decoder::{BoxedAudioSource, DecodeJob, DecodeWorker, wait_ring_primed};
use super::diagnostics::{AutoMixDiagnostics, DiagnosticsSnapshot};
use super::mixer::{DualDeckMixer, MixerChannels, MixerCmd, MixerEvent};
use super::scheduler::{PrepBudgetInputs, PreparationStage, ProactiveScheduler};
use super::transition::{StateEvent, StepOutcome, TransitionState, TransitionStateMachine};
use super::{AudioFormat, CancelReason, DeckId, DevConfig, TransitionEvent, TransitionSchedule};

/// Minimum frames to prime off-callback before loading a fresh primary ring (eliminates seek underruns).
const PRIMARY_PRIME_MIN_FRAMES: usize = 1024;
/// Maximum off-callback wait for primary ring priming on seek/start.
const PRIMARY_PRIME_MAX_WAIT: Duration = Duration::from_millis(45);
/// Maximum off-callback wait for secondary seek/discard confirmation before loading Deck B.
const SECONDARY_SEEK_PRIME_MAX_WAIT: Duration = Duration::from_millis(250);
/// Sentinel stored in `actual_start_ms` before the decode worker reports its landed seek position.
const SEEK_PENDING_SENTINEL: u64 = u64::MAX;

/// Control-plane events returned to `audio::run` after polling the dual-deck engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControllerNotice {
    TransitionStarted { out_generation: u64, in_generation: u64 },
    TransitionCommitted { generation: u64, duration_ms: u64, stream_ms: u64 },
    TransitionCompleted { generation: u64 },
    TransitionCancelled { out_generation: u64, in_generation: u64, reason: CancelReason },
    Finished { generation: u64 },
    Interrupted { generation: u64, at_ms: u64 },
    Error { generation: u64 },
}

/// Proactively analyzed upcoming track state (populated from `Backend::prefetch` BEFORE Deck B stages).
struct ProactiveIncoming {
    after_generation: u64,
    video_id: String,
    shared: Arc<Shared>,
    duration_ms: u64,
    analysis_epoch: u64,
    cancel_flag: Arc<AtomicBool>,
    timeline: Option<Arc<FeatureTimeline>>,
    l2_ready: bool,
}

impl ProactiveIncoming {
    fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::Release);
    }
}

/// Non-RT owner of the dual-deck subsystem. Lives on the `"audio"` thread (or test harness).
pub struct AutoMixController {
    config: DevConfig,
    format: AudioFormat,
    capacity_frames: usize,
    workers: [DecodeWorker; 2],
    /// Maps logical Primary -> physical worker slot index (flips on every deck rotation!).
    primary_worker: usize,
    primary: DeckControl,
    secondary: DeckControl,
    sm: TransitionStateMachine,
    channels: MixerChannels,
    armed_schedule: Option<TransitionSchedule>,
    armed_plan: Option<crate::automix::planner::types::TransitionPlan>,
    last_diag_log: Instant,
    analysis_worker: Option<AnalysisWorker>,
    secondary_pcm_ready_logged: bool,
    /// Phase 6.3 proactive deadline & epoch scheduler.
    scheduler: ProactiveScheduler,
    /// Monotonic epochs matching `AnalysisJob::job_id` to prevent stale out-of-order overwrites.
    primary_analysis_epoch: u64,
    primary_early_analysis_epoch: u64,
    primary_early_window_submitted: bool,
    secondary_analysis_epoch: u64,
    secondary_analysis_cancel: Option<Arc<AtomicBool>>,
    secondary_l2_ready: bool,
    /// Bounded channel receiving Layer-A full-track compact structural fingerprint scans.
    structural_tx: Sender<(u64, CompactStructuralContext)>,
    structural_rx: Receiver<(u64, CompactStructuralContext)>,
    primary_structural_epoch: u64,
    primary_structural_cancel: Option<Arc<AtomicBool>>,
    primary_structural_ctx: Option<CompactStructuralContext>,
    /// NEW-02: Coexisting Layer-B timelines for primary track so early-exit refinement never
    /// overwrites the `[dur-45..dur]` outro L2 timeline (and vice versa).
    primary_outro_timeline: Option<Arc<FeatureTimeline>>,
    primary_early_timeline: Option<Arc<FeatureTimeline>>,
    /// Proactively analyzed next track discovered via `AudioCmd::PrefetchReady`.
    proactive_incoming: Option<ProactiveIncoming>,
    /// Actual cued start source position (ms) of the currently staged secondary deck.
    secondary_cued_start_ms: u64,
    secondary_norm_gain_bits: AtomicU32,
}

impl AutoMixController {
    /// Construct the dual-deck controller and its paired real-time `DualDeckMixer` source.
    /// Caller attaches the returned `DualDeckMixer` to `output.mixer` upstream of `Bridge`.
    pub fn new(config: DevConfig, format: AudioFormat, upstream_status: Option<Arc<AudioStatus>>) -> (Self, DualDeckMixer) {
        let diagnostics = Arc::new(AutoMixDiagnostics::new());
        let (mixer, channels) = DualDeckMixer::new(format, upstream_status, diagnostics.clone(), config.log_diagnostics);
        let capacity_frames = format.frames_for_duration(Duration::from_millis(config.buffer_ms as u64)).max(1024) as usize;

        let worker_a = DecodeWorker::spawn("automix-dec-a", diagnostics.clone());
        let worker_b = DecodeWorker::spawn("automix-dec-b", diagnostics);
        let analysis_worker = Some(AnalysisWorker::new(PlaybackProtectionMonitor::for_capacity(config.buffer_ms as usize)));
        let (structural_tx, structural_rx) = bounded::<(u64, CompactStructuralContext)>(4);

        let controller = Self {
            config,
            format,
            capacity_frames,
            workers: [worker_a, worker_b],
            primary_worker: 0,
            primary: DeckControl::empty(DeckId::A),
            secondary: DeckControl::empty(DeckId::B),
            sm: TransitionStateMachine::new(true),
            channels,
            armed_schedule: None,
            armed_plan: None,
            last_diag_log: Instant::now(),
            analysis_worker,
            secondary_pcm_ready_logged: false,
            scheduler: ProactiveScheduler::new(),
            primary_analysis_epoch: 0,
            primary_early_analysis_epoch: 0,
            primary_early_window_submitted: false,
            secondary_analysis_epoch: 0,
            secondary_analysis_cancel: None,
            secondary_l2_ready: false,
            structural_tx,
            structural_rx,
            primary_structural_epoch: 0,
            primary_structural_cancel: None,
            primary_structural_ctx: None,
            primary_outro_timeline: None,
            primary_early_timeline: None,
            proactive_incoming: None,
            secondary_cued_start_ms: 0,
            secondary_norm_gain_bits: AtomicU32::new(1.0f32.to_bits()),
        };
        (controller, mixer)
    }

    pub const fn config(&self) -> DevConfig {
        self.config
    }

    pub const fn format(&self) -> AudioFormat {
        self.format
    }

    pub const fn state(&self) -> TransitionState {
        self.sm.state()
    }

    pub const fn primary_generation(&self) -> u64 {
        self.primary.generation
    }

    pub const fn secondary_generation(&self) -> u64 {
        self.secondary.generation
    }

    pub fn primary_shared(&self) -> Option<Arc<Shared>> {
        self.primary.shared.clone()
    }

    pub fn secondary_shared(&self) -> Option<Arc<Shared>> {
        self.secondary.shared.clone()
    }

    pub fn is_committed(&self) -> bool {
        self.sm.state() == TransitionState::Committed
    }

    pub fn scheduler(&self) -> &ProactiveScheduler {
        &self.scheduler
    }

    pub fn secondary_cued_start_ms(&self) -> u64 {
        self.secondary_cued_start_ms
    }

    /// Source position of whichever deck currently owns playback (`secondary` once
    /// `TransitionCommitted` fires, otherwise `primary`).
    pub fn active_source_ms(&self) -> u64 {
        self.channels.clock_telemetry.active_source_ms()
    }

    pub fn primary_source_ms(&self) -> u64 {
        self.channels.clock_telemetry.primary_source_ms()
    }

    pub fn primary_buffer_occupancy_frames(&self) -> usize {
        self.primary.meta.as_ref().map_or(0, |m| m.occupancy_frames())
    }

    pub fn secondary_buffer_occupancy_frames(&self) -> usize {
        self.secondary.meta.as_ref().map_or(0, |m| m.occupancy_frames())
    }

    pub fn rendered_frames(&self) -> u64 {
        self.channels.clock_telemetry.rendered_frames()
    }

    pub fn primary_timeline(&self) -> Option<Arc<FeatureTimeline>> {
        self.primary.timeline.clone()
    }

    pub fn secondary_timeline(&self) -> Option<Arc<FeatureTimeline>> {
        self.secondary.timeline.clone()
    }

    pub fn proactive_incoming_timeline(&self) -> Option<Arc<FeatureTimeline>> {
        self.proactive_incoming.as_ref().and_then(|p| p.timeline.clone())
    }

    #[cfg(test)]
    pub fn test_proactive_epoch(&self) -> Option<u64> {
        self.proactive_incoming.as_ref().map(|p| p.analysis_epoch)
    }

    #[cfg(test)]
    pub fn test_secondary_analysis_epoch(&self) -> u64 {
        self.secondary_analysis_epoch
    }

    #[cfg(test)]
    pub fn test_install_primary_dual_timelines(
        &mut self,
        outro: Arc<FeatureTimeline>,
        early: Arc<FeatureTimeline>,
        cur_pos_secs: f32,
    ) {
        self.primary_outro_timeline = Some(outro);
        self.primary_early_timeline = Some(early);
        self.select_active_primary_timeline(cur_pos_secs);
    }

    #[cfg(test)]
    pub fn test_select_active_primary_timeline(&mut self, cur_pos_secs: f32) {
        self.select_active_primary_timeline(cur_pos_secs);
    }

    #[cfg(test)]
    pub fn test_has_both_primary_windows(&self) -> bool {
        self.primary_outro_timeline.is_some() && self.primary_early_timeline.is_some()
    }

    pub fn analysis_worker(&self) -> Option<&AnalysisWorker> {
        self.analysis_worker.as_ref()
    }

    pub fn set_output_latency_ms(&self, ms: u32) {
        self.channels.clock_telemetry.set_output_latency_ms(ms);
    }

    pub fn diagnostics(&self) -> DiagnosticsSnapshot {
        self.channels.diagnostics.snapshot()
    }

    pub fn set_volume(&self, v: f32) {
        self.channels.volume_bits.store(v.clamp(0.0, 2.0).to_bits(), Ordering::Relaxed);
        let _ = self.channels.cmd_tx.send(MixerCmd::SetVolume(v));
    }

    pub fn set_norm_gain(&self, generation: u64, gain: f32) {
        if self.secondary.generation == generation {
            self.secondary_norm_gain_bits.store(gain.to_bits(), Ordering::Relaxed);
        }
        let _ = self.channels.cmd_tx.send(MixerCmd::SetNormGain { generation, gain });
    }

    pub fn set_paused(&mut self, paused: bool, instant: bool) {
        let ev = if paused { StateEvent::Pause } else { StateEvent::Resume };
        let _ = self.sm.apply(ev);
        let _ = self.channels.cmd_tx.send(MixerCmd::SetPaused { paused, instant });
    }

    pub fn on_device_lost(&mut self) {
        let _ = self.sm.apply(StateEvent::DeviceLost);
        self.cancel_secondary(CancelReason::DeviceLost);
    }

    pub fn on_destination_changed(&mut self) {
        let _ = self.sm.apply(StateEvent::DestinationChanged);
    }

    pub fn on_speed_changed(&mut self, speed: f32) {
        let speed_milli = (speed * 1000.0).round() as u32;
        if matches!(self.sm.apply(StateEvent::SpeedChanged { speed_milli }), StepOutcome::Accepted { .. }) {
            self.cancel_secondary(CancelReason::Disabled);
        }
    }

    /// Reclaim any retired `PcmConsumer`s sent from the RT thread so ring buffers are always
    /// deallocated off the audio callback.
    pub fn reclaim_dropped(&self) {
        while let Ok(consumer) = self.channels.drop_rx.try_recv() {
            drop(consumer);
        }
    }

    /// Phase 6.3 proactive preparation: invoked as soon as `Backend::prefetch` resolves and buffers
    /// the next queue item's `Arc<Shared>`. Launches bounded incoming analysis via `stream::bounded_decoder`
    /// without staging Deck B or lifting the prefetch block limit!
    pub fn on_prefetch_ready(&mut self, after_generation: u64, video_id: String, shared: Arc<Shared>, duration_ms: u64) {
        // REV-04 & NEW-01: Accept `PrefetchReady` both during single-deck playback (`after == primary`)
        // AND during the post-commit tail of a transition (`is_committed() && after == secondary`).
        let is_post_commit = self.is_committed() && after_generation == self.secondary.generation;
        let valid_after = after_generation == self.primary.generation || is_post_commit;
        if self.config.force_fixed || !valid_after || after_generation == 0 || shared.feed {
            return;
        }
        if self.proactive_incoming.as_ref().is_some_and(|p| p.video_id == video_id && Arc::ptr_eq(&p.shared, &shared)) {
            return;
        }
        if let Some(old) = self.proactive_incoming.take() {
            old.cancel();
        }

        // NEW-01: During `Committed` tail, allocate a strictly fresh auxiliary epoch so we NEVER
        // collide with Track 2's active `secondary_analysis_epoch` or clobber Track 2's scheduler
        // metrics (`adopt_proactive` installs it cleanly at `TransitionCompleted`), AND compute
        // Track 3's deadline against Track 2 (`self.secondary`), NOT Track 1's remaining 1-2 s!
        let epoch = if is_post_commit {
            self.scheduler.allocate_auxiliary_epoch()
        } else {
            self.scheduler.record_stage(after_generation, PreparationStage::NextTrackDiscovered);
            self.scheduler.record_stage(after_generation, PreparationStage::PrefetchAvailable);
            self.scheduler.current_epoch()
        };

        log::info!(
            "automix: [NEXT_TRACK_DISCOVERED] after_gen={} video_id={} dur={}ms epoch={} post_commit={}",
            after_generation,
            video_id,
            duration_ms,
            epoch,
            is_post_commit
        );
        log::info!(
            "automix: [PREFETCH_READY] after_gen={} video_id={} epoch={} (bounded reader, limit preserved)",
            after_generation,
            video_id,
            epoch
        );

        let cancel = Arc::new(AtomicBool::new(false));
        let eff_dur = if duration_ms > 0 { duration_ms } else { shared.duration_ms };
        if let Some(worker) = &self.analysis_worker {
            let (cur_pos, out_dur, anchor_tl) = if is_post_commit {
                (
                    self.channels.clock_telemetry.secondary_source_ms() as f32 / 1000.0,
                    self.secondary.duration_ms as f32 / 1000.0,
                    self.secondary.timeline.as_ref(),
                )
            } else {
                (
                    self.primary_source_ms() as f32 / 1000.0,
                    self.primary.duration_ms as f32 / 1000.0,
                    self.primary.timeline.as_ref(),
                )
            };
            let target_exit = anchor_tl.map_or(out_dur, |tl| {
                crate::automix::planner::TransitionPlanner::new().earliest_feasible_exit_secs(tl, cur_pos, out_dur)
            });
            let deadline = self.scheduler.compute_analysis_deadline(cur_pos, target_exit);
            if !is_post_commit {
                self.scheduler.record_analysis_submitted(after_generation, epoch);
            }
            log::info!(
                "automix: [ANALYSIS_SUBMITTED] role=ProactiveIncoming epoch={} target_exit={:.1}s deadline={:.1}s",
                epoch,
                target_exit,
                deadline.as_secs_f32()
            );
            spawn_analysis_feeder(
                worker.sender(),
                epoch,
                shared.clone(),
                cancel.clone(),
                FeederRole::ProactiveIncoming { duration_ms: eff_dur },
                deadline,
            );
        }

        self.proactive_incoming = Some(ProactiveIncoming {
            after_generation,
            video_id,
            shared,
            duration_ms: eff_dur,
            analysis_epoch: epoch,
            cancel_flag: cancel,
            timeline: None,
            l2_ready: false,
        });
    }

    /// Cancel any proactive incoming preparation (called on queue mutation, repeat change, or skip).
    pub fn clear_proactive_prefetch(&mut self) {
        if let Some(old) = self.proactive_incoming.take() {
            old.cancel();
            let _ = self.scheduler.invalidate_on_queue_change();
        }
    }

    /// Dynamic plan-aware staging trigger replacing hardcoded `d - 16s` (Phase 6.3).
    /// Allows secondary decoder staging ahead of an eligible early redundant-chorus exit!
    pub fn should_stage_secondary(&mut self, current_pos: Duration, total_duration: Duration) -> bool {
        let dur_secs = total_duration.as_secs_f32();
        let pos_secs = current_pos.as_secs_f32();
        if dur_secs <= 6.0 {
            return false;
        }
        if self.config.force_fixed {
            let lead = self.config.stage_before().min(total_duration / 2);
            return current_pos + lead >= total_duration;
        }

        let earliest_exit = self.primary.timeline.as_ref().map(|tl| {
            let planner = crate::automix::planner::TransitionPlanner::new();
            planner.earliest_feasible_exit_secs(tl, pos_secs, dur_secs)
        });
        let incoming_l2_done = self.proactive_incoming.as_ref().is_some_and(|p| p.l2_ready);
        let inputs = PrepBudgetInputs {
            outgoing_duration_secs: dur_secs,
            current_pos_secs: pos_secs,
            earliest_feasible_exit_secs: earliest_exit,
            estimated_incoming_analysis_secs: if incoming_l2_done { 0.5 } else { 4.5 },
            estimated_decoder_seek_secs: 1.0,
            pcm_buffer_target_secs: (self.config.buffer_ms as f32 / 1000.0).clamp(2.0, 4.0),
            safety_margin_secs: 6.0,
        };
        let trigger_secs = self.scheduler.compute_stage_trigger_secs(&inputs);
        let default_trigger = (dur_secs - self.config.stage_before().as_secs_f32().min(dur_secs * 0.5)).max(0.0);
        let effective_trigger = trigger_secs.min(default_trigger);
        if earliest_exit.is_some() {
            self.scheduler.update_deadlines(self.primary.generation, &inputs);
        }
        pos_secs >= effective_trigger
    }

    /// Start playing a new primary track on Deck A, cancelling any previous primary & secondary tracks.
    ///
    /// Phase 6.3 improvements:
    /// - Preserves valid `primary_structural_ctx` and existing `primary.timeline` on same-generation seeks
    ///   (eliminating coverage loss & redundant re-analysis across seeks).
    /// - Primes the new primary ring off-callback (`wait_ring_primed`) before `MixerCmd::LoadPrimary`
    ///   (eliminating Gen 12 seek `ur=2` underruns).
    /// - Launches a bounded Layer-A compact structural fingerprint scan for full-track repetition context.
    #[allow(clippy::too_many_arguments)]
    pub fn start_primary(
        &mut self,
        generation: u64,
        source: BoxedAudioSource,
        shared: Option<Arc<Shared>>,
        start_source_ms: u64,
        duration_ms: u64,
        norm_gain: f32,
        seekable: bool,
    ) {
        self.reclaim_dropped();
        let src_format = AudioFormat::new(source.sample_rate().get(), source.channels().get());
        let is_same_gen_seek = generation != 0 && generation == self.primary.generation;
        let preserved_timeline = if is_same_gen_seek { self.primary.timeline.clone() } else { None };
        let preserved_outro_tl = if is_same_gen_seek { self.primary_outro_timeline.clone() } else { None };
        let preserved_early_tl = if is_same_gen_seek { self.primary_early_timeline.clone() } else { None };
        let preserved_structural = if is_same_gen_seek { self.primary_structural_ctx.clone() } else { None };

        // Cancel existing secondary & primary decode jobs before loading the new primary.
        if let Some(c) = self.secondary_analysis_cancel.take() {
            c.store(true, Ordering::Release);
        }
        self.secondary.cancel_and_clear(shared.as_ref());
        self.primary.cancel_and_clear(shared.as_ref());
        self.armed_schedule = None;
        self.armed_plan = None;
        self.secondary_l2_ready = false;
        self.secondary_cued_start_ms = 0;
        self.secondary_analysis_epoch = 0;

        if is_same_gen_seek {
            let _ = self.scheduler.invalidate_on_seek(start_source_ms as f32 / 1000.0);
        } else {
            self.clear_proactive_prefetch();
            if let Some(c) = self.primary_structural_cancel.take() {
                c.store(true, Ordering::Release);
            }
            self.primary_structural_ctx = None;
            self.primary_outro_timeline = None;
            self.primary_early_timeline = None;
            self.primary_early_analysis_epoch = 0;
            self.primary_early_window_submitted = false;
        }

        let _ = self.sm.apply(StateEvent::Play { generation });

        let (producer, consumer, meta) = pcm_ring(generation, self.format, self.capacity_frames);
        let cancel = Arc::new(AtomicBool::new(false));
        let job = DecodeJob { generation, source, producer, target_format: self.format, cancel: cancel.clone() };
        let _ = self.workers[self.primary_worker].submit(job);

        // Prime the new primary ring buffer off-callback so DualDeckMixer starts with real PCM
        // instead of hitting 0-frame underruns during worker wake + Opus seek preroll (D-63-08).
        let _primed = wait_ring_primed(&meta, PRIMARY_PRIME_MIN_FRAMES, PRIMARY_PRIME_MAX_WAIT);

        self.primary.generation = generation;
        self.primary.shared = shared.clone();
        self.primary.cancel_flag = Some(cancel.clone());
        self.primary.meta = Some(meta);
        self.primary.duration_ms = duration_ms;
        self.primary.fallback_duration_ms = duration_ms;
        self.primary.seekable = seekable;
        if let Some(tl) = preserved_timeline {
            self.primary.timeline = Some(tl);
        }
        if let Some(tl) = preserved_outro_tl {
            self.primary_outro_timeline = Some(tl);
        }
        if let Some(tl) = preserved_early_tl {
            self.primary_early_timeline = Some(tl);
        }
        if let Some(ctx) = preserved_structural {
            self.primary_structural_ctx = Some(ctx);
        }
        if is_same_gen_seek {
            self.select_active_primary_timeline(start_source_ms as f32 / 1000.0);
        }

        log::info!(
            "automix: [PRIMARY_DECK_READY] gen={}, duration={}ms, start_pos={}ms, same_gen_seek={}",
            generation,
            duration_ms,
            start_source_ms,
            is_same_gen_seek
        );

        if !self.config.force_fixed
            && let Some(worker) = &self.analysis_worker
            && let Some(s) = shared.as_ref()
        {
            let dur_secs = duration_ms as f32 / 1000.0;
            let start_secs = start_source_ms as f32 / 1000.0;
            let existing_covers_outro = self.primary.timeline.as_ref().is_some_and(|tl| {
                tl.availability().rhythm && dur_secs > 5.0 && tl.analyzed_end_secs() + 4.0 >= dur_secs && tl.analyzed_start_secs() <= start_secs.max(dur_secs - 45.0)
            });

            if !existing_covers_outro {
                // REV-08: Use auxiliary epoch so primary scans never overwrite the active upcoming-track epoch.
                let epoch = self.scheduler.allocate_auxiliary_epoch();
                self.primary_analysis_epoch = epoch;
                let deadline = self.scheduler.compute_analysis_deadline(start_secs, dur_secs);
                log::info!(
                    "automix: [ANALYSIS_SUBMITTED] role=Outgoing gen={} epoch={} deadline={:.1}s",
                    generation,
                    epoch,
                    deadline.as_secs_f32()
                );
                spawn_analysis_feeder(
                    worker.sender(),
                    epoch,
                    s.clone(),
                    cancel,
                    FeederRole::Outgoing { start_source_ms, duration_ms },
                    deadline,
                );
            }

            // Spawn Layer-A compact structural scan if we don't yet have broad coverage of the track
            let needs_structural = self.primary_structural_ctx.as_ref().is_none_or(|c| c.coverage_ratio < 0.70);
            if needs_structural && !s.feed {
                self.spawn_primary_compact_structural_scan(s.clone(), duration_ms);
            }
        }

        let _ = self.channels.cmd_tx.send(MixerCmd::LoadPrimary {
            generation,
            consumer,
            source_format: src_format,
            start_source_ms,
            duration_ms,
            norm_gain,
        });
    }

    fn spawn_primary_compact_structural_scan(&mut self, shared: Arc<Shared>, duration_ms: u64) {
        if let Some(old) = self.primary_structural_cancel.take() {
            old.store(true, Ordering::Release);
        }
        let epoch = self.scheduler.allocate_auxiliary_epoch();
        self.primary_structural_epoch = epoch;
        let cancel = Arc::new(AtomicBool::new(false));
        self.primary_structural_cancel = Some(cancel.clone());
        let tx = self.structural_tx.clone();
        spawn_compact_structural_feeder(tx, epoch, shared, duration_ms, cancel);
    }

    /// Stage the next track on Deck B (background decoding + bounded PCM ring buffer)
    /// and schedule a sample-accurate transition anchored to the shared output-frame clock.
    ///
    /// Phase 6.3:
    /// - Inherits any already-completed proactive incoming timeline (Level 2 ready before staging!).
    /// - Executes nonzero incoming entry (`incoming_start_secs > 0`) via `DecodeWorker::submit_at`,
    ///   measuring `SECONDARY_SEEK_REQUESTED` vs `SECONDARY_SEEK_ACTUAL` and passing exact `start_source_ms`
    ///   to `DualDeckMixer` so UI position & lyrics remain sample-accurate.
    #[allow(clippy::too_many_arguments)]
    pub fn stage_secondary(
        &mut self,
        after_generation: u64,
        generation: u64,
        source: BoxedAudioSource,
        shared: Option<Arc<Shared>>,
        fallback_duration_ms: u64,
        norm_gain: f32,
        explicit_schedule: Option<TransitionSchedule>,
    ) -> bool {
        self.reclaim_dropped();
        if after_generation != self.primary.generation || generation == 0 {
            self.channels.diagnostics.stale_events_rejected.fetch_add(1, Ordering::Relaxed);
            if let Some(s) = shared
                && self.primary.shared.as_ref().is_none_or(|p| !Arc::ptr_eq(p, &s))
            {
                s.cancel();
            }
            return false;
        }

        // Cancel any previously staged secondary track cleanly.
        if let Some(c) = self.secondary_analysis_cancel.take() {
            c.store(true, Ordering::Release);
        }
        self.secondary.cancel_and_clear(self.primary.shared.as_ref());
        self.armed_schedule = None;
        self.armed_plan = None;
        self.secondary_pcm_ready_logged = false;
        self.secondary_l2_ready = false;
        self.secondary_cued_start_ms = 0;
        self.secondary_norm_gain_bits.store(norm_gain.to_bits(), Ordering::Relaxed);

        if !matches!(self.sm.apply(StateEvent::BeginPrepareNext { after_gen: after_generation, next_gen: generation }), StepOutcome::Accepted { .. }) {
            self.channels.diagnostics.stale_events_rejected.fetch_add(1, Ordering::Relaxed);
            return false;
        }

        // REV-08: Rebind proactive metrics (previously keyed by `after_generation`) to `generation`
        // so all subsequent secondary stage/L1/L2/PCM/Armed/Started updates are accepted cleanly.
        self.scheduler.bind_secondary_generation(after_generation, generation);

        let dur_ms = shared.as_ref().map_or(fallback_duration_ms, |s| if s.duration_ms > 0 { s.duration_ms } else { fallback_duration_ms });

        // REV-09: Inherit proactive incoming analysis ONLY if `Arc::ptr_eq` strictly matches this
        // staged stream (preventing cross-track timeline poisoning) and retain its cancel flag!
        let mut inherited_timeline: Option<Arc<FeatureTimeline>> = None;
        let mut inherited_epoch: Option<u64> = None;
        let mut inherited_l2 = false;
        if let Some(pro) = self.proactive_incoming.take() {
            let matches_stream = shared.as_ref().is_some_and(|s| Arc::ptr_eq(s, &pro.shared));
            if matches_stream {
                inherited_timeline = pro.timeline;
                inherited_epoch = Some(pro.analysis_epoch);
                inherited_l2 = pro.l2_ready;
                self.secondary_analysis_cancel = Some(pro.cancel_flag);
            } else {
                pro.cancel();
            }
        }

        self.secondary.generation = generation;
        self.secondary.shared = shared.clone();
        self.secondary.duration_ms = dur_ms;
        self.secondary.fallback_duration_ms = fallback_duration_ms;
        self.secondary.seekable = false;
        self.secondary.timeline = inherited_timeline;
        self.secondary_l2_ready = inherited_l2;
        if let Some(ep) = inherited_epoch {
            self.secondary_analysis_epoch = ep;
        }

        // Compute candidate plan BEFORE starting Deck B decode so we can execute nonzero incoming_start_secs!
        let pre_plan = if explicit_schedule.is_none() && !self.config.force_fixed && self.secondary_l2_ready {
            self.compute_intelligent_schedule(after_generation, generation)
        } else {
            None
        };
        let requested_in_start_ms = pre_plan
            .as_ref()
            .map_or(0, |(_, p)| (p.incoming_start_secs.max(0.0) * 1000.0).round() as u64);

        let mut src_format = AudioFormat::new(source.sample_rate().get(), source.channels().get());
        let (producer, mut consumer, mut meta) = pcm_ring(generation, self.format, self.capacity_frames);
        let mut cancel = Arc::new(AtomicBool::new(false));
        let secondary_worker = 1 - self.primary_worker;
        let job = DecodeJob { generation, source, producer, target_format: self.format, cancel: cancel.clone() };

        let actual_in_start_ms = if requested_in_start_ms >= 250 {
            self.scheduler.record_stage(generation, PreparationStage::DecoderSeekRequested);
            log::info!(
                "automix: [SECONDARY_SEEK_REQUESTED] gen={} requested_ms={}",
                generation,
                requested_in_start_ms
            );
            let actual_atom = Arc::new(AtomicU64::new(SEEK_PENDING_SENTINEL));
            if self.workers[secondary_worker].submit_at(job, requested_in_start_ms, Some(actual_atom.clone())).is_err() {
                let _ = self.sm.apply(StateEvent::NextFailed { after_gen: after_generation, next_gen: generation });
                return false;
            }
            let _ = wait_ring_primed(&meta, 512, SECONDARY_SEEK_PRIME_MAX_WAIT);
            let landed = actual_atom.load(Ordering::Acquire);
            if landed == SEEK_PENDING_SENTINEL {
                // REV-02: Never coerce SEEK_PENDING_SENTINEL to 0 while the seek worker is still
                // running on the same ring! Cancel the timed-out seek job immediately and either
                // replace it with a clean 0:00 job on a fresh ring or abort staging cleanly.
                cancel.store(true, Ordering::Release);
                log::warn!(
                    "automix: [SECONDARY_SEEK_TIMEOUT] gen={} requested_ms={} exceeded {:?}; cancelling timed-out seek job",
                    generation,
                    requested_in_start_ms,
                    SECONDARY_SEEK_PRIME_MAX_WAIT
                );
                if let Some(s) = shared.as_ref()
                    && let Ok(fresh_src) = crate::stream::decoder(s.clone(), false)
                {
                    use rodio::Source;
                    src_format = AudioFormat::new(fresh_src.sample_rate().get(), fresh_src.channels().get());
                    let (p2, c2, m2) = pcm_ring(generation, self.format, self.capacity_frames);
                    let cancel2 = Arc::new(AtomicBool::new(false));
                    let fresh_job = DecodeJob {
                        generation,
                        source: Box::new(fresh_src),
                        producer: p2,
                        target_format: self.format,
                        cancel: cancel2.clone(),
                    };
                    if self.workers[secondary_worker].submit(fresh_job).is_err() {
                        let _ = self.sm.apply(StateEvent::NextFailed { after_gen: after_generation, next_gen: generation });
                        return false;
                    }
                    consumer = c2;
                    meta = m2;
                    cancel = cancel2;
                    0
                } else {
                    let _ = self.sm.apply(StateEvent::NextFailed { after_gen: after_generation, next_gen: generation });
                    return false;
                }
            } else {
                log::info!(
                    "automix: [SECONDARY_SEEK_ACTUAL] gen={} requested_ms={} actual_ms={}",
                    generation,
                    requested_in_start_ms,
                    landed
                );
                landed
            }
        } else {
            if self.workers[secondary_worker].submit(job).is_err() {
                let _ = self.sm.apply(StateEvent::NextFailed { after_gen: after_generation, next_gen: generation });
                return false;
            }
            0
        };

        self.secondary_cued_start_ms = actual_in_start_ms;
        self.secondary.cancel_flag = Some(cancel.clone());
        self.secondary.meta = Some(meta);

        // Spawn bounded incoming analysis ONLY if proactive preparation did not already cover this track
        // (or if an inherited proactive entry had already been cancelled without producing a timeline).
        let inherited_active = inherited_epoch.is_some()
            && (self.secondary_l2_ready
                || self.secondary_analysis_cancel.as_ref().is_some_and(|c| !c.load(Ordering::Relaxed)));
        if !self.config.force_fixed
            && !inherited_active
            && let Some(worker) = &self.analysis_worker
            && let Some(s) = shared.as_ref()
        {
            let epoch = self.scheduler.next_epoch();
            self.secondary_analysis_epoch = epoch;
            let cur_pos = self.primary_source_ms() as f32 / 1000.0;
            let out_dur = self.primary.duration_ms as f32 / 1000.0;
            let deadline = self.scheduler.compute_analysis_deadline(cur_pos, out_dur);
            self.scheduler.record_analysis_submitted(generation, epoch);
            let analysis_cancel = Arc::new(AtomicBool::new(false));
            self.secondary_analysis_cancel = Some(analysis_cancel.clone());
            log::info!(
                "automix: [ANALYSIS_SUBMITTED] role=Incoming gen={} epoch={} deadline={:.1}s",
                generation,
                epoch,
                deadline.as_secs_f32()
            );
            spawn_analysis_feeder(
                worker.sender(),
                epoch,
                s.clone(),
                analysis_cancel,
                FeederRole::Incoming { duration_ms: dur_ms },
                deadline,
            );
        }

        let _ = self.channels.cmd_tx.send(MixerCmd::LoadSecondary {
            generation,
            consumer,
            source_format: src_format,
            start_source_ms: actual_in_start_ms,
            duration_ms: dur_ms,
            norm_gain,
        });

        log::info!(
            "automix: [SECONDARY_DECK_STAGED] gen={} behind gen={}, fallback_dur={}ms, cued_in_ms={}, proactive_l2={}",
            generation,
            after_generation,
            dur_ms,
            actual_in_start_ms,
            self.secondary_l2_ready
        );

        let _ = self.sm.apply(StateEvent::NextReady { after_gen: after_generation, next_gen: generation });

        // Compute sample-accurate schedule on the shared output-frame clock.
        let seek_matched = actual_in_start_ms.abs_diff(requested_in_start_ms) <= 250;
        let (schedule, plan) = if let Some(sched) = explicit_schedule {
            (Some(sched), None)
        } else if let Some((sched, plan)) = pre_plan.filter(|_| seek_matched) {
            (Some(sched), Some(plan))
        } else if !seek_matched {
            log::warn!(
                "automix: [FALLBACK_REASON] gen={} nonzero seek mismatch (req={}ms actual={}ms); arming conservative schedule",
                generation,
                requested_in_start_ms,
                actual_in_start_ms
            );
            (self.compute_default_schedule(after_generation, generation), None)
        } else if let Some((sched, plan)) = self.compute_intelligent_schedule(after_generation, generation) {
            // REV-10: Actually enforce the L1 hold-off gate while incoming L2 is still pending!
            let cur_out_secs = self.primary_source_ms() as f32 / 1000.0;
            let rem_secs = (plan.outgoing_end_secs - cur_out_secs).max(0.0);
            let incoming_l2_pending = !self.secondary_l2_ready && self.secondary_analysis_epoch > 0;
            if self.scheduler.should_hold_off_l1_arm(incoming_l2_pending, plan.scores.confidence, rem_secs) {
                log::info!(
                    "automix: [PLAN_RETAINED] Holding off initial low-confidence L1 plan {} (conf={:.2}, rem={:.1}s) while incoming L2 is in flight",
                    plan.style.as_str(),
                    plan.scores.confidence,
                    rem_secs
                );
                (self.compute_default_schedule(after_generation, generation), None)
            } else {
                (Some(sched), Some(plan))
            }
        } else {
            (self.compute_default_schedule(after_generation, generation), None)
        };

        if let Some(sched) = schedule
            && matches!(self.sm.apply(StateEvent::ArmTransition(sched)), StepOutcome::Accepted { .. })
        {
            self.armed_schedule = Some(sched);
            self.armed_plan = plan.clone();
            self.scheduler.record_stage(generation, PreparationStage::TransitionArmed);
            if let Some(p) = &plan
                && let Some(ctx) = self.build_transition_context(after_generation, generation)
            {
                Self::log_detailed_decision(&ctx, p, "Initial intelligent plan armed");
            }
            let _ = self.channels.cmd_tx.send(MixerCmd::ArmTransition(sched));
        }
        true
    }

    /// Re-cue an already-staged secondary deck to a newly selected nonzero incoming entry position
    /// BEFORE transition starts (off the audio callback). Returns true if actual cued position matches.
    ///
    /// REV-02 / REV-03: Never leaves a timed-out seek running on a ring reported as `0 ms`, and never
    /// leaves `DualDeckMixer::schedule` wiped to `None` if re-cue fails while controller retains a schedule.
    fn recue_secondary_to(&mut self, desired_start_ms: u64) -> bool {
        if matches!(self.sm.state(), TransitionState::Transitioning | TransitionState::Committed) {
            return false;
        }
        if desired_start_ms.abs_diff(self.secondary_cued_start_ms) <= 250 {
            return true;
        }
        let Some(shared) = self.secondary.shared.clone() else {
            return false;
        };
        let generation = self.secondary.generation;
        if generation == 0 {
            return false;
        }
        // Reject impossible non-seekable discards (> 60s) BEFORE touching live Deck B or mixer schedule (REV-03).
        if desired_start_ms > 60_000 && !shared.opus && shared.segments.is_none() {
            return false;
        }
        let Ok(source) = crate::stream::decoder(shared.clone(), false) else {
            return false;
        };
        use rodio::Source;
        let mut src_format = AudioFormat::new(source.sample_rate().get(), source.channels().get());
        let old_sched = self.armed_schedule;
        let old_cued_ms = self.secondary_cued_start_ms;

        // Cancel old secondary decode job cleanly without clearing shared stream or timeline
        if let Some(old_cancel) = self.secondary.cancel_flag.take() {
            old_cancel.store(true, Ordering::Release);
        }

        let (producer, mut consumer, mut meta) = pcm_ring(generation, self.format, self.capacity_frames);
        let mut cancel = Arc::new(AtomicBool::new(false));
        let secondary_worker = 1 - self.primary_worker;
        let job = DecodeJob { generation, source: Box::new(source), producer, target_format: self.format, cancel: cancel.clone() };
        let actual_atom = Arc::new(AtomicU64::new(SEEK_PENDING_SENTINEL));

        log::info!("automix: [SECONDARY_SEEK_REQUESTED] gen={} recue_ms={}", generation, desired_start_ms);
        if self.workers[secondary_worker].submit_at(job, desired_start_ms, Some(actual_atom.clone())).is_err() {
            return false;
        }
        let _ = wait_ring_primed(&meta, 512, SECONDARY_SEEK_PRIME_MAX_WAIT);
        let landed = actual_atom.load(Ordering::Acquire);
        let actual_ms = if landed == SEEK_PENDING_SENTINEL {
            // REV-02: Cancel timed-out seek and replace with a clean 0:00 job so frame 0 matches 0 ms!
            cancel.store(true, Ordering::Release);
            if let Ok(fresh_src) = crate::stream::decoder(shared.clone(), false) {
                src_format = AudioFormat::new(fresh_src.sample_rate().get(), fresh_src.channels().get());
                let (p2, c2, m2) = pcm_ring(generation, self.format, self.capacity_frames);
                let cancel2 = Arc::new(AtomicBool::new(false));
                let fresh_job = DecodeJob {
                    generation,
                    source: Box::new(fresh_src),
                    producer: p2,
                    target_format: self.format,
                    cancel: cancel2.clone(),
                };
                let _ = self.workers[secondary_worker].submit(fresh_job);
                consumer = c2;
                meta = m2;
                cancel = cancel2;
            }
            0
        } else {
            landed
        };
        log::info!(
            "automix: [SECONDARY_SEEK_ACTUAL] gen={} requested_ms={} actual_ms={}",
            generation,
            desired_start_ms,
            actual_ms
        );

        self.secondary.cancel_flag = Some(cancel);
        self.secondary.meta = Some(meta);
        self.secondary_cued_start_ms = actual_ms;

        let _ = self.channels.cmd_tx.send(MixerCmd::LoadSecondary {
            generation,
            consumer,
            source_format: src_format,
            start_source_ms: actual_ms,
            duration_ms: self.secondary.duration_ms,
            norm_gain: f32::from_bits(self.secondary_norm_gain_bits.load(Ordering::Relaxed)),
        });

        let matched = actual_ms.abs_diff(desired_start_ms) <= 250;
        if !matched {
            // REV-03: `LoadSecondary` cleared `DualDeckMixer::schedule = None`. Re-arm the
            // retained schedule (or conservative default if cued offset shifted) so Controller & Mixer
            // stay 100% synchronized and the transition still executes!
            let restore_sched = if old_cued_ms.abs_diff(actual_ms) <= 250 {
                old_sched
            } else {
                // NEW-06: Clear stale nonzero `armed_plan` when falling back to conservative default.
                self.armed_plan = None;
                self.compute_default_schedule(self.primary.generation, generation)
            };
            if let Some(sched) = restore_sched {
                self.armed_schedule = Some(sched);
                let _ = self.channels.cmd_tx.send(MixerCmd::ArmTransition(sched));
            }
        }
        matched
    }

    /// Access the armed intelligent transition plan if one was generated by the planner.
    pub fn armed_plan(&self) -> Option<&crate::automix::planner::types::TransitionPlan> {
        self.armed_plan.as_ref()
    }

    /// Attempt to re-plan with newly arrived musical analysis before transition start frame.
    ///
    /// Phase 6.3 progressive replacement policy:
    /// 1. Never modify an already-executing (`Transitioning`/`Committed`) or imminent (`< 150ms`) transition.
    /// 2. Hold off premature low-confidence L1 replacements (`conf < 0.35`) while incoming L2 is still
    ///    in flight and `> 3.0s` remain before transition exit (eliminating Gen 12->13 L1 lockout!).
    /// 3. Re-evaluate the incumbent plan using the SAME new feature set as candidate plans.
    /// 4. If a replacement selects a nonzero `incoming_start_secs`, re-cue Deck B BEFORE arming; if
    ///    re-cue fails, never arm a mismatched nonzero schedule!
    /// 5. Apply safety override, unsuitable-incumbent (`< 0.50` WITH real confidence `>= 0.30`), and `+0.04` hysteresis.
    pub fn try_replan_intelligent_schedule(&mut self) -> bool {
        if self.config.force_fixed {
            return false;
        }
        if matches!(self.sm.state(), TransitionState::Transitioning | TransitionState::Committed) {
            log::debug!("automix: [PLAN_RETAINED] Transition already executing ({:?})", self.sm.state());
            return false;
        }
        let out_gen = self.primary.generation;
        let in_gen = self.secondary.generation;
        if out_gen == 0 || in_gen == 0 {
            return false;
        }
        let cur_clock = self.rendered_frames();
        if let Some(armed) = &self.armed_schedule {
            let margin = self.format.frames_for_duration(Duration::from_millis(150));
            if cur_clock + margin >= armed.start_frame {
                log::debug!("automix: [PLAN_RETAINED] Past replan margin (clock={}, start={})", cur_clock, armed.start_frame);
                return false;
            }
        }

        let Some(ctx) = self.build_transition_context(out_gen, in_gen) else {
            return false;
        };
        let planner = crate::automix::planner::TransitionPlanner::new();
        let candidate = planner.plan(&ctx);
        if !candidate.is_currently_executable() || candidate.output_duration_frames == 0 {
            return false;
        }

        // Phase 6.3 L1 hold-off gate: never let a low-confidence Level-1-only plan lock out imminent Level 2!
        let cur_out_secs = ctx.current_outgoing_source_ms as f32 / 1000.0;
        let rem_before_exit = (candidate.outgoing_end_secs - cur_out_secs).max(0.0);
        let incoming_l2_pending = !self.secondary_l2_ready && self.secondary_analysis_epoch > 0;
        if self.armed_schedule.is_some()
            && self.scheduler.should_hold_off_l1_arm(incoming_l2_pending, candidate.scores.confidence, rem_before_exit)
        {
            log::info!(
                "automix: [PLAN_RETAINED] Holding off low-confidence L1 candidate {} (score={:.2}, conf={:.2}) while incoming L2 is in flight ({:.1}s remaining)",
                candidate.style.as_str(),
                candidate.scores.overall_score,
                candidate.scores.confidence,
                rem_before_exit
            );
            return false;
        }

        let replacement_reason = if let Some(incumbent) = &self.armed_plan {
            let reeval = planner.reevaluate_plan(incumbent, &ctx);
            let inc_score = reeval.scores.overall_score;
            let cand_score = candidate.scores.overall_score;
            let safety_override = reeval.scores.feasibility_score < 0.50
                || matches!(ctx.buffer_health, crate::automix::planner::context::BufferHealth::Starved);
            // Require meaningful evidence confidence (>= 0.30) before declaring incumbent unsuitable on a small 0.02 delta!
            let incumbent_unsuitable = inc_score < 0.50 && cand_score > inc_score + 0.02 && candidate.scores.confidence >= 0.30;
            let hysteresis_met = cand_score >= inc_score + 0.04;

            if !safety_override && !incumbent_unsuitable && !hysteresis_met {
                log::info!(
                    "automix: [PLAN_RETAINED] Incumbent {} re-evaluated score={:.2} (was {:.2}) retained over candidate {} (score={:.2}, conf={:.2}; hysteresis +0.04)",
                    reeval.style.as_str(),
                    inc_score,
                    incumbent.scores.overall_score,
                    candidate.style.as_str(),
                    cand_score,
                    candidate.scores.confidence
                );
                self.armed_plan = Some(reeval);
                return false;
            }

            if safety_override {
                format!("Safety override: incumbent {} infeasible/starved -> {} (score={:.2})", reeval.style.as_str(), candidate.style.as_str(), cand_score)
            } else if incumbent_unsuitable {
                format!("Incumbent {} unsuitable under verified evidence (reeval={:.2}) -> {} (score={:.2}, conf={:.2})", reeval.style.as_str(), inc_score, candidate.style.as_str(), cand_score, candidate.scores.confidence)
            } else {
                format!("Upgraded {} (reeval={:.2}) -> {} (score={:.2}, conf={:.2})", reeval.style.as_str(), inc_score, candidate.style.as_str(), cand_score, candidate.scores.confidence)
            }
        } else {
            "Initial intelligent plan armed".to_string()
        };

        // Ensure Deck B is actually cued to `candidate.incoming_start_secs` BEFORE arming!
        let desired_in_ms = (candidate.incoming_start_secs.max(0.0) * 1000.0).round() as u64;
        if desired_in_ms.abs_diff(self.secondary_cued_start_ms) > 250 {
            let lead_frames = candidate.output_start_frame.saturating_sub(self.rendered_frames());
            let min_recue_lead = self.format.frames_for_duration(Duration::from_millis(700));
            if lead_frames < min_recue_lead || !self.recue_secondary_to(desired_in_ms) {
                log::warn!(
                    "automix: [FALLBACK_REASON] Cannot safely re-cue gen={} to {}ms (cued={}ms); retaining current schedule",
                    in_gen,
                    desired_in_ms,
                    self.secondary_cued_start_ms
                );
                return false;
            }
        }

        let new_sched = candidate.to_schedule();
        Self::log_detailed_decision(&ctx, &candidate, &replacement_reason);

        if matches!(self.sm.apply(StateEvent::ArmTransition(new_sched)), StepOutcome::Accepted { .. }) {
            self.armed_schedule = Some(new_sched);
            self.armed_plan = Some(candidate);
            self.scheduler.record_stage(in_gen, PreparationStage::TransitionArmed);
            let _ = self.channels.cmd_tx.send(MixerCmd::ArmTransition(new_sched));
            return true;
        }
        false
    }

    fn build_transition_context(
        &self,
        out_gen: u64,
        in_gen: u64,
    ) -> Option<crate::automix::planner::context::TransitionContext> {
        if self.config.force_fixed {
            return None;
        }
        if self.primary.timeline.is_none() && self.secondary.timeline.is_none() {
            return None;
        }

        let out_dur_ms = self.primary.duration_ms;
        if out_dur_ms == 0 {
            return None;
        }
        let in_dur_ms = self.secondary.duration_ms;
        let cur_pos_ms = self.primary_source_ms();
        let remaining_ms = out_dur_ms.saturating_sub(cur_pos_ms);

        // REV-16d: Primary ring draining at natural EOS is NOT buffer starvation!
        // Also incorporate secondary deck occupancy once Deck B is loaded and non-EOS.
        let primary_buf = self.primary_buffer_occupancy_frames();
        let primary_starved = !self.primary.is_eos() && primary_buf < 2048;
        let primary_marginal = !self.primary.is_eos() && primary_buf < 8192;
        let secondary_starved = self.secondary.meta.is_some()
            && !self.secondary.is_eos()
            && self.secondary_pcm_ready_logged
            && self.secondary_buffer_occupancy_frames() < 1024;
        let buffer_health = if primary_starved || secondary_starved {
            crate::automix::planner::context::BufferHealth::Starved
        } else if primary_marginal {
            crate::automix::planner::context::BufferHealth::Marginal
        } else {
            crate::automix::planner::context::BufferHealth::Healthy
        };

        Some(crate::automix::planner::context::TransitionContext {
            outgoing_generation: out_gen,
            incoming_generation: in_gen,
            outgoing_duration_ms: out_dur_ms,
            incoming_duration_ms: in_dur_ms,
            current_outgoing_source_ms: cur_pos_ms,
            current_output_frame: self.rendered_frames(),
            sample_rate: self.format.sample_rate,
            channels: self.format.channels,
            outgoing_timeline: self.primary.timeline.clone(),
            incoming_timeline: self.secondary.timeline.clone(),
            buffer_health,
            available_prep_time_ms: remaining_ms,
            supported_capabilities: crate::automix::planner::styles::ExecutionCapabilities::phase1_5_baseline(),
            search_budget: crate::automix::planner::context::SearchBudget::Standard,
        })
    }

    /// Structured off-callback Section 34 developer diagnostic log for an armed intelligent transition plan.
    /// Uses explicit `"unknown"` / `"none"` markers instead of misleading numeric sentinels (`0.0`, `-1.0`).
    fn log_detailed_decision(
        ctx: &crate::automix::planner::context::TransitionContext,
        plan: &crate::automix::planner::types::TransitionPlan,
        reason: &str,
    ) {
        let out_range = ctx.outgoing_timeline.as_ref().map_or((0.0, 0.0), |t| (t.analyzed_start_secs(), t.analyzed_end_secs()));
        let in_range = ctx.incoming_timeline.as_ref().map_or((0.0, 0.0), |t| (t.analyzed_start_secs(), t.analyzed_end_secs()));
        let out_bpm = plan.alignment.measured_outgoing_bpm.map_or_else(|| "unknown".to_string(), |b| format!("{b:.1}"));
        let in_bpm = plan.alignment.measured_incoming_bpm.map_or_else(|| "unknown".to_string(), |b| format!("{b:.1}"));
        let out_exit = ctx.outgoing_timeline.as_ref().and_then(|t| t.vocals()).and_then(|v| v.final_exit.as_ref()).map_or_else(|| "none".to_string(), |e| format!("{:.1}s", e.timestamp_secs));
        let in_entry = ctx.incoming_timeline.as_ref().and_then(|t| t.vocals()).and_then(|v| v.first_main_entry.as_ref().or(v.first_entry.as_ref())).map_or_else(|| "none".to_string(), |e| format!("{:.1}s", e.timestamp_secs));
        let out_key = ctx.outgoing_timeline.as_ref().and_then(|t| t.harmony()).and_then(|h| h.camelot_code.as_deref()).unwrap_or("unknown");
        let in_key = ctx.incoming_timeline.as_ref().and_then(|t| t.harmony()).and_then(|h| h.camelot_code.as_deref()).unwrap_or("unknown");
        let ov = &plan.predicted_overlap;

        log::info!(
            "automix: [TRANSITION_ARMED Mode C] {}->{}: style={}, dur={:.2}s, SELECTED_OUTGOING_EXIT=[{:.2}..{:.2}s], SELECTED_INCOMING_ENTRY=[{:.2}..{:.2}s] ({}), PLANNED_SKIPPED_OUTRO={:.2}s, PLANNED_SKIPPED_INTRO={:.2}s, PREDICTED_AUDIBLE_OVERLAP={:.2}s, frame={}, score={:.2} (FEATURE_CONFIDENCE={:.2}, cov={:.2}) | cov=[out:{:.1}..{:.1}s, in:{:.1}..{:.1}s] | rhythm=[avail={}, bpm:{}->{}, err:{:.3}s, drift:{:.2}b] | vocals=[exit:{}, entry:{}, {:?}, s={:.2}] | harm=[key:{}->{}, s={:.2}, bass={:.2}] | rep=[fam={:?}, red={:.2}, uniq_risk={:.2}, intro_imp={:.2}] | PLAN_REPLACEMENT_REASON: {}",
            ctx.outgoing_generation,
            ctx.incoming_generation,
            plan.style.as_str(),
            plan.duration_secs,
            plan.outgoing_start_secs,
            plan.outgoing_end_secs,
            plan.incoming_start_secs,
            plan.incoming_end_secs,
            ov.incoming_entry_kind.as_str(),
            ov.outgoing_skipped_secs,
            ov.incoming_skipped_secs,
            ov.predicted_post_gain_overlap_secs,
            plan.output_start_frame,
            plan.scores.overall_score,
            plan.scores.confidence,
            ctx.overall_evidence_coverage(),
            out_range.0,
            out_range.1,
            in_range.0,
            in_range.1,
            plan.alignment.rhythm_available,
            out_bpm,
            in_bpm,
            plan.alignment.beat_phase_error_secs,
            plan.alignment.cumulative_drift_beats,
            out_exit,
            in_entry,
            plan.vocal_regime,
            plan.scores.vocal_score,
            out_key,
            in_key,
            plan.scores.harmonic_score,
            plan.scores.bass_score,
            ov.repetition_family_id,
            ov.redundancy_confidence,
            ov.unique_content_risk,
            ov.intro_importance,
            reason
        );
    }

    /// Compute an intelligent transition plan and schedule using the musical feature timelines.
    fn compute_intelligent_schedule(
        &self,
        out_gen: u64,
        in_gen: u64,
    ) -> Option<(TransitionSchedule, crate::automix::planner::types::TransitionPlan)> {
        let ctx = self.build_transition_context(out_gen, in_gen)?;
        let planner = crate::automix::planner::TransitionPlanner::new();
        let plan = planner.plan(&ctx);
        if plan.is_currently_executable() && plan.output_duration_frames > 0 {
            let sched = plan.to_schedule();
            Some((sched, plan))
        } else {
            None
        }
    }

    /// Compute a development fixed-duration overlap schedule anchored to the current output clock.
    fn compute_default_schedule(&self, out_gen: u64, in_gen: u64) -> Option<TransitionSchedule> {
        let total_ms = self.primary.duration_ms;
        if total_ms == 0 {
            return None;
        }
        let overlap_ms = (self.config.overlap_ms as u64).min(total_ms / 3).max(250);
        let cur_pos_ms = self.primary_source_ms();
        let remaining_ms = total_ms.saturating_sub(cur_pos_ms);
        let sched = if remaining_ms <= overlap_ms + 250 {
            let eff_overlap = remaining_ms.saturating_sub(150).min(overlap_ms);
            if eff_overlap < 200 {
                return None;
            }
            let start_frame = self.rendered_frames().saturating_add(self.format.frames_for_duration(Duration::from_millis(100)));
            let dur_frames = self.format.frames_for_duration(Duration::from_millis(eff_overlap));
            TransitionSchedule::new(out_gen, in_gen, start_frame, dur_frames, self.config.envelope)
        } else {
            let lead_ms = remaining_ms.saturating_sub(overlap_ms);
            let start_frame = self.rendered_frames().saturating_add(self.format.frames_for_duration(Duration::from_millis(lead_ms)));
            let dur_frames = self.format.frames_for_duration(Duration::from_millis(overlap_ms));
            TransitionSchedule::new(out_gen, in_gen, start_frame, dur_frames, self.config.envelope)
        };
        log::info!(
            "automix: [TRANSITION_ARMED Mode B] Fixed crossfade: {}->{}, overlap={}ms, start_frame={}, envelope={:?}",
            out_gen,
            in_gen,
            self.format.ms_for_frames(sched.duration_frames()),
            sched.start_frame,
            sched.envelope
        );
        Some(sched)
    }

    /// Cancel any prepared/armed/active secondary track cleanly.
    pub fn cancel_secondary(&mut self, reason: CancelReason) {
        self.reclaim_dropped();
        let out_gen = self.primary.generation;
        let in_gen = self.secondary.generation;
        if let Some(c) = self.secondary_analysis_cancel.take() {
            c.store(true, Ordering::Release);
        }
        self.secondary.cancel_and_clear(self.primary.shared.as_ref());
        self.armed_schedule = None;
        self.armed_plan = None;
        self.secondary_l2_ready = false;
        self.secondary_cued_start_ms = 0;
        if in_gen != 0 {
            let _ = self.sm.apply(StateEvent::TransitionCancelled { out_gen, in_gen, reason });
        }
        let _ = self.channels.cmd_tx.send(MixerCmd::CancelSecondary { reason });
    }

    /// Stop all decks cleanly (e.g., user Stop or Skip).
    pub fn stop_all(&mut self) {
        self.reclaim_dropped();
        let _ = self.sm.apply(StateEvent::SkipNext);
        self.clear_proactive_prefetch();
        if let Some(c) = self.secondary_analysis_cancel.take() {
            c.store(true, Ordering::Release);
        }
        if let Some(c) = self.primary_structural_cancel.take() {
            c.store(true, Ordering::Release);
        }
        self.primary_structural_ctx = None;
        self.primary_outro_timeline = None;
        self.primary_early_timeline = None;
        self.primary_early_analysis_epoch = 0;
        self.primary_early_window_submitted = false;
        self.secondary_analysis_epoch = 0;
        self.secondary.cancel_and_clear(None);
        self.primary.cancel_and_clear(None);
        self.armed_schedule = None;
        self.armed_plan = None;
        self.secondary_l2_ready = false;
        self.secondary_cued_start_ms = 0;
        let _ = self.channels.cmd_tx.send(MixerCmd::StopAll);
    }

    /// NEW-02: Select whichever stored primary Layer-B timeline (`primary_early_timeline` or
    /// `primary_outro_timeline`) covers the active upcoming horizon at `cur_pos_secs`, without
    /// ever discarding the outro L2 timeline when an early-window refinement arrives.
    fn select_active_primary_timeline(&mut self, cur_pos_secs: f32) {
        let chosen = if let Some(ref early) = self.primary_early_timeline
            && cur_pos_secs < early.analyzed_end_secs() - 2.0
        {
            Some(early.clone())
        } else {
            self.primary_outro_timeline.clone().or_else(|| self.primary_early_timeline.clone())
        };
        if let Some(tl) = chosen {
            self.primary.timeline = Some(tl);
        }
    }

    /// Merge `primary_structural_ctx` into a single timeline and refresh arbitrary-N repetition families.
    fn apply_structural_context_to_timeline(
        compact_ctx: &CompactStructuralContext,
        tl_arc: &Arc<FeatureTimeline>,
        generation: u64,
    ) -> Arc<FeatureTimeline> {
        let mut updated = (**tl_arc).clone();
        updated.merge_structural_context(compact_ctx);
        if let Some(merged_ctx) = updated.structural_context().cloned()
            && let Some(mut st) = updated.structure().cloned()
        {
            StructureAnalyzer::update_repetition_from_context(&mut st, &merged_ctx, Some(&updated), updated.vocals());
            if let Some(ref rep) = st.repetition {
                log::info!(
                    "automix: [STRUCTURAL_COVERAGE] gen={} cov={:.1}% families={} fps={}",
                    generation,
                    merged_ctx.coverage_ratio * 100.0,
                    rep.families.len(),
                    merged_ctx.fingerprints.len()
                );
            }
            updated.set_structure(st);
        }
        Arc::new(updated)
    }

    /// Merge `primary_structural_ctx` into stored primary Layer-B timelines and refresh repetition families.
    /// REV-07 & NEW-02: Preserves BOTH `primary_outro_timeline` and `primary_early_timeline` cleanly;
    /// dispatches bounded `OutgoingEarlyWindow` if Layer A finds an uncovered early exit.
    fn merge_primary_structural_context(&mut self) {
        let Some(compact_ctx) = self.primary_structural_ctx.clone() else {
            return;
        };
        let generation = self.primary.generation;
        if let Some(ref outro) = self.primary_outro_timeline {
            self.primary_outro_timeline = Some(Self::apply_structural_context_to_timeline(&compact_ctx, outro, generation));
        }
        if let Some(ref early) = self.primary_early_timeline {
            self.primary_early_timeline = Some(Self::apply_structural_context_to_timeline(&compact_ctx, early, generation));
        }
        let cur_pos = self.primary_source_ms() as f32 / 1000.0;
        if self.primary_outro_timeline.is_some() || self.primary_early_timeline.is_some() {
            self.select_active_primary_timeline(cur_pos);
        } else if let Some(ref tl_arc) = self.primary.timeline {
            self.primary.timeline = Some(Self::apply_structural_context_to_timeline(&compact_ctx, tl_arc, generation));
        }

        let Some(ref active_tl) = self.primary.timeline else {
            return;
        };
        let dur_secs = self.primary.duration_ms as f32 / 1000.0;
        let earliest_exit = crate::automix::planner::TransitionPlanner::new()
            .earliest_feasible_exit_secs(active_tl, cur_pos, dur_secs);
        let early_uncovered = earliest_exit + 6.0 < active_tl.analyzed_start_secs()
            && earliest_exit > cur_pos + 3.0;

        if early_uncovered
            && !self.primary_early_window_submitted
            && !self.config.force_fixed
            && let Some(worker) = &self.analysis_worker
            && let Some(s) = self.primary.shared.clone()
            && let Some(cancel) = self.primary.cancel_flag.clone()
        {
            self.primary_early_window_submitted = true;
            let epoch = self.scheduler.allocate_auxiliary_epoch();
            self.primary_early_analysis_epoch = epoch;
            let target_start = (earliest_exit - 8.0).max(0.0);
            let deadline = self.scheduler.compute_analysis_deadline(cur_pos, earliest_exit);
            log::info!(
                "automix: [ANALYSIS_SUBMITTED] role=OutgoingEarlyWindow gen={} epoch={} start={:.1}s exit={:.1}s deadline={:.1}s",
                self.primary.generation,
                epoch,
                target_start,
                earliest_exit,
                deadline.as_secs_f32()
            );
            spawn_analysis_feeder(
                worker.sender(),
                epoch,
                s,
                cancel,
                FeederRole::OutgoingEarlyWindow { target_start_secs: target_start, duration_ms: self.primary.duration_ms },
                deadline,
            );
        }
    }

    /// Drain events emitted by the RT `DualDeckMixer`, update `TransitionStateMachine` and
    /// deck ownership, reclaim dropped buffers, and return high-level notices to `audio::run`.
    pub fn poll(&mut self) -> Vec<ControllerNotice> {
        self.reclaim_dropped();

        // 1. Poll Layer-A compact structural fingerprint scans
        while let Ok((epoch, compact_ctx)) = self.structural_rx.try_recv() {
            if epoch == self.primary_structural_epoch && self.primary.generation > 0 {
                if let Some(ref mut cur) = self.primary_structural_ctx {
                    cur.merge_from(&compact_ctx);
                } else {
                    self.primary_structural_ctx = Some(compact_ctx);
                }
                let sched_gen = if self.secondary.generation > 0 { self.secondary.generation } else { self.primary.generation };
                self.scheduler.record_stage(sched_gen, PreparationStage::CompactStructuralReady);
                self.merge_primary_structural_context();
                self.try_replan_intelligent_schedule();
            }
        }

        // 2. Poll Level 1 / Level 2 analysis progress (epoch-guarded!)
        let mut progress_items = Vec::new();
        if let Some(worker) = &self.analysis_worker {
            let fill_frames = self.primary_buffer_occupancy_frames();
            let fill_ms = self.format.ms_for_frames(fill_frames as u64) as usize;
            if self.primary.generation > 0 && !self.primary.is_eos() {
                worker.monitor().update_buffer_level(fill_ms);
            } else {
                worker.monitor().force_unthrottle();
            }

            while let Some(progress) = worker.poll_progress() {
                progress_items.push(progress);
            }
        }

        // NEW-02: If playback has passed `primary_early_timeline`, seamlessly restore `primary_outro_timeline`.
        if self.primary_early_timeline.is_some() && self.primary_outro_timeline.is_some() {
            let cur_pos = self.primary_source_ms() as f32 / 1000.0;
            let before_ptr = self.primary.timeline.as_ref().map(Arc::as_ptr);
            self.select_active_primary_timeline(cur_pos);
            let after_ptr = self.primary.timeline.as_ref().map(Arc::as_ptr);
            if before_ptr != after_ptr {
                self.try_replan_intelligent_schedule();
            }
        }

        for progress in progress_items {
            if progress.job_id == self.primary_analysis_epoch && self.primary.generation > 0 {
                let tag = if progress.level_completed == AnalysisLevel::Level2 { "ANALYSIS_LEVEL2_READY" } else { "ANALYSIS_LEVEL1_READY" };
                log::info!("automix: [{}] role=Primary gen={} epoch={}", tag, self.primary.generation, progress.job_id);
                // REV-15 & NEW-02: Never downgrade promoted L2 to L1, and store outro L2 separately
                // from `primary_early_timeline` so neither clobbers the other!
                let already_has_l2 = self.primary_outro_timeline.as_ref().is_some_and(|t| t.availability().rhythm)
                    || self.primary.timeline.as_ref().is_some_and(|t| t.availability().rhythm);
                if progress.level_completed == AnalysisLevel::Level2 {
                    self.primary_outro_timeline = Some(progress.timeline);
                    let cur_pos = self.primary_source_ms() as f32 / 1000.0;
                    self.select_active_primary_timeline(cur_pos);
                    self.merge_primary_structural_context();
                    self.try_replan_intelligent_schedule();
                } else if !already_has_l2 {
                    self.primary.timeline = Some(progress.timeline);
                    self.try_replan_intelligent_schedule();
                }
            } else if progress.job_id == self.primary_early_analysis_epoch && self.primary.generation > 0 {
                // REV-07 & NEW-02: Store early-window L2 separately without overwriting `primary_outro_timeline`.
                if progress.level_completed == AnalysisLevel::Level2 {
                    log::info!(
                        "automix: [ANALYSIS_LEVEL2_READY] role=PrimaryEarlyWindow gen={} epoch={} span={:.1}..{:.1}s",
                        self.primary.generation,
                        progress.job_id,
                        progress.timeline.analyzed_start_secs(),
                        progress.timeline.analyzed_end_secs()
                    );
                    if let Some(ctx) = progress.timeline.structural_context() {
                        if let Some(ref mut cur) = self.primary_structural_ctx {
                            cur.merge_from(ctx);
                        } else {
                            self.primary_structural_ctx = Some(ctx.clone());
                        }
                    }
                    self.primary_early_timeline = Some(progress.timeline);
                    let cur_pos = self.primary_source_ms() as f32 / 1000.0;
                    self.select_active_primary_timeline(cur_pos);
                    self.merge_primary_structural_context();
                    self.try_replan_intelligent_schedule();
                }
            } else if progress.job_id == self.secondary_analysis_epoch && self.secondary.generation > 0 {
                let tag = if progress.level_completed == AnalysisLevel::Level2 { "ANALYSIS_LEVEL2_READY" } else { "ANALYSIS_LEVEL1_READY" };
                log::info!("automix: [{}] role=Secondary gen={} epoch={}", tag, self.secondary.generation, progress.job_id);
                if progress.level_completed == AnalysisLevel::Level1 {
                    self.scheduler.record_level1_ready(self.secondary.generation, progress.job_id);
                } else if progress.level_completed == AnalysisLevel::Level2 {
                    self.scheduler.record_level2_ready(self.secondary.generation, progress.job_id);
                    self.secondary_l2_ready = true;
                    if matches!(self.sm.state(), TransitionState::Transitioning | TransitionState::Committed) {
                        self.scheduler.record_deadline_missed(self.secondary.generation, "Incoming Level 2 arrived after transition started");
                        log::warn!("automix: [ANALYSIS_DEADLINE_MISSED] gen={} reason=Incoming Level 2 arrived after transition started", self.secondary.generation);
                    }
                }
                self.secondary.timeline = Some(progress.timeline);
                self.try_replan_intelligent_schedule();
            } else if let Some(ref mut pro) = self.proactive_incoming
                && progress.job_id == pro.analysis_epoch
            {
                let tag = if progress.level_completed == AnalysisLevel::Level2 { "ANALYSIS_LEVEL2_READY" } else { "ANALYSIS_LEVEL1_READY" };
                log::info!("automix: [{}] role=ProactiveIncoming video_id={} epoch={}", tag, pro.video_id, progress.job_id);
                if progress.level_completed == AnalysisLevel::Level1 {
                    self.scheduler.record_level1_ready(pro.after_generation, progress.job_id);
                } else if progress.level_completed == AnalysisLevel::Level2 {
                    self.scheduler.record_level2_ready(pro.after_generation, progress.job_id);
                    pro.l2_ready = true;
                    if let Some(intro) = progress.timeline.structure().and_then(|s| s.repetition.as_ref()).map(|r| &r.intro_importance) {
                        log::info!(
                            "automix: [INTRO_IMPORTANCE] video_id={} importance={:.2} conf={:.2} lead_silence={:.2}s cands={}",
                            pro.video_id,
                            intro.importance_score,
                            intro.confidence,
                            intro.leading_silence_secs,
                            intro.recommended_entry_candidates.len()
                        );
                    }
                }
                pro.timeline = Some(progress.timeline);
            } else {
                log::debug!("automix: ignoring stale analysis progress epoch={}", progress.job_id);
            }
        }

        if !self.secondary_pcm_ready_logged && self.secondary.generation > 0 && self.secondary_buffer_occupancy_frames() >= 960 {
            self.secondary_pcm_ready_logged = true;
            self.scheduler.record_stage(self.secondary.generation, PreparationStage::PcmReady);
            let occ = self.secondary_buffer_occupancy_frames();
            log::info!(
                "automix: [SECONDARY_PCM_READY] gen={}, cued_in_ms={}, frames={}, dur={:.2}s",
                self.secondary.generation,
                self.secondary_cued_start_ms,
                occ,
                occ as f64 / self.format.sample_rate as f64
            );
        }

        let mut out = Vec::new();
        while let Ok(ev) = self.channels.event_rx.try_recv() {
            match ev {
                MixerEvent::Transition(TransitionEvent::Started { out_generation, in_generation, frame }) => {
                    self.scheduler.record_transition_started(in_generation);
                    log::info!("automix: [TRANSITION_STARTED] {}->{} at frame={}", out_generation, in_generation, frame);
                    if matches!(self.sm.apply(StateEvent::TransitionStarted { out_gen: out_generation, in_gen: in_generation }), StepOutcome::Accepted { .. }) {
                        out.push(ControllerNotice::TransitionStarted { out_generation, in_generation });
                    } else {
                        self.channels.diagnostics.stale_events_rejected.fetch_add(1, Ordering::Relaxed);
                    }
                }
                MixerEvent::Transition(TransitionEvent::Committed { out_generation, in_generation, frame }) => {
                    log::info!("automix: [QUEUE_COMMITTED] {}->{} at frame={}", out_generation, in_generation, frame);
                    match self.sm.apply(StateEvent::TransitionCommitted { out_gen: out_generation, in_gen: in_generation }) {
                        StepOutcome::Accepted { .. } => {
                            let stream_ms = self.secondary.shared.as_ref().map_or(0, |s| s.duration_ms);
                            let duration_ms = if stream_ms > 0 { stream_ms } else { self.secondary.fallback_duration_ms };
                            out.push(ControllerNotice::TransitionCommitted { generation: in_generation, duration_ms, stream_ms });
                        }
                        StepOutcome::DuplicateCommitRejected | StepOutcome::StaleRejected | StepOutcome::IllegalIgnored(_) | StepOutcome::NoOp(_) => {
                            self.channels.diagnostics.stale_events_rejected.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                MixerEvent::Transition(TransitionEvent::Completed { out_generation, in_generation, frame }) => {
                    let snap = self.diagnostics();
                    let rate = self.format.sample_rate.max(1) as f64;
                    log::info!(
                        "automix: [TRANSITION_COMPLETED] id={} {}->{} at frame={} | ACTUAL_OUTGOING_EXIT={}ms ACTUAL_INCOMING_ENTRY={}ms ACTUAL_OVERLAP={:.2}s SIMULTANEOUS_PCM_DURATION={:.2}s PRE_GAIN_NON_SILENT_DURATION={:.2}s POST_GAIN_NON_SILENT_DURATION={:.2}s",
                        snap.last_transition_id,
                        out_generation,
                        in_generation,
                        frame,
                        snap.last_actual_out_exit_ms,
                        snap.last_actual_in_entry_ms,
                        snap.last_transition_overlap_frames as f64 / rate,
                        snap.last_transition_both_pcm_frames as f64 / rate,
                        snap.last_transition_pre_gain_nonsilent_frames as f64 / rate,
                        snap.last_transition_post_gain_nonsilent_frames as f64 / rate,
                    );
                    if matches!(self.sm.apply(StateEvent::TransitionCompleted { out_gen: out_generation, in_gen: in_generation }), StepOutcome::Accepted { .. }) {
                        // Rotate control-plane ownership: release old Deck A resources, promote Deck B -> Deck A.
                        let keep = self.secondary.shared.clone();
                        self.primary.cancel_and_clear(keep.as_ref());
                        std::mem::swap(&mut self.primary, &mut self.secondary);
                        self.primary.id = DeckId::A;
                        self.secondary.id = DeckId::B;
                        self.primary_worker = 1 - self.primary_worker;
                        self.armed_schedule = None;
                        self.armed_plan = None;
                        self.secondary_pcm_ready_logged = false;
                        self.secondary_l2_ready = false;
                        self.secondary_cued_start_ms = 0;
                        self.secondary_analysis_epoch = 0;
                        self.secondary_analysis_cancel = None;
                        self.primary_outro_timeline = None;
                        self.primary_early_timeline = None;
                        self.primary_early_analysis_epoch = 0;
                        self.primary_early_window_submitted = false;

                        // REV-04 & NEW-01: Preserve proactive prefetch for the newly promoted track (Track 3
                        // prefetched during Track 1->2 commit tail), adopting its epoch/readiness cleanly
                        // into `ProactiveScheduler` and cancelling any stale older prefetch.
                        if self.proactive_incoming.as_ref().is_some_and(|p| p.after_generation != self.primary.generation) {
                            self.clear_proactive_prefetch();
                        }
                        if let Some(ref pro) = self.proactive_incoming {
                            self.scheduler.adopt_proactive(pro.after_generation, pro.analysis_epoch, pro.l2_ready);
                        }

                        // Retain promoted track's existing intro fingerprints inside `primary_structural_ctx`
                        // before launching bounded outro analysis + compact structural scan!
                        self.primary_structural_ctx = self.primary.timeline.as_ref().and_then(|t| t.structural_context().cloned());

                        if !self.config.force_fixed
                            && let Some(worker) = &self.analysis_worker
                            && let Some(s) = self.primary.shared.clone()
                            && let Some(cancel) = self.primary.cancel_flag.clone()
                        {
                            let dur_secs = self.primary.duration_ms as f32 / 1000.0;
                            let cur_secs = self.primary_source_ms() as f32 / 1000.0;
                            let needs_outro = self.primary.timeline.as_ref().is_none_or(|t| {
                                dur_secs > 10.0 && t.analyzed_end_secs() + 5.0 < dur_secs
                            });
                            if needs_outro {
                                let epoch = self.scheduler.allocate_auxiliary_epoch();
                                self.primary_analysis_epoch = epoch;
                                let deadline = self.scheduler.compute_analysis_deadline(cur_secs, dur_secs);
                                spawn_analysis_feeder(
                                    worker.sender(),
                                    epoch,
                                    s.clone(),
                                    cancel,
                                    FeederRole::Outgoing {
                                        start_source_ms: self.primary_source_ms(),
                                        duration_ms: self.primary.duration_ms,
                                    },
                                    deadline,
                                );
                            }
                            if !s.feed {
                                self.spawn_primary_compact_structural_scan(s, self.primary.duration_ms);
                            }
                        }
                        out.push(ControllerNotice::TransitionCompleted { generation: in_generation });
                    } else {
                        self.channels.diagnostics.stale_events_rejected.fetch_add(1, Ordering::Relaxed);
                    }
                }
                MixerEvent::Transition(TransitionEvent::Cancelled { out_generation, in_generation, reason, frame }) => {
                    log::warn!("automix: [TRANSITION_CANCELLED] {}->{} at frame={}, reason={:?}", out_generation, in_generation, frame, reason);
                    // NEW-03: Also cancel any inherited/active secondary analysis job on RT-initiated cancel.
                    if let Some(c) = self.secondary_analysis_cancel.take() {
                        c.store(true, Ordering::Release);
                    }
                    self.secondary_analysis_epoch = 0;
                    self.secondary.cancel_and_clear(self.primary.shared.as_ref());
                    self.armed_schedule = None;
                    self.armed_plan = None;
                    self.secondary_pcm_ready_logged = false;
                    self.secondary_l2_ready = false;
                    self.secondary_cued_start_ms = 0;
                    let _ = self.sm.apply(StateEvent::TransitionCancelled { out_gen: out_generation, in_gen: in_generation, reason });
                    out.push(ControllerNotice::TransitionCancelled { out_generation, in_generation, reason });
                }
                MixerEvent::DeckFinished { generation, .. } => {
                    if generation == self.primary.generation {
                        let failed = self.primary.shared.as_ref().is_some_and(|s| s.failure().is_some());
                        let at_ms = self.primary_source_ms();
                        let _ = self.sm.apply(StateEvent::EndOfStream { generation });
                        self.primary.cancel_and_clear(self.secondary.shared.as_ref());
                        if failed {
                            out.push(ControllerNotice::Interrupted { generation, at_ms });
                        } else {
                            out.push(ControllerNotice::Finished { generation });
                        }
                    } else {
                        self.channels.diagnostics.stale_events_rejected.fetch_add(1, Ordering::Relaxed);
                    }
                }
                MixerEvent::DeckError { generation } => {
                    if generation == self.primary.generation {
                        let _ = self.sm.apply(StateEvent::EndOfStream { generation });
                        self.primary.cancel_and_clear(None);
                        out.push(ControllerNotice::Error { generation });
                    } else if generation == self.secondary.generation {
                        self.cancel_secondary(CancelReason::DeckBError);
                    }
                }
            }
        }
        if self.config.log_diagnostics && self.last_diag_log.elapsed() >= Duration::from_secs(2) {
            self.last_diag_log = Instant::now();
            log::info!("{}", self.diagnostics().summary_line());
        }
        out
    }

    /// Cleanly shut down the mixer and join both bounded decode workers.
    pub fn shutdown(&mut self) {
        let _ = self.sm.apply(StateEvent::Shutdown);
        self.clear_proactive_prefetch();
        if let Some(c) = self.secondary_analysis_cancel.take() {
            c.store(true, Ordering::Release);
        }
        if let Some(c) = self.primary_structural_cancel.take() {
            c.store(true, Ordering::Release);
        }
        self.secondary.cancel_and_clear(None);
        self.primary.cancel_and_clear(None);
        self.armed_schedule = None;
        self.armed_plan = None;
        let _ = self.channels.cmd_tx.send(MixerCmd::Shutdown);
        self.reclaim_dropped();
        for w in &mut self.workers {
            w.shutdown_and_join();
        }
        self.reclaim_dropped();
    }
}

impl Drop for AutoMixController {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Determines which musical region of a track the background analysis feeder should capture.
#[derive(Clone, Copy, Debug)]
enum FeederRole {
    /// Outgoing track (Deck A): capture the ending outro window with exact absolute source offset.
    Outgoing { start_source_ms: u64, duration_ms: u64 },
    /// Outgoing track (Deck A): capture a bounded 32 s Layer-B refinement window around an early
    /// redundant exit discovered by Layer-A compact structural fingerprints (REV-07).
    OutgoingEarlyWindow { target_start_secs: f32, duration_ms: u64 },
    /// Incoming track (Deck B) after staging: capture opening window bounded to prefetch window.
    Incoming { duration_ms: u64 },
    /// Proactive incoming track from `Backend::prefetch`: strictly uses `stream::bounded_decoder_cancellable`
    /// so it NEVER lifts `Shared`'s prefetch block limit or triggers extra network downloads!
    ProactiveIncoming { duration_ms: u64 },
}

/// Spawns a bounded background feeder thread to decode ONLY the relevant musical window
/// and submit an `AnalysisJob` tagged with monotonic `analysis_epoch` and dynamic `deadline`.
fn spawn_analysis_feeder(
    worker_tx: crossbeam_channel::Sender<crate::automix::analysis::AnalysisJob>,
    analysis_epoch: u64,
    shared: Arc<Shared>,
    cancel: Arc<AtomicBool>,
    role: FeederRole,
    deadline: Duration,
) {
    let _ = std::thread::Builder::new()
        .name(format!("automix-feed-{analysis_epoch}"))
        .spawn(move || {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let category = crate::automix::analysis::HardwareCategory::detect();
            // Cap incoming window to <= 40s (matching prefetch_window_secs) so proactive analysis finishes fast!
            let window_secs = match role {
                FeederRole::ProactiveIncoming { .. } | FeederRole::Incoming { .. } => {
                    category.analysis_window_secs().1.min(40.0)
                }
                FeederRole::OutgoingEarlyWindow { .. } => 32.0,
                FeederRole::Outgoing { .. } => category.analysis_window_secs().1,
            };

            // REV-15: Use cancellable bounded reader across ALL background analysis feeders so
            // background scans NEVER hijack `Shared`'s download priority (`want`/`wants`) away from
            // Deck A playback, never double memory windows on >40 MiB streams, and exit promptly on cancel!
            let dec_res = crate::stream::bounded_decoder_cancellable(shared.clone(), cancel.clone());
            let Ok(mut dec) = dec_res else {
                return;
            };

            use rodio::Source;
            let rate = dec.sample_rate().get().max(1);
            let ch = dec.channels().get().max(1);
            let ch_usize = ch as usize;
            let window_frames = (rate as f32 * window_secs).round() as usize;
            let window_samples = window_frames * ch_usize;
            let chunk_frames = 2048usize;
            let chunk_size = chunk_frames * ch_usize;
            let mut chunk = vec![0.0f32; chunk_size];

            let (samples, source_offset_secs, source_duration_secs) = match role {
                FeederRole::Incoming { duration_ms } | FeederRole::ProactiveIncoming { duration_ms } => {
                    let dur_opt = if duration_ms > 0 { Some(duration_ms as f32 / 1000.0) } else { None };
                    let mut buf = Vec::with_capacity(window_samples.min((rate as usize) * ch_usize * 40));
                    while !cancel.load(Ordering::Relaxed) && buf.len() < window_samples {
                        let mut got = 0;
                        for s in dec.by_ref().take(chunk_size) {
                            chunk[got] = s;
                            got += 1;
                        }
                        if got == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..got]);
                    }
                    (buf, 0.0f32, dur_opt)
                }
                FeederRole::OutgoingEarlyWindow { target_start_secs, duration_ms } => {
                    let dur_opt = if duration_ms > 0 {
                        Some(duration_ms as f32 / 1000.0)
                    } else if shared.duration_ms > 0 {
                        Some(shared.duration_ms as f32 / 1000.0)
                    } else {
                        None
                    };
                    let start = target_start_secs.max(0.0);
                    let seeked = start > 0.5 && dec.try_seek(Duration::from_secs_f32(start)).is_ok();
                    let actual_off = if seeked {
                        start
                    } else {
                        // Bounded linear advance up to `start` using the cancellable bounded reader
                        let skip_frames = (start * rate as f32).round() as u64;
                        let mut skipped = 0u64;
                        while !cancel.load(Ordering::Relaxed) && skipped < skip_frames {
                            let step = ((skip_frames - skipped) as usize * ch_usize).min(chunk_size);
                            let mut got = 0;
                            for _ in dec.by_ref().take(step) {
                                got += 1;
                            }
                            if got == 0 {
                                break;
                            }
                            skipped += (got / ch_usize) as u64;
                        }
                        skipped as f32 / rate as f32
                    };
                    let mut buf = Vec::with_capacity(window_samples);
                    while !cancel.load(Ordering::Relaxed) && buf.len() < window_samples {
                        let mut got = 0;
                        for s in dec.by_ref().take(chunk_size) {
                            chunk[got] = s;
                            got += 1;
                        }
                        if got == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..got]);
                    }
                    (buf, actual_off, dur_opt)
                }
                FeederRole::Outgoing { start_source_ms, duration_ms } => {
                    let dur_secs = if duration_ms > 0 {
                        duration_ms as f32 / 1000.0
                    } else if shared.duration_ms > 0 {
                        shared.duration_ms as f32 / 1000.0
                    } else {
                        0.0
                    };
                    let dur_opt = if dur_secs > 0.0 { Some(dur_secs) } else { None };
                    let start_secs = start_source_ms as f32 / 1000.0;
                    let target_start_secs = if dur_secs > window_secs + 5.0 {
                        (dur_secs - window_secs).max(start_secs)
                    } else {
                        start_secs
                    };

                    let seeked_offset = if target_start_secs > 1.0
                        && dec.try_seek(Duration::from_secs_f32(target_start_secs)).is_ok()
                    {
                        Some(target_start_secs)
                    } else {
                        None
                    };

                    if let Some(off) = seeked_offset {
                        let mut buf = Vec::with_capacity(window_samples);
                        let max_read = window_samples + (rate as usize) * ch_usize * 5;
                        while !cancel.load(Ordering::Relaxed) && buf.len() < max_read {
                            let mut got = 0;
                            for s in dec.by_ref().take(chunk_size) {
                                chunk[got] = s;
                                got += 1;
                            }
                            if got == 0 {
                                break;
                            }
                            buf.extend_from_slice(&chunk[..got]);
                        }
                        (buf, off, dur_opt)
                    } else {
                        let max_scan_frames = (rate as u64) * 420;
                        let mut ring = std::collections::VecDeque::<f32>::with_capacity(window_samples + chunk_size);
                        let mut total_frames_read: u64 = 0;

                        while !cancel.load(Ordering::Relaxed) && total_frames_read < max_scan_frames {
                            let mut got = 0;
                            for s in dec.by_ref().take(chunk_size) {
                                chunk[got] = s;
                                got += 1;
                            }
                            if got == 0 {
                                break;
                            }
                            let got_frames = got / ch_usize;
                            total_frames_read += got_frames as u64;
                            ring.extend(&chunk[..got]);
                            if ring.len() > window_samples {
                                let excess = ring.len() - window_samples;
                                ring.drain(..excess);
                            }
                        }

                        let retained_frames = (ring.len() / ch_usize) as u64;
                        let offset_frames = total_frames_read.saturating_sub(retained_frames);
                        let offset_secs = offset_frames as f32 / rate as f32;
                        let buf: Vec<f32> = ring.into();
                        (buf, offset_secs, dur_opt)
                    }
                }
            };

            if cancel.load(Ordering::Relaxed) || samples.is_empty() {
                return;
            }

            let job = crate::automix::analysis::AnalysisJob {
                job_id: analysis_epoch,
                audio_samples: samples,
                channels: ch,
                sample_rate: rate,
                target_level: AnalysisLevel::Level2,
                deadline: crate::automix::analysis::AnalysisDeadline::with_duration(deadline),
                category,
                cancellation_token: cancel,
                source_offset_secs,
                source_duration_secs,
            };
            let _ = worker_tx.send(job);
        });
}

/// Spawns a bounded Layer-A compact structural scanner across up to 420 s of the active primary track,
/// streaming in 16-second chunks without retaining full-track PCM (< 40 KiB output).
fn spawn_compact_structural_feeder(
    tx: Sender<(u64, CompactStructuralContext)>,
    epoch: u64,
    shared: Arc<Shared>,
    duration_ms: u64,
    cancel: Arc<AtomicBool>,
) {
    let _ = std::thread::Builder::new()
        .name(format!("automix-struct-{epoch}"))
        .spawn(move || {
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            // Use cancellable bounded reader so we never cancel/force extra downloads or hang on windowed seeks (REV-05)!
            let Ok(mut dec) = crate::stream::bounded_decoder_cancellable(shared.clone(), cancel.clone()) else {
                return;
            };
            use rodio::Source;
            let rate = dec.sample_rate().get().max(1);
            let ch = dec.channels().get().max(1);
            let ch_usize = ch as usize;
            let dur_opt = if duration_ms > 0 {
                Some(duration_ms as f32 / 1000.0)
            } else if shared.duration_ms > 0 {
                Some(shared.duration_ms as f32 / 1000.0)
            } else {
                None
            };

            let chunk_secs = 16.0f32;
            let chunk_frames = (rate as f32 * chunk_secs).round() as usize;
            let chunk_samples = chunk_frames * ch_usize;
            let max_scan_frames = (rate as u64) * 420;
            let mut total_frames: u64 = 0;
            let mut merged = CompactStructuralContext {
                source_duration_secs: dur_opt,
                ..Default::default()
            };
            let mut buf = Vec::with_capacity(chunk_samples);

            while !cancel.load(Ordering::Relaxed) && total_frames < max_scan_frames {
                buf.clear();
                for s in dec.by_ref().take(chunk_samples) {
                    buf.push(s);
                }
                if buf.is_empty() {
                    break;
                }
                let got_frames = buf.len() / ch_usize;
                let offset_secs = total_frames as f32 / rate as f32;
                let part = CompactStructuralContext::extract_from_pcm(
                    &buf,
                    ch,
                    rate,
                    offset_secs,
                    dur_opt,
                    2.0,
                );
                merged.merge_from(&part);
                total_frames += got_frames as u64;
                // Cooperative yield so playback & primary analysis never starve
                std::thread::sleep(Duration::from_millis(2));
            }

            if !cancel.load(Ordering::Relaxed) && !merged.fingerprints.is_empty() {
                let _ = tx.try_send((epoch, merged));
            }
        });
}
