//! Phase 6 Intelligent Transition Planner subsystem.
//!
//! Synthesizes musical features from Phases 2-5 (beats, downbeats, musical phrases,
//! vocal activity, harmonic key, chord progression, and energy trajectories) to discover,
//! score, and select optimal, music-dependent DJ transition plans.

pub mod alignment;
pub mod candidates;
pub mod confidence;
pub mod constraints;
pub mod context;
pub mod diagnostics;
pub mod duration;
pub mod energy;
pub mod fallback;
pub mod harmony;
pub mod scoring;
pub mod selection;
pub mod styles;
pub mod types;
pub mod vocals;
pub mod windows;

#[cfg(test)]
pub mod tests;

use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::planner::candidates::CandidateGenerator;
use crate::automix::planner::context::TransitionContext;
use crate::automix::planner::fallback::FallbackPlanner;
use crate::automix::planner::selection::CandidateSelector;
use crate::automix::planner::types::TransitionPlan;
use crate::automix::planner::windows::{WindowFinder, WindowType};

/// Coordinator of intelligent transition planning.
#[derive(Default)]
pub struct TransitionPlanner;

impl TransitionPlanner {
    pub fn new() -> Self {
        Self
    }

    /// Returns the earliest musically eligible exit timestamp (in outgoing source seconds)
    /// at or after `cur_out_secs`, enabling proactive staging before early redundant choruses
    /// while strictly preserving unique bridges, solos, climaxes, and unanalyzed future audio.
    pub fn earliest_feasible_exit_secs(
        &self,
        outgoing_tl: &FeatureTimeline,
        cur_out_secs: f32,
        out_dur_secs: f32,
    ) -> f32 {
        if out_dur_secs <= 1.0 {
            return out_dur_secs.max(0.0);
        }
        let effective_end = WindowFinder::effective_outgoing_end(Some(outgoing_tl), out_dur_secs);
        let cur = cur_out_secs.clamp(0.0, effective_end);

        // Baseline natural end-of-track staging horizon (16s before effective musical end)
        let mut earliest = (effective_end - 16.0).max(cur);

        // Consider natural outro / fade-out / post-vocal tail windows within final 32s
        let tail_limit = (effective_end - 32.0).max(cur);
        for w in WindowFinder::find_outgoing_windows(Some(outgoing_tl), out_dur_secs) {
            if matches!(
                w.window_type,
                WindowType::OutroSection | WindowType::FadeOut | WindowType::PostVocalTail
            ) && w.start_secs >= tail_limit
                && w.start_secs < earliest
            {
                earliest = w.start_secs;
            }
        }

        // Consider any eligible future redundant repetition occurrence anywhere in the track
        if let Some(first_redundant) =
            WindowFinder::find_redundant_outgoing_exits(Some(outgoing_tl), cur, effective_end).first()
        {
            earliest = earliest.min(first_redundant.start_secs);
        }

        earliest.clamp(cur, effective_end)
    }

