//! Lock-free, allocation-free diagnostics for the Phase 1 dual-deck audio engine.
//!
//! Real-time callback threads write only relaxed atomic counters at block boundaries.
//! Snapshot extraction and string formatting occur exclusively off the audio callback.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU8, AtomicU64, AtomicUsize, Ordering};

/// Compact numeric encoding of `TransitionState` for lock-free diagnostics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum DiagState {
    #[default]
    Disabled = 0,
    Idle = 1,
    SingleDeck = 2,
    PreparingNext = 3,
    Ready = 4,
    Armed = 5,
    Transitioning = 6,
    Committed = 7,
    Cancelling = 8,
    Fallback = 9,
}

impl DiagState {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Idle,
            2 => Self::SingleDeck,
            3 => Self::PreparingNext,
            4 => Self::Ready,
            5 => Self::Armed,
            6 => Self::Transitioning,
            7 => Self::Committed,
            8 => Self::Cancelling,
            9 => Self::Fallback,
            _ => Self::Disabled,
        }
    }
}

/// Compact numeric encoding of a deck's playback state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum DiagDeckState {
    #[default]
    Empty = 0,
    Prepared = 1,
    Playing = 2,
    FadingIn = 3,
    FadingOut = 4,
    Eos = 5,
    Error = 6,
    Cancelled = 7,
}

impl DiagDeckState {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Prepared,
            2 => Self::Playing,
            3 => Self::FadingIn,
            4 => Self::FadingOut,
            5 => Self::Eos,
            6 => Self::Error,
            7 => Self::Cancelled,
            _ => Self::Empty,
        }
    }
}

#[derive(Default)]
pub struct DeckDiagAtomics {
    pub state: AtomicU8,
    pub generation: AtomicU64,
    pub source_pos_ms: AtomicU64,
    pub consumed_frames: AtomicU64,
    pub occupancy_frames: AtomicUsize,
    pub high_water_frames: AtomicUsize,
    pub low_water_frames: AtomicUsize,
    pub underrun_count: AtomicU64,
    pub missing_frames: AtomicU64,
    pub decoder_errors: AtomicU64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeckDiagSnapshot {
    pub state: DiagDeckState,
    pub generation: u64,
    pub source_pos_ms: u64,
    pub consumed_frames: u64,
    pub occupancy_frames: usize,
    pub high_water_frames: usize,
    pub low_water_frames: usize,
    pub underrun_count: u64,
    pub missing_frames: u64,
    pub decoder_errors: u64,
}

impl DeckDiagAtomics {
    pub fn new() -> Self {
        let s = Self::default();
        s.low_water_frames.store(usize::MAX, Ordering::Relaxed);
        s
    }

