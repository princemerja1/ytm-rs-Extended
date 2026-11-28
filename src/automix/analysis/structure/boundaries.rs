//! Structural boundary candidates, beat-alignment, and transition confidence.

use crate::automix::analysis::rhythm::RhythmAnalysis;
use crate::automix::analysis::structure::similarity::BeatFeatureVector;
use crate::automix::analysis::vocals::VocalAnalysis;

/// Structural boundary transition type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum StructuralBoundaryKind {
    IntroToEndOfIntro,
    SectionChange,
    BuildUpToDrop,
    BreakdownStart,
    OutroStart,
    TrackEnd,
    AbruptCut,
    #[default]
    Generic,
}

/// A discrete structural transition boundary candidate.
#[derive(Clone, Debug, PartialEq)]
pub struct StructuralBoundary {
    /// Timestamp in seconds (snapped to beat/downbeat when available).
    pub timestamp_secs: f32,
    /// Nearest beat index from rhythmic intelligence, if aligned.
    pub nearest_beat_idx: Option<usize>,
    /// Nearest downbeat index (measure start), if aligned.
    pub nearest_downbeat_idx: Option<usize>,
    /// Classification of the structural transition.
    pub kind: StructuralBoundaryKind,
    /// Peak novelty curve amplitude at this boundary [0.0, 1.0].
    pub novelty_score: f32,
    /// Rhythmic metric alignment score (1.0 = on downbeat, 0.8 = on beat, 0.3 = off-grid).
    pub rhythmic_support: f32,
    /// Acoustic vocal shift correlation (1.0 = coincides with vocal entry/exit/phrase).
    pub vocal_support: f32,
    /// Energy change across boundary (`E_post - E_pre`), in [-1.0, 1.0].
    pub energy_delta: f32,
    /// Composite boundary confidence [0.0, 1.0].
    pub confidence: f32,
    /// Estimated timing uncertainty window in seconds (e.g. ±0.05s).
    pub uncertainty_window_secs: f32,
}

impl Default for StructuralBoundary {
    fn default() -> Self {
        Self {
            timestamp_secs: 0.0,
            nearest_beat_idx: None,
            nearest_downbeat_idx: None,
            kind: StructuralBoundaryKind::Generic,
            novelty_score: 0.5,
            rhythmic_support: 0.5,
            vocal_support: 0.5,
            energy_delta: 0.0,
            confidence: 0.5,
            uncertainty_window_secs: 0.1,
        }
    }
}

/// Boundary detector that refines novelty peaks and snaps to rhythmic and vocal grids.
pub struct StructuralBoundaryDetector;

impl StructuralBoundaryDetector {
    /// Refine candidate peak indices into rich `StructuralBoundary` events.
    pub fn refine_boundaries(
        peak_indices: &[usize],
        vectors: &[BeatFeatureVector],
        novelty: &[f32],
        track_duration_secs: f32,
        rhythm: Option<&RhythmAnalysis>,
        vocals: Option<&VocalAnalysis>,
    ) -> Vec<StructuralBoundary> {
        let mut boundaries = Vec::with_capacity(peak_indices.len() + 4);
        let window_start = vectors.first().map(|v| v.timestamp_secs).unwrap_or(0.0);
        let total_span_end = vectors
            .last()
            .map(|v| v.timestamp_secs + 0.5)
            .unwrap_or(track_duration_secs);
        let effective_full_dur = track_duration_secs.max(total_span_end);

        for &p_idx in peak_indices {
            if p_idx >= vectors.len() {
                continue;
            }

            let raw_time = vectors[p_idx].timestamp_secs;
            let nov_score = novelty.get(p_idx).copied().unwrap_or(0.5);

            // Compute energy delta
            let pre_idx = p_idx.saturating_sub(4);
            let post_idx = (p_idx + 4).min(vectors.len() - 1);
            let e_pre = vectors[pre_idx].energy;
            let e_post = vectors[post_idx].energy;
            let energy_delta = e_post - e_pre;

            // Align to rhythmic grid
            let (snapped_time, beat_idx, downbeat_idx, rhythmic_support, uncertainty) =
                Self::snap_to_rhythm(raw_time, rhythm);

            // Evaluate vocal alignment
            let vocal_support = Self::evaluate_vocal_support(snapped_time, vocals);

            // Determine boundary classification kind
            let kind = Self::classify_kind(
                snapped_time,
                energy_delta,
                window_start,
                effective_full_dur,
                vocals,
                vectors.get(p_idx).map(|v| v.energy).unwrap_or(0.0),
            );

            let confidence = (nov_score * 0.40 + rhythmic_support * 0.35 + vocal_support * 0.25)
                .clamp(0.20, 0.98);

            boundaries.push(StructuralBoundary {
                timestamp_secs: snapped_time,
                nearest_beat_idx: beat_idx,
                nearest_downbeat_idx: downbeat_idx,
                kind,
                novelty_score: nov_score,
                rhythmic_support,
                vocal_support,
                energy_delta,
                confidence,
                uncertainty_window_secs: uncertainty,
            });
        }

        // Deduplicate and sort by timestamp
        boundaries.sort_by(|a, b| a.timestamp_secs.partial_cmp(&b.timestamp_secs).unwrap_or(std::cmp::Ordering::Equal));
        boundaries.dedup_by(|a, b| (a.timestamp_secs - b.timestamp_secs).abs() < 1.0);

        boundaries
    }

