//! Deterministic transition state machine for Phase 1 dual-deck playback.
//!
//! Enforces legal state transitions, monotonic generation validation, duplicate-commit
//! prevention, deck rotation, and deterministic recovery on failure or cancellation.

use super::diagnostics::DiagState;
use super::{CancelReason, TransitionSchedule};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransitionState {
    Disabled,
    Idle,
    SingleDeck,
    PreparingNext,
    Ready,
    Armed,
    Transitioning,
    Committed,
    Cancelling,
    Fallback,
}

impl TransitionState {
    pub const fn to_diag(self) -> DiagState {
        match self {
            Self::Disabled => DiagState::Disabled,
            Self::Idle => DiagState::Idle,
            Self::SingleDeck => DiagState::SingleDeck,
            Self::PreparingNext => DiagState::PreparingNext,
            Self::Ready => DiagState::Ready,
            Self::Armed => DiagState::Armed,
            Self::Transitioning => DiagState::Transitioning,
            Self::Committed => DiagState::Committed,
            Self::Cancelling => DiagState::Cancelling,
            Self::Fallback => DiagState::Fallback,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateEvent {
    EnableDevMode,
    DisableDevMode,
    Play { generation: u64 },
    Pause,
    Resume,
    Seek { generation: u64 },
    SkipNext,
    SkipPrev,
    QueueMutated,
    BeginPrepareNext { after_gen: u64, next_gen: u64 },
    NextReady { after_gen: u64, next_gen: u64 },
    NextFailed { after_gen: u64, next_gen: u64 },
    ArmTransition(TransitionSchedule),
    TransitionStarted { out_gen: u64, in_gen: u64 },
    TransitionCommitted { out_gen: u64, in_gen: u64 },
    TransitionCompleted { out_gen: u64, in_gen: u64 },
    TransitionCancelled { out_gen: u64, in_gen: u64, reason: CancelReason },
    EndOfStream { generation: u64 },
    DeviceLost,
    DestinationChanged,
    SpeedChanged { speed_milli: u32 },
    Shutdown,
}

/// Outcome returned by `TransitionStateMachine::apply`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepOutcome {
    /// Legal state transition applied.
    Accepted { from: TransitionState, to: TransitionState },
    /// Event was valid in this state as a no-op (e.g., Pause while already paused).
    NoOp(TransitionState),
    /// Event referred to an obsolete or non-matching generation (rejected).
    StaleRejected,
    /// Duplicate commit for an already-committed generation (rejected).
    DuplicateCommitRejected,
    /// Event is not legal in the current state (ignored safely).
    IllegalIgnored(TransitionState),
}

/// Deterministic control-plane state machine for dual-deck lifecycle.
#[derive(Clone, Debug)]
pub struct TransitionStateMachine {
    state: TransitionState,
    primary_gen: u64,
    secondary_gen: u64,
    last_committed_gen: u64,
    paused: bool,
    schedule: Option<TransitionSchedule>,
    stale_rejected: u64,
    cancellations: u64,
}

impl TransitionStateMachine {
    pub fn new(enabled: bool) -> Self {
        Self {
            state: if enabled { TransitionState::Idle } else { TransitionState::Disabled },
            primary_gen: 0,
            secondary_gen: 0,
            last_committed_gen: 0,
            paused: false,
            schedule: None,
            stale_rejected: 0,
            cancellations: 0,
        }
    }

    #[inline]
    pub const fn state(&self) -> TransitionState {
        self.state
    }

    #[inline]
    pub const fn primary_gen(&self) -> u64 {
        self.primary_gen
    }

    #[inline]
    pub const fn secondary_gen(&self) -> u64 {
        self.secondary_gen
    }

    #[inline]
    pub const fn last_committed_gen(&self) -> u64 {
        self.last_committed_gen
    }

    #[inline]
    pub const fn is_paused(&self) -> bool {
        self.paused
    }

    #[inline]
    pub const fn schedule(&self) -> Option<TransitionSchedule> {
        self.schedule
    }

    #[inline]
    pub const fn stale_rejected(&self) -> u64 {
        self.stale_rejected
    }

    #[inline]
    pub const fn cancellations(&self) -> u64 {
        self.cancellations
    }

    fn move_to(&mut self, to: TransitionState) -> StepOutcome {
        let from = self.state;
        self.state = to;
        StepOutcome::Accepted { from, to }
    }

    fn cancel_secondary(&mut self, fallback: bool) -> StepOutcome {
        self.secondary_gen = 0;
        self.schedule = None;
        self.cancellations += 1;
        let next = if self.primary_gen == 0 {
            TransitionState::Idle
        } else if fallback {
            TransitionState::Fallback
        } else {
            TransitionState::SingleDeck
        };
        self.move_to(next)
    }

    pub fn apply(&mut self, ev: StateEvent) -> StepOutcome {
        use StateEvent::*;
        use TransitionState::*;

        match ev {
            Shutdown => {
                self.primary_gen = 0;
                self.secondary_gen = 0;
                self.schedule = None;
                self.paused = false;
                return self.move_to(Disabled);
            }
            DisableDevMode => {
                self.primary_gen = 0;
                self.secondary_gen = 0;
                self.schedule = None;
                self.paused = false;
                return self.move_to(Disabled);
            }
            EnableDevMode => {
                if self.state == Disabled {
                    return self.move_to(Idle);
                }
                return StepOutcome::NoOp(self.state);
            }
            _ if self.state == Disabled => return StepOutcome::IllegalIgnored(Disabled),
            _ => {}
        }

        match ev {
            Play { generation } => {
                if generation == 0 {
                    self.stale_rejected += 1;
                    return StepOutcome::StaleRejected;
                }
                if self.secondary_gen != 0 || self.schedule.is_some() {
                    self.cancellations += 1;
                }
                self.primary_gen = generation;
                self.secondary_gen = 0;
                self.schedule = None;
                self.paused = false;
                self.move_to(SingleDeck)
            }
            Pause => {
                if self.paused {
                    StepOutcome::NoOp(self.state)
                } else {
                    self.paused = true;
                    StepOutcome::Accepted { from: self.state, to: self.state }
                }
            }
            Resume => {
                if !self.paused {
                    StepOutcome::NoOp(self.state)
                } else {
                    self.paused = false;
                    StepOutcome::Accepted { from: self.state, to: self.state }
                }
            }
            Seek { generation } => {
                if generation != self.primary_gen || self.primary_gen == 0 {
                    self.stale_rejected += 1;
                    return StepOutcome::StaleRejected;
                }
                if matches!(self.state, PreparingNext | Ready | Armed | Transitioning | Committed) {
                    self.secondary_gen = 0;
                    self.schedule = None;
                    self.cancellations += 1;
                    self.move_to(SingleDeck)
                } else {
                    StepOutcome::NoOp(self.state)
                }
            }
            SkipNext | SkipPrev => {
                if self.state == Idle {
                    return StepOutcome::NoOp(Idle);
                }
                self.secondary_gen = 0;
                self.schedule = None;
                self.cancellations += 1;
                self.move_to(Cancelling)
            }
            QueueMutated => {
                if matches!(self.state, PreparingNext | Ready | Armed | Transitioning) {
                    self.cancel_secondary(false)
                } else {
                    StepOutcome::NoOp(self.state)
                }
            }
            BeginPrepareNext { after_gen, next_gen } => {
                if after_gen != self.primary_gen || next_gen == 0 || next_gen == after_gen {
                    self.stale_rejected += 1;
                    return StepOutcome::StaleRejected;
                }
                if !matches!(self.state, SingleDeck | Fallback) {
                    return StepOutcome::IllegalIgnored(self.state);
                }
                self.secondary_gen = next_gen;
                self.schedule = None;
                self.move_to(PreparingNext)
            }
            NextReady { after_gen, next_gen } => {
                if after_gen != self.primary_gen || next_gen != self.secondary_gen || next_gen == 0 {
                    self.stale_rejected += 1;
                    return StepOutcome::StaleRejected;
                }
                if self.state != PreparingNext {
                    return StepOutcome::IllegalIgnored(self.state);
                }
                self.move_to(Ready)
            }
            NextFailed { after_gen, next_gen } => {
                if after_gen != self.primary_gen || (self.secondary_gen != 0 && next_gen != self.secondary_gen) {
                    self.stale_rejected += 1;
                    return StepOutcome::StaleRejected;
                }
                if matches!(self.state, PreparingNext | Ready | Armed) {
                    self.cancel_secondary(true)
                } else {
                    StepOutcome::IllegalIgnored(self.state)
                }
            }
            ArmTransition(sched) => {
                if sched.out_generation != self.primary_gen || sched.in_generation != self.secondary_gen || self.secondary_gen == 0 {
                    self.stale_rejected += 1;
                    return StepOutcome::StaleRejected;
                }
                if !matches!(self.state, Ready | Armed) {
                    return StepOutcome::IllegalIgnored(self.state);
                }
                self.schedule = Some(sched);
                self.move_to(Armed)
            }
            TransitionStarted { out_gen, in_gen } => {
                if out_gen != self.primary_gen || in_gen != self.secondary_gen || self.secondary_gen == 0 {
                    self.stale_rejected += 1;
                    return StepOutcome::StaleRejected;
                }
                if self.state != Armed {
                    return StepOutcome::IllegalIgnored(self.state);
                }
                self.move_to(Transitioning)
            }
            TransitionCommitted { out_gen, in_gen } => {
                if in_gen != 0 && in_gen == self.last_committed_gen {
                    self.stale_rejected += 1;
                    return StepOutcome::DuplicateCommitRejected;
                }
                if out_gen != self.primary_gen || in_gen != self.secondary_gen || self.secondary_gen == 0 {
                    self.stale_rejected += 1;
                    return StepOutcome::StaleRejected;
                }
                if !matches!(self.state, Armed | Transitioning) {
                    return StepOutcome::IllegalIgnored(self.state);
                }
                self.last_committed_gen = in_gen;
                self.move_to(Committed)
            }
            TransitionCompleted { out_gen, in_gen } => {
                if out_gen != self.primary_gen || in_gen != self.secondary_gen || self.secondary_gen == 0 {
                    self.stale_rejected += 1;
                    return StepOutcome::StaleRejected;
                }
                if !matches!(self.state, Transitioning | Committed) {
                    return StepOutcome::IllegalIgnored(self.state);
                }
                // Rotate secondary -> primary; secondary becomes empty and reusable.
                self.primary_gen = in_gen;
                self.secondary_gen = 0;
                self.schedule = None;
                self.move_to(SingleDeck)
            }
            TransitionCancelled { out_gen, in_gen, reason } => {
                if out_gen != self.primary_gen || (in_gen != 0 && self.secondary_gen != 0 && in_gen != self.secondary_gen) {
                    self.stale_rejected += 1;
                    return StepOutcome::StaleRejected;
                }
                if matches!(self.state, PreparingNext | Ready | Armed | Transitioning | Committed) {
                    let fallback = matches!(reason, CancelReason::DeckBNotReady | CancelReason::DeckBUnderrun | CancelReason::DeckBError);
                    self.cancel_secondary(fallback)
                } else {
                    StepOutcome::NoOp(self.state)
                }
            }
            EndOfStream { generation } => {
                if generation != self.primary_gen {
                    self.stale_rejected += 1;
                    return StepOutcome::StaleRejected;
                }
                if self.state == Committed && self.secondary_gen != 0 {
                    self.primary_gen = self.secondary_gen;
                    self.secondary_gen = 0;
                    self.schedule = None;
                    self.move_to(SingleDeck)
                } else {
                    self.primary_gen = 0;
                    self.secondary_gen = 0;
                    self.schedule = None;
                    self.move_to(Idle)
                }
            }
            DeviceLost => {
                self.paused = true;
                if matches!(self.state, PreparingNext | Ready | Armed) {
                    self.cancel_secondary(false)
                } else {
                    StepOutcome::NoOp(self.state)
                }
            }
            DestinationChanged => {
                // Output mixer persists across device/AirPlay switch; active playback continues.
                StepOutcome::NoOp(self.state)
            }
            SpeedChanged { speed_milli } => {
                // Phase 1 dual-deck path bypasses non-1.0x speed (tempo-sync is Phase 7).
                if speed_milli != 1000 && matches!(self.state, PreparingNext | Ready | Armed | Transitioning) {
                    self.cancel_secondary(true)
                } else {
                    StepOutcome::NoOp(self.state)
                }
            }
            EnableDevMode | DisableDevMode | Shutdown => unreachable!(),
        }
    }
}
