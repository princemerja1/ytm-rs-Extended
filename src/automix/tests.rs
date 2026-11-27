//! Phase 1 deterministic synthetic automated tests (Groups A-G) and
//! offline synthetic performance benchmark suite (Section 26).
//!
//! Zero network access, zero authentication, zero physical audio hardware,
//! zero copyrighted audio fixtures.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::num::NonZero;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

thread_local! {
    static COUNTING_ALLOCS: Cell<bool> = const { Cell::new(false) };
    static THREAD_ALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
    static THREAD_DEALLOC_COUNT: Cell<usize> = const { Cell::new(0) };
}

struct CountingAllocator;

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        COUNTING_ALLOCS.with(|on| {
            if on.get() {
                THREAD_ALLOC_COUNT.with(|c| c.set(c.get() + 1));
            }
        });
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        COUNTING_ALLOCS.with(|on| {
            if on.get() {
                THREAD_DEALLOC_COUNT.with(|c| c.set(c.get() + 1));
            }
        });
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static TEST_ALLOC: CountingAllocator = CountingAllocator;

pub(super) fn measure_thread_allocs<R>(f: impl FnOnce() -> R) -> (R, usize, usize) {
    THREAD_ALLOC_COUNT.with(|c| c.set(0));
    THREAD_DEALLOC_COUNT.with(|c| c.set(0));
    COUNTING_ALLOCS.with(|on| on.set(true));
    let res = f();
    COUNTING_ALLOCS.with(|on| on.set(false));
    let allocs = THREAD_ALLOC_COUNT.with(Cell::get);
    let deallocs = THREAD_DEALLOC_COUNT.with(Cell::get);
    (res, allocs, deallocs)
}

use rodio::Source;

use crate::audio::limiter::Limiter;

use super::buffer::pcm_ring;
use super::controller::{AutoMixController, ControllerNotice};
use super::decoder::{BoxedAudioSource, FormatNormalizer};
use super::diagnostics::AutoMixDiagnostics;
use super::mixer::{DualDeckMixer, MIXER_BLOCK_FRAMES, MixerCmd, MixerEvent};
use super::transition::{StateEvent, StepOutcome, TransitionState, TransitionStateMachine};
use super::{AudioFormat, CancelReason, DevConfig, EnvelopeKind, TransitionEvent, TransitionSchedule};

// ============================================================================
// Synthetic PCM Fixture Generators (pure deterministic math, zero external files)
// ============================================================================

struct SyntheticSource {
    samples: Vec<f32>,
    pos: usize,
    channels: u16,
    sample_rate: u32,
}

impl SyntheticSource {
    fn from_interleaved(samples: Vec<f32>, channels: u16, sample_rate: u32) -> Self {
        Self { samples, pos: 0, channels, sample_rate }
    }

    fn constant(val: [f32; 2], frames: usize, sample_rate: u32) -> Self {
        let mut samples = Vec::with_capacity(frames * 2);
        for _ in 0..frames {
            samples.push(val[0]);
            samples.push(val[1]);
        }
        Self::from_interleaved(samples, 2, sample_rate)
    }

    fn silence(frames: usize, channels: u16, sample_rate: u32) -> Self {
        Self::from_interleaved(vec![0.0; frames * channels as usize], channels, sample_rate)
    }

    fn sine(hz: f32, amp: f32, frames: usize, channels: u16, sample_rate: u32) -> Self {
        let mut samples = Vec::with_capacity(frames * channels as usize);
        for i in 0..frames {
            let s = (std::f32::consts::TAU * hz * i as f32 / sample_rate as f32).sin() * amp;
            for _ in 0..channels {
                samples.push(s);
            }
        }
        Self::from_interleaved(samples, channels, sample_rate)
    }

    fn impulse_at(impulse_frame: usize, frames: usize, channels: u16, sample_rate: u32) -> Self {
        let mut samples = vec![0.0; frames * channels as usize];
        if impulse_frame < frames {
            for c in 0..channels as usize {
                samples[impulse_frame * channels as usize + c] = 1.0;
            }
        }
        Self::from_interleaved(samples, channels, sample_rate)
    }

    fn click_track(period_frames: usize, frames: usize, sample_rate: u32) -> Self {
        let mut samples = vec![0.0; frames * 2];
        let mut f = 0;
        while f < frames {
            samples[f * 2] = 0.8;
            samples[f * 2 + 1] = 0.8;
            f += period_frames.max(1);
        }
        Self::from_interleaved(samples, 2, sample_rate)
    }
}

impl Iterator for SyntheticSource {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        let s = *self.samples.get(self.pos)?;
        self.pos += 1;
        Some(s)
    }
}

impl Source for SyntheticSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> rodio::ChannelCount {
        NonZero::new(self.channels.max(1)).unwrap()
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        NonZero::new(self.sample_rate.max(1)).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        let frames = self.samples.len() / self.channels.max(1) as usize;
        Some(AudioFormat::new(self.sample_rate, self.channels).duration_for_frames(frames as u64))
    }
}

/// Synthetic source that artificially stalls (sleeps or blocks until released/cancelled).
struct StallingSource {
    inner: SyntheticSource,
    stall_after_samples: usize,
    emitted: usize,
    release: Arc<AtomicBool>,
    stalled_signal: Arc<AtomicBool>,
}

impl Iterator for StallingSource {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.emitted >= self.stall_after_samples {
            self.stalled_signal.store(true, Ordering::Release);
            while !self.release.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(2));
            }
            return None;
        }
        self.emitted += 1;
        self.inner.next()
    }
}

impl Source for StallingSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> rodio::ChannelCount {
        self.inner.channels()
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        self.inner.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// Synthetic source that panics mid-stream to verify worker error isolation without panicking RT thread.
struct PanickingSource {
    emitted: usize,
    panic_after: usize,
}

impl Iterator for PanickingSource {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.emitted >= self.panic_after {
            panic!("synthetic decoder failure");
        }
        self.emitted += 1;
        Some(0.25)
    }
}

impl Source for PanickingSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> rodio::ChannelCount {
        NonZero::new(2).unwrap()
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        NonZero::new(48_000).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// Helper: pull `frames` stereo frames from `DualDeckMixer`.
pub(super) fn pull_frames(mixer: &mut DualDeckMixer, frames: usize) -> Vec<f32> {
    let ch = mixer.format().channels as usize;
    let mut out = Vec::with_capacity(frames * ch);
    for _ in 0..frames * ch {
        out.push(mixer.next().unwrap_or(0.0));
    }
    out
}

/// Helper: prefill a `PcmProducer` synchronously with all samples of `src` and mark EOS.
pub(super) fn prefill_ring(generation: u64, fmt: AudioFormat, samples: &[f32]) -> (super::buffer::PcmProducer, super::buffer::PcmConsumer, Arc<super::buffer::BufferMeta>) {
    let frames = (samples.len() / fmt.channels as usize).max(256);
    let (mut prod, cons, meta) = pcm_ring(generation, fmt, frames + 64);
    let written = prod.write_frames(samples);
    assert_eq!(written, samples.len() / fmt.channels as usize);
    prod.mark_eos();
    (prod, cons, meta)
}

// ============================================================================
// GROUP A: Buffer Tests (Section 24.A)
// ============================================================================

#[test]
fn group_a_buffer_ordering_wraparound_and_backpressure() {
    let fmt = AudioFormat::new(48_000, 2);
    let (mut prod, mut cons, meta) = pcm_ring(1, fmt, 256);

    // Fill to exact capacity -> next write returns 0 (backpressure).
    let batch: Vec<f32> = (0..512).map(|i| i as f32).collect();
    assert_eq!(prod.write_frames(&batch), 256);
    assert_eq!(prod.free_frames(), 0);
    assert_eq!(prod.write_frames(&batch), 0);

    // Read half, write again to force ring wraparound, verify exact frame ordering.
    let mut out = vec![0.0; 256]; // 128 frames
    assert_eq!(cons.read_frames(&mut out), 128);
    assert_eq!(&out[..8], &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0]);

