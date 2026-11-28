//! Phase 1 real-time audio infrastructure: non-blocking background decoding,
//! bounded lock-free SPSC PCM ring buffers, independent decks, shared output-frame
//! clock, sample-accurate dual-deck mixing, and deterministic transition control.
//!
//! Disabled by default. Enable experimental development mode with `YTM_AUTOMIX_DEV=1`
//! (or `YTM_AUTOMIX_DEV=<overlap_secs>`, e.g. `5`, plus optional `YTM_AUTOMIX_ENVELOPE=equal-power|linear|smooth`,
//! `YTM_AUTOMIX_DIAG=1`). When disabled, zero workers, ring buffers, or background tasks are created.

// Phase 1 exposes a clean public infrastructure API tested in `automix::tests` and consumed
// incrementally by Phases 2-8; allow unused items inside this binary crate without relaxing clippy lints.
#![allow(dead_code)]

use std::sync::OnceLock;
use std::time::Duration;

pub mod analysis;
pub mod buffer;
pub mod clock;
pub mod controller;
pub mod deck;
pub mod decoder;
pub mod diagnostics;
pub mod mixer;
pub mod planner;
pub mod preview;
pub mod scheduler;
pub mod transition;

#[cfg(test)]
mod phase6_2_tests;
#[cfg(test)]
mod phase6_3_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod validation_tests;

/// Logical deck slot inside the dual-deck engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DeckId {
    A,
    B,
}

impl DeckId {
    #[inline]
    pub const fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }

    #[inline]
    pub const fn as_index(self) -> usize {
        match self {
            Self::A => 0,
            Self::B => 1,
        }
    }
}

/// PCM stream format (interleaved f32 frames).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: u16,
}

impl AudioFormat {
    pub const fn new(sample_rate: u32, channels: u16) -> Self {
        Self { sample_rate: if sample_rate == 0 { 48_000 } else { sample_rate }, channels: if channels == 0 { 2 } else { channels } }
    }

    #[inline]
    pub const fn frames_for_duration(self, d: Duration) -> u64 {
        (d.as_nanos() * self.sample_rate as u128 / 1_000_000_000) as u64
    }

    #[inline]
    pub const fn duration_for_frames(self, frames: u64) -> Duration {
        let rate = self.sample_rate as u128;
        let nanos = (frames as u128 * 1_000_000_000) / rate;
        Duration::from_nanos(nanos as u64)
    }

    #[inline]
    pub const fn ms_for_frames(self, frames: u64) -> u64 {
        ((frames as u128 * 1000) / self.sample_rate as u128) as u64
    }
}

/// Development-only transition gain envelopes for Phase 1 dual-deck testing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EnvelopeKind {
    Linear,
    #[default]
    EqualPower,
    SmoothFadeIn,
    SmoothFadeOut,
}

impl EnvelopeKind {
    /// Evaluate `(gain_outgoing, gain_incoming)` at normalized progress `p` in `[0.0, 1.0]`.
    #[inline]
    pub fn gains(self, p: f32) -> (f32, f32) {
        let p = p.clamp(0.0, 1.0);
        match self {
            Self::Linear => (1.0 - p, p),
            Self::EqualPower => {
                let angle = p * std::f32::consts::FRAC_PI_2;
                (angle.cos(), angle.sin())
            }
            // Smoothstep S-curve for incoming deck; outgoing holds then exits smoothly.
            Self::SmoothFadeIn => {
                let s = p * p * (3.0 - 2.0 * p);
                ((1.0 - s).max(0.0), s)
            }
            // Cosine smooth fade-out for outgoing deck; incoming enters gently.
            Self::SmoothFadeOut => {
                let c = 0.5 * (1.0 + (p * std::f32::consts::PI).cos());
                (c, 1.0 - c)
            }
        }
    }

    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "linear" => Self::Linear,
            "smooth-in" | "smooth_in" | "smooth" => Self::SmoothFadeIn,
            "smooth-out" | "smooth_out" => Self::SmoothFadeOut,
            _ => Self::EqualPower,
        }
    }
}

/// Sample-accurate transition schedule anchored to the shared output-frame clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransitionSchedule {
    pub out_generation: u64,
    pub in_generation: u64,
    pub start_frame: u64,
    pub commit_frame: u64,
    pub end_frame: u64,
    pub envelope: EnvelopeKind,
}

impl TransitionSchedule {
    /// Build a schedule whose ownership commit occurs at the overlap midpoint.
    pub fn new(out_generation: u64, in_generation: u64, start_frame: u64, duration_frames: u64, envelope: EnvelopeKind) -> Self {
        let end_frame = start_frame.saturating_add(duration_frames);
        let commit_frame = start_frame.saturating_add(duration_frames / 2);
        Self { out_generation, in_generation, start_frame, commit_frame, end_frame, envelope }
    }

    #[inline]
    pub const fn duration_frames(&self) -> u64 {
        self.end_frame.saturating_sub(self.start_frame)
    }

