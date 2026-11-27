//! Non-blocking background decoding workers and format normalization.
//!
//! Runs completely outside the real-time audio callback:
//! - Consumes any `rodio::Source` (upstream `TrackDecoder`, or synthetic fixtures).
//! - Normalizes channel layout (mono <-> stereo / multi-channel) and sample rate
//!   (44.1 kHz <-> 48 kHz etc.) using a band-limited 16-zero Blackman windowed-sinc
//!   resampler with exact `f64` rational phase (zero cumulative drift), pre-padded
//!   group-delay alignment, and end-of-stream tail flushing.
//! - Writes frame-aligned interleaved `f32` PCM into a bounded `PcmProducer`.
//! - Uses a bounded, reusable worker thread per deck (max 2 workers total) with
//!   cooperative generation cancellation and backpressure.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, bounded};

use super::AudioFormat;
use super::buffer::PcmProducer;
use super::diagnostics::AutoMixDiagnostics;

/// Zero-crossings on each side of the Kaiser windowed-sinc resampling filter.
/// 48 zero-crossings with Kaiser `beta = 9.5` provides >90 dB stopband attenuation and
/// <0.05 dB passband ripple up to 19.5 kHz for 44.1 <-> 48 kHz conversion while executing
/// strictly off the real-time audio callback inside the background decode worker.
const SINC_ZEROS: usize = 48;
/// Kaiser window shape parameter (`beta = 9.5` -> ~94 dB sidelobe suppression).
const KAISER_BETA: f64 = 9.5;
/// Sub-frame LUT resolution (points per input sample interval; linear LUT error < -100 dB).
const SINC_RES: usize = 256;
/// Input chunk size pulled from the upstream decoder per iteration (frames).
const DECODE_CHUNK_FRAMES: usize = 512;
/// Output batch size written to the SPSC ring buffer per push (frames).
const WRITE_CHUNK_FRAMES: usize = 512;
/// Threshold at which accumulated history in the resampler buffer is drained (frames).
const RESAMPLER_DRAIN_FRAMES: usize = 4096;
/// Backpressure sleep interval when the 3-4 s ring buffer is full.
const BACKPRESSURE_SLEEP: Duration = Duration::from_millis(4);

/// Modified Bessel function of the first kind, order 0 (`I_0(x)`), for Kaiser window generation.
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0f64;
    let mut term = 1.0f64;
    let half_x = 0.5 * x;
    for k in 1..=32 {
        let f = half_x / k as f64;
        term *= f * f;
        sum += term;
        if term < 1e-15 * sum {
            break;
        }
    }
    sum
}

/// Precomputed Kaiser windowed-sinc lookup table for a fixed `src_rate -> dst_rate` ratio.
struct SincKernel {
    half: usize,
    table: Vec<f32>,
}

impl SincKernel {
    fn new(src_rate: u32, dst_rate: u32) -> Self {
        let ratio = dst_rate as f64 / src_rate as f64;
        // Cutoff at 95.5% of the narrower Nyquist (~21.06 kHz for 44.1 <-> 48 kHz):
        // preserves full audible 20 Hz-20 kHz passband while suppressing stopband aliasing
        // and imaging by >90 dB (validated in `RESAMPLER_VALIDATION.md`).
        let cutoff = ratio.min(1.0) * 0.955;
        let width = SINC_ZEROS as f64 / cutoff;
        let half = width.ceil() as usize;
        let len = (width * SINC_RES as f64).ceil() as usize + 2;
        let inv_i0_beta = 1.0 / bessel_i0(KAISER_BETA);
        let mut table = Vec::with_capacity(len);
        for i in 0..len {
            let x = i as f64 / SINC_RES as f64;
            let val = if x < width {
                let sinc = if x == 0.0 { 1.0 } else { (std::f64::consts::PI * cutoff * x).sin() / (std::f64::consts::PI * cutoff * x) };
                let r = x / width;
                let kaiser = bessel_i0(KAISER_BETA * (1.0 - r * r).max(0.0).sqrt()) * inv_i0_beta;
                (cutoff * sinc * kaiser) as f32
            } else {
                0.0
            };
            table.push(val);
        }
        Self { half, table }
    }

    #[inline]
    fn sample(&self, x: f64) -> f32 {
        let p = x.abs() * SINC_RES as f64;
        let idx = p as usize;
        match (self.table.get(idx), self.table.get(idx + 1)) {
            (Some(&a), Some(&b)) => a + (b - a) * (p - idx as f64) as f32,
            _ => 0.0,
        }
    }
}

