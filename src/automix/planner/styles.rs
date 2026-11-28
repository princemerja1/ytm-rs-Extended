//! Transition style taxonomy and execution capability requirements.
//!
//! Categorizes transitions into currently executable styles (supported by Phase 1-5
//! dual-deck mixing, gain envelopes, and timing controls) and advisory future styles
//! (requiring Phase 7 pitch-preserving tempo stretch or Phase 8 dynamic EQ/FX).

/// Execution capabilities required by a transition style or plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct ExecutionCapabilities {
    /// Basic dual-deck gain crossfades and linear/equal-power envelopes (Phase 1).
    pub gain_crossfade: bool,
    /// Sample-accurate beat and downbeat clock alignment (Phase 1-3).
    pub beat_alignment: bool,
    /// Phrase-boundary and structural section alignment (Phase 4).
    pub phrase_alignment: bool,
    /// Dynamic vocal ducking or pocket carving (Phase 9).
    pub vocal_carving: bool,
    /// Pitch-preserving tempo time-stretching (Phase 7).
    pub tempo_stretch: bool,
    /// 3-band dynamic EQ and bass frequency swapping (Phase 8).
    pub bass_swap: bool,
    /// Resonant low-pass or high-pass filter sweeps (Phase 8).
    pub filter_sweep: bool,
    /// Tempo-synchronized delay and echo tails (Phase 8).
    pub echo_exit: bool,
}

impl ExecutionCapabilities {
    /// Capabilities currently supported and verified in Phase 1-5.
    pub const fn phase1_5_baseline() -> Self {
        Self {
            gain_crossfade: true,
            beat_alignment: true,
            phrase_alignment: true,
            vocal_carving: false,
            tempo_stretch: false,
            bass_swap: false,
            filter_sweep: false,
            echo_exit: false,
        }
    }

    /// Whether this capability set is fully satisfied by the provided available capabilities.
    pub const fn is_subset_of(&self, available: &ExecutionCapabilities) -> bool {
        (!self.gain_crossfade || available.gain_crossfade)
            && (!self.beat_alignment || available.beat_alignment)
            && (!self.phrase_alignment || available.phrase_alignment)
            && (!self.vocal_carving || available.vocal_carving)
            && (!self.tempo_stretch || available.tempo_stretch)
            && (!self.bass_swap || available.bass_swap)
            && (!self.filter_sweep || available.filter_sweep)
            && (!self.echo_exit || available.echo_exit)
    }
}

/// Taxonomy of DJ transition styles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum TransitionStyle {
    /// Instantaneous track handoff at boundary with an anti-click micro-ramp (<= 10ms), not a crossfade.
    #[default]
    GaplessHandoff,
    /// Short smooth equal-power crossfade (1.0 - 3.0s).
    ShortSmoothFade,
    /// Crossfade timed to an energy decline or structural drop (2.0 - 6.0s).
    EnergyAlignedFade,
    /// Beat-aligned overlapping blend at native playback speed (4.0 - 12.0s).
    BeatAlignedBlend,
    /// Downbeat-aligned (bar-boundary) musical blend (8.0 - 16.0s).
    DownbeatAlignedBlend,
    /// Multi-bar phrase-aligned structural blend (12.0 - 24.0s).
    PhraseAlignedBlend,
    /// Transition timed to bridge outgoing vocal exit into incoming intro before first vocal.
    VocalAwareHandoff,
    /// Blending an incoming instrumental intro over an outgoing instrumental bed.
    InstrumentalBedBlend,
    /// ADVISORY (Phase 8): Smooth low-frequency bass swap at measure boundary.
    BassSwapTransition,
    /// ADVISORY (Phase 8): High-pass / low-pass resonant filter sweep.
    FilterAssistedTransition,
    /// ADVISORY (Phase 8): Tempo-synced echo out on outgoing track.
    EchoAssistedExit,
    /// ADVISORY (Phase 7): Pitch-preserving tempo-synchronized beat match.
    TempoSynchronizedTransition,
}

