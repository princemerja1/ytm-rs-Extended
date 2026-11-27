//! Independent deck state for Deck A and Deck B.
//!
//! `RtDeck` lives exclusively on the real-time audio callback thread inside `DualDeckMixer`
//! (zero String/Vec allocations during steady-state playback; retired `PcmConsumer`s are
//! returned to the non-RT controller over a bounded channel for off-callback destruction).
//!
//! `DeckControl` lives on the control thread inside `AutoMixController`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::stream::Shared;

use super::analysis::FeatureTimeline;
use super::buffer::{BufferMeta, PcmConsumer};
use super::diagnostics::{DeckDiagAtomics, DiagDeckState};
use super::{AudioFormat, DeckId};

/// Normalization glide time constant (~5 ms, matching upstream `audio.rs::NORM_GLIDE_TAU_MS`).
const NORM_GLIDE_MS: f32 = 5.0;
/// Anti-click underrun fade/recovery ramp duration (~5 ms).
const RECOVERY_RAMP_MS: f32 = 5.0;

/// Extension point for future Phase 7 (per-deck tempo) and Phase 8 (per-deck dynamic EQ).
/// Currently a zero-cost no-op placeholder; no extra CPU or heap memory in Phase 1.
#[derive(Clone, Copy, Debug, Default)]
pub struct PerDeckDspHook {
    /// Reserved for Phase 7 per-deck tempo multiplier (1.0 in Phase 1).
    pub tempo_ratio: f32,
}

impl PerDeckDspHook {
    pub const fn identity() -> Self {
        Self { tempo_ratio: 1.0 }
    }
}

/// Real-time state of a single logical deck owned by `DualDeckMixer`.
pub struct RtDeck {
    pub id: DeckId,
    pub generation: u64,
    pub consumer: Option<PcmConsumer>,
    pub source_format: AudioFormat,
    pub target_format: AudioFormat,
    pub start_source_ms: u64,
    pub duration_ms: u64,
    /// Actual decoded frames consumed from this deck's ring buffer (never advanced on underrun).
    pub consumed_frames: u64,
    /// Normalization gain (current + target with 5 ms exponential glide).
    pub cur_norm: f32,
    pub target_norm: f32,
    norm_alpha: f32,
    /// Independent deck envelope gain (1.0 in single-deck playback; swept during transitions).
    pub deck_gain: f32,
    /// Click-free recovery gain (glides to 0 on underrun and back to 1 when frames return).
    pub recovery_gain: f32,
    recovery_step: f32,
    pub state: DiagDeckState,
    pub eos_signaled: bool,
    pub error_signaled: bool,
    pub underrun_streak_frames: u64,
    pub dsp_hook: PerDeckDspHook,
}

impl RtDeck {
    pub fn empty(id: DeckId, target_format: AudioFormat) -> Self {
        let rate = target_format.sample_rate.max(1) as f32;
        let norm_frames = (rate * NORM_GLIDE_MS / 1000.0).max(1.0);
        let rec_frames = (rate * RECOVERY_RAMP_MS / 1000.0).max(1.0);
        Self {
            id,
            generation: 0,
            consumer: None,
            source_format: target_format,
            target_format,
            start_source_ms: 0,
            duration_ms: 0,
            consumed_frames: 0,
            cur_norm: 1.0,
            target_norm: 1.0,
            norm_alpha: 1.0 - (-1.0 / norm_frames).exp(),
            deck_gain: 1.0,
            recovery_gain: 1.0,
            recovery_step: 1.0 / rec_frames,
            state: DiagDeckState::Empty,
            eos_signaled: false,
            error_signaled: false,
            underrun_streak_frames: 0,
            dsp_hook: PerDeckDspHook::identity(),
        }
    }

    /// Load a newly prepared consumer into this deck, returning any previous consumer for
    /// deferred non-RT destruction.
    #[allow(clippy::too_many_arguments)]
    pub fn load(
        &mut self,
        generation: u64,
        consumer: PcmConsumer,
        source_format: AudioFormat,
        start_source_ms: u64,
        duration_ms: u64,
        norm_gain: f32,
        initial_state: DiagDeckState,
    ) -> Option<PcmConsumer> {
        let prev = self.consumer.replace(consumer);
        self.generation = generation;
        self.source_format = source_format;
        self.start_source_ms = start_source_ms;
        self.duration_ms = duration_ms;
        self.consumed_frames = 0;
        self.cur_norm = norm_gain;
        self.target_norm = norm_gain;
        self.deck_gain = if initial_state == DiagDeckState::Prepared { 0.0 } else { 1.0 };
        self.recovery_gain = 1.0;
        self.state = initial_state;
        self.eos_signaled = false;
        self.error_signaled = false;
        self.underrun_streak_frames = 0;
        self.dsp_hook = PerDeckDspHook::identity();
        prev
    }