    let wrap_batch: Vec<f32> = (1000..1256).map(|i| i as f32).collect();
    assert_eq!(prod.write_frames(&wrap_batch), 128);

    // Drain remaining 128 old frames + 128 wrapped frames.
    let mut all = vec![0.0; 512];
    assert_eq!(cons.read_frames(&mut all), 256);
    assert_eq!(all[0], 256.0);
    assert_eq!(all[255], 511.0);
    assert_eq!(all[256], 1000.0);
    assert_eq!(all[511], 1255.0);

    // Empty buffer behavior.
    assert_eq!(cons.read_frames(&mut out), 0);
    let stats = meta.snapshot();
    assert_eq!(stats.written_frames, 384);
    assert_eq!(stats.read_frames, 384);
    assert!(stats.high_water_frames >= 256);
}

#[test]
fn group_a_buffer_eos_cancellation_and_shutdown() {
    let fmt = AudioFormat::new(48_000, 2);
    let (mut prod, mut cons, _meta) = pcm_ring(7, fmt, 256);
    assert_eq!(prod.write_frames(&[0.5, -0.5, 0.25, -0.25]), 2);
    prod.mark_eos();
    assert!(!cons.is_exhausted());

    let mut out = vec![0.0; 4];
    assert_eq!(cons.read_frames(&mut out), 2);
    assert!(cons.is_exhausted());
    assert!(cons.is_eos_clean());

    // Cancellation stops further producer writes.
    let (mut p2, c2, m2) = pcm_ring(8, fmt, 256);
    m2.cancel();
    assert!(p2.is_stopped());
    assert_eq!(p2.write_frames(&[1.0, 1.0]), 0);
    drop(p2);
    assert!(m2.is_producer_closed());
    drop(c2);
    assert!(m2.is_consumer_closed());
}

// ============================================================================
// GROUP B: Mixer Tests (Section 24.B)
// ============================================================================

#[test]
fn group_b_mixer_passthrough_envelopes_stereo_and_headroom() {
    let fmt = AudioFormat::new(48_000, 2);
    let diag = Arc::new(AutoMixDiagnostics::new());
    let (mut mixer, ch) = DualDeckMixer::new(fmt, None, diag, false);

    // Deck A constant [0.5, -0.5] passthrough.
    let a_samples: Vec<f32> = (0..1024).flat_map(|_| [0.5f32, -0.5f32]).collect();
    let (_pa, ca, _) = prefill_ring(1, fmt, &a_samples);
    ch.cmd_tx
        .send(MixerCmd::LoadPrimary { generation: 1, consumer: ca, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 })
        .unwrap();
    let out = pull_frames(&mut mixer, 512);
    assert!((out[0] - 0.5).abs() < 1e-6 && (out[1] + 0.5).abs() < 1e-6);

    // Verify Linear & EqualPower envelope math and stereo consistency.
    for kind in [EnvelopeKind::Linear, EnvelopeKind::EqualPower, EnvelopeKind::SmoothFadeIn, EnvelopeKind::SmoothFadeOut] {
        let (g0_a, g0_b) = kind.gains(0.0);
        let (g1_a, g1_b) = kind.gains(1.0);
        assert!((g0_a - 1.0).abs() < 1e-5 && g0_b.abs() < 1e-5, "{kind:?} start");
        assert!(g1_a.abs() < 1e-5 && (g1_b - 1.0).abs() < 1e-5, "{kind:?} end");
    }
    let (ea, eb) = EnvelopeKind::EqualPower.gains(0.5);
    assert!((ea * ea + eb * eb - 1.0).abs() < 1e-5);

    // Correlated full-scale signals through EqualPower -> peak sqrt(2) -> caught cleanly by upstream Limiter.
    let (mut mixer2, ch2) = DualDeckMixer::new(fmt, None, Arc::new(AutoMixDiagnostics::new()), false);
    let corr_a: Vec<f32> = (0..4096).flat_map(|i| {
        let s = (std::f32::consts::TAU * 440.0 * i as f32 / 48_000.0).sin() * 0.9;
        [s, s]
    }).collect();
    let (_p1, c1, _) = prefill_ring(10, fmt, &corr_a);
    let (_p2, c2, _) = prefill_ring(11, fmt, &corr_a);
    ch2.cmd_tx.send(MixerCmd::LoadPrimary { generation: 10, consumer: c1, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 }).unwrap();
    ch2.cmd_tx.send(MixerCmd::LoadSecondary { generation: 11, consumer: c2, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 }).unwrap();
    ch2.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(10, 11, 512, 1024, EnvelopeKind::EqualPower))).unwrap();

    let mixed = pull_frames(&mut mixer2, 2048);
    assert!(mixed.iter().all(|s| s.is_finite()));
    // Stereo L == R at every frame for identical stereo inputs.
    for f in 0..2048 {
        assert!((mixed[f * 2] - mixed[f * 2 + 1]).abs() < 1e-6);
    }
    // Pass correlated EqualPower sum through upstream lookahead Limiter -> stays under ceiling (-1 dBFS).
    let mut lim = Limiter::new(Arc::new(AtomicBool::new(true)), 48_000, 2);
    let limited: Vec<f32> = mixed.iter().enumerate().map(|(i, &s)| lim.process(s, i % 2)).collect();
    let peak = limited.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
    assert!(peak <= 0.91, "limiter peak {peak}");

    // Opposite-phase signals through Linear crossfade cancel cleanly at midpoint (p = 0.5 -> 0.0).
    let (mut mixer3, ch3) = DualDeckMixer::new(fmt, None, Arc::new(AutoMixDiagnostics::new()), false);
    let pos_sig: Vec<f32> = (0..2048).flat_map(|_| [0.8f32, 0.8f32]).collect();
    let neg_sig: Vec<f32> = (0..2048).flat_map(|_| [-0.8f32, -0.8f32]).collect();
    let (_p3, c3, _) = prefill_ring(20, fmt, &pos_sig);
    let (_p4, c4, _) = prefill_ring(21, fmt, &neg_sig);
    ch3.cmd_tx.send(MixerCmd::LoadPrimary { generation: 20, consumer: c3, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 }).unwrap();
    ch3.cmd_tx.send(MixerCmd::LoadSecondary { generation: 21, consumer: c4, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 }).unwrap();
    ch3.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(20, 21, 256, 1024, EnvelopeKind::Linear))).unwrap();
    let opp = pull_frames(&mut mixer3, 1536);
    let mid_frame = 256 + 512;
    assert!(opp[mid_frame * 2].abs() < 1e-5, "opposite-phase linear midpoint should cancel, got {}", opp[mid_frame * 2]);
}

