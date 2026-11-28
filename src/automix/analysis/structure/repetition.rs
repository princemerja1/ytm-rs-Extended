//! Arbitrary-N repetition-family detection, musical redundancy/importance estimation,
//! future-content protection, and incoming intro importance modeling (Phase 6.3).
//!
//! Operates on bounded compact structural fingerprints (`CompactStructuralContext`) plus
//! optional `FeatureTimeline` and `VocalAnalysis` detail in strictly bounded $O(N \cdot W)$
//! complexity without retaining full-track PCM or full-resolution spectrograms.

use std::cmp::Ordering;

use crate::automix::analysis::structure::fingerprints::{CompactStructuralContext, StructuralFingerprint};
use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::analysis::vocals::VocalAnalysis;

/// Bounded maximum number of distinct repetition families tracked per track (guarantees $O(N \cdot W)$).
const MAX_REPETITION_FAMILIES: usize = 64;
/// Number of resampled phase-aligned contour bins per candidate section (handles variable durations).
const CONTOUR_BINS: usize = 4;
/// Composite similarity threshold required to cluster two sections into the same family.
const FAMILY_SIMILARITY_THRESHOLD: f32 = 0.72;
/// Slight transposition penalty applied when matching key-modulated (±1 or ±2 semitone) repetitions.
const KEY_MODULATION_PENALTY: f32 = 0.04;
/// Minimum chroma improvement over unshifted match to classify a repetition as key-modulated.
const KEY_MODULATION_MIN_GAIN: f32 = 0.12;
/// Minimum shifted chroma similarity required to accept a key-modulated match.
const KEY_MODULATION_MIN_CHROMA: f32 = 0.78;
/// Silence threshold for leading dead-air detection (-55 dBFS).
const LEADING_SILENCE_DB: f32 = -55.0;
/// Linear RMS equivalent of -55 dBFS (~1.778e-3).
const LEADING_SILENCE_RMS: f32 = 1.78e-3;
/// Leading window analyzed for intro importance modeling (0..45 s).
const INTRO_ANALYSIS_WINDOW_SECS: f32 = 45.0;

/// Semantic role classification for a detected repetition family (acoustic/musical similarity, not lyrics).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum RepetitionSectionKind {
    ChorusLike,
    VerseLike,
    HookLike,
    InstrumentalLoop,
    FadeOutRepetition,
    BridgeOrUnique,
    Intro,
    Outro,
    #[default]
    Unknown,
}

/// A single occurrence within a repetition family, preserving explicit partial-coverage honesty.
#[derive(Clone, Debug, PartialEq)]
pub struct RepetitionOccurrence {
    pub section_id: u32,
    pub family_id: u32,
    pub start_secs: f32,
    pub end_secs: f32,
    /// 1-based occurrence index within `family_id` across known coverage.
    pub occurrence_index: u32,
    /// Number of occurrences detected within the currently analyzed coverage (NOT claimed as full-track total when coverage < 1.0).
    pub known_occurrence_count: u32,
    /// Fraction [0.0, 1.0] of the track covered when this count was determined.
    pub coverage_completeness: f32,
    /// Multi-descriptor acoustic similarity confidence against family exemplar [0.0, 1.0].
    pub similarity_confidence: f32,
    /// Acoustic variation magnitude relative to earlier occurrences [0.0, 1.0].
    pub variation_score: f32,
    /// Arrangement/energy/transposition lift relative to prior occurrences (detects climactic final chorus).
    pub arrangement_lift: f32,
    /// Estimated musical importance [0.0, 1.0] (high for first occurrence, bridges, solos, climaxes).
    pub musical_importance: f32,
    /// Conservative redundancy likelihood [0.0, 1.0] (high only for genuinely redundant later repetitions with low future unique risk).
    pub redundancy_likelihood: f32,
    /// Risk [0.0, 1.0] that exiting here would skip unique or important later musical content (or unanalyzed future audio).
    pub future_unique_content_risk: f32,
    /// Whether this occurrence is key-modulated relative to the family's first occurrence.
    pub is_key_modulated: bool,
}

impl RepetitionOccurrence {
    #[inline]
    pub fn duration_secs(&self) -> f32 {
        (self.end_secs - self.start_secs).max(0.0)
    }
}

/// A repetition family grouping arbitrarily many (`1..N`) musically similar occurrences.
#[derive(Clone, Debug, PartialEq)]
pub struct RepetitionFamily {
    pub family_id: u32,
    pub kind: RepetitionSectionKind,
    pub occurrences: Vec<RepetitionOccurrence>,
    pub representative_duration_secs: f32,
    pub is_key_modulated: bool,
    pub average_similarity: f32,
}

/// Classification of an incoming track entry candidate point.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum IncomingEntryKind {
    #[default]
    TrackStart,
    AfterLeadingSilence,
    FirstMeaningfulOnset,
    IntroPhraseBoundary,
    PreVocalDownbeat,
    PreVerseBuildup,
    AfterRedundantIntro,
}

impl IncomingEntryKind {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::TrackStart => "TrackStart",
            Self::AfterLeadingSilence => "AfterLeadingSilence",
            Self::FirstMeaningfulOnset => "FirstMeaningfulOnset",
            Self::IntroPhraseBoundary => "IntroPhraseBoundary",
            Self::PreVocalDownbeat => "PreVocalDownbeat",
            Self::PreVerseBuildup => "PreVerseBuildup",
            Self::AfterRedundantIntro => "AfterRedundantIntro",
        }
    }

    const fn sort_rank(&self) -> u8 {
        match self {
            Self::TrackStart => 0,
            Self::AfterLeadingSilence => 1,
            Self::FirstMeaningfulOnset => 2,
            Self::IntroPhraseBoundary => 3,
            Self::PreVerseBuildup => 4,
            Self::PreVocalDownbeat => 5,
            Self::AfterRedundantIntro => 6,
        }
    }
}

/// A candidate musical entry timestamp on an incoming track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IncomingEntryPoint {
    pub timestamp_secs: f32,
    pub kind: IncomingEntryKind,
    pub preserves_important_intro: bool,
    pub confidence: f32,
}

/// Acoustic importance assessment of an incoming track's introduction.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct IntroImportanceEstimate {
    pub leading_silence_secs: f32,
    pub first_meaningful_onset_secs: f32,
    pub intro_end_secs: f32,
    pub motif_distinctiveness: f32,
    pub harmonic_development: f32,
    pub structural_buildup: f32,
    pub low_info_redundancy: f32,
    /// Composite intro importance [0.0, 1.0]. High values (>= 0.55) protect the intro from being skipped.
    pub importance_score: f32,
    pub confidence: f32,
    pub recommended_entry_candidates: Vec<IncomingEntryPoint>,
}

/// Complete repetition-family and intro-importance analysis output.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepetitionAnalysis {
    pub families: Vec<RepetitionFamily>,
    pub intro_importance: IntroImportanceEstimate,
    pub coverage_completeness: f32,
    pub overall_confidence: f32,
}

impl RepetitionAnalysis {
    pub fn memory_footprint_bytes(&self) -> usize {
        let fam_bytes: usize = self
            .families
            .iter()
            .map(|f| {
                std::mem::size_of::<RepetitionFamily>()
                    + f.occurrences.capacity() * std::mem::size_of::<RepetitionOccurrence>()
            })
            .sum();
        std::mem::size_of::<Self>()
            + fam_bytes
            + self.intro_importance.recommended_entry_candidates.capacity() * std::mem::size_of::<IncomingEntryPoint>()
    }

    /// Return all occurrences across all families sorted by `start_secs`.
    pub fn all_occurrences(&self) -> Vec<&RepetitionOccurrence> {
        let mut out: Vec<&RepetitionOccurrence> = self.families.iter().flat_map(|f| f.occurrences.iter()).collect();
        out.sort_by(|a, b| a.start_secs.partial_cmp(&b.start_secs).unwrap_or(Ordering::Equal));
        out
    }

    /// Find the occurrence covering `time_secs`, if any.
    pub fn occurrence_at(&self, time_secs: f32) -> Option<(&RepetitionFamily, &RepetitionOccurrence)> {
        for fam in &self.families {
            for occ in &fam.occurrences {
                if time_secs >= occ.start_secs - 0.25 && time_secs <= occ.end_secs + 0.25 {
                    return Some((fam, occ));
                }
            }
        }
        None
    }
}

/// Compact multi-descriptor summary of a candidate phrase/section for bounded $O(N \cdot W)$ comparison.
#[derive(Clone, Debug)]
struct SectionDescriptor {
    section_id: u32,
    fp_start_idx: usize,
    fp_end_idx: usize,
    start_secs: f32,
    end_secs: f32,
    mean_chroma: [f32; 12],
    has_tonal_chroma: bool,
    contour_chroma: [[f32; 12]; CONTOUR_BINS],
    contour_bass_pc: [Option<u8>; CONTOUR_BINS],
    contour_dom_pc: [Option<u8>; CONTOUR_BINS],
    contour_bass_ratio: [f32; CONTOUR_BINS],
    mean_bass_ratio: f32,
    contour_vocal: [f32; CONTOUR_BINS],
    mean_vocal: f32,
    mean_centroid: f32,
    contour_centroid: [f32; CONTOUR_BINS],
    mean_flatness: f32,
    contour_onset: [f32; CONTOUR_BINS],
    mean_onset: f32,
    contour_rms: [f32; CONTOUR_BINS],
    mean_rms: f32,
    mean_loudness_db: f32,
    is_fading_internally: bool,
    mean_confidence: f32,
}

impl SectionDescriptor {
    #[inline]
    fn duration_secs(&self) -> f32 {
        (self.end_secs - self.start_secs).max(0.0)
    }

    #[inline]
    fn block_count(&self) -> usize {
        self.fp_end_idx.saturating_sub(self.fp_start_idx)
    }

    fn from_slice(section_id: u32, fps: &[StructuralFingerprint], start_idx: usize, end_idx: usize) -> Self {
        let slice = &fps[start_idx..end_idx];
        let n = slice.len().max(1) as f32;
        let start_secs = slice.first().map_or(0.0, |f| f.start_secs);
        let end_secs = slice.last().map_or(start_secs, |f| f.end_secs);

        let mut mean_chroma = [0.0f32; 12];
        let mut bass_sum = 0.0f32;
        let mut vocal_sum = 0.0f32;
        let mut cent_sum = 0.0f32;
        let mut flat_sum = 0.0f32;
        let mut onset_sum = 0.0f32;
        let mut rms_sum = 0.0f32;
        let mut loud_sum = 0.0f32;
        let mut conf_sum = 0.0f32;

        for f in slice {
            for (k, &v) in f.chroma.iter().enumerate() {
                mean_chroma[k] += v;
            }
            bass_sum += f.bass_ratio;
            vocal_sum += f.vocal_prob;
            cent_sum += f.spectral_centroid_norm;
            flat_sum += f.spectral_flatness;
            onset_sum += f.onset_density;
            rms_sum += f.rms;
            loud_sum += f.loudness_db;
            conf_sum += f.confidence;
        }

        let has_tonal_chroma = normalize_chroma_in_place(&mut mean_chroma);

        // Resample temporal contours into CONTOUR_BINS phase-aligned bins
        let mut contour_chroma = [[0.0f32; 12]; CONTOUR_BINS];
        let mut contour_bass_pc = [None; CONTOUR_BINS];
        let mut contour_dom_pc = [None; CONTOUR_BINS];
        let mut contour_bass_ratio = [0.0f32; CONTOUR_BINS];
        let mut contour_vocal = [0.0f32; CONTOUR_BINS];
        let mut contour_centroid = [0.0f32; CONTOUR_BINS];
        let mut contour_onset = [0.0f32; CONTOUR_BINS];
        let mut contour_rms = [0.0f32; CONTOUR_BINS];

        let len = slice.len();
        for b in 0..CONTOUR_BINS {
            let b_start = (b * len) / CONTOUR_BINS;
            let b_end = (((b + 1) * len) / CONTOUR_BINS).max(b_start + 1).min(len);
            let sub = &slice[b_start..b_end];
            let sub_n = sub.len().max(1) as f32;
            let mut pc_votes = [0.0f32; 12];

            for f in sub {
                for (k, &v) in f.chroma.iter().enumerate() {
                    contour_chroma[b][k] += v;
                }
                if let Some(pc) = f.bass_pc {
                    pc_votes[(pc as usize) % 12] += f.confidence.max(0.25);
                }
                contour_bass_ratio[b] += f.bass_ratio;
                contour_vocal[b] += f.vocal_prob;
                contour_centroid[b] += f.spectral_centroid_norm;
                contour_onset[b] += f.onset_density;
                contour_rms[b] += f.rms;
            }

            let bin_tonal = normalize_chroma_in_place(&mut contour_chroma[b]);
            if bin_tonal {
                contour_dom_pc[b] = dominant_pitch_class(&contour_chroma[b]);
            }
            contour_bass_pc[b] = pc_votes
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(Ordering::Equal))
                .filter(|&(_, &w)| w > 0.1)
                .map(|(idx, _)| idx as u8);

            contour_bass_ratio[b] /= sub_n;
            contour_vocal[b] /= sub_n;
            contour_centroid[b] /= sub_n;
            contour_onset[b] /= sub_n;
            contour_rms[b] /= sub_n;
        }

