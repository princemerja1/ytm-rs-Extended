//! Real-time-safe `DualDeckMixer` (`impl Iterator<Item = f32> + rodio::Source`).
//!
//! Real-time audio callback contract (STRICT):
//! - Zero network requests, file I/O, DB operations, or AI inference.
//! - Zero decoder initialization or blocking decoder reads.
//! - Zero blocking mutexes or condition variables.
//! - Zero thread spawns or joins.
//! - Zero heap allocations during steady-state `next()` / `render_block()`.
//! - Zero logging or string formatting.
//! - Deferred drop: retired `PcmConsumer`s are sent over a bounded channel to the
//!   non-RT control thread so ring-buffer deallocation never runs on the callback thread.

use std::collections::VecDeque;
use std::num::NonZero;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded};

use crate::audio::{AudioStatus, spectrum};

use super::buffer::PcmConsumer;
use super::clock::{SharedClock, SharedClockTelemetry};
use super::deck::RtDeck;
use super::diagnostics::{AutoMixDiagnostics, DiagDeckState, DiagState};
use super::{AudioFormat, CancelReason, DeckId, TransitionEvent, TransitionSchedule};

/// Fixed internal render block size in frames (~5.33 ms at 48 kHz).
pub const MIXER_BLOCK_FRAMES: usize = 256;
/// Number of consecutive Deck B underrun frames during overlap before aborting to Deck A (~40 ms @ 48 kHz).
const DECK_B_ABORT_UNDERRUN_MS: u64 = 40;
/// Pause fade durations matching upstream `audio.rs` (200 ms normal, 5 ms instant).
const PAUSE_FADE_MS: f32 = 200.0;
const INSTANT_PAUSE_FADE_MS: f32 = 5.0;
/// Fast anti-click volume ramp (~10 ms).
const VOL_RAMP_MS: f32 = 10.0;
/// Click-free fade-out/recovery ramp when cancelling an active mid-overlap transition (~15 ms).
const CANCEL_RAMP_MS: f32 = 15.0;
/// Minimum buffered frames required on Deck B before allowing a scheduled transition to start (~20 ms).
const MIN_READY_MS: u64 = 20;
/// Preallocated RT-side overflow capacities for delayed non-RT consumers (zero RT reallocations).
const RT_DROP_OVERFLOW_CAP: usize = 32;
const RT_EVENT_OVERFLOW_CAP: usize = 64;

/// Active click-free cancellation ramp smoothly returning Primary -> 1.0 and Secondary -> 0.0.
#[derive(Clone, Copy, Debug)]
struct CancelRamp {
    from_a: f32,
    from_b: f32,
    pos: u32,
    len: u32,
}

/// Active click-free finish ramp when Deck A hits early EOS mid-transition so Deck B ramps
/// smoothly from its current envelope gain to 1.0 without single-sample step discontinuities (REV-11).
#[derive(Clone, Copy, Debug)]
struct FinishRamp {
    from_a: f32,
    from_b: f32,
    pos: u32,
    len: u32,
}

/// Commands sent from the non-RT `AutoMixController` to `DualDeckMixer`.
pub enum MixerCmd {
    /// Load a primary track immediately onto the active deck (Deck A slot).
    LoadPrimary {
        generation: u64,
        consumer: PcmConsumer,
        source_format: AudioFormat,
        start_source_ms: u64,
        duration_ms: u64,
        norm_gain: f32,
    },
    /// Load a prepared incoming track onto the secondary deck (Deck B slot).
    LoadSecondary {
        generation: u64,
        consumer: PcmConsumer,
        source_format: AudioFormat,
        start_source_ms: u64,
        duration_ms: u64,
        norm_gain: f32,
    },
    /// Arm a sample-accurate transition between current primary and secondary decks.
    ArmTransition(TransitionSchedule),
    /// Cancel any armed or in-flight transition and clear the secondary deck.
    CancelSecondary { reason: CancelReason },
    /// Stop all decks immediately and clear consumers.
    StopAll,
    /// Set master volume (0.0..=1.0, already curve-adjusted by controller).
    SetVolume(f32),
    /// Update normalization gain for a specific generation (if currently loaded).
    SetNormGain { generation: u64, gain: f32 },
    /// Pause or resume playback (used when standalone without `AudioStatus`, or explicitly).
    SetPaused { paused: bool, instant: bool },
    /// Reset shared output clock (e.g. on explicit device reinitialization).
    ResetClock,
    /// Gracefully terminate the mixer source (`Iterator::next` returns `None`).
    Shutdown,
}

/// Notifications emitted from `DualDeckMixer` to `AutoMixController` via a bounded channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MixerEvent {
    Transition(TransitionEvent),
    DeckFinished { generation: u64, output_frame: u64 },
    DeckError { generation: u64 },
}

/// Optional binding to upstream `AudioStatus` so visualizer, RMS level, and pause fade
/// integrate seamlessly without allocating or locking.
pub struct UpstreamLink {
    pub status: Arc<AudioStatus>,
    /// Preallocated 24-band spectrum analyzer (created once at mixer construction, zero RT allocs).
    spectrum: spectrum::Spectrum,
    rms_acc: f32,
    rms_samples: u32,
    rms_smooth: f32,
}

impl UpstreamLink {
    pub fn new(status: Arc<AudioStatus>, format: AudioFormat) -> Self {
        Self {
            status,
            spectrum: spectrum::Spectrum::new(format.sample_rate, format.channels),
            rms_acc: 0.0,
            rms_samples: 0,
            rms_smooth: 0.0,
        }
    }
}

/// Control endpoints returned alongside `DualDeckMixer` when constructed.
pub struct MixerChannels {
    pub cmd_tx: Sender<MixerCmd>,
    pub event_rx: Receiver<MixerEvent>,
    pub drop_rx: Receiver<PcmConsumer>,
    pub clock_telemetry: Arc<SharedClockTelemetry>,
    pub diagnostics: Arc<AutoMixDiagnostics>,
    pub volume_bits: Arc<AtomicU32>,
}

/// Real-time dual-deck audio mixer implementing `rodio::Source`.
pub struct DualDeckMixer {
    format: AudioFormat,
    clock: SharedClock,
    clock_telemetry: Arc<SharedClockTelemetry>,
    diagnostics: Arc<AutoMixDiagnostics>,
    cmd_rx: Receiver<MixerCmd>,
    event_tx: Sender<MixerEvent>,
    /// Bounded deferred-drop channel: retired consumers are dropped on the control thread.
    drop_tx: Sender<PcmConsumer>,
    /// Preallocated RT-side overflow holding retired consumers if `drop_tx` is temporarily full
    /// (prevents `PcmConsumer` / `rtrb` heap deallocation inside the RT callback!).
    drop_overflow: Vec<Option<PcmConsumer>>,
    /// Preallocated RT-side overflow holding lifecycle events if `event_tx` is temporarily full.
    event_overflow: VecDeque<MixerEvent>,
    /// Logical primary (outgoing/audible) and secondary (incoming/prepared) decks.
    primary: RtDeck,
    secondary: RtDeck,
    /// Currently armed or active transition schedule.
    schedule: Option<TransitionSchedule>,
    transition_started: bool,
    transition_committed: bool,
    /// Actual frames rendered during the currently active overlap (for honest telemetry).
    active_overlap_frames: u64,
    /// Per-transition isolated Phase 6.3 telemetry accumulators (RT-only, zero-alloc).
    active_transition_id: u64,
    active_out_pcm_frames: u64,
    active_in_pcm_frames: u64,
    active_both_pcm_frames: u64,
    active_pre_gain_nonsilent_frames: u64,
    active_post_gain_nonsilent_frames: u64,
    active_in_entry_ms: u64,
    /// Click-free cancel ramp active when cancelling mid-overlap before retiring `secondary`.
    cancel_ramp: Option<CancelRamp>,
    /// Click-free finish ramp active when Deck A hits early EOS mid-transition.
    finish_ramp: Option<FinishRamp>,
    cancel_ramp_len: u32,
    /// Master gain (smoothed per frame to prevent zipper noise).
    master_vol: f32,
    target_vol: f32,
    vol_step: f32,
    volume_bits: Arc<AtomicU32>,
    /// Pause fade gain (1.0 playing -> 0.0 paused).
    pause_gain: f32,
    pause_target: f32,
    pause_step: f32,
    instant_pause_step: f32,
    instant_pause: bool,
    /// Preallocated fixed-size per-block scratch buffers (ZERO RT allocations).
    buf_a: Vec<f32>,
    buf_b: Vec<f32>,
    mix_buf: Vec<f32>,
    mix_pos: usize,
    mix_len: usize,
    /// Optional lock-free telemetry link to upstream `AudioStatus`.
    upstream: Option<UpstreamLink>,
    /// Set on `MixerCmd::Shutdown`.
    shutdown: bool,
    /// Enable nanosecond block timing instrumentation (off unless diagnostics requested).
    measure_timing: bool,
}