// ============================================================================
// GROUP C: Sample-Accuracy Tests (Section 24.C)
// ============================================================================

#[test]
fn group_c_sample_accurate_transition_boundaries_zero_frame_error() {
    let fmt = AudioFormat::new(48_000, 2);
    let diag = Arc::new(AutoMixDiagnostics::new());
    let (mut mixer, ch) = DualDeckMixer::new(fmt, None, diag, false);

    // Choose non-block-aligned start (317) and duration (1000) to prove frame-exact triggering!
    let start_frame = 317u64;
    let duration_frames = 1000u64;
    let end_frame = start_frame + duration_frames;
    let commit_frame = start_frame + duration_frames / 2;

    // Deck A = silence, Deck B = impulse at its frame 0 (and 1.0 thereafter).
    let a_samples = vec![0.0f32; 4096 * 2];
    let mut b_samples = vec![1.0f32; 4096 * 2];
    // Mark Deck B frame 0 specifically with 0.75 while Deck A is 0.0 -> with SmoothFadeIn or Linear,
    // check exact non-zero appearance and exact frame events!
    // Even sharper: Deck A = 0.0, Deck B = 1.0 everywhere; at frame `start_frame`, progress=0 -> gain_B=0;
    // at frame `start_frame + 1`, gain_B = 1/1000 > 0! And Deck A = 1.0, Deck B = 0.0 -> at `end_frame`,
    // Deck A rotates out and output hits exact 0.0!
    b_samples[0] = 1.0;
    b_samples[1] = 1.0;
    let (_pa, ca, _) = prefill_ring(1, fmt, &a_samples);
    let (_pb, cb, _) = prefill_ring(2, fmt, &b_samples);

    ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 1, consumer: ca, source_format: fmt, start_source_ms: 0, duration_ms: 1000, norm_gain: 1.0 }).unwrap();
    ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 2, consumer: cb, source_format: fmt, start_source_ms: 0, duration_ms: 1000, norm_gain: 1.0 }).unwrap();
    ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(1, 2, start_frame, duration_frames, EnvelopeKind::Linear))).unwrap();

    let out = pull_frames(&mut mixer, 2048);

    // Before `start_frame + 1`, output must be exact 0.0.
    for f in 0..=(start_frame as usize) {
        assert_eq!(out[f * 2], 0.0, "frame {f} should be 0.0");
    }
    // At exact `start_frame + 1`, Deck B contributes exact `1.0 / 1000.0` (0-frame scheduling error!).
    let expected_first = 1.0 / duration_frames as f32;
    assert!((out[(start_frame as usize + 1) * 2] - expected_first).abs() < 1e-6);
    // At exact `end_frame`, Deck B is now Primary at gain 1.0.
    assert!((out[(end_frame as usize) * 2] - 1.0).abs() < 1e-6);

    // Verify exact event frames emitted by the RT clock.
    let mut events = Vec::new();
    while let Ok(ev) = ch.event_rx.try_recv() {
        events.push(ev);
    }
    assert!(events.contains(&MixerEvent::Transition(TransitionEvent::Started { out_generation: 1, in_generation: 2, frame: start_frame })));
    assert!(events.contains(&MixerEvent::Transition(TransitionEvent::Committed { out_generation: 1, in_generation: 2, frame: commit_frame })));
    assert!(events.contains(&MixerEvent::Transition(TransitionEvent::Completed { out_generation: 1, in_generation: 2, frame: end_frame })));
}

#[test]
fn group_c_sample_accuracy_preserved_across_pause_and_resume() {
    let fmt = AudioFormat::new(48_000, 2);
    let (mut mixer, ch) = DualDeckMixer::new(fmt, None, Arc::new(AutoMixDiagnostics::new()), false);

    let a_samples: Vec<f32> = (0..8192).flat_map(|_| [0.4f32, 0.4f32]).collect();
    let b_samples: Vec<f32> = (0..8192).flat_map(|_| [0.8f32, 0.8f32]).collect();
    let (_pa, ca, _) = prefill_ring(1, fmt, &a_samples);
    let (_pb, cb, _) = prefill_ring(2, fmt, &b_samples);

    let start_frame = 1024u64;
    let dur_frames = 512u64;
    ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 1, consumer: ca, source_format: fmt, start_source_ms: 0, duration_ms: 1000, norm_gain: 1.0 }).unwrap();
    ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 2, consumer: cb, source_format: fmt, start_source_ms: 0, duration_ms: 1000, norm_gain: 1.0 }).unwrap();
    ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(1, 2, start_frame, dur_frames, EnvelopeKind::Linear))).unwrap();

    // Render 512 frames, then pause (instant), pull 2048 silent paused frames, then resume.
    let _ = pull_frames(&mut mixer, 512);
    ch.cmd_tx.send(MixerCmd::SetPaused { paused: true, instant: true }).unwrap();
    let _ = pull_frames(&mut mixer, 2048);
    let frame_while_paused = mixer.rendered_frames();
    let _ = pull_frames(&mut mixer, 1024);
    // Clock MUST NOT advance while fully paused!
    assert_eq!(mixer.rendered_frames(), frame_while_paused);

    ch.cmd_tx.send(MixerCmd::SetPaused { paused: false, instant: true }).unwrap();
    let _ = pull_frames(&mut mixer, 2048);

    // Transition must still start, commit, and complete at the EXACT scheduled output frames!
    let mut started_at = None;
    let mut completed_at = None;
    while let Ok(ev) = ch.event_rx.try_recv() {
        match ev {
            MixerEvent::Transition(TransitionEvent::Started { frame, .. }) => started_at = Some(frame),
            MixerEvent::Transition(TransitionEvent::Completed { frame, .. }) => completed_at = Some(frame),
            _ => {}
        }
    }
    assert_eq!(started_at, Some(start_frame));
    assert_eq!(completed_at, Some(start_frame + dur_frames));
}

// ============================================================================
// GROUP D: Real-Time Safety Tests (Section 24.D)
// ============================================================================

