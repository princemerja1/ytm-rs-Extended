//! Pairwise musical compatibility evaluator.
//!
//! Provides deterministic comparison of outgoing Track A and incoming Track B
//! across an externally supplied overlap window, producing component scores for:
//! - Global key relationship & Camelot distance
//! - Local chroma compatibility
//! - Chord progression compatibility
//! - Melodic consonance
//! - Bassline compatibility
//! - Dissonance and roughness risk
//! - Energy & loudness continuation
//! - Frequency band occupancy risk
//! - Vocal-aware collision risk

use crate::automix::analysis::chroma::ChromaVector;
use crate::automix::analysis::harmony::bass::BassCompatibilityEvaluator;
use crate::automix::analysis::harmony::camelot::CamelotCode;
use crate::automix::analysis::harmony::confidence::HarmonicConfidence;
use crate::automix::analysis::harmony::dissonance::DissonanceEstimator;
use crate::automix::analysis::harmony::energy::{EnergyCompatibilityEvaluator, FrequencyOccupancyRisk, LoudnessCompatibility};
use crate::automix::analysis::harmony::key::{MusicalKey};
use crate::automix::analysis::harmony::melody::MelodicCompatibilityEvaluator;
use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::analysis::vocals::VocalActivityState;

/// Detailed breakdown of pairwise musical compatibility between two audio tracks.
#[derive(Clone, Debug, PartialEq)]
pub struct PairwiseCompatibilityResult {
    /// Compatibility of global musical keys [0.0, 1.0].
    pub global_key_compatibility: f32,
    /// Cosine similarity of mean chroma across overlap [0.0, 1.0].
    pub local_chroma_compatibility: f32,
    /// Harmonic compatibility of local chord candidates [0.0, 1.0].
    pub chord_compatibility: f32,
    /// Melodic interval consonance score [0.0, 1.0].
    pub melodic_compatibility: f32,
    /// Low-frequency bassline compatibility [0.0, 1.0].
    pub bass_compatibility: f32,
    /// Estimated dissonance and clashing risk in [0.0, 1.0] (0.0 = safe, 1.0 = severe clash).
    pub dissonance_risk: f32,
    /// Dynamic and musical energy compatibility in [0.0, 1.0].
    pub energy_compatibility: f32,
    /// Loudness compatibility metrics.
    pub loudness: LoudnessCompatibility,
    /// Frequency occupancy congestion risks.
    pub frequency_occupancy: FrequencyOccupancyRisk,
    /// Risk of competing lead vocal collision [0.0, 1.0] (0.0 = clean, 1.0 = vocal clash).
    pub vocal_conflict_risk: f32,
    /// Overall composite musical compatibility score in [0.0, 1.0].
    pub overall_score: f32,
    /// Overall statistical confidence in [0.0, 1.0].
    pub confidence: f32,
    /// Feature evidence coverage across the overlap window in [0.0, 1.0].
    pub coverage: f32,
    /// Human-readable diagnostic breakdown.
    pub diagnostic_explanation: String,
}

/// Evaluator of pairwise musical compatibility.
pub struct PairwiseCompatibilityEvaluator;

