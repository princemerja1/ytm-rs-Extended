//! Discovery of candidate transition windows on outgoing and incoming tracks.

use std::cmp::Ordering;

use crate::automix::analysis::structure::{
    IncomingEntryKind, IncomingEntryPoint, RepetitionSectionKind, SegmentKind,
};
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
    /// Outgoing redundant repetition occurrence (2nd/3rd/Nth chorus or loop with low future unique risk; Phase 6.3).
    RedundantRepetition,
}

/// An eligible outgoing early-exit opportunity anchored on a redundant repetition occurrence (Phase 6.3).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutgoingRepetitionExit {
    /// Earliest executable start timestamp inside this redundant occurrence (seconds).
    pub start_secs: f32,
    /// End timestamp of this redundant occurrence clamped to effective track end (seconds).
    pub end_secs: f32,
    /// Repetition family identifier.
    pub family_id: u32,
    /// 1-based occurrence index within `family_id` (>= 2).
    pub occurrence_index: u32,
    /// Estimated redundancy likelihood [0.0, 1.0].
    pub redundancy_likelihood: f32,
    /// Estimated risk [0.0, 1.0] of skipping unique or important later content.
    pub future_unique_content_risk: f32,
    /// Multi-descriptor acoustic similarity confidence [0.0, 1.0].
    pub similarity_confidence: f32,
    /// Estimated musical importance [0.0, 1.0].
    pub musical_importance: f32,
}

impl OutgoingRepetitionExit {
    #[inline]
    pub fn duration_secs(&self) -> f32 {
        (self.end_secs - self.start_secs).max(0.0)
    }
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

    /// Returns detected leading silence duration in seconds on the incoming track,
    /// combining `EnergyBoundaries` and `IntroImportanceEstimate`.
    pub fn incoming_leading_silence_secs(timeline: Option<&FeatureTimeline>) -> f32 {
        let Some(tl) = timeline else {
            return 0.0;
        };
        let bounds_sil = tl
            .boundaries()
            .filter(|b| b.lead_in_silence_secs >= 0.25)
            .map(|b| b.lead_in_silence_secs.max(b.content_start_secs).max(0.0))
            .unwrap_or(0.0);
        let intro_sil = tl
            .structure()
            .and_then(|s| s.repetition.as_ref())
            .map(|r| r.intro_importance.leading_silence_secs.max(0.0))
            .unwrap_or(0.0);
        bounds_sil.max(intro_sil)
    }

