//! Phase 2: Native Musical Feature Extraction & Universal Hardware Compatibility Engine.
//!
//! Submodules:
//! - `preprocess`: Multi-channel PCM downmixing and rational decimation/resampling.
//! - `stft`: Reusable FFT plans, Hann windowing, spectral flux, centroid, and flatness.
//! - `energy`: Multi-band energy, RMS/peak, short-term loudness, and intro/outro boundaries.
//! - `onset`: Onset Detection Function (ODF) and transient characterization.
//! - `tempo`: Autocorrelation and comb filterbank preliminary tempo estimation.
//! - `chroma`: 12-semitone pitch class profile filterbank and harmonic profiles.
//! - `timeline`: Bounded timestamped feature storage (< 1 MiB per analyzed minute).
//! - `budget`: Hardware categories (A, B, C), deadlines, and playback buffer protection.
//! - `worker`: Single background `"automix-analysis"` worker with cooperative chunked execution.

#![allow(dead_code, unused_imports)]

pub mod budget;
pub mod chroma;
pub mod energy;
pub mod harmony;
pub mod onset;
pub mod preprocess;
pub mod rhythm;
pub mod stft;
pub mod structure;
pub mod tempo;
pub mod timeline;
pub mod vocals;
pub mod worker;

#[cfg(test)]
pub mod tests;
#[cfg(test)]
pub mod simulated_tests;

pub use budget::{AnalysisDeadline, HardwareCategory, PlaybackProtectionMonitor};
pub use chroma::{ChromaExtractor, ChromaVector, CHROMA_PITCH_NAMES};
pub use energy::{EnergyBoundaries, EnergyFrame, EnergyTracker};
pub use onset::{OnsetDetector, OnsetDetectorConfig, Transient};
pub use preprocess::AudioPreprocessor;
pub use rhythm::{
    BeatEvent, DownbeatEvent, Meter, MeterKind, PhraseCandidate, PhraseKind, RhythmAnalysis,
    RhythmAnalyzer, RhythmConfidence, TempoMap, TempoSegment,
};
pub use stft::{SpectralFeatures, StftConfig, StftProcessor, WindowKind};
pub use tempo::{BpmCandidate, TempoEstimation, TempoEstimator};
pub use structure::{
    SegmentKind, StructuralBoundary, StructuralBoundaryKind, StructuralSegment, StructureAnalysis,
    StructureAnalyzer,
};
pub use harmony::{
    BassCompatibilityEvaluator, BassPitchEvidence, CamelotCode, ChordCandidate, ChordKind,
    ChordRecognizer, ChordSegment, DissonanceEstimator, EnergyCompatibilityEvaluator,
    EnergyTrajectory, EnergyTrend, FrequencyOccupancyRisk, HarmonicAnalysis, HarmonicAnalyzer,
    HarmonicAvailability, HarmonicConfidence, KeyCandidate, KeyEstimator, LoudnessCompatibility,
    MelodicCompatibilityEvaluator, MelodicPitchEvidence, Mode, ModulationAnalyzer,
    ModulationEvent, MusicalKey, PairwiseCompatibilityEvaluator, PairwiseCompatibilityResult,
    RegionalKeyEstimate, TuningEstimate, TuningEstimator,
};
pub use timeline::{FeatureAvailability, FeatureFrame, FeatureTimeline};
pub use vocals::{
    InstrumentalWindowCandidate, VocalActivityClassifier, VocalActivityFrame, VocalActivityState,
    VocalAnalysis, VocalAnalyzer, VocalConfidence, VocalEntryCandidate, VocalEntryKind,
    VocalExitCandidate, VocalFrameFeatures, VocalPhraseCandidate, VocalPhraseDetector,
};
pub use worker::{AnalysisJob, AnalysisLevel, AnalysisProgress, AnalysisWorker};