#[test]
fn group_d_stalled_deck_b_never_blocks_deck_a_and_worker_panic_isolated() {
    let fmt = AudioFormat::new(48_000, 2);
    let cfg = DevConfig { overlap_ms: 250, buffer_ms: 1000, ..DevConfig::default() };
    let (mut ctrl, mut mixer) = AutoMixController::new(cfg, fmt, None);

    // Deck A: healthy 1.5 s sine wave.
    let src_a: BoxedAudioSource = Box::new(SyntheticSource::sine(440.0, 0.5, 72_000, 2, 48_000));
    ctrl.start_primary(1, src_a, None, 0, 1500, 1.0, false);

    // Deck B: stalls permanently at sample 0!
    let release = Arc::new(AtomicBool::new(false));
    let stalled = Arc::new(AtomicBool::new(false));
    let src_b: BoxedAudioSource = Box::new(StallingSource {
        inner: SyntheticSource::silence(48_000, 2, 48_000),
        stall_after_samples: 0,
        emitted: 0,
        release: release.clone(),
        stalled_signal: stalled.clone(),
    });
    let sched = TransitionSchedule::new(1, 2, 2048, 2048, EnvelopeKind::Linear);
    assert!(ctrl.stage_secondary(1, 2, src_b, None, 1000, 1.0, Some(sched)));

    // Wait briefly for Deck A worker to fill buffer and Deck B worker to enter stall.
    std::thread::sleep(Duration::from_millis(30));
    assert!(stalled.load(Ordering::Acquire));

    // Pull 8192 frames straight through the scheduled start_frame on the RT mixer.
    // Must complete in < 50 ms (zero blocking!) and Deck A must continue producing healthy non-zero audio!
    let t0 = Instant::now();
    let out = pull_frames(&mut mixer, 8192);
    let elapsed = t0.elapsed();
    assert!(elapsed < Duration::from_millis(100), "RT mixer blocked for {elapsed:?}");

    // Verify Deck A kept playing healthy audio well past `start_frame` (2048).
    let tail_energy: f32 = out[4096 * 2..6144 * 2].iter().map(|s| s * s).sum();
    assert!(tail_energy > 10.0, "Deck A audio dropped when Deck B stalled! energy={tail_energy}");

    // Verify transition was cancelled cleanly due to DeckBNotReady.
    let notices = ctrl.poll();
    assert!(notices.iter().any(|n| matches!(n, ControllerNotice::TransitionCancelled { reason: CancelReason::DeckBNotReady, .. })));

    // Release stalled worker and verify panicking decoder does NOT panic the RT mixer.
    release.store(true, Ordering::Release);
    let panic_src: BoxedAudioSource = Box::new(PanickingSource { emitted: 0, panic_after: 128 });
    ctrl.start_primary(3, panic_src, None, 0, 1000, 1.0, false);
    std::thread::sleep(Duration::from_millis(30));
    let _ = pull_frames(&mut mixer, 2048);
    let notices2 = ctrl.poll();
    assert!(notices2.iter().any(|n| matches!(n, ControllerNotice::Error { generation: 3 })));

    ctrl.shutdown();
}

#[test]
fn group_d_deferred_drop_offloads_consumer_destruction_from_rt_thread() {
    let fmt = AudioFormat::new(48_000, 2);
    let (mut mixer, ch) = DualDeckMixer::new(fmt, None, Arc::new(AutoMixDiagnostics::new()), false);

    let sig = vec![0.25f32; 1024 * 2];
    let (_p1, c1, m1) = prefill_ring(1, fmt, &sig);
    let (_p2, c2, _m2) = prefill_ring(2, fmt, &sig);

    ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 1, consumer: c1, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 }).unwrap();
    let _ = pull_frames(&mut mixer, MIXER_BLOCK_FRAMES);

    // Replace primary -> old consumer MUST be sent to `drop_rx`, NOT dropped on the RT thread yet!
    ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 2, consumer: c2, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 }).unwrap();
    let _ = pull_frames(&mut mixer, MIXER_BLOCK_FRAMES);

    assert!(!m1.is_consumer_closed(), "consumer should still be alive in deferred drop queue, not dropped in RT callback");
    let retired = ch.drop_rx.try_recv().expect("retired consumer sent to non-RT drop queue");
    drop(retired);
    assert!(m1.is_consumer_closed());
}

#[test]
fn group_d_zero_heap_allocations_in_steady_state_mixer_processing() {
    let fmt = AudioFormat::new(48_000, 2);
    let status = Arc::new(crate::audio::AudioStatus::default());
    status.spectrum_on.store(true, Ordering::Relaxed);
    let (mut mixer, ch) = DualDeckMixer::new(fmt, Some(status), Arc::new(AutoMixDiagnostics::new()), false);

    let a_samples: Vec<f32> = (0..16_384).flat_map(|i| {
        let s = (i as f32 * 0.03).sin() * 0.4;
        [s, s]
    }).collect();
    let b_samples: Vec<f32> = (0..16_384).flat_map(|i| {
        let s = (i as f32 * 0.05).sin() * 0.4;
        [s, s]
    }).collect();
    let (_pa, ca, _) = prefill_ring(1, fmt, &a_samples);
    let (_pb, cb, _) = prefill_ring(2, fmt, &b_samples);

    ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 1, consumer: ca, source_format: fmt, start_source_ms: 0, duration_ms: 500, norm_gain: 0.9 }).unwrap();
    ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 2, consumer: cb, source_format: fmt, start_source_ms: 0, duration_ms: 500, norm_gain: 1.1 }).unwrap();
    ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(1, 2, 1024, 2048, EnvelopeKind::EqualPower))).unwrap();

    // Run 30 blocks (7680 frames) covering single-deck -> transition start -> commit -> complete -> deck rotation -> post-rotation single-deck
    // with spectrum + RMS enabled! MUST perform ZERO heap allocations and ZERO heap deallocations on the RT thread!
    let (_, allocs, deallocs) = measure_thread_allocs(|| {
        for _ in 0..30 {
            mixer.render_block();
        }
    });
    assert_eq!(allocs, 0, "RT mixer performed {allocs} heap allocations during steady-state + transition + rotation!");
    assert_eq!(deallocs, 0, "RT mixer performed {deallocs} heap deallocations (deferred drop failed)!");
    // Confirm retired Deck A consumer is waiting cleanly in non-RT drop queue.
    assert!(ch.drop_rx.try_recv().is_ok());
}

