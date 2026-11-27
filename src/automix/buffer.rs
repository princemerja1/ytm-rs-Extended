//! Bounded lock-free single-producer single-consumer (SPSC) PCM ring buffer
//! built on `rtrb` (MIT OR Apache-2.0, zero transitive dependencies).
//!
//! All reads and writes are strictly frame-aligned (`frames * channels` f32 samples).
//! The consumer path (`PcmConsumer`) is wait-free, allocation-free, lock-free, and
//! syscall-free for safe execution inside the real-time audio callback.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rtrb::{Consumer, Producer, RingBuffer};

use super::AudioFormat;

/// Shared lock-free telemetry and lifecycle flags for a single deck PCM ring buffer.
pub struct BufferMeta {
    pub generation: AtomicU64,
    pub format: AudioFormat,
    pub capacity_frames: usize,
    pub low_water_target_frames: usize,
    pub high_water_target_frames: usize,
    eos: AtomicBool,
    cancelled: AtomicBool,
    has_error: AtomicBool,
    /// Non-real-time error detail string. NEVER locked on the audio callback thread.
    error_detail: Mutex<Option<String>>,
    producer_closed: AtomicBool,
    consumer_closed: AtomicBool,
    occupancy_frames: AtomicUsize,
    high_water_frames: AtomicUsize,
    low_water_frames: AtomicUsize,
    underrun_count: AtomicU64,
    missing_frames: AtomicU64,
    written_frames: AtomicU64,
    read_frames: AtomicU64,
}

/// Snapshot of buffer telemetry collected off the real-time callback.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BufferStats {
    pub generation: u64,
    pub capacity_frames: usize,
    pub occupancy_frames: usize,
    pub high_water_frames: usize,
    pub low_water_frames: usize,
    pub underrun_count: u64,
    pub missing_frames: u64,
    pub written_frames: u64,
    pub read_frames: u64,
    pub eos: bool,
    pub cancelled: bool,
    pub has_error: bool,
    pub producer_closed: bool,
    pub consumer_closed: bool,
}

impl BufferMeta {
    fn new(generation: u64, format: AudioFormat, capacity_frames: usize) -> Self {
        let cap = capacity_frames.max(256);
        Self {
            generation: AtomicU64::new(generation),
            format,
            capacity_frames: cap,
            low_water_target_frames: (cap / 4).max(64),
            high_water_target_frames: ((cap * 3) / 4).max(128),
            eos: AtomicBool::new(false),
            cancelled: AtomicBool::new(false),
            has_error: AtomicBool::new(false),
            error_detail: Mutex::new(None),
            producer_closed: AtomicBool::new(false),
            consumer_closed: AtomicBool::new(false),
            occupancy_frames: AtomicUsize::new(0),
            high_water_frames: AtomicUsize::new(0),
            low_water_frames: AtomicUsize::new(usize::MAX),
            underrun_count: AtomicU64::new(0),
            missing_frames: AtomicU64::new(0),
            written_frames: AtomicU64::new(0),
            read_frames: AtomicU64::new(0),
        }
    }

    #[inline]
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    #[inline]
    pub fn is_eos(&self) -> bool {
        self.eos.load(Ordering::Acquire)
    }

    #[inline]
    pub fn mark_eos(&self) {
        self.eos.store(true, Ordering::Release);
    }

    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    #[inline]
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    #[inline]
    pub fn has_error(&self) -> bool {
        self.has_error.load(Ordering::Acquire)
    }

    /// Record a decoder error from the non-real-time producer thread.
    pub fn set_error(&self, msg: String) {
        if let Ok(mut guard) = self.error_detail.lock() {
            *guard = Some(msg);
        }
        self.has_error.store(true, Ordering::Release);
    }

    /// Read error detail from a non-real-time thread (NEVER call on RT callback).
    pub fn take_error(&self) -> Option<String> {
        self.error_detail.lock().ok().and_then(|mut g| g.take())
    }

