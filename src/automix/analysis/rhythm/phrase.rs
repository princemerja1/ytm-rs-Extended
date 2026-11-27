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
        if downbeats.len() < 4 {
            if let Some(first) = downbeats.first() {
                return vec![PhraseCandidate {
                    start_time_secs: first.time_secs,
                    end_time_secs: track_duration_secs.max(first.time_secs + 1.0),
                    bar_count: downbeats.len() as u32,
                    start_bar: 0,
                    confidence: 0.35,
                    kind: PhraseKind::Generic,
                }];
            }
            return Vec::new();
        }

        let num_bars = downbeats.len();
        // Determine natural grouping: 8-bar standard EDM/Pop phrase if >= 16 bars, else 4-bar
        let preferred_group = if num_bars >= 16 {
            8usize
        } else {
            4usize
        };

        let mut phrases = Vec::new();
        let mut cur_bar = 0usize;

        while cur_bar < num_bars {
            let bars_remaining = num_bars - cur_bar;
            let group_size = if bars_remaining >= preferred_group {
                preferred_group
            } else if bars_remaining >= 4 {
                4
            } else {
                bars_remaining
            };

            let start_downbeat = &downbeats[cur_bar];
            let end_downbeat_idx = (cur_bar + group_size).min(num_bars - 1);
            let end_time = if cur_bar + group_size < num_bars {
                downbeats[cur_bar + group_size].time_secs
            } else {
                track_duration_secs.max(downbeats[end_downbeat_idx].time_secs + 2.0)
            };

            // Heuristic phrase classification based on position and RMS energy
            let start_fraction = start_downbeat.time_secs / track_duration_secs.max(1.0);
            let avg_rms = if !rms_per_downbeat.is_empty() {
                let slice = &rms_per_downbeat[cur_bar..end_downbeat_idx.min(rms_per_downbeat.len())];
                if !slice.is_empty() {
                    slice.iter().sum::<f32>() / slice.len() as f32
                } else {
                    0.1
                }
            } else {
                0.1
            };

            let kind = if start_fraction < 0.12 {
                PhraseKind::Intro
            } else if start_fraction > 0.88 {
                PhraseKind::Outro
            } else if avg_rms > 0.35 {
                PhraseKind::Main
            } else {
                PhraseKind::Generic
            };

            phrases.push(PhraseCandidate {
                start_time_secs: start_downbeat.time_secs,
                end_time_secs: end_time,
                bar_count: group_size as u32,
                start_bar: cur_bar as u32,
                confidence: 0.70,
                kind,
            });

            cur_bar += group_size;
        }

        phrases
    }
}
