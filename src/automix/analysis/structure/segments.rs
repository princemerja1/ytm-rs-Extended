//! Musical structural segment representations and section classification.

use crate::automix::analysis::structure::boundaries::StructuralBoundary;
use crate::automix::analysis::structure::similarity::BeatFeatureVector;
use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::analysis::vocals::VocalAnalysis;

/// Musical section categorization.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum SegmentKind {
    Intro,
    InstrumentalBed,
    VocalActive,
    BuildUp,
    HighEnergy,
    Breakdown,
    Drop,
    RepeatedSection,
    Outro,
    FadeEnding,
    AbruptEnding,
    Silence,
    #[default]
    Unknown,
}

/// A continuous structural segment of a musical track.
#[derive(Clone, Debug, PartialEq)]
pub struct StructuralSegment {
    /// Categorized musical role of this segment.
    pub kind: SegmentKind,
    /// Start timestamp in seconds.
    pub start_time_secs: f32,
    /// End timestamp in seconds.
    pub end_time_secs: f32,
    /// Duration in seconds (`end_time_secs - start_time_secs`).
    pub duration_secs: f32,
    /// Starting beat index, if aligned to rhythm.
    pub start_beat_idx: Option<usize>,
    /// Ending beat index, if aligned to rhythm.
    pub end_beat_idx: Option<usize>,
    /// Average normalized RMS energy [0.0, 1.0].
    pub energy_level: f32,
    /// Proportion of frames with active vocals in [0.0, 1.0].
    pub vocal_density: f32,
    /// Whether this segment structurally repeats an earlier section.
    pub is_repeated: bool,
    /// Classification confidence score [0.0, 1.0].
    pub confidence: f32,
}

impl Default for StructuralSegment {
    fn default() -> Self {
        Self {
            kind: SegmentKind::Unknown,
            start_time_secs: 0.0,
            end_time_secs: 0.0,
            duration_secs: 0.0,
            start_beat_idx: None,
            end_beat_idx: None,
            energy_level: 0.0,
            vocal_density: 0.0,
            is_repeated: false,
            confidence: 0.5,
        }
    }
}

/// Segment classifier converting boundary markers and feature vectors into musical sections.
pub struct StructuralSegmentClassifier;

