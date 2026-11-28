//! Phase 4: Native Musical Structure Intelligence & Section Modeling.
//!
//! Submodules:
//! - `novelty`: Multi-feature structural novelty curve combining energy, timbre, vocals, and rhythm.
//! - `similarity`: Bounded beat-synchronous / bar-synchronous self-similarity.
//! - `segments`: Segmentation and musical section categorization (Intro, BuildUp, Drop, Chorus, Outro, etc.).
//! - `boundaries`: Structural boundary candidates, beat-alignment, and transition confidence.

pub mod boundaries;
pub mod fingerprints;
pub mod novelty;
pub mod repetition;
pub mod segments;
pub mod similarity;

#[cfg(test)]
pub mod tests;

pub use boundaries::{StructuralBoundary, StructuralBoundaryDetector, StructuralBoundaryKind};
pub use fingerprints::{AnalysisResolution, CompactStructuralContext, CoverageInterval, StructuralFingerprint};
pub use novelty::StructuralNovelty;
pub use repetition::{
    IncomingEntryKind, IncomingEntryPoint, IntroImportanceEstimate, RepetitionAnalysis, RepetitionAnalyzer,
    RepetitionFamily, RepetitionOccurrence, RepetitionSectionKind,
};
pub use segments::{SegmentKind, StructuralSegment, StructuralSegmentClassifier};
pub use similarity::{BeatFeatureVector, BoundedSelfSimilarity};

use crate::automix::analysis::rhythm::RhythmAnalysis;
use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::analysis::vocals::VocalAnalysis;

/// Complete structural intelligence analysis output.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StructureAnalysis {
    /// Categorized musical segments across the track duration.
    pub segments: Vec<StructuralSegment>,
    /// Structural transition boundaries with rhythmic and acoustic support.
    pub boundaries: Vec<StructuralBoundary>,
    /// Downsampled structural novelty curve (per-beat or sampled time grid).
    pub novelty_curve: Vec<f32>,
    /// Inferred initial intro segment, if present.
    pub intro_segment: Option<StructuralSegment>,
    /// Inferred final outro segment, if present.
    pub outro_segment: Option<StructuralSegment>,
    /// Compact bar/2s structural fingerprints covering analyzed regions (Phase 6.3).
    pub fingerprints: Vec<StructuralFingerprint>,
    /// Arbitrary-N repetition families, redundancy, unique-content risk & intro importance (Phase 6.3).
    pub repetition: Option<RepetitionAnalysis>,
    /// Overall structural analysis confidence.
    pub overall_confidence: f32,
}

/// Orchestrator for native musical structure analysis.
#[derive(Default)]
pub struct StructureAnalyzer;

impl StructureAnalyzer {
    pub fn new() -> Self {
        Self
    }

    /// Re-run arbitrary-N repetition and intro-importance analysis over a merged multi-window
    /// `CompactStructuralContext` (e.g., Layer-A full-track scan merged with Layer-B outro window).
    pub fn update_repetition_from_context(
        structure: &mut StructureAnalysis,
        merged_ctx: &CompactStructuralContext,
        timeline: Option<&FeatureTimeline>,
        vocals: Option<&VocalAnalysis>,
    ) {
        structure.fingerprints = merged_ctx.fingerprints.clone();
        structure.repetition = Some(RepetitionAnalyzer::analyze(merged_ctx, timeline, vocals));
    }

    /// Analyze structural sections, novelty, and boundaries from timeline, rhythm, and vocals.
    pub fn analyze(
        &self,
        timeline: &FeatureTimeline,
        rhythm: Option<&RhythmAnalysis>,
        vocals: Option<&VocalAnalysis>,
    ) -> StructureAnalysis {
        let total_duration = timeline.duration_secs();
        if total_duration <= 0.0 || timeline.frames().is_empty() {
            return StructureAnalysis::default();
        }

        // 1. Extract beat-synchronous or regular-grid feature vectors
        let vectors = BoundedSelfSimilarity::extract_vectors(timeline, rhythm, vocals);
        if vectors.is_empty() {
            return StructureAnalysis::default();
        }

        // 2. Compute bounded structural novelty curve
        let novelty_curve = StructuralNovelty::compute_novelty_curve(&vectors, 4);

        // 3. Peak picking for structural candidate points
        let peak_indices = StructuralNovelty::find_peaks(&novelty_curve, 8, 0.10);

        // 4. Refine boundaries with rhythmic snapping and vocal support
        let boundaries = StructuralBoundaryDetector::refine_boundaries(
            &peak_indices,
            &vectors,
            &novelty_curve,
            total_duration,
            rhythm,
            vocals,
        );

        // 5. Categorize musical segments
        let segments = StructuralSegmentClassifier::classify_segments(
            &boundaries,
            &vectors,
            timeline,
            vocals,
        );

        // 6. Identify intro and outro segments
        let intro_segment = segments.iter().find(|s| matches!(s.kind, SegmentKind::Intro)).cloned();
        let outro_segment = segments.iter().rfind(|s| matches!(s.kind, SegmentKind::Outro)).cloned();

        let overall_confidence = if !segments.is_empty() {
            let conf_sum: f32 = segments.iter().map(|s| s.confidence).sum();
            conf_sum / segments.len() as f32
        } else {
            0.5
        };

        // 7. Extract compact structural fingerprints & arbitrary-N repetition analysis (Phase 6.3)
        let mut structural_ctx = CompactStructuralContext::extract_from_timeline(
            timeline,
            rhythm,
            vocals,
            AnalysisResolution::DetailedWindow,
        );
        if let Some(existing_ctx) = timeline.structural_context() {
            structural_ctx.merge_from(existing_ctx);
        }
        let repetition = Some(RepetitionAnalyzer::analyze(&structural_ctx, Some(timeline), vocals));
        let fingerprints = structural_ctx.fingerprints;

        StructureAnalysis {
            segments,
            boundaries,
            novelty_curve,
            intro_segment,
            outro_segment,
            fingerprints,
            repetition,
            overall_confidence,
        }
    }
}