        let first_half_rms = (contour_rms[0] + contour_rms[1]) * 0.5;
        let second_half_rms = (contour_rms[2] + contour_rms[3]) * 0.5;
        let is_fading_internally = len >= 2 && first_half_rms > 0.02 && second_half_rms < first_half_rms * 0.80;

        Self {
            section_id,
            fp_start_idx: start_idx,
            fp_end_idx: end_idx,
            start_secs,
            end_secs,
            mean_chroma,
            has_tonal_chroma,
            contour_chroma,
            contour_bass_pc,
            contour_dom_pc,
            contour_bass_ratio,
            mean_bass_ratio: (bass_sum / n).clamp(0.0, 1.0),
            contour_vocal,
            mean_vocal: (vocal_sum / n).clamp(0.0, 1.0),
            mean_centroid: (cent_sum / n).clamp(0.0, 1.0),
            contour_centroid,
            mean_flatness: (flat_sum / n).clamp(0.0, 1.0),
            contour_onset,
            mean_onset: (onset_sum / n).max(0.0),
            contour_rms,
            mean_rms: (rms_sum / n).max(0.0),
            mean_loudness_db: (loud_sum / n).clamp(-96.0, 0.0),
            is_fading_internally,
            mean_confidence: (conf_sum / n).clamp(0.0, 1.0),
        }
    }
}

/// Multi-descriptor similarity breakdown between an exemplar and a candidate section.
#[derive(Clone, Copy, Debug)]
struct SimilarityMatch {
    composite: f32,
    is_key_modulated: bool,
    passes_gates: bool,
}

/// Internal accumulator for a repetition family during bounded clustering.
struct FamilyCluster {
    family_id: u32,
    exemplar: SectionDescriptor,
    members: Vec<(SectionDescriptor, f32, bool)>, // (descriptor, similarity_to_exemplar, is_key_modulated)
}

/// Analyzer detecting arbitrary-N repetition families, redundancy, future-content risk, and intro importance.
pub struct RepetitionAnalyzer;

impl RepetitionAnalyzer {
    /// Analyze compact structural fingerprints and optional timeline/vocal detail.
    pub fn analyze(
        context: &CompactStructuralContext,
        timeline: Option<&FeatureTimeline>,
        vocals: Option<&VocalAnalysis>,
    ) -> RepetitionAnalysis {
        let coverage_completeness = context.coverage_ratio.clamp(0.0, 1.0);
        let fps = &context.fingerprints;

        if fps.is_empty() {
            let intro_importance = Self::estimate_intro_importance(fps, &[], timeline, vocals);
            return RepetitionAnalysis {
                families: Vec::new(),
                intro_importance,
                coverage_completeness,
                overall_confidence: (context.confidence * 0.25).clamp(0.0, 1.0),
            };
        }

        // 1. Segment fingerprints into candidate phrases/sections in O(N)
        let raw_spans = Self::segment_candidate_spans(fps);

        // 2. Build section descriptors & split back-to-back multi-occurrence spans guided by established exemplars
        let clusters = Self::cluster_into_families(fps, &raw_spans);

        // 3. Determine track-wide energy reference and total track duration
        let total_dur = Self::effective_total_duration(context);
        let (track_mean_rms, track_max_rms) = Self::track_energy_stats(fps);

        // 4. Build families with importance, arrangement lift, and conservative base redundancy
        let mut families = Self::build_families(&clusters, coverage_completeness, total_dur, track_mean_rms, track_max_rms);

        // 5. Apply future-content protection across all occurrences (Section 10.3)
        Self::apply_future_content_protection(&mut families, context, total_dur);

        // 6. Compute incoming intro importance & ordered entry candidates (Sections 11.2-11.3)
        let intro_boundaries: Vec<f32> = families
            .iter()
            .flat_map(|f| f.occurrences.iter().map(|o| o.start_secs))
            .filter(|&t| t > 2.0 && t <= INTRO_ANALYSIS_WINDOW_SECS)
            .collect();
        let intro_importance = Self::estimate_intro_importance(fps, &intro_boundaries, timeline, vocals);

        // 7. Compute honest overall confidence scaled by coverage completeness
        let mean_fp_conf = fps.iter().map(|f| f.confidence).sum::<f32>() / fps.len() as f32;
        let base_conf = if context.confidence > 0.0 {
            0.5 * context.confidence + 0.5 * mean_fp_conf
        } else {
            mean_fp_conf
        };
        let overall_confidence = (base_conf * (0.25 + 0.75 * coverage_completeness)).clamp(0.0, 1.0);

        RepetitionAnalysis {
            families,
            intro_importance,
            coverage_completeness,
            overall_confidence,
        }
    }

    /// Segment ordered fingerprints into candidate non-silent musical phrase spans `[start_idx, end_idx)`.
    /// Runs in $O(N)$ time with bounded multi-scale novelty and internal periodicity detection.
    fn segment_candidate_spans(fps: &[StructuralFingerprint]) -> Vec<(usize, usize)> {
        let n = fps.len();
        if n == 0 {
            return Vec::new();
        }

        let avg_block_dur = (fps.iter().map(|f| f.duration_secs()).sum::<f32>() / n as f32).clamp(0.5, 6.0);
        // Target phrase length: ~4..16 blocks (~8..32s), minimum ~2 blocks (>= 3.5s)
        let min_blocks = ((3.5 / avg_block_dur).ceil() as usize).clamp(2, 4);
        let max_blocks = ((32.0 / avg_block_dur).round() as usize).clamp(8, 16);

        // First partition into contiguous non-silent, gap-free islands
        let mut islands: Vec<(usize, usize)> = Vec::new();
        let mut cur_start: Option<usize> = None;
        for i in 0..n {
            if fps[i].is_silent() {
                if let Some(s) = cur_start.take() {
                    islands.push((s, i));
                }
                continue;
            }
            if let Some(s) = cur_start {
                let gap = fps[i].start_secs - fps[i - 1].end_secs;
                if gap > 1.5 {
                    islands.push((s, i));
                    cur_start = Some(i);
                }
            } else {
                cur_start = Some(i);
            }
        }
        if let Some(s) = cur_start {
            islands.push((s, n));
        }

        let mut spans: Vec<(usize, usize)> = Vec::new();
        for (island_s, island_e) in islands {
            let len = island_e - island_s;
            if len == 0 {
                continue;
            }
            if len < min_blocks * 2 {
                // Keep short isolated non-silent islands if at least ~2s long
                let dur = fps[island_e - 1].end_secs - fps[island_s].start_secs;
                if dur >= 1.8 {
                    spans.push((island_s, island_e));
                }
                continue;
            }

            let sub_fps = &fps[island_s..island_e];
            let novelty = Self::compute_multiscale_novelty(sub_fps);
            let peaks = Self::pick_novelty_boundaries(&novelty, min_blocks);

            let mut cut_points = Vec::with_capacity(peaks.len() + 2);
            cut_points.push(0usize);
            for p in peaks {
                if p >= min_blocks && len - p >= min_blocks {
                    cut_points.push(p);
                }
            }
            cut_points.push(len);

            for w in cut_points.windows(2) {
                let local_s = island_s + w[0];
                let local_e = island_s + w[1];
                // Subdivide back-to-back periodic repetitions or overly long spans (> max_blocks)
                Self::subdivide_periodic_or_long(fps, local_s, local_e, min_blocks, max_blocks, avg_block_dur, &mut spans);
            }
        }

        spans
    }

    /// Multi-scale boundary novelty on compact fingerprints (radius 1, 2, 4 blocks) in $O(N)$.
    fn compute_multiscale_novelty(fps: &[StructuralFingerprint]) -> Vec<f32> {
        let n = fps.len();
        let mut novelty = vec![0.0f32; n];
        if n < 2 {
            return novelty;
        }

        for i in 1..n {
            let d1 = Self::block_pair_distance(&fps[i - 1], &fps[i]);

            let d2 = if i >= 2 && i + 2 <= n {
                Some(Self::window_mean_distance(&fps[i - 2..i], &fps[i..i + 2]))
            } else {
                None
            };

            let d4 = if i >= 4 && i + 4 <= n {
                Some(Self::window_mean_distance(&fps[i - 4..i], &fps[i..i + 4]))
            } else {
                None
            };

            let mut sum = 0.25 * d1;
            let mut w_sum = 0.25f32;
            if let Some(v) = d2 {
                sum += 0.40 * v;
                w_sum += 0.40;
            }
            if let Some(v) = d4 {
                sum += 0.35 * v;
                w_sum += 0.35;
            }
            novelty[i] = (sum / w_sum).clamp(0.0, 1.0);
        }

        novelty
    }

    /// Greedy non-maximum suppression peak picking on fingerprint boundary novelty.
    fn pick_novelty_boundaries(novelty: &[f32], min_distance: usize) -> Vec<usize> {
        let n = novelty.len();
        if n < min_distance * 2 {
            return Vec::new();
        }

        let active = &novelty[1..n];
        let mean = active.iter().sum::<f32>() / active.len().max(1) as f32;
        let var = active.iter().map(|&v| (v - mean) * (v - mean)).sum::<f32>() / active.len().max(1) as f32;
        let std = var.sqrt();
        let threshold = (mean + 0.35 * std).clamp(0.16, 0.26);

        let mut candidates: Vec<(usize, f32)> = Vec::new();
        for i in min_distance..=(n - min_distance) {
            let val = novelty[i];
            let left = novelty[i - 1];
            let right = if i + 1 < n { novelty[i + 1] } else { 0.0 };
            if val >= threshold && val >= left && val >= right && (val > left || val > right) {
                candidates.push((i, val));
            }
        }

        candidates.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
        let mut taken = vec![false; n];
        let mut picked = Vec::new();
        for (idx, _) in candidates {
            if !taken[idx] {
                picked.push(idx);
                let lo = idx.saturating_sub(min_distance.saturating_sub(1));
                let hi = (idx + min_distance.saturating_sub(1)).min(n - 1);
                for slot in &mut taken[lo..=hi] {
                    *slot = true;
                }
            }
        }
        picked.sort_unstable();
        picked
    }

    /// Detect back-to-back periodic phrase loops inside a span (e.g., repeating 4-bar chord loop)
    /// and cap overly long flat spans so they decompose into musically meaningful repetitions.
    fn subdivide_periodic_or_long(
        fps: &[StructuralFingerprint],
        start: usize,
        end: usize,
        min_blocks: usize,
        max_blocks: usize,
        avg_block_dur: f32,
        out: &mut Vec<(usize, usize)>,
    ) {
        let len = end - start;
        if len < min_blocks * 2 {
            out.push((start, end));
            return;
        }

        // Check internal periodicity for repeating harmonic/rhythmic progressions (period p in min_blocks..=max_blocks/2)
        let sub = &fps[start..end];
        let lag1_sim = Self::lag_autocorrelation(sub, 1);
        let max_p = (len / 2).min(max_blocks);
        let mut best_p: Option<(usize, f32)> = None;

        for p in min_blocks..=max_p {
            let period_dur = p as f32 * avg_block_dur;
            if period_dur < 4.0 {
                continue;
            }
            let sim_p = Self::lag_autocorrelation(sub, p);
            // Distinct periodic progression: lag p strongly beats lag 1
            if sim_p >= 0.85 && sim_p >= lag1_sim + 0.08 {
                let is_better = match best_p {
                    None => true,
                    Some((prev_p, prev_sim)) => {
                        // Prefer shortest fundamental period unless a longer one is substantially stronger
                        sim_p > prev_sim + 0.05 || (p < prev_p && sim_p >= prev_sim - 0.02)
                    }
                };
                if is_better {
                    best_p = Some((p, sim_p));
                }
            }
        }

        if let Some((period, _)) = best_p {
            let mut cur = start;
            while cur < end {
                let rem = end - cur;
                let step = if rem < period + min_blocks { rem } else { period };
                out.push((cur, cur + step));
                cur += step;
            }
            return;
        }

        // If no periodic progression was detected, cap spans longer than max_blocks into phrase-sized chunks (~8 blocks / 16s)
        if len > max_blocks {
            let target_chunk = ((16.0 / avg_block_dur).round() as usize).clamp(min_blocks.max(4), max_blocks);
            let mut cur = start;
            while cur < end {
                let rem = end - cur;
                let step = if rem <= max_blocks {
                    rem
                } else if rem < target_chunk + min_blocks {
                    rem / 2
                } else {
                    target_chunk
                };
                out.push((cur, cur + step));
                cur += step;
            }
        } else {
            out.push((start, end));
        }
    }

    /// Average block similarity at lag `p` within a slice ($O(L)$).
    fn lag_autocorrelation(fps: &[StructuralFingerprint], lag: usize) -> f32 {
        if lag == 0 || fps.len() <= lag {
            return 0.0;
        }
        let count = fps.len() - lag;
        let mut sim_sum = 0.0f32;
        for i in 0..count {
            sim_sum += 1.0 - Self::block_pair_distance(&fps[i], &fps[i + lag]);
        }
        (sim_sum / count as f32).clamp(0.0, 1.0)
    }

