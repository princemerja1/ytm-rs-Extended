//! Heuristic musical phrase candidate detection (4, 8, 16-bar groupings).

use crate::automix::analysis::rhythm::downbeat::DownbeatEvent;

/// Categorical musical phrase type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhraseKind {
    Intro,
    Build,
    Main,
    Drop,
    Outro,
    Generic,
}

impl PhraseKind {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Intro => "Intro",
            Self::Build => "Build",
            Self::Main => "Main",
            Self::Drop => "Drop",
            Self::Outro => "Outro",
            Self::Generic => "Generic",
        }
    }
}

/// Heuristic musical phrase candidate grouping.
#[derive(Clone, Debug, PartialEq)]
pub struct PhraseCandidate {
    /// Phrase start time in seconds.
    pub start_time_secs: f32,
    /// Phrase end time in seconds.
    pub end_time_secs: f32,
    /// Number of bars in this phrase (e.g. 4, 8, 16, 32).
    pub bar_count: u32,
    /// Starting bar index.
    pub start_bar: u32,
    /// Confidence score [0.0, 1.0].
    pub confidence: f32,
    /// Inferred phrase type.
    pub kind: PhraseKind,
}

/// Detector identifying heuristic phrase boundaries from downbeats and structural audio contours.
pub struct PhraseDetector;

impl PhraseDetector {
    /// Detect phrase candidates from downbeat sequence and frame energy contours.
    pub fn detect(
        downbeats: &[DownbeatEvent],
        track_duration_secs: f32,
        rms_per_downbeat: &[f32],
    ) -> Vec<PhraseCandidate> {
        Self::detect_with_evidence(downbeats, 0.0, track_duration_secs, rms_per_downbeat, &[])
    }

    /// Evidence-driven phrase boundary detection combining downbeat bar structure,
    /// RMS energy transitions, and harmonic chroma shifts across candidate bar boundaries.
    pub fn detect_with_evidence(
        downbeats: &[DownbeatEvent],
        analyzed_start_secs: f32,
        analyzed_end_secs: f32,
        rms_per_downbeat: &[f32],
        chroma_shift_per_downbeat: &[f32],
    ) -> Vec<PhraseCandidate> {
        let span_secs = (analyzed_end_secs - analyzed_start_secs).max(1.0);
        if downbeats.len() < 4 {
            if let Some(first) = downbeats.first() {
                return vec![PhraseCandidate {
                    start_time_secs: first.time_secs,
                    end_time_secs: analyzed_end_secs.max(first.time_secs + 1.0),
                    bar_count: downbeats.len() as u32,
                    start_bar: 0,
                    confidence: 0.30,
                    kind: PhraseKind::Generic,
                }];
            }
            return Vec::new();
        }

        let num_bars = downbeats.len();

        // Compute structural change score at every downbeat bar boundary
        let mut boundary_strength = vec![0.0f32; num_bars];
        for b in 1..num_bars {
            let pre_start = b.saturating_sub(2);
            let post_end = (b + 2).min(num_bars);
            let pre_rms = if !rms_per_downbeat.is_empty() {
                let s = &rms_per_downbeat[pre_start..b.min(rms_per_downbeat.len())];
                if s.is_empty() { 0.0 } else { s.iter().sum::<f32>() / s.len() as f32 }
            } else {
                0.0
            };
            let post_rms = if b < rms_per_downbeat.len() {
                let s = &rms_per_downbeat[b..post_end.min(rms_per_downbeat.len())];
                if s.is_empty() { 0.0 } else { s.iter().sum::<f32>() / s.len() as f32 }
            } else {
                0.0
            };
            let rms_delta = (post_rms - pre_rms).abs() / (pre_rms.max(post_rms).max(0.05));
            let chroma_delta = chroma_shift_per_downbeat.get(b).copied().unwrap_or(0.0);
            boundary_strength[b] = (rms_delta * 0.55 + chroma_delta * 0.45).clamp(0.0, 1.0);
        }

        // Select phrase phase offset in {0, 1, 2, 3} that maximizes structural novelty on 4-bar multiples
        let mut best_offset = 0usize;
        let mut best_offset_score = -1.0f32;
        for offset in 0..4.min(num_bars) {
            let mut sum = 0.0f32;
            let mut count = 0usize;
            let mut idx = offset;
            while idx < num_bars {
                sum += boundary_strength[idx];
                count += 1;
                idx += 4;
            }
            let mean = if count > 0 { sum / count as f32 } else { 0.0 };
            if mean > best_offset_score {
                best_offset_score = mean;
                best_offset = offset;
            }
        }

        // Collect phrase start bar indices: always start at bar 0, then prefer evidence-backed 4/8-bar boundaries
        let mut starts = vec![0usize];
        let mut cur = if best_offset > 0 && best_offset < num_bars { best_offset } else { 4.min(num_bars) };
        while cur < num_bars {
            let last = *starts.last().unwrap();
            let dist = cur - last;
            let strong_evidence = boundary_strength[cur] >= 0.28;
            if (dist >= 4 && strong_evidence) || dist >= 8 {
                starts.push(cur);
            }
            cur += 4;
        }

        let mean_rms_all = if !rms_per_downbeat.is_empty() {
            rms_per_downbeat.iter().sum::<f32>() / rms_per_downbeat.len() as f32
        } else {
            0.15
        };

        let mut phrases = Vec::with_capacity(starts.len());
        for (i, &start_bar) in starts.iter().enumerate() {
            let next_bar = starts.get(i + 1).copied().unwrap_or(num_bars);
            let group_size = next_bar.saturating_sub(start_bar).max(1);
            let start_downbeat = &downbeats[start_bar];
            let end_time = if next_bar < num_bars {
                downbeats[next_bar].time_secs
            } else {
                analyzed_end_secs.max(downbeats[num_bars - 1].time_secs + 1.0)
            };

            let rel_pos = ((start_downbeat.time_secs - analyzed_start_secs) / span_secs).clamp(0.0, 1.0);
            let slice_end = next_bar.min(rms_per_downbeat.len());
            let avg_rms = if start_bar < slice_end {
                let slice = &rms_per_downbeat[start_bar..slice_end];
                slice.iter().sum::<f32>() / slice.len() as f32
            } else {
                mean_rms_all
            };

            let edge_strength = boundary_strength.get(start_bar).copied().unwrap_or(0.0);
            let db_conf = start_downbeat.confidence;
            // Honest evidence-based confidence: combines downbeat confidence and actual structural change
            let confidence = (0.35 * db_conf + 0.45 * edge_strength + 0.20 * if group_size % 4 == 0 { 1.0 } else { 0.4 })
                .clamp(0.25, 0.95);

            let kind = if rel_pos < 0.12 && avg_rms < mean_rms_all * 1.05 {
                PhraseKind::Intro
            } else if rel_pos > 0.85 && avg_rms <= mean_rms_all * 0.95 {
                PhraseKind::Outro
            } else if avg_rms > mean_rms_all * 1.15 {
                PhraseKind::Main
            } else if avg_rms < mean_rms_all * 0.70 {
                PhraseKind::Build
            } else {
                PhraseKind::Generic
            };

            phrases.push(PhraseCandidate {
                start_time_secs: start_downbeat.time_secs,
                end_time_secs: end_time,
                bar_count: group_size as u32,
                start_bar: start_bar as u32,
                confidence,
                kind,
            });
        }

        phrases
    }
}
