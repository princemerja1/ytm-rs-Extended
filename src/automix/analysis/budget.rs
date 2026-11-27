//! Hardware capabilities, adaptive resource budgets, and playback protection throttling.
//!
//! Provides capability tiers (Category A, B, C), cooperative execution budgets,
//! deadline management, and hysteresis-based audio buffer starvation protection.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Universal hardware capability tier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum HardwareCategory {
    /// Constrained devices (2-4 cores, limited memory: 8-16 MiB budget, 16 kHz analysis).
    CategoryA,
    /// Mainstream laptops and desktops (4-8 cores, 16-32 MiB budget, 22.05 kHz analysis).
    #[default]
    CategoryB,
    /// High-performance workstations (8+ cores, 32-64 MiB budget, 22.05-24 kHz analysis).
    CategoryC,
}

impl HardwareCategory {
    /// Detect hardware tier from host environment or explicit `YTM_AUTOMIX_HW_CATEGORY` override.
    pub fn detect() -> Self {
        if let Ok(val) = std::env::var("YTM_AUTOMIX_HW_CATEGORY") {
            match val.trim().to_ascii_uppercase().as_str() {
                "A" | "CONSTRAINED" | "LOW" => return Self::CategoryA,
                "B" | "MAINSTREAM" | "MID" => return Self::CategoryB,
                "C" | "HIGH" | "WORKSTATION" => return Self::CategoryC,
                _ => {}
            }
        }

        let cores = std::thread::available_parallelism()
            .map(|p| p.get())
            .unwrap_or(4);

        if cores <= 4 {
            Self::CategoryA
        } else if cores <= 8 {
            Self::CategoryB
        } else {
            Self::CategoryC
        }
    }

    /// Analysis sample rate for this hardware tier.
    pub fn analysis_sample_rate(self) -> u32 {
        match self {
            Self::CategoryA => 16_000,
            Self::CategoryB => 22_050,
            Self::CategoryC => 22_050,
        }
    }

    /// STFT hop size for this tier.
    pub fn hop_size(self) -> usize {
        match self {
            Self::CategoryA => 512,
            Self::CategoryB => 512,
            Self::CategoryC => 256,
        }
    }

    /// Recommended prefetch and analysis window duration in seconds.
    pub fn analysis_window_secs(self) -> (f32, f32) {
        match self {
            Self::CategoryA => (15.0, 30.0),
            Self::CategoryB => (30.0, 45.0),
            Self::CategoryC => (45.0, 60.0),
        }
    }

    /// Maximum RAM budget in bytes for feature extraction storage.
    pub fn memory_budget_bytes(self) -> usize {
        match self {
            Self::CategoryA => 16 * 1024 * 1024, // 16 MiB
            Self::CategoryB => 32 * 1024 * 1024, // 32 MiB
            Self::CategoryC => 64 * 1024 * 1024, // 64 MiB
        }
    }

    /// Number of audio samples to process in a single cooperative slice before checking yield/cancel.
    pub fn cooperative_chunk_frames(self) -> usize {
        match self {
            Self::CategoryA => 1024,
            Self::CategoryB => 2048,
            Self::CategoryC => 4096,
        }
    }
}

/// Deadline controller for bounded-time analysis queries.
#[derive(Clone, Copy, Debug)]
pub struct AnalysisDeadline {
    start: Instant,
    max_duration: Duration,
}

impl AnalysisDeadline {
    pub fn with_duration(max_duration: Duration) -> Self {
        Self {
            start: Instant::now(),
            max_duration,
        }
    }

    pub fn unlimited() -> Self {
        Self {
            start: Instant::now(),
            max_duration: Duration::from_secs(3600),
        }
    }

    #[inline]
    pub fn is_expired(&self) -> bool {
        self.start.elapsed() >= self.max_duration
    }

    #[inline]
    pub fn elapsed(&self) -> Duration {
        self.start.elapsed()
    }

    #[inline]
    pub fn remaining(&self) -> Duration {
        self.max_duration.saturating_sub(self.start.elapsed())
    }
}

/// Playback protection monitor using hysteresis on playback buffer fill level.
///
/// Prevents background analysis from competing for CPU cycles when playback buffer drops low.
#[derive(Clone)]
pub struct PlaybackProtectionMonitor {
    /// Atomic buffer occupancy in milliseconds.
    buffer_fill_ms: Arc<AtomicUsize>,
    /// Whether analysis is currently throttled due to low buffer.
    is_throttled: Arc<AtomicBool>,
    /// Low watermark: below this, pause analysis (e.g. 1000 ms).
    low_watermark_ms: usize,
    /// High watermark: above this, resume analysis (e.g. 2000 ms).
    high_watermark_ms: usize,
}

impl Default for PlaybackProtectionMonitor {
    fn default() -> Self {
        Self::new(1000, 2000)
    }
}

impl PlaybackProtectionMonitor {
    pub fn new(low_watermark_ms: usize, high_watermark_ms: usize) -> Self {
        Self {
            buffer_fill_ms: Arc::new(AtomicUsize::new(high_watermark_ms)),
            is_throttled: Arc::new(AtomicBool::new(false)),
            low_watermark_ms,
            high_watermark_ms,
        }
    }

    /// Automatically scale watermarks based on buffer capacity (e.g. for buffers < 2000 ms).
    pub fn for_capacity(capacity_ms: usize) -> Self {
        if capacity_ms < 2000 {
            let low = (capacity_ms / 3).max(150);
            let high = (capacity_ms * 2 / 3).max(low + 100);
            Self::new(low, high)
        } else {
            Self::new(1000, 2000)
        }
    }

    /// Explicitly release throttling (e.g. at end of stream, when deck is stopped/paused, or on unbuffered states).
    pub fn force_unthrottle(&self) {
        self.is_throttled.store(false, Ordering::Release);
    }

    pub fn low_watermark_ms(&self) -> usize {
        self.low_watermark_ms
    }

    pub fn high_watermark_ms(&self) -> usize {
        self.high_watermark_ms
    }

    /// Update current playback buffer level from audio thread.
    pub fn update_buffer_level(&self, fill_ms: usize) {
        self.buffer_fill_ms.store(fill_ms, Ordering::Relaxed);
        let throttled = self.is_throttled.load(Ordering::Relaxed);

        if !throttled && fill_ms < self.low_watermark_ms {
            self.is_throttled.store(true, Ordering::Release);
        } else if throttled && fill_ms >= self.high_watermark_ms {
            self.is_throttled.store(false, Ordering::Release);
        }
    }

    /// Check if background analysis should throttle/yield.
    #[inline]
    pub fn should_throttle(&self) -> bool {
        self.is_throttled.load(Ordering::Acquire)
    }

    pub fn current_fill_ms(&self) -> usize {
        self.buffer_fill_ms.load(Ordering::Relaxed)
    }
}