    /// Bounded $O(S \cdot W)$ clustering of candidate spans into arbitrary-N repetition families.
    /// Also detects back-to-back repeated occurrences (e.g., double final chorus without novelty dip)
    /// when a longer span splits cleanly into multiple matches of an existing family exemplar.
    fn cluster_into_families(
        fps: &[StructuralFingerprint],
        raw_spans: &[(usize, usize)],
    ) -> Vec<FamilyCluster> {
        let mut clusters: Vec<FamilyCluster> = Vec::new();
        let mut next_section_id: u32 = 1;
        let mut next_family_id: u32 = 1;

        for &(span_s, span_e) in raw_spans {
            // Check if this span is a back-to-back concatenation of k >= 2 occurrences of an established family
            let sub_spans = Self::try_split_concatenated_repetition(fps, span_s, span_e, &clusters);

            for (s, e) in sub_spans {
                let desc = SectionDescriptor::from_slice(next_section_id, fps, s, e);
                next_section_id += 1;

                // Compare against bounded set of family exemplars (strictly <= MAX_REPETITION_FAMILIES)
                let mut best_match: Option<(usize, SimilarityMatch)> = None;
                for (c_idx, cluster) in clusters.iter().enumerate() {
                    let m = Self::compare_sections(&cluster.exemplar, &desc);
                    if m.passes_gates {
                        let better = match best_match {
                            None => true,
                            Some((_, prev)) => m.composite > prev.composite,
                        };
                        if better {
                            best_match = Some((c_idx, m));
                        }
                    }
                }

                if let Some((c_idx, m)) = best_match {
                    clusters[c_idx].members.push((desc, m.composite, m.is_key_modulated));
                } else if clusters.len() < MAX_REPETITION_FAMILIES {
                    let exemplar = desc.clone();
                    let self_conf = (0.85 + 0.15 * desc.mean_confidence).clamp(0.75, 1.0);
                    clusters.push(FamilyCluster {
                        family_id: next_family_id,
                        exemplar,
                        members: vec![(desc, self_conf, false)],
                    });
                    next_family_id += 1;
                } else if let Some((c_idx, m)) = clusters
                    .iter()
                    .enumerate()
                    .map(|(idx, c)| (idx, Self::compare_sections(&c.exemplar, &desc)))
                    .filter(|(_, m)| m.passes_gates)
                    .max_by(|a, b| a.1.composite.partial_cmp(&b.1.composite).unwrap_or(Ordering::Equal))
                {
                    clusters[c_idx].members.push((desc, m.composite, m.is_key_modulated));
                }
            }
        }

        clusters
    }

    /// If a span has length `L` that is ~`k` multiples (`k >= 2`) of an existing family's block count
    /// and EVERY sub-chunk matches that family, split the span into `k` consecutive occurrences.
    fn try_split_concatenated_repetition(
        fps: &[StructuralFingerprint],
        span_s: usize,
        span_e: usize,
        clusters: &[FamilyCluster],
    ) -> Vec<(usize, usize)> {
        let len = span_e - span_s;
        if len < 4 || clusters.is_empty() {
            return vec![(span_s, span_e)];
        }

        for cluster in clusters {
            let ex_blocks = cluster.exemplar.block_count();
            if ex_blocks < 2 || len < ex_blocks * 2 {
                continue;
            }
            let k = (len as f32 / ex_blocks as f32).round() as usize;
            if !(2..=16).contains(&k) {
                continue;
            }
            let ratio_err = ((len as f32 / k as f32) - ex_blocks as f32).abs() / ex_blocks as f32;
            if ratio_err > 0.25 {
                continue;
            }

            let mut chunks = Vec::with_capacity(k);
            let mut all_match = true;
            for j in 0..k {
                let cs = span_s + (j * len) / k;
                let ce = span_s + ((j + 1) * len) / k;
                if ce <= cs {
                    all_match = false;
                    break;
                }
                let probe = SectionDescriptor::from_slice(0, fps, cs, ce);
                let m = Self::compare_sections(&cluster.exemplar, &probe);
                if !m.passes_gates {
                    all_match = false;
                    break;
                }
                chunks.push((cs, ce));
            }
            if all_match && chunks.len() == k {
                return chunks;
            }
        }

        vec![(span_s, span_e)]
    }

    /// Multi-descriptor similarity model with circular chroma shift (±1, ±2 semitones)
    /// and strict anti-false-positive gates across >= 3 descriptors.
    fn compare_sections(exemplar: &SectionDescriptor, candidate: &SectionDescriptor) -> SimilarityMatch {
        // Reject extreme duration mismatches (> 2.5x) while allowing variable-duration repetitions
        let dur_a = exemplar.duration_secs().max(0.5);
        let dur_b = candidate.duration_secs().max(0.5);
        let dur_ratio = dur_a.max(dur_b) / dur_a.min(dur_b);
        if dur_ratio > 2.5 {
            return SimilarityMatch {
                composite: 0.0,
                is_key_modulated: false,
                passes_gates: false,
            };
        }

        // 1. Chroma similarity (weight 0.30) — test unshifted (0) and circular shifts (±1, ±2 semitones)
        let unshifted_chroma = Self::chroma_section_similarity(exemplar, candidate, 0);
        let mut best_shift: i32 = 0;
        let mut best_chroma = unshifted_chroma;
        for shift in [-2i32, -1, 1, 2] {
            let shifted = Self::chroma_section_similarity(exemplar, candidate, shift);
            if shifted > best_chroma {
                best_chroma = shifted;
                best_shift = shift;
            }
        }

        let is_key_modulated = best_shift != 0
            && exemplar.has_tonal_chroma
            && candidate.has_tonal_chroma
            && best_chroma >= KEY_MODULATION_MIN_CHROMA
            && best_chroma >= unshifted_chroma + KEY_MODULATION_MIN_GAIN;

        let active_shift = if is_key_modulated { best_shift } else { 0 };
        let chroma_sim = if is_key_modulated { best_chroma } else { unshifted_chroma };

        // 2. Bass / harmonic contour similarity (weight 0.15)
        let bass_sim = Self::bass_harmonic_similarity(exemplar, candidate, active_shift);

        // 3. Vocal activity contour similarity (weight 0.20)
        let vocal_sim = Self::vocal_contour_similarity(exemplar, candidate);

        // 4. Spectral shape timbre similarity: centroid + flatness (weight 0.15)
        let timbre_sim = Self::timbre_similarity(exemplar, candidate);

        // 5. Rhythmic onset density similarity (weight 0.10)
        let rhythm_sim = Self::rhythm_onset_similarity(exemplar, candidate);

        // 6. Energy contour similarity (weight 0.10)
        let energy_sim = Self::energy_contour_similarity(exemplar, candidate);

        let raw_composite = 0.30 * chroma_sim
            + 0.15 * bass_sim
            + 0.20 * vocal_sim
            + 0.15 * timbre_sim
            + 0.10 * rhythm_sim
            + 0.10 * energy_sim;

        let penalty = if is_key_modulated { KEY_MODULATION_PENALTY } else { 0.0 };
        let dur_penalty = if dur_ratio > 1.8 { (dur_ratio - 1.8) * 0.04 } else { 0.0 };
        let composite = (raw_composite - penalty - dur_penalty).clamp(0.0, 1.0);

        // Anti-false-positive gates:
        // (a) Composite similarity >= 0.72
        // (b) Agreement across >= 3 of 6 sub-descriptors (>= 0.65 each)
        // (c) Harmonic gate when tonal chroma is present (blocks energy/tempo-only or vocal-only false positives)
        // (d) Non-harmonic corroboration gate (blocks key/chroma-only false positives)
        let sub_scores = [chroma_sim, bass_sim, vocal_sim, timbre_sim, rhythm_sim, energy_sim];
        let agree_count = sub_scores.iter().filter(|&&s| s >= 0.65).count();

        let harmonic_gate = if exemplar.has_tonal_chroma || candidate.has_tonal_chroma {
            chroma_sim >= 0.58
        } else {
            // Unpitched sections require stronger non-harmonic agreement
            timbre_sim >= 0.65 && rhythm_sim >= 0.65
        };

        let non_harmonic = [vocal_sim, timbre_sim, rhythm_sim, energy_sim];
        let non_harmonic_agree = non_harmonic.iter().filter(|&&s| s >= 0.62).count();
        let non_harmonic_mean = non_harmonic.iter().sum::<f32>() / non_harmonic.len() as f32;
        let non_harmonic_gate = non_harmonic_agree >= 2 && non_harmonic_mean >= 0.58;

        let passes_gates = composite >= FAMILY_SIMILARITY_THRESHOLD
            && agree_count >= 3
            && harmonic_gate
            && non_harmonic_gate;

        SimilarityMatch {
            composite,
            is_key_modulated: is_key_modulated && passes_gates,
            passes_gates,
        }
    }

    fn chroma_section_similarity(a: &SectionDescriptor, b: &SectionDescriptor, shift: i32) -> f32 {
        if !a.has_tonal_chroma && !b.has_tonal_chroma {
            return 0.50;
        }
        if !a.has_tonal_chroma || !b.has_tonal_chroma {
            return 0.0;
        }
        let mean_sim = cosine_similarity_shifted(&a.mean_chroma, &b.mean_chroma, shift);
        let mut contour_sum = 0.0f32;
        for k in 0..CONTOUR_BINS {
            contour_sum += cosine_similarity_shifted(&a.contour_chroma[k], &b.contour_chroma[k], shift);
        }
        let contour_sim = contour_sum / CONTOUR_BINS as f32;
        (0.55 * mean_sim + 0.45 * contour_sim).clamp(0.0, 1.0)
    }

    fn bass_harmonic_similarity(a: &SectionDescriptor, b: &SectionDescriptor, shift: i32) -> f32 {
        let mean_denom = a.mean_bass_ratio.max(b.mean_bass_ratio).max(0.25);
        let mean_ratio_sim = (1.0 - (a.mean_bass_ratio - b.mean_bass_ratio).abs() / mean_denom).clamp(0.0, 1.0);

        let mut contour_ratio_sum = 0.0f32;
        let mut pc_matches = 0.0f32;
        let mut pc_count = 0usize;
        let mut dom_matches = 0.0f32;
        let mut dom_count = 0usize;

        for k in 0..CONTOUR_BINS {
            let d = a.contour_bass_ratio[k].max(b.contour_bass_ratio[k]).max(0.25);
            contour_ratio_sum += (1.0 - (a.contour_bass_ratio[k] - b.contour_bass_ratio[k]).abs() / d).clamp(0.0, 1.0);

            if let (Some(pa), Some(pb)) = (a.contour_bass_pc[k], b.contour_bass_pc[k]) {
                pc_count += 1;
                pc_matches += pitch_class_similarity(pa, pb, shift);
            }
            if let (Some(da), Some(db)) = (a.contour_dom_pc[k], b.contour_dom_pc[k]) {
                dom_count += 1;
                dom_matches += pitch_class_similarity(da, db, shift);
            }
        }

        let ratio_sim = 0.60 * mean_ratio_sim + 0.40 * (contour_ratio_sum / CONTOUR_BINS as f32);

        if pc_count > 0 {
            let pc_sim = pc_matches / pc_count as f32;
            (0.55 * pc_sim + 0.45 * ratio_sim).clamp(0.0, 1.0)
        } else if dom_count > 0 {
            let dom_sim = dom_matches / dom_count as f32;
            (0.45 * dom_sim + 0.55 * ratio_sim).clamp(0.0, 1.0)
        } else {
            ratio_sim.clamp(0.0, 1.0)
        }
    }

    fn vocal_contour_similarity(a: &SectionDescriptor, b: &SectionDescriptor) -> f32 {
        let mean_diff = (a.mean_vocal - b.mean_vocal).abs();
        let mut contour_diff = 0.0f32;
        for k in 0..CONTOUR_BINS {
            contour_diff += (a.contour_vocal[k] - b.contour_vocal[k]).abs();
        }
        contour_diff /= CONTOUR_BINS as f32;
        (1.0 - (0.60 * mean_diff + 0.40 * contour_diff)).clamp(0.0, 1.0)
    }

    fn timbre_similarity(a: &SectionDescriptor, b: &SectionDescriptor) -> f32 {
        let mean_cent_diff = (a.mean_centroid - b.mean_centroid).abs();
        let mut contour_cent_diff = 0.0f32;
        for k in 0..CONTOUR_BINS {
            contour_cent_diff += (a.contour_centroid[k] - b.contour_centroid[k]).abs();
        }
        contour_cent_diff /= CONTOUR_BINS as f32;
        let cent_diff = 0.70 * mean_cent_diff + 0.30 * contour_cent_diff;
        let cent_sim = (1.0 - (cent_diff / 0.45).min(1.0)).clamp(0.0, 1.0);

        let flat_diff = (a.mean_flatness - b.mean_flatness).abs();
        let flat_sim = (1.0 - (flat_diff / 0.45).min(1.0)).clamp(0.0, 1.0);

        (0.60 * cent_sim + 0.40 * flat_sim).clamp(0.0, 1.0)
    }

    fn rhythm_onset_similarity(a: &SectionDescriptor, b: &SectionDescriptor) -> f32 {
        let denom = a.mean_onset.max(b.mean_onset).max(0.25);
        let mean_rel = (a.mean_onset - b.mean_onset).abs() / denom;
        let mut contour_rel = 0.0f32;
        for k in 0..CONTOUR_BINS {
            let d = a.contour_onset[k].max(b.contour_onset[k]).max(0.25);
            contour_rel += (a.contour_onset[k] - b.contour_onset[k]).abs() / d;
        }
        contour_rel /= CONTOUR_BINS as f32;
        (1.0 - (0.65 * mean_rel + 0.35 * contour_rel)).clamp(0.0, 1.0)
    }