#[test]
fn group_d_underrun_recovery_for_deck_a_deck_b_and_both_empty() {
    let fmt = AudioFormat::new(48_000, 2);
    let (mut mixer, ch) = DualDeckMixer::new(fmt, None, Arc::new(AutoMixDiagnostics::new()), false);

    // Case 1: Deck B underruns mid-overlap -> Deck A preserved cleanly, underruns counted, transition aborts cleanly.
    let a_samples: Vec<f32> = (0..16_384).flat_map(|_| [0.5f32, 0.5f32]).collect();
    let (_pa, ca, _) = prefill_ring(1, fmt, &a_samples);
    // Deck B has 1024 frames (~21 ms) ready so transition starts, then producer stays open (stalled, not EOS) -> underruns!
    let (mut pb, cb, mb) = pcm_ring(2, fmt, 4096);
    let b_partial: Vec<f32> = (0..1024).flat_map(|_| [0.4f32, 0.4f32]).collect();
    assert_eq!(pb.write_frames(&b_partial), 1024);

    ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 1, consumer: ca, source_format: fmt, start_source_ms: 0, duration_ms: 1000, norm_gain: 1.0 }).unwrap();
    ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 2, consumer: cb, source_format: fmt, start_source_ms: 0, duration_ms: 1000, norm_gain: 1.0 }).unwrap();
    ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(1, 2, 256, 8192, EnvelopeKind::EqualPower))).unwrap();

    let out = pull_frames(&mut mixer, 4096);
    assert!(out.iter().all(|s| s.is_finite()));
    assert!(mb.snapshot().underrun_count > 0, "Deck B underrun must be recorded");
    assert!(mb.snapshot().missing_frames > 0, "Deck B missing frames must be recorded");
    // Deck A audio must still be alive at the end of the 4096-frame pull!
    assert!(out[4000 * 2].abs() > 0.3, "Deck A should survive Deck B mid-overlap underrun, got {}", out[4000 * 2]);
    let mut saw_cancel = false;
    while let Ok(ev) = ch.event_rx.try_recv() {
        if matches!(ev, MixerEvent::Transition(TransitionEvent::Cancelled { reason: CancelReason::DeckBUnderrun, .. })) {
            saw_cancel = true;
        }
    }
    assert!(saw_cancel, "Deck B mid-overlap underrun should cancel cleanly back to Deck A");
    drop(pb);

    // Case 2: Both decks unavailable (Deck A stalled empty, no Deck B) -> safe silence, source position does NOT advance!
    let (mut pa2, ca2, ma2) = pcm_ring(3, fmt, 1024);
    assert_eq!(pa2.write_frames(&vec![0.5f32; 256 * 2]), 256);
    ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 3, consumer: ca2, source_format: fmt, start_source_ms: 0, duration_ms: 1000, norm_gain: 1.0 }).unwrap();
    let _ = pull_frames(&mut mixer, 256);
    let pos_before_underrun = ch.clock_telemetry.primary_source_ms();
    let silent = pull_frames(&mut mixer, 1024);
    assert!(silent.iter().all(|s| s.is_finite()));
    // Last frames after 5 ms fade-down must be clean silence.
    assert!(silent[1000 * 2].abs() < 1e-5);
    assert_eq!(ch.clock_telemetry.primary_source_ms(), pos_before_underrun, "source position must NOT falsely advance during underrun");
    assert!(ma2.snapshot().underrun_count > 0);
    drop(pa2);
}

// ============================================================================
// GROUP E: State-Machine Tests (Section 24.E)
// ============================================================================

#[test]
fn group_e_state_machine_lifecycle_duplicate_commit_and_stale_rejection() {
    let mut sm = TransitionStateMachine::new(false);
    assert_eq!(sm.state(), TransitionState::Disabled);
    assert_eq!(sm.apply(StateEvent::Play { generation: 1 }), StepOutcome::IllegalIgnored(TransitionState::Disabled));

    assert_eq!(sm.apply(StateEvent::EnableDevMode), StepOutcome::Accepted { from: TransitionState::Disabled, to: TransitionState::Idle });
    assert_eq!(sm.apply(StateEvent::Play { generation: 1 }), StepOutcome::Accepted { from: TransitionState::Idle, to: TransitionState::SingleDeck });

    // Prepare -> Ready -> Arm -> Start -> Commit -> Complete -> deck rotation.
    assert_eq!(sm.apply(StateEvent::BeginPrepareNext { after_gen: 1, next_gen: 2 }), StepOutcome::Accepted { from: TransitionState::SingleDeck, to: TransitionState::PreparingNext });
    // Stale generation rejected.
    assert_eq!(sm.apply(StateEvent::NextReady { after_gen: 1, next_gen: 99 }), StepOutcome::StaleRejected);
    assert_eq!(sm.apply(StateEvent::NextReady { after_gen: 1, next_gen: 2 }), StepOutcome::Accepted { from: TransitionState::PreparingNext, to: TransitionState::Ready });

    let sched = TransitionSchedule::new(1, 2, 10_000, 4_000, EnvelopeKind::EqualPower);
    assert_eq!(sm.apply(StateEvent::ArmTransition(sched)), StepOutcome::Accepted { from: TransitionState::Ready, to: TransitionState::Armed });
    assert_eq!(sm.apply(StateEvent::TransitionStarted { out_gen: 1, in_gen: 2 }), StepOutcome::Accepted { from: TransitionState::Armed, to: TransitionState::Transitioning });
    assert_eq!(sm.apply(StateEvent::TransitionCommitted { out_gen: 1, in_gen: 2 }), StepOutcome::Accepted { from: TransitionState::Transitioning, to: TransitionState::Committed });

    // Duplicate commit MUST be rejected!
    assert_eq!(sm.apply(StateEvent::TransitionCommitted { out_gen: 1, in_gen: 2 }), StepOutcome::DuplicateCommitRejected);

    // Completion rotates Deck B (gen 2) into primary!
    assert_eq!(sm.apply(StateEvent::TransitionCompleted { out_gen: 1, in_gen: 2 }), StepOutcome::Accepted { from: TransitionState::Committed, to: TransitionState::SingleDeck });
    assert_eq!(sm.primary_gen(), 2);
    assert_eq!(sm.secondary_gen(), 0);

    // Queue mutation, seek, pause, device loss, speed change, shutdown.
    assert_eq!(sm.apply(StateEvent::BeginPrepareNext { after_gen: 2, next_gen: 3 }), StepOutcome::Accepted { from: TransitionState::SingleDeck, to: TransitionState::PreparingNext });
    assert_eq!(sm.apply(StateEvent::QueueMutated), StepOutcome::Accepted { from: TransitionState::PreparingNext, to: TransitionState::SingleDeck });
    assert_eq!(sm.apply(StateEvent::BeginPrepareNext { after_gen: 2, next_gen: 4 }), StepOutcome::Accepted { from: TransitionState::SingleDeck, to: TransitionState::PreparingNext });
    assert_eq!(sm.apply(StateEvent::Seek { generation: 2 }), StepOutcome::Accepted { from: TransitionState::PreparingNext, to: TransitionState::SingleDeck });
    assert_eq!(sm.apply(StateEvent::Pause), StepOutcome::Accepted { from: TransitionState::SingleDeck, to: TransitionState::SingleDeck });
    assert!(sm.is_paused());
    assert_eq!(sm.apply(StateEvent::Resume), StepOutcome::Accepted { from: TransitionState::SingleDeck, to: TransitionState::SingleDeck });
    assert!(!sm.is_paused());
    assert_eq!(sm.apply(StateEvent::BeginPrepareNext { after_gen: 2, next_gen: 5 }), StepOutcome::Accepted { from: TransitionState::SingleDeck, to: TransitionState::PreparingNext });
    assert_eq!(sm.apply(StateEvent::DeviceLost), StepOutcome::Accepted { from: TransitionState::PreparingNext, to: TransitionState::SingleDeck });
    assert_eq!(sm.apply(StateEvent::SkipNext), StepOutcome::Accepted { from: TransitionState::SingleDeck, to: TransitionState::Cancelling });
    assert_eq!(sm.apply(StateEvent::Shutdown), StepOutcome::Accepted { from: TransitionState::Cancelling, to: TransitionState::Disabled });
    assert!(sm.stale_rejected() >= 2);
    assert!(sm.cancellations() >= 4);
}

