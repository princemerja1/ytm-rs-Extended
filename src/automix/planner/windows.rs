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
    /// Returns the effective musical ending timestamp on the outgoing track, trimming dead trailing silence
    /// detected either by energy boundaries or structural silence segmentation.
    pub fn effective_outgoing_end(timeline: Option<&FeatureTimeline>, total_duration_secs: f32) -> f32 {
        let mut effective = total_duration_secs;
        if let Some(tl) = timeline {
            if let Some(bounds) = tl.boundaries()
                && bounds.content_end_secs > tl.analyzed_start_secs() + 1.0
                && bounds.content_end_secs <= total_duration_secs
                && bounds.lead_out_silence_secs >= 0.35
            {
                effective = effective.min(bounds.content_end_secs.clamp(1.0, total_duration_secs));
            }
            if let Some(structure) = tl.structure()
                && let Some(last_seg) = structure.segments.last()
                && last_seg.kind == SegmentKind::Silence
                && last_seg.start_time_secs > tl.analyzed_start_secs() + 1.0
                && last_seg.duration_secs >= 0.50
            {
                effective = effective.min(last_seg.start_time_secs.clamp(1.0, total_duration_secs));
            }
        }
        effective
    }

    /// Discovers candidate exit windows near the end of the outgoing track.
    pub fn find_outgoing_windows(
        timeline: Option<&FeatureTimeline>,
        total_duration_secs: f32,
    ) -> Vec<TransitionWindow> {
        let mut windows = Vec::with_capacity(8);

        if total_duration_secs <= 1.0 {
            return windows;
        }

        let effective_end = Self::effective_outgoing_end(timeline, total_duration_secs);
        // Look within the final 45 seconds of the track (or 50% for short tracks)
        let search_start = (effective_end - 45.0).max(effective_end * 0.50).max(0.0);

        if let Some(tl) = timeline {
            // 1. Natural Fade-out or Cold Ending detected from energy boundaries
            if let Some(bounds) = tl.boundaries() {
                if bounds.fade_out_secs >= 1.5 {
                    let fade_start = (effective_end - bounds.fade_out_secs).max(search_start);
                    windows.push(TransitionWindow {
                        start_secs: fade_start,
                        end_secs: effective_end,
                        window_type: WindowType::FadeOut,
                        mean_loudness_db: -20.0,
                        has_vocals: false,
                        confidence: 0.85,
                    });
                } else if bounds.lead_out_silence_secs >= 0.35 {
                    windows.push(TransitionWindow {
                        start_secs: (effective_end - 4.0).max(search_start),
                        end_secs: effective_end,
                        window_type: WindowType::ColdEnding,
                        mean_loudness_db: -16.0,
                        has_vocals: false,
                        confidence: 0.80,
                    });
                }
            }

            // 2. Vocal Exit detection: after final vocal phrase finishes (including decay tail)
            if let Some(vocals) = tl.vocals()
                && let Some(exit) = &vocals.final_exit
            {
                let exit_start = exit.decay_end_secs.max(search_start);
                if exit_start < effective_end - 0.3 {
                    windows.push(TransitionWindow {
                        start_secs: exit_start,
                        end_secs: effective_end,
                        window_type: WindowType::PostVocalTail,
                        mean_loudness_db: -18.0,
                        has_vocals: false,
                        confidence: exit.confidence,
                    });
                }
            }

            // 3. Structural Outro / Breakdown / Phrase windows
            if let Some(structure) = tl.structure() {
                for seg in &structure.segments {
                    if seg.end_time_secs >= search_start && seg.start_time_secs < effective_end {
                        let w_type = match seg.kind {
                            SegmentKind::Outro => WindowType::OutroSection,
                            SegmentKind::Breakdown | SegmentKind::Drop => WindowType::EnergyDrop,
                            SegmentKind::FadeEnding => WindowType::FadeOut,
                            SegmentKind::AbruptEnding => WindowType::ColdEnding,
                            _ => WindowType::PhraseBoundary,
                        };
                        windows.push(TransitionWindow {
                            start_secs: seg.start_time_secs.max(search_start),
                            end_secs: seg.end_time_secs.min(effective_end),
                            window_type: w_type,
                            mean_loudness_db: -16.0,
                            has_vocals: seg.vocal_density > 0.25,
                            confidence: seg.confidence,
                        });
                    }
                }
            }
        }

        // 4. Fallback natural outro window anchored at effective_end
        if windows.is_empty() {
            let win_start = (effective_end - 16.0).max(search_start);
            windows.push(TransitionWindow {
                start_secs: win_start,
                end_secs: effective_end,
                window_type: WindowType::OutroSection,
                mean_loudness_db: -16.0,
                has_vocals: false,
                confidence: 0.50,
            });
        }

        windows
    }

    /// Discovers candidate entry windows near the beginning of the incoming track.
    /// Note: `start_secs` is always 0.0 so Deck B never silently skips meaningful opening content.
    pub fn find_incoming_windows(
        timeline: Option<&FeatureTimeline>,
        total_duration_secs: f32,
    ) -> Vec<TransitionWindow> {
        let mut windows = Vec::with_capacity(6);

        if total_duration_secs <= 1.0 {
            return windows;
        }

        let max_intro = 30.0f32.min(total_duration_secs * 0.40);

        if let Some(tl) = timeline {
            // Prefer first sustained main vocal entry (skipping brief spoken intros/ad-libs when a main phrase follows)
            let first_main_vocal = tl.vocals().and_then(|v| {
                v.first_main_entry
                    .as_ref()
                    .or(v.first_entry.as_ref())
                    .map(|e| e.timestamp_secs)
                    .or_else(|| v.phrases.first().map(|p| p.start_time_secs))
            });

            if let Some(entry_secs) = first_main_vocal
                && entry_secs >= 0.8
            {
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
                && first_seg.end_time_secs >= 1.0
            {
                windows.push(TransitionWindow {
                    start_secs: 0.0,
                    end_secs: first_seg.end_time_secs.min(max_intro),
                    window_type: WindowType::IntroStart,
                    mean_loudness_db: -16.0,
                    has_vocals: first_seg.vocal_density > 0.25,
                    confidence: first_seg.confidence,
                });
            }
        }

        // Fallback default intro window starting at 0.0s
        if windows.is_empty() {
            windows.push(TransitionWindow {
                start_secs: 0.0,
                end_secs: max_intro.min(16.0),
                window_type: WindowType::IntroStart,
                mean_loudness_db: -16.0,
                has_vocals: false,
                confidence: 0.50,
            });
        }

        windows
    }
}