    fn energy_contour_similarity(a: &SectionDescriptor, b: &SectionDescriptor) -> f32 {
        let rms_denom = a.mean_rms.max(b.mean_rms).max(0.05);
        let level_sim = (1.0 - (a.mean_rms - b.mean_rms).abs() / rms_denom).clamp(0.0, 1.0);

        let norm_a = a.mean_rms.max(1e-4);
        let norm_b = b.mean_rms.max(1e-4);
        let mut shape_diff = 0.0f32;
        for k in 0..CONTOUR_BINS {
            shape_diff += ((a.contour_rms[k] / norm_a) - (b.contour_rms[k] / norm_b)).abs();
        }
        let shape_sim = (1.0 - (shape_diff / (CONTOUR_BINS as f32 * 1.5))).clamp(0.0, 1.0);

        (0.70 * level_sim + 0.30 * shape_sim).clamp(0.0, 1.0)
    }

    /// Build `RepetitionFamily` records with section kind, arrangement lift, musical importance,
    /// and pre-protection conservative redundancy scores.
    fn build_families(
        clusters: &[FamilyCluster],
        coverage_completeness: f32,
        total_dur: f32,
        track_mean_rms: f32,
        track_max_rms: f32,
    ) -> Vec<RepetitionFamily> {
        let mut families = Vec::with_capacity(clusters.len());

        for cluster in clusters {
            let known_count = cluster.members.len() as u32;
            if known_count == 0 {
                continue;
            }

            let fam_mean_rms =
                cluster.members.iter().map(|(d, _, _)| d.mean_rms).sum::<f32>() / known_count as f32;
            let fam_mean_vocal =
                cluster.members.iter().map(|(d, _, _)| d.mean_vocal).sum::<f32>() / known_count as f32;
            let rep_dur =
                cluster.members.iter().map(|(d, _, _)| d.duration_secs()).sum::<f32>() / known_count as f32;
            let any_modulated = cluster.members.iter().any(|(_, _, m)| *m);
            let avg_sim =
                cluster.members.iter().map(|(_, s, _)| *s).sum::<f32>() / known_count as f32;

            let kind = Self::classify_family_kind(
                cluster,
                known_count,
                fam_mean_rms,
                fam_mean_vocal,
                rep_dur,
                total_dur,
                track_mean_rms,
                track_max_rms,
            );

            let mut occurrences = Vec::with_capacity(cluster.members.len());
            let mut prior_rms_sum = 0.0f32;
            let mut prior_loud_sum = 0.0f32;
            let mut prior_cent_sum = 0.0f32;
            let mut prior_vocal_sum = 0.0f32;
            let mut prior_onset_sum = 0.0f32;

            for (idx, (desc, sim, is_mod)) in cluster.members.iter().enumerate() {
                let occ_index = (idx + 1) as u32;
                let (variation_score, arrangement_lift, energy_decline) = if idx == 0 {
                    (0.0, 0.0, 0.0)
                } else {
                    let prior_n = idx as f32;
                    let p_rms = prior_rms_sum / prior_n;
                    let p_loud = prior_loud_sum / prior_n;
                    let p_cent = prior_cent_sum / prior_n;
                    let p_vocal = prior_vocal_sum / prior_n;
                    let p_onset = prior_onset_sum / prior_n;

                    let rms_lift = ((desc.mean_rms - p_rms) / p_rms.max(0.08)).max(0.0);
                    let loud_lift = ((desc.mean_loudness_db - p_loud) / 6.0).max(0.0);
                    let energy_lift = rms_lift.max(loud_lift).min(1.0);
                    let brightness_lift = ((desc.mean_centroid - p_cent) / 0.25).clamp(0.0, 1.0);
                    let vocal_lift = ((desc.mean_vocal - p_vocal) / 0.35).clamp(0.0, 1.0);
                    let onset_lift = ((desc.mean_onset - p_onset) / p_onset.max(0.25)).clamp(0.0, 1.0);
                    let mod_lift = if *is_mod { 0.35 } else { 0.0 };

                    let lift = (0.35 * energy_lift
                        + 0.20 * brightness_lift
                        + 0.20 * vocal_lift
                        + 0.15 * onset_lift
                        + mod_lift)
                        .clamp(0.0, 1.0);

                    let decline = ((p_rms - desc.mean_rms) / p_rms.max(0.08)).clamp(0.0, 1.0);
                    let var = ((1.0 - *sim) + if *is_mod { 0.20 } else { 0.0 }).clamp(0.0, 1.0);
                    (var, lift, decline)
                };

                prior_rms_sum += desc.mean_rms;
                prior_loud_sum += desc.mean_loudness_db;
                prior_cent_sum += desc.mean_centroid;
                prior_vocal_sum += desc.mean_vocal;
                prior_onset_sum += desc.mean_onset;

                let (musical_importance, redundancy_likelihood) = if known_count == 1 {
                    match kind {
                        RepetitionSectionKind::Outro => (0.45, 0.0),
                        _ => {
                            let imp = (0.90 + 0.05 * desc.mean_vocal).clamp(0.88, 0.96);
                            (imp, 0.0)
                        }
                    }
                } else if matches!(kind, RepetitionSectionKind::VerseLike) {
                    // REV-06: Different verses carry distinct lyrics/melodies even over identical
                    // backing chords/groove; protect them from early exit AND let later verses
                    // protect earlier sections via `future_unique_content_risk`.
                    let imp = (0.82 + 0.08 * desc.mean_vocal).clamp(0.80, 0.92);
                    let red = 0.12;
                    (imp, red)
                } else if occ_index == 1 {
                    let imp = (0.87 + 0.06 * desc.mean_vocal).clamp(0.85, 0.95);
                    let red = 0.05;
                    (imp, red)
                } else if arrangement_lift > 0.20 || *is_mod {
                    // Climactic final chorus / arrangement lift / key modulation protection
                    let imp = (0.78 + 0.18 * arrangement_lift).clamp(0.78, 0.96);
                    let red = (0.28 - 0.35 * arrangement_lift).clamp(0.05, 0.30);
                    (imp, red)
                } else {
                    // Genuine later repetition without climax lift: smooth arbitrary-N progression
                    let rep_prog = 1.0 - (1.0 / (occ_index as f32).powf(0.85));
                    let pos_frac = if total_dur > 1.0 {
                        (desc.end_secs / total_dur).clamp(0.0, 1.0)
                    } else {
                        0.5
                    };
                    let sim_factor = ((*sim - 0.65) / 0.35).clamp(0.0, 1.0);
                    let fade_boost = 0.12 * energy_decline + if desc.is_fading_internally { 0.06 } else { 0.0 };

                    let red = (0.46
                        + 0.30 * rep_prog
                        + 0.10 * pos_frac
                        + 0.06 * sim_factor
                        + fade_boost
                        - 0.30 * arrangement_lift)
                        .clamp(0.55, 0.92);
                    let imp = (0.62 - 0.35 * rep_prog - 0.10 * fade_boost + 0.25 * arrangement_lift)
                        .clamp(0.15, 0.68);
                    (imp, red)
                };

                occurrences.push(RepetitionOccurrence {
                    section_id: desc.section_id,
                    family_id: cluster.family_id,
                    start_secs: desc.start_secs,
                    end_secs: desc.end_secs,
                    occurrence_index: occ_index,
                    known_occurrence_count: known_count,
                    coverage_completeness,
                    similarity_confidence: sim.clamp(0.0, 1.0),
                    variation_score,
                    arrangement_lift,
                    musical_importance,
                    redundancy_likelihood,
                    future_unique_content_risk: 0.0,
                    is_key_modulated: *is_mod,
                });
            }

            families.push(RepetitionFamily {
                family_id: cluster.family_id,
                kind,
                occurrences,
                representative_duration_secs: rep_dur,
                is_key_modulated: any_modulated,
                average_similarity: avg_sim.clamp(0.0, 1.0),
            });
        }

        families
    }

    #[allow(clippy::too_many_arguments)]
    fn classify_family_kind(
        cluster: &FamilyCluster,
        known_count: u32,
        fam_mean_rms: f32,
        fam_mean_vocal: f32,
        rep_dur: f32,
        total_dur: f32,
        track_mean_rms: f32,
        track_max_rms: f32,
    ) -> RepetitionSectionKind {
        if known_count == 1 {
            let desc = &cluster.exemplar;
            if total_dur > 30.0
                && desc.start_secs < 2.0
                && desc.end_secs < total_dur * 0.25
                && fam_mean_rms < track_max_rms * 0.65
                && fam_mean_vocal < 0.25
            {
                return RepetitionSectionKind::Intro;
            }
            if total_dur > 30.0
                && desc.start_secs >= total_dur * 0.85
                && desc.end_secs >= total_dur - 2.0
                && fam_mean_rms < track_max_rms * 0.50
                && fam_mean_vocal < 0.20
                && desc.is_fading_internally
            {
                return RepetitionSectionKind::Outro;
            }
            return RepetitionSectionKind::BridgeOrUnique;
        }

        // Repeating family (known_count >= 2)
        let first_rms = cluster.members.first().map_or(fam_mean_rms, |(d, _, _)| d.mean_rms);
        let last_rms = cluster.members.last().map_or(fam_mean_rms, |(d, _, _)| d.mean_rms);
        let all_late = total_dur > 20.0
            && cluster
                .members
                .iter()
                .all(|(d, _, _)| d.start_secs >= total_dur * 0.65);
        let declining = last_rms < first_rms * 0.82
            || cluster.members.last().is_some_and(|(d, _, _)| d.is_fading_internally);

        if all_late && declining {
            return RepetitionSectionKind::FadeOutRepetition;
        }

        if fam_mean_vocal < 0.25 {
            return RepetitionSectionKind::InstrumentalLoop;
        }

        let is_high_energy = fam_mean_rms >= track_mean_rms * 0.95 || fam_mean_rms >= track_max_rms * 0.72;
        if is_high_energy {
            if rep_dur < 6.5 && known_count >= 3 {
                RepetitionSectionKind::HookLike
            } else {
                RepetitionSectionKind::ChorusLike
            }
        } else {
            RepetitionSectionKind::VerseLike
        }
    }

    /// Protect unique, important, or unanalyzed future content after every occurrence (Section 10.3).
    fn apply_future_content_protection(
        families: &mut [RepetitionFamily],
        context: &CompactStructuralContext,
        total_dur: f32,
    ) {
        // Snapshot immutable occurrence summaries for O(M) inspection
        #[derive(Clone, Copy)]
        struct OccSnapshot {
            section_id: u32,
            start_secs: f32,
            end_secs: f32,
            known_count: u32,
            kind: RepetitionSectionKind,
            musical_importance: f32,
            arrangement_lift: f32,
            is_key_modulated: bool,
        }

        let snapshots: Vec<OccSnapshot> = families
            .iter()
            .flat_map(|f| {
                let kind = f.kind;
                f.occurrences.iter().map(move |o| OccSnapshot {
                    section_id: o.section_id,
                    start_secs: o.start_secs,
                    end_secs: o.end_secs,
                    known_count: o.known_occurrence_count,
                    kind,
                    musical_importance: o.musical_importance,
                    arrangement_lift: o.arrangement_lift,
                    is_key_modulated: o.is_key_modulated,
                })
            })
            .collect();

        for fam in families.iter_mut() {
            for occ in &mut fam.occurrences {
                let mut content_risk = 0.0f32;

                // Inspect all subsequent occurrences after occ.end_secs
                for later in &snapshots {
                    if later.section_id == occ.section_id || later.start_secs < occ.end_secs - 0.25 {
                        continue;
                    }
                    let is_unique_body =
                        later.known_count == 1 && !matches!(later.kind, RepetitionSectionKind::Outro);
                    if is_unique_body || later.musical_importance >= 0.72 {
                        let r = if is_unique_body {
                            (0.82 + 0.16 * later.musical_importance).clamp(0.85, 0.98)
                        } else if later.is_key_modulated || later.arrangement_lift > 0.20 {
                            (0.76 + 0.20 * later.musical_importance).clamp(0.78, 0.96)
                        } else {
                            let excess = ((later.musical_importance - 0.72) / 0.28).clamp(0.0, 1.0);
                            (0.75 + 0.20 * excess).clamp(0.75, 0.95)
                        };
                        content_risk = content_risk.max(r);
                    }
                }

                // Inspect any unsegmented non-silent fingerprints after occ.end_secs
                let mut unsegmented_active_dur = 0.0f32;
                for fp in &context.fingerprints {
                    if fp.start_secs < occ.end_secs - 0.1 || fp.is_silent() {
                        continue;
                    }
                    let covered_by_occ = snapshots
                        .iter()
                        .any(|s| fp.start_secs >= s.start_secs - 0.15 && fp.end_secs <= s.end_secs + 0.15);
                    if !covered_by_occ && (fp.vocal_prob >= 0.45 || fp.rms >= 0.20) {
                        unsegmented_active_dur += fp.duration_secs();
                    }
                }
                if unsegmented_active_dur >= 4.0 {
                    content_risk = content_risk.max(0.75);
                }

                // Check completeness of future coverage after occ.end_secs
                let remaining = (total_dur - occ.end_secs).max(0.0);
                let mut uncertain_risk = 0.0f32;
                if remaining > 2.0 {
                    let future_cov = if !context.coverage_intervals.is_empty() {
                        context.covers_range(occ.end_secs, total_dur)
                    } else if context.coverage_ratio < 0.90 {
                        context.coverage_ratio
                    } else {
                        1.0
                    };
                    if future_cov < 0.70 {
                        uncertain_risk = (0.65 + 0.30 * (1.0 - future_cov / 0.70)).clamp(0.65, 0.95);
                    }
                }

                occ.future_unique_content_risk = content_risk.max(uncertain_risk).clamp(0.0, 1.0);
                occ.redundancy_likelihood =
                    (occ.redundancy_likelihood * (1.0 - occ.future_unique_content_risk)).clamp(0.0, 1.0);
            }
        }
    }