impl DualDeckMixer {
    pub fn new(
        format: AudioFormat,
        upstream_status: Option<Arc<AudioStatus>>,
        diagnostics: Arc<AutoMixDiagnostics>,
        measure_timing: bool,
    ) -> (Self, MixerChannels) {
        let (cmd_tx, cmd_rx) = bounded::<MixerCmd>(64);
        let (event_tx, event_rx) = bounded::<MixerEvent>(128);
        let (drop_tx, drop_rx) = bounded::<PcmConsumer>(64);
        let clock_telemetry = Arc::new(SharedClockTelemetry::default());
        let volume_bits = Arc::new(AtomicU32::new(1.0f32.to_bits()));

        let ch = format.channels.max(1) as usize;
        let rate = format.sample_rate.max(1) as f32;
        let block_samples = MIXER_BLOCK_FRAMES * ch;
        let cancel_ramp_len = (rate * CANCEL_RAMP_MS / 1000.0).round().max(32.0) as u32;

        let upstream = upstream_status.map(|st| UpstreamLink::new(st, format));

        let mut drop_overflow = Vec::with_capacity(RT_DROP_OVERFLOW_CAP);
        for _ in 0..RT_DROP_OVERFLOW_CAP {
            drop_overflow.push(None);
        }

        let mixer = Self {
            format,
            clock: SharedClock::new(format),
            clock_telemetry: clock_telemetry.clone(),
            diagnostics: diagnostics.clone(),
            cmd_rx,
            event_tx,
            drop_tx,
            drop_overflow,
            event_overflow: VecDeque::with_capacity(RT_EVENT_OVERFLOW_CAP),
            primary: RtDeck::empty(DeckId::A, format),
            secondary: RtDeck::empty(DeckId::B, format),
            schedule: None,
            transition_started: false,
            transition_committed: false,
            active_overlap_frames: 0,
            active_transition_id: 0,
            active_out_pcm_frames: 0,
            active_in_pcm_frames: 0,
            active_both_pcm_frames: 0,
            active_pre_gain_nonsilent_frames: 0,
            active_post_gain_nonsilent_frames: 0,
            active_in_entry_ms: 0,
            cancel_ramp: None,
            finish_ramp: None,
            cancel_ramp_len,
            master_vol: 1.0,
            target_vol: 1.0,
            vol_step: 1.0 / (rate * VOL_RAMP_MS / 1000.0).max(1.0),
            volume_bits: volume_bits.clone(),
            pause_gain: 1.0,
            pause_target: 1.0,
            pause_step: 1.0 / (rate * PAUSE_FADE_MS / 1000.0).max(1.0),
            instant_pause_step: 1.0 / (rate * INSTANT_PAUSE_FADE_MS / 1000.0).max(1.0),
            instant_pause: false,
            buf_a: vec![0.0; block_samples],
            buf_b: vec![0.0; block_samples],
            mix_buf: vec![0.0; block_samples],
            mix_pos: 0,
            mix_len: 0,
            upstream,
            shutdown: false,
            measure_timing,
        };

        let channels = MixerChannels { cmd_tx, event_rx, drop_rx, clock_telemetry, diagnostics, volume_bits };
        (mixer, channels)
    }

    #[inline]
    pub const fn format(&self) -> AudioFormat {
        self.format
    }

    #[inline]
    pub const fn rendered_frames(&self) -> u64 {
        self.clock.rendered_frames()
    }

    #[cfg(test)]
    pub fn test_fill_channels_for_delayed_consumer(&self) {
        let fmt = self.format;
        while self.drop_tx.try_send(super::buffer::pcm_ring(999, fmt, 256).1).is_ok() {}
        let dummy = MixerEvent::DeckError { generation: 999 };
        while self.event_tx.try_send(dummy).is_ok() {}
    }

    /// Flush any RT-side overflowed drops and events into their bounded channels non-blockingly.
    #[allow(clippy::collapsible_if)]
    fn flush_overflows(&mut self) {
        let mut drop_backlog = 0usize;
        for slot in &mut self.drop_overflow {
            if let Some(c) = slot.take() {
                if let Err(crossbeam_channel::TrySendError::Full(c)) = self.drop_tx.try_send(c) {
                    *slot = Some(c);
                    drop_backlog += 1;
                }
            }
        }
        self.diagnostics.deferred_drop_backlog.store(drop_backlog + self.drop_tx.len(), Ordering::Relaxed);

        while let Some(&ev) = self.event_overflow.front() {
            if self.event_tx.try_send(ev).is_ok() {
                self.event_overflow.pop_front();
            } else {
                break;
            }
        }
        self.diagnostics.pending_event_backlog.store(self.event_overflow.len() + self.event_tx.len(), Ordering::Relaxed);
    }

    /// Hand a retired consumer off to the non-RT drop queue. If `drop_tx` is temporarily full
    /// due to a delayed control thread, park it in the preallocated RT overflow array instead
    /// of deallocating its heap ring buffer on the RT callback thread!
    fn retire_consumer(&mut self, consumer: Option<PcmConsumer>) {
        let Some(c) = consumer else { return };
        match self.drop_tx.try_send(c) {
            Ok(()) => {}
            Err(crossbeam_channel::TrySendError::Full(c)) => {
                if let Some(slot) = self.drop_overflow.iter_mut().find(|s| s.is_none()) {
                    *slot = Some(c);
                } else {
                    // Only if all 64 + 32 = 96 deferred drop slots are exhausted (catastrophic stall).
                    self.diagnostics.deferred_drop_overflows.fetch_add(1, Ordering::Relaxed);
                    drop(c);
                }
            }
            Err(crossbeam_channel::TrySendError::Disconnected(c)) => {
                // Control thread already exited; drop cleanly.
                drop(c);
            }
        }
    }