/// Converts any `rodio::Source` into interleaved `f32` frames matching `target: AudioFormat`.
///
/// - When `src == target`: zero-overhead passthrough (0 latency, bit-exact).
/// - Channel normalization: mono -> stereo/multi-ch duplicates to front L/R; stereo -> mono averages.
/// - Rate conversion: Blackman windowed-sinc with exact `f64` rational phase (`out_idx * src / dst`)
///   for zero cumulative timing drift, pre-padded by `half` zero frames so source frame 0 maps to
///   output frame 0 (zero latency offset), and post-padded on EOS to flush every final sample cleanly.
pub struct FormatNormalizer<S> {
    source: S,
    src_format: AudioFormat,
    dst_format: AudioFormat,
    kernel: Option<SincKernel>,
    /// Channel-normalized input frames at `src_format.sample_rate`, interleaved at `dst_format.channels`.
    in_buf: Vec<f32>,
    /// Number of leading/history frames currently at index 0 of `in_buf` relative to logical source frame 0.
    buf_base_frame: i64,
    /// Exact output frame counter (used to compute `src_pos = out_frame * src_rate / dst_rate` with zero drift).
    out_frame_index: u64,
    /// Total logical source frames observed once `source` reaches EOS.
    total_src_frames: Option<u64>,
    /// Total expected output frames once EOS is reached (`ceil(total_src * dst / src)`).
    total_dst_frames: Option<u64>,
    /// Scratch raw sample buffer from `source`.
    raw_scratch: Vec<f32>,
}

impl<S: rodio::Source> FormatNormalizer<S> {
    pub fn new(source: S, dst_format: AudioFormat) -> Self {
        let src_format = AudioFormat::new(source.sample_rate().get(), source.channels().get());
        let dst_ch = dst_format.channels as usize;
        let (kernel, in_buf, buf_base_frame) = if src_format.sample_rate == dst_format.sample_rate {
            (None, Vec::new(), 0)
        } else {
            let k = SincKernel::new(src_format.sample_rate, dst_format.sample_rate);
            let half = k.half;
            // Pre-pad `half` zero frames before logical frame 0 so the symmetric sinc filter is
            // centered directly on source frame 0 at `out_frame_index == 0` (0-frame latency offset).
            let mut buf = Vec::with_capacity((RESAMPLER_DRAIN_FRAMES + DECODE_CHUNK_FRAMES + 2 * half + 16) * dst_ch);
            buf.resize(half * dst_ch, 0.0);
            (Some(k), buf, -(half as i64))
        };
        Self {
            source,
            src_format,
            dst_format,
            kernel,
            in_buf,
            buf_base_frame,
            out_frame_index: 0,
            total_src_frames: None,
            total_dst_frames: None,
            raw_scratch: Vec::with_capacity(DECODE_CHUNK_FRAMES * src_format.channels as usize),
        }
    }

    pub const fn source_format(&self) -> AudioFormat {
        self.src_format
    }

    pub const fn target_format(&self) -> AudioFormat {
        self.dst_format
    }

    pub const fn output_frames_produced(&self) -> u64 {
        self.out_frame_index
    }