impl PairwiseCompatibilityEvaluator {
    /// Evaluates pairwise compatibility between Track A and Track B across specified overlap intervals.
    ///
    /// `window_a`: `(start_secs, end_secs)` for outgoing Track A (typically near outro).
    /// `window_b`: `(start_secs, end_secs)` for incoming Track B (typically near intro).
    pub fn evaluate(
        timeline_a: &FeatureTimeline,
        timeline_b: &FeatureTimeline,
        window_a: (f32, f32),
        window_b: (f32, f32),
    ) -> PairwiseCompatibilityResult {
        let (start_a, end_a) = window_a;
        let (start_b, end_b) = window_b;

        // 1. Global Key & Camelot Compatibility
        let (key_a, cam_a) = if let Some(harm_a) = timeline_a.harmony() {
            let k = harm_a.global_key.as_ref().map(|k| k.key).unwrap_or(MusicalKey::Unknown);
            let c = harm_a.camelot_code.as_deref().and_then(|s| {
                if s.len() >= 2 {
                    let num = s[..s.len() - 1].parse::<u8>().ok()?;
                    let letter = s.chars().last()?;
                    Some(CamelotCode::new(num, letter))
                } else {
                    None
                }
            });
            (k, c)
        } else {
            (MusicalKey::Unknown, None)
        };

        let (key_b, cam_b) = if let Some(harm_b) = timeline_b.harmony() {
            let k = harm_b.global_key.as_ref().map(|k| k.key).unwrap_or(MusicalKey::Unknown);
            let c = harm_b.camelot_code.as_deref().and_then(|s| {
                if s.len() >= 2 {
                    let num = s[..s.len() - 1].parse::<u8>().ok()?;
                    let letter = s.chars().last()?;
                    Some(CamelotCode::new(num, letter))
                } else {
                    None
                }
            });
            (k, c)
        } else {
            (MusicalKey::Unknown, None)
        };

        let global_key_compat = match (cam_a, cam_b) {
            (Some(c_a), Some(c_b)) => c_a.compatibility_score(&c_b),
            _ => 0.50, // Neutral prior if keys unknown
        };

        // 2. Local Chroma Compatibility across windows
        let frames_a = timeline_a.frames_in_range(start_a, end_a);
        let frames_b = timeline_b.frames_in_range(start_b, end_b);

        let mean_chroma_a = Self::compute_mean_chroma(&frames_a);
        let mean_chroma_b = Self::compute_mean_chroma(&frames_b);

        let local_chroma_compat = mean_chroma_a.cosine_similarity(&mean_chroma_b);

        // 3. Dissonance Risk
        let dissonance_risk = DissonanceEstimator::evaluate_chroma_dissonance(
            &mean_chroma_a.values,
            &mean_chroma_b.values,
        );

        // 4. Bass Compatibility
        let bass_chroma_a = Self::compute_bass_chroma(timeline_a, start_a, end_a);
        let bass_chroma_b = Self::compute_bass_chroma(timeline_b, start_b, end_b);
        let bass_compat = BassCompatibilityEvaluator::evaluate(&bass_chroma_a, &bass_chroma_b);

        // 5. Melodic Compatibility
        let melodies_a = timeline_a.harmony().map(|h| h.dominant_melodies.as_slice()).unwrap_or(&[]);
        let melodies_b = timeline_b.harmony().map(|h| h.dominant_melodies.as_slice()).unwrap_or(&[]);
        let (melodic_compat, melodic_conf) = MelodicCompatibilityEvaluator::evaluate(melodies_a, melodies_b);

        // 6. Chord Compatibility
        let chord_compat = (local_chroma_compat * 0.70 + (1.0 - dissonance_risk) * 0.30).clamp(0.0, 1.0);

        // 7. Energy & Loudness Compatibility
        let traj_a = timeline_a.harmony().map(|h| &h.energy_trajectory);
        let traj_b = timeline_b.harmony().map(|h| &h.energy_trajectory);

        let (loudness, freq_occupancy, energy_compat) = match (traj_a, traj_b) {
            (Some(t_a), Some(t_b)) => {
                let loud = EnergyCompatibilityEvaluator::evaluate_loudness(
                    t_a.outro_loudness_db,
                    t_b.intro_loudness_db,
                    1.0,
                    1.0,
                );
                let freq = EnergyCompatibilityEvaluator::evaluate_frequency_occupancy(t_a, t_b);
                let e_compat = (loud.score * 0.60 + (1.0 - freq.composite_risk) * 0.40).clamp(0.0, 1.0);
                (loud, freq, e_compat)
            }
            _ => (
                LoudnessCompatibility { score: 0.75, ..Default::default() },
                FrequencyOccupancyRisk::default(),
                0.75,
            ),
        };

        // 8. Vocal Conflict Risk (from Phase 4 VocalAnalysis)
        let vocal_a_active = Self::has_active_vocals(timeline_a, start_a, end_a);
        let vocal_b_active = Self::has_active_vocals(timeline_b, start_b, end_b);

        let vocal_conflict_risk = if vocal_a_active && vocal_b_active {
            // Both tracks have active singing in overlap: high clash risk unless harmonic score is very high
            if global_key_compat >= 0.90 && dissonance_risk <= 0.15 {
                0.55 // Harmonically consonant vocal overlap / duet potential
            } else {
                0.90 // Clashing vocal collision!
            }
        } else if vocal_a_active || vocal_b_active {
            0.15 // Safe vocal-over-instrumental handoff
        } else {
            0.0 // Instrumental bed
        };

        // 9. Overall Weighted Score
        // Musical hierarchy:
        // - Bass clash or high dissonance severely penalizes the score
        // - Consonant keys & chroma boost the score
        let harmonic_subscore = 0.30 * global_key_compat
            + 0.25 * local_chroma_compat
            + 0.15 * chord_compat
            + 0.15 * melodic_compat
            + 0.15 * bass_compat;

        let penalty = 0.40 * dissonance_risk
            + 0.30 * (1.0 - bass_compat)
            + 0.30 * vocal_conflict_risk;

        let raw_overall = harmonic_subscore * (1.0 - 0.65 * penalty) + 0.15 * energy_compat;
        let overall_score = raw_overall.clamp(0.0, 1.0);

        // 10. Coverage & Confidence
        let has_harm_a = timeline_a.harmony().is_some();
        let has_harm_b = timeline_b.harmony().is_some();
        let coverage = if has_harm_a && has_harm_b { 1.0 } else if has_harm_a || has_harm_b { 0.50 } else { 0.10 };

        let conf_a = timeline_a.harmony().map(|h| h.confidence.overall_confidence).unwrap_or(0.0);
        let conf_b = timeline_b.harmony().map(|h| h.confidence.overall_confidence).unwrap_or(0.0);
        let confidence = (0.50 * (conf_a + conf_b) * coverage + 0.10 * melodic_conf).clamp(0.0, 1.0);

        let explanation = HarmonicConfidence::format_explanation(
            key_a,
            key_b,
            cam_a.map(|c| c.as_str()),
            cam_b.map(|c| c.as_str()),
            overall_score,
            dissonance_risk,
            bass_compat,
            vocal_conflict_risk,
        );

        PairwiseCompatibilityResult {
            global_key_compatibility: global_key_compat,
            local_chroma_compatibility: local_chroma_compat,
            chord_compatibility: chord_compat,
            melodic_compatibility: melodic_compat,
            bass_compatibility: bass_compat,
            dissonance_risk,
            energy_compatibility: energy_compat,
            loudness,
            frequency_occupancy: freq_occupancy,
            vocal_conflict_risk,
            overall_score,
            confidence,
            coverage,
            diagnostic_explanation: explanation,
        }
    }