    /// Emit a lifecycle event without blocking or allocating; queues into fixed-cap overflow if full.
    fn emit(&mut self, ev: MixerEvent) {
        if self.event_overflow.is_empty() {
            match self.event_tx.try_send(ev) {
                Ok(()) => return,
                Err(crossbeam_channel::TrySendError::Full(ev)) => {
                    if self.event_overflow.len() < RT_EVENT_OVERFLOW_CAP {
                        self.event_overflow.push_back(ev);
                    } else {
                        self.diagnostics.event_overflows.fetch_add(1, Ordering::Relaxed);
                    }
                    return;
                }
                Err(crossbeam_channel::TrySendError::Disconnected(_)) => return,
            }
        }
        if self.event_overflow.len() < RT_EVENT_OVERFLOW_CAP {
            self.event_overflow.push_back(ev);
        } else {
            self.diagnostics.event_overflows.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[inline]
    fn reset_active_transition_counters(&mut self) {
        self.active_overlap_frames = 0;
        self.active_transition_id = 0;
        self.active_out_pcm_frames = 0;
        self.active_in_pcm_frames = 0;
        self.active_both_pcm_frames = 0;
        self.active_pre_gain_nonsilent_frames = 0;
        self.active_post_gain_nonsilent_frames = 0;
        self.active_in_entry_ms = 0;
        self.diagnostics.cur_transition_out_pcm_frames.store(0, Ordering::Relaxed);
        self.diagnostics.cur_transition_in_pcm_frames.store(0, Ordering::Relaxed);
        self.diagnostics.cur_transition_both_pcm_frames.store(0, Ordering::Relaxed);
        self.diagnostics.cur_transition_pre_gain_nonsilent_frames.store(0, Ordering::Relaxed);
        self.diagnostics.cur_transition_post_gain_nonsilent_frames.store(0, Ordering::Relaxed);
    }

    /// Drain pending control commands non-blockingly at block boundaries.
    fn drain_commands(&mut self) {
        while let Ok(cmd) = self.cmd_rx.try_recv() {
            match cmd {
                MixerCmd::LoadPrimary { generation, consumer, source_format, start_source_ms, duration_ms, norm_gain } => {
                    let prev_a = self.primary.load(generation, consumer, source_format, start_source_ms, duration_ms, norm_gain, DiagDeckState::Playing);
                    self.retire_consumer(prev_a);
                    // Loading a brand new primary cancels any obsolete secondary/schedule.
                    if let Some(sched) = self.schedule.take() {
                        self.emit(MixerEvent::Transition(TransitionEvent::Cancelled {
                            out_generation: sched.out_generation,
                            in_generation: sched.in_generation,
                            reason: CancelReason::Skip,
                            frame: self.clock.rendered_frames(),
                        }));
                    }
                    let prev_b = self.secondary.clear();
                    self.retire_consumer(prev_b);
                    self.transition_started = false;
                    self.transition_committed = false;
                    self.finish_ramp = None;
                    self.reset_active_transition_counters();
                    self.diagnostics.set_state(DiagState::SingleDeck);
                }
                MixerCmd::LoadSecondary { generation, consumer, source_format, start_source_ms, duration_ms, norm_gain } => {
                    let prev_b = self.secondary.load(generation, consumer, source_format, start_source_ms, duration_ms, norm_gain, DiagDeckState::Prepared);
                    self.retire_consumer(prev_b);
                    self.schedule = None;
                    self.transition_started = false;
                    self.transition_committed = false;
                    self.finish_ramp = None;
                    self.diagnostics.set_state(DiagState::Ready);
                }
                MixerCmd::ArmTransition(sched) => {
                    // Never overwrite an already-executing transition schedule except via CancelSecondary!
                    if self.transition_started {
                        self.diagnostics.stale_events_rejected.fetch_add(1, Ordering::Relaxed);
                    } else if self.primary.generation == sched.out_generation && self.secondary.generation == sched.in_generation && sched.in_generation != 0 {
                        self.schedule = Some(sched);
                        self.transition_started = false;
                        self.transition_committed = false;
                        self.finish_ramp = None;
                        self.reset_active_transition_counters();
                        self.diagnostics.transition_start_frame.store(sched.start_frame, Ordering::Relaxed);
                        self.diagnostics.transition_commit_frame.store(sched.commit_frame, Ordering::Relaxed);
                        self.diagnostics.transition_end_frame.store(sched.end_frame, Ordering::Relaxed);
                        self.diagnostics.scheduled_overlap_frames.store(sched.duration_frames(), Ordering::Relaxed);
                        self.diagnostics.set_state(DiagState::Armed);
                    } else {
                        self.diagnostics.stale_events_rejected.fetch_add(1, Ordering::Relaxed);
                    }
                }
                MixerCmd::CancelSecondary { reason } => {
                    self.cancel_secondary_internal(reason);
                }
                MixerCmd::StopAll => {
                    if let Some(sched) = self.schedule.take() {
                        self.emit(MixerEvent::Transition(TransitionEvent::Cancelled {
                            out_generation: sched.out_generation,
                            in_generation: sched.in_generation,
                            reason: CancelReason::Stop,
                            frame: self.clock.rendered_frames(),
                        }));
                    }
                    let a = self.primary.clear();
                    let b = self.secondary.clear();
                    self.retire_consumer(a);
                    self.retire_consumer(b);
                    self.transition_started = false;
                    self.transition_committed = false;
                    self.finish_ramp = None;
                    self.reset_active_transition_counters();
                    self.diagnostics.set_state(DiagState::Idle);
                }
                MixerCmd::SetVolume(v) => {
                    self.target_vol = v.clamp(0.0, 2.0);
                    self.volume_bits.store(self.target_vol.to_bits(), Ordering::Relaxed);
                }
                MixerCmd::SetNormGain { generation, gain } => {
                    if self.primary.generation == generation {
                        self.primary.target_norm = gain;
                    }
                    if self.secondary.generation == generation {
                        self.secondary.target_norm = gain;
                    }
                }
                MixerCmd::SetPaused { paused, instant } => {
                    self.pause_target = if paused { 0.0 } else { 1.0 };
                    self.instant_pause = instant;
                }
                MixerCmd::ResetClock => {
                    self.clock.reset();
                    if self.schedule.is_some() {
                        self.cancel_secondary_internal(CancelReason::DeviceLost);
                    }
                }
                MixerCmd::Shutdown => {
                    let a = self.primary.clear();
                    let b = self.secondary.clear();
                    self.retire_consumer(a);
                    self.retire_consumer(b);
                    self.schedule = None;
                    self.shutdown = true;
                    self.diagnostics.set_state(DiagState::Disabled);
                }
            }
        }
    }

    fn cancel_secondary_internal(&mut self, reason: CancelReason) {
        self.finish_ramp = None;
        let out_gen = self.primary.generation;
        let in_gen = self.secondary.generation;
        let was_overlapping = self.transition_started && self.secondary.is_loaded() && self.secondary.deck_gain > 0.001;
        let had_secondary = self.schedule.take().is_some() || self.secondary.is_loaded();

        // If cancelling mid-overlap while Deck B is audible, execute a click-free ~15 ms ramp
        // (Deck B -> 0.0, Deck A -> 1.0) before retiring Deck B so there is zero step click!
        if was_overlapping && !matches!(reason, CancelReason::DeckBError | CancelReason::Stop) {
            self.cancel_ramp = Some(CancelRamp {
                from_a: self.primary.deck_gain,
                from_b: self.secondary.deck_gain,
                pos: 0,
                len: self.cancel_ramp_len,
            });
            self.transition_started = false;
            self.transition_committed = false;
            self.reset_active_transition_counters();
            self.primary.state = DiagDeckState::Playing;
            self.secondary.state = DiagDeckState::FadingOut;
            self.diagnostics.set_state(DiagState::SingleDeck);
        } else {
            self.cancel_ramp = None;
            let prev_b = self.secondary.clear();
            self.retire_consumer(prev_b);
            self.transition_started = false;
            self.transition_committed = false;
            self.reset_active_transition_counters();
            if self.primary.is_loaded() {
                self.primary.deck_gain = 1.0;
                self.primary.state = DiagDeckState::Playing;
                self.diagnostics.set_state(DiagState::SingleDeck);
            } else {
                self.diagnostics.set_state(DiagState::Idle);
            }
        }
        if had_secondary {
            self.diagnostics.cancellations.fetch_add(1, Ordering::Relaxed);
            self.emit(MixerEvent::Transition(TransitionEvent::Cancelled {
                out_generation: out_gen,
                in_generation: in_gen,
                reason,
                frame: self.clock.rendered_frames(),
            }));
        }
    }

    /// Rotate secondary deck into primary slot on transition completion without touching
    /// the output device or master DSP chain.
    fn rotate_decks(&mut self, completed_sched: TransitionSchedule, frame: u64) {
        // Capture outgoing deck's final exit position BEFORE clearing `self.primary`.
        let actual_out_exit_ms = self.primary.source_position_ms();
        let executed_frames = self.active_overlap_frames;
        let tr_id = self.active_transition_id;
        let out_pcm = self.active_out_pcm_frames;
        let in_pcm = self.active_in_pcm_frames;
        let both_pcm = self.active_both_pcm_frames;
        let pre_ns = self.active_pre_gain_nonsilent_frames;
        let post_ns = self.active_post_gain_nonsilent_frames;
        let actual_in_entry_ms = self.active_in_entry_ms;

        let old_primary_consumer = self.primary.clear();
        self.retire_consumer(old_primary_consumer);

        // Swap Deck B into primary, resetting logical ID cleanly while preserving all Deck B playback state.
        std::mem::swap(&mut self.primary, &mut self.secondary);
        self.primary.id = DeckId::A;
        self.secondary.id = DeckId::B;
        self.primary.deck_gain = 1.0;
        self.primary.state = DiagDeckState::Playing;
        self.schedule = None;
        self.transition_started = false;
        self.transition_committed = false;
        self.finish_ramp = None;
        self.reset_active_transition_counters();

        self.diagnostics.transitions_completed.fetch_add(1, Ordering::Relaxed);
        self.diagnostics.last_transition_overlap_frames.store(executed_frames, Ordering::Relaxed);
        self.diagnostics.last_transition_id.store(tr_id, Ordering::Relaxed);
        self.diagnostics.last_transition_out_gen.store(completed_sched.out_generation, Ordering::Relaxed);
        self.diagnostics.last_transition_in_gen.store(completed_sched.in_generation, Ordering::Relaxed);
        self.diagnostics.last_transition_out_pcm_frames.store(out_pcm, Ordering::Relaxed);
        self.diagnostics.last_transition_in_pcm_frames.store(in_pcm, Ordering::Relaxed);
        self.diagnostics.last_transition_both_pcm_frames.store(both_pcm, Ordering::Relaxed);
        self.diagnostics.last_transition_pre_gain_nonsilent_frames.store(pre_ns, Ordering::Relaxed);
        self.diagnostics.last_transition_post_gain_nonsilent_frames.store(post_ns, Ordering::Relaxed);
        self.diagnostics.last_actual_out_exit_ms.store(actual_out_exit_ms, Ordering::Relaxed);
        self.diagnostics.last_actual_in_entry_ms.store(actual_in_entry_ms, Ordering::Relaxed);
        self.diagnostics.set_state(DiagState::SingleDeck);
        self.emit(MixerEvent::Transition(TransitionEvent::Completed {
            out_generation: completed_sched.out_generation,
            in_generation: completed_sched.in_generation,
            frame,
        }));
    }

    /// Render the next fixed block of `MIXER_BLOCK_FRAMES` frames into `self.mix_buf`.
    /// Strictly wait-free, allocation-free, lock-free.
    pub fn render_block(&mut self) {
        let t0 = self.measure_timing.then(Instant::now);

        self.flush_overflows();
        self.drain_commands();
        if self.shutdown {
            self.mix_len = 0;
            self.mix_pos = 0;
            return;
        }

        // Sync upstream pause & instant_pause flags once per block (never per sample).
        if let Some(link) = &self.upstream {
            let hushed = link.status.hushed.load(Ordering::Relaxed);
            self.pause_target = if hushed { 0.0 } else { 1.0 };
            self.instant_pause = link.status.instant_pause.load(Ordering::Relaxed);
        }
        let target_v = f32::from_bits(self.volume_bits.load(Ordering::Relaxed));
        self.target_vol = target_v;

        let ch = self.format.channels.max(1) as usize;
        let frames = MIXER_BLOCK_FRAMES;
        let total_samples = frames * ch;
        self.mix_pos = 0;
        self.mix_len = total_samples;

        // Fully paused or idle: output clean silence without advancing source positions or clock.
        if (self.pause_target == 0.0 && self.pause_gain == 0.0) || (!self.primary.is_loaded() && !self.secondary.is_loaded()) {
            self.clock.set_paused(true);
            self.mix_buf[..total_samples].fill(0.0);
            self.publish_telemetry(t0);
            return;
        }
        self.clock.set_paused(false);

        let abort_underrun_frames = (self.format.sample_rate as u64 * DECK_B_ABORT_UNDERRUN_MS / 1000).max(64);
        let min_ready_frames = (self.format.sample_rate as u64 * MIN_READY_MS / 1000).max(16) as usize;

        // Render in contiguous sub-spans split ONLY at exact transition boundary frames
        // (`start_frame`, `commit_frame`, `end_frame`). This preserves 0-frame transition
        // accuracy while reading from `rtrb` once per sub-span (typically 1x per 256 frames
        // instead of 256x), cutting per-frame atomic overhead by ~5x.
        let mut f_cursor = 0usize;
        let mut pcm_overlap_frames = 0usize;
        let mut nonsilent_overlap_frames = 0usize;
        let mut sum_sq_pre_a = 0.0f32;
        let mut sum_sq_pre_b = 0.0f32;
        let mut sum_sq_a = 0.0f32;
        let mut sum_sq_b = 0.0f32;
        let mut sum_sq_mix = 0.0f32;
        while f_cursor < frames {
            let cur_frame = self.clock.rendered_frames();

            // 1. Check exact frame-accurate transition triggers BEFORE pulling samples for `cur_frame`.
            if let Some(sched) = self.schedule {
                if !self.transition_started && cur_frame >= sched.start_frame {
                    let b_ready = self.secondary.is_loaded()
                        && !self.secondary.has_error()
                        && !self.secondary.is_cancelled()
                        && (self.secondary.available_frames() >= min_ready_frames
                            || (self.secondary.available_frames() > 0
                                && (self.primary.eos_signaled
                                    || self.secondary.consumer.as_ref().is_some_and(|c| c.meta().is_eos()))));
                    if b_ready {
                        self.transition_started = true;
                        self.finish_ramp = None;
                        self.reset_active_transition_counters();
                        let tr_id = self.diagnostics.transition_id.fetch_add(1, Ordering::Relaxed) + 1;
                        self.active_transition_id = tr_id;
                        self.active_in_entry_ms = self.secondary.source_position_ms();
                        self.primary.state = DiagDeckState::FadingOut;
                        self.secondary.state = DiagDeckState::FadingIn;
                        self.diagnostics.transitions_started.fetch_add(1, Ordering::Relaxed);
                        self.diagnostics.set_state(DiagState::Transitioning);
                        self.emit(MixerEvent::Transition(TransitionEvent::Started {
                            out_generation: sched.out_generation,
                            in_generation: sched.in_generation,
                            frame: cur_frame,
                        }));
                    } else {
                        let reason = if self.secondary.has_error() { CancelReason::DeckBError } else { CancelReason::DeckBNotReady };
                        self.cancel_secondary_internal(reason);
                        // REV-01: If Deck A is already exhausted (e.g., early EOS raced with Deck B
                        // readiness), finish Deck A immediately so playback never freezes in silence.
                        if self.primary.is_loaded() && self.primary.is_exhausted() {
                            let gen_done = self.primary.generation;
                            self.primary.eos_signaled = true;
                            let c = self.primary.clear();
                            self.retire_consumer(c);
                            self.emit(MixerEvent::DeckFinished { generation: gen_done, output_frame: cur_frame });
                        }
                    }
                }

                if let Some(sched) = self.schedule
                    && self.transition_started
                    && !self.transition_committed
                    && cur_frame >= sched.commit_frame
                {
                    self.transition_committed = true;
                    // REV-12: Publish Deck B's source position BEFORE emitting Committed so the
                    // control thread and OS media controls never observe stale outgoing timestamps.
                    let s_ms = self.secondary.source_position_ms();
                    self.clock_telemetry.secondary_source_ms.store(s_ms, Ordering::Release);
                    self.clock_telemetry.active_source_ms.store(s_ms, Ordering::Release);
                    self.diagnostics.transitions_committed.fetch_add(1, Ordering::Relaxed);
                    self.diagnostics.set_state(DiagState::Committed);
                    self.emit(MixerEvent::Transition(TransitionEvent::Committed {
                        out_generation: sched.out_generation,
                        in_generation: sched.in_generation,
                        frame: cur_frame,
                    }));
                }

                if let Some(sched) = self.schedule
                    && self.transition_started
                    && cur_frame >= sched.end_frame
                {
                    if !self.transition_committed {
                        self.transition_committed = true;
                        let s_ms = self.secondary.source_position_ms();
                        self.clock_telemetry.secondary_source_ms.store(s_ms, Ordering::Release);
                        self.clock_telemetry.active_source_ms.store(s_ms, Ordering::Release);
                        self.diagnostics.transitions_committed.fetch_add(1, Ordering::Relaxed);
                        self.emit(MixerEvent::Transition(TransitionEvent::Committed {
                            out_generation: sched.out_generation,
                            in_generation: sched.in_generation,
                            frame: cur_frame,
                        }));
                    }
                    self.rotate_decks(sched, cur_frame);
                }
            }

            // Determine maximum contiguous span before next transition boundary frame or cancel ramp end.
            let rem = frames - f_cursor;
            let mut span = rem;
            if let Some(ramp) = self.cancel_ramp {
                let ramp_rem = ramp.len.saturating_sub(ramp.pos) as usize;
                if ramp_rem > 0 {
                    span = span.min(ramp_rem);
                }
            }
            if let Some(sched) = self.schedule {
                if !self.transition_started && sched.start_frame > cur_frame {
                    span = span.min((sched.start_frame - cur_frame) as usize);
                } else if self.transition_started {
                    if !self.transition_committed && sched.commit_frame > cur_frame {
                        span = span.min((sched.commit_frame - cur_frame) as usize);
                    }
                    if sched.end_frame > cur_frame {
                        span = span.min((sched.end_frame - cur_frame) as usize);
                    }
                }
            }
            span = span.max(1);

            let cancel_ramping = self.cancel_ramp.is_some() && self.secondary.is_loaded();
            let pull_b = ((self.schedule.is_some() && self.transition_started) || cancel_ramping) && self.secondary.is_loaded();
            let span_samples = span * ch;
            let off_samples = f_cursor * ch;

            // 2. Single chunked SPSC read for Deck A over `span` frames.
            let got_a = if self.primary.is_loaded() {
                let got = self.primary.consumer.as_mut().map_or(0, |c| c.read_frames(&mut self.buf_a[off_samples..off_samples + span_samples]));
                if got < span {
                    self.buf_a[off_samples + got * ch..off_samples + span_samples].fill(0.0);
                }
                got
            } else {
                self.buf_a[off_samples..off_samples + span_samples].fill(0.0);
                0
            };

            // 3. Single chunked SPSC read for Deck B over `span` frames (if actively overlapping).
            let got_b = if pull_b {
                let got = self.secondary.consumer.as_mut().map_or(0, |c| c.read_frames(&mut self.buf_b[off_samples..off_samples + span_samples]));
                if got < span {
                    self.buf_b[off_samples + got * ch..off_samples + span_samples].fill(0.0);
                }
                got
            } else {
                self.buf_b[off_samples..off_samples + span_samples].fill(0.0);
                0
            };

            // Update Deck A consumed frames / underrun / EOS status once per span.
            if got_a > 0 {
                self.primary.consumed_frames += got_a as u64;
                self.primary.underrun_streak_frames = 0;
            }
            let mut eff_span = span;
            let missing_a = span.saturating_sub(got_a);
            if missing_a > 0 && self.primary.is_loaded() {
                if self.primary.has_error() {
                    if !self.primary.error_signaled {
                        self.primary.error_signaled = true;
                        self.primary.state = DiagDeckState::Error;
                        self.emit(MixerEvent::DeckError { generation: self.primary.generation });
                    }
                } else if self.primary.is_exhausted() {
                    if !self.primary.eos_signaled {
                        self.primary.eos_signaled = true;
                        self.primary.state = DiagDeckState::Eos;
                        let gen_done = self.primary.generation;
                        if let Some(mut sched) = self.schedule {
                            let b_ready = self.secondary.is_loaded()
                                && !self.secondary.has_error()
                                && !self.secondary.is_cancelled()
                                && self.secondary.available_frames() > 0;
                            if !b_ready {
                                // Deck B is NOT ready: cancel secondary cleanly and finish Deck A (never rotate empty deck!)
                                let reason = if self.secondary.has_error() { CancelReason::DeckBError } else { CancelReason::DeckBNotReady };
                                self.cancel_secondary_internal(reason);
                                let c = self.primary.clear();
                                self.retire_consumer(c);
                                self.emit(MixerEvent::DeckFinished { generation: gen_done, output_frame: cur_frame + got_a as u64 });
                            } else if !self.transition_started {
                                // Early EOS before scheduled start_frame while Deck B is prepared:
                                // Preserve all `got_a` outgoing PCM frames, then immediately execute a short
                                // anti-click ramp (~10ms) into Deck B at full gain (never fade from dead silence!).
                                let handoff_frame = cur_frame + got_a as u64;
                                let ramp_frames = ((self.format.sample_rate as u64) / 100).max(16).min(self.secondary.available_frames() as u64).max(1);
                                sched.start_frame = handoff_frame;
                                sched.commit_frame = handoff_frame + ramp_frames / 2;
                                sched.end_frame = handoff_frame + ramp_frames;
                                self.schedule = Some(sched);
                                self.diagnostics.transition_start_frame.store(sched.start_frame, Ordering::Relaxed);
                                self.diagnostics.transition_commit_frame.store(sched.commit_frame, Ordering::Relaxed);
                                self.diagnostics.transition_end_frame.store(sched.end_frame, Ordering::Relaxed);
                                self.diagnostics.scheduled_overlap_frames.store(sched.duration_frames(), Ordering::Relaxed);
                                if got_a == 0 {
                                    // Trigger handoff immediately on this exact frame with zero silent gap!
                                    continue;
                                }
                                // Mix only the remaining `got_a` outgoing frames, then trigger on next iteration
                                eff_span = got_a;
                            } else {
                                // REV-11: Early EOS mid-transition: Deck A ran out of PCM before `sched.end_frame`.
                                // Ramp Deck B smoothly from its CURRENT `deck_gain` to unity gain over <= 20ms
                                // using `FinishRamp` (zero single-sample gain discontinuity / click!).
                                let handoff_frame = cur_frame + got_a as u64;
                                let quick_finish = ((self.format.sample_rate as u64) / 50).max(16);
                                let new_end = sched.end_frame.min(handoff_frame + quick_finish).max(handoff_frame + 1);
                                let ramp_len = new_end.saturating_sub(cur_frame).max(1) as u32;
                                self.finish_ramp = Some(FinishRamp {
                                    from_a: self.primary.deck_gain,
                                    from_b: self.secondary.deck_gain,
                                    pos: 0,
                                    len: ramp_len,
                                });
                                sched.end_frame = new_end;
                                sched.commit_frame = sched.commit_frame.min(new_end);
                                self.schedule = Some(sched);
                                self.diagnostics.transition_commit_frame.store(sched.commit_frame, Ordering::Relaxed);
                                self.diagnostics.transition_end_frame.store(sched.end_frame, Ordering::Relaxed);
                                self.diagnostics.scheduled_overlap_frames.store(sched.duration_frames(), Ordering::Relaxed);
                            }
                        } else {
                            let c = self.primary.clear();
                            self.retire_consumer(c);
                            self.emit(MixerEvent::DeckFinished { generation: gen_done, output_frame: cur_frame + got_a as u64 });
                        }
                    }
                } else {
                    self.primary.underrun_streak_frames += missing_a as u64;
                    if let Some(c) = &self.primary.consumer {
                        c.meta().record_underrun(missing_a as u64);
                    }
                }
            }

            // Update Deck B consumed frames / underrun / abort status once per span.
            let mut cancel_b_reason: Option<CancelReason> = None;
            if pull_b {
                if got_b > 0 {
                    self.secondary.consumed_frames += got_b as u64;
                    self.secondary.underrun_streak_frames = 0;
                }
                let missing_b = span.saturating_sub(got_b);
                if missing_b > 0 {
                    if self.secondary.has_error() {
                        cancel_b_reason = Some(CancelReason::DeckBError);
                    } else if self.secondary.is_exhausted() {
                        cancel_b_reason = Some(CancelReason::DeckBUnderrun);
                    } else {
                        self.secondary.underrun_streak_frames += missing_b as u64;
                        if let Some(c) = &self.secondary.consumer {
                            c.meta().record_underrun(missing_b as u64);
                        }
                        if self.secondary.underrun_streak_frames >= abort_underrun_frames && !self.transition_committed {
                            cancel_b_reason = Some(CancelReason::DeckBUnderrun);
                        }
                    }
                }
            }

            // 4. Mix `eff_span` frames smoothly with zero per-frame ring-buffer calls.
            let active_sched = self.schedule.filter(|_| self.transition_started);
            if active_sched.is_some() {
                self.active_overlap_frames = self.active_overlap_frames.saturating_add(eff_span as u64);
            }
            for local_f in 0..eff_span {
                let f = f_cursor + local_f;
                let frame_idx = cur_frame + local_f as u64;
                let base = f * ch;
                let a_has_audio = local_f < got_a;
                let b_has_audio = pull_b && local_f < got_b;

                let (env_a, env_b) = if let Some(ramp) = &mut self.cancel_ramp {
                    let t = ((ramp.pos as f32 + 1.0) / ramp.len.max(1) as f32).min(1.0);
                    ramp.pos = ramp.pos.saturating_add(1);
                    let ga = ramp.from_a + (1.0 - ramp.from_a) * t;
                    let gb = ramp.from_b * (1.0 - t);
                    (ga, gb)
                } else if let Some(ramp) = &mut self.finish_ramp {
                    let t = ((ramp.pos as f32 + 1.0) / ramp.len.max(1) as f32).min(1.0);
                    ramp.pos = ramp.pos.saturating_add(1);
                    let ga = ramp.from_a * (1.0 - t);
                    let gb = ramp.from_b + (1.0 - ramp.from_b) * t;
                    (ga, gb)
                } else {
                    match active_sched {
                        Some(sched) => sched.envelope.gains(sched.progress_at(frame_idx)),
                        None => (1.0f32, 0.0f32),
                    }
                };
                self.primary.deck_gain = env_a;
                if pull_b {
                    self.secondary.deck_gain = env_b;
                }

                if self.master_vol != self.target_vol {
                    let d = self.target_vol - self.master_vol;
                    if d.abs() <= self.vol_step {
                        self.master_vol = self.target_vol;
                    } else {
                        self.master_vol += self.vol_step.copysign(d);
                    }
                }
                if self.pause_gain != self.pause_target {
                    let step = if self.instant_pause { self.instant_pause_step } else { self.pause_step };
                    if self.pause_target > self.pause_gain {
                        self.pause_gain = (self.pause_gain + step).min(1.0);
                    } else {
                        self.pause_gain = (self.pause_gain - step).max(0.0);
                    }
                }

                let norm_a = self.primary.step_norm();
                let norm_b = if pull_b { self.secondary.step_norm() } else { 1.0 };
                let rec_a = self.primary.step_recovery(a_has_audio || !self.primary.is_loaded());
                let rec_b = if pull_b { self.secondary.step_recovery(b_has_audio) } else { 0.0 };

                let eff_gain_a = if pull_b && !b_has_audio && a_has_audio {
                    self.primary.deck_gain.max(1.0 - rec_b)
                } else {
                    self.primary.deck_gain
                };
                let g_a = eff_gain_a * norm_a * rec_a;
                let g_b = if pull_b { self.secondary.deck_gain * norm_b * rec_b } else { 0.0 };
                let master = self.master_vol * self.pause_gain;

                let mut peak_pre_a = 0.0f32;
                let mut peak_pre_b = 0.0f32;
                let mut peak_post_a = 0.0f32;
                let mut peak_post_b = 0.0f32;
                for c in 0..ch {
                    let sa = if a_has_audio { self.buf_a[base + c] } else { 0.0 };
                    let sb = if b_has_audio { self.buf_b[base + c] } else { 0.0 };
                    peak_pre_a = peak_pre_a.max(sa.abs());
                    peak_pre_b = peak_pre_b.max(sb.abs());
                    sum_sq_pre_a += sa * sa;
                    sum_sq_pre_b += sb * sb;

                    let post_a = g_a * sa;
                    let post_b = g_b * sb;
                    peak_post_a = peak_post_a.max(post_a.abs());
                    peak_post_b = peak_post_b.max(post_b.abs());
                    sum_sq_a += post_a * post_a;
                    sum_sq_b += post_b * post_b;

                    let mut s = (post_a + post_b) * master;
                    if !s.is_finite() {
                        s = 0.0;
                    }
                    self.mix_buf[base + c] = s;
                    sum_sq_mix += s * s;
                }

                // True non-silent contribution check & Phase 6.3 per-transition isolated overlap counters.
                // REV-18c: Gate both cumulative and per-transition overlap counters on an active schedule
                // so cancelled ramps never pollute audible overlap telemetry.
                if pull_b && active_sched.is_some() {
                    let both_pcm = a_has_audio && b_has_audio && g_a > 0.001 && g_b > 0.001;
                    let pre_nonsilent = peak_pre_a > 1e-3 && peak_pre_b > 1e-3;
                    let post_nonsilent = peak_post_a > 1e-3 && peak_post_b > 1e-3;
                    if both_pcm {
                        pcm_overlap_frames += 1;
                    }
                    if post_nonsilent {
                        nonsilent_overlap_frames += 1;
                    }
                    if a_has_audio {
                        self.active_out_pcm_frames += 1;
                    }
                    if b_has_audio {
                        self.active_in_pcm_frames += 1;
                    }
                    if both_pcm {
                        self.active_both_pcm_frames += 1;
                    }
                    if pre_nonsilent {
                        self.active_pre_gain_nonsilent_frames += 1;
                    }
                    if post_nonsilent {
                        self.active_post_gain_nonsilent_frames += 1;
                    }
                }

                if self.pause_gain > 0.0 || self.pause_target > 0.0 {
                    self.clock.advance(1);
                }
            }

            if let Some(ramp) = self.cancel_ramp
                && ramp.pos >= ramp.len
            {
                self.cancel_ramp = None;
                let prev_b = self.secondary.clear();
                self.retire_consumer(prev_b);
                self.primary.deck_gain = 1.0;
            }

            if let Some(reason) = cancel_b_reason
                && !cancel_ramping
            {
                self.cancel_secondary_internal(reason);
            }

            f_cursor += eff_span;
        }

        let denom = total_samples.max(1) as f32;
        let rms_pre_a = (sum_sq_pre_a / denom).sqrt();
        let rms_pre_b = (sum_sq_pre_b / denom).sqrt();
        let rms_a = (sum_sq_a / denom).sqrt();
        let rms_b = (sum_sq_b / denom).sqrt();
        let rms_mix = (sum_sq_mix / denom).sqrt();
        let db_pre_a = if rms_pre_a > 1e-5 { (20.0 * rms_pre_a.log10() * 1000.0) as i32 } else { -96000 };
        let db_pre_b = if rms_pre_b > 1e-5 { (20.0 * rms_pre_b.log10() * 1000.0) as i32 } else { -96000 };
        let db_a = if rms_a > 1e-5 { (20.0 * rms_a.log10() * 1000.0) as i32 } else { -96000 };
        let db_b = if rms_b > 1e-5 { (20.0 * rms_b.log10() * 1000.0) as i32 } else { -96000 };
        let db_mix = if rms_mix > 1e-5 { (20.0 * rms_mix.log10() * 1000.0) as i32 } else { -96000 };

        self.diagnostics.deck_a_gain_milli.store((self.primary.deck_gain * 1000.0) as u32, Ordering::Relaxed);
        self.diagnostics.deck_b_gain_milli.store((self.secondary.deck_gain * 1000.0) as u32, Ordering::Relaxed);
        if pcm_overlap_frames > 0 {
            self.diagnostics.both_decks_pcm_frames.fetch_add(pcm_overlap_frames as u64, Ordering::Relaxed);
        }
        if nonsilent_overlap_frames > 0 {
            self.diagnostics.both_decks_audible_frames.fetch_add(nonsilent_overlap_frames as u64, Ordering::Relaxed);
        }
        self.diagnostics.cur_transition_out_pcm_frames.store(self.active_out_pcm_frames, Ordering::Relaxed);
        self.diagnostics.cur_transition_in_pcm_frames.store(self.active_in_pcm_frames, Ordering::Relaxed);
        self.diagnostics.cur_transition_both_pcm_frames.store(self.active_both_pcm_frames, Ordering::Relaxed);
        self.diagnostics.cur_transition_pre_gain_nonsilent_frames.store(self.active_pre_gain_nonsilent_frames, Ordering::Relaxed);
        self.diagnostics.cur_transition_post_gain_nonsilent_frames.store(self.active_post_gain_nonsilent_frames, Ordering::Relaxed);
        self.diagnostics.deck_a_pre_gain_rms_milli_db.store(db_pre_a, Ordering::Relaxed);
        self.diagnostics.deck_b_pre_gain_rms_milli_db.store(db_pre_b, Ordering::Relaxed);
        self.diagnostics.deck_a_rms_milli_db.store(db_a, Ordering::Relaxed);
        self.diagnostics.deck_b_rms_milli_db.store(db_b, Ordering::Relaxed);
        self.diagnostics.mixed_rms_milli_db.store(db_mix, Ordering::Relaxed);

        // 8. Feed upstream RMS level & 24-band Spectrum meter (preallocated, lock-free).
        if let Some(link) = &mut self.upstream {
            let spec_on = link.status.spectrum_on.load(Ordering::Relaxed);
            for &s in &self.mix_buf[..total_samples] {
                if spec_on {
                    link.spectrum.push(s, &link.status.spectrum);
                }
                link.rms_acc += s * s;
                link.rms_samples += 1;
                if link.rms_samples == 2048 {
                    let rms = (link.rms_acc / 2048.0).sqrt();
                    let k = if rms > link.rms_smooth { 0.6 } else { 0.08 };
                    link.rms_smooth += (rms - link.rms_smooth) * k;
                    link.status.level.store(link.rms_smooth.min(1.0).to_bits(), Ordering::Relaxed);
                    link.rms_acc = 0.0;
                    link.rms_samples = 0;
                }
            }
        }

        self.publish_telemetry(t0);
    }

    fn publish_telemetry(&self, t0: Option<Instant>) {
        let rendered = self.clock.rendered_frames();
        let p_ms = self.primary.source_position_ms();
        let s_ms = self.secondary.source_position_ms();
        // Once `TransitionCommitted` fires, active playback ownership belongs to incoming
        // `secondary`, so progress/lyrics immediately reflect its pre-commit consumed audio!
        let active_ms = if self.transition_committed && self.secondary.is_loaded() { s_ms } else { p_ms };
        self.clock_telemetry.rendered_frames.store(rendered, Ordering::Relaxed);
        self.clock_telemetry.active_source_ms.store(active_ms, Ordering::Relaxed);
        self.clock_telemetry.primary_source_ms.store(p_ms, Ordering::Relaxed);
        self.clock_telemetry.secondary_source_ms.store(s_ms, Ordering::Relaxed);

        self.diagnostics.output_frame.store(rendered, Ordering::Relaxed);
        self.primary.publish_diag(&self.diagnostics.decks[0]);
        self.secondary.publish_diag(&self.diagnostics.decks[1]);
        self.diagnostics.mixer_blocks_processed.fetch_add(1, Ordering::Relaxed);

        if let Some(start) = t0 {
            let ns = start.elapsed().as_nanos() as u64;
            self.diagnostics.max_block_process_ns.fetch_max(ns, Ordering::Relaxed);
        }
    }
}

impl Iterator for DualDeckMixer {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.mix_pos >= self.mix_len {
            self.render_block();
            if self.shutdown || self.mix_len == 0 {
                return None;
            }
        }
        let sample = self.mix_buf[self.mix_pos];
        self.mix_pos += 1;
        Some(sample)
    }
}

impl rodio::Source for DualDeckMixer {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> rodio::ChannelCount {
        NonZero::new(self.format.channels.max(1)).unwrap()
    }

