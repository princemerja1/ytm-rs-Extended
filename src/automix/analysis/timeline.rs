//! Bounded timestamped musical feature timelines.
//!
//! Stores progressive analysis results with strict memory boundaries (< 1 MiB per analyzed minute)
//! and explicit feature availability indicators.

use crate::automix::analysis::chroma::ChromaVector;
use crate::automix::analysis::energy::{EnergyBoundaries, EnergyFrame};
use crate::automix::analysis::harmony::HarmonicAnalysis;
use crate::automix::analysis::onset::Transient;
use crate::automix::analysis::rhythm::RhythmAnalysis;
use crate::automix::analysis::stft::SpectralFeatures;
use crate::automix::analysis::structure::StructureAnalysis;
use crate::automix::analysis::tempo::TempoEstimation;
use crate::automix::analysis::vocals::VocalAnalysis;

/// Explicit availability bitflags for extracted features.
/// Never populate missing features with dummy zeros; check availability explicitly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FeatureAvailability {
    pub energy: bool,
    pub spectral: bool,
    pub boundaries: bool,
    pub onsets: bool,
    pub tempo: bool,
    pub chroma: bool,
    pub rhythm: bool,
    pub vocals: bool,
    pub structure: bool,
    pub harmony: bool,
}

impl FeatureAvailability {
    pub const NONE: Self = Self {
        energy: false,
        spectral: false,
        boundaries: false,
        onsets: false,
        tempo: false,
        chroma: false,
        rhythm: false,
        vocals: false,
        structure: false,
        harmony: false,
    };

    pub const LEVEL_1: Self = Self {
        energy: true,
        spectral: true,
        boundaries: true,
        onsets: false,
        tempo: false,
        chroma: false,
        rhythm: false,
        vocals: false,
        structure: false,
        harmony: false,
    };

    pub const LEVEL_2: Self = Self {
        energy: true,
        spectral: true,
        boundaries: true,
        onsets: true,
        tempo: true,
        chroma: true,
        rhythm: true,
        vocals: true,
        structure: true,
        harmony: true,
    };
}

/// Compact per-frame feature storage (~80 bytes per frame).
/// At 43 frames/sec, 1 minute of audio consumes ~206 KiB, well below the 1024 KiB budget.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct FeatureFrame {
    pub timestamp_secs: f32,
    pub frame_index: u32,
    pub rms: f32,
    pub peak: f32,
    pub loudness_db: f32,
    pub bass_ratio: f32,
    pub spectral_flux: f32,
    pub spectral_centroid: f32,
    pub spectral_flatness: f32,
    pub chroma: ChromaVector,
}

impl FeatureFrame {
    pub fn from_components(
        timestamp_secs: f32,
        frame_index: usize,
        energy: &EnergyFrame,
        spectral: &SpectralFeatures,
        chroma: &ChromaVector,
    ) -> Self {
        Self {
            timestamp_secs,
            frame_index: frame_index as u32,
            rms: energy.rms,
            peak: energy.peak,
            loudness_db: energy.loudness_db,
            bass_ratio: energy.bass_ratio,
            spectral_flux: spectral.spectral_flux,
            spectral_centroid: spectral.spectral_centroid,
            spectral_flatness: spectral.spectral_flatness,
            chroma: *chroma,
        }
    }
}

/// Timestamped feature timeline for an analyzed track or window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FeatureTimeline {
    sample_rate: u32,
    hop_size: usize,
    hop_duration_secs: f32,
    duration_secs: f32,
    /// Absolute source timestamp in seconds corresponding to frame 0 of this timeline.
    source_offset_secs: f32,
    /// Full track source duration in seconds, if known.
    source_duration_secs: Option<f32>,
    frames: Vec<FeatureFrame>,
    transients: Vec<Transient>,
    boundaries: Option<EnergyBoundaries>,
    tempo: Option<TempoEstimation>,
    summary_chroma: Option<ChromaVector>,
    rhythm: Option<RhythmAnalysis>,
    vocals: Option<VocalAnalysis>,
    structure: Option<StructureAnalysis>,
    harmony: Option<HarmonicAnalysis>,
    /// Mergeable compact structural fingerprints across analyzed track regions (Phase 6.3).
    structural_context: Option<crate::automix::analysis::structure::CompactStructuralContext>,
    /// Monotonic analysis request epoch rejecting stale/duplicate jobs for the same generation (Phase 6.3).
    analysis_epoch: u64,
    availability: FeatureAvailability,
}