    fn compute_mean_chroma(frames: &[&crate::automix::analysis::timeline::FeatureFrame]) -> ChromaVector {
        if frames.is_empty() {
            return ChromaVector::default();
        }
        let mut sum = [0.0f32; 12];
        for f in frames {
            for (i, val) in sum.iter_mut().enumerate() {
                *val += f.chroma.values[i];
            }
        }
        let norm = (sum.iter().map(|&v| v * v).sum::<f32>()).sqrt();
        if norm > 1e-6 {
            for v in &mut sum {
                *v /= norm;
            }
        }
        ChromaVector::new(sum)
    }

    fn compute_bass_chroma(timeline: &FeatureTimeline, start: f32, end: f32) -> ChromaVector {
        if let Some(harm) = timeline.harmony() {
            let mut sum = [0.0f32; 12];
            let mut count = 0usize;
            for b in &harm.bass_notes {
                if b.timestamp_secs >= start && b.timestamp_secs <= end {
                    sum[b.pitch_class as usize] += b.energy.max(0.1);
                    count += 1;
                }
            }
            if count > 0 {
                let norm = (sum.iter().map(|&v| v * v).sum::<f32>()).sqrt();
                if norm > 1e-6 {
                    for v in &mut sum {
                        *v /= norm;
                    }
                }
                return ChromaVector::new(sum);
            }
        }
        ChromaVector::default()
    }

    fn has_active_vocals(timeline: &FeatureTimeline, start: f32, end: f32) -> bool {
        if let Some(vocals) = timeline.vocals() {
            for phrase in &vocals.phrases {
                if phrase.decay_end_secs >= start && phrase.start_time_secs <= end {
                    return true;
                }
            }
            for frame in &vocals.frames {
                if frame.timestamp_secs >= start && frame.timestamp_secs <= end
                    && frame.state == VocalActivityState::VocalLikely
                {
                    return true;
                }
            }
        }
        false
    }
}
