//! Harmonic confidence estimation, evidence coverage, and diagnostic explanation.
//!
//! Provides statistical synthesis of all extracted harmonic primitives, ensuring
//! missing or ambiguous evidence is never misrepresented as confident certainty.

use crate::automix::analysis::harmony::key::MusicalKey;
use crate::automix::analysis::harmony::tuning::TuningEstimate;

/// Statistical harmonic confidence metrics for a track.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct HarmonicConfidence {
    /// Confidence in global key estimation [0.0, 1.0].
    pub key_confidence: f32,
    /// Confidence in chord recognition [0.0, 1.0].
    pub chord_confidence: f32,
    /// Confidence in tuning offset [0.0, 1.0].
    pub tuning_confidence: f32,
    /// Percentage of track with active tonal harmonic content [0.0, 1.0].
    pub tonal_coverage: f32,
    /// Composite harmonic certainty score [0.0, 1.0].
    pub overall_confidence: f32,
}

impl HarmonicConfidence {
    pub fn new(
        key_confidence: f32,
        chord_confidence: f32,
        tuning_estimate: &TuningEstimate,
        tonal_coverage: f32,
    ) -> Self {
        let tuning_conf = if tuning_estimate.is_valid {
            tuning_estimate.confidence
        } else {
            0.0
        };

        let overall = (0.45 * key_confidence
            + 0.25 * chord_confidence
            + 0.15 * tuning_conf
            + 0.15 * tonal_coverage)
            .clamp(0.0, 1.0);

        Self {
            key_confidence: key_confidence.clamp(0.0, 1.0),
            chord_confidence: chord_confidence.clamp(0.0, 1.0),
            tuning_confidence: tuning_conf,
            tonal_coverage: tonal_coverage.clamp(0.0, 1.0),
            overall_confidence: overall,
        }
    }

    /// Formats a human-readable diagnostic explanation of harmonic compatibility.
    #[allow(clippy::too_many_arguments)]
    pub fn format_explanation(
        key_a: MusicalKey,
        key_b: MusicalKey,
        camelot_a: Option<&str>,
        camelot_b: Option<&str>,
        harmonic_score: f32,
        dissonance_risk: f32,
        bass_compatibility: f32,
        vocal_conflict: f32,
    ) -> String {
        let cam_str_a = camelot_a.unwrap_or("?");
        let cam_str_b = camelot_b.unwrap_or("?");

        let key_rel = if key_a == key_b && key_a != MusicalKey::Unknown {
            "Identical Key"
        } else if cam_str_a == cam_str_b && cam_str_a != "?" {
            "Same Camelot"
        } else {
            "Different Keys"
        };

        let diss_desc = if dissonance_risk < 0.20 {
            "Low Risk"
        } else if dissonance_risk < 0.50 {
            "Moderate Risk"
        } else {
            "High Dissonance Clash"
        };

        let bass_desc = if bass_compatibility >= 0.80 {
            "Clean"
        } else if bass_compatibility >= 0.40 {
            "Manageable"
        } else {
            "Mud/Clash Risk"
        };

        let vocal_desc = if vocal_conflict > 0.60 {
            "Vocal Clash Alert"
        } else if vocal_conflict > 0.25 {
            "Partial Vocal Overlap"
        } else {
            "Instrumental/Clean Handoff"
        };

        format!(
            "Keys: {} ({}) -> {} ({}) [{}] | Harmony: {:.2} | Dissonance: {} ({:.2}) | Bass: {} ({:.2}) | Vocals: {}",
            key_a.as_str(),
            cam_str_a,
            key_b.as_str(),
            cam_str_b,
            key_rel,
            harmonic_score,
            diss_desc,
            dissonance_risk,
            bass_desc,
            bass_compatibility,
            vocal_desc,
        )
    }
}

