//! Comprehensive synthetic validation suite for Phase 6 Transition Planner.
//!
//! Validates candidate generation, alignment, scoring, constraint enforcement,
//! vocal regimes, harmonic compatibility, and fallback hierarchy across 10+ representative scenarios.

use std::sync::Arc;

use crate::automix::analysis::chroma::ChromaVector;
use crate::automix::analysis::harmony::key::MusicalKey;
use crate::automix::analysis::harmony::{HarmonicAnalysis, KeyCandidate, Mode};
use crate::automix::analysis::rhythm::tempo_map::TempoMap;
use crate::automix::analysis::rhythm::{BeatEvent, DownbeatEvent, Meter, MeterKind, RhythmAnalysis, RhythmConfidence};
use crate::automix::analysis::structure::{SegmentKind, StructuralBoundary, StructuralSegment, StructureAnalysis};
use crate::automix::analysis::timeline::{FeatureFrame, FeatureTimeline};
use crate::automix::analysis::vocals::activity::VocalActivityFrame;
use crate::automix::analysis::vocals::confidence::VocalConfidence;
use crate::automix::analysis::vocals::entry_exit::{VocalEntryCandidate, VocalEntryKind, VocalExitCandidate};
use crate::automix::analysis::vocals::phrases::VocalPhraseCandidate;
use crate::automix::analysis::vocals::{VocalActivityState, VocalAnalysis};
use crate::automix::planner::context::{BufferHealth, SearchBudget, TransitionContext};
use crate::automix::planner::diagnostics::PlannerDiagnostics;
use crate::automix::planner::styles::{ExecutionCapabilities, TransitionStyle};
use crate::automix::planner::types::{PlanStatus, VocalRegime};
use crate::automix::planner::TransitionPlanner;