    /// Re-evaluates an existing incumbent plan using newly arrived musical features in `context`,
    /// ensuring fair apple-to-apple comparison between the incumbent and replacement candidates
    /// and refreshing all `predicted_overlap` metrics (audible overlap, repetition, intro metadata).
    pub fn reevaluate_plan(&self, incumbent: &TransitionPlan, context: &TransitionContext) -> TransitionPlan {
        let out_dur_secs = context.outgoing_duration_ms as f32 / 1000.0;
        let out_tl = context.outgoing_timeline.as_deref();
        let in_tl = context.incoming_timeline.as_deref();
        let effective_out_end = WindowFinder::effective_outgoing_end(out_tl, out_dur_secs);
        let is_cold_ending = out_tl
            .and_then(|t| t.boundaries())
            .is_some_and(|b| b.fade_out_secs < 0.8 && b.lead_out_silence_secs >= 0.35);
        let bpm_a = out_tl
            .and_then(|t| t.rhythm())
            .filter(|r| r.confidence.is_rhythmic)
            .map(|r| r.primary_bpm);
        let bpm_b = in_tl
            .and_then(|t| t.rhythm())
            .filter(|r| r.confidence.is_rhythmic)
            .map(|r| r.primary_bpm);
        let avg_bpm = match (bpm_a, bpm_b) {
            (Some(a), Some(b)) => Some((a + CandidateGenerator::fold_bpm_octave(a, b)) * 0.50),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let entry_kind = CandidateGenerator::infer_entry_kind(
            in_tl,
            incumbent.incoming_start_secs,
            Some(incumbent.predicted_overlap.incoming_entry_kind),
        );

        let mut reeval = CandidateGenerator::build_and_score_plan_with_entry(
            incumbent.plan_id,
            incumbent.style,
            incumbent.envelope,
            incumbent.outgoing_start_secs,
            incumbent.outgoing_end_secs,
            incumbent.incoming_start_secs,
            incumbent.incoming_end_secs,
            entry_kind,
            effective_out_end,
            is_cold_ending,
            bpm_a,
            bpm_b,
            avg_bpm,
            "incumbent-reeval",
            context,
        );
        // Preserve original armed output start frame so re-evaluation doesn't jitter clock anchors
        reeval.output_start_frame = incumbent.output_start_frame;
        if constraints::ConstraintValidator::validate(&reeval, context).is_err() {
            reeval.scores.feasibility_score = 0.0;
            reeval.status = types::PlanStatus::Cancelled;
        }
        reeval
    }

    /// Plans a music-dependent transition for the given contextual conditions.
    ///
    /// Evaluates candidate opportunities, scores all musical dimensions, enforces
    /// hard execution constraints, and selects the optimal plan or clean fallback.
    pub fn plan(&self, context: &TransitionContext) -> TransitionPlan {
        // 1. Generate bounded candidate plans
        let mut candidates = CandidateGenerator::generate_candidates(context);

        // Sort descending for clean top-5 diagnostic reporting
        candidates.sort_by(|a, b| {
            b.scores
                .overall_score
                .partial_cmp(&a.scores.overall_score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        log::info!(
            "automix: [PLANNER_EVAL] Evaluated {} candidates (out_gen={}, in_gen={}, out_pos={:.1}s/{:.1}s, in_dur={:.1}s, budget={:?})",
            candidates.len(),
            context.outgoing_generation,
            context.incoming_generation,
            context.current_outgoing_source_ms as f32 / 1000.0,
            context.outgoing_duration_ms as f32 / 1000.0,
            context.incoming_duration_ms as f32 / 1000.0,
            context.search_budget
        );

        for (idx, cand) in candidates
            .iter()
            .filter(|c| constraints::ConstraintValidator::validate(c, context).is_ok() && c.is_currently_executable())
            .take(5)
            .enumerate()
        {
            log::info!("automix: [CANDIDATE #{}] {}", idx + 1, diagnostics::PlannerDiagnostics::format_summary(cand));
        }

        // 2. Select the optimal executable candidate
        if let Some(best) = CandidateSelector::select_best(candidates, context) {
            log::info!(
                "automix: [SELECTED_PLAN] style={}, dur={:.2}s, score={:.2} | rationale: {}",
                best.style.as_str(),
                best.duration_secs,
                best.scores.overall_score,
                best.rationale
            );
            return best;
        }

        // 3. If no candidate satisfied constraints or execution requirements, fallback cleanly
        let fallback = FallbackPlanner::create_fallback(context, "No candidate met constraints; using safe fallback");
        log::warn!(
            "automix: [FALLBACK_PLAN] style={}, dur={:.2}s | rationale: {}",
            fallback.style.as_str(),
            fallback.duration_secs,
            fallback.rationale
        );
        fallback
    }
}

#[cfg(test)]
mod phase6_3_planner_tests {
    use std::sync::Arc;

    use crate::automix::analysis::chroma::ChromaVector;
    use crate::automix::analysis::energy::EnergyBoundaries;
    use crate::automix::analysis::harmony::chords::{ChordCandidate, ChordKind, ChordSegment};
    use crate::automix::analysis::harmony::key::MusicalKey;
    use crate::automix::analysis::harmony::{HarmonicAnalysis, HarmonicConfidence, KeyCandidate, Mode};
    use crate::automix::analysis::rhythm::tempo_map::TempoMap;
    use crate::automix::analysis::rhythm::{BeatEvent, DownbeatEvent, Meter, MeterKind, RhythmAnalysis, RhythmConfidence};
    use crate::automix::analysis::structure::{
        IncomingEntryKind, IncomingEntryPoint, IntroImportanceEstimate, RepetitionAnalysis, RepetitionFamily,
        RepetitionOccurrence, RepetitionSectionKind, SegmentKind, StructuralSegment, StructureAnalysis,
    };
    use crate::automix::analysis::timeline::{FeatureFrame, FeatureTimeline};
    use crate::automix::analysis::vocals::activity::{VocalActivityFrame, VocalActivityState};
    use crate::automix::analysis::vocals::confidence::VocalConfidence;
    use crate::automix::analysis::vocals::entry_exit::{VocalEntryCandidate, VocalEntryKind, VocalExitCandidate};
    use crate::automix::analysis::vocals::phrases::VocalPhraseCandidate;
    use crate::automix::analysis::vocals::VocalAnalysis;
    use crate::automix::planner::alignment::AlignmentEvaluator;
    use crate::automix::planner::candidates::CandidateGenerator;
    use crate::automix::planner::constraints::ConstraintValidator;
    use crate::automix::planner::context::{BufferHealth, SearchBudget, TransitionContext};
    use crate::automix::planner::harmony::LocalHarmonicEvaluation;
    use crate::automix::planner::scoring::TransitionScorer;
    use crate::automix::planner::styles::{ExecutionCapabilities, TransitionStyle};
    use crate::automix::planner::types::VocalRegime;
    use crate::automix::planner::vocals::VocalEvaluation;
    use crate::automix::planner::TransitionPlanner;

    fn build_full_timeline(
        duration_secs: f32,
        bpm: f32,
        tonic_pc: usize,
        rms_fn: impl Fn(f32) -> f32,
        vocal_ranges: &[(f32, f32)],
    ) -> FeatureTimeline {
        let rate = 22_050u32;
        let hop = 512usize;
        let hop_secs = hop as f32 / rate as f32;
        let n = (duration_secs / hop_secs).ceil() as usize;
        let mut frames = Vec::with_capacity(n);
        let mut vframes = Vec::with_capacity(n);
        let mut chroma_arr = [0.0f32; 12];
        chroma_arr[tonic_pc % 12] = 1.0;
        chroma_arr[(tonic_pc + 4) % 12] = 0.8;
        chroma_arr[(tonic_pc + 7) % 12] = 0.9;
        let chroma = ChromaVector::new(chroma_arr);

        for i in 0..n {
            let ts = i as f32 * hop_secs;
            let rms = rms_fn(ts).max(0.0);
            let loudness_db = if rms > 1e-5 { 20.0 * rms.log10() } else { -96.0 };
            let is_v = vocal_ranges.iter().any(|&(s, e)| ts >= s && ts <= e);
            frames.push(FeatureFrame {
                timestamp_secs: ts,
                frame_index: i as u32,
                rms,
                peak: (rms * 1.4).min(1.0),
                loudness_db,
                bass_ratio: 0.25,
                spectral_flux: 0.05,
                spectral_centroid: 1200.0,
                spectral_flatness: 0.08,
                chroma,
            });
            vframes.push(VocalActivityFrame {
                timestamp_secs: ts,
                state: if is_v {
                    VocalActivityState::VocalLikely
                } else {
                    VocalActivityState::InstrumentalLikely
                },
                confidence: 0.90,
                vocal_score: if is_v { 0.88 } else { 0.08 },
                singing_score: if is_v { 0.82 } else { 0.04 },
                speech_score: 0.0,
                pitch_hz: 240.0,
                is_center_prominent: is_v,
            });
        }

        let mut tl = FeatureTimeline::new(rate, hop);
        tl.set_frames(frames, duration_secs);

        // Rhythm
        let period = 60.0 / bpm;
        let beats: Vec<BeatEvent> = (0..(duration_secs / period) as usize)
            .map(|idx| BeatEvent {
                time_secs: idx as f32 * period,
                beat_index: idx as u32,
                bar_index: (idx / 4) as u32,
                beat_in_bar: (idx % 4) as u16,
                confidence: 0.95,
                strength: 0.85,
                local_bpm: bpm,
                is_inferred: false,
                is_downbeat: idx % 4 == 0,
            })
            .collect();
        let downbeats: Vec<DownbeatEvent> = beats
            .iter()
            .filter(|b| b.beat_index % 4 == 0)
            .map(|b| DownbeatEvent {
                time_secs: b.time_secs,
                bar_index: b.bar_index,
                confidence: 0.95,
                meter: Meter::new(MeterKind::FourFour, 0.95),
            })
            .collect();
        tl.set_rhythm(RhythmAnalysis {
            beats,
            downbeats,
            tempo_map: TempoMap::constant(bpm, duration_secs, 0.95),
            primary_bpm: bpm,
            meter: Meter::new(MeterKind::FourFour, 0.95),
            phrase_candidates: Vec::new(),
            confidence: RhythmConfidence {
                tempo_confidence: 0.95,
                beat_grid_confidence: 0.95,
                downbeat_confidence: 0.95,
                phrase_confidence: 0.90,
                is_rhythmic: true,
                rejection_reason: None,
            },
            swing_ratio: 1.0,
        });

        // Vocals
        let phrases: Vec<VocalPhraseCandidate> = vocal_ranges
            .iter()
            .map(|&(s, e)| VocalPhraseCandidate {
                start_time_secs: s,
                end_time_secs: e,
                decay_end_secs: (e + 0.25).min(duration_secs),
                duration_secs: (e - s).max(0.1),
                confidence: 0.90,
                average_pitch_hz: 240.0,
                is_lead_candidate: true,
            })
            .collect();
        let first_entry = phrases.first().map(|p| VocalEntryCandidate {
            timestamp_secs: p.start_time_secs,
            phrase_index: 0,
            confidence: 0.90,
            kind: VocalEntryKind::MainSustained,
        });
        let final_exit = phrases.last().map(|p| VocalExitCandidate {
            timestamp_secs: p.end_time_secs,
            decay_end_secs: p.decay_end_secs,
            following_instrumental_duration_secs: (duration_secs - p.decay_end_secs).max(0.0),
            confidence: 0.90,
        });
        tl.set_vocals(VocalAnalysis {
            frames: vframes,
            phrases,
            first_entry: first_entry.clone(),
            first_main_entry: first_entry,
            final_exit,
            instrumental_windows: Vec::new(),
            confidence: VocalConfidence {
                vocal_coverage_ratio: 0.4,
                ambiguous_ratio: 0.05,
                instrumental_coverage_ratio: 0.55,
                is_vocal_dominant: false,
                overall_confidence: 0.90,
            },
        });

        // Harmony
        let key = if tonic_pc % 12 == 7 {
            MusicalKey::GMajor
        } else {
            MusicalKey::CMajor
        };
        tl.set_harmony(HarmonicAnalysis {
            global_key: Some(KeyCandidate {
                key,
                tonic_pitch_class: (tonic_pc % 12) as u8,
                mode: Mode::Major,
                correlation: 0.90,
                confidence: 0.90,
            }),
            chords: vec![ChordSegment {
                start_secs: 0.0,
                end_secs: duration_secs,
                chord: ChordCandidate::new((tonic_pc % 12) as u8, ChordKind::Major, 0.90),
            }],
            confidence: HarmonicConfidence {
                key_confidence: 0.90,
                chord_confidence: 0.90,
                tuning_confidence: 0.90,
                tonal_coverage: 0.85,
                overall_confidence: 0.90,
            },
            ..Default::default()
        });

        tl
    }

    #[allow(clippy::too_many_arguments)]
    fn make_occ(
        section_id: u32,
        family_id: u32,
        start_secs: f32,
        end_secs: f32,
        occurrence_index: u32,
        known_occurrence_count: u32,
        musical_importance: f32,
        redundancy_likelihood: f32,
        future_unique_content_risk: f32,
    ) -> RepetitionOccurrence {
        RepetitionOccurrence {
            section_id,
            family_id,
            start_secs,
            end_secs,
            occurrence_index,
            known_occurrence_count,
            coverage_completeness: 1.0,
            similarity_confidence: 0.92,
            variation_score: 0.08,
            arrangement_lift: 0.0,
            musical_importance,
            redundancy_likelihood,
            future_unique_content_risk,
            is_key_modulated: false,
        }
    }

    #[test]
    fn test_phase6_3_redundant_third_fourth_chorus_early_exit_selected() {
        let planner = TransitionPlanner::new();
        // 200s track with vocals in choruses and a long redundant 3rd + 4th chorus + fading outro
        let mut tl_a = build_full_timeline(
            200.0,
            120.0,
            0,
            |t| if t < 175.0 { 0.22 } else { 0.22 * (1.0 - (t - 175.0) / 25.0).max(0.05) },
            &[(40.0, 60.0), (100.0, 120.0), (120.0, 140.0), (140.0, 160.0)],
        );
        tl_a.set_structure(StructureAnalysis {
            segments: vec![
                StructuralSegment {
                    kind: SegmentKind::HighEnergy,
                    start_time_secs: 120.0,
                    end_time_secs: 140.0,
                    duration_secs: 20.0,
                    start_beat_idx: None,
                    end_beat_idx: None,
                    energy_level: 0.85,
                    vocal_density: 0.8,
                    is_repeated: true,
                    confidence: 0.9,
                },
                StructuralSegment {
                    kind: SegmentKind::Outro,
                    start_time_secs: 175.0,
                    end_time_secs: 200.0,
                    duration_secs: 25.0,
                    start_beat_idx: None,
                    end_beat_idx: None,
                    energy_level: 0.35,
                    vocal_density: 0.0,
                    is_repeated: false,
                    confidence: 0.9,
                },
            ],
            repetition: Some(RepetitionAnalysis {
                families: vec![RepetitionFamily {
                    family_id: 1,
                    kind: RepetitionSectionKind::ChorusLike,
                    occurrences: vec![
                        make_occ(1, 1, 40.0, 60.0, 1, 4, 0.90, 0.05, 0.90),
                        make_occ(2, 1, 100.0, 120.0, 2, 4, 0.65, 0.30, 0.50),
                        make_occ(3, 1, 120.0, 140.0, 3, 4, 0.25, 0.82, 0.08),
                        make_occ(4, 1, 140.0, 160.0, 4, 4, 0.18, 0.90, 0.04),
                    ],
                    representative_duration_secs: 20.0,
                    is_key_modulated: false,
                    average_similarity: 0.92,
                }],
                intro_importance: IntroImportanceEstimate::default(),
                coverage_completeness: 1.0,
                overall_confidence: 0.92,
            }),
            overall_confidence: 0.90,
            ..Default::default()
        });

        let tl_b = build_full_timeline(180.0, 120.0, 0, |_| 0.22, &[(12.0, 40.0)]);

        // Verify earliest_feasible_exit_secs reports early redundant chorus ahead of d - 16s (184s)
        let earliest = planner.earliest_feasible_exit_secs(&tl_a, 90.0, 200.0);
        assert!(
            earliest <= 121.0,
            "earliest_feasible_exit_secs must report redundant 3rd chorus at ~120s ahead of d-16s, got {earliest:.2}s"
        );

        let ctx = TransitionContext {
            outgoing_generation: 1,
            incoming_generation: 2,
            outgoing_duration_ms: 200_000,
            incoming_duration_ms: 180_000,
            current_outgoing_source_ms: 115_000,
            current_output_frame: 0,
            sample_rate: 48_000,
            channels: 2,
            outgoing_timeline: Some(Arc::new(tl_a)),
            incoming_timeline: Some(Arc::new(tl_b)),
            buffer_health: BufferHealth::Healthy,
            available_prep_time_ms: 20_000,
            supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
            search_budget: SearchBudget::Standard,
        };

        let plan = planner.plan(&ctx);
        assert!(plan.is_currently_executable());
        assert!(
            plan.outgoing_end_secs <= 162.0,
            "Expected early exit during redundant 3rd/4th chorus instead of physical EOS (200s), got out=[{:.1}..{:.1}s], rationale={}",
            plan.outgoing_start_secs,
            plan.outgoing_end_secs,
            plan.rationale
        );
        assert_eq!(plan.predicted_overlap.repetition_family_id, Some(1));
        assert!(plan.predicted_overlap.redundancy_confidence >= 0.45);
        assert!(plan.predicted_overlap.unique_content_risk < 0.40);
        assert!(plan.predicted_overlap.outgoing_skipped_secs >= 38.0);
        assert!(plan.predicted_overlap.predicted_post_gain_overlap_secs > 1.0);
    }

    #[test]
    fn test_phase6_3_unique_bridge_prevents_premature_early_exit() {
        let planner = TransitionPlanner::new();
        let mut tl_a = build_full_timeline(200.0, 120.0, 0, |_| 0.22, &[]);
        tl_a.set_structure(StructureAnalysis {
            segments: vec![StructuralSegment {
                kind: SegmentKind::Outro,
                start_time_secs: 180.0,
                end_time_secs: 200.0,
                duration_secs: 20.0,
                start_beat_idx: None,
                end_beat_idx: None,
                energy_level: 0.40,
                vocal_density: 0.0,
                is_repeated: false,
                confidence: 0.9,
            }],
            repetition: Some(RepetitionAnalysis {
                families: vec![
                    RepetitionFamily {
                        family_id: 1,
                        kind: RepetitionSectionKind::ChorusLike,
                        occurrences: vec![
                            make_occ(1, 1, 30.0, 50.0, 1, 3, 0.90, 0.05, 0.95),
                            // Chorus 2 followed by unique Bridge -> HIGH future_unique_content_risk!
                            make_occ(2, 1, 80.0, 100.0, 2, 3, 0.65, 0.08, 0.92),
                            // Climactic final chorus after bridge (high importance, low redundancy)
                            make_occ(4, 1, 130.0, 155.0, 3, 3, 0.85, 0.22, 0.15),
                        ],
                        representative_duration_secs: 20.0,
                        is_key_modulated: false,
                        average_similarity: 0.90,
                    },
                    RepetitionFamily {
                        family_id: 2,
                        kind: RepetitionSectionKind::BridgeOrUnique,
                        occurrences: vec![make_occ(3, 2, 100.0, 130.0, 1, 1, 0.94, 0.0, 0.85)],
                        representative_duration_secs: 30.0,
                        is_key_modulated: false,
                        average_similarity: 1.0,
                    },
                ],
                intro_importance: IntroImportanceEstimate::default(),
                coverage_completeness: 1.0,
                overall_confidence: 0.92,
            }),
            overall_confidence: 0.90,
            ..Default::default()
        });

        let tl_b = build_full_timeline(180.0, 120.0, 0, |_| 0.22, &[]);

        // earliest_feasible_exit_secs must NOT point to Chorus 2 (80s) because a unique bridge follows!
        let earliest = planner.earliest_feasible_exit_secs(&tl_a, 75.0, 200.0);
        assert!(
            earliest >= 168.0,
            "Unique bridge must protect track from premature staging/exit; got earliest={earliest:.2}s"
        );

        let ctx = TransitionContext {
            outgoing_generation: 1,
            incoming_generation: 2,
            outgoing_duration_ms: 200_000,
            incoming_duration_ms: 180_000,
            current_outgoing_source_ms: 75_000,
            current_output_frame: 0,
            sample_rate: 48_000,
            channels: 2,
            outgoing_timeline: Some(Arc::new(tl_a)),
            incoming_timeline: Some(Arc::new(tl_b)),
            buffer_health: BufferHealth::Healthy,
            available_prep_time_ms: 20_000,
            supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
            search_budget: SearchBudget::Standard,
        };

        let plan = planner.plan(&ctx);
        assert!(plan.is_currently_executable());
        assert!(
            plan.outgoing_start_secs >= 160.0,
            "Planner must preserve unique bridge [100..130s] and climactic final chorus [130..155s], got out_start={:.2}s",
            plan.outgoing_start_secs
        );
    }

    #[test]
    fn test_phase6_3_leading_silence_selects_after_leading_silence_nonzero_entry() {
        let planner = TransitionPlanner::new();
        let tl_a = build_full_timeline(60.0, 120.0, 0, |_| 0.24, &[]);
        // Track B has 2.0s of dead digital silence at start, then full-energy audio
        let mut tl_b = build_full_timeline(60.0, 120.0, 0, |t| if t < 2.0 { 0.0 } else { 0.24 }, &[]);
        tl_b.set_boundaries(EnergyBoundaries {
            lead_in_silence_secs: 2.0,
            lead_out_silence_secs: 0.0,
            content_start_secs: 2.0,
            content_end_secs: 60.0,
            fade_in_secs: 0.0,
            fade_out_secs: 0.0,
        });
        tl_b.set_structure(StructureAnalysis {
            repetition: Some(RepetitionAnalysis {
                families: Vec::new(),
                intro_importance: IntroImportanceEstimate {
                    leading_silence_secs: 2.0,
                    first_meaningful_onset_secs: 2.0,
                    intro_end_secs: 10.0,
                    importance_score: 0.70,
                    confidence: 0.85,
                    recommended_entry_candidates: vec![
                        IncomingEntryPoint {
                            timestamp_secs: 0.0,
                            kind: IncomingEntryKind::TrackStart,
                            preserves_important_intro: true,
                            confidence: 1.0,
                        },
                        IncomingEntryPoint {
                            timestamp_secs: 2.0,
                            kind: IncomingEntryKind::AfterLeadingSilence,
                            preserves_important_intro: true,
                            confidence: 0.92,
                        },
                    ],
                    ..Default::default()
                },
                coverage_completeness: 1.0,
                overall_confidence: 0.85,
            }),
            overall_confidence: 0.85,
            ..Default::default()
        });

        let ctx = TransitionContext {
            outgoing_generation: 1,
            incoming_generation: 2,
            outgoing_duration_ms: 60_000,
            incoming_duration_ms: 60_000,
            current_outgoing_source_ms: 40_000,
            current_output_frame: 0,
            sample_rate: 48_000,
            channels: 2,
            outgoing_timeline: Some(Arc::new(tl_a)),
            incoming_timeline: Some(Arc::new(tl_b)),
            buffer_health: BufferHealth::Healthy,
            available_prep_time_ms: 20_000,
            supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
            search_budget: SearchBudget::Standard,
        };

        let plan = planner.plan(&ctx);
        assert!(plan.is_currently_executable());
        assert!(
            plan.incoming_start_secs >= 1.8 && plan.incoming_start_secs <= 2.2,
            "Expected nonzero AfterLeadingSilence entry near 2.0s, got in_start={:.2}s ({:?})",
            plan.incoming_start_secs,
            plan.predicted_overlap.incoming_entry_kind
        );
        assert_eq!(
            plan.predicted_overlap.incoming_entry_kind,
            IncomingEntryKind::AfterLeadingSilence
        );
        assert!(
            plan.alignment.beat_phase_error_secs <= 0.03,
            "Beat snapping must work accurately for nonzero in_start, got phase_err={:.3}s",
            plan.alignment.beat_phase_error_secs
        );
        assert!(
            plan.predicted_overlap.predicted_post_gain_overlap_secs >= plan.duration_secs * 0.60,
            "Trimmed silence overlap must be clearly audible"
        );
    }

    #[test]
    fn test_phase6_3_distinctive_important_intro_preserved_at_zero() {
        let planner = TransitionPlanner::new();
        let tl_a = build_full_timeline(60.0, 120.0, 0, |_| 0.24, &[]);
        // Track B has NO leading silence and a distinctive high-importance intro (0.85)
        let mut tl_b = build_full_timeline(60.0, 120.0, 0, |_| 0.24, &[(16.0, 45.0)]);
        tl_b.set_structure(StructureAnalysis {
            repetition: Some(RepetitionAnalysis {
                families: Vec::new(),
                intro_importance: IntroImportanceEstimate {
                    leading_silence_secs: 0.0,
                    first_meaningful_onset_secs: 0.0,
                    intro_end_secs: 16.0,
                    motif_distinctiveness: 0.90,
                    harmonic_development: 0.80,
                    structural_buildup: 0.75,
                    low_info_redundancy: 0.05,
                    importance_score: 0.85,
                    confidence: 0.90,
                    recommended_entry_candidates: vec![
                        IncomingEntryPoint {
                            timestamp_secs: 0.0,
                            kind: IncomingEntryKind::TrackStart,
                            preserves_important_intro: true,
                            confidence: 1.0,
                        },
                        // Even if a later phrase boundary appears in candidates, importance >= 0.55 MUST block skipping it!
                        IncomingEntryPoint {
                            timestamp_secs: 8.0,
                            kind: IncomingEntryKind::IntroPhraseBoundary,
                            preserves_important_intro: false,
                            confidence: 0.80,
                        },
                        IncomingEntryPoint {
                            timestamp_secs: 16.0,
                            kind: IncomingEntryKind::AfterRedundantIntro,
                            preserves_important_intro: false,
                            confidence: 0.85,
                        },
                    ],
                },
                coverage_completeness: 1.0,
                overall_confidence: 0.90,
            }),
            overall_confidence: 0.90,
            ..Default::default()
        });

        let ctx = TransitionContext {
            outgoing_generation: 1,
            incoming_generation: 2,
            outgoing_duration_ms: 60_000,
            incoming_duration_ms: 60_000,
            current_outgoing_source_ms: 40_000,
            current_output_frame: 0,
            sample_rate: 48_000,
            channels: 2,
            outgoing_timeline: Some(Arc::new(tl_a)),
            incoming_timeline: Some(Arc::new(tl_b)),
            buffer_health: BufferHealth::Healthy,
            available_prep_time_ms: 20_000,
            supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
            search_budget: SearchBudget::Standard,
        };

        let plan = planner.plan(&ctx);
        assert!(plan.is_currently_executable());
        assert!(
            plan.incoming_start_secs.abs() < 1e-4,
            "Distinctive important intro (0.85) must preserve TrackStart 0.0s, got {:.2}s",
            plan.incoming_start_secs
        );
        assert_eq!(
            plan.predicted_overlap.incoming_entry_kind,
            IncomingEntryKind::TrackStart
        );
    }

    #[test]
    fn test_phase6_3_missing_rhythm_does_not_trigger_short_smooth_fade_drift_bonus() {
        let missing_align = AlignmentEvaluator::evaluate(None, None, 20.0, 0.0, 4.0);
        assert!(!missing_align.rhythm_available);
        assert!(
            missing_align.cumulative_drift_beats > 0.30,
            "Missing rhythm sentinel has cumulative_drift_beats=0.50"
        );

        let mut measured_drift_align = missing_align;
        measured_drift_align.rhythm_available = true;
        measured_drift_align.rhythm_confidence = 0.0; // Isolate ONLY the ShortSmoothFade style_fit branch!

        let vocal_eval = VocalEvaluation {
            regime: VocalRegime::InstrumentalToInstrumental,
            score: 0.95,
            simultaneous_vocal_secs: 0.0,
            outgoing_cutoff_penalty: 0.0,
            incoming_entry_penalty: 0.0,
            confidence: 0.80,
        };
        let harmonic_eval = LocalHarmonicEvaluation {
            harmonic_score: 0.85,
            bass_score: 0.85,
            dissonance_risk: 0.15,
            confidence: 0.80,
            coverage: 0.80,
        };
        let ctx = TransitionContext {
            outgoing_generation: 1,
            incoming_generation: 2,
            outgoing_duration_ms: 60_000,
            incoming_duration_ms: 60_000,
            current_outgoing_source_ms: 40_000,
            current_output_frame: 0,
            sample_rate: 48_000,
            channels: 2,
            outgoing_timeline: None,
            incoming_timeline: None,
            buffer_health: BufferHealth::Healthy,
            available_prep_time_ms: 10_000,
            supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
            search_budget: SearchBudget::Standard,
        };

        let s_missing = TransitionScorer::score_detailed(
            TransitionStyle::ShortSmoothFade,
            &vocal_eval,
            &missing_align,
            &harmonic_eval,
            0.80,
            0.80,
            0.0,
            false,
            &ctx,
        );
        let s_measured = TransitionScorer::score_detailed(
            TransitionStyle::ShortSmoothFade,
            &vocal_eval,
            &measured_drift_align,
            &harmonic_eval,
            0.80,
            0.80,
            0.0,
            false,
            &ctx,
        );

        assert!(
            s_missing.naturalness_score < s_measured.naturalness_score - 0.05,
            "Missing rhythm (rhythm_available=false) must NOT grant ShortSmoothFade's 0.86 drift bonus: missing={:.3}, measured={:.3}",
            s_missing.naturalness_score,
            s_measured.naturalness_score
        );
    }

    #[test]
    fn test_phase6_3_lead_time_margin_nonzero_constraint_and_reeval_predicted_overlap() {
        let planner = TransitionPlanner::new();
        let tl_a = Arc::new(build_full_timeline(60.0, 120.0, 0, |_| 0.22, &[]));
        let tl_b = Arc::new(build_full_timeline(60.0, 120.0, 0, |_| 0.22, &[]));

        let ctx = TransitionContext {
            outgoing_generation: 1,
            incoming_generation: 2,
            outgoing_duration_ms: 60_000,
            incoming_duration_ms: 60_000,
            current_outgoing_source_ms: 50_000,
            current_output_frame: 1_000_000,
            sample_rate: 48_000,
            channels: 2,
            outgoing_timeline: Some(tl_a),
            incoming_timeline: Some(tl_b),
            buffer_health: BufferHealth::Healthy,
            available_prep_time_ms: 10_000,
            supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
            search_budget: SearchBudget::Standard,
        };

        // D-63-09: even when out_start == current_out_secs with 10s remaining, lead_time must be >= 0.20s (9600 frames)
        let plan_tight = CandidateGenerator::build_and_score_plan(
            crate::automix::planner::types::PlanId(1),
            TransitionStyle::EnergyAlignedFade,
            crate::automix::EnvelopeKind::EqualPower,
            50.0,
            54.0,
            0.0,
            4.0,
            60.0,
            false,
            Some(120.0),
            Some(120.0),
            Some(120.0),
            "tight-lead",
            &ctx,
        );
        let min_200ms_frames = (0.20 * 48_000.0f32).round() as u64;
        assert!(
            plan_tight.output_start_frame >= ctx.current_output_frame + min_200ms_frames,
            "Armed plan must keep >= 200ms lead time when >= 300ms remains (got {} frames)",
            plan_tight.output_start_frame - ctx.current_output_frame
        );
        assert!(plan_tight.predicted_overlap.outgoing_pre_gain_rms_db.is_some());
        assert!(plan_tight.predicted_overlap.incoming_pre_gain_rms_db.is_some());
        assert!(plan_tight.predicted_overlap.predicted_post_gain_overlap_secs > 2.0);

        // Nonzero in_start violating `in_start < in_dur_secs - 5.0` must be rejected by ConstraintValidator
        let mut invalid_in = plan_tight.clone();
        invalid_in.incoming_start_secs = 56.0;
        invalid_in.incoming_end_secs = 60.0;
        assert!(ConstraintValidator::validate(&invalid_in, &ctx).is_err());

        // Reevaluation must preserve output_start_frame and refresh predicted_overlap
        let reeval = planner.reevaluate_plan(&plan_tight, &ctx);
        assert_eq!(reeval.output_start_frame, plan_tight.output_start_frame);
        assert!(reeval.predicted_overlap.outgoing_pre_gain_rms_db.is_some());
        assert!(reeval.predicted_overlap.predicted_post_gain_overlap_secs > 2.0);
    }

    #[test]
    fn test_phase6_3_redundant_low_info_intro_enters_joint_search_and_evaluates_actual_window() {
        let tl_a = Arc::new(build_full_timeline(60.0, 120.0, 0, |_| 0.22, &[]));
        // Track B has a quiet, low-info redundant 12s ambient pad intro (rms=0.025) followed by full energy at 12.0s
        let mut tl_b = build_full_timeline(60.0, 120.0, 0, |t| if t < 12.0 { 0.025 } else { 0.22 }, &[]);
        tl_b.set_structure(StructureAnalysis {
            repetition: Some(RepetitionAnalysis {
                families: Vec::new(),
                intro_importance: IntroImportanceEstimate {
                    leading_silence_secs: 0.0,
                    first_meaningful_onset_secs: 0.0,
                    intro_end_secs: 12.0,
                    motif_distinctiveness: 0.15,
                    harmonic_development: 0.15,
                    structural_buildup: 0.10,
                    low_info_redundancy: 0.85,
                    importance_score: 0.25,
                    confidence: 0.85,
                    recommended_entry_candidates: vec![
                        IncomingEntryPoint {
                            timestamp_secs: 0.0,
                            kind: IncomingEntryKind::TrackStart,
                            preserves_important_intro: true,
                            confidence: 1.0,
                        },
                        IncomingEntryPoint {
                            timestamp_secs: 12.0,
                            kind: IncomingEntryKind::AfterRedundantIntro,
                            preserves_important_intro: false,
                            confidence: 0.82,
                        },
                    ],
                },
                coverage_completeness: 1.0,
                overall_confidence: 0.85,
            }),
            overall_confidence: 0.85,
            ..Default::default()
        });

        let ctx = TransitionContext {
            outgoing_generation: 1,
            incoming_generation: 2,
            outgoing_duration_ms: 60_000,
            incoming_duration_ms: 60_000,
            current_outgoing_source_ms: 40_000,
            current_output_frame: 0,
            sample_rate: 48_000,
            channels: 2,
            outgoing_timeline: Some(tl_a),
            incoming_timeline: Some(Arc::new(tl_b)),
            buffer_health: BufferHealth::Healthy,
            available_prep_time_ms: 20_000,
            supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
            search_budget: SearchBudget::Standard,
        };

        let cands = CandidateGenerator::generate_candidates(&ctx);
        assert!(
            cands.len() <= SearchBudget::Standard.max_candidates(),
            "Must strictly respect SearchBudget cap"
        );
        let redundant_entry_cand = cands
            .iter()
            .find(|c| (c.incoming_start_secs - 12.0).abs() < 0.2 && c.predicted_overlap.incoming_entry_kind == IncomingEntryKind::AfterRedundantIntro)
            .expect("Low-importance redundant intro must include AfterRedundantIntro candidate in joint search");
        let track_start_cand = cands
            .iter()
            .find(|c| c.incoming_start_secs.abs() < 0.1 && c.duration_secs >= 2.0)
            .expect("TrackStart candidate must also remain in pool");

        // Verify local energy evaluator evaluated the ACTUAL (12.0..) window vs (0.0..) window!
        let rms_at_12 = redundant_entry_cand
            .predicted_overlap
            .incoming_pre_gain_rms_db
            .expect("incoming RMS must be populated");
        let rms_at_0 = track_start_cand
            .predicted_overlap
            .incoming_pre_gain_rms_db
            .expect("incoming RMS must be populated");
        assert!(
            rms_at_12 > rms_at_0 + 10.0,
            "Local evaluator must read actual nonzero window (12s RMS={rms_at_12:.1} dB vs 0s RMS={rms_at_0:.1} dB)"
        );
    }

    #[test]
    fn test_phase6_3_repetition_aware_compatible_vocal_overlap() {
        use crate::automix::planner::vocals::VocalCompatibilityScorer;
        use crate::automix::EnvelopeKind;

        let mut tl_a = build_full_timeline(120.0, 120.0, 0, |_| 0.22, &[(80.0, 100.0)]);
        let tl_b = build_full_timeline(120.0, 120.0, 0, |_| 0.22, &[(0.0, 20.0)]);

        // Without repetition metadata -> strict vocal clash & cutoff penalties
        let non_redundant = VocalCompatibilityScorer::evaluate_detailed(
            Some(&tl_a),
            Some(&tl_b),
            (84.0, 88.0),
            (0.0, 4.0),
            EnvelopeKind::EqualPower,
            0.85,
        );

        // Mark [80..100s] as a redundant 3rd vocal chorus with low future unique risk
        tl_a.set_structure(StructureAnalysis {
            repetition: Some(RepetitionAnalysis {
                families: vec![RepetitionFamily {
                    family_id: 1,
                    kind: RepetitionSectionKind::ChorusLike,
                    occurrences: vec![
                        make_occ(1, 1, 20.0, 40.0, 1, 3, 0.90, 0.05, 0.90),
                        make_occ(2, 1, 50.0, 70.0, 2, 3, 0.65, 0.30, 0.50),
                        make_occ(3, 1, 80.0, 100.0, 3, 3, 0.20, 0.85, 0.05),
                    ],
                    representative_duration_secs: 20.0,
                    is_key_modulated: false,
                    average_similarity: 0.92,
                }],
                intro_importance: IntroImportanceEstimate::default(),
                coverage_completeness: 1.0,
                overall_confidence: 0.92,
            }),
            overall_confidence: 0.90,
            ..Default::default()
        });

        let redundant_compat = VocalCompatibilityScorer::evaluate_detailed(
            Some(&tl_a),
            Some(&tl_b),
            (84.0, 88.0),
            (0.0, 4.0),
            EnvelopeKind::EqualPower,
            0.85,
        );
        let redundant_dissonant = VocalCompatibilityScorer::evaluate_detailed(
            Some(&tl_a),
            Some(&tl_b),
            (84.0, 88.0),
            (0.0, 4.0),
            EnvelopeKind::EqualPower,
            0.35,
        );

        assert!(
            redundant_compat.score > non_redundant.score + 0.20,
            "Redundant vocal repetition in compatible harmony ({:.2}) must not be artificially penalized like non-redundant lead clash ({:.2})",
            redundant_compat.score,
            non_redundant.score
        );
        assert!(
            redundant_dissonant.score < redundant_compat.score - 0.20,
            "Harmonically dissonant vocal clash ({:.2}) must still be strongly penalized even on repeated material ({:.2})",
            redundant_dissonant.score,
            redundant_compat.score
        );
    }
}
