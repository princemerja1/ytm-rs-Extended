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
        _frames: &[VocalActivityFrame],
        track_duration_secs: f32,
    ) -> (Option<VocalEntryCandidate>, Option<VocalExitCandidate>, Vec<InstrumentalWindowCandidate>) {
        if phrases.is_empty() {
            // Completely instrumental track
            let window = InstrumentalWindowCandidate {
                start_time_secs: 0.0,
                end_time_secs: track_duration_secs,
                duration_secs: track_duration_secs,
                confidence: 0.90,
            };
            return (None, None, vec![window]);
        }

        // 1. First Meaningful Entry:
        // Inspect early phrases: distinguish short spoken intros / ad-libs (< 1.5s) from main sustained singing
        let first_entry = phrases.first().map(|phrase| {
            let is_short = phrase.duration_secs < 1.5;
            let kind = if is_short && phrase.start_time_secs < 10.0 {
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
        let following_duration = (track_duration_secs - last_phrase.decay_end_secs).max(0.0);
        let final_exit = Some(VocalExitCandidate {
            timestamp_secs: last_phrase.end_time_secs,
            decay_end_secs: last_phrase.decay_end_secs,
            confidence: last_phrase.confidence,
            following_instrumental_duration_secs: following_duration,
        });

        // 3. Instrumental-Only Transition Windows:
        let mut instrumental_windows = Vec::new();

        // Intro window (0.0 to first vocal phrase start)
        if phrases[0].start_time_secs > 2.0 {
            instrumental_windows.push(InstrumentalWindowCandidate {
                start_time_secs: 0.0,
                end_time_secs: phrases[0].start_time_secs,
                duration_secs: phrases[0].start_time_secs,
                confidence: 0.88,
            });
        }

        // Mid-track instrumental breaks between vocal phrases (gaps >= 4.0 seconds)
        for i in 0..phrases.len() - 1 {
            let gap_start = phrases[i].decay_end_secs;
            let gap_end = phrases[i + 1].start_time_secs;
            if gap_end - gap_start >= 4.0 {
                instrumental_windows.push(InstrumentalWindowCandidate {
                    start_time_secs: gap_start,
                    end_time_secs: gap_end,
                    duration_secs: gap_end - gap_start,
                    confidence: 0.82,
                });
            }
        }

        // Outro window (final phrase decay to end of track)
        if following_duration >= 2.0 {
            instrumental_windows.push(InstrumentalWindowCandidate {
                start_time_secs: last_phrase.decay_end_secs,
                end_time_secs: track_duration_secs,
                duration_secs: following_duration,
                confidence: 0.88,
            });
        }

        (first_entry, final_exit, instrumental_windows)
    }
}