impl FeatureTimeline {
    pub fn new(sample_rate: u32, hop_size: usize) -> Self {
        let hop_duration_secs = if sample_rate > 0 {
            hop_size as f32 / sample_rate as f32
        } else {
            0.02
        };

        Self {
            sample_rate,
            hop_size,
            hop_duration_secs,
            duration_secs: 0.0,
            source_offset_secs: 0.0,
            source_duration_secs: None,
            frames: Vec::with_capacity(2048),
            transients: Vec::with_capacity(256),
            boundaries: None,
            tempo: None,
            summary_chroma: None,
            rhythm: None,
            vocals: None,
            structure: None,
            harmony: None,
            structural_context: None,
            analysis_epoch: 0,
            availability: FeatureAvailability::NONE,
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn hop_size(&self) -> usize {
        self.hop_size
    }

    pub fn hop_duration_secs(&self) -> f32 {
        self.hop_duration_secs
    }

    pub fn duration_secs(&self) -> f32 {
        self.duration_secs
    }

    pub fn source_offset_secs(&self) -> f32 {
        self.source_offset_secs
    }

    pub fn analyzed_start_secs(&self) -> f32 {
        self.source_offset_secs
    }

    pub fn analyzed_end_secs(&self) -> f32 {
        self.source_offset_secs + self.duration_secs
    }

    pub fn source_duration_secs(&self) -> Option<f32> {
        self.source_duration_secs
    }

    pub fn set_coverage(&mut self, source_offset_secs: f32, source_duration_secs: Option<f32>) {
        self.source_offset_secs = source_offset_secs.max(0.0);
        self.source_duration_secs = source_duration_secs;
    }

    /// Returns whether `time_secs` (absolute source timestamp) falls within the analyzed range.
    pub fn covers_time(&self, time_secs: f32) -> bool {
        if self.frames.is_empty() {
            return false;
        }
        let tol = self.hop_duration_secs.max(0.05);
        time_secs >= self.analyzed_start_secs() - tol && time_secs <= self.analyzed_end_secs() + tol
    }

    /// Fraction [0.0, 1.0] of `[start_secs, end_secs]` covered by this timeline's analyzed span.
    pub fn coverage_ratio(&self, start_secs: f32, end_secs: f32) -> f32 {
        let req_dur = end_secs - start_secs;
        if self.frames.is_empty() || req_dur <= 1e-4 {
            return 0.0;
        }
        let cov_start = start_secs.max(self.analyzed_start_secs());
        let cov_end = end_secs.min(self.analyzed_end_secs());
        let overlap = (cov_end - cov_start).max(0.0);
        (overlap / req_dur).clamp(0.0, 1.0)
    }

    pub fn frames(&self) -> &[FeatureFrame] {
        &self.frames
    }

    pub fn transients(&self) -> &[Transient] {
        &self.transients
    }

    pub fn boundaries(&self) -> Option<&EnergyBoundaries> {
        self.boundaries.as_ref()
    }

    pub fn tempo(&self) -> Option<&TempoEstimation> {
        self.tempo.as_ref()
    }

    pub fn summary_chroma(&self) -> Option<&ChromaVector> {
        self.summary_chroma.as_ref()
    }

    pub fn rhythm(&self) -> Option<&RhythmAnalysis> {
        self.rhythm.as_ref()
    }

    pub fn vocals(&self) -> Option<&VocalAnalysis> {
        self.vocals.as_ref()
    }

    pub fn structure(&self) -> Option<&StructureAnalysis> {
        self.structure.as_ref()
    }

    pub fn harmony(&self) -> Option<&HarmonicAnalysis> {
        self.harmony.as_ref()
    }

    pub fn structural_context(&self) -> Option<&crate::automix::analysis::structure::CompactStructuralContext> {
        self.structural_context.as_ref()
    }

    pub fn set_structural_context(&mut self, ctx: crate::automix::analysis::structure::CompactStructuralContext) {
        self.structural_context = Some(ctx);
    }

    pub fn merge_structural_context(&mut self, other: &crate::automix::analysis::structure::CompactStructuralContext) {
        if let Some(ref mut cur) = self.structural_context {
            cur.merge_from(other);
        } else {
            self.structural_context = Some(other.clone());
        }
    }

    pub fn analysis_epoch(&self) -> u64 {
        self.analysis_epoch
    }

    pub fn set_analysis_epoch(&mut self, epoch: u64) {
        self.analysis_epoch = epoch;
    }

    pub fn availability(&self) -> FeatureAvailability {
        self.availability
    }

    pub fn set_frames(&mut self, frames: Vec<FeatureFrame>, duration_secs: f32) {
        self.duration_secs = duration_secs;
        self.frames = frames;
    }

    pub fn set_boundaries(&mut self, boundaries: EnergyBoundaries) {
        self.boundaries = Some(boundaries);
        self.availability.boundaries = true;
    }

    pub fn set_transients(&mut self, transients: Vec<Transient>) {
        self.transients = transients;
        self.availability.onsets = true;
    }

    pub fn set_tempo(&mut self, tempo: TempoEstimation) {
        self.tempo = Some(tempo);
        self.availability.tempo = true;
    }

    pub fn set_summary_chroma(&mut self, chroma: ChromaVector) {
        self.summary_chroma = Some(chroma);
        self.availability.chroma = true;
    }

    pub fn set_rhythm(&mut self, rhythm: RhythmAnalysis) {
        self.rhythm = Some(rhythm);
        self.availability.rhythm = true;
    }

    pub fn set_vocals(&mut self, vocals: VocalAnalysis) {
        self.vocals = Some(vocals);
        self.availability.vocals = true;
    }

    pub fn set_structure(&mut self, structure: StructureAnalysis) {
        self.structure = Some(structure);
        self.availability.structure = true;
    }

    pub fn set_harmony(&mut self, harmony: HarmonicAnalysis) {
        self.harmony = Some(harmony);
        self.availability.harmony = true;
    }

    pub fn set_availability(&mut self, availability: FeatureAvailability) {
        self.availability = availability;
    }

    /// Exact memory footprint in bytes.
    pub fn memory_footprint_bytes(&self) -> usize {
        let base = std::mem::size_of::<Self>()
            + self.frames.capacity() * std::mem::size_of::<FeatureFrame>()
            + self.transients.capacity() * std::mem::size_of::<Transient>();

        let rhythm_size = if let Some(ref r) = self.rhythm {
            r.beats.capacity() * std::mem::size_of::<crate::automix::analysis::rhythm::BeatEvent>()
                + r.downbeats.capacity() * std::mem::size_of::<crate::automix::analysis::rhythm::DownbeatEvent>()
                + r.phrase_candidates.capacity() * std::mem::size_of::<crate::automix::analysis::rhythm::PhraseCandidate>()
                + r.tempo_map.segments.capacity() * std::mem::size_of::<crate::automix::analysis::rhythm::TempoSegment>()
        } else {
            0
        };

        let vocal_size = if let Some(ref v) = self.vocals {
            v.frames.capacity() * std::mem::size_of::<crate::automix::analysis::vocals::VocalActivityFrame>()
                + v.phrases.capacity() * std::mem::size_of::<crate::automix::analysis::vocals::VocalPhraseCandidate>()
                + v.instrumental_windows.capacity() * std::mem::size_of::<crate::automix::analysis::vocals::InstrumentalWindowCandidate>()
        } else {
            0
        };

        let structure_size = if let Some(ref s) = self.structure {
            s.segments.capacity() * std::mem::size_of::<crate::automix::analysis::structure::StructuralSegment>()
                + s.boundaries.capacity() * std::mem::size_of::<crate::automix::analysis::structure::StructuralBoundary>()
                + s.novelty_curve.capacity() * std::mem::size_of::<f32>()
                + s.fingerprints.capacity() * std::mem::size_of::<crate::automix::analysis::structure::StructuralFingerprint>()
                + s.repetition.as_ref().map_or(0, |r| r.memory_footprint_bytes())
        } else {
            0
        };

        let ctx_size = self.structural_context.as_ref().map_or(0, |c| c.memory_footprint_bytes());

        let harmony_size = if let Some(ref h) = self.harmony {
            h.memory_footprint_bytes()
        } else {
            0
        };

        base + rhythm_size + vocal_size + structure_size + ctx_size + harmony_size
    }

    /// Memory footprint per minute of audio in bytes.
    pub fn memory_per_minute_bytes(&self) -> usize {
        if self.duration_secs > 0.0 {
            let mins = self.duration_secs / 60.0;
            (self.memory_footprint_bytes() as f32 / mins) as usize
        } else {
            0
        }
    }

    /// Lookup nearest feature frame for a given absolute source timestamp in seconds.
    /// Returns `None` if `time_secs` lies outside the analyzed coverage range (never silently clamps).
    pub fn frame_at_time(&self, time_secs: f32) -> Option<&FeatureFrame> {
        if !self.covers_time(time_secs) {
            return None;
        }

        let rel = (time_secs - self.source_offset_secs).max(0.0);
        let idx = (rel / self.hop_duration_secs).round() as usize;
        let clamped = idx.min(self.frames.len() - 1);
        self.frames.get(clamped)
    }

    /// Lookup slice of frames within absolute source timestamps `[start_secs, end_secs]`.
    /// Returns `&[]` if the requested range does not overlap the analyzed span.
    pub fn frame_slice(&self, start_secs: f32, end_secs: f32) -> &[FeatureFrame] {
        if self.frames.is_empty() || start_secs >= end_secs {
            return &[];
        }
        if end_secs < self.analyzed_start_secs() || start_secs > self.analyzed_end_secs() {
            return &[];
        }

        let rel_start = (start_secs - self.source_offset_secs).max(0.0);
        let rel_end = (end_secs - self.source_offset_secs).max(0.0);

        let start_idx = ((rel_start / self.hop_duration_secs).floor() as usize).min(self.frames.len());
        let end_idx = ((rel_end / self.hop_duration_secs).ceil() as usize).min(self.frames.len());

        if start_idx < end_idx {
            &self.frames[start_idx..end_idx]
        } else {
            &[]
        }
    }

    /// Lookup references to frames within [start_secs, end_secs].
    pub fn frames_in_range(&self, start_secs: f32, end_secs: f32) -> Vec<&FeatureFrame> {
        self.frame_slice(start_secs, end_secs).iter().collect()
    }
}