impl StructuralSegmentClassifier {
    /// Classify segments across the entire track from boundaries and feature vectors.
    pub fn classify_segments(
        boundaries: &[StructuralBoundary],
        vectors: &[BeatFeatureVector],
        timeline: &FeatureTimeline,
        vocals: Option<&VocalAnalysis>,
    ) -> Vec<StructuralSegment> {
        let analyzed_start = timeline.analyzed_start_secs();
        let analyzed_end = timeline.analyzed_end_secs();
        let total_duration = (analyzed_end - analyzed_start).max(0.0);
        if total_duration <= 0.0 {
            return Vec::new();
        }
        let effective_track_dur = timeline
            .source_duration_secs()
            .unwrap_or(analyzed_end)
            .max(analyzed_end);

        // Collect section division timestamps in absolute source time
        let mut split_times = Vec::with_capacity(boundaries.len() + 2);
        split_times.push(analyzed_start);
        for b in boundaries {
            if b.timestamp_secs > analyzed_start + 0.5 && b.timestamp_secs < analyzed_end - 0.5 {
                split_times.push(b.timestamp_secs);
            }
        }
        split_times.push(analyzed_end);
        split_times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        split_times.dedup_by(|a, b| (*a - *b).abs() < 0.5);

        let mut segments = Vec::with_capacity(split_times.len().saturating_sub(1));
        let num_splits = split_times.len();

        for i in 0..num_splits.saturating_sub(1) {
            let start_t = split_times[i];
            let end_t = split_times[i + 1];
            let dur = (end_t - start_t).max(0.0);

            // Calculate energy and vocal density for this segment
            let slice = timeline.frame_slice(start_t, end_t);
            let mut energy_sum = 0.0f32;
            for f in slice {
                energy_sum += f.rms;
            }
            let avg_energy = if !slice.is_empty() {
                energy_sum / slice.len() as f32
            } else {
                0.0
            };

            let vocal_density = if let Some(v) = vocals {
                let mut vocal_count = 0usize;
                for vf in &v.frames {
                    if vf.timestamp_secs >= start_t && vf.timestamp_secs <= end_t && vf.state.is_vocal() {
                        vocal_count += 1;
                    }
                }
                if !v.frames.is_empty() {
                    (vocal_count as f32 / slice.len().max(1) as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                }
            } else {
                0.0
            };

            // Locate beat indices
            let start_beat = vectors.iter().position(|v| (v.timestamp_secs - start_t).abs() < 0.3);
            let end_beat = vectors.iter().rposition(|v| (v.timestamp_secs - end_t).abs() < 0.3);

            let is_first = i == 0;
            let is_last = i == num_splits - 2;

            let kind = Self::classify_single(
                is_first,
                is_last,
                analyzed_start,
                start_t,
                end_t,
                effective_track_dur,
                avg_energy,
                vocal_density,
                vocals,
            );

            // Evidence-based confidence from supporting boundary confidence and duration stability
            let edge_conf = boundaries
                .iter()
                .filter(|b| (b.timestamp_secs - start_t).abs() < 1.0 || (b.timestamp_secs - end_t).abs() < 1.0)
                .map(|b| b.confidence)
                .fold(0.0f32, f32::max);
            let seg_conf = if matches!(kind, SegmentKind::Unknown) {
                (0.35 + edge_conf * 0.25).clamp(0.25, 0.60)
            } else {
                let dur_factor = (dur / 6.0).clamp(0.3, 1.0);
                (0.40 + edge_conf * 0.40 + dur_factor * 0.15).clamp(0.30, 0.92)
            };

            segments.push(StructuralSegment {
                kind,
                start_time_secs: start_t,
                end_time_secs: end_t,
                duration_secs: dur,
                start_beat_idx: start_beat,
                end_beat_idx: end_beat,
                energy_level: avg_energy,
                vocal_density,
                is_repeated: false,
                confidence: seg_conf,
            });
        }

        // Check for repeated sections based on chroma similarity
        Self::mark_repeated_sections(&mut segments, vectors);

        segments
    }

    #[allow(clippy::too_many_arguments, clippy::collapsible_if)]
    fn classify_single(
        is_first: bool,
        is_last: bool,
        analyzed_start: f32,
        start_t: f32,
        end_t: f32,
        effective_track_dur: f32,
        energy: f32,
        vocal_density: f32,
        vocals: Option<&VocalAnalysis>,
    ) -> SegmentKind {
        if energy < 1e-3 {
            return SegmentKind::Silence;
        }

        if is_first && analyzed_start < 5.0 {
            if let Some(v) = vocals {
                if let Some(ref entry) = v.first_entry {
                    if end_t <= entry.timestamp_secs + 0.5 {
                        return SegmentKind::Intro;
                    }
                }
            }
            if start_t < effective_track_dur * 0.15 && energy < 0.50 {
                return SegmentKind::Intro;
            }
        }

        if is_last {
            if let Some(v) = vocals {
                if let Some(ref exit) = v.final_exit {
                    if start_t >= exit.timestamp_secs - 0.5 {
                        return SegmentKind::Outro;
                    }
                }
            }
            if end_t > effective_track_dur * 0.80 {
                return SegmentKind::Outro;
            }
        }

        // High energy vs Breakdown vs Vocal
        if energy > 0.45 && vocal_density < 0.20 {
            SegmentKind::HighEnergy
        } else if energy < 0.20 && vocal_density < 0.15 {
            SegmentKind::Breakdown
        } else if vocal_density >= 0.35 {
            SegmentKind::VocalActive
        } else if vocal_density <= 0.15 {
            SegmentKind::InstrumentalBed
        } else {
            SegmentKind::Unknown
        }
    }

    fn mark_repeated_sections(segments: &mut [StructuralSegment], vectors: &[BeatFeatureVector]) {
        let n = segments.len();
        if n < 3 || vectors.is_empty() {
            return;
        }

        // Compare non-adjacent middle segments across the track (excluding Intro and Outro)
        for i in 0..n {
            if matches!(segments[i].kind, SegmentKind::Intro | SegmentKind::Outro | SegmentKind::Silence) {
                continue;
            }
            for j in (i + 2)..n {
                if matches!(segments[j].kind, SegmentKind::Intro | SegmentKind::Outro | SegmentKind::Silence) {
                    continue;
                }
                if segments[i].duration_secs >= 3.0 && segments[j].duration_secs >= 3.0 {
                    let sim = Self::segment_chroma_similarity(
                        segments[i].start_time_secs,
                        segments[i].end_time_secs,
                        segments[j].start_time_secs,
                        segments[j].end_time_secs,
                        vectors,
                    );
                    if sim > 0.80 {
                        segments[j].is_repeated = true;
                        segments[j].kind = SegmentKind::RepeatedSection;
                    }
                }
            }
        }
    }

    #[allow(clippy::needless_range_loop)]
    fn segment_chroma_similarity(
        s1: f32,
        e1: f32,
        s2: f32,
        e2: f32,
        vectors: &[BeatFeatureVector],
    ) -> f32 {
        let mut chroma1 = [0.0f32; 12];
        let mut c1_count = 0.0f32;
        let mut chroma2 = [0.0f32; 12];
        let mut c2_count = 0.0f32;

        for v in vectors {
            if v.timestamp_secs >= s1 && v.timestamp_secs <= e1 {
                for k in 0..12 {
                    chroma1[k] += v.chroma[k];
                }
                c1_count += 1.0;
            } else if v.timestamp_secs >= s2 && v.timestamp_secs <= e2 {
                for k in 0..12 {
                    chroma2[k] += v.chroma[k];
                }
                c2_count += 1.0;
            }
        }

        if c1_count > 0.0 && c2_count > 0.0 {
            for k in 0..12 {
                chroma1[k] /= c1_count;
                chroma2[k] /= c2_count;
            }
            crate::automix::analysis::structure::similarity::BoundedSelfSimilarity::cosine_similarity(&chroma1, &chroma2)
        } else {
            0.0
        }
    }
}