    /// Clear this deck, returning its consumer for deferred non-RT destruction.
    pub fn clear(&mut self) -> Option<PcmConsumer> {
        let prev = self.consumer.take();
        self.generation = 0;
        self.start_source_ms = 0;
        self.duration_ms = 0;
        self.consumed_frames = 0;
        self.cur_norm = 1.0;
        self.target_norm = 1.0;
        self.deck_gain = 1.0;
        self.recovery_gain = 1.0;
        self.state = DiagDeckState::Empty;
        self.eos_signaled = false;
        self.error_signaled = false;
        self.underrun_streak_frames = 0;
        prev
    }

    #[inline]
    pub fn is_loaded(&self) -> bool {
        self.consumer.is_some() && self.generation != 0
    }

    #[inline]
    pub fn available_frames(&self) -> usize {
        self.consumer.as_ref().map_or(0, PcmConsumer::available_frames)
    }

    #[inline]
    pub fn is_exhausted(&self) -> bool {
        self.consumer.as_ref().is_none_or(PcmConsumer::is_exhausted)
    }

    #[inline]
    pub fn has_error(&self) -> bool {
        self.consumer.as_ref().is_some_and(|c| c.meta().has_error())
    }

    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.consumer.as_ref().is_some_and(|c| c.meta().is_cancelled())
    }

    /// Current musical source position of this deck in milliseconds (does not advance during underruns).
    #[inline]
    pub fn source_position_ms(&self) -> u64 {
        self.start_source_ms.saturating_add(self.target_format.ms_for_frames(self.consumed_frames))
    }

    /// Advance per-frame normalization glide.
    #[inline]
    pub fn step_norm(&mut self) -> f32 {
        if self.cur_norm != self.target_norm {
            let diff = self.target_norm - self.cur_norm;
            self.cur_norm = if diff.abs() < 1e-5 { self.target_norm } else { self.cur_norm + diff * self.norm_alpha };
        }
        self.cur_norm
    }

    /// Step underrun recovery gain toward `target` (0.0 during underrun, 1.0 when healthy).
    #[inline]
    pub fn step_recovery(&mut self, healthy: bool) -> f32 {
        let target = if healthy { 1.0 } else { 0.0 };
        if self.recovery_gain != target {
            if healthy {
                self.recovery_gain = (self.recovery_gain + self.recovery_step).min(1.0);
            } else {
                self.recovery_gain = (self.recovery_gain - self.recovery_step).max(0.0);
            }
        }
        self.recovery_gain
    }

    /// Publish lock-free diagnostics snapshot for this deck at a block boundary.
    pub fn publish_diag(&self, diag: &DeckDiagAtomics) {
        diag.state.store(self.state as u8, Ordering::Relaxed);
        diag.generation.store(self.generation, Ordering::Relaxed);
        diag.source_pos_ms.store(self.source_position_ms(), Ordering::Relaxed);
        diag.consumed_frames.store(self.consumed_frames, Ordering::Relaxed);
        if let Some(c) = &self.consumer {
            let meta = c.meta();
            diag.update_occupancy(c.available_frames());
            diag.underrun_count.store(meta.underrun_count(), Ordering::Relaxed);
            diag.missing_frames.store(meta.missing_frames(), Ordering::Relaxed);
        } else {
            diag.occupancy_frames.store(0, Ordering::Relaxed);
        }
    }
}

/// Control-plane metadata for a deck owned by `AutoMixController` (never touched by RT thread).
pub struct DeckControl {
    pub id: DeckId,
    pub generation: u64,
    pub track_id: Option<String>,
    pub shared: Option<Arc<Shared>>,
    pub cancel_flag: Option<Arc<AtomicBool>>,
    pub meta: Option<Arc<BufferMeta>>,
    pub duration_ms: u64,
    pub fallback_duration_ms: u64,
    pub seekable: bool,
    pub timeline: Option<Arc<FeatureTimeline>>,
}

impl DeckControl {
    pub fn empty(id: DeckId) -> Self {
        Self {
            id,
            generation: 0,
            track_id: None,
            shared: None,
            cancel_flag: None,
            meta: None,
            duration_ms: 0,
            fallback_duration_ms: 0,
            seekable: false,
            timeline: None,
        }
    }

    pub fn is_eos(&self) -> bool {
        self.meta.as_ref().is_some_and(|m| m.is_eos())
    }

    /// Cooperatively cancel the active decode worker and (optionally) the upstream network stream.
    /// `keep_shared`: true when the other deck holds the same `Arc<Shared>` (e.g., repeat-one).
    pub fn cancel_and_clear(&mut self, keep_shared: Option<&Arc<Shared>>) {
        if let Some(flag) = self.cancel_flag.take() {
            flag.store(true, Ordering::Release);
        }
        if let Some(meta) = self.meta.take() {
            meta.cancel();
        }
        if let Some(shared) = self.shared.take()
            && keep_shared.is_none_or(|other| !Arc::ptr_eq(&shared, other))
        {
            shared.cancel();
        }
        self.generation = 0;
        self.track_id = None;
        self.duration_ms = 0;
        self.fallback_duration_ms = 0;
        self.timeline = None;
        self.seekable = false;
    }
}
