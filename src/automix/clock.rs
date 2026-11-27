//! Shared sample-accurate output-frame clock.
//!
//! Keeps distinct, non-conflated concepts:
//! - `rendered_frames`: monotonic output frames produced by `DualDeckMixer` while running.
//! - per-deck `consumed_frames`: actual decoded audio frames consumed from each deck
//!   (never falsely incremented during buffer underruns or pause).
//! - `source_position_ms`: musical source position of a deck.
//! - `output_latency_ms`: downstream WASAPI/AirPlay buffer delay (kept separate from the
//!   mixer clock so audible position = `source_pos.saturating_sub(output_latency)`).

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use super::AudioFormat;

/// Lock-free read view of the shared clock published at block boundaries by `DualDeckMixer`.
#[derive(Default)]
pub struct SharedClockTelemetry {
    pub rendered_frames: AtomicU64,
    /// Musical source position of whichever deck currently owns playback (`secondary` once
    /// `TransitionCommitted` fires, otherwise `primary`). Ensures incoming audio consumed
    /// before commit is immediately reflected in playback position after commit.
    pub active_source_ms: AtomicU64,
    pub primary_source_ms: AtomicU64,
    pub secondary_source_ms: AtomicU64,
    pub output_latency_ms: AtomicU32,
}

impl SharedClockTelemetry {
    #[inline]
    pub fn rendered_frames(&self) -> u64 {
        self.rendered_frames.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn active_source_ms(&self) -> u64 {
        self.active_source_ms.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn primary_source_ms(&self) -> u64 {
        self.primary_source_ms.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn secondary_source_ms(&self) -> u64 {
        self.secondary_source_ms.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn set_output_latency_ms(&self, ms: u32) {
        self.output_latency_ms.store(ms, Ordering::Relaxed);
    }

    /// Audible playback position accounting separately for downstream device/AirPlay buffering.
    #[inline]
    pub fn audible_position(&self) -> Duration {
        let pos = self.active_source_ms();
        let lat = self.output_latency_ms.load(Ordering::Relaxed) as u64;
        Duration::from_millis(pos.saturating_sub(lat))
    }
}

/// Real-time clock owned exclusively by `DualDeckMixer` on the audio callback thread.
#[derive(Clone, Debug)]
pub struct SharedClock {
    format: AudioFormat,
    rendered_frames: u64,
    paused: bool,
}

impl SharedClock {
    pub const fn new(format: AudioFormat) -> Self {
        Self { format, rendered_frames: 0, paused: false }
    }

    #[inline]
    pub const fn format(&self) -> AudioFormat {
        self.format
    }

    #[inline]
    pub const fn rendered_frames(&self) -> u64 {
        self.rendered_frames
    }

    #[inline]
    pub const fn is_paused(&self) -> bool {
        self.paused
    }

    #[inline]
    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    /// Advance the master output clock by `frames` rendered output frames (no-op when paused).
    #[inline]
    pub fn advance(&mut self, frames: u64) {
        if !self.paused {
            self.rendered_frames = self.rendered_frames.saturating_add(frames);
        }
    }

    /// Reset output clock on explicit device reinitialization (invalidating frame schedules).
    #[inline]
    pub fn reset(&mut self) {
        self.rendered_frames = 0;
    }

    #[inline]
    pub const fn frames_for_duration(&self, d: Duration) -> u64 {
        self.format.frames_for_duration(d)
    }

    #[inline]
    pub const fn ms_for_frames(&self, frames: u64) -> u64 {
        self.format.ms_for_frames(frames)
    }

    /// Compute exact future output frame corresponding to a remaining duration from now.
    #[inline]
    pub const fn frame_after(&self, delta_frames: u64) -> u64 {
        self.rendered_frames.saturating_add(delta_frames)
    }
}