    /// Discovers future redundant repetition exit opportunities anywhere in the outgoing track
    /// (unrestricted by the 45-second tail cap), strictly protecting unique bridges, solos,
    /// climactic final choruses, and unanalyzed future audio.
    pub fn find_redundant_outgoing_exits(
        timeline: Option<&FeatureTimeline>,
        cur_out_secs: f32,
        effective_end: f32,
    ) -> Vec<OutgoingRepetitionExit> {
        let mut exits = Vec::new();
        let Some(tl) = timeline else {
            return exits;
        };
        let Some(rep) = tl.structure().and_then(|s| s.repetition.as_ref()) else {
            return exits;
        };

        // Pre-collect unique/high-importance sections as defense-in-depth future protection
        let mut protected_later: Vec<(u32, f32)> = Vec::new();
        for fam in &rep.families {
            for occ in &fam.occurrences {
                let is_unique_body = occ.known_occurrence_count == 1
                    && !matches!(fam.kind, RepetitionSectionKind::Outro | RepetitionSectionKind::Intro);
                if is_unique_body || occ.musical_importance >= 0.72 {
                    protected_later.push((occ.section_id, occ.start_secs));
                }
            }
        }

        for fam in &rep.families {
            // REV-06: Never treat VerseLike, Intro, or BridgeOrUnique as redundant early exits.
            if matches!(
                fam.kind,
                RepetitionSectionKind::VerseLike
                    | RepetitionSectionKind::Intro
                    | RepetitionSectionKind::BridgeOrUnique
            ) {
                continue;
            }
            for occ in &fam.occurrences {
                // REV-06: Only genuinely redundant late repetitions may trigger early exit:
                // - 3rd+ occurrence of a ChorusLike/HookLike, OR
                // - FadeOutRepetition / InstrumentalLoop (>= 2nd occurrence) in the second half of the track.
                let eligible_occ = occ.occurrence_index >= 3
                    || (occ.occurrence_index >= 2
                        && matches!(
                            fam.kind,
                            RepetitionSectionKind::FadeOutRepetition | RepetitionSectionKind::InstrumentalLoop
                        ));
                if !eligible_occ
                    || occ.start_secs < effective_end * 0.45
                    || occ.redundancy_likelihood < 0.45
                    || occ.future_unique_content_risk >= 0.45
                {
                    continue;
                }

                // Defense-in-depth: never allow early exit if a unique/high-importance section follows
                let has_later_protected = protected_later
                    .iter()
                    .any(|&(sid, s_start)| sid != occ.section_id && s_start >= occ.end_secs - 0.25);
                if has_later_protected {
                    continue;
                }

                let start_secs = occ.start_secs.max(cur_out_secs).max(0.0);
                let end_secs = occ.end_secs.min(effective_end);
                // Require at least 1.0s of usable audio inside this occurrence ahead of playback
                if start_secs >= effective_end - 0.5 || end_secs - start_secs < 1.0 {
                    continue;
                }
                // Only allow entering an already-started occurrence if >= 2.0s remain, else require future start
                if occ.start_secs < cur_out_secs && end_secs - cur_out_secs < 2.0 {
                    continue;
                }

                exits.push(OutgoingRepetitionExit {
                    start_secs,
                    end_secs,
                    family_id: occ.family_id,
                    occurrence_index: occ.occurrence_index,
                    redundancy_likelihood: occ.redundancy_likelihood,
                    future_unique_content_risk: occ.future_unique_content_risk,
                    similarity_confidence: occ.similarity_confidence,
                    musical_importance: occ.musical_importance,
                });
            }
        }

        exits.sort_by(|a, b| {
            a.start_secs
                .partial_cmp(&b.start_secs)
                .unwrap_or(Ordering::Equal)
                .then_with(|| {
                    b.redundancy_likelihood
                        .partial_cmp(&a.redundancy_likelihood)
                        .unwrap_or(Ordering::Equal)
                })
                .then_with(|| a.family_id.cmp(&b.family_id))
        });

        exits
    }