    /// Analyze leading 0..45 s for silence, meaningful onset, acoustic intro importance,
    /// and conservative ordered incoming entry candidates (Sections 11.2-11.3).
    fn estimate_intro_importance(
        fingerprints: &[StructuralFingerprint],
        section_boundaries: &[f32],
        timeline: Option<&FeatureTimeline>,
        vocals: Option<&VocalAnalysis>,
    ) -> IntroImportanceEstimate {
        // Conservative fallback when leading audio is absent or unanalyzed
        let leading_fps: Vec<&StructuralFingerprint> = fingerprints
            .iter()
            .filter(|f| f.start_secs < INTRO_ANALYSIS_WINDOW_SECS)
            .collect();

        let has_leading_tl = timeline.is_some_and(|tl| !tl.frames().is_empty() && tl.analyzed_start_secs() <= 0.5);
        let has_leading_fps = !leading_fps.is_empty() && leading_fps[0].start_secs <= 5.0;

        if !has_leading_fps && !has_leading_tl {
            return IntroImportanceEstimate {
                leading_silence_secs: 0.0,
                first_meaningful_onset_secs: 0.0,
                intro_end_secs: 0.0,
                motif_distinctiveness: 0.50,
                harmonic_development: 0.50,
                structural_buildup: 0.0,
                low_info_redundancy: 0.0,
                importance_score: 0.70,
                confidence: 0.25,
                recommended_entry_candidates: vec![IncomingEntryPoint {
                    timestamp_secs: 0.0,
                    kind: IncomingEntryKind::TrackStart,
                    preserves_important_intro: true,
                    confidence: 0.90,
                }],
            };
        }

        // 1. Detect leading silence (< -55 dBFS) and first meaningful onset
        let (leading_silence_secs, first_meaningful_onset_secs) =
            Self::detect_leading_silence_and_onset(&leading_fps, timeline);

        // 2. Determine intro_end_secs from vocal entry, structural boundaries, or acoustic shift
        let first_main_vocal_secs = vocals
            .and_then(|v| v.first_main_entry.as_ref().or(v.first_entry.as_ref()))
            .map(|e| e.timestamp_secs)
            .filter(|&t| t > first_meaningful_onset_secs + 1.0 && t <= INTRO_ANALYSIS_WINDOW_SECS);

        let first_boundary_secs = section_boundaries
            .iter()
            .copied()
            .filter(|&t| t >= first_meaningful_onset_secs + 3.5 && t <= INTRO_ANALYSIS_WINDOW_SECS)
            .min_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));

        let active_fps: Vec<&StructuralFingerprint> = leading_fps
            .iter()
            .copied()
            .filter(|f| f.end_secs > first_meaningful_onset_secs && !Self::is_below_silence_threshold(f))
            .collect();

        let fp_vocal_entry = active_fps
            .iter()
            .find(|f| f.start_secs >= first_meaningful_onset_secs + 3.5 && f.vocal_prob >= 0.45)
            .map(|f| f.start_secs);

        let intro_end_secs = match (first_main_vocal_secs, fp_vocal_entry, first_boundary_secs) {
            (Some(v), _, _) => v,
            (None, Some(fv), Some(b)) => fv.min(b),
            (None, Some(fv), None) => fv,
            (None, None, Some(b)) => b,
            (None, None, None) => active_fps
                .last()
                .map_or(first_meaningful_onset_secs, |f| {
                    f.end_secs.min(first_meaningful_onset_secs + 16.0)
                }),
        };

        let intro_blocks: Vec<&StructuralFingerprint> = active_fps
            .iter()
            .copied()
            .filter(|f| f.start_secs < intro_end_secs - 0.15)
            .collect();
        let intro_slice: &[&StructuralFingerprint] = if intro_blocks.is_empty() {
            &active_fps
        } else {
            &intro_blocks
        };

        // 3. Estimate acoustic intro importance dimensions
        let (motif_distinctiveness, harmonic_development, structural_buildup, low_info_redundancy, buildup_start_secs, intro_conf) =
            Self::score_intro_acoustics(intro_slice, first_meaningful_onset_secs, intro_end_secs);

        let mean_intro_vocal = if intro_slice.is_empty() {
            0.0
        } else {
            intro_slice.iter().map(|f| f.vocal_prob).sum::<f32>() / intro_slice.len() as f32
        };
        let vocal_intro_bonus = if mean_intro_vocal >= 0.35 {
            mean_intro_vocal.clamp(0.0, 1.0)
        } else {
            0.0
        };

        let raw_importance = (0.34 * motif_distinctiveness
            + 0.28 * harmonic_development
            + 0.18 * structural_buildup
            + 0.20 * (1.0 - low_info_redundancy)
            + 0.15 * vocal_intro_bonus)
            .clamp(0.0, 1.0);

        // Conservative uncertainty bias: preserve intros when confidence is low
        let mut importance_score = (intro_conf * raw_importance + (1.0 - intro_conf) * 0.65).clamp(0.0, 1.0);
        if intro_conf < 0.45 {
            importance_score = importance_score.max(0.60);
        }

        let is_important_intro = importance_score >= 0.55;

        // 4. Build ordered recommended entry candidates
        let mut candidates: Vec<IncomingEntryPoint> = Vec::with_capacity(7);

        // Always include TrackStart (0.0s)
        candidates.push(IncomingEntryPoint {
            timestamp_secs: 0.0,
            kind: IncomingEntryKind::TrackStart,
            preserves_important_intro: true,
            confidence: 0.92,
        });

        // AfterLeadingSilence when silence >= 0.25s
        if leading_silence_secs >= 0.25 {
            candidates.push(IncomingEntryPoint {
                timestamp_secs: leading_silence_secs,
                kind: IncomingEntryKind::AfterLeadingSilence,
                preserves_important_intro: true,
                confidence: 0.90,
            });
        }

        // FirstMeaningfulOnset
        if !active_fps.is_empty() || has_leading_tl {
            candidates.push(IncomingEntryPoint {
                timestamp_secs: first_meaningful_onset_secs,
                kind: IncomingEntryKind::FirstMeaningfulOnset,
                preserves_important_intro: true,
                confidence: (0.68 + 0.24 * intro_conf).clamp(0.55, 0.92),
            });
        }

        // IntroPhraseBoundary (internal downbeat/phrase boundary within intro)
        if intro_slice.len() >= 4 {
            let mid_idx = intro_slice.len() / 2;
            let boundary_ts = intro_slice[mid_idx].start_secs;
            if boundary_ts > first_meaningful_onset_secs + 2.0 && boundary_ts < intro_end_secs - 1.5 {
                candidates.push(IncomingEntryPoint {
                    timestamp_secs: boundary_ts,
                    kind: IncomingEntryKind::IntroPhraseBoundary,
                    preserves_important_intro: !is_important_intro,
                    confidence: (0.60 + 0.25 * intro_conf).clamp(0.50, 0.88),
                });
            }
        }

        // PreVerseBuildup when clear rising buildup precedes intro end
        if let Some(buildup_ts) = buildup_start_secs
            && structural_buildup >= 0.25
            && buildup_ts > first_meaningful_onset_secs + 1.5
            && buildup_ts < intro_end_secs
        {
            candidates.push(IncomingEntryPoint {
                timestamp_secs: buildup_ts,
                kind: IncomingEntryKind::PreVerseBuildup,
                preserves_important_intro: !is_important_intro,
                confidence: (0.62 + 0.25 * structural_buildup).clamp(0.55, 0.88),
            });
        }

        // PreVocalDownbeat if vocals.first_main_entry exists
        if let Some(v) = vocals
            && let Some(ref main_entry) = v.first_main_entry
            && main_entry.timestamp_secs > 0.5
        {
            let target_ts = Self::snap_pre_vocal_downbeat(
                main_entry.timestamp_secs,
                first_meaningful_onset_secs,
                &leading_fps,
            );
            candidates.push(IncomingEntryPoint {
                timestamp_secs: target_ts,
                kind: IncomingEntryKind::PreVocalDownbeat,
                preserves_important_intro: !is_important_intro || target_ts <= first_meaningful_onset_secs + 0.5,
                confidence: main_entry.confidence.clamp(0.55, 0.95),
            });
        }

        // AfterRedundantIntro ONLY if intro has genuinely redundant repeated loop AND importance_score < 0.45
        if low_info_redundancy >= 0.55
            && importance_score < 0.45
            && intro_end_secs >= first_meaningful_onset_secs + 4.0
        {
            candidates.push(IncomingEntryPoint {
                timestamp_secs: intro_end_secs,
                kind: IncomingEntryKind::AfterRedundantIntro,
                preserves_important_intro: true,
                confidence: (0.65 + 0.25 * low_info_redundancy).clamp(0.60, 0.92),
            });
        }

        candidates.sort_by(|a, b| {
            a.timestamp_secs
                .partial_cmp(&b.timestamp_secs)
                .unwrap_or(Ordering::Equal)
                .then_with(|| a.kind.sort_rank().cmp(&b.kind.sort_rank()))
        });

        IntroImportanceEstimate {
            leading_silence_secs,
            first_meaningful_onset_secs,
            intro_end_secs,
            motif_distinctiveness,
            harmonic_development,
            structural_buildup,
            low_info_redundancy,
            importance_score,
            confidence: intro_conf,
            recommended_entry_candidates: candidates,
        }
    }

    #[inline]
    fn is_below_silence_threshold(fp: &StructuralFingerprint) -> bool {
        fp.rms < LEADING_SILENCE_RMS || fp.loudness_db < LEADING_SILENCE_DB
    }

    fn detect_leading_silence_and_onset(
        leading_fps: &[&StructuralFingerprint],
        timeline: Option<&FeatureTimeline>,
    ) -> (f32, f32) {
        if let Some(tl) = timeline
            && !tl.frames().is_empty()
            && tl.analyzed_start_secs() <= 0.25
        {
            let mut silence_end = 0.0f32;
            let mut found_non_silent = false;
            let mut first_onset = None;

            for f in tl.frames() {
                if f.timestamp_secs > INTRO_ANALYSIS_WINDOW_SECS {
                    break;
                }
                let is_silent = f.rms < LEADING_SILENCE_RMS || f.loudness_db < LEADING_SILENCE_DB;
                if !found_non_silent && !is_silent {
                    silence_end = f.timestamp_secs.max(0.0);
                    found_non_silent = true;
                }
                if found_non_silent
                    && first_onset.is_none()
                    && (f.loudness_db >= -42.0 || f.rms >= 0.008 || f.spectral_flux >= 0.08)
                {
                    first_onset = Some(f.timestamp_secs.max(silence_end));
                    break;
                }
            }

            if found_non_silent {
                let onset_from_transients = tl
                    .transients()
                    .iter()
                    .find(|tr| tr.timestamp_secs >= silence_end && tr.timestamp_secs <= INTRO_ANALYSIS_WINDOW_SECS)
                    .map(|tr| tr.timestamp_secs);
                let onset = match (first_onset, onset_from_transients) {
                    (Some(a), Some(b)) => a.min(b),
                    (Some(a), None) => a,
                    (None, Some(b)) => b,
                    (None, None) => silence_end,
                };
                return (silence_end, onset.max(silence_end));
            }
        }

        // Fingerprint-based fallback
        let mut silence_end = 0.0f32;
        let mut found_non_silent = false;
        let mut first_onset = None;

        for &fp in leading_fps {
            let is_silent = Self::is_below_silence_threshold(fp);
            if !found_non_silent {
                if is_silent {
                    silence_end = fp.end_secs;
                } else {
                    silence_end = fp.start_secs.max(0.0);
                    found_non_silent = true;
                }
            }
            if found_non_silent
                && first_onset.is_none()
                && (fp.loudness_db >= -42.0 || fp.rms >= 0.015 || fp.onset_density >= 0.05)
            {
                first_onset = Some(fp.start_secs.max(silence_end));
                break;
            }
        }

        let onset = first_onset.unwrap_or(silence_end).max(silence_end);
        (silence_end, onset)
    }

    fn score_intro_acoustics(
        intro_blocks: &[&StructuralFingerprint],
        first_onset_secs: f32,
        intro_end_secs: f32,
    ) -> (f32, f32, f32, f32, Option<f32>, f32) {
        if intro_blocks.is_empty() {
            return (0.50, 0.50, 0.0, 0.0, None, 0.25);
        }

        let n = intro_blocks.len();
        let n_f = n as f32;

        // 1. Motif distinctiveness (tonality / non-flatness + chroma focus + melodic pitch + centroid motion)
        let mut tonality_sum = 0.0f32;
        let mut chroma_focus_sum = 0.0f32;
        let mut mel_pitches: Vec<f32> = Vec::new();
        let mut cent_sum = 0.0f32;
        let mut vocal_sum = 0.0f32;
        let mut conf_sum = 0.0f32;

        for &fp in intro_blocks {
            tonality_sum += (1.0 - fp.spectral_flatness).clamp(0.0, 1.0);
            let mut norm_c = fp.chroma;
            if normalize_chroma_in_place(&mut norm_c) {
                // Top-3 pitch-class energy concentration: 1.0 for pure triads/melodies, 0.0 for flat white chroma
                let mut sq: [f32; 12] = [0.0; 12];
                for (k, &v) in norm_c.iter().enumerate() {
                    sq[k] = v * v;
                }
                sq.sort_by(|a, b| b.partial_cmp(a).unwrap_or(Ordering::Equal));
                let top3_energy = sq[0] + sq[1] + sq[2];
                chroma_focus_sum += ((top3_energy - 0.25) / 0.75).clamp(0.0, 1.0);
            }
            if fp.melodic_pitch_hz > 50.0 {
                mel_pitches.push(fp.melodic_pitch_hz);
            }
            cent_sum += fp.spectral_centroid_norm;
            vocal_sum += fp.vocal_prob;
            conf_sum += fp.confidence;
        }

        let tonality = tonality_sum / n_f;
        let chroma_focus = chroma_focus_sum / n_f;
        let mean_cent = cent_sum / n_f;
        let cent_var = intro_blocks
            .iter()
            .map(|f| (f.spectral_centroid_norm - mean_cent).powi(2))
            .sum::<f32>()
            / n_f;
        let centroid_motion = (cent_var.sqrt() * 5.0).clamp(0.0, 1.0);

        let motif_distinctiveness = if !mel_pitches.is_empty() {
            let mel_presence = (mel_pitches.len() as f32 / n_f).clamp(0.0, 1.0);
            let mel_mean = mel_pitches.iter().sum::<f32>() / mel_pitches.len() as f32;
            let mel_std = (mel_pitches.iter().map(|&p| (p - mel_mean).powi(2)).sum::<f32>()
                / mel_pitches.len() as f32)
                .sqrt();
            let mel_movement = (mel_std / mel_mean.max(80.0) * 4.0).clamp(0.0, 1.0);
            let mel_score = 0.55 * mel_presence + 0.45 * mel_movement;
            (0.35 * tonality + 0.30 * chroma_focus + 0.22 * mel_score + 0.13 * centroid_motion).clamp(0.0, 1.0)
        } else {
            (0.45 * tonality + 0.40 * chroma_focus + 0.15 * centroid_motion).clamp(0.0, 1.0)
        };

        // 2. Harmonic development (step chord motion + harmonic dispersion across intro blocks)
        let harmonic_development = if n >= 2 {
            let mut step_change_sum = 0.0f32;
            let mut mean_chroma = [0.0f32; 12];
            for &f in intro_blocks {
                for (k, &v) in f.chroma.iter().enumerate() {
                    mean_chroma[k] += v;
                }
            }
            let has_mean = normalize_chroma_in_place(&mut mean_chroma);

            for w in intro_blocks.windows(2) {
                let mut ca = w[0].chroma;
                let mut cb = w[1].chroma;
                if normalize_chroma_in_place(&mut ca) && normalize_chroma_in_place(&mut cb) {
                    step_change_sum += 1.0 - cosine_similarity_shifted(&ca, &cb, 0);
                }
            }
            let mean_step = step_change_sum / (n - 1) as f32;
            let step_motion = (mean_step * 2.4).clamp(0.0, 1.0);

            let dispersion = if has_mean {
                let mut disp_sum = 0.0f32;
                for &f in intro_blocks {
                    let mut c = f.chroma;
                    if normalize_chroma_in_place(&mut c) {
                        disp_sum += 1.0 - cosine_similarity_shifted(&c, &mean_chroma, 0);
                    }
                }
                ((disp_sum / n_f) * 3.0).clamp(0.0, 1.0)
            } else {
                0.0
            };

            (0.45 * step_motion + 0.55 * dispersion).clamp(0.0, 1.0)
        } else {
            0.0
        };

        // 3. Structural buildup (rising energy, onset density, brightness contour)
        let (structural_buildup, buildup_start_secs) = if n >= 2 {
            let mid = n / 2;
            let first_rms = intro_blocks[..mid].iter().map(|f| f.rms).sum::<f32>() / mid as f32;
            let second_rms = intro_blocks[mid..].iter().map(|f| f.rms).sum::<f32>() / (n - mid) as f32;
            let first_onset = intro_blocks[..mid].iter().map(|f| f.onset_density).sum::<f32>() / mid as f32;
            let second_onset = intro_blocks[mid..].iter().map(|f| f.onset_density).sum::<f32>() / (n - mid) as f32;
            let first_cent = intro_blocks[..mid].iter().map(|f| f.spectral_centroid_norm).sum::<f32>() / mid as f32;
            let second_cent =
                intro_blocks[mid..].iter().map(|f| f.spectral_centroid_norm).sum::<f32>() / (n - mid) as f32;

            let rms_rise = ((second_rms - first_rms) / second_rms.max(0.05)).clamp(0.0, 1.0);
            let onset_rise = ((second_onset - first_onset) / second_onset.max(0.15)).clamp(0.0, 1.0);
            let cent_rise = ((second_cent - first_cent) / 0.25).clamp(0.0, 1.0);
            let buildup = (0.50 * rms_rise + 0.30 * onset_rise + 0.20 * cent_rise).clamp(0.0, 1.0);

            let start_ts = intro_blocks
                .iter()
                .find(|f| f.rms > first_rms * 1.15 || f.onset_density > first_onset * 1.15)
                .map(|f| f.start_secs);

            (buildup, start_ts)
        } else {
            (0.0, None)
        };

        // 4. Low-information redundancy (repeated static ambient/drum loop)
        let intro_active_dur = (intro_end_secs - first_onset_secs).max(0.0);
        let len_factor = ((intro_active_dur - 4.0) / 12.0).clamp(0.0, 1.0);
        let self_sim = if n >= 2 {
            let owned: Vec<StructuralFingerprint> = intro_blocks.iter().map(|&&f| f).collect();
            let mut best = Self::lag_autocorrelation(&owned, 1);
            for lag in [2usize, 4] {
                if owned.len() > lag {
                    best = best.max(Self::lag_autocorrelation(&owned, lag));
                }
            }
            best
        } else {
            0.0
        };

        let mean_vocal = vocal_sum / n_f;
        let mut low_info_redundancy = (0.40 * self_sim
            + 0.25 * (1.0 - harmonic_development)
            + 0.20 * (1.0 - structural_buildup)
            + 0.15 * (1.0 - motif_distinctiveness))
            * (0.45 + 0.55 * len_factor);
        if mean_vocal >= 0.35 {
            low_info_redundancy *= 0.35;
        }
        low_info_redundancy = low_info_redundancy.clamp(0.0, 1.0);

        let mean_conf = (conf_sum / n_f).clamp(0.0, 1.0);
        let sufficiency = (n_f / 4.0).clamp(0.30, 1.0);
        let intro_conf = (mean_conf * sufficiency).clamp(0.15, 0.95);

        (
            motif_distinctiveness,
            harmonic_development,
            structural_buildup,
            low_info_redundancy,
            buildup_start_secs,
            intro_conf,
        )
    }

    fn snap_pre_vocal_downbeat(
        vocal_entry_secs: f32,
        first_onset_secs: f32,
        leading_fps: &[&StructuralFingerprint],
    ) -> f32 {
        // Look for the latest downbeat-aligned fingerprint start 0.5..4.5s before main vocal entry
        let best = leading_fps
            .iter()
            .filter(|f| {
                f.is_downbeat_aligned
                    && f.start_secs >= first_onset_secs
                    && f.start_secs <= vocal_entry_secs - 0.5
                    && vocal_entry_secs - f.start_secs <= 4.5
            })
            .max_by(|a, b| a.start_secs.partial_cmp(&b.start_secs).unwrap_or(Ordering::Equal));

        if let Some(fp) = best {
            fp.start_secs
        } else {
            (vocal_entry_secs - 2.0).max(first_onset_secs).max(0.0)
        }
    }

    fn block_pair_distance(a: &StructuralFingerprint, b: &StructuralFingerprint) -> f32 {
        let mut ca = a.chroma;
        let mut cb = b.chroma;
        let ta = normalize_chroma_in_place(&mut ca);
        let tb = normalize_chroma_in_place(&mut cb);
        let chroma_d = if ta && tb {
            1.0 - cosine_similarity_shifted(&ca, &cb, 0)
        } else if !ta && !tb {
            0.0
        } else {
            1.0
        };

        let vocal_d = (a.vocal_prob - b.vocal_prob).abs();
        let rms_d = (a.rms - b.rms).abs() / a.rms.max(b.rms).max(0.08);
        let cent_d = ((a.spectral_centroid_norm - b.spectral_centroid_norm).abs() / 0.45).min(1.0);
        let flat_d = ((a.spectral_flatness - b.spectral_flatness).abs() / 0.45).min(1.0);
        let timbre_d = 0.60 * cent_d + 0.40 * flat_d;
        let onset_d = (a.onset_density - b.onset_density).abs() / a.onset_density.max(b.onset_density).max(0.25);
        let bass_d = (a.bass_ratio - b.bass_ratio).abs() / a.bass_ratio.max(b.bass_ratio).max(0.25);

        (0.35 * chroma_d + 0.20 * vocal_d + 0.15 * rms_d + 0.15 * timbre_d + 0.08 * onset_d + 0.07 * bass_d)
            .clamp(0.0, 1.0)
    }

    fn window_mean_distance(left: &[StructuralFingerprint], right: &[StructuralFingerprint]) -> f32 {
        let mean_left = average_fingerprints(left);
        let mean_right = average_fingerprints(right);
        Self::block_pair_distance(&mean_left, &mean_right)
    }

    fn effective_total_duration(context: &CompactStructuralContext) -> f32 {
        let fp_end = context.fingerprints.last().map_or(0.0, |f| f.end_secs);
        context.source_duration_secs.unwrap_or(fp_end).max(fp_end)
    }

    fn track_energy_stats(fps: &[StructuralFingerprint]) -> (f32, f32) {
        let mut sum = 0.0f32;
        let mut max_rms = 0.0f32;
        let mut count = 0usize;
        for f in fps {
            if !f.is_silent() {
                sum += f.rms;
                max_rms = max_rms.max(f.rms);
                count += 1;
            }
        }
        if count == 0 {
            (0.0, 0.0)
        } else {
            (sum / count as f32, max_rms)
        }
    }
}