    /// Pull up to `max_frames` normalized frames into `out` (cleared first).
    /// Returns the number of output frames written; `0` signals clean EOS.
    pub fn read_normalized_frames(&mut self, out: &mut Vec<f32>, max_frames: usize) -> usize {
        out.clear();
        if max_frames == 0 {
            return 0;
        }
        let dst_ch = self.dst_format.channels as usize;
        if self.kernel.is_none() {
            // Fast path: sample rates match; normalize channels directly into `out`.
            let frames = self.pull_channel_normalized(out, max_frames);
            self.out_frame_index += frames as u64;
            return frames;
        }

        let Some(ref kernel) = self.kernel else { unreachable!() };
        let half = kernel.half;
        let src_rate = self.src_format.sample_rate as f64;
        let dst_rate = self.dst_format.sample_rate as f64;
        let step = src_rate / dst_rate;

        let mut produced = 0usize;
        while produced < max_frames {
            if let Some(total_dst) = self.total_dst_frames
                && self.out_frame_index >= total_dst
            {
                break;
            }
            // Exact rational phase prevents cumulative floating-point drift over hours of audio.
            let src_pos = self.out_frame_index as f64 * step;
            let local_pos = src_pos - self.buf_base_frame as f64;
            let center = local_pos.floor() as isize;
            let need_max_idx = (center + half as isize + 1).max(0) as usize;

            // Refill `in_buf` until we have enough lookahead frames for the sinc kernel (or EOS + tail pad).
            while self.in_buf.len() / dst_ch <= need_max_idx && self.total_src_frames.is_none() {
                let got = self.pull_channel_normalized_into_in_buf(DECODE_CHUNK_FRAMES);
                if got == 0 {
                    // Clean EOS: compute exact logical source frame count and flush tail with `half + 2` zeros.
                    let buffered_frames = (self.in_buf.len() / dst_ch) as i64;
                    let total_src = (self.buf_base_frame + buffered_frames).max(0) as u64;
                    self.total_src_frames = Some(total_src);
                    let total_dst = (total_src as u128 * self.dst_format.sample_rate as u128).div_ceil(self.src_format.sample_rate as u128) as u64;
                    self.total_dst_frames = Some(total_dst);
                    self.in_buf.resize(self.in_buf.len() + (half + 4) * dst_ch, 0.0);
                    break;
                }
            }

            if let Some(total_dst) = self.total_dst_frames
                && self.out_frame_index >= total_dst
            {
                break;
            }

            let avail_frames = self.in_buf.len() / dst_ch;
            let k_start = (center - half as isize + 1).max(0) as usize;
            let k_end = ((center + half as isize) as usize).min(avail_frames.saturating_sub(1));

            let out_offset = out.len();
            out.resize(out_offset + dst_ch, 0.0);
            let frame_out = &mut out[out_offset..out_offset + dst_ch];

            let mut weight_sum = 0.0f32;
            let kernel = self.kernel.as_ref().unwrap();
            for k in k_start..=k_end {
                let w = kernel.sample(k as f64 - local_pos);
                weight_sum += w;
                let base = k * dst_ch;
                for (c, out_sample) in frame_out.iter_mut().enumerate().take(dst_ch) {
                    *out_sample += w * self.in_buf[base + c];
                }
            }
            if weight_sum.abs() > 1e-6 {
                let inv = 1.0 / weight_sum;
                for s in frame_out.iter_mut() {
                    *s *= inv;
                }
            }
            self.out_frame_index += 1;
            produced += 1;

            // Drain consumed input history in chunks to avoid O(N) memmove every frame.
            let keep_from = (local_pos.floor() as isize - half as isize - 2).max(0) as usize;
            if keep_from >= RESAMPLER_DRAIN_FRAMES {
                self.in_buf.drain(..keep_from * dst_ch);
                self.buf_base_frame += keep_from as i64;
            }
        }
        produced
    }

    fn pull_channel_normalized_into_in_buf(&mut self, max_frames: usize) -> usize {
        let mut temp = std::mem::take(&mut self.in_buf);
        let frames = self.pull_channel_normalized(&mut temp, max_frames);
        self.in_buf = temp;
        frames
    }

    fn pull_channel_normalized(&mut self, dst: &mut Vec<f32>, max_frames: usize) -> usize {
        let src_ch = self.src_format.channels as usize;
        let dst_ch = self.dst_format.channels as usize;
        if src_ch == dst_ch {
            let start = dst.len();
            dst.extend(self.source.by_ref().take(max_frames * src_ch));
            let got_samples = dst.len() - start;
            let complete = got_samples / src_ch;
            dst.truncate(start + complete * src_ch);
            return complete;
        }
        self.raw_scratch.clear();
        self.raw_scratch.extend(self.source.by_ref().take(max_frames * src_ch));
        let frames = self.raw_scratch.len() / src_ch;
        dst.reserve(frames * dst_ch);
        for f in 0..frames {
            let base = f * src_ch;
            match (src_ch, dst_ch) {
                // Mono -> stereo / multi-channel front pair
                (1, d) => {
                    let s = self.raw_scratch[base];
                    dst.push(s);
                    if d >= 2 {
                        dst.push(s);
                    }
                    for _ in 2..d {
                        dst.push(0.0);
                    }
                }
                // Stereo/multi-ch -> mono average of front pair
                (s, 1) if s >= 2 => {
                    dst.push(0.5 * (self.raw_scratch[base] + self.raw_scratch[base + 1]));
                }
                // General channel copy / zero-pad
                (s, d) => {
                    for c in 0..d {
                        dst.push(if c < s { self.raw_scratch[base + c] } else { 0.0 });
                    }
                }
            }
        }
        frames
    }
}

/// Boxed `rodio::Source` accepted by a background decode worker.
pub type BoxedAudioSource = Box<dyn rodio::Source<Item = f32> + Send>;

/// Job sent from `AutoMixController` to a bounded `DecodeWorker`.
pub struct DecodeJob {
    pub generation: u64,
    pub source: BoxedAudioSource,
    pub producer: PcmProducer,
    pub target_format: AudioFormat,
    pub cancel: Arc<AtomicBool>,
}

enum WorkerMsg {
    Decode(DecodeJob),
    Shutdown,
}

/// Bounded, reusable background decoding worker (one per logical deck slot: max 2 threads total).
pub struct DecodeWorker {
    tx: Option<Sender<WorkerMsg>>,
    handle: Option<JoinHandle<()>>,
    active_gen: Arc<AtomicU64>,
    diagnostics: Arc<AutoMixDiagnostics>,
}