fn create_mock_timeline(
    duration_secs: f32,
    bpm: f32,
    key: MusicalKey,
    has_vocals_at_end: bool,
    has_vocals_at_start: bool,
) -> Arc<FeatureTimeline> {
    let mut timeline = FeatureTimeline::new(22_050, 512);
    let num_frames = (duration_secs * 22_050.0 / 512.0) as usize;
    let mut frames = Vec::with_capacity(num_frames);

    let beat_period_secs = 60.0 / bpm;

    for i in 0..num_frames {
        let ts = i as f32 * (512.0 / 22_050.0);
        let mut chroma = ChromaVector::default();
        if let Some(tonic) = key.tonic_pitch_class() {
            chroma.values[tonic as usize] = 1.0;
            chroma.values[(tonic as usize + 7) % 12] = 0.8;
        }

        frames.push(FeatureFrame {
            timestamp_secs: ts,
            frame_index: i as u32,
            rms: 0.20,
            peak: 0.35,
            loudness_db: -14.0,
            bass_ratio: 0.25,
            spectral_flux: 0.05,
            spectral_centroid: 1200.0,
            spectral_flatness: 0.08,
            chroma,
        });
    }

    timeline.set_frames(frames, duration_secs);

    // Set TempoMap & RhythmAnalysis
    let tempo_map = TempoMap::constant(bpm, duration_secs, 0.95);

    let beats: Vec<BeatEvent> = (0..(duration_secs / beat_period_secs) as usize)
        .map(|idx| BeatEvent {
            time_secs: idx as f32 * beat_period_secs,
            beat_index: idx as u32,
            bar_index: (idx / 4) as u32,
            beat_in_bar: (idx % 4) as u16,
            confidence: 0.95,
            strength: 0.80,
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

    timeline.set_rhythm(RhythmAnalysis {
        beats,
        downbeats,
        tempo_map,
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

    // Set StructureAnalysis
    timeline.set_structure(StructureAnalysis {
        segments: vec![
            StructuralSegment {
                kind: SegmentKind::Intro,
                start_time_secs: 0.0,
                end_time_secs: 15.0,
                duration_secs: 15.0,
                start_beat_idx: Some(0),
                end_beat_idx: Some(30),
                energy_level: 0.40,
                vocal_density: 0.0,
                is_repeated: false,
                confidence: 0.90,
            },
            StructuralSegment {
                kind: SegmentKind::HighEnergy,
                start_time_secs: 15.0,
                end_time_secs: duration_secs - 15.0,
                duration_secs: duration_secs - 30.0,
                start_beat_idx: Some(30),
                end_beat_idx: Some(200),
                energy_level: 0.80,
                vocal_density: 0.5,
                is_repeated: false,
                confidence: 0.90,
            },
            StructuralSegment {
                kind: SegmentKind::Outro,
                start_time_secs: duration_secs - 15.0,
                end_time_secs: duration_secs,
                duration_secs: 15.0,
                start_beat_idx: Some(200),
                end_beat_idx: Some(230),
                energy_level: 0.35,
                vocal_density: 0.0,
                is_repeated: false,
                confidence: 0.90,
            },
        ],
        boundaries: vec![
            StructuralBoundary {
                timestamp_secs: 15.0,
                nearest_beat_idx: Some(30),
                nearest_downbeat_idx: Some(7),
                kind: crate::automix::analysis::structure::boundaries::StructuralBoundaryKind::SectionChange,
                novelty_score: 0.8,
                rhythmic_support: 0.9,
                vocal_support: 0.0,
                energy_delta: 0.4,
                confidence: 0.9,
                uncertainty_window_secs: 0.05,
            },
            StructuralBoundary {
                timestamp_secs: duration_secs - 15.0,
                nearest_beat_idx: Some(200),
                nearest_downbeat_idx: Some(50),
                kind: crate::automix::analysis::structure::boundaries::StructuralBoundaryKind::SectionChange,
                novelty_score: 0.8,
                rhythmic_support: 0.9,
                vocal_support: 0.0,
                energy_delta: -0.4,
                confidence: 0.9,
                uncertainty_window_secs: 0.05,
            },
        ],
        novelty_curve: vec![0.1; 100],
        intro_segment: None,
        outro_segment: None,
        fingerprints: Vec::new(),
        repetition: None,
        overall_confidence: 0.90,
    });

    // Set VocalAnalysis
    let mut phrases = Vec::new();
    let mut v_frames = Vec::new();

    if has_vocals_at_start {
        phrases.push(VocalPhraseCandidate {
            start_time_secs: 2.0,
            end_time_secs: 13.75,
            decay_end_secs: 14.0,
            duration_secs: 11.75,
            confidence: 0.90,
            average_pitch_hz: 220.0,
            is_lead_candidate: true,
        });
    }
    if has_vocals_at_end {
        phrases.push(VocalPhraseCandidate {
            start_time_secs: duration_secs - 14.0,
            end_time_secs: duration_secs - 2.25,
            decay_end_secs: duration_secs - 2.0,
            duration_secs: 11.75,
            confidence: 0.90,
            average_pitch_hz: 220.0,
            is_lead_candidate: true,
        });
    }

    for i in 0..num_frames {
        let ts = i as f32 * (512.0 / 22_050.0);
        let is_vocal = (has_vocals_at_end && ((duration_secs - 14.0)..=(duration_secs - 2.0)).contains(&ts))
            || (has_vocals_at_start && (2.0..=14.0).contains(&ts));

        v_frames.push(VocalActivityFrame {
            timestamp_secs: ts,
            state: if is_vocal { VocalActivityState::VocalLikely } else { VocalActivityState::InstrumentalLikely },
            confidence: 0.90,
            vocal_score: if is_vocal { 0.85 } else { 0.10 },
            singing_score: if is_vocal { 0.80 } else { 0.05 },
            speech_score: 0.0,
            pitch_hz: 220.0,
            is_center_prominent: is_vocal,
        });
    }

    let first_entry = if has_vocals_at_start {
        Some(VocalEntryCandidate {
            timestamp_secs: 2.0,
            phrase_index: 0,
            confidence: 0.90,
            kind: VocalEntryKind::MainSustained,
        })
    } else {
        None
    };

    let final_exit = if has_vocals_at_end {
        Some(VocalExitCandidate {
            timestamp_secs: duration_secs - 2.0,
            decay_end_secs: duration_secs - 2.0,
            following_instrumental_duration_secs: 2.0,
            confidence: 0.90,
        })
    } else {
        None
    };

    timeline.set_vocals(VocalAnalysis {
        frames: v_frames,
        phrases,
        first_entry: first_entry.clone(),
        first_main_entry: first_entry,
        final_exit,
        instrumental_windows: Vec::new(),
        confidence: VocalConfidence {
            vocal_coverage_ratio: 0.40,
            ambiguous_ratio: 0.10,
            instrumental_coverage_ratio: 0.50,
            is_vocal_dominant: false,
            overall_confidence: 0.90,
        },
    });

    // Set HarmonicAnalysis
    timeline.set_harmony(HarmonicAnalysis {
        global_key: Some(KeyCandidate {
            key,
            tonic_pitch_class: key.tonic_pitch_class().unwrap_or(0),
            mode: Mode::Major,
            correlation: 0.85,
            confidence: 0.90,
        }),
        camelot_code: Some("8B".to_string()),
        confidence: crate::automix::analysis::harmony::HarmonicConfidence {
            key_confidence: 0.90,
            chord_confidence: 0.90,
            tuning_confidence: 0.90,
            tonal_coverage: 0.80,
            overall_confidence: 0.90,
        },
        ..Default::default()
    });

    Arc::new(timeline)
}

#[test]
fn test_planner_matched_bpm_and_compatible_key() {
    let planner = TransitionPlanner::new();
    let tl_a = create_mock_timeline(120.0, 128.0, MusicalKey::CMajor, false, false);
    let tl_b = create_mock_timeline(120.0, 128.0, MusicalKey::GMajor, false, false);

    let ctx = TransitionContext {
        outgoing_generation: 1,
        incoming_generation: 2,
        outgoing_duration_ms: 120_000,
        incoming_duration_ms: 120_000,
        current_outgoing_source_ms: 100_000,
        current_output_frame: 4_410_000,
        sample_rate: 44_100,
        channels: 2,
        outgoing_timeline: Some(tl_a),
        incoming_timeline: Some(tl_b),
        buffer_health: BufferHealth::Healthy,
        available_prep_time_ms: 20_000,
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Standard,
    };

    let plan = planner.plan(&ctx);
    println!("Matched BPM Plan:\n{}", PlannerDiagnostics::format_inspection(&plan));

    assert_eq!(plan.status, PlanStatus::Ready);
    assert!(plan.is_currently_executable());
    assert!(plan.duration_secs >= 2.0, "Expected musical overlap, got {:.2}s", plan.duration_secs);
    assert!(plan.scores.overall_score >= 0.70);
    assert_eq!(plan.vocal_regime, VocalRegime::InstrumentalToInstrumental);
}

#[test]
fn test_planner_vocal_clash_avoidance() {
    let planner = TransitionPlanner::new();
    // Track A has vocals until end; Track B has vocals right at start
    let tl_a = create_mock_timeline(120.0, 120.0, MusicalKey::CMajor, true, false);
    let tl_b = create_mock_timeline(120.0, 120.0, MusicalKey::CMajor, false, true);

    let ctx = TransitionContext {
        outgoing_generation: 1,
        incoming_generation: 2,
        outgoing_duration_ms: 120_000,
        incoming_duration_ms: 120_000,
        current_outgoing_source_ms: 115_000,
        current_output_frame: 4_410_000,
        sample_rate: 44_100,
        channels: 2,
        outgoing_timeline: Some(tl_a),
        incoming_timeline: Some(tl_b),
        buffer_health: BufferHealth::Healthy,
        available_prep_time_ms: 5_000,
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Standard,
    };

    let plan = planner.plan(&ctx);
    println!("Vocal Clash Avoidance Plan:\n{}", PlannerDiagnostics::format_inspection(&plan));

    assert!(plan.is_currently_executable());
    // Should prefer a shorter transition to avoid vocal clash
    assert!(
        plan.duration_secs <= 4.0,
        "Expected short transition to avoid vocal clash, got {:.2}s",
        plan.duration_secs
    );
}

#[test]
fn test_planner_buffer_starvation_fallback() {
    let planner = TransitionPlanner::new();
    let tl_a = create_mock_timeline(60.0, 128.0, MusicalKey::CMajor, false, false);
    let tl_b = create_mock_timeline(60.0, 128.0, MusicalKey::CMajor, false, false);

    let ctx = TransitionContext {
        outgoing_generation: 1,
        incoming_generation: 2,
        outgoing_duration_ms: 60_000,
        incoming_duration_ms: 60_000,
        current_outgoing_source_ms: 58_000,
        current_output_frame: 2_205_000,
        sample_rate: 44_100,
        channels: 2,
        outgoing_timeline: Some(tl_a),
        incoming_timeline: Some(tl_b),
        buffer_health: BufferHealth::Starved, // Buffer starved!
        available_prep_time_ms: 500,
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Lightweight,
    };

    let plan = planner.plan(&ctx);
    println!("Starvation Fallback Plan:\n{}", PlannerDiagnostics::format_inspection(&plan));

    assert!(plan.is_currently_executable());
    assert_eq!(plan.style, TransitionStyle::GaplessHandoff);
    assert!(plan.duration_secs <= 0.50);
}

#[test]
fn test_planner_unsupported_capability_rejection() {
    let planner = TransitionPlanner::new();
    // Track with different BPMs: 128 vs 140
    let tl_a = create_mock_timeline(120.0, 128.0, MusicalKey::CMajor, false, false);
    let tl_b = create_mock_timeline(120.0, 140.0, MusicalKey::FMajor, false, false);

    let ctx = TransitionContext {
        outgoing_generation: 1,
        incoming_generation: 2,
        outgoing_duration_ms: 120_000,
        incoming_duration_ms: 120_000,
        current_outgoing_source_ms: 100_000,
        current_output_frame: 4_410_000,
        sample_rate: 44_100,
        channels: 2,
        outgoing_timeline: Some(tl_a),
        incoming_timeline: Some(tl_b),
        buffer_health: BufferHealth::Healthy,
        available_prep_time_ms: 20_000,
        // Baseline Phase 1-5 capabilities (zero tempo stretch, zero bass swap)
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Standard,
    };

    let plan = planner.plan(&ctx);
    println!("Unsupported Capability Plan:\n{}", PlannerDiagnostics::format_inspection(&plan));

    // Must never arm TempoSynchronizedTransition or BassSwapTransition on Phase 1-5 executor!
    assert!(plan.is_currently_executable());
    assert_ne!(plan.style, TransitionStyle::TempoSynchronizedTransition);
    assert_ne!(plan.style, TransitionStyle::BassSwapTransition);
}

#[test]
fn test_planner_tempo_mismatch_tiers() {
    let planner = TransitionPlanner::new();

    // Small mismatch: 128 vs 130 BPM (~1.5%)
    let tl_a = create_mock_timeline(120.0, 128.0, MusicalKey::CMajor, false, false);
    let tl_b = create_mock_timeline(120.0, 130.0, MusicalKey::CMajor, false, false);
    let ctx_small = TransitionContext {
        outgoing_generation: 1,
        incoming_generation: 2,
        outgoing_duration_ms: 120_000,
        incoming_duration_ms: 120_000,
        current_outgoing_source_ms: 100_000,
        current_output_frame: 4_410_000,
        sample_rate: 44_100,
        channels: 2,
        outgoing_timeline: Some(tl_a),
        incoming_timeline: Some(tl_b),
        buffer_health: BufferHealth::Healthy,
        available_prep_time_ms: 20_000,
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Standard,
    };
    let plan_small = planner.plan(&ctx_small);
    assert!(plan_small.is_currently_executable());
    assert!(plan_small.duration_secs >= 1.5, "Small BPM mismatch should allow musical blend");
    assert!(plan_small.alignment.bpm_delta <= 2.5);

    // Large mismatch: 120 vs 148 BPM (> 20%)
    let tl_c = create_mock_timeline(120.0, 120.0, MusicalKey::CMajor, false, false);
    let tl_d = create_mock_timeline(120.0, 148.0, MusicalKey::CMajor, false, false);
    let ctx_large = TransitionContext {
        outgoing_generation: 3,
        incoming_generation: 4,
        outgoing_duration_ms: 120_000,
        incoming_duration_ms: 120_000,
        current_outgoing_source_ms: 100_000,
        current_output_frame: 4_410_000,
        sample_rate: 44_100,
        channels: 2,
        outgoing_timeline: Some(tl_c),
        incoming_timeline: Some(tl_d),
        buffer_health: BufferHealth::Healthy,
        available_prep_time_ms: 20_000,
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Standard,
    };
    let plan_large = planner.plan(&ctx_large);
    assert!(plan_large.is_currently_executable());
    // Large mismatch without Phase 7 tempo stretch should restrict overlap to prevent trainwreck
    assert!(plan_large.duration_secs <= 4.0, "Large BPM mismatch should shorten overlap");
    assert!(plan_large.advisory_tempo_plan.is_some(), "Expected advisory tempo plan for large BPM delta");
}

#[test]
fn test_planner_meter_mismatch_4_4_to_3_4() {
    let planner = TransitionPlanner::new();

    let tl_4_4 = create_mock_timeline(120.0, 120.0, MusicalKey::CMajor, false, false);

    // Create 3/4 meter incoming timeline
    let mut tl_3_4_raw = FeatureTimeline::new(22_050, 512);
    let num_frames = (120.0 * 22_050.0 / 512.0) as usize;
    let mut frames = Vec::with_capacity(num_frames);
    for i in 0..num_frames {
        frames.push(FeatureFrame {
            timestamp_secs: i as f32 * (512.0 / 22_050.0),
            frame_index: i as u32,
            rms: 0.20,
            peak: 0.35,
            loudness_db: -14.0,
            bass_ratio: 0.25,
            spectral_flux: 0.05,
            spectral_centroid: 1200.0,
            spectral_flatness: 0.08,
            chroma: Default::default(),
        });
    }
    tl_3_4_raw.set_frames(frames, 120.0);

    let beat_period_secs = 60.0 / 120.0;
    let beats: Vec<BeatEvent> = (0..(120.0 / beat_period_secs) as usize)
        .map(|idx| BeatEvent {
            time_secs: idx as f32 * beat_period_secs,
            beat_index: idx as u32,
            bar_index: (idx / 3) as u32,
            beat_in_bar: (idx % 3) as u16,
            confidence: 0.95,
            strength: 0.80,
            local_bpm: 120.0,
            is_inferred: false,
            is_downbeat: idx % 3 == 0,
        })
        .collect();
    let downbeats: Vec<DownbeatEvent> = beats
        .iter()
        .filter(|b| b.beat_index % 3 == 0)
        .map(|b| DownbeatEvent {
            time_secs: b.time_secs,
            bar_index: b.bar_index,
            confidence: 0.95,
            meter: Meter::new(MeterKind::ThreeFour, 0.95),
        })
        .collect();

    tl_3_4_raw.set_rhythm(RhythmAnalysis {
        beats,
        downbeats,
        tempo_map: TempoMap::constant(120.0, 120.0, 0.95),
        primary_bpm: 120.0,
        meter: Meter::new(MeterKind::ThreeFour, 0.95),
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

    let ctx = TransitionContext {
        outgoing_generation: 1,
        incoming_generation: 2,
        outgoing_duration_ms: 120_000,
        incoming_duration_ms: 120_000,
        current_outgoing_source_ms: 100_000,
        current_output_frame: 4_410_000,
        sample_rate: 44_100,
        channels: 2,
        outgoing_timeline: Some(tl_4_4),
        incoming_timeline: Some(Arc::new(tl_3_4_raw)),
        buffer_health: BufferHealth::Healthy,
        available_prep_time_ms: 20_000,
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Standard,
    };

    let plan = planner.plan(&ctx);
    assert!(plan.is_currently_executable());
    // Meter mismatch detected: alignment.meter_compatible should be false
    assert!(!plan.alignment.meter_compatible);
}

#[test]
fn test_planner_four_vocal_regimes() {
    let planner = TransitionPlanner::new();

    // 1. I -> I (no vocals on either track)
    let tl_ii_a = create_mock_timeline(120.0, 128.0, MusicalKey::CMajor, false, false);
    let tl_ii_b = create_mock_timeline(120.0, 128.0, MusicalKey::CMajor, false, false);
    let ctx_ii = TransitionContext {
        outgoing_generation: 1,
        incoming_generation: 2,
        outgoing_duration_ms: 120_000,
        incoming_duration_ms: 120_000,
        current_outgoing_source_ms: 100_000,
        current_output_frame: 4_410_000,
        sample_rate: 44_100,
        channels: 2,
        outgoing_timeline: Some(tl_ii_a),
        incoming_timeline: Some(tl_ii_b),
        buffer_health: BufferHealth::Healthy,
        available_prep_time_ms: 20_000,
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Standard,
    };
    let plan_ii = planner.plan(&ctx_ii);
    assert_eq!(plan_ii.vocal_regime, VocalRegime::InstrumentalToInstrumental);
    assert!(plan_ii.scores.vocal_score >= 0.95);

    // 2. V -> I (outgoing has vocals at end, incoming is instrumental)
    let tl_vi_a = create_mock_timeline(120.0, 128.0, MusicalKey::CMajor, true, false);
    let tl_vi_b = create_mock_timeline(120.0, 128.0, MusicalKey::CMajor, false, false);
    let ctx_vi = TransitionContext {
        outgoing_timeline: Some(tl_vi_a),
        incoming_timeline: Some(tl_vi_b),
        ..ctx_ii.clone()
    };
    let plan_vi = planner.plan(&ctx_vi);
    assert!(plan_vi.is_currently_executable());

    // 3. I -> V (outgoing is instrumental, incoming has vocals at start)
    let tl_iv_a = create_mock_timeline(120.0, 128.0, MusicalKey::CMajor, false, false);
    let tl_iv_b = create_mock_timeline(120.0, 128.0, MusicalKey::CMajor, false, true);
    let ctx_iv = TransitionContext {
        outgoing_timeline: Some(tl_iv_a),
        incoming_timeline: Some(tl_iv_b),
        ..ctx_ii.clone()
    };
    let plan_iv = planner.plan(&ctx_iv);
    assert!(plan_iv.is_currently_executable());

    // 4. V -> V (both have vocals)
    let tl_vv_a = create_mock_timeline(120.0, 128.0, MusicalKey::CMajor, true, false);
    let tl_vv_b = create_mock_timeline(120.0, 128.0, MusicalKey::CMajor, false, true);
    let ctx_vv = TransitionContext {
        outgoing_timeline: Some(tl_vv_a),
        incoming_timeline: Some(tl_vv_b),
        ..ctx_ii.clone()
    };
    let plan_vv = planner.plan(&ctx_vv);
    assert!(plan_vv.is_currently_executable());
    // Must avoid vocal collision
    assert!(plan_vv.duration_secs <= 4.0);
}

#[test]
fn test_planner_cold_ending_and_silence() {
    let planner = TransitionPlanner::new();

    // Outgoing timeline with Silence section at the end
    let mut tl = FeatureTimeline::new(22_050, 512);
    let dur = 100.0;
    let num_frames = (dur * 22_050.0 / 512.0) as usize;
    let mut frames = Vec::with_capacity(num_frames);
    for i in 0..num_frames {
        let ts = i as f32 * (512.0 / 22_050.0);
        let is_silence = ts >= 95.0;
        frames.push(FeatureFrame {
            timestamp_secs: ts,
            frame_index: i as u32,
            rms: if is_silence { 0.001 } else { 0.25 },
            peak: if is_silence { 0.002 } else { 0.40 },
            loudness_db: if is_silence { -60.0 } else { -14.0 },
            bass_ratio: 0.20,
            spectral_flux: 0.05,
            spectral_centroid: 1000.0,
            spectral_flatness: 0.1,
            chroma: Default::default(),
        });
    }
    tl.set_frames(frames, dur);
    tl.set_structure(StructureAnalysis {
        segments: vec![
            StructuralSegment {
                kind: SegmentKind::HighEnergy,
                start_time_secs: 0.0,
                end_time_secs: 95.0,
                duration_secs: 95.0,
                start_beat_idx: None,
                end_beat_idx: None,
                energy_level: 0.8,
                vocal_density: 0.0,
                is_repeated: false,
                confidence: 0.9,
            },
            StructuralSegment {
                kind: SegmentKind::Silence,
                start_time_secs: 95.0,
                end_time_secs: 100.0,
                duration_secs: 5.0,
                start_beat_idx: None,
                end_beat_idx: None,
                energy_level: 0.01,
                vocal_density: 0.0,
                is_repeated: false,
                confidence: 0.95,
            },
        ],
        boundaries: Vec::new(),
        novelty_curve: Vec::new(),
        intro_segment: None,
        outro_segment: None,
        fingerprints: Vec::new(),
        repetition: None,
        overall_confidence: 0.9,
    });

    let incoming = create_mock_timeline(120.0, 128.0, MusicalKey::CMajor, false, false);

    let ctx = TransitionContext {
        outgoing_generation: 1,
        incoming_generation: 2,
        outgoing_duration_ms: 100_000,
        incoming_duration_ms: 120_000,
        current_outgoing_source_ms: 90_000,
        current_output_frame: 3_969_000,
        sample_rate: 44_100,
        channels: 2,
        outgoing_timeline: Some(Arc::new(tl)),
        incoming_timeline: Some(incoming),
        buffer_health: BufferHealth::Healthy,
        available_prep_time_ms: 10_000,
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Standard,
    };

    let plan = planner.plan(&ctx);
    assert!(plan.is_currently_executable());
    // Overlap should be anchored to transition window before the dead silence
    assert!(plan.outgoing_start_secs <= 96.0);
}

#[test]
fn test_planner_500_job_stress_and_determinism() {
    let planner = TransitionPlanner::new();

    let tl_a = create_mock_timeline(120.0, 128.0, MusicalKey::CMajor, false, false);
    let tl_b = create_mock_timeline(120.0, 128.0, MusicalKey::GMajor, false, false);

    let ctx = TransitionContext {
        outgoing_generation: 10,
        incoming_generation: 11,
        outgoing_duration_ms: 120_000,
        incoming_duration_ms: 120_000,
        current_outgoing_source_ms: 100_000,
        current_output_frame: 4_410_000,
        sample_rate: 44_100,
        channels: 2,
        outgoing_timeline: Some(tl_a.clone()),
        incoming_timeline: Some(tl_b.clone()),
        buffer_health: BufferHealth::Healthy,
        available_prep_time_ms: 20_000,
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Standard,
    };

    // First run (baseline)
    let baseline_plan = planner.plan(&ctx);

    let start = std::time::Instant::now();
    for i in 0..500 {
        let plan = planner.plan(&ctx);
        // Strict determinism verification: same context produces identical output
        assert_eq!(plan.style, baseline_plan.style, "Nondeterministic style at iteration {i}");
        assert_eq!(plan.output_start_frame, baseline_plan.output_start_frame);
        assert_eq!(plan.output_duration_frames, baseline_plan.output_duration_frames);
        assert!((plan.scores.overall_score - baseline_plan.scores.overall_score).abs() < 1e-6);
    }
    let elapsed = start.elapsed();
    let per_plan_us = elapsed.as_micros() as f64 / 500.0;
    println!("500 plans executed in {:?} ({:.2} µs/plan)", elapsed, per_plan_us);
    assert!(
        per_plan_us < 10_000.0,
        "Planner too slow: expected < 10000 µs (10 ms in debug), got {:.2} µs",
        per_plan_us
    );
}