    #[inline]
    pub fn update_occupancy(&self, occ: usize) {
        self.occupancy_frames.store(occ, Ordering::Relaxed);
        self.high_water_frames.fetch_max(occ, Ordering::Relaxed);
        self.low_water_frames.fetch_min(occ, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> DeckDiagSnapshot {
        let low = self.low_water_frames.load(Ordering::Relaxed);
        DeckDiagSnapshot {
            state: DiagDeckState::from_u8(self.state.load(Ordering::Relaxed)),
            generation: self.generation.load(Ordering::Relaxed),
            source_pos_ms: self.source_pos_ms.load(Ordering::Relaxed),
            consumed_frames: self.consumed_frames.load(Ordering::Relaxed),
            occupancy_frames: self.occupancy_frames.load(Ordering::Relaxed),
            high_water_frames: self.high_water_frames.load(Ordering::Relaxed),
            low_water_frames: if low == usize::MAX { 0 } else { low },
            underrun_count: self.underrun_count.load(Ordering::Relaxed),
            missing_frames: self.missing_frames.load(Ordering::Relaxed),
            decoder_errors: self.decoder_errors.load(Ordering::Relaxed),
        }
    }
}

/// Global lock-free diagnostics store shared between RT mixer, decode workers, and control thread.
pub struct AutoMixDiagnostics {
    pub engine_state: AtomicU8,
    pub output_frame: AtomicU64,
    pub decks: [DeckDiagAtomics; 2],
    pub transition_start_frame: AtomicU64,
    pub transition_commit_frame: AtomicU64,
    pub transition_end_frame: AtomicU64,
    pub transitions_started: AtomicU64,
    pub transitions_committed: AtomicU64,
    pub transitions_completed: AtomicU64,
    pub cancellations: AtomicU64,
    pub stale_events_rejected: AtomicU64,
    pub active_workers: AtomicUsize,
    pub workers_shut_down: AtomicBool,
    pub mixer_blocks_processed: AtomicU64,
    pub max_block_process_ns: AtomicU64,
    pub deferred_drop_backlog: AtomicUsize,
    pub deferred_drop_overflows: AtomicU64,
    pub pending_event_backlog: AtomicUsize,
    pub event_overflows: AtomicU64,
    /// Scheduled overlap duration (frames) of the most recently armed transition.
    pub scheduled_overlap_frames: AtomicU64,
    /// Actual executed overlap duration (frames) rendered during the last completed transition.
    pub last_transition_overlap_frames: AtomicU64,
    /// Cumulative frames where both decks supplied PCM and had gain > -60 dB (0.001).
    pub both_decks_pcm_frames: AtomicU64,
    /// Cumulative frames where both decks contributed non-silent post-gain signal (> -60 dBFS / 0.001 peak).
    pub both_decks_audible_frames: AtomicU64,
    /// Per-transition monotonic transition identifier (Phase 6.3).
    pub transition_id: AtomicU64,
    /// Per-transition active/last identifiers and isolated overlap frame counters (Phase 6.3).
    pub last_transition_id: AtomicU64,
    pub last_transition_out_gen: AtomicU64,
    pub last_transition_in_gen: AtomicU64,
    pub cur_transition_out_pcm_frames: AtomicU64,
    pub cur_transition_in_pcm_frames: AtomicU64,
    pub cur_transition_both_pcm_frames: AtomicU64,
    pub cur_transition_pre_gain_nonsilent_frames: AtomicU64,
    pub cur_transition_post_gain_nonsilent_frames: AtomicU64,
    pub last_transition_out_pcm_frames: AtomicU64,
    pub last_transition_in_pcm_frames: AtomicU64,
    pub last_transition_both_pcm_frames: AtomicU64,
    pub last_transition_pre_gain_nonsilent_frames: AtomicU64,
    pub last_transition_post_gain_nonsilent_frames: AtomicU64,
    pub last_actual_out_exit_ms: AtomicU64,
    pub last_actual_in_entry_ms: AtomicU64,
    pub deck_a_gain_milli: AtomicU32,
    pub deck_b_gain_milli: AtomicU32,
    pub deck_a_pre_gain_rms_milli_db: AtomicI32,
    pub deck_b_pre_gain_rms_milli_db: AtomicI32,
    pub deck_a_rms_milli_db: AtomicI32,
    pub deck_b_rms_milli_db: AtomicI32,
    pub mixed_rms_milli_db: AtomicI32,
}

impl Default for AutoMixDiagnostics {
    fn default() -> Self {
        Self::new()
    }
}

impl AutoMixDiagnostics {
    pub fn new() -> Self {
        Self {
            engine_state: AtomicU8::new(DiagState::Disabled as u8),
            output_frame: AtomicU64::new(0),
            decks: [DeckDiagAtomics::new(), DeckDiagAtomics::new()],
            transition_start_frame: AtomicU64::new(0),
            transition_commit_frame: AtomicU64::new(0),
            transition_end_frame: AtomicU64::new(0),
            transitions_started: AtomicU64::new(0),
            transitions_committed: AtomicU64::new(0),
            transitions_completed: AtomicU64::new(0),
            cancellations: AtomicU64::new(0),
            stale_events_rejected: AtomicU64::new(0),
            active_workers: AtomicUsize::new(0),
            workers_shut_down: AtomicBool::new(false),
            mixer_blocks_processed: AtomicU64::new(0),
            max_block_process_ns: AtomicU64::new(0),
            deferred_drop_backlog: AtomicUsize::new(0),
            deferred_drop_overflows: AtomicU64::new(0),
            pending_event_backlog: AtomicUsize::new(0),
            event_overflows: AtomicU64::new(0),
            scheduled_overlap_frames: AtomicU64::new(0),
            last_transition_overlap_frames: AtomicU64::new(0),
            both_decks_pcm_frames: AtomicU64::new(0),
            both_decks_audible_frames: AtomicU64::new(0),
            transition_id: AtomicU64::new(0),
            last_transition_id: AtomicU64::new(0),
            last_transition_out_gen: AtomicU64::new(0),
            last_transition_in_gen: AtomicU64::new(0),
            cur_transition_out_pcm_frames: AtomicU64::new(0),
            cur_transition_in_pcm_frames: AtomicU64::new(0),
            cur_transition_both_pcm_frames: AtomicU64::new(0),
            cur_transition_pre_gain_nonsilent_frames: AtomicU64::new(0),
            cur_transition_post_gain_nonsilent_frames: AtomicU64::new(0),
            last_transition_out_pcm_frames: AtomicU64::new(0),
            last_transition_in_pcm_frames: AtomicU64::new(0),
            last_transition_both_pcm_frames: AtomicU64::new(0),
            last_transition_pre_gain_nonsilent_frames: AtomicU64::new(0),
            last_transition_post_gain_nonsilent_frames: AtomicU64::new(0),
            last_actual_out_exit_ms: AtomicU64::new(0),
            last_actual_in_entry_ms: AtomicU64::new(0),
            deck_a_gain_milli: AtomicU32::new(1000),
            deck_b_gain_milli: AtomicU32::new(0),
            deck_a_pre_gain_rms_milli_db: AtomicI32::new(-96000),
            deck_b_pre_gain_rms_milli_db: AtomicI32::new(-96000),
            deck_a_rms_milli_db: AtomicI32::new(-96000),
            deck_b_rms_milli_db: AtomicI32::new(-96000),
            mixed_rms_milli_db: AtomicI32::new(-96000),
        }
    }

    #[inline]
    pub fn set_state(&self, s: DiagState) {
        self.engine_state.store(s as u8, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> DiagnosticsSnapshot {
        DiagnosticsSnapshot {
            engine_state: DiagState::from_u8(self.engine_state.load(Ordering::Relaxed)),
            output_frame: self.output_frame.load(Ordering::Relaxed),
            deck_a: self.decks[0].snapshot(),
            deck_b: self.decks[1].snapshot(),
            transition_start_frame: self.transition_start_frame.load(Ordering::Relaxed),
            transition_commit_frame: self.transition_commit_frame.load(Ordering::Relaxed),
            transition_end_frame: self.transition_end_frame.load(Ordering::Relaxed),
            transitions_started: self.transitions_started.load(Ordering::Relaxed),
            transitions_committed: self.transitions_committed.load(Ordering::Relaxed),
            transitions_completed: self.transitions_completed.load(Ordering::Relaxed),
            cancellations: self.cancellations.load(Ordering::Relaxed),
            stale_events_rejected: self.stale_events_rejected.load(Ordering::Relaxed),
            active_workers: self.active_workers.load(Ordering::Relaxed),
            workers_shut_down: self.workers_shut_down.load(Ordering::Relaxed),
            mixer_blocks_processed: self.mixer_blocks_processed.load(Ordering::Relaxed),
            max_block_process_ns: self.max_block_process_ns.load(Ordering::Relaxed),
            deferred_drop_backlog: self.deferred_drop_backlog.load(Ordering::Relaxed),
            deferred_drop_overflows: self.deferred_drop_overflows.load(Ordering::Relaxed),
            pending_event_backlog: self.pending_event_backlog.load(Ordering::Relaxed),
            event_overflows: self.event_overflows.load(Ordering::Relaxed),
            scheduled_overlap_frames: self.scheduled_overlap_frames.load(Ordering::Relaxed),
            last_transition_overlap_frames: self.last_transition_overlap_frames.load(Ordering::Relaxed),
            both_decks_pcm_frames: self.both_decks_pcm_frames.load(Ordering::Relaxed),
            both_decks_audible_frames: self.both_decks_audible_frames.load(Ordering::Relaxed),
            transition_id: self.transition_id.load(Ordering::Relaxed),
            last_transition_id: self.last_transition_id.load(Ordering::Relaxed),
            last_transition_out_gen: self.last_transition_out_gen.load(Ordering::Relaxed),
            last_transition_in_gen: self.last_transition_in_gen.load(Ordering::Relaxed),
            cur_transition_both_pcm_frames: self.cur_transition_both_pcm_frames.load(Ordering::Relaxed),
            cur_transition_pre_gain_nonsilent_frames: self.cur_transition_pre_gain_nonsilent_frames.load(Ordering::Relaxed),
            cur_transition_post_gain_nonsilent_frames: self.cur_transition_post_gain_nonsilent_frames.load(Ordering::Relaxed),
            last_transition_out_pcm_frames: self.last_transition_out_pcm_frames.load(Ordering::Relaxed),
            last_transition_in_pcm_frames: self.last_transition_in_pcm_frames.load(Ordering::Relaxed),
            last_transition_both_pcm_frames: self.last_transition_both_pcm_frames.load(Ordering::Relaxed),
            last_transition_pre_gain_nonsilent_frames: self.last_transition_pre_gain_nonsilent_frames.load(Ordering::Relaxed),
            last_transition_post_gain_nonsilent_frames: self.last_transition_post_gain_nonsilent_frames.load(Ordering::Relaxed),
            last_actual_out_exit_ms: self.last_actual_out_exit_ms.load(Ordering::Relaxed),
            last_actual_in_entry_ms: self.last_actual_in_entry_ms.load(Ordering::Relaxed),
            deck_a_gain: self.deck_a_gain_milli.load(Ordering::Relaxed) as f32 / 1000.0,
            deck_b_gain: self.deck_b_gain_milli.load(Ordering::Relaxed) as f32 / 1000.0,
            deck_a_pre_gain_rms_db: self.deck_a_pre_gain_rms_milli_db.load(Ordering::Relaxed) as f32 / 1000.0,
            deck_b_pre_gain_rms_db: self.deck_b_pre_gain_rms_milli_db.load(Ordering::Relaxed) as f32 / 1000.0,
            deck_a_rms_db: self.deck_a_rms_milli_db.load(Ordering::Relaxed) as f32 / 1000.0,
            deck_b_rms_db: self.deck_b_rms_milli_db.load(Ordering::Relaxed) as f32 / 1000.0,
            mixed_rms_db: self.mixed_rms_milli_db.load(Ordering::Relaxed) as f32 / 1000.0,
        }
    }
}

/// Complete human-readable snapshot produced strictly off the real-time audio callback.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiagnosticsSnapshot {
    pub engine_state: DiagState,
    pub output_frame: u64,
    pub deck_a: DeckDiagSnapshot,
    pub deck_b: DeckDiagSnapshot,
    pub transition_start_frame: u64,
    pub transition_commit_frame: u64,
    pub transition_end_frame: u64,
    pub transitions_started: u64,
    pub transitions_committed: u64,
    pub transitions_completed: u64,
    pub cancellations: u64,
    pub stale_events_rejected: u64,
    pub active_workers: usize,
    pub workers_shut_down: bool,
    pub mixer_blocks_processed: u64,
    pub max_block_process_ns: u64,
    pub deferred_drop_backlog: usize,
    pub deferred_drop_overflows: u64,
    pub pending_event_backlog: usize,
    pub event_overflows: u64,
    pub scheduled_overlap_frames: u64,
    pub last_transition_overlap_frames: u64,
    pub both_decks_pcm_frames: u64,
    pub both_decks_audible_frames: u64,
    pub transition_id: u64,
    pub last_transition_id: u64,
    pub last_transition_out_gen: u64,
    pub last_transition_in_gen: u64,
    pub cur_transition_both_pcm_frames: u64,
    pub cur_transition_pre_gain_nonsilent_frames: u64,
    pub cur_transition_post_gain_nonsilent_frames: u64,
    pub last_transition_out_pcm_frames: u64,
    pub last_transition_in_pcm_frames: u64,
    pub last_transition_both_pcm_frames: u64,
    pub last_transition_pre_gain_nonsilent_frames: u64,
    pub last_transition_post_gain_nonsilent_frames: u64,
    pub last_actual_out_exit_ms: u64,
    pub last_actual_in_entry_ms: u64,
    pub deck_a_gain: f32,
    pub deck_b_gain: f32,
    pub deck_a_pre_gain_rms_db: f32,
    pub deck_b_pre_gain_rms_db: f32,
    pub deck_a_rms_db: f32,
    pub deck_b_rms_db: f32,
    pub mixed_rms_db: f32,
}

impl DiagnosticsSnapshot {
    pub fn summary_line(&self) -> String {
        format!(
            "automix: state={:?} frame={} A(gen={} {:?} {}ms occ={} ur={} gain={:.2} pre={:.1}dB post={:.1}dB) B(gen={} {:?} {}ms occ={} ur={} gain={:.2} pre={:.1}dB post={:.1}dB) mix={:.1}dB tr(id={} start={} commit={} end={} ok={}/{} sched={} exec={} last_tr[id={} {}->{} pcm={} pre_ns={} post_ns={}] cum[pcm={} nonsilent={}])",
            self.engine_state,
            self.output_frame,
            self.deck_a.generation,
            self.deck_a.state,
            self.deck_a.source_pos_ms,
            self.deck_a.occupancy_frames,
            self.deck_a.underrun_count,
            self.deck_a_gain,
            self.deck_a_pre_gain_rms_db,
            self.deck_a_rms_db,
            self.deck_b.generation,
            self.deck_b.state,
            self.deck_b.source_pos_ms,
            self.deck_b.occupancy_frames,
            self.deck_b.underrun_count,
            self.deck_b_gain,
            self.deck_b_pre_gain_rms_db,
            self.deck_b_rms_db,
            self.mixed_rms_db,
            self.transition_id,
            self.transition_start_frame,
            self.transition_commit_frame,
            self.transition_end_frame,
            self.transitions_completed,
            self.transitions_started,
            self.scheduled_overlap_frames,
            self.last_transition_overlap_frames,
            self.last_transition_id,
            self.last_transition_out_gen,
            self.last_transition_in_gen,
            self.last_transition_both_pcm_frames,
            self.last_transition_pre_gain_nonsilent_frames,
            self.last_transition_post_gain_nonsilent_frames,
            self.both_decks_pcm_frames,
            self.both_decks_audible_frames,
        )
    }
}
