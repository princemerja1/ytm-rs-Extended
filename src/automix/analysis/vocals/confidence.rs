//! Composite vocal confidence and track coverage assessment.

use crate::automix::analysis::vocals::activity::{VocalActivityFrame, VocalActivityState};

/// Statistical confidence and coverage summary across the track.
#[derive(Clone, Debug, PartialEq)]
pub struct VocalConfidence {
    /// Overall certainty in the vocal extraction analysis [0.0, 1.0].
    pub overall_confidence: f32,
    /// Proportion of audio classified as VocalLikely [0.0, 1.0].
    pub vocal_coverage_ratio: f32,
    /// Proportion of audio classified as Ambiguous [0.0, 1.0].
    pub ambiguous_ratio: f32,
    /// Proportion of audio classified as InstrumentalLikely [0.0, 1.0].
    pub instrumental_coverage_ratio: f32,
    /// Whether the piece has dominant vocal presence (> 25% of audio duration).
    pub is_vocal_dominant: bool,
}

impl Default for VocalConfidence {
    fn default() -> Self {
        Self {
            overall_confidence: 0.5,
            vocal_coverage_ratio: 0.0,
            ambiguous_ratio: 0.0,
            instrumental_coverage_ratio: 1.0,
            is_vocal_dominant: false,
        }
    }
}

impl VocalConfidence {
    /// Compute coverage and overall confidence from classified activity frames.
    pub fn evaluate(frames: &[VocalActivityFrame]) -> Self {
        if frames.is_empty() {
            return Self::default();
        }

        let n = frames.len() as f32;
        let mut vocal_count = 0usize;
        let mut ambig_count = 0usize;
        let mut inst_count = 0usize;
        let mut conf_sum = 0.0f32;

        for f in frames {
            conf_sum += f.confidence;
            match f.state {
                VocalActivityState::VocalLikely => vocal_count += 1,
                VocalActivityState::Ambiguous => ambig_count += 1,
                VocalActivityState::InstrumentalLikely => inst_count += 1,
                _ => {}
            }
        }

        let vocal_ratio = vocal_count as f32 / n;
        let ambig_ratio = ambig_count as f32 / n;
        let inst_ratio = inst_count as f32 / n;
        let avg_conf = conf_sum / n;

        Self {
            overall_confidence: avg_conf.clamp(0.0, 1.0),
            vocal_coverage_ratio: vocal_ratio.clamp(0.0, 1.0),
            ambiguous_ratio: ambig_ratio.clamp(0.0, 1.0),
            instrumental_coverage_ratio: inst_ratio.clamp(0.0, 1.0),
            is_vocal_dominant: vocal_ratio > 0.25,
        }
    }
}