fn average_fingerprints(slice: &[StructuralFingerprint]) -> StructuralFingerprint {
    if slice.is_empty() {
        return StructuralFingerprint::default();
    }
    let n = slice.len() as f32;
    let mut out = StructuralFingerprint {
        start_secs: slice[0].start_secs,
        end_secs: slice[slice.len() - 1].end_secs,
        ..Default::default()
    };
    let mut loud_sum = 0.0f32;
    let mut flat_sum = 0.0f32;
    for f in slice {
        for (k, &v) in f.chroma.iter().enumerate() {
            out.chroma[k] += v;
        }
        out.bass_ratio += f.bass_ratio;
        out.rms += f.rms;
        loud_sum += f.loudness_db;
        out.onset_density += f.onset_density;
        out.spectral_centroid_norm += f.spectral_centroid_norm;
        flat_sum += f.spectral_flatness;
        out.vocal_prob += f.vocal_prob;
        out.confidence += f.confidence;
    }
    normalize_chroma_in_place(&mut out.chroma);
    out.bass_ratio /= n;
    out.rms /= n;
    out.loudness_db = loud_sum / n;
    out.onset_density /= n;
    out.spectral_centroid_norm /= n;
    out.spectral_flatness = flat_sum / n;
    out.vocal_prob /= n;
    out.confidence /= n;
    out
}

fn normalize_chroma_in_place(chroma: &mut [f32; 12]) -> bool {
    let mut norm_sq = 0.0f32;
    for &c in chroma.iter() {
        norm_sq += c * c;
    }
    let norm = norm_sq.sqrt();
    if norm > 1e-5 {
        for c in chroma.iter_mut() {
            *c /= norm;
        }
        true
    } else {
        *chroma = [0.0; 12];
        false
    }
}

fn dominant_pitch_class(chroma: &[f32; 12]) -> Option<u8> {
    chroma
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(Ordering::Equal))
        .filter(|&(_, &v)| v > 0.25)
        .map(|(idx, _)| idx as u8)
}