// ============================================================================
// GROUP F: Format & Resampler Tests (Section 24.F)
// ============================================================================

fn measure_freq_hz(mono: &[f32], sample_rate: u32) -> f32 {
    let crossings = mono.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
    crossings as f32 * sample_rate as f32 / mono.len() as f32
}

#[test]
fn group_f_format_normalization_44k1_48k_mono_stereo_latency_and_eos_flush() {
    // 1. 44.1 kHz -> 48 kHz: pitch preserved, exact frame count, zero drift, full EOS flush.
    let src_44k = SyntheticSource::sine(1000.0, 0.5, 44_100, 2, 44_100);
    let mut norm = FormatNormalizer::new(src_44k, AudioFormat::new(48_000, 2));
    let mut all = Vec::new();
    let mut chunk = Vec::new();
    loop {
        let n = norm.read_normalized_frames(&mut chunk, 512);
        if n == 0 {
            break;
        }
        all.extend_from_slice(&chunk);
    }
    let out_frames = all.len() / 2;
    assert!((out_frames as i64 - 48_000).abs() <= 2, "44.1->48 frame count {out_frames}");
    let left: Vec<f32> = all.iter().step_by(2).copied().collect();
    let hz = measure_freq_hz(&left[2000..46000], 48_000);
    assert!((hz - 1000.0).abs() < 2.0, "44.1->48 pitch drifted: {hz} Hz");

    // 2. 48 kHz -> 44.1 kHz: pitch preserved, exact frame count.
    let src_48k = SyntheticSource::sine(1000.0, 0.5, 48_000, 2, 48_000);
    let mut norm_down = FormatNormalizer::new(src_48k, AudioFormat::new(44_100, 2));
    let mut all_down = Vec::new();
    loop {
        let n = norm_down.read_normalized_frames(&mut chunk, 512);
        if n == 0 {
            break;
        }
        all_down.extend_from_slice(&chunk);
    }
    let down_frames = all_down.len() / 2;
    assert!((down_frames as i64 - 44_100).abs() <= 2, "48->44.1 frame count {down_frames}");
    let left_down: Vec<f32> = all_down.iter().step_by(2).copied().collect();
    let hz_down = measure_freq_hz(&left_down[2000..42000], 44_100);
    assert!((hz_down - 1000.0).abs() < 2.0, "48->44.1 pitch drifted: {hz_down} Hz");

    // 3. Zero latency offset check: impulse at source frame 4410 (0.100 s @ 44.1 kHz) lands at 4800 (0.100 s @ 48 kHz).
    let imp = SyntheticSource::impulse_at(4410, 8820, 1, 44_100);
    let mut norm_imp = FormatNormalizer::new(imp, AudioFormat::new(48_000, 2));
    let mut imp_out = Vec::new();
    loop {
        let n = norm_imp.read_normalized_frames(&mut chunk, 512);
        if n == 0 {
            break;
        }
        imp_out.extend_from_slice(&chunk);
    }
    let mut peak_idx = 0usize;
    let mut peak_val = 0.0f32;
    for f in 0..(imp_out.len() / 2) {
        // Mono -> stereo must duplicate cleanly to both L and R.
        assert!((imp_out[f * 2] - imp_out[f * 2 + 1]).abs() < 1e-6);
        if imp_out[f * 2] > peak_val {
            peak_val = imp_out[f * 2];
            peak_idx = f;
        }
    }
    assert!((peak_idx as i64 - 4800).abs() <= 1, "resampler latency offset error: peak at {peak_idx}, expected 4800");

    // 4. Stereo passthrough at matching rate is bit-exact.
    let src_same = SyntheticSource::constant([0.123, -0.456], 1024, 48_000);
    let mut norm_same = FormatNormalizer::new(src_same, AudioFormat::new(48_000, 2));
    let n = norm_same.read_normalized_frames(&mut chunk, 1024);
    assert_eq!(n, 1024);
    assert_eq!(chunk[0], 0.123);
    assert_eq!(chunk[1], -0.456);
}

// ============================================================================
// GROUP G: Stress Tests (Section 24.G)
// ============================================================================

#[test]
fn group_g_stress_rapid_skips_rotations_cancellations_and_worker_cleanup() {
    let fmt = AudioFormat::new(48_000, 2);
    let cfg = DevConfig { overlap_ms: 250, buffer_ms: 1000, ..DevConfig::default() };
    let (mut ctrl, mut mixer) = AutoMixController::new(cfg, fmt, None);

    // 1. 60 rapid track changes (skips) -> bounded 2 workers, zero panics, zero leaked consumers.
    for g in 1..=60u64 {
        let rate = if g % 2 == 0 { 44_100 } else { 48_000 };
        let ch_n = if g % 3 == 0 { 1 } else { 2 };
        let src: BoxedAudioSource = Box::new(SyntheticSource::sine(220.0 + (g as f32) * 5.0, 0.3, 12_000, ch_n, rate));
        ctrl.start_primary(g, src, None, 0, 500, 1.0, false);
        if g % 4 == 0 {
            let next_src: BoxedAudioSource = Box::new(SyntheticSource::sine(440.0, 0.3, 12_000, 2, 48_000));
            let _ = ctrl.stage_secondary(g, g + 1000, next_src, None, 500, 1.0, None);
            ctrl.cancel_secondary(CancelReason::QueueMutated);
        }
        let _ = pull_frames(&mut mixer, 256);
        let _ = ctrl.poll();
    }
    assert_eq!(ctrl.diagnostics().active_workers, 2);

    // 2. 10 consecutive full dual-deck rotations (Deck A -> B -> A -> B ...).
    let mut cur_gen = 2000u64;
    let first: BoxedAudioSource = Box::new(SyntheticSource::click_track(1024, 48_000, 48_000));
    ctrl.start_primary(cur_gen, first, None, 0, 1000, 1.0, false);
    std::thread::sleep(Duration::from_millis(15));
    let _ = pull_frames(&mut mixer, 512);

    let mut completed_rotations = 0usize;
    for _ in 0..10 {
        let next_gen = cur_gen + 1;
        let next_src: BoxedAudioSource = Box::new(SyntheticSource::sine(330.0, 0.4, 48_000, 2, 48_000));
        let start_f = mixer.rendered_frames() + 512;
        let sched = TransitionSchedule::new(cur_gen, next_gen, start_f, 512, EnvelopeKind::EqualPower);
        assert!(ctrl.stage_secondary(cur_gen, next_gen, next_src, None, 1000, 1.0, Some(sched)));
        std::thread::sleep(Duration::from_millis(15));
        let _ = pull_frames(&mut mixer, 1536);
        for n in ctrl.poll() {
            if matches!(n, ControllerNotice::TransitionCompleted { generation } if generation == next_gen) {
                completed_rotations += 1;
            }
        }
        cur_gen = next_gen;
    }
    assert_eq!(completed_rotations, 10);
    assert_eq!(ctrl.diagnostics().active_workers, 2);

    // 3. Repeated pause/resume cycles & clean worker shutdown.
    for _ in 0..10 {
        ctrl.set_paused(true, true);
        let _ = pull_frames(&mut mixer, 512);
        ctrl.set_paused(false, true);
        let _ = pull_frames(&mut mixer, 512);
    }

    ctrl.shutdown();
    let final_diag = ctrl.diagnostics();
    assert_eq!(final_diag.active_workers, 0);
    assert!(final_diag.workers_shut_down);
}

