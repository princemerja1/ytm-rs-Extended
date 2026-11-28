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
use crate::automix::analysis::harmony::chords::{ChordCandidate, ChordKind, ChordSegment};
use crate::automix::analysis::harmony::confidence::HarmonicConfidence;
use crate::automix::analysis::harmony::dissonance::DissonanceEstimator;
use crate::automix::analysis::harmony::energy::{EnergyCompatibilityEvaluator, FrequencyOccupancyRisk, LoudnessCompatibility};
use crate::automix::analysis::harmony::key::MusicalKey;
use crate::automix::analysis::harmony::melody::{MelodicCompatibilityEvaluator, MelodicPitchEvidence};
use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::analysis::vocals::VocalActivityState;
use crate::automix::EnvelopeKind;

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
    /// Evaluates pairwise compatibility between Track A and Track B across specified overlap intervals
    /// using an equal-power crossfade weighting.
    pub fn evaluate(
        timeline_a: &FeatureTimeline,
        timeline_b: &FeatureTimeline,
        window_a: (f32, f32),
        window_b: (f32, f32),
    ) -> PairwiseCompatibilityResult {
        Self::evaluate_with_envelope(timeline_a, timeline_b, window_a, window_b, EnvelopeKind::EqualPower)
    }

    /// Time-aligned, gain-weighted local overlap compatibility evaluation across `[window_a]` vs `[window_b]`.
    ///
    /// Evaluates local chord progression, pitch-class chroma consonance, window-sliced melodic contours,
    /// occupancy/gain-weighted bass compatibility, and regional key compatibility without relying solely
    /// on global keys or averaging unrelated sections.
    pub fn evaluate_with_envelope(
        timeline_a: &FeatureTimeline,
        timeline_b: &FeatureTimeline,
        window_a: (f32, f32),
        window_b: (f32, f32),
        envelope: EnvelopeKind,
    ) -> PairwiseCompatibilityResult {
        let (start_a, end_a) = window_a;
        let (start_b, end_b) = window_b;
        let dur_a = (end_a - start_a).max(0.0);
        let dur_b = (end_b - start_b).max(0.0);
        let overlap_dur = dur_a.min(dur_b).max(0.01);

        // 0. Actual timeline coverage across the requested overlap windows
        let cov_a = timeline_a.coverage_ratio(start_a, end_a);
        let cov_b = timeline_b.coverage_ratio(start_b, end_b);
        let window_coverage = (cov_a * cov_b).sqrt();

        // 1. Regional/Local Key & Global Key Compatibility (prefer regional keys covering overlap!)
        let (key_a, cam_a, key_conf_a) = Self::resolve_local_or_global_key(timeline_a, start_a, end_a);
        let (key_b, cam_b, key_conf_b) = Self::resolve_local_or_global_key(timeline_b, start_b, end_b);

        let global_key_compat = match (cam_a, cam_b) {
            (Some(c_a), Some(c_b)) if key_conf_a >= 0.30 && key_conf_b >= 0.30 => c_a.compatibility_score(&c_b),
            _ => 0.55, // Low-confidence or unknown harmony treated as unknown/neutral
        };

        // 2. Time-aligned, gain-weighted local chroma, chord progression & dissonance evaluation
        // Bounded step grid: up to 32 synchronized steps (~0.25s spacing, O(1) bounded)
        let steps = ((overlap_dur / 0.25).ceil() as usize).clamp(4, 32);
        let step_dt = overlap_dur / steps as f32;

        let chords_a = timeline_a.harmony().map(|h| h.chords.as_slice()).unwrap_or(&[]);
        let chords_b = timeline_b.harmony().map(|h| h.chords.as_slice()).unwrap_or(&[]);

        let mut chroma_sim_sum = 0.0f32;
        let mut chroma_weight_sum = 0.0f32;
        let mut diss_sum = 0.0f32;
        let mut chord_compat_sum = 0.0f32;
        let mut chord_weight_sum = 0.0f32;

        for s in 0..steps {
            let progress = (s as f32 + 0.5) / steps as f32;
            let (g_a, g_b) = envelope.gains(progress);
            // Interaction weight: peak when both decks are loud; minimal when one deck is near-silent
            let w_gain = (g_a * g_b).sqrt().max(0.02);

            let t_a = start_a + (s as f32 + 0.5) * step_dt;
            let t_b = start_b + (s as f32 + 0.5) * step_dt;

            if let (Some(fa), Some(fb)) = (timeline_a.frame_at_time(t_a), timeline_b.frame_at_time(t_b)) {
                let energy_gate = (fa.rms.min(fb.rms) * 8.0).clamp(0.10, 1.0);
                let w = w_gain * energy_gate;
                let sim = fa.chroma.cosine_similarity(&fb.chroma);
                let diss = DissonanceEstimator::evaluate_chroma_dissonance(&fa.chroma.values, &fb.chroma.values);
                chroma_sim_sum += sim * w;
                diss_sum += diss * w;
                chroma_weight_sum += w;
            }

            if let (Some(ca), Some(cb)) = (Self::chord_at(chords_a, t_a), Self::chord_at(chords_b, t_b))
                && ca.confidence >= 0.45
                && cb.confidence >= 0.45
                && !matches!(ca.kind, ChordKind::NoChord | ChordKind::Unknown)
                && !matches!(cb.kind, ChordKind::NoChord | ChordKind::Unknown)
            {
                let c_compat = Self::chord_pair_compatibility(&ca, &cb);
                let cw = w_gain * ca.confidence * cb.confidence;
                chord_compat_sum += c_compat * cw;
                chord_weight_sum += cw;
            }
        }

        let (local_chroma_compat, dissonance_risk) = if chroma_weight_sum > 1e-4 {
            (
                (chroma_sim_sum / chroma_weight_sum).clamp(0.0, 1.0),
                (diss_sum / chroma_weight_sum).clamp(0.0, 1.0),
            )
        } else {
            (0.55, 0.25) // Unknown/uncovered window: neutral, never inflated
        };

        // Local chord compatibility: combine explicit chord progression matching with local chroma consonance
        let chord_compat = if chord_weight_sum > 1e-4 {
            let explicit_chord = (chord_compat_sum / chord_weight_sum).clamp(0.0, 1.0);
            (explicit_chord * 0.65 + (local_chroma_compat * 0.55 + (1.0 - dissonance_risk) * 0.45) * 0.35).clamp(0.0, 1.0)
        } else {
            (local_chroma_compat * 0.60 + (1.0 - dissonance_risk) * 0.40).clamp(0.0, 1.0)
        };

        // 4. Gain-, Occupancy-, Duration-, and Confidence-Weighted Bass Compatibility
        let (bass_compat, bass_conf) = Self::evaluate_local_bass_compatibility(
            timeline_a,
            timeline_b,
            (start_a, end_a),
            (start_b, end_b),
            envelope,
            steps,
        );

        // 5. Window-Sliced Melodic Compatibility (zero-allocation binary search slice!)
        let melodies_a = Self::slice_melodies(timeline_a, start_a, end_a);
        let melodies_b = Self::slice_melodies(timeline_b, start_b, end_b);
        let (melodic_compat, melodic_conf) = MelodicCompatibilityEvaluator::evaluate(melodies_a, melodies_b);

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
                LoudnessCompatibility { score: 0.70, ..Default::default() },
                FrequencyOccupancyRisk::default(),
                0.70,
            ),
        };

        // 8. Vocal Conflict Risk (from Phase 4 VocalAnalysis, strictly inside overlap window)
        let vocal_a_active = Self::has_active_vocals(timeline_a, start_a, end_a);
        let vocal_b_active = Self::has_active_vocals(timeline_b, start_b, end_b);

        let vocal_conflict_risk = if vocal_a_active && vocal_b_active {
            if chord_compat >= 0.80 && dissonance_risk <= 0.18 {
                0.45 // Harmonically consonant vocal overlap / duet potential
            } else {
                0.88 // Clashing vocal collision
            }
        } else if vocal_a_active || vocal_b_active {
            0.12 // Clean vocal-over-instrumental handoff
        } else {
            0.0
        };

        // 9. Overall Weighted Score (local overlap harmony prioritized over global key!)
        let harmonic_subscore = 0.18 * global_key_compat
            + 0.28 * local_chroma_compat
            + 0.24 * chord_compat
            + 0.15 * melodic_compat
            + 0.15 * bass_compat;

        let penalty = 0.40 * dissonance_risk
            + 0.30 * (1.0 - bass_compat) * bass_conf
            + 0.30 * vocal_conflict_risk;

        let raw_overall = harmonic_subscore * (1.0 - 0.60 * penalty) + 0.12 * energy_compat;
        let overall_score = raw_overall.clamp(0.0, 1.0);

        // 10. Coverage & Confidence (explicitly respects actual window coverage!)
        let has_harm_a = timeline_a.harmony().is_some();
        let has_harm_b = timeline_b.harmony().is_some();
        let feature_cov = if has_harm_a && has_harm_b { 1.0 } else if has_harm_a || has_harm_b { 0.50 } else { 0.10 };
        let coverage = (feature_cov * window_coverage).clamp(0.0, 1.0);

        let conf_a = timeline_a.harmony().map(|h| h.confidence.overall_confidence).unwrap_or(0.0);
        let conf_b = timeline_b.harmony().map(|h| h.confidence.overall_confidence).unwrap_or(0.0);
        let confidence = (0.50 * (conf_a + conf_b) * coverage
            + 0.08 * melodic_conf * window_coverage
            + 0.04 * bass_conf * window_coverage)
            .clamp(0.0, 1.0);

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

    fn resolve_local_or_global_key(
        timeline: &FeatureTimeline,
        start: f32,
        end: f32,
    ) -> (MusicalKey, Option<CamelotCode>, f32) {
        let Some(harm) = timeline.harmony() else {
            return (MusicalKey::Unknown, None, 0.0);
        };
        let mid = 0.5 * (start + end);
        // Prefer confident regional key overlapping the actual transition window
        if let Some(rk) = harm
            .regional_keys
            .iter()
            .filter(|r| r.start_secs <= end && r.end_secs >= start && r.key.confidence >= 0.35)
            .min_by(|a, b| {
                let da = (0.5 * (a.start_secs + a.end_secs) - mid).abs();
                let db = (0.5 * (b.start_secs + b.end_secs) - mid).abs();
                da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
            })
        {
            return (rk.key.key, CamelotCode::from_key(rk.key.key), rk.key.confidence);
        }
        // Fallback to global key if confident
        if let Some(ref gk) = harm.global_key {
            let cam = CamelotCode::from_key(gk.key).or_else(|| {
                harm.camelot_code.as_deref().and_then(|s| {
                    if s.len() >= 2 {
                        let num = s[..s.len() - 1].parse::<u8>().ok()?;
                        let letter = s.chars().last()?;
                        Some(CamelotCode::new(num, letter))
                    } else {
                        None
                    }
                })
            });
            return (gk.key, cam, gk.confidence);
        }
        (MusicalKey::Unknown, None, 0.0)
    }

    fn chord_at(chords: &[ChordSegment], t: f32) -> Option<ChordCandidate> {
        chords
            .iter()
            .find(|seg| t >= seg.start_secs && t <= seg.end_secs)
            .map(|seg| seg.chord)
    }

    /// Computes harmonic compatibility [0.0, 1.0] between two simultaneous chords using pitch-class overlap and dissonance.
    fn chord_pair_compatibility(a: &ChordCandidate, b: &ChordCandidate) -> f32 {
        if a.root == b.root && a.kind == b.kind {
            return 1.00;
        }
        let mut ca = [0.0f32; 12];
        let mut cb = [0.0f32; 12];
        for &iv in a.kind.intervals() {
            ca[(a.root as usize + iv) % 12] = 1.0;
        }
        for &iv in b.kind.intervals() {
            cb[(b.root as usize + iv) % 12] = 1.0;
        }
        let va = ChromaVector::new(ca);
        let vb = ChromaVector::new(cb);
        let shared = va.cosine_similarity(&vb);
        let diss = DissonanceEstimator::evaluate_chroma_dissonance(&ca, &cb);
        let root_diff = (a.root as i8 - b.root as i8).unsigned_abs() as usize % 12;
        let root_compat = match root_diff {
            0 => 0.90,
            7 | 5 => 0.85,
            3 | 4 | 8 | 9 => 0.78,
            2 | 10 => 0.45,
            6 => 0.20,
            1 | 11 => 0.12,
            _ => 0.40,
        };
        (shared * 0.40 + (1.0 - diss) * 0.35 + root_compat * 0.25).clamp(0.0, 1.0)
    }

    /// Evaluates bass compatibility weighted by actual bass occupancy, crossfade gain, duration, and confidence.
    ///
    /// Returns `(bass_compatibility, bass_confidence)`. When harmonic/bass analysis is unavailable
    /// or `bass_notes` is empty on either track (e.g., Level 1 timeline), returns neutral `(0.55, 0.0)`
    /// rather than an inflated sentinel score.
    fn evaluate_local_bass_compatibility(
        timeline_a: &FeatureTimeline,
        timeline_b: &FeatureTimeline,
        window_a: (f32, f32),
        window_b: (f32, f32),
        envelope: EnvelopeKind,
        steps: usize,
    ) -> (f32, f32) {
        let (start_a, end_a) = window_a;
        let (start_b, end_b) = window_b;
        let dur = (end_a - start_a).min(end_b - start_b).max(0.01);
        let step_dt = dur / steps as f32;

        let Some(harm_a) = timeline_a.harmony() else { return (0.55, 0.0); };
        let Some(harm_b) = timeline_b.harmony() else { return (0.55, 0.0); };
        if harm_a.bass_notes.is_empty()
            || harm_b.bass_notes.is_empty()
            || timeline_a.coverage_ratio(start_a, end_a) < 0.35
            || timeline_b.coverage_ratio(start_b, end_b) < 0.35
        {
            return (0.55, 0.0);
        }

        let mut score_sum = 0.0f32;
        let mut weight_sum = 0.0f32;
        let mut conf_sum = 0.0f32;
        let mut both_bass_steps = 0usize;

        for s in 0..steps {
            let progress = (s as f32 + 0.5) / steps as f32;
            let (g_a, g_b) = envelope.gains(progress);
            let w_gain = (g_a * g_b).sqrt();

            let t_a = start_a + (s as f32 + 0.5) * step_dt;
            let t_b = start_b + (s as f32 + 0.5) * step_dt;

            let ba = harm_a
                .bass_notes
                .iter()
                .find(|n| (n.timestamp_secs - t_a).abs() <= step_dt * 0.6 && n.is_tonal && n.confidence >= 0.30);
            let bb = harm_b
                .bass_notes
                .iter()
                .find(|n| (n.timestamp_secs - t_b).abs() <= step_dt * 0.6 && n.is_tonal && n.confidence >= 0.30);

            if let (Some(na), Some(nb)) = (ba, bb) {
                both_bass_steps += 1;
                let mut ca = [0.0f32; 12];
                let mut cb = [0.0f32; 12];
                ca[na.pitch_class as usize] = 1.0;
                cb[nb.pitch_class as usize] = 1.0;
                let raw_compat = BassCompatibilityEvaluator::evaluate(&ChromaVector::new(ca), &ChromaVector::new(cb));
                let conf = (na.confidence * nb.confidence).sqrt();
                let w = w_gain * conf;
                score_sum += raw_compat * w;
                weight_sum += w;
                conf_sum += conf;
            }
        }

        if both_bass_steps == 0 || weight_sum < 1e-4 {
            // Both tracks have analyzed bass evidence, and at least one deck lacks tonal bass
            // in the overlap window, so low-end clash risk is minimal.
            return (0.88, 0.50);
        }

        let occupancy = (both_bass_steps as f32 / steps as f32).clamp(0.0, 1.0);
        let raw_avg = (score_sum / weight_sum).clamp(0.0, 1.0);
        let mean_conf = (conf_sum / both_bass_steps as f32).clamp(0.0, 1.0);
        let bass_conf = (mean_conf * (0.40 + 0.60 * occupancy)).clamp(0.0, 1.0);
        // Scale bass clash severity by actual simultaneous bass occupancy (brief passing clash != sustained clash)
        let bass_score = (0.88 * (1.0 - occupancy) + raw_avg * occupancy).clamp(0.05, 1.0);
        (bass_score, bass_conf)
    }

    fn slice_melodies(timeline: &FeatureTimeline, start: f32, end: f32) -> &[MelodicPitchEvidence] {
        let Some(harm) = timeline.harmony() else {
            return &[];
        };
        let slice = harm.dominant_melodies.as_slice();
        let lo = slice.partition_point(|m| m.timestamp_secs < start);
        let hi = slice.partition_point(|m| m.timestamp_secs <= end);
        if lo < hi { &slice[lo..hi] } else { &[] }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automix::analysis::harmony::{BassPitchEvidence, HarmonicAnalysis};
    use crate::automix::analysis::timeline::FeatureFrame;

    fn make_basic_timeline(duration_secs: f32) -> FeatureTimeline {
        let mut tl = FeatureTimeline::new(22_050, 512);
        let hop = 512.0 / 22_050.0;
        let n = (duration_secs / hop).ceil() as usize;
        let mut frames = Vec::with_capacity(n);
        for i in 0..n {
            let mut chroma = ChromaVector::default();
            chroma.values[0] = 1.0;
            chroma.values[4] = 0.8;
            chroma.values[7] = 0.9;
            frames.push(FeatureFrame {
                timestamp_secs: i as f32 * hop,
                frame_index: i as u32,
                rms: 0.20,
                loudness_db: -14.0,
                chroma,
                ..Default::default()
            });
        }
        tl.set_frames(frames, duration_secs);
        tl
    }

    #[test]
    fn test_level1_missing_harmony_returns_neutral_bass_never_075() {
        let tl_a = make_basic_timeline(8.0);
        let tl_b = make_basic_timeline(8.0);

        let (bass_score, bass_conf) = PairwiseCompatibilityEvaluator::evaluate_local_bass_compatibility(
            &tl_a,
            &tl_b,
            (2.0, 6.0),
            (0.0, 4.0),
            EnvelopeKind::EqualPower,
            16,
        );
        assert!((bass_score - 0.55).abs() < 1e-5, "Expected neutral 0.55, got {bass_score}");
        assert_eq!(bass_conf, 0.0, "Missing harmony must report bass_conf == 0.0");

        let res = PairwiseCompatibilityEvaluator::evaluate(&tl_a, &tl_b, (2.0, 6.0), (0.0, 4.0));
        assert!((res.bass_compatibility - 0.55).abs() < 1e-5, "Expected neutral 0.55, got {}", res.bass_compatibility);
        assert_eq!(res.confidence, 0.0, "L1 timelines without harmony must have 0.0 confidence");
    }

    #[test]
    fn test_empty_bass_notes_returns_neutral_bass_with_zero_conf() {
        let mut tl_a = make_basic_timeline(8.0);
        let mut tl_b = make_basic_timeline(8.0);
        tl_a.set_harmony(HarmonicAnalysis::default());
        tl_b.set_harmony(HarmonicAnalysis::default());

        let (bass_score, bass_conf) = PairwiseCompatibilityEvaluator::evaluate_local_bass_compatibility(
            &tl_a,
            &tl_b,
            (2.0, 6.0),
            (0.0, 4.0),
            EnvelopeKind::EqualPower,
            16,
        );
        assert!((bass_score - 0.55).abs() < 1e-5, "Empty bass_notes must return neutral 0.55, got {bass_score}");
        assert_eq!(bass_conf, 0.0, "Empty bass_notes must report bass_conf == 0.0");
    }

    #[test]
    fn test_tonal_bass_unison_vs_semitone_clash() {
        let make_bass_tl = |pc: u8| {
            let mut tl = make_basic_timeline(8.0);
            let mut notes = Vec::new();
            for i in 0..32 {
                notes.push(BassPitchEvidence {
                    timestamp_secs: i as f32 * 0.25,
                    pitch_hz: 65.41,
                    pitch_class: pc,
                    energy: 0.6,
                    confidence: 0.9,
                    is_tonal: true,
                });
            }
            tl.set_harmony(HarmonicAnalysis {
                bass_notes: notes,
                ..Default::default()
            });
            tl
        };

        let tl_c = make_bass_tl(0);
        let tl_c2 = make_bass_tl(0);
        let tl_cs = make_bass_tl(1);

        let (unison_score, unison_conf) = PairwiseCompatibilityEvaluator::evaluate_local_bass_compatibility(
            &tl_c,
            &tl_c2,
            (2.0, 6.0),
            (0.0, 4.0),
            EnvelopeKind::EqualPower,
            16,
        );
        let (clash_score, clash_conf) = PairwiseCompatibilityEvaluator::evaluate_local_bass_compatibility(
            &tl_c,
            &tl_cs,
            (2.0, 6.0),
            (0.0, 4.0),
            EnvelopeKind::EqualPower,
            16,
        );

        assert!(unison_score >= 0.95, "Unison tonal bass should score high, got {unison_score}");
        assert!(unison_conf >= 0.70, "Measured tonal bass should have strong confidence, got {unison_conf}");
        assert!(clash_score <= 0.25, "Semitone bass clash should score low, got {clash_score}");
        assert!(clash_conf >= 0.70, "Measured clashing bass should have strong confidence, got {clash_conf}");
    }
}
