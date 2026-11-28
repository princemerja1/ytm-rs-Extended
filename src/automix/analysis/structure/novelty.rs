//! Multi-feature structural novelty curve extraction and peak detection.

use crate::automix::analysis::structure::similarity::BeatFeatureVector;

/// Structural novelty curve generator.
pub struct StructuralNovelty;

impl StructuralNovelty {
    /// Compute bounded multi-feature structural novelty curve from beat vectors.
    ///
    /// Kernel radius `l` specifies the checkerboard half-width in beats (default 4 beats = 1 bar).
    pub fn compute_novelty_curve(vectors: &[BeatFeatureVector], l: usize) -> Vec<f32> {
        let n = vectors.len();
        if n == 0 {
            return Vec::new();
        }
        if n < l * 2 {
            return vec![0.0; n];
        }

        let mut novelty = vec![0.0f32; n];
        let norm_factor = (2 * l * l) as f32;

        for i in l..(n - l) {
            // 1. Foote checkerboard kernel on local similarity
            let mut checkerboard_sum = 0.0f32;
            let mut e_pre = 0.0f32;
            let mut e_post = 0.0f32;
            let mut v_pre = 0.0f32;
            let mut v_post = 0.0f32;

            for u in 0..l {
                e_pre += vectors[i - l + u].energy;
                v_pre += vectors[i - l + u].vocal_presence;
            }
            for v in 0..l {
                e_post += vectors[i + v].energy;
                v_post += vectors[i + v].vocal_presence;
            }

            e_pre /= l as f32;
            e_post /= l as f32;
            v_pre /= l as f32;
            v_post /= l as f32;

            for u in 0..(2 * l) {
                let iu = i + u - l;
                let sign_u = if u < l { -1.0f32 } else { 1.0f32 };

                for v in 0..(2 * l) {
                    let iv = i + v - l;
                    let sign_v = if v < l { -1.0f32 } else { 1.0f32 };
                    let kernel_weight = sign_u * sign_v;

                    let sim = vectors[iu].similarity(&vectors[iv]);
                    checkerboard_sum += kernel_weight * sim;
                }
            }

            let foote_nov = (checkerboard_sum / norm_factor).clamp(0.0, 1.0);
            let energy_delta = (e_post - e_pre).abs().clamp(0.0, 1.0);
            let vocal_delta = (v_post - v_pre).abs().clamp(0.0, 1.0);

            let combined = foote_nov * 0.60 + energy_delta * 0.25 + vocal_delta * 0.15;
            novelty[i] = combined.clamp(0.0, 1.0);
        }

        novelty
    }

    /// Detect prominent novelty peaks representing structural transition candidates.
    ///
    /// Requires minimum distance of `min_distance_beats` (e.g. 8 beats = 2 bars)
    /// and prominence above local threshold.
    #[allow(clippy::needless_range_loop)]
    pub fn find_peaks(novelty: &[f32], min_distance_beats: usize, threshold: f32) -> Vec<usize> {
        if novelty.len() < 3 {
            return Vec::new();
        }

        let mut candidate_peaks = Vec::new();
        let n = novelty.len();

        for i in 1..n - 1 {
            let val = novelty[i];
            if val >= threshold && val > novelty[i - 1] && val >= novelty[i + 1] {
                candidate_peaks.push((i, val));
            }
        }

        // Filter by minimum peak distance using greedy non-maximum suppression
        let mut filtered_peaks = Vec::new();
        candidate_peaks.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

        let mut taken = vec![false; n];
        for (idx, _) in candidate_peaks {
            if !taken[idx] {
                filtered_peaks.push(idx);
                let start = idx.saturating_sub(min_distance_beats);
                let end = (idx + min_distance_beats).min(n - 1);
                for k in start..=end {
                    taken[k] = true;
                }
            }
        }

        filtered_peaks.sort_unstable();
        filtered_peaks
    }
}