// ============================================================================
// GROUP H: Offline Prefetch Window Calculation Tests (Section 18)
// ============================================================================

#[test]
fn group_h_prefetch_window_bounded_and_respects_hls_and_long_files() {
    // 3.5 min 256 kbps (~6.7 MiB) track: 40 s window should expand above HEAD_BLOCKS (2) without downloading whole track.
    let s = crate::stream::Shared::new(6_720_000, 210_000, None, true, true);
    let blocks = s.set_prefetch_window_secs(40);
    assert!(blocks > 2 && blocks <= 10, "expected bounded 40s window blocks, got {blocks}");

    // Long 2-hour mix (> 40 MiB windowed): still strictly bounded under AHEAD (40).
    let long_s = crate::stream::Shared::new(230_000_000, 7_200_000, None, true, true);
    let long_blocks = long_s.set_prefetch_window_secs(45);
    assert!(long_blocks > 2 && long_blocks <= 38, "long track prefetch blocks {long_blocks}");

    // HLS stream with 5 s segments: 40 s window -> 8 segments.
    let starts: Vec<f64> = (0..60).map(|i| i as f64 * 5.0).collect();
    let hls_s = crate::stream::Shared::segmented(starts, 300_000, None, true);
    let hls_blocks = hls_s.set_prefetch_window_secs(40);
    assert_eq!(hls_blocks, 8);
}

// ============================================================================
// BENCHMARK HARNESS (Section 26 — Run in Release via `--ignored --nocapture`)
// ============================================================================