impl TransitionStyle {
    /// String identifier for logging and diagnostics.
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::GaplessHandoff => "GaplessHandoff",
            Self::ShortSmoothFade => "ShortSmoothFade",
            Self::EnergyAlignedFade => "EnergyAlignedFade",
            Self::BeatAlignedBlend => "BeatAlignedBlend",
            Self::DownbeatAlignedBlend => "DownbeatAlignedBlend",
            Self::PhraseAlignedBlend => "PhraseAlignedBlend",
            Self::VocalAwareHandoff => "VocalAwareHandoff",
            Self::InstrumentalBedBlend => "InstrumentalBedBlend",
            Self::BassSwapTransition => "BassSwapTransition (Advisory)",
            Self::FilterAssistedTransition => "FilterAssistedTransition (Advisory)",
            Self::EchoAssistedExit => "EchoAssistedExit (Advisory)",
            Self::TempoSynchronizedTransition => "TempoSynchronizedTransition (Advisory)",
        }
    }

    /// Whether this style can be safely armed on the current Phase 1-5 execution engine.
    #[inline]
    pub const fn is_currently_executable(&self) -> bool {
        match self {
            Self::GaplessHandoff
            | Self::ShortSmoothFade
            | Self::EnergyAlignedFade
            | Self::BeatAlignedBlend
            | Self::DownbeatAlignedBlend
            | Self::PhraseAlignedBlend
            | Self::VocalAwareHandoff
            | Self::InstrumentalBedBlend => true,
            Self::BassSwapTransition
            | Self::FilterAssistedTransition
            | Self::EchoAssistedExit
            | Self::TempoSynchronizedTransition => false,
        }
    }

    /// Execution capabilities required by this style.
    pub const fn required_capabilities(&self) -> ExecutionCapabilities {
        match self {
            Self::GaplessHandoff => ExecutionCapabilities {
                gain_crossfade: true,
                beat_alignment: false,
                phrase_alignment: false,
                vocal_carving: false,
                tempo_stretch: false,
                bass_swap: false,
                filter_sweep: false,
                echo_exit: false,
            },
            Self::ShortSmoothFade | Self::EnergyAlignedFade => ExecutionCapabilities {
                gain_crossfade: true,
                beat_alignment: false,
                phrase_alignment: false,
                vocal_carving: false,
                tempo_stretch: false,
                bass_swap: false,
                filter_sweep: false,
                echo_exit: false,
            },
            Self::BeatAlignedBlend => ExecutionCapabilities {
                gain_crossfade: true,
                beat_alignment: true,
                phrase_alignment: false,
                vocal_carving: false,
                tempo_stretch: false,
                bass_swap: false,
                filter_sweep: false,
                echo_exit: false,
            },
            Self::DownbeatAlignedBlend => ExecutionCapabilities {
                gain_crossfade: true,
                beat_alignment: true,
                phrase_alignment: false,
                vocal_carving: false,
                tempo_stretch: false,
                bass_swap: false,
                filter_sweep: false,
                echo_exit: false,
            },
            Self::PhraseAlignedBlend | Self::VocalAwareHandoff | Self::InstrumentalBedBlend => {
                ExecutionCapabilities {
                    gain_crossfade: true,
                    beat_alignment: true,
                    phrase_alignment: true,
                    vocal_carving: false,
                    tempo_stretch: false,
                    bass_swap: false,
                    filter_sweep: false,
                    echo_exit: false,
                }
            }
            Self::BassSwapTransition => ExecutionCapabilities {
                gain_crossfade: true,
                beat_alignment: true,
                phrase_alignment: true,
                vocal_carving: false,
                tempo_stretch: false,
                bass_swap: true,
                filter_sweep: false,
                echo_exit: false,
            },
            Self::FilterAssistedTransition => ExecutionCapabilities {
                gain_crossfade: true,
                beat_alignment: false,
                phrase_alignment: true,
                vocal_carving: false,
                tempo_stretch: false,
                bass_swap: false,
                filter_sweep: true,
                echo_exit: false,
            },
            Self::EchoAssistedExit => ExecutionCapabilities {
                gain_crossfade: true,
                beat_alignment: true,
                phrase_alignment: true,
                vocal_carving: false,
                tempo_stretch: false,
                bass_swap: false,
                filter_sweep: false,
                echo_exit: true,
            },
            Self::TempoSynchronizedTransition => ExecutionCapabilities {
                gain_crossfade: true,
                beat_alignment: true,
                phrase_alignment: true,
                vocal_carving: false,
                tempo_stretch: true,
                bass_swap: false,
                filter_sweep: false,
                echo_exit: false,
            },
        }
    }
}
