//! Discovery of candidate transition windows on outgoing and incoming tracks.

use crate::automix::analysis::structure::SegmentKind;
use crate::automix::analysis::timeline::FeatureTimeline;

/// Type of transition window opportunity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowType {
    /// Outgoing outro section or natural decay.
    OutroSection,
    /// Outgoing vocal phrase has ended; clean instrumental tail follows.
    PostVocalTail,
    /// Structural energy drop or breakdown section.
    EnergyDrop,
    /// Natural musical fade-out.
    FadeOut,
    /// Cold stop / abrupt silence at track conclusion.
    ColdEnding,
    /// Incoming track natural beginning (0.0s).
    IntroStart,
    /// Incoming track window strictly prior to first sustained vocal entry.
    PreVocalIntro,
    /// Downbeat or phrase boundary.
    PhraseBoundary,
}

/// A candidate transition window located on an audio track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransitionWindow {
    /// Start timestamp in source seconds.
    pub start_secs: f32,
    /// End timestamp in source seconds.
    pub end_secs: f32,
    /// Type of window opportunity.
    pub window_type: WindowType,
    /// Average RMS loudness in dBFS across window.
    pub mean_loudness_db: f32,
    /// Whether vocals are present during this window.
    pub has_vocals: bool,
    /// Confidence in window boundary detection [0.0, 1.0].
    pub confidence: f32,
}

impl TransitionWindow {
    #[inline]
    pub fn duration_secs(&self) -> f32 {
        (self.end_secs - self.start_secs).max(0.0)
    }
}

/// Discovers candidate transition windows from timeline feature evidence.
pub struct WindowFinder;

impl WindowFinder {
    /// Discovers candidate exit windows near the end of the outgoing track.
    pub fn find_outgoing_windows(
        timeline: Option<&FeatureTimeline>,
        total_duration_secs: f32,
    ) -> Vec<TransitionWindow> {
        let mut windows = Vec::with_capacity(8);

        if total_duration_secs <= 1.0 {
            return windows;
        }

        // Look within the final 45 seconds of the track (or 50% for short tracks)
        let search_start = (total_duration_secs - 45.0).max(total_duration_secs * 0.50).max(0.0);

        if let Some(tl) = timeline {
            // 1. Structural Outro / Breakdown windows
            if let Some(structure) = tl.structure() {
                for seg in &structure.segments {
                    if seg.end_time_secs >= search_start {
                        let w_type = match seg.kind {
                            SegmentKind::Outro => WindowType::OutroSection,
                            SegmentKind::Breakdown | SegmentKind::Drop => WindowType::EnergyDrop,
                            SegmentKind::FadeEnding => WindowType::FadeOut,
                            SegmentKind::AbruptEnding => WindowType::ColdEnding,
                            _ => WindowType::PhraseBoundary,
                        };
                        windows.push(TransitionWindow {
                            start_secs: seg.start_time_secs.max(search_start),
                            end_secs: seg.end_time_secs.min(total_duration_secs),
                            window_type: w_type,
                            mean_loudness_db: -16.0,
                            has_vocals: false,
                            confidence: structure.overall_confidence,
                        });
                    }
                }
            }

            // 2. Vocal Exit detection: after final vocal phrase ends
            if let Some(vocals) = tl.vocals()
                && let Some(last_phrase) = vocals.phrases.last()
            {
                let exit_start = last_phrase.decay_end_secs.max(search_start);
                if exit_start < total_duration_secs {
                    windows.push(TransitionWindow {
                        start_secs: exit_start,
                        end_secs: total_duration_secs,
                        window_type: WindowType::PostVocalTail,
                        mean_loudness_db: -18.0,
                        has_vocals: false,
                        confidence: vocals.confidence.overall_confidence,
                    });
                }
            }
        }

        // 3. Fallback natural outro window if no structural windows discovered
        if windows.is_empty() {
            let win_start = (total_duration_secs - 15.0).max(search_start);
            windows.push(TransitionWindow {
                start_secs: win_start,
                end_secs: total_duration_secs,
                window_type: WindowType::OutroSection,
                mean_loudness_db: -16.0,
                has_vocals: false,
                confidence: 0.50,
            });
        }

        windows
    }

    /// Discovers candidate entry windows near the beginning of the incoming track.
    pub fn find_incoming_windows(
        timeline: Option<&FeatureTimeline>,
        total_duration_secs: f32,
    ) -> Vec<TransitionWindow> {
        let mut windows = Vec::with_capacity(6);

        if total_duration_secs <= 1.0 {
            return windows;
        }

        // Window 1: Natural track start (0.0s) up to 15-30s
        let max_intro = 30.0f32.min(total_duration_secs * 0.40);

        if let Some(tl) = timeline {
            // Check for first sustained vocal entry
            let first_vocal_entry = tl.vocals().and_then(|v| {
                v.first_entry.as_ref().map(|e| e.timestamp_secs).or_else(|| v.phrases.first().map(|p| p.start_time_secs))
            });

            if let Some(entry_secs) = first_vocal_entry
                && entry_secs > 1.5
            {
                // Pre-vocal instrumental intro window
                windows.push(TransitionWindow {
                    start_secs: 0.0,
                    end_secs: entry_secs.min(max_intro),
                    window_type: WindowType::PreVocalIntro,
                    mean_loudness_db: -16.0,
                    has_vocals: false,
                    confidence: 0.90,
                });
            }

            // Check structural Intro segment
            if let Some(structure) = tl.structure()
                && let Some(first_seg) = structure.segments.first()
                && first_seg.kind == SegmentKind::Intro
            {
                windows.push(TransitionWindow {
                    start_secs: 0.0,
                    end_secs: first_seg.end_time_secs.min(max_intro),
                    window_type: WindowType::IntroStart,
                    mean_loudness_db: -16.0,
                    has_vocals: false,
                    confidence: structure.overall_confidence,
                });
            }
        }

        // Fallback default intro window starting at 0.0s
        if windows.is_empty() {
            windows.push(TransitionWindow {
                start_secs: 0.0,
                end_secs: max_intro.min(15.0),
                window_type: WindowType::IntroStart,
                mean_loudness_db: -16.0,
                has_vocals: false,
                confidence: 0.50,
            });
        }

        windows
    }
}
