//! Meaningful vocal entry, exit, and instrumental transition window detection.

use crate::automix::analysis::vocals::activity::{VocalActivityFrame, VocalActivityState};
use crate::automix::analysis::vocals::phrases::VocalPhraseCandidate;

/// Categorical type of vocal entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VocalEntryKind {
    /// Sustained primary vocal entry (main singing or rap verse).
    MainSustained,
    /// Short spoken introduction or sample (< 1.5s).
    ShortSpokenIntro,
    /// Ad-lib, vocal sample, or transient hook.
    AdLibOrHook,
}

/// First meaningful vocal entry candidate.
#[derive(Clone, Debug, PartialEq)]
pub struct VocalEntryCandidate {
    /// Timestamp of vocal entry in seconds.
    pub timestamp_secs: f32,
    /// Inferred nature of the vocal entry.
    pub kind: VocalEntryKind,
    /// Entry detection confidence [0.0, 1.0].
    pub confidence: f32,
    /// Index into detected phrase list.
    pub phrase_index: usize,
}

/// Final vocal exit candidate before track outro/fade.
#[derive(Clone, Debug, PartialEq)]
pub struct VocalExitCandidate {
    /// Timestamp where final active vocal ends in seconds.
    pub timestamp_secs: f32,
    /// Estimated timestamp where reverb decay tail ends in seconds.
    pub decay_end_secs: f32,
    /// Exit detection confidence [0.0, 1.0].
    pub confidence: f32,
    /// Available instrumental duration following this exit in seconds.
    pub following_instrumental_duration_secs: f32,
}

/// Candidate instrumental-only window suitable for clean musical transition overlap.
#[derive(Clone, Debug, PartialEq)]
pub struct InstrumentalWindowCandidate {
    pub start_time_secs: f32,
    pub end_time_secs: f32,
    pub duration_secs: f32,
    pub confidence: f32,
}

/// Detector identifying first entry, final exit, and instrumental transition windows.
pub struct VocalEntryExitDetector;

impl VocalEntryExitDetector {
    /// Identify vocal entry candidates, exit candidates, and instrumental windows.
    pub fn detect(
        phrases: &[VocalPhraseCandidate],
        frames: &[VocalActivityFrame],
        track_duration_secs: f32,
    ) -> (Option<VocalEntryCandidate>, Option<VocalExitCandidate>, Vec<InstrumentalWindowCandidate>) {
        let analyzed_start = frames.first().map(|f| f.timestamp_secs).unwrap_or(0.0);
        let analyzed_end = frames
            .last()
            .map(|f| f.timestamp_secs.max(analyzed_start + track_duration_secs))
            .unwrap_or(analyzed_start + track_duration_secs);
        Self::detect_in_range(phrases, analyzed_start, analyzed_end)
    }

    /// Identify vocal entry candidates, exit candidates, and instrumental windows within absolute source range.
    pub fn detect_in_range(
        phrases: &[VocalPhraseCandidate],
        analyzed_start_secs: f32,
        analyzed_end_secs: f32,
    ) -> (Option<VocalEntryCandidate>, Option<VocalExitCandidate>, Vec<InstrumentalWindowCandidate>) {
        let span_dur = (analyzed_end_secs - analyzed_start_secs).max(0.0);
        if phrases.is_empty() {
            // Completely instrumental analyzed span
            let window = InstrumentalWindowCandidate {
                start_time_secs: analyzed_start_secs,
                end_time_secs: analyzed_end_secs,
                duration_secs: span_dur,
                confidence: 0.90,
            };
            return (None, None, vec![window]);
        }

        // 1. First Meaningful Entry:
        // Inspect early phrases: distinguish short spoken intros / ad-libs (< 1.5s) from main sustained singing
        let first_entry = phrases.first().map(|phrase| {
            let is_short = phrase.duration_secs < 1.5;
            let rel_start = phrase.start_time_secs - analyzed_start_secs;
            let kind = if is_short && rel_start < 12.0 {
                // If followed by another phrase after a gap > 3.0s, this was a spoken intro
                if phrases.len() > 1 && (phrases[1].start_time_secs - phrase.end_time_secs) > 3.0 {
                    VocalEntryKind::ShortSpokenIntro
                } else {
                    VocalEntryKind::AdLibOrHook
                }
            } else {
                VocalEntryKind::MainSustained
            };

            VocalEntryCandidate {
                timestamp_secs: phrase.start_time_secs,
                kind,
                confidence: phrase.confidence,
                phrase_index: 0,
            }
        });

        // 2. Final Vocal Exit:
        let last_phrase = phrases.last().unwrap();
        let following_duration = (analyzed_end_secs - last_phrase.decay_end_secs).max(0.0);
        let final_exit = Some(VocalExitCandidate {
            timestamp_secs: last_phrase.end_time_secs,
            decay_end_secs: last_phrase.decay_end_secs,
            confidence: last_phrase.confidence,
            following_instrumental_duration_secs: following_duration,
        });

        // 3. Instrumental-Only Transition Windows:
        let mut instrumental_windows = Vec::new();

        // Intro window (analyzed_start to first vocal phrase start)
        if phrases[0].start_time_secs - analyzed_start_secs > 1.5 {
            instrumental_windows.push(InstrumentalWindowCandidate {
                start_time_secs: analyzed_start_secs,
                end_time_secs: phrases[0].start_time_secs,
                duration_secs: phrases[0].start_time_secs - analyzed_start_secs,
                confidence: 0.88,
            });
        }

        // Mid-track instrumental breaks between vocal phrases (gaps >= 3.0 seconds)
        for i in 0..phrases.len() - 1 {
            let gap_start = phrases[i].decay_end_secs;
            let gap_end = phrases[i + 1].start_time_secs;
            if gap_end - gap_start >= 3.0 {
                instrumental_windows.push(InstrumentalWindowCandidate {
                    start_time_secs: gap_start,
                    end_time_secs: gap_end,
                    duration_secs: gap_end - gap_start,
                    confidence: 0.82,
                });
            }
        }

        // Outro window (final phrase decay to end of analyzed span)
        if following_duration >= 1.5 {
            instrumental_windows.push(InstrumentalWindowCandidate {
                start_time_secs: last_phrase.decay_end_secs,
                end_time_secs: analyzed_end_secs,
                duration_secs: following_duration,
                confidence: 0.88,
            });
        }

        (first_entry, final_exit, instrumental_windows)
    }

    /// Identify the first sustained main vocal phrase (skipping brief spoken intros / ad-libs < 1.5s if a sustained phrase follows).
    pub fn find_first_main_entry(
        phrases: &[VocalPhraseCandidate],
        first_entry: Option<&VocalEntryCandidate>,
    ) -> Option<VocalEntryCandidate> {
        for (idx, phrase) in phrases.iter().enumerate() {
            if phrase.duration_secs >= 1.5 {
                return Some(VocalEntryCandidate {
                    timestamp_secs: phrase.start_time_secs,
                    kind: VocalEntryKind::MainSustained,
                    confidence: phrase.confidence,
                    phrase_index: idx,
                });
            }
        }
        first_entry.cloned()
    }
}