/// Cosine similarity between two 12-bin chroma vectors where `b` is circularly transposed
/// by `shift` semitones relative to `a` (so `a[k]` compares against `b[(k + shift) mod 12]`).
fn cosine_similarity_shifted(a: &[f32; 12], b: &[f32; 12], shift: i32) -> f32 {
    let mut dot = 0.0f32;
    let mut na = 0.0f32;
    let mut nb = 0.0f32;
    for (k, &ak) in a.iter().enumerate() {
        let kb = ((k as i32 + shift).rem_euclid(12)) as usize;
        let bk = b[kb];
        dot += ak * bk;
        na += ak * ak;
        nb += bk * bk;
    }
    let denom = (na * nb).sqrt();
    if denom > 1e-6 {
        (dot / denom).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn pitch_class_similarity(pc_a: u8, pc_b: u8, shift: i32) -> f32 {
    let expected = ((pc_a as i32 + shift).rem_euclid(12)) as u8;
    let target = pc_b % 12;
    if expected == target {
        1.0
    } else {
        let dist = ((expected as i32 - target as i32).rem_euclid(12)).min(
            (target as i32 - expected as i32).rem_euclid(12),
        );
        if dist == 5 {
            // Perfect fourth/fifth relationship
            0.35
        } else {
            0.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automix::analysis::structure::fingerprints::{AnalysisResolution, CoverageInterval};
    use crate::automix::analysis::vocals::{VocalAnalysis, VocalEntryCandidate, VocalEntryKind};

    fn triad_chroma(root: usize) -> [f32; 12] {
        let mut c = [0.0f32; 12];
        c[root % 12] = 1.0;
        c[(root + 4) % 12] = 0.80;
        c[(root + 7) % 12] = 0.90;
        normalize_chroma_in_place(&mut c);
        c
    }

    fn minor_chroma(root: usize) -> [f32; 12] {
        let mut c = [0.0f32; 12];
        c[root % 12] = 1.0;
        c[(root + 3) % 12] = 0.82;
        c[(root + 7) % 12] = 0.88;
        normalize_chroma_in_place(&mut c);
        c
    }

    #[derive(Clone, Copy)]
    struct SectionSpec {
        blocks: usize,
        block_dur: f32,
        chroma: [f32; 12],
        bass_pc: Option<u8>,
        bass_ratio: f32,
        rms: f32,
        loudness_db: f32,
        onset_density: f32,
        centroid_norm: f32,
        flatness: f32,
        vocal_prob: f32,
        melodic_pitch_hz: f32,
    }

    fn chorus_spec(root: usize) -> SectionSpec {
        SectionSpec {
            blocks: 4,
            block_dur: 2.0,
            chroma: triad_chroma(root),
            bass_pc: Some((root % 12) as u8),
            bass_ratio: 0.42,
            rms: 0.62,
            loudness_db: -4.2,
            onset_density: 0.65,
            centroid_norm: 0.48,
            flatness: 0.14,
            vocal_prob: 0.82,
            melodic_pitch_hz: 440.0,
        }
    }

    fn verse_spec(root: usize) -> SectionSpec {
        SectionSpec {
            blocks: 4,
            block_dur: 2.0,
            chroma: minor_chroma(root),
            bass_pc: Some((root % 12) as u8),
            bass_ratio: 0.26,
            rms: 0.34,
            loudness_db: -9.5,
            onset_density: 0.30,
            centroid_norm: 0.28,
            flatness: 0.22,
            vocal_prob: 0.65,
            melodic_pitch_hz: 310.0,
        }
    }

    fn bridge_spec() -> SectionSpec {
        SectionSpec {
            blocks: 4,
            block_dur: 2.0,
            chroma: minor_chroma(6), // F# minor — harmonically contrasting
            bass_pc: Some(6),
            bass_ratio: 0.18,
            rms: 0.44,
            loudness_db: -7.2,
            onset_density: 0.16,
            centroid_norm: 0.66,
            flatness: 0.09,
            vocal_prob: 0.40,
            melodic_pitch_hz: 523.0,
        }
    }

    fn build_context_from_specs(specs: &[SectionSpec], source_duration_override: Option<f32>) -> CompactStructuralContext {
        let mut fps = Vec::new();
        let mut cursor = 0.0f32;
        for spec in specs {
            for _ in 0..spec.blocks {
                fps.push(StructuralFingerprint {
                    start_secs: cursor,
                    end_secs: cursor + spec.block_dur,
                    chroma: spec.chroma,
                    bass_pc: spec.bass_pc,
                    bass_ratio: spec.bass_ratio,
                    rms: spec.rms,
                    loudness_db: spec.loudness_db,
                    onset_density: spec.onset_density,
                    spectral_centroid_norm: spec.centroid_norm,
                    spectral_flatness: spec.flatness,
                    vocal_prob: spec.vocal_prob,
                    melodic_pitch_hz: spec.melodic_pitch_hz,
                    is_downbeat_aligned: true,
                    confidence: 0.90,
                });
                cursor += spec.block_dur;
            }
        }

        let mut ctx = CompactStructuralContext {
            fingerprints: fps,
            coverage_intervals: vec![CoverageInterval {
                start_secs: 0.0,
                end_secs: cursor,
                resolution: AnalysisResolution::DetailedWindow,
            }],
            source_duration_secs: Some(source_duration_override.unwrap_or(cursor)),
            coverage_ratio: 0.0,
            is_complete_coverage: false,
            confidence: 0.0,
        };
        ctx.recompute_coverage();
        ctx
    }

    #[test]
    fn test_arbitrary_n_repeated_choruses() {
        for &n in &[1usize, 2, 3, 5, 10, 12] {
            let mut specs = Vec::new();
            for i in 0..n {
                // Distinct contrasting separator verse/interlude before each chorus
                let sep_root = (2 + (i * 3) % 9) % 12;
                let mut sep = verse_spec(sep_root);
                // Ensure separator differs from C major chorus
                if sep_root == 0 {
                    sep = verse_spec(5);
                }
                specs.push(sep);
                specs.push(chorus_spec(0)); // C major chorus repeated N times
            }

            let ctx = build_context_from_specs(&specs, None);
            let analysis = RepetitionAnalyzer::analyze(&ctx, None, None);

            let chorus_fam = analysis
                .families
                .iter()
                .max_by_key(|f| f.occurrences.len())
                .expect("Must detect at least one family");

            assert_eq!(
                chorus_fam.occurrences.len(),
                n,
                "Expected exactly {n} occurrences for arbitrary-N chorus test, got {}",
                chorus_fam.occurrences.len()
            );

            for (idx, occ) in chorus_fam.occurrences.iter().enumerate() {
                assert_eq!(occ.occurrence_index, (idx + 1) as u32);
                assert_eq!(occ.known_occurrence_count, n as u32);
            }

            let first = &chorus_fam.occurrences[0];
            assert!(
                first.musical_importance >= 0.85,
                "First occurrence must have high musical_importance (>= 0.85), got {}",
                first.musical_importance
            );
            assert!(
                first.redundancy_likelihood <= 0.10,
                "First occurrence must have low redundancy_likelihood (<= 0.10), got {}",
                first.redundancy_likelihood
            );

            if n == 1 {
                assert_eq!(chorus_fam.kind, RepetitionSectionKind::BridgeOrUnique);
                assert!(first.musical_importance >= 0.88);
                assert_eq!(first.redundancy_likelihood, 0.0);
            } else {
                let last = chorus_fam.occurrences.last().unwrap();
                assert!(
                    last.redundancy_likelihood >= 0.55,
                    "Final redundant chorus (N={n}) should have elevated redundancy (>= 0.55), got {}",
                    last.redundancy_likelihood
                );
            }
        }
    }

    #[test]
    fn test_key_modulated_final_chorus_protected() {
        let mut modulated_final = chorus_spec(1); // +1 semitone modulation (C -> C#)
        modulated_final.rms = 0.74;
        modulated_final.loudness_db = -2.4;
        modulated_final.centroid_norm = 0.56;
        modulated_final.vocal_prob = 0.90;

        let specs = vec![
            verse_spec(9),
            chorus_spec(0), // Chorus 1 (C)
            verse_spec(9),
            chorus_spec(0), // Chorus 2 (C)
            bridge_spec(),
            modulated_final, // Climactic modulated final chorus (+1 semitone, C#)
        ];

        let ctx = build_context_from_specs(&specs, None);
        let analysis = RepetitionAnalyzer::analyze(&ctx, None, None);

        let chorus_fam = analysis
            .families
            .iter()
            .find(|f| f.occurrences.len() == 3)
            .expect("Modulated final chorus must cluster with earlier choruses into 3-occurrence family");

        assert!(
            chorus_fam.is_key_modulated,
            "Family must record is_key_modulated = true"
        );
        let final_occ = &chorus_fam.occurrences[2];
        assert!(
            final_occ.is_key_modulated,
            "Final chorus occurrence must be flagged is_key_modulated = true"
        );
        assert!(
            final_occ.arrangement_lift > 0.20,
            "Modulated climactic chorus must have arrangement_lift > 0.20, got {}",
            final_occ.arrangement_lift
        );
        assert!(
            final_occ.musical_importance >= 0.78,
            "Modulated climactic chorus must be protected with musical_importance >= 0.78, got {}",
            final_occ.musical_importance
        );
        assert!(
            final_occ.redundancy_likelihood <= 0.30,
            "Modulated climactic chorus must keep conservative redundancy <= 0.30, got {}",
            final_occ.redundancy_likelihood
        );
    }

    #[test]
    fn test_unique_bridge_future_content_protection() {
        // Verse 1, Chorus 1, Verse 2, Chorus 2, Unique Bridge, Chorus 3, Chorus 4 (back-to-back!)
        let mut chorus4_fade = chorus_spec(0);
        chorus4_fade.rms = 0.50;
        chorus4_fade.loudness_db = -6.0;

        let specs = vec![
            verse_spec(9),
            chorus_spec(0), // Chorus 1
            verse_spec(9),
            chorus_spec(0), // Chorus 2 (BEFORE unique bridge!)
            bridge_spec(),  // Unique Bridge
            chorus_spec(0), // Chorus 3 (AFTER bridge)
            chorus4_fade,   // Chorus 4 (AFTER bridge, fading)
        ];

        let ctx = build_context_from_specs(&specs, None);
        let analysis = RepetitionAnalyzer::analyze(&ctx, None, None);

        let bridge_fam = analysis
            .families
            .iter()
            .find(|f| f.kind == RepetitionSectionKind::BridgeOrUnique && f.occurrences.len() == 1)
            .expect("Unique bridge must be classified as BridgeOrUnique");
        assert!(bridge_fam.occurrences[0].musical_importance >= 0.88);
        assert_eq!(bridge_fam.occurrences[0].redundancy_likelihood, 0.0);

        let chorus_fam = analysis
            .families
            .iter()
            .find(|f| f.occurrences.len() == 4)
            .expect("All 4 choruses (including back-to-back Chorus 3 & 4) must cluster together");

        let c2 = &chorus_fam.occurrences[1];
        let c3 = &chorus_fam.occurrences[2];
        let c4 = &chorus_fam.occurrences[3];

        assert!(
            c2.future_unique_content_risk >= 0.70,
            "Chorus 2 before unique bridge must have future_unique_content_risk >= 0.70, got {}",
            c2.future_unique_content_risk
        );
        assert!(
            c2.redundancy_likelihood <= 0.25,
            "Chorus 2 redundancy must be strongly damped by bridge protection, got {}",
            c2.redundancy_likelihood
        );
        assert!(
            c3.future_unique_content_risk <= 0.15,
            "Post-bridge Chorus 3 should have low future risk, got {}",
            c3.future_unique_content_risk
        );
        assert!(
            c3.redundancy_likelihood >= 0.55 && c4.redundancy_likelihood >= 0.55,
            "Post-bridge Choruses 3 & 4 should have high redundancy (got c3={}, c4={})",
            c3.redundancy_likelihood,
            c4.redundancy_likelihood
        );
    }

    #[test]
    fn test_false_positive_rejection_same_chroma_different_arrangement() {
        // Two sections with IDENTICAL C-major chroma, but completely different vocals, timbre, and onset density
        let sec_a = SectionSpec {
            blocks: 4,
            block_dur: 2.0,
            chroma: triad_chroma(0),
            bass_pc: Some(0),
            bass_ratio: 0.45,
            rms: 0.65,
            loudness_db: -3.8,
            onset_density: 0.85,
            centroid_norm: 0.72,
            flatness: 0.08,
            vocal_prob: 0.90,
            melodic_pitch_hz: 440.0,
        };
        let sec_b = SectionSpec {
            blocks: 4,
            block_dur: 2.0,
            chroma: triad_chroma(0), // identical key/chroma!
            bass_pc: Some(0),
            bass_ratio: 0.45,
            rms: 0.60, // even similar energy!
            loudness_db: -4.4,
            onset_density: 0.06, // completely different rhythm
            centroid_norm: 0.14, // completely different timbre
            flatness: 0.70,      // completely different spectral flatness
            vocal_prob: 0.02,    // completely different vocals
            melodic_pitch_hz: 0.0,
        };

        let ctx = build_context_from_specs(&[sec_a, sec_b], None);
        let analysis = RepetitionAnalyzer::analyze(&ctx, None, None);

        assert!(
            analysis.families.len() >= 2,
            "Sections sharing only chroma must NOT be clustered into the same family (got {} families)",
            analysis.families.len()
        );
        for fam in &analysis.families {
            assert_eq!(
                fam.occurrences.len(),
                1,
                "Anti-false-positive gate must keep mismatched sections in singleton families"
            );
        }
    }

    #[test]
    fn test_false_positive_rejection_same_energy_different_chroma() {
        // Two sections with identical energy, vocals, timbre, and rhythm, but completely different chroma/harmony
        let sec_a = chorus_spec(0); // C major
        let mut sec_b = chorus_spec(6); // F# major (tritone away, zero chroma overlap)
        sec_b.bass_pc = Some(6);

        let ctx = build_context_from_specs(&[sec_a, sec_b], None);
        let analysis = RepetitionAnalyzer::analyze(&ctx, None, None);

        assert!(
            analysis.families.len() >= 2,
            "Sections with completely different chroma/harmony must NOT cluster even with identical energy/vocals"
        );
    }

    #[test]
    fn test_incomplete_coverage_conservative_risk_and_confidence() {
        // Only first 40s of a 200s track analyzed (coverage_ratio = 0.20)
        let specs = vec![
            verse_spec(9),
            chorus_spec(0), // Chorus 1 (8..16s)
            verse_spec(9),
            chorus_spec(0), // Chorus 2 (24..32s)
            verse_spec(9),  // (32..40s)
        ];

        let ctx = build_context_from_specs(&specs, Some(200.0));
        assert!((ctx.coverage_ratio - 0.20).abs() < 0.01);
        assert!(!ctx.is_complete_coverage);

        let analysis = RepetitionAnalyzer::analyze(&ctx, None, None);
        assert!((analysis.coverage_completeness - 0.20).abs() < 0.01);
        assert!(
            analysis.overall_confidence < 0.55,
            "Incomplete coverage must scale overall_confidence conservatively, got {}",
            analysis.overall_confidence
        );

        let chorus_fam = analysis
            .families
            .iter()
            .find(|f| f.occurrences.len() == 2)
            .expect("Must detect 2 choruses within covered 40s");

        for occ in &chorus_fam.occurrences {
            assert!((occ.coverage_completeness - 0.20).abs() < 0.01);
            assert!(
                occ.future_unique_content_risk >= 0.65,
                "Uncovered future track must raise future_unique_content_risk >= 0.65, got {}",
                occ.future_unique_content_risk
            );
            assert!(
                occ.redundancy_likelihood <= 0.25,
                "Uncovered future track must damp redundancy conservatively, got {}",
                occ.redundancy_likelihood
            );
        }
    }

    #[test]
    fn test_intro_importance_distinctive_harmonic_melodic() {
        // 16s distinctive harmonic/melodic intro with 4-chord progression (C -> Am -> F -> G),
        // low flatness, rising energy/brightness, melodic contour, followed by vocal verse
        let chords = [
            (triad_chroma(0), 330.0f32, 0.22f32, 0.30f32),
            (triad_chroma(0), 392.0f32, 0.26f32, 0.34f32),
            (minor_chroma(9), 440.0f32, 0.30f32, 0.38f32),
            (minor_chroma(9), 493.8f32, 0.34f32, 0.42f32),
            (triad_chroma(5), 523.2f32, 0.40f32, 0.46f32),
            (triad_chroma(5), 493.8f32, 0.44f32, 0.50f32),
            (triad_chroma(7), 587.3f32, 0.50f32, 0.55f32),
            (triad_chroma(7), 659.2f32, 0.56f32, 0.60f32),
        ];

        let mut fps = Vec::new();
        let mut t = 0.0f32;
        for (chroma, pitch, rms, cent) in chords {
            fps.push(StructuralFingerprint {
                start_secs: t,
                end_secs: t + 2.0,
                chroma,
                bass_pc: dominant_pitch_class(&chroma),
                bass_ratio: 0.30,
                rms,
                loudness_db: 20.0 * rms.log10(),
                onset_density: 0.35 + t * 0.02,
                spectral_centroid_norm: cent,
                spectral_flatness: 0.08,
                vocal_prob: 0.05,
                melodic_pitch_hz: pitch,
                is_downbeat_aligned: true,
                confidence: 0.90,
            });
            t += 2.0;
        }
        // Main vocal verse starting at 16.0s
        for _ in 0..8 {
            fps.push(StructuralFingerprint {
                start_secs: t,
                end_secs: t + 2.0,
                chroma: triad_chroma(0),
                bass_pc: Some(0),
                bass_ratio: 0.40,
                rms: 0.62,
                loudness_db: -4.1,
                onset_density: 0.65,
                spectral_centroid_norm: 0.50,
                spectral_flatness: 0.14,
                vocal_prob: 0.85,
                melodic_pitch_hz: 440.0,
                is_downbeat_aligned: true,
                confidence: 0.90,
            });
            t += 2.0;
        }

        let mut ctx = CompactStructuralContext {
            fingerprints: fps,
            coverage_intervals: vec![CoverageInterval {
                start_secs: 0.0,
                end_secs: t,
                resolution: AnalysisResolution::DetailedWindow,
            }],
            source_duration_secs: Some(t),
            ..Default::default()
        };
        ctx.recompute_coverage();

        let vocals = VocalAnalysis {
            first_main_entry: Some(VocalEntryCandidate {
                timestamp_secs: 16.0,
                kind: VocalEntryKind::MainSustained,
                confidence: 0.92,
                phrase_index: 0,
            }),
            ..Default::default()
        };

        let analysis = RepetitionAnalyzer::analyze(&ctx, None, Some(&vocals));
        let intro = &analysis.intro_importance;

        assert!(
            intro.importance_score >= 0.60,
            "Distinctive harmonic/melodic intro must yield importance_score >= 0.60, got {}",
            intro.importance_score
        );
        assert!(intro.motif_distinctiveness >= 0.60);
        assert!(intro.harmonic_development >= 0.45);
        assert!(
            intro.recommended_entry_candidates[0].preserves_important_intro,
            "TrackStart candidate must preserve important intro"
        );
        assert!(
            intro
                .recommended_entry_candidates
                .iter()
                .any(|c| c.kind == IncomingEntryKind::PreVocalDownbeat),
            "Should emit PreVocalDownbeat when vocals.first_main_entry exists"
        );
        assert!(
            !intro
                .recommended_entry_candidates
                .iter()
                .any(|c| c.kind == IncomingEntryKind::AfterRedundantIntro),
            "Distinctive intro must NEVER emit AfterRedundantIntro"
        );
    }

    #[test]
    fn test_intro_importance_leading_silence_and_flat_redundant_loop() {
        let mut fps = Vec::new();
        // 2.5s of leading digital silence (-80 dBFS)
        fps.push(StructuralFingerprint {
            start_secs: 0.0,
            end_secs: 1.25,
            rms: 0.0001,
            loudness_db: -80.0,
            spectral_flatness: 1.0,
            confidence: 0.85,
            ..Default::default()
        });
        fps.push(StructuralFingerprint {
            start_secs: 1.25,
            end_secs: 2.5,
            rms: 0.0001,
            loudness_db: -80.0,
            spectral_flatness: 1.0,
            confidence: 0.85,
            ..Default::default()
        });

        // 16s of flat, unvarying, high-flatness repetitive loop (2.5..18.5s)
        let flat_chroma = [1.0f32 / (12.0f32).sqrt(); 12];
        let mut t = 2.5f32;
        for _ in 0..8 {
            fps.push(StructuralFingerprint {
                start_secs: t,
                end_secs: t + 2.0,
                chroma: flat_chroma,
                bass_pc: None,
                bass_ratio: 0.25,
                rms: 0.25,
                loudness_db: -12.0,
                onset_density: 0.20,
                spectral_centroid_norm: 0.30,
                spectral_flatness: 0.75,
                vocal_prob: 0.0,
                melodic_pitch_hz: 0.0,
                is_downbeat_aligned: true,
                confidence: 0.90,
            });
            t += 2.0;
        }

        // Main vocal chorus starting at 18.5s
        for _ in 0..8 {
            fps.push(StructuralFingerprint {
                start_secs: t,
                end_secs: t + 2.0,
                chroma: triad_chroma(0),
                bass_pc: Some(0),
                bass_ratio: 0.45,
                rms: 0.65,
                loudness_db: -3.7,
                onset_density: 0.70,
                spectral_centroid_norm: 0.55,
                spectral_flatness: 0.12,
                vocal_prob: 0.85,
                melodic_pitch_hz: 440.0,
                is_downbeat_aligned: true,
                confidence: 0.90,
            });
            t += 2.0;
        }

        let mut ctx = CompactStructuralContext {
            fingerprints: fps,
            coverage_intervals: vec![CoverageInterval {
                start_secs: 0.0,
                end_secs: t,
                resolution: AnalysisResolution::DetailedWindow,
            }],
            source_duration_secs: Some(t),
            ..Default::default()
        };
        ctx.recompute_coverage();

        let analysis = RepetitionAnalyzer::analyze(&ctx, None, None);
        let intro = &analysis.intro_importance;

        assert!(
            (intro.leading_silence_secs - 2.5).abs() < 0.05,
            "Expected ~2.5s leading silence, got {}",
            intro.leading_silence_secs
        );
        assert!(
            intro.importance_score < 0.45,
            "Flat repetitive loop intro must yield importance_score < 0.45, got {}",
            intro.importance_score
        );
        assert!(
            intro.low_info_redundancy >= 0.55,
            "Flat repetitive loop must yield elevated low_info_redundancy, got {}",
            intro.low_info_redundancy
        );
        assert!(
            intro
                .recommended_entry_candidates
                .iter()
                .any(|c| c.kind == IncomingEntryKind::AfterLeadingSilence && (c.timestamp_secs - 2.5).abs() < 0.05),
            "Must produce AfterLeadingSilence candidate at ~2.5s"
        );
        assert!(
            intro
                .recommended_entry_candidates
                .iter()
                .any(|c| c.kind == IncomingEntryKind::AfterRedundantIntro && (c.timestamp_secs - 18.5).abs() < 0.5),
            "Must produce AfterRedundantIntro candidate at ~18.5s"
        );
    }

    #[test]
    fn test_variable_duration_and_minus_two_semitone_modulation() {
        let mut extended_chorus = chorus_spec(0);
        extended_chorus.blocks = 6; // 12s extended chorus vs 8s original

        let mut down_modulated = chorus_spec(10); // -2 semitones from C (Bb major)
        down_modulated.rms = 0.70;
        down_modulated.loudness_db = -3.0;

        let specs = vec![
            verse_spec(9),
            chorus_spec(0),  // 8s chorus (C)
            verse_spec(9),
            extended_chorus, // 12s extended chorus (C)
            bridge_spec(),
            down_modulated,  // 8s chorus modulated -2 semitones (Bb)
        ];

        let ctx = build_context_from_specs(&specs, None);
        let analysis = RepetitionAnalyzer::analyze(&ctx, None, None);

        let chorus_fam = analysis
            .families
            .iter()
            .find(|f| f.occurrences.len() == 3)
            .expect("Variable-duration and -2 semitone modulated choruses must cluster into 3-occurrence family");
        assert!(chorus_fam.is_key_modulated);
        assert!(chorus_fam.occurrences[2].is_key_modulated);
        assert!(chorus_fam.occurrences[2].musical_importance >= 0.78);
    }

    #[test]
    fn test_back_to_back_periodic_progression_splits_into_arbitrary_n() {
        // 5 consecutive back-to-back repetitions of a 4-bar chord loop (C -> G -> Am -> F) with NO verses
        let progression = [
            triad_chroma(0),
            triad_chroma(7),
            minor_chroma(9),
            triad_chroma(5),
        ];
        let mut fps = Vec::new();
        let mut t = 0.0f32;
        for _rep in 0..5 {
            for &ch in &progression {
                fps.push(StructuralFingerprint {
                    start_secs: t,
                    end_secs: t + 2.0,
                    chroma: ch,
                    bass_pc: dominant_pitch_class(&ch),
                    bass_ratio: 0.40,
                    rms: 0.58,
                    loudness_db: -4.7,
                    onset_density: 0.60,
                    spectral_centroid_norm: 0.48,
                    spectral_flatness: 0.14,
                    vocal_prob: 0.10,
                    melodic_pitch_hz: 0.0,
                    is_downbeat_aligned: true,
                    confidence: 0.90,
                });
                t += 2.0;
            }
        }

        let mut ctx = CompactStructuralContext {
            fingerprints: fps,
            coverage_intervals: vec![CoverageInterval {
                start_secs: 0.0,
                end_secs: t,
                resolution: AnalysisResolution::DetailedWindow,
            }],
            source_duration_secs: Some(t),
            ..Default::default()
        };
        ctx.recompute_coverage();

        let analysis = RepetitionAnalyzer::analyze(&ctx, None, None);
        let loop_fam = analysis
            .families
            .iter()
            .max_by_key(|f| f.occurrences.len())
            .expect("Must detect repeating instrumental loop family");

        assert_eq!(loop_fam.kind, RepetitionSectionKind::InstrumentalLoop);
        assert_eq!(
            loop_fam.occurrences.len(),
            5,
            "5 back-to-back 4-bar progressions must split into 5 occurrences, got {}",
            loop_fam.occurrences.len()
        );
    }

    #[test]
    fn test_low_confidence_or_empty_intro_preserves_conservatively() {
        let empty_ctx = CompactStructuralContext::default();
        let analysis = RepetitionAnalyzer::analyze(&empty_ctx, None, None);
        assert!(analysis.intro_importance.importance_score >= 0.60);
        assert!(analysis.intro_importance.recommended_entry_candidates[0].preserves_important_intro);
        assert!(
            !analysis
                .intro_importance
                .recommended_entry_candidates
                .iter()
                .any(|c| c.kind == IncomingEntryKind::AfterRedundantIntro)
        );
    }
}