    fn snap_to_rhythm(
        raw_time: f32,
        rhythm: Option<&RhythmAnalysis>,
    ) -> (f32, Option<usize>, Option<usize>, f32, f32) {
        if let Some(r) = rhythm {
            // First check downbeats (measure boundaries) within 200 ms
            let mut best_downbeat = None;
            let mut min_downbeat_diff = 0.20f32;

            for (idx, db) in r.downbeats.iter().enumerate() {
                let diff = (db.time_secs - raw_time).abs();
                if diff < min_downbeat_diff {
                    min_downbeat_diff = diff;
                    best_downbeat = Some((idx, db.time_secs));
                }
            }

            if let Some((db_idx, db_time)) = best_downbeat {
                // Find matching beat index
                let mut best_beat = None;
                for (b_idx, b) in r.beats.iter().enumerate() {
                    if (b.time_secs - db_time).abs() < 0.05 {
                        best_beat = Some(b_idx);
                        break;
                    }
                }
                return (db_time, best_beat, Some(db_idx), 1.0, 0.05);
            }

            // Check beats within 150 ms
            let mut best_beat = None;
            let mut min_beat_diff = 0.15f32;

            for (idx, b) in r.beats.iter().enumerate() {
                let diff = (b.time_secs - raw_time).abs();
                if diff < min_beat_diff {
                    min_beat_diff = diff;
                    best_beat = Some((idx, b.time_secs));
                }
            }

            if let Some((b_idx, b_time)) = best_beat {
                return (b_time, Some(b_idx), None, 0.85, 0.08);
            }
        }

        (raw_time, None, None, 0.35, 0.20)
    }

    #[allow(clippy::collapsible_if)]
    fn evaluate_vocal_support(time: f32, vocals: Option<&VocalAnalysis>) -> f32 {
        if let Some(v) = vocals {
            if let Some(ref entry) = v.first_entry {
                if (entry.timestamp_secs - time).abs() < 0.6 {
                    return 0.95;
                }
            }
            if let Some(ref exit) = v.final_exit {
                if (exit.timestamp_secs - time).abs() < 0.6 || (exit.decay_end_secs - time).abs() < 0.6 {
                    return 0.95;
                }
            }
            for phrase in &v.phrases {
                if (phrase.start_time_secs - time).abs() < 0.5 || (phrase.end_time_secs - time).abs() < 0.5 {
                    return 0.85;
                }
            }
            0.50
        } else {
            0.50
        }
    }

    #[allow(clippy::collapsible_if)]
    fn classify_kind(
        time: f32,
        energy_delta: f32,
        window_start: f32,
        effective_full_dur: f32,
        vocals: Option<&VocalAnalysis>,
        current_energy: f32,
    ) -> StructuralBoundaryKind {
        // Track intro transition (only valid when the analyzed window starts near track beginning)
        if window_start < 5.0 && time < effective_full_dur * 0.20 {
            if let Some(v) = vocals {
                if let Some(ref entry) = v.first_entry {
                    if (entry.timestamp_secs - time).abs() < 1.0 {
                        return StructuralBoundaryKind::IntroToEndOfIntro;
                    }
                }
            }
            if energy_delta > 0.15 {
                return StructuralBoundaryKind::IntroToEndOfIntro;
            }
        }

        // Track outro transition
        if effective_full_dur > 10.0 && time > effective_full_dur * 0.72 {
            if let Some(v) = vocals {
                if let Some(ref exit) = v.final_exit {
                    if (exit.timestamp_secs - time).abs() < 1.5 {
                        return StructuralBoundaryKind::OutroStart;
                    }
                }
            }
            if energy_delta < -0.15 {
                return StructuralBoundaryKind::OutroStart;
            }
        }

        // Drop / Build-Up
        if energy_delta > 0.25 {
            return StructuralBoundaryKind::BuildUpToDrop;
        }

        // Breakdown
        if energy_delta < -0.25 {
            return StructuralBoundaryKind::BreakdownStart;
        }

        // Abrupt cut to silence
        if current_energy < 1e-3 {
            return StructuralBoundaryKind::AbruptCut;
        }

        StructuralBoundaryKind::SectionChange
    }
}