    /// Discovers candidate exit windows on the outgoing track, combining:
    /// - Eligible redundant repetition occurrences anywhere in the track (no 45s cap)
    /// - Natural outro, post-vocal tail, energy drop, fade-out, and cold-ending windows near track end
    ///
    /// Always keeps at least one natural end-of-track window in the pool.
    pub fn find_outgoing_windows(
        timeline: Option<&FeatureTimeline>,
        total_duration_secs: f32,
    ) -> Vec<TransitionWindow> {
        let mut windows = Vec::with_capacity(12);

        if total_duration_secs <= 1.0 {
            return windows;
        }

        let effective_end = Self::effective_outgoing_end(timeline, total_duration_secs);
        // Natural end-of-track tail search window (final 45s or 50% for short tracks)
        let tail_search_start = (effective_end - 45.0).max(effective_end * 0.50).max(0.0);

        if let Some(tl) = timeline {
            // 0. Repetition-aware outgoing exit windows anywhere in the track (Phase 6.3)
            for exit in Self::find_redundant_outgoing_exits(Some(tl), 0.0, effective_end) {
                let frames = tl.frame_slice(exit.start_secs, exit.end_secs);
                let mean_loudness_db = if frames.is_empty() {
                    -14.0
                } else {
                    frames.iter().map(|f| f.loudness_db).sum::<f32>() / frames.len() as f32
                };
                let has_vocals = tl.vocals().is_some_and(|v| {
                    v.phrases
                        .iter()
                        .any(|p| p.end_time_secs > exit.start_secs && p.start_time_secs < exit.end_secs)
                });
                windows.push(TransitionWindow {
                    start_secs: exit.start_secs,
                    end_secs: exit.end_secs,
                    window_type: WindowType::RedundantRepetition,
                    mean_loudness_db,
                    has_vocals,
                    confidence: (exit.similarity_confidence * exit.redundancy_likelihood)
                        .sqrt()
                        .clamp(0.15, 1.0),
                });
            }

            // 1. Natural Fade-out or Cold Ending detected from energy boundaries
            if let Some(bounds) = tl.boundaries() {
                if bounds.fade_out_secs >= 1.5 {
                    let fade_start = (effective_end - bounds.fade_out_secs).max(tail_search_start);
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
                        start_secs: (effective_end - 4.0).max(tail_search_start),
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
                let exit_start = exit.decay_end_secs.max(tail_search_start);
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

            // 3. Structural Outro / Breakdown / Phrase windows near track conclusion
            if let Some(structure) = tl.structure() {
                for seg in &structure.segments {
                    if seg.end_time_secs >= tail_search_start && seg.start_time_secs < effective_end {
                        let w_type = match seg.kind {
                            SegmentKind::Outro => WindowType::OutroSection,
                            SegmentKind::Breakdown | SegmentKind::Drop => WindowType::EnergyDrop,
                            SegmentKind::FadeEnding => WindowType::FadeOut,
                            SegmentKind::AbruptEnding => WindowType::ColdEnding,
                            _ => WindowType::PhraseBoundary,
                        };
                        windows.push(TransitionWindow {
                            start_secs: seg.start_time_secs.max(tail_search_start),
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

        // 4. ALWAYS ensure at least one natural end-of-track outro window anchored at effective_end
        let has_natural_end = windows
            .iter()
            .any(|w| w.window_type != WindowType::RedundantRepetition && w.end_secs >= effective_end - 2.0);
        if !has_natural_end {
            let win_start = (effective_end - 16.0).max(tail_search_start);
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

    /// Discovers context-aware incoming track entry points (`0.0s` + safe nonzero entries).
    ///
    /// Rules (Phase 6.3):
    /// - Always includes `TrackStart` (`0.0s`).
    /// - Includes `AfterLeadingSilence` / `FirstMeaningfulOnset` when leading silence >= 0.25s.
    /// - Strictly preserves important intros (`importance_score >= 0.55` or `confidence < 0.35`):
    ///   ONLY `TrackStart` and `AfterLeadingSilence` / `FirstMeaningfulOnset` are allowed.
    /// - Includes `AfterRedundantIntro` / `IntroPhraseBoundary` / `PreVocalDownbeat` ONLY when
    ///   `importance_score < 0.45`, intro `confidence >= 0.35`, and candidate `confidence >= 0.45`.
    /// - Enforces `in_start < total_duration_secs - 5.0` for all nonzero entry points.
    pub fn find_incoming_entry_points(
        timeline: Option<&FeatureTimeline>,
        total_duration_secs: f32,
    ) -> Vec<IncomingEntryPoint> {
        let mut raw: Vec<IncomingEntryPoint> = Vec::with_capacity(6);
        let max_in_start = (total_duration_secs - 5.0).max(0.0);

        let track_start = IncomingEntryPoint {
            timestamp_secs: 0.0,
            kind: IncomingEntryKind::TrackStart,
            preserves_important_intro: true,
            confidence: 1.0,
        };

        if let Some(tl) = timeline
            && max_in_start > 0.25
        {
            // 1. EnergyBoundaries leading silence trimming (>= 0.25s)
            if let Some(bounds) = tl.boundaries()
                && bounds.lead_in_silence_secs >= 0.25
            {
                let sil_ts = bounds
                    .content_start_secs
                    .max(bounds.lead_in_silence_secs)
                    .clamp(0.0, max_in_start);
                if sil_ts >= 0.25 && sil_ts < max_in_start {
                    raw.push(IncomingEntryPoint {
                        timestamp_secs: sil_ts,
                        kind: IncomingEntryKind::AfterLeadingSilence,
                        preserves_important_intro: true,
                        confidence: 0.90,
                    });
                }
            }

            // 2. RepetitionAnalysis intro-importance recommended entry candidates
            if let Some(intro) = tl
                .structure()
                .and_then(|s| s.repetition.as_ref())
                .map(|r| &r.intro_importance)
            {
                let preserve_intro = intro.importance_score >= 0.55 || intro.confidence < 0.35;
                let allow_redundant_skip = !preserve_intro && intro.importance_score < 0.45;

                // Ensure leading silence detected by intro analyzer is always considered
                if intro.leading_silence_secs >= 0.25 && intro.leading_silence_secs < max_in_start {
                    raw.push(IncomingEntryPoint {
                        timestamp_secs: intro.leading_silence_secs,
                        kind: IncomingEntryKind::AfterLeadingSilence,
                        preserves_important_intro: true,
                        confidence: intro.confidence.max(0.75),
                    });
                }

                for &cand in &intro.recommended_entry_candidates {
                    if cand.timestamp_secs < 0.15 || cand.timestamp_secs >= max_in_start {
                        continue;
                    }
                    match cand.kind {
                        IncomingEntryKind::TrackStart => {}
                        IncomingEntryKind::AfterLeadingSilence | IncomingEntryKind::FirstMeaningfulOnset => {
                            if cand.preserves_important_intro
                                || cand.timestamp_secs <= intro.leading_silence_secs + 1.0
                            {
                                raw.push(cand);
                            }
                        }
                        IncomingEntryKind::AfterRedundantIntro
                        | IncomingEntryKind::IntroPhraseBoundary
                        | IncomingEntryKind::PreVocalDownbeat
                        | IncomingEntryKind::PreVerseBuildup => {
                            if allow_redundant_skip && cand.confidence >= 0.45 && cand.timestamp_secs >= 0.25 {
                                raw.push(cand);
                            }
                        }
                    }
                }
            }
        }

        // Deduplicate closely spaced nonzero entry points (within 0.15s), preferring higher confidence
        raw.sort_by(|a, b| {
            a.timestamp_secs
                .partial_cmp(&b.timestamp_secs)
                .unwrap_or(Ordering::Equal)
                .then_with(|| b.confidence.partial_cmp(&a.confidence).unwrap_or(Ordering::Equal))
        });

        let mut deduped_nonzero: Vec<IncomingEntryPoint> = Vec::with_capacity(raw.len());
        for cand in raw {
            if let Some(last) = deduped_nonzero.last_mut()
                && (last.timestamp_secs - cand.timestamp_secs).abs() < 0.15
            {
                if cand.confidence > last.confidence {
                    *last = cand;
                }
                continue;
            }
            deduped_nonzero.push(cand);
        }

        // Assemble bounded deterministic list (max 4 entries):
        // Prioritize AfterLeadingSilence/FirstMeaningfulOnset (if present) and TrackStart first,
        // then up to 2 highest-confidence redundant intro entries.
        let mut result = Vec::with_capacity(4);
        let mut silence_trimmed: Option<IncomingEntryPoint> = None;
        let mut redundant_entries: Vec<IncomingEntryPoint> = Vec::new();

        for cand in deduped_nonzero {
            match cand.kind {
                IncomingEntryKind::AfterLeadingSilence | IncomingEntryKind::FirstMeaningfulOnset => {
                    let better = silence_trimmed.is_none_or(|prev| {
                        (cand.kind == IncomingEntryKind::AfterLeadingSilence
                            && prev.kind != IncomingEntryKind::AfterLeadingSilence)
                            || cand.confidence > prev.confidence
                    });
                    if better {
                        silence_trimmed = Some(cand);
                    }
                }
                _ => redundant_entries.push(cand),
            }
        }

        if let Some(sil) = silence_trimmed {
            result.push(sil);
        }
        result.push(track_start);

        redundant_entries.sort_by(|a, b| {
            b.confidence
                .partial_cmp(&a.confidence)
                .unwrap_or(Ordering::Equal)
                .then_with(|| {
                    a.timestamp_secs
                        .partial_cmp(&b.timestamp_secs)
                        .unwrap_or(Ordering::Equal)
                })
        });
        for cand in redundant_entries.into_iter().take(2) {
            if result.len() < 4 {
                result.push(cand);
            }
        }

        result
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