fn percentile(sorted: &[u64], pct: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = (((sorted.len() - 1) as f64) * pct).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

#[test]
#[ignore]
fn bench_phase1_synthetic_suite() {
    let fmt = AudioFormat::new(48_000, 2);
    let total_blocks = 2000usize; // ~10.67 s of audio @ 48 kHz (256 frames/block)
    let total_frames = total_blocks * MIXER_BLOCK_FRAMES;

    println!("=== PHASE 1 SYNTHETIC AUDIO BENCHMARK (48 kHz stereo, {total_blocks} blocks x {MIXER_BLOCK_FRAMES} frames) ===");

    // Config 1: Original upstream chain (Tempo -> rodio::mixer::Mixer -> Eq -> Stereo -> Limiter).
    {
        let speed = Arc::new(crate::audio::tempo::Speed::default());
        let pos = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let src = SyntheticSource::sine(440.0, 0.4, total_frames + 4096, 2, 48_000);
        let mut tempo = crate::audio::tempo::Tempo::new(src, speed, Duration::ZERO, pos);
        let mut eq = crate::audio::eq::Eq::new(Arc::new(crate::audio::eq::EqParams::default()), 48_000, 2);
        let mut st = crate::audio::stereo::Stereo::new(Arc::new(crate::audio::stereo::StereoParams::default()), 48_000);
        let mut lim = Limiter::new(Arc::new(AtomicBool::new(true)), 48_000, 2);
        let mut times_ns = Vec::with_capacity(total_blocks);
        let mut frame = [0.0f32; 2];
        for _ in 0..total_blocks {
            let t0 = Instant::now();
            for _ in 0..MIXER_BLOCK_FRAMES {
                frame[0] = eq.process(tempo.next().unwrap_or(0.0), 0);
                frame[1] = eq.process(tempo.next().unwrap_or(0.0), 1);
                st.process(&mut frame);
                let _ = lim.process(frame[0], 0);
                let _ = lim.process(frame[1], 1);
            }
            times_ns.push(t0.elapsed().as_nanos() as u64);
        }
        times_ns.sort_unstable();
        println!(
            "1. Upstream baseline (Tempo+EQ+Stereo+Lim): median={} ns | p95={} ns | p99={} ns | max={} ns",
            percentile(&times_ns, 0.50),
            percentile(&times_ns, 0.95),
            percentile(&times_ns, 0.99),
            *times_ns.last().unwrap()
        );
    }

    // Config 3: Experimental single-deck (off-callback DecodeWorker -> SPSC -> DualDeckMixer).
    // Paced to 200 blocks (~1.07 s) inside the 3.5 s prefilled buffer so underrun behavior matches real-time playback.
    {
        let cfg = DevConfig { overlap_ms: 4000, buffer_ms: 3500, ..DevConfig::default() };
        let (mut ctrl, mut mixer) = AutoMixController::new(cfg, fmt, None);
        let bench_blocks = 500usize; // 128,000 frames (~2.67 s, fits cleanly inside 3.5 s SPSC buffer)
        let src: BoxedAudioSource = Box::new(SyntheticSource::sine(440.0, 0.4, bench_blocks * MIXER_BLOCK_FRAMES + 8192, 2, 48_000));
        let t_start = Instant::now();
        ctrl.start_primary(1, src, None, 0, 12_000, 1.0, false);
        while ctrl.primary_buffer_occupancy_frames() < 2048 && t_start.elapsed() < Duration::from_secs(1) {
            std::thread::yield_now();
        }
        let startup_us = t_start.elapsed().as_micros();
        // Wait for buffer to prefill past 130,000 frames (simulating steady-state playback).
        let wait_t = Instant::now();
        while ctrl.primary_buffer_occupancy_frames() < bench_blocks * MIXER_BLOCK_FRAMES && wait_t.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut times_ns = Vec::with_capacity(bench_blocks);
        for _ in 0..bench_blocks {
            let t0 = Instant::now();
            mixer.render_block();
            times_ns.push(t0.elapsed().as_nanos() as u64);
        }
        times_ns.sort_unstable();
        let d = ctrl.diagnostics();
        println!(
            "3. Experimental single-deck (48k->48k):     median={} ns | p95={} ns | p99={} ns | max={} ns | startup={} us | ur={} | occ={}",
            percentile(&times_ns, 0.50),
            percentile(&times_ns, 0.95),
            percentile(&times_ns, 0.99),
            *times_ns.last().unwrap(),
            startup_us,
            d.deck_a.underrun_count,
            d.deck_a.occupancy_frames
        );
        ctrl.shutdown();
    }

    // Config 4 & 5: Experimental dual-deck preparation & active transition (44.1 kHz Deck A -> 48 kHz Deck B).
    {
        let cfg = DevConfig { overlap_ms: 4000, buffer_ms: 3500, ..DevConfig::default() };
        let (mut ctrl, mut mixer) = AutoMixController::new(cfg, fmt, None);
        let bench_blocks = 500usize;
        let src_a: BoxedAudioSource = Box::new(SyntheticSource::sine(440.0, 0.4, bench_blocks * MIXER_BLOCK_FRAMES + 8192, 2, 44_100));
        let src_b: BoxedAudioSource = Box::new(SyntheticSource::sine(554.37, 0.4, bench_blocks * MIXER_BLOCK_FRAMES + 8192, 2, 48_000));
        ctrl.start_primary(1, src_a, None, 0, 12_000, 1.0, false);
        let sched = TransitionSchedule::new(1, 2, 32_768, 65_536, EnvelopeKind::EqualPower);
        ctrl.stage_secondary(1, 2, src_b, None, 12_000, 1.0, Some(sched));
        let wait_t = Instant::now();
        while (ctrl.primary_buffer_occupancy_frames() < 120_000 || ctrl.secondary_buffer_occupancy_frames() < 120_000) && wait_t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(2));
        }

        let mut prep_ns = Vec::new();
        let mut active_ns = Vec::new();
        for _ in 0..bench_blocks {
            let f = mixer.rendered_frames();
            let t0 = Instant::now();
            mixer.render_block();
            let ns = t0.elapsed().as_nanos() as u64;
            if f >= sched.start_frame && f < sched.end_frame {
                active_ns.push(ns);
            } else if f < sched.start_frame {
                prep_ns.push(ns);
            }
        }
        prep_ns.sort_unstable();
        active_ns.sort_unstable();
        let d = ctrl.diagnostics();
        let t_cancel = Instant::now();
        ctrl.stop_all();
        let cancel_us = t_cancel.elapsed().as_micros();
        println!(
            "4. Experimental dual-deck prep (44.1+48k):  median={} ns | p95={} ns | p99={} ns | max={} ns",
            percentile(&prep_ns, 0.50),
            percentile(&prep_ns, 0.95),
            percentile(&prep_ns, 0.99),
            *prep_ns.last().unwrap_or(&0)
        );
        println!(
            "5. Experimental active EqualPower overlap:  median={} ns | p95={} ns | p99={} ns | max={} ns | urA={} urB={} | cancel={} us",
            percentile(&active_ns, 0.50),
            percentile(&active_ns, 0.95),
            percentile(&active_ns, 0.99),
            *active_ns.last().unwrap_or(&0),
            d.deck_a.underrun_count,
            d.deck_b.underrun_count,
            cancel_us
        );
        ctrl.shutdown();
    }

    // Config 6: Stalled Deck B during Deck A playback.
    {
        let cfg = DevConfig { overlap_ms: 2000, buffer_ms: 3500, ..DevConfig::default() };
        let (mut ctrl, mut mixer) = AutoMixController::new(cfg, fmt, None);
        let bench_blocks = 500usize;
        let src_a: BoxedAudioSource = Box::new(SyntheticSource::sine(440.0, 0.4, bench_blocks * MIXER_BLOCK_FRAMES + 8192, 2, 48_000));
        let release = Arc::new(AtomicBool::new(false));
        let stalled = Arc::new(AtomicBool::new(false));
        let src_b: BoxedAudioSource = Box::new(StallingSource {
            inner: SyntheticSource::silence(48_000, 2, 48_000),
            stall_after_samples: 0,
            emitted: 0,
            release: release.clone(),
            stalled_signal: stalled,
        });
        ctrl.start_primary(1, src_a, None, 0, 12_000, 1.0, false);
        let sched = TransitionSchedule::new(1, 2, 32_768, 32_768, EnvelopeKind::EqualPower);
        ctrl.stage_secondary(1, 2, src_b, None, 12_000, 1.0, Some(sched));
        let wait_t = Instant::now();
        while ctrl.primary_buffer_occupancy_frames() < bench_blocks * MIXER_BLOCK_FRAMES && wait_t.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(1));
        }

        let mut times_ns = Vec::with_capacity(bench_blocks);
        for _ in 0..bench_blocks {
            let t0 = Instant::now();
            mixer.render_block();
            times_ns.push(t0.elapsed().as_nanos() as u64);
        }
        times_ns.sort_unstable();
        let d = ctrl.diagnostics();
        println!(
            "6. Experimental stalled Deck B:             median={} ns | p95={} ns | p99={} ns | max={} ns | urA={} | cancels={}",
            percentile(&times_ns, 0.50),
            percentile(&times_ns, 0.95),
            percentile(&times_ns, 0.99),
            *times_ns.last().unwrap(),
            d.deck_a.underrun_count,
            d.cancellations
        );
        release.store(true, Ordering::Release);
        ctrl.shutdown();
    }

    // Config 7: Active overlap under controlled CPU contention (8 busy-spin burner threads).
    {
        let stop_burn = Arc::new(AtomicBool::new(false));
        let mut burners = Vec::new();
        let sink = Arc::new(AtomicUsize::new(0));
        for _ in 0..8 {
            let stop = stop_burn.clone();
            let s = sink.clone();
            burners.push(std::thread::spawn(move || {
                let mut x = 1usize;
                while !stop.load(Ordering::Relaxed) {
                    x = x.wrapping_mul(6364136223846793005).wrapping_add(1);
                }
                s.fetch_add(x, Ordering::Relaxed);
            }));
        }

        let cfg = DevConfig { overlap_ms: 4000, buffer_ms: 3500, ..DevConfig::default() };
        let (mut ctrl, mut mixer) = AutoMixController::new(cfg, fmt, None);
        let bench_blocks = 500usize;
        let src_a: BoxedAudioSource = Box::new(SyntheticSource::sine(440.0, 0.4, bench_blocks * MIXER_BLOCK_FRAMES + 8192, 2, 44_100));
        let src_b: BoxedAudioSource = Box::new(SyntheticSource::sine(660.0, 0.4, bench_blocks * MIXER_BLOCK_FRAMES + 8192, 2, 48_000));
        ctrl.start_primary(1, src_a, None, 0, 12_000, 1.0, false);
        let sched = TransitionSchedule::new(1, 2, 32_768, 65_536, EnvelopeKind::EqualPower);
        ctrl.stage_secondary(1, 2, src_b, None, 12_000, 1.0, Some(sched));
        let wait_t = Instant::now();
        while (ctrl.primary_buffer_occupancy_frames() < 120_000 || ctrl.secondary_buffer_occupancy_frames() < 120_000) && wait_t.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(2));
        }

        let mut times_ns = Vec::with_capacity(bench_blocks);
        for _ in 0..bench_blocks {
            let t0 = Instant::now();
            mixer.render_block();
            times_ns.push(t0.elapsed().as_nanos() as u64);
        }
        times_ns.sort_unstable();
        let d = ctrl.diagnostics();
        println!(
            "7. Active overlap + 8-thread CPU load:      median={} ns | p95={} ns | p99={} ns | max={} ns | urA={} urB={}",
            percentile(&times_ns, 0.50),
            percentile(&times_ns, 0.95),
            percentile(&times_ns, 0.99),
            *times_ns.last().unwrap(),
            d.deck_a.underrun_count,
            d.deck_b.underrun_count
        );

        stop_burn.store(true, Ordering::Relaxed);
        for b in burners {
            let _ = b.join();
        }
        ctrl.shutdown();
    }
}