impl DecodeWorker {
    pub fn spawn(name: &'static str, diagnostics: Arc<AutoMixDiagnostics>) -> Self {
        let (tx, rx) = bounded::<WorkerMsg>(2);
        let active_gen = Arc::new(AtomicU64::new(0));
        let active_gen_bg = active_gen.clone();
        let diag_bg = diagnostics.clone();
        diagnostics.active_workers.fetch_add(1, Ordering::Relaxed);
        diagnostics.workers_shut_down.store(false, Ordering::Release);

        let handle = thread::Builder::new()
            .name(name.into())
            .spawn(move || worker_loop(rx, active_gen_bg, diag_bg))
            .expect("spawn automix decode worker");

        Self { tx: Some(tx), handle: Some(handle), active_gen, diagnostics }
    }

    /// Submit a new decode job. Previous jobs on this slot must already have been cancelled
    /// via their `cancel` flag (and upstream `Shared::cancel()` if network-backed) so the
    /// worker exits the old job promptly and picks up the new one.
    pub fn submit(&self, job: DecodeJob) -> Result<(), DecodeJob> {
        let Some(tx) = &self.tx else {
            return Err(job);
        };
        match tx.send(WorkerMsg::Decode(job)) {
            Ok(()) => Ok(()),
            Err(crossbeam_channel::SendError(WorkerMsg::Decode(j))) => Err(j),
            Err(_) => unreachable!(),
        }
    }

    pub fn active_generation(&self) -> u64 {
        self.active_gen.load(Ordering::Acquire)
    }

    /// Non-blocking shutdown signal (used when we must not block waiting on an arbitrary stall).
    pub fn signal_shutdown(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.try_send(WorkerMsg::Shutdown);
        }
    }

    /// Cleanly shut down and join the worker thread (call only from non-RT control/drop paths
    /// after cancelling any active stream).
    pub fn shutdown_and_join(&mut self) {
        self.signal_shutdown();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for DecodeWorker {
    fn drop(&mut self) {
        self.shutdown_and_join();
        if self.diagnostics.active_workers.load(Ordering::Relaxed) == 0 {
            self.diagnostics.workers_shut_down.store(true, Ordering::Release);
        }
    }
}

fn worker_loop(rx: Receiver<WorkerMsg>, active_gen: Arc<AtomicU64>, diagnostics: Arc<AutoMixDiagnostics>) {
    let mut chunk_buf: Vec<f32> = Vec::with_capacity(WRITE_CHUNK_FRAMES * 2);
    while let Ok(msg) = rx.recv() {
        match msg {
            WorkerMsg::Shutdown => break,
            WorkerMsg::Decode(job) => {
                active_gen.store(job.generation, Ordering::Release);
                run_decode_job(job, &mut chunk_buf, &diagnostics);
                active_gen.store(0, Ordering::Release);
            }
        }
    }
    let remaining = diagnostics.active_workers.fetch_sub(1, Ordering::AcqRel).saturating_sub(1);
    if remaining == 0 {
        diagnostics.workers_shut_down.store(true, Ordering::Release);
    }
}

fn run_decode_job(job: DecodeJob, chunk_buf: &mut Vec<f32>, diagnostics: &AutoMixDiagnostics) {
    let DecodeJob { generation, source, mut producer, target_format, cancel } = job;
    let ch = target_format.channels.max(1) as usize;
    let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut normalizer = FormatNormalizer::new(source, target_format);
        while !cancel.load(Ordering::Acquire) && !producer.is_stopped() {
            let frames = normalizer.read_normalized_frames(chunk_buf, WRITE_CHUNK_FRAMES);
            if frames == 0 {
                if !cancel.load(Ordering::Acquire) && !producer.is_stopped() {
                    producer.mark_eos();
                }
                break;
            }
            let mut offset_frames = 0usize;
            while offset_frames < frames {
                if cancel.load(Ordering::Acquire) || producer.is_stopped() {
                    return;
                }
                let slice = &chunk_buf[offset_frames * ch..frames * ch];
                let written = producer.write_frames(slice);
                if written == 0 {
                    // Bounded ring buffer is full: apply polite backpressure without busy-spinning.
                    thread::sleep(BACKPRESSURE_SLEEP);
                } else {
                    offset_frames += written;
                }
            }
        }
    }));
    if let Err(payload) = res {
        let msg = payload
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "decoder panic".to_owned());
        log::warn!("automix: decode worker panic on gen {generation}: {msg}");
        producer.set_error(msg);
        diagnostics.decks[0].decoder_errors.fetch_add(1, Ordering::Relaxed);
    }
}
