//! Beat-synchronous feature representation and bounded self-similarity matrix calculation.

use crate::automix::analysis::rhythm::RhythmAnalysis;
use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::analysis::vocals::VocalAnalysis;

/// Beat-synchronous or time-grid feature vector.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BeatFeatureVector {
    pub timestamp_secs: f32,
    pub beat_index: usize,
    pub chroma: [f32; 12],
    pub energy: f32,
    pub bass_ratio: f32,
    pub vocal_presence: f32,
}

impl BeatFeatureVector {
    /// Calculate similarity between two beat vectors in [0.0, 1.0].
    pub fn similarity(&self, other: &Self) -> f32 {
        let chroma_sim = BoundedSelfSimilarity::cosine_similarity(&self.chroma, &other.chroma);
        let energy_diff = (self.energy - other.energy).abs();
        let max_e = self.energy.max(other.energy).max(1e-4);
        let energy_sim = (1.0 - (energy_diff / max_e)).clamp(0.0, 1.0);

        let vocal_sim = 1.0 - (self.vocal_presence - other.vocal_presence).abs();

        (chroma_sim * 0.60 + energy_sim * 0.25 + vocal_sim * 0.15).clamp(0.0, 1.0)
    }
}

/// Bounded self-similarity provider operating on beat units to avoid O(N^2) frame allocation.
pub struct BoundedSelfSimilarity;

impl BoundedSelfSimilarity {
    /// Compute cosine similarity between two 12-dimensional chroma vectors.
    #[allow(clippy::needless_range_loop)]
    pub fn cosine_similarity(a: &[f32; 12], b: &[f32; 12]) -> f32 {
        let mut dot = 0.0f32;
        let mut norm_a = 0.0f32;
        let mut norm_b = 0.0f32;

        for k in 0..12 {
            dot += a[k] * b[k];
            norm_a += a[k] * a[k];
            norm_b += b[k] * b[k];
        }

        let denom = (norm_a * norm_b).sqrt();
        if denom > 1e-6 {
            (dot / denom).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Extract beat-synchronous or downsampled regular-grid feature vectors.
    #[allow(clippy::collapsible_if)]
    pub fn extract_vectors(
        timeline: &FeatureTimeline,
        rhythm: Option<&RhythmAnalysis>,
        vocals: Option<&VocalAnalysis>,
    ) -> Vec<BeatFeatureVector> {
        let frames = timeline.frames();
        if frames.is_empty() {
            return Vec::new();
        }

        // 1. Determine grid intervals (beats if available, otherwise 0.5s grid)
        if let Some(rhythm_data) = rhythm {
            if !rhythm_data.beats.is_empty() {
                let mut vectors = Vec::with_capacity(rhythm_data.beats.len());
                let n_beats = rhythm_data.beats.len();

                for (idx, beat) in rhythm_data.beats.iter().enumerate() {
                    let start_t = beat.time_secs;
                    let end_t = if idx + 1 < n_beats {
                        rhythm_data.beats[idx + 1].time_secs
                    } else {
                        start_t + 0.5
                    };

                    let slice = timeline.frame_slice(start_t, end_t);
                    let vec = Self::pool_slice(slice, start_t, idx, vocals);
                    vectors.push(vec);
                }

                return vectors;
            }
        }

        // Fallback: Uniform 0.5s grid anchored to the analyzed span [a_start, a_end]
        let a_start = timeline.analyzed_start_secs();
        let a_end = timeline.analyzed_end_secs();
        let span_dur = (a_end - a_start).max(0.0);
        if span_dur <= 0.0 {
            return Vec::new();
        }
        let step = 0.5f32;
        let n_steps = (span_dur / step).ceil() as usize;
        let mut vectors = Vec::with_capacity(n_steps);

        for idx in 0..n_steps {
            let start_t = a_start + idx as f32 * step;
            let end_t = (start_t + step).min(a_end);
            let slice = timeline.frame_slice(start_t, end_t);
            let vec = Self::pool_slice(slice, start_t, idx, vocals);
            vectors.push(vec);
        }

        vectors
    }

    fn pool_slice(
        slice: &[crate::automix::analysis::timeline::FeatureFrame],
        start_t: f32,
        idx: usize,
        vocals: Option<&VocalAnalysis>,
    ) -> BeatFeatureVector {
        if slice.is_empty() {
            return BeatFeatureVector {
                timestamp_secs: start_t,
                beat_index: idx,
                chroma: [0.0; 12],
                energy: 0.0,
                bass_ratio: 0.0,
                vocal_presence: 0.0,
            };
        }

        let mut chroma_sum = [0.0f32; 12];
        let mut energy_sum = 0.0f32;
        let mut bass_sum = 0.0f32;

        for f in slice {
            for (k, val) in f.chroma.values.iter().enumerate() {
                chroma_sum[k] += val;
            }
            energy_sum += f.rms;
            bass_sum += f.bass_ratio;
        }

        let count = slice.len() as f32;
        for c in &mut chroma_sum {
            *c /= count;
        }

        let vocal_presence = if let Some(v) = vocals {
            let mut vocal_count = 0usize;
            let start_time = slice.first().map(|f| f.timestamp_secs).unwrap_or(start_t);
            let end_time = slice.last().map(|f| f.timestamp_secs).unwrap_or(start_t);

            for vf in &v.frames {
                if vf.timestamp_secs >= start_time && vf.timestamp_secs <= end_time && vf.state.is_vocal() {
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

        BeatFeatureVector {
            timestamp_secs: start_t,
            beat_index: idx,
            chroma: chroma_sum,
            energy: energy_sum / count,
            bass_ratio: bass_sum / count,
            vocal_presence,
        }
    }
}