    fn sample_rate(&self) -> rodio::SampleRate {
        NonZero::new(self.format.sample_rate.max(1)).unwrap()
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::buffer::pcm_ring;
    use super::super::diagnostics::AutoMixDiagnostics;
    use super::super::{AudioFormat, EnvelopeKind, TransitionSchedule};
    use super::{DualDeckMixer, MIXER_BLOCK_FRAMES, MixerCmd};

    fn make_const_ring(generation: u64, fmt: AudioFormat, frames: usize, amp: f32, mark_eos: bool) -> super::super::buffer::PcmConsumer {
        let (mut prod, cons, _meta) = pcm_ring(generation, fmt, frames.max(512) + 256);
        let buf = vec![amp; frames * fmt.channels as usize];
        let mut off = 0usize;
        while off < frames {
            let w = prod.write_frames(&buf[off * fmt.channels as usize..]);
            assert!(w > 0);
            off += w;
        }
        if mark_eos {
            prod.mark_eos();
        }
        cons
    }

    #[test]
    fn phase63_per_transition_telemetry_and_pre_gain_rms_are_isolated_and_accurate() {
        let fmt = AudioFormat::new(48_000, 2);
        let diag = Arc::new(AutoMixDiagnostics::new());
        let (mut mixer, ch) = DualDeckMixer::new(fmt, None, diag.clone(), false);

        // Load primary (gen 1, start=1000ms) and secondary (gen 2, start=3000ms) with 0.5 constant signal (~-6.02 dBFS pre-gain).
        let c1 = make_const_ring(1, fmt, 16_000, 0.5, false);
        let c2 = make_const_ring(2, fmt, 16_000, 0.5, false);
        ch.cmd_tx
            .send(MixerCmd::LoadPrimary {
                generation: 1,
                consumer: c1,
                source_format: fmt,
                start_source_ms: 1_000,
                duration_ms: 10_000,
                norm_gain: 1.0,
            })
            .unwrap();
        ch.cmd_tx
            .send(MixerCmd::LoadSecondary {
                generation: 2,
                consumer: c2,
                source_format: fmt,
                start_source_ms: 3_000,
                duration_ms: 10_000,
                norm_gain: 1.0,
            })
            .unwrap();
        // Arm Transition 1: start=512, dur=2048 frames (end=2560)
        let sched1 = TransitionSchedule::new(1, 2, 512, 2_048, EnvelopeKind::EqualPower);
        ch.cmd_tx.send(MixerCmd::ArmTransition(sched1)).unwrap();

        // Render 4 blocks (1024 frames): 512 pre-overlap + 512 in-overlap.
        for _ in 0..4 {
            mixer.render_block();
        }
        let mid = diag.snapshot();
        assert_eq!(mid.transition_id, 1);
        assert_eq!(diag.cur_transition_out_pcm_frames.load(std::sync::atomic::Ordering::Relaxed), 512);
        assert_eq!(diag.cur_transition_in_pcm_frames.load(std::sync::atomic::Ordering::Relaxed), 512);
        // EqualPower sin(pi/2 * k/2048): k=0 (0.0) and k=1 (0.000767) are <= 0.001; k=2..512 (510 frames) are > 0.001.
        assert_eq!(mid.cur_transition_both_pcm_frames, 510);
        assert_eq!(mid.cur_transition_pre_gain_nonsilent_frames, 512);
        assert!(mid.cur_transition_post_gain_nonsilent_frames >= 500);
        // Pre-gain RMS of both decks should be ~-6.02 dBFS while post-gain Deck B is attenuated (earlier in fade-in).
        assert!((mid.deck_a_pre_gain_rms_db - (-6.02)).abs() < 0.2, "pre_a={}", mid.deck_a_pre_gain_rms_db);
        assert!((mid.deck_b_pre_gain_rms_db - (-6.02)).abs() < 0.2, "pre_b={}", mid.deck_b_pre_gain_rms_db);
        assert!(mid.deck_b_rms_db < mid.deck_b_pre_gain_rms_db - 2.0, "post_b={} should be lower than pre_b={}", mid.deck_b_rms_db, mid.deck_b_pre_gain_rms_db);

        // Finish Transition 1 (render past frame 2560).
        for _ in 0..8 {
            mixer.render_block();
        }
        let after1 = diag.snapshot();
        assert_eq!(after1.transitions_completed, 1);
        assert_eq!(after1.last_transition_id, 1);
        assert_eq!(after1.last_transition_out_gen, 1);
        assert_eq!(after1.last_transition_in_gen, 2);
        assert_eq!(after1.last_transition_overlap_frames, 2_048);
        assert_eq!(after1.last_transition_out_pcm_frames, 2_048);
        assert_eq!(after1.last_transition_in_pcm_frames, 2_048);
        assert!(after1.last_transition_both_pcm_frames >= 2_040);
        assert_eq!(after1.last_transition_pre_gain_nonsilent_frames, 2_048);
        assert!(after1.last_transition_post_gain_nonsilent_frames >= 2_030);
        assert_eq!(after1.last_actual_in_entry_ms, 3_000);
        // Outgoing deck started at 1000ms and consumed 2560 frames (~53ms) before rotation.
        assert_eq!(after1.last_actual_out_exit_ms, 1_000 + fmt.ms_for_frames(2_560));
        // Current transition counters reset cleanly after rotation.
        assert_eq!(after1.cur_transition_both_pcm_frames, 0);

        // Now run Transition 2 (gen 2 -> gen 3, start_source_ms=5000ms) with a SHORTER 1024-frame overlap to verify isolation!
        let c3 = make_const_ring(3, fmt, 16_000, 0.5, false);
        ch.cmd_tx
            .send(MixerCmd::LoadSecondary {
                generation: 3,
                consumer: c3,
                source_format: fmt,
                start_source_ms: 5_000,
                duration_ms: 10_000,
                norm_gain: 1.0,
            })
            .unwrap();
        let cur = mixer.rendered_frames();
        let sched2 = TransitionSchedule::new(2, 3, cur + MIXER_BLOCK_FRAMES as u64, 1_024, EnvelopeKind::EqualPower);
        ch.cmd_tx.send(MixerCmd::ArmTransition(sched2)).unwrap();
        for _ in 0..8 {
            mixer.render_block();
        }
        let after2 = diag.snapshot();
        assert_eq!(after2.transitions_completed, 2);
        assert_eq!(after2.transition_id, 2);
        assert_eq!(after2.last_transition_id, 2);
        assert_eq!(after2.last_transition_out_gen, 2);
        assert_eq!(after2.last_transition_in_gen, 3);
        assert_eq!(after2.last_transition_overlap_frames, 1_024);
        assert_eq!(after2.last_transition_out_pcm_frames, 1_024);
        assert_eq!(after2.last_transition_in_pcm_frames, 1_024);
        assert_eq!(after2.last_actual_in_entry_ms, 5_000);
        // Cumulative counters must sum BOTH transitions while per-transition counters stay isolated to Transition 2!
        assert!(after2.both_decks_pcm_frames >= after1.both_decks_pcm_frames + 1_015);
        assert!(after2.last_transition_both_pcm_frames <= 1_024);
    }

    #[test]
    fn early_eos_shortening_updates_scheduled_overlap_frames() {
        let fmt = AudioFormat::new(48_000, 2);
        let diag = Arc::new(AutoMixDiagnostics::new());
        let (mut mixer, ch) = DualDeckMixer::new(fmt, None, diag.clone(), false);

        // Primary has only 1024 frames total (marks EOS), while schedule asks for a 4800-frame overlap starting at 512.
        let c1 = make_const_ring(10, fmt, 1_024, 0.5, true);
        let c2 = make_const_ring(11, fmt, 16_000, 0.5, false);
        ch.cmd_tx
            .send(MixerCmd::LoadPrimary {
                generation: 10,
                consumer: c1,
                source_format: fmt,
                start_source_ms: 0,
                duration_ms: 5_000,
                norm_gain: 1.0,
            })
            .unwrap();
        ch.cmd_tx
            .send(MixerCmd::LoadSecondary {
                generation: 11,
                consumer: c2,
                source_format: fmt,
                start_source_ms: 0,
                duration_ms: 10_000,
                norm_gain: 1.0,
            })
            .unwrap();
        let sched = TransitionSchedule::new(10, 11, 512, 4_800, EnvelopeKind::EqualPower);
        ch.cmd_tx.send(MixerCmd::ArmTransition(sched)).unwrap();

        for _ in 0..12 {
            mixer.render_block();
        }
        let snap = diag.snapshot();
        assert_eq!(snap.transitions_completed, 1);
        assert!(
            snap.scheduled_overlap_frames < 4_800,
            "scheduled_overlap_frames should reflect early-EOS shortening, got {}",
            snap.scheduled_overlap_frames
        );
        assert_eq!(snap.scheduled_overlap_frames, snap.last_transition_overlap_frames);
    }
}