    #[inline]
    pub fn is_producer_closed(&self) -> bool {
        self.producer_closed.load(Ordering::Acquire)
    }

    #[inline]
    pub fn is_consumer_closed(&self) -> bool {
        self.consumer_closed.load(Ordering::Acquire)
    }

    #[inline]
    pub fn occupancy_frames(&self) -> usize {
        self.occupancy_frames.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn underrun_count(&self) -> u64 {
        self.underrun_count.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn missing_frames(&self) -> u64 {
        self.missing_frames.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn record_underrun(&self, missing: u64) {
        self.underrun_count.fetch_add(1, Ordering::Relaxed);
        self.missing_frames.fetch_add(missing, Ordering::Relaxed);
    }

    #[inline]
    fn update_watermarks(&self, occ: usize) {
        self.occupancy_frames.store(occ, Ordering::Relaxed);
        self.high_water_frames.fetch_max(occ, Ordering::Relaxed);
        self.low_water_frames.fetch_min(occ, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> BufferStats {
        let low = self.low_water_frames.load(Ordering::Relaxed);
        BufferStats {
            generation: self.generation(),
            capacity_frames: self.capacity_frames,
            occupancy_frames: self.occupancy_frames.load(Ordering::Relaxed),
            high_water_frames: self.high_water_frames.load(Ordering::Relaxed),
            low_water_frames: if low == usize::MAX { 0 } else { low },
            underrun_count: self.underrun_count.load(Ordering::Relaxed),
            missing_frames: self.missing_frames.load(Ordering::Relaxed),
            written_frames: self.written_frames.load(Ordering::Relaxed),
            read_frames: self.read_frames.load(Ordering::Relaxed),
            eos: self.is_eos(),
            cancelled: self.is_cancelled(),
            has_error: self.has_error(),
            producer_closed: self.is_producer_closed(),
            consumer_closed: self.is_consumer_closed(),
        }
    }
}

/// Producer endpoint owned exclusively by a background decode worker.
pub struct PcmProducer {
    inner: Producer<f32>,
    meta: Arc<BufferMeta>,
    channels: usize,
}

/// Consumer endpoint owned exclusively by the real-time `DualDeckMixer`.
/// Must be dropped off the real-time callback via the deferred-drop channel.
pub struct PcmConsumer {
    inner: Consumer<f32>,
    meta: Arc<BufferMeta>,
    channels: usize,
}

/// Create a preallocated, bounded, frame-aligned SPSC PCM ring buffer.
pub fn pcm_ring(generation: u64, format: AudioFormat, capacity_frames: usize) -> (PcmProducer, PcmConsumer, Arc<BufferMeta>) {
    let cap_frames = capacity_frames.max(256);
    let ch = format.channels.max(1) as usize;
    let cap_samples = cap_frames * ch;
    let (prod, cons) = RingBuffer::<f32>::new(cap_samples);
    let meta = Arc::new(BufferMeta::new(generation, format, cap_frames));
    (
        PcmProducer { inner: prod, meta: meta.clone(), channels: ch },
        PcmConsumer { inner: cons, meta: meta.clone(), channels: ch },
        meta,
    )
}

impl PcmProducer {
    #[inline]
    pub fn meta(&self) -> &Arc<BufferMeta> {
        &self.meta
    }

    #[inline]
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Number of complete frames currently available to write without blocking.
    #[inline]
    pub fn free_frames(&self) -> usize {
        self.inner.slots() / self.channels
    }

    /// True if the consumer dropped or this buffer was cancelled.
    #[inline]
    pub fn is_stopped(&self) -> bool {
        self.meta.is_cancelled() || self.meta.is_consumer_closed() || self.inner.is_abandoned()
    }

    /// Write as many complete interleaved frames from `samples` as fit right now.
    /// Returns the number of **frames** written (guaranteed frame-aligned).
    pub fn write_frames(&mut self, samples: &[f32]) -> usize {
        let ch = self.channels;
        let req_frames = samples.len() / ch;
        if req_frames == 0 || self.is_stopped() {
            return 0;
        }
        let avail_frames = self.inner.slots() / ch;
        let frames = req_frames.min(avail_frames);
        if frames == 0 {
            return 0;
        }
        let n_samples = frames * ch;
        if let Ok(mut chunk) = self.inner.write_chunk_uninit(n_samples) {
            let (first, second) = chunk.as_mut_slices();
            let n1 = first.len();
            for (dst, &src) in first.iter_mut().zip(&samples[..n1]) {
                dst.write(src);
            }
            for (dst, &src) in second.iter_mut().zip(&samples[n1..n_samples]) {
                dst.write(src);
            }
            // SAFETY: every slot in both slices (n1 + second.len() == n_samples) was written above.
            unsafe { chunk.commit_all() };
            self.meta.written_frames.fetch_add(frames as u64, Ordering::Relaxed);
            let occ = self.meta.capacity_frames.saturating_sub(self.inner.slots() / ch);
            self.meta.update_watermarks(occ);
            frames
        } else {
            0
        }
    }

    #[inline]
    pub fn mark_eos(&self) {
        self.meta.mark_eos();
    }

    pub fn set_error(&self, msg: String) {
        self.meta.set_error(msg);
    }
}

impl Drop for PcmProducer {
    fn drop(&mut self) {
        self.meta.producer_closed.store(true, Ordering::Release);
    }
}

impl PcmConsumer {
    #[inline]
    pub fn meta(&self) -> &Arc<BufferMeta> {
        &self.meta
    }

    #[inline]
    pub fn generation(&self) -> u64 {
        self.meta.generation()
    }

    #[inline]
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Number of complete frames currently readable without waiting.
    #[inline]
    pub fn available_frames(&self) -> usize {
        self.inner.slots() / self.channels
    }

    /// True if producer finished cleanly (EOS) and zero complete frames remain.
    #[inline]
    pub fn is_exhausted(&self) -> bool {
        self.available_frames() == 0 && (self.meta.is_eos() || self.meta.is_producer_closed() || self.inner.is_abandoned())
    }

    #[inline]
    pub fn is_eos_clean(&self) -> bool {
        self.available_frames() == 0 && self.meta.is_eos() && !self.meta.has_error() && !self.meta.is_cancelled()
    }

    /// Read up to `out.len() / channels` complete interleaved frames without blocking or allocating.
    /// Returns the number of **frames** actually read.
    #[inline]
    pub fn read_frames(&mut self, out: &mut [f32]) -> usize {
        let ch = self.channels;
        let want_frames = out.len() / ch;
        if want_frames == 0 {
            return 0;
        }
        let avail_frames = self.inner.slots() / ch;
        let frames = want_frames.min(avail_frames);
        if frames == 0 {
            self.meta.update_watermarks(0);
            return 0;
        }
        let n_samples = frames * ch;
        if let Ok(chunk) = self.inner.read_chunk(n_samples) {
            let (first, second) = chunk.as_slices();
            let n1 = first.len();
            out[..n1].copy_from_slice(first);
            out[n1..n_samples].copy_from_slice(second);
            chunk.commit_all();
            self.meta.read_frames.fetch_add(frames as u64, Ordering::Relaxed);
            let occ = self.inner.slots() / ch;
            self.meta.update_watermarks(occ);
            frames
        } else {
            0
        }
    }

    /// Discard all currently buffered frames without allocating (used on seek/cancel).
    pub fn discard_all(&mut self) {
        let avail = self.inner.slots();
        if avail > 0
            && let Ok(chunk) = self.inner.read_chunk(avail)
        {
            chunk.commit_all();
        }
        self.meta.occupancy_frames.store(0, Ordering::Relaxed);
    }
}

impl Drop for PcmConsumer {
    fn drop(&mut self) {
        self.meta.consumer_closed.store(true, Ordering::Release);
    }
}