    #[inline]
    pub fn progress_at(&self, frame: u64) -> f32 {
        let len = self.duration_frames();
        if len == 0 || frame >= self.end_frame {
            1.0
        } else if frame <= self.start_frame {
            0.0
        } else {
            ((frame - self.start_frame) as f64 / len as f64) as f32
        }
    }
}

/// Reason a scheduled or active transition was cancelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelReason {
    DeckBNotReady,
    DeckBUnderrun,
    DeckBError,
    QueueMutated,
    Seek,
    Skip,
    Stop,
    Disabled,
    DeviceLost,
    StaleGeneration,
}

/// Lifecycle notifications emitted from the dual-deck engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransitionEvent {
    Started { out_generation: u64, in_generation: u64, frame: u64 },
    Committed { out_generation: u64, in_generation: u64, frame: u64 },
    Completed { out_generation: u64, in_generation: u64, frame: u64 },
    Cancelled { out_generation: u64, in_generation: u64, reason: CancelReason, frame: u64 },
}

/// Experimental Phase 1 configuration read once from `YTM_AUTOMIX_*` environment variables.
/// Default is `None` (completely disabled, zero overhead on upstream path).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DevConfig {
    /// Development fixed overlap duration in milliseconds (default 4000 ms when `YTM_AUTOMIX_DEV=1`).
    pub overlap_ms: u32,
    /// Per-deck bounded SPSC PCM buffer capacity in milliseconds (default 3500 ms).
    pub buffer_ms: u32,
    /// Target compressed-audio prefetch window in seconds (default 40 s; 30-45 s analysis budget).
    pub prefetch_window_secs: u32,
    /// Lead time before transition start to begin staging Deck B (default 12 s).
    pub stage_lead_secs: u32,
    /// Development envelope shape.
    pub envelope: EnvelopeKind,
    /// Emit periodic off-callback diagnostics logs (`YTM_AUTOMIX_DIAG=1`).
    pub log_diagnostics: bool,
    /// Force fixed non-intelligent crossfade (Mode B: `YTM_AUTOMIX_MODE=fixed` or `YTM_AUTOMIX_FORCE_DEFAULT=1`).
    pub force_fixed: bool,
}

impl Default for DevConfig {
    fn default() -> Self {
        Self {
            overlap_ms: 4_000,
            buffer_ms: 3_500,
            prefetch_window_secs: 40,
            stage_lead_secs: 12,
            envelope: EnvelopeKind::EqualPower,
            log_diagnostics: false,
            force_fixed: false,
        }
    }
}

impl DevConfig {
    /// Reads `YTM_AUTOMIX_DEV` once per process. Returns `None` when disabled (default).
    pub fn from_env() -> Option<Self> {
        static CACHED: OnceLock<Option<DevConfig>> = OnceLock::new();
        *CACHED.get_or_init(|| {
            let raw = std::env::var("YTM_AUTOMIX_DEV").ok()?;
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed == "0" || trimmed.eq_ignore_ascii_case("false") || trimmed.eq_ignore_ascii_case("off") {
                return None;
            }
            let mut cfg = Self::default();
            let mode = std::env::var("YTM_AUTOMIX_MODE").unwrap_or_default().trim().to_lowercase();
            let force_fixed = mode == "fixed"
                || mode == "default"
                || std::env::var("YTM_AUTOMIX_FORCE_DEFAULT").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            cfg.force_fixed = force_fixed;
            if force_fixed {
                // Mode B baseline: default 5000ms fixed crossfade unless explicitly overridden
                cfg.overlap_ms = 5_000;
            }

            if let Ok(secs) = trimmed.parse::<f32>()
                && secs > 0.0
                && trimmed != "1"
            {
                cfg.overlap_ms = (secs.clamp(0.25, 16.0) * 1000.0).round() as u32;
            } else if let Ok(ms) = std::env::var("YTM_AUTOMIX_OVERLAP_MS").unwrap_or_default().parse::<u32>() {
                cfg.overlap_ms = ms.clamp(250, 16_000);
            }
            if let Ok(buf_ms) = std::env::var("YTM_AUTOMIX_BUFFER_MS").unwrap_or_default().parse::<u32>() {
                cfg.buffer_ms = buf_ms.clamp(500, 8_000);
            }
            if let Ok(win) = std::env::var("YTM_AUTOMIX_PREFETCH_SECS").unwrap_or_default().parse::<u32>() {
                cfg.prefetch_window_secs = win.clamp(15, 60);
            }
            if let Ok(env_kind) = std::env::var("YTM_AUTOMIX_ENVELOPE") {
                cfg.envelope = EnvelopeKind::parse(&env_kind);
            }
            cfg.log_diagnostics = std::env::var("YTM_AUTOMIX_DIAG").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
            Some(cfg)
        })
    }

    #[inline]
    pub fn is_enabled() -> bool {
        Self::from_env().is_some()
    }

    /// How far before track end to request Deck B staging (`overlap + stage_lead`).
    pub fn stage_before(&self) -> Duration {
        Duration::from_millis(self.overlap_ms as u64) + Duration::from_secs(self.stage_lead_secs as u64)
    }
}
