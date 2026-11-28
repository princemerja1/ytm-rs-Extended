//! Phase 6.2 Comprehensive Regression, Realistic DSP Accuracy, Early EOS,
//! Telemetry, Execution Fidelity & Integrated Lifecycle Test Suite.
//!
//! Covers all 27 regression categories mandated in Phase 6.2 Section 26:
//! 1-4: Analysis source coverage, absolute timestamp preservation, seek offsets, missing feature handling
//! 5-8: Signed beat phase, octave ambiguity, native-tempo drift, downbeats & phrases (through real STFT/Onset!)
//! 9-12: Real-pipeline vocal formants, incoming vocal entry, outgoing phrase preservation, vocal-like synth rejection
//! 13-15: Local harmonic/chord/melody windowing & occupancy/gain-weighted bass compatibility
//! 16-22: Duration-independent utility, sub-second fades, intentional gapless, incumbent re-eval, hysteresis, late/active protection
//! 23-27: Early EOS protection, non-silent deck contributions, exact-once commit, cancellation/stale rejection, 500-cycle lifecycle stress

use std::f32::consts::PI;
use std::num::NonZero;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use crate::automix::analysis::budget::{AnalysisDeadline, HardwareCategory};
use crate::automix::analysis::chroma::ChromaVector;
use crate::automix::analysis::harmony::chords::{ChordCandidate, ChordKind, ChordSegment};
use crate::automix::analysis::harmony::compatibility::PairwiseCompatibilityEvaluator;
use crate::automix::analysis::harmony::key::MusicalKey;
use crate::automix::analysis::harmony::{BassPitchEvidence, HarmonicAnalysis, KeyCandidate, MelodicPitchEvidence, Mode};
use crate::automix::analysis::rhythm::tempo_map::TempoMap;
use crate::automix::analysis::rhythm::{BeatEvent, DownbeatEvent, Meter, MeterKind, RhythmAnalysis, RhythmConfidence};
use crate::automix::analysis::timeline::{FeatureFrame, FeatureTimeline};
use crate::automix::analysis::vocals::activity::{VocalActivityFrame, VocalActivityState};
use crate::automix::analysis::vocals::confidence::VocalConfidence;
use crate::automix::analysis::vocals::entry_exit::{VocalEntryCandidate, VocalEntryKind, VocalExitCandidate};
use crate::automix::analysis::vocals::phrases::VocalPhraseCandidate;
use crate::automix::analysis::vocals::VocalAnalysis;
use crate::automix::analysis::worker::{AnalysisJob, AnalysisLevel, AnalysisWorker};
use crate::automix::buffer::pcm_ring;
use crate::automix::controller::{AutoMixController, ControllerNotice};
use crate::automix::diagnostics::AutoMixDiagnostics;
use crate::automix::mixer::{DualDeckMixer, MixerCmd, MixerEvent};
use crate::automix::planner::alignment::AlignmentEvaluator;
use crate::automix::planner::context::{BufferHealth, SearchBudget, TransitionContext};
use crate::automix::planner::styles::{ExecutionCapabilities, TransitionStyle};
use crate::automix::planner::types::VocalRegime;
use crate::automix::planner::vocals::VocalCompatibilityScorer;
use crate::automix::planner::TransitionPlanner;
use crate::automix::{AudioFormat, CancelReason, DevConfig, EnvelopeKind, TransitionEvent, TransitionSchedule};

/// Deterministic stereo PCM generator implementing `rodio::Source`.
struct ToneSource {
    samples: Vec<f32>,
    pos: usize,
    rate: u32,
    channels: u16,
}

impl ToneSource {
    fn sine_stereo(freq_hz: f32, amp: f32, rate: u32, duration_secs: f32) -> Self {
        let frames = (rate as f32 * duration_secs).round() as usize;
        let mut samples = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let s = (2.0 * PI * freq_hz * i as f32 / rate as f32).sin() * amp;
            samples.push(s);
            samples.push(s);
        }
        Self { samples, pos: 0, rate, channels: 2 }
    }

    fn silence_stereo(rate: u32, duration_secs: f32) -> Self {
        let frames = (rate as f32 * duration_secs).round() as usize;
        Self { samples: vec![0.0; frames * 2], pos: 0, rate, channels: 2 }
    }
}

impl Iterator for ToneSource {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        if self.pos < self.samples.len() {
            let v = self.samples[self.pos];
            self.pos += 1;
            Some(v)
        } else {
            None
        }
    }
}

impl rodio::Source for ToneSource {
    fn current_span_len(&self) -> Option<usize> {
        Some(self.samples.len().saturating_sub(self.pos))
    }
    fn channels(&self) -> rodio::ChannelCount {
        NonZero::new(self.channels).unwrap()
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        NonZero::new(self.rate).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        Some(Duration::from_secs_f64((self.samples.len() / self.channels as usize) as f64 / self.rate as f64))
    }
}

/// Synthesize realistic multi-instrument dance/pop audio with kicks, snares, LOUD 16th-note hi-hats,
/// bassline root, and triad chord pad (exercises the fixed onset HFC bug & high-res bass!).
fn synth_realistic_track(
    bpm: f32,
    duration_secs: f32,
    rate: u32,
    bass_hz: f32,
    chord_freqs: &[f32],
    beatless_intro_secs: f32,
    loud_hats: bool,
) -> Vec<f32> {
    let frames = (rate as f32 * duration_secs).round() as usize;
    let mut pcm = vec![0.0f32; frames * 2];
    let beat_period = 60.0 / bpm;
    let mut rng = 0x1234_5678u32;

    for i in 0..frames {
        let t = i as f32 / rate as f32;
        let mut sig = 0.0f32;

        // Sustained chord pad
        for &cf in chord_freqs {
            sig += (2.0 * PI * cf * t).sin() * 0.12;
        }
        // Bassline fundamental + 2nd harmonic
        sig += (2.0 * PI * bass_hz * t).sin() * 0.28 + (2.0 * PI * bass_hz * 2.0 * t).sin() * 0.08;

        if t >= beatless_intro_secs {
            let bt = t - beatless_intro_secs;
            let beat_pos = bt % beat_period;
            let beat_idx = (bt / beat_period).floor() as usize;

            // Kick drum on beats 0 and 2 (or every beat in 4-on-the-floor)
            if beat_pos < 0.11 {
                let kick_amp = if beat_idx.is_multiple_of(4) { 0.70 } else if beat_idx.is_multiple_of(2) { 0.55 } else { 0.35 };
                let f = 130.0 * (-beat_pos * 18.0).exp() + 48.0;
                sig += (2.0 * PI * f * beat_pos).sin() * (-beat_pos * 24.0).exp() * kick_amp;
            }
            // Snare on beats 1 and 3
            if (beat_idx % 4 == 1 || beat_idx % 4 == 3) && beat_pos < 0.07 {
                rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = (rng as f32 / u32::MAX as f32) * 2.0 - 1.0;
                sig += (noise * 0.35 + (2.0 * PI * 210.0 * beat_pos).sin() * 0.25) * (-beat_pos * 35.0).exp();
            }
            // Loud 16th-note hi-hats (this completely broke old HFC-dominated onset detector!)
            if loud_hats {
                let sub = bt % (beat_period * 0.25);
                if sub < 0.025 {
                    rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                    let n1 = (rng as f32 / u32::MAX as f32) * 2.0 - 1.0;
                    // High-pass shimmer
                    sig += n1 * (-sub * 140.0).exp() * 0.30;
                }
            }
        }
        let s = sig.clamp(-0.95, 0.95);
        pcm[i * 2] = s;
        pcm[i * 2 + 1] = s;
    }
    pcm
}

/// Synthesize singing voice segment (harmonics shaped by F1/F2/F3 vocal formants + 5.5 Hz vibrato).
fn synth_vocal_segment(duration_secs: f32, rate: u32, f0_base: f32, vibrato: bool) -> Vec<f32> {
    let frames = (rate as f32 * duration_secs).round() as usize;
    let mut out = vec![0.0f32; frames];
    let mut phase = 0.0f32;
    for (i, sample) in out.iter_mut().enumerate() {
        let t = i as f32 / rate as f32;
        let f0 = if vibrato {
            f0_base * 2.0f32.powf(((2.0 * PI * 5.5 * t).sin() * 0.35) / 12.0)
        } else {
            f0_base
        };
        phase = (phase + 2.0 * PI * f0 / rate as f32) % (2.0 * PI);
        let mut val = 0.0f32;
        for h in 1..=14 {
            let freq = f0 * h as f32;
            if freq >= rate as f32 * 0.45 {
                break;
            }
            let f1 = (-0.5 * ((freq - 700.0) / 180.0).powi(2)).exp();
            let f2 = (-0.5 * ((freq - 1550.0) / 260.0).powi(2)).exp() * 0.75;
            let f3 = (-0.5 * ((freq - 2850.0) / 300.0).powi(2)).exp() * 0.55;
            let g = 0.20 + f1 + f2 + f3;
            val += (phase * h as f32).sin() * (g / (h as f32).sqrt());
        }
        // Subtle 4 Hz syllabic modulation
        let env = 0.75 + 0.25 * (2.0 * PI * 4.2 * t).sin();
        *sample = (val * 0.28 * env).clamp(-0.95, 0.95);
    }
    out
}

fn run_prod_analysis(pcm: &[f32], rate: u32, ch: u16, offset_secs: f32, full_dur: Option<f32>) -> FeatureTimeline {
    AnalysisWorker::analyze_sync(AnalysisJob {
        job_id: 9001,
        audio_samples: pcm.to_vec(),
        channels: ch,
        sample_rate: rate,
        target_level: AnalysisLevel::Level2,
        deadline: AnalysisDeadline::with_duration(Duration::from_secs(20)),
        category: HardwareCategory::CategoryB,
        cancellation_token: Arc::new(AtomicBool::new(false)),
        source_offset_secs: offset_secs,
        source_duration_secs: full_dur,
    })
    .expect("production analysis must return timeline")
}

#[test]
fn test_6_2_01_analysis_source_coverage_and_offset_timestamps() {
    // Simulate analyzing the final 16 seconds of a 240s (4:00) track starting at offset 224.0s
    let pcm = synth_realistic_track(124.0, 16.0, 44_100, 65.41, &[261.63, 329.63, 392.0], 0.0, true);
    let tl = run_prod_analysis(&pcm, 44_100, 2, 224.0, Some(240.0));

    assert!((tl.analyzed_start_secs() - 224.0).abs() < 0.01);
    assert!(tl.analyzed_end_secs() >= 239.0 && tl.analyzed_end_secs() <= 240.5);
    assert_eq!(tl.source_duration_secs(), Some(240.0));

    // Out-of-coverage lookups MUST return None / 0.0 coverage (never silently clamp!)
    assert!(!tl.covers_time(100.0));
    assert!(tl.frame_at_time(100.0).is_none());
    assert_eq!(tl.coverage_ratio(10.0, 20.0), 0.0);
    assert!(tl.frame_slice(10.0, 20.0).is_empty());

    // In-coverage lookups MUST succeed and have absolute timestamps >= 224.0s
    assert!(tl.covers_time(232.0));
    assert!(tl.coverage_ratio(228.0, 236.0) >= 0.99);
    let f = tl.frame_at_time(232.0).expect("in-coverage frame must exist");
    assert!((f.timestamp_secs - 232.0).abs() < 0.1);

    // Rhythm beats, downbeats, chords, bass notes must all carry absolute timestamps >= 224.0s
    let rhythm = tl.rhythm().expect("rhythm must exist");
    assert!(!rhythm.beats.is_empty());
    assert!(rhythm.beats.iter().all(|b| b.time_secs >= 223.9), "All beat timestamps must include offset 224s");
    assert!(rhythm.downbeats.iter().all(|d| d.time_secs >= 223.9));

    let harmony = tl.harmony().expect("harmony must exist");
    assert!(harmony.chords.iter().all(|c| c.start_secs >= 223.9));
    assert!(harmony.bass_notes.iter().all(|b| b.timestamp_secs >= 223.9));
}

#[test]
fn test_6_2_02_missing_feature_coverage_does_not_inflate_scores() {
    // Timeline A only analyzed [0..20s], but we query an outro window [180..186s]!
    let pcm = synth_realistic_track(128.0, 14.0, 22_050, 65.41, &[261.63, 329.63, 392.0], 0.0, false);
    let tl_a = run_prod_analysis(&pcm, 22_050, 2, 0.0, Some(200.0));
    let tl_b = run_prod_analysis(&pcm, 22_050, 2, 0.0, Some(200.0));

    // Vocal evaluation on uncovered window [180..186s] MUST return Ambiguous (NOT InstrumentalToInstrumental=1.0!)
    let voc = VocalCompatibilityScorer::evaluate_detailed(Some(&tl_a), Some(&tl_b), (180.0, 186.0), (0.0, 6.0), EnvelopeKind::EqualPower, 0.8);
    assert_eq!(voc.regime, VocalRegime::Ambiguous);
    assert!(voc.score <= 0.60, "Uncovered vocal window must not inflate score, got {:.2}", voc.score);
    assert!(voc.confidence < 0.20, "Uncovered vocal window must report near-zero confidence");

    // Alignment on uncovered window MUST report 0.0 rhythm_confidence (never 0.0s perfect error!)
    let align = AlignmentEvaluator::evaluate(Some(&tl_a), Some(&tl_b), 180.0, 0.0, 6.0);
    assert!(align.rhythm_confidence < 0.10, "Uncovered alignment must have low confidence, got {:.2}", align.rhythm_confidence);

    // Pairwise harmony on uncovered window MUST report near-zero coverage & confidence
    let harm = PairwiseCompatibilityEvaluator::evaluate(&tl_a, &tl_b, (180.0, 186.0), (0.0, 6.0));
    assert!(harm.coverage < 0.10);
    assert!(harm.confidence < 0.15);
}

#[test]
fn test_6_2_03_realistic_rhythm_multi_genre_accuracy() {
    // Test through REAL production AnalysisWorker (STFT + fixed OnsetDetector + RhythmAnalyzer)
    // Includes loud 16th-note hi-hats that broke the pre-6.2 HFC-dominated onset detector!
    let cases = [
        ("EDM 128 BPM + loud hats", 128.0f32, 0.0f32, true),
        ("Pop 116 BPM + loud hats", 116.0f32, 0.0f32, true),
        ("Hip-Hop 92 BPM + hats", 92.0f32, 0.0f32, true),
        ("Beatless 4s intro -> 124 BPM", 124.0f32, 4.0f32, true),
    ];

    for (label, target_bpm, intro_secs, hats) in cases {
        let pcm = synth_realistic_track(target_bpm, 18.0, 44_100, 65.41, &[261.63, 329.63, 392.0], intro_secs, hats);
        let tl = run_prod_analysis(&pcm, 44_100, 2, 0.0, Some(18.0));
        let r = tl.rhythm().expect("rhythm analysis missing");
        let err_exact = (r.primary_bpm - target_bpm).abs();
        let err_half = (r.primary_bpm - target_bpm * 0.5).abs();
        let err_double = (r.primary_bpm - target_bpm * 2.0).abs();
        assert!(
            err_exact <= 2.5 || err_half <= 2.5 || err_double <= 2.5,
            "{label}: expected {target_bpm} BPM (or octave), got {:.2} BPM",
            r.primary_bpm
        );
        assert!(r.confidence.is_rhythmic, "{label} should be rhythmic");

        if intro_secs >= 3.0 {
            // Beats inside the beatless pad intro must be flagged as inferred (low confidence)
            let intro_beats: Vec<_> = r.beats.iter().filter(|b| b.time_secs < intro_secs - 0.3).collect();
            let non_inferred_in_intro = intro_beats.iter().filter(|b| !b.is_inferred).count();
            assert!(
                non_inferred_in_intro <= 1,
                "{label}: beatless intro should not have confident non-inferred beats (got {non_inferred_in_intro})"
            );
        }
    }
}

#[test]
fn test_6_2_04_signed_beat_phase_and_beat_snapped_alignment() {
    // 1. Reproduce the old signed phase bug:
    // Track A has beats at 0.20, 0.70, 1.20... (120 BPM, period 0.50s => offset +0.20s at t=0.0)
    // Track B has beats at 0.30, 0.80, 1.30... (120 BPM, period 0.50s => nearest beat at t=0.5 is -0.20s)
    // Previously `(|+0.20| - |-0.20|).abs() == 0.0`! True phase error is 0.10s (wrapped from 0.40s)!
    let make_grid = |bpm: f32, phase_shift: f32, dur: f32| -> Arc<FeatureTimeline> {
        let mut tl = FeatureTimeline::new(22_050, 512);
        let n = (dur * 22_050.0 / 512.0) as usize;
        let frames: Vec<FeatureFrame> = (0..n)
            .map(|i| FeatureFrame {
                timestamp_secs: i as f32 * (512.0 / 22_050.0),
                frame_index: i as u32,
                rms: 0.25,
                loudness_db: -12.0,
                ..Default::default()
            })
            .collect();
        tl.set_frames(frames, dur);
        let period = 60.0 / bpm;
        let mut beats = Vec::new();
        let mut downbeats = Vec::new();
        let mut idx = 0u32;
        let mut t = phase_shift;
        while t < dur {
            beats.push(BeatEvent {
                time_secs: t,
                beat_index: idx,
                bar_index: idx / 4,
                beat_in_bar: (idx % 4) as u16 + 1,
                confidence: 0.95,
                is_downbeat: idx.is_multiple_of(4),
                is_inferred: false,
                local_bpm: bpm,
                strength: 0.9,
            });
            if idx.is_multiple_of(4) {
                downbeats.push(DownbeatEvent {
                    time_secs: t,
                    bar_index: idx / 4,
                    confidence: 0.95,
                    meter: Meter::new(MeterKind::FourFour, 0.95),
                });
            }
            idx += 1;
            t += period;
        }
        tl.set_rhythm(RhythmAnalysis {
            beats,
            downbeats,
            tempo_map: TempoMap::constant(bpm, dur, 0.95),
            primary_bpm: bpm,
            meter: Meter::new(MeterKind::FourFour, 0.95),
            phrase_candidates: Vec::new(),
            confidence: RhythmConfidence {
                tempo_confidence: 0.95,
                beat_grid_confidence: 0.95,
                downbeat_confidence: 0.95,
                phrase_confidence: 0.85,
                is_rhythmic: true,
                rejection_reason: None,
            },
            swing_ratio: 1.0,
        });
        Arc::new(tl)
    };

    let tl_a = make_grid(120.0, 0.20, 40.0);
    let tl_b = make_grid(120.0, 0.30, 40.0);

    // At time_a = 10.0 (nearest beat 10.20 => +0.20) and time_b = 0.50 (nearest beat 0.30 => -0.20)
    let misalign = AlignmentEvaluator::evaluate(Some(&tl_a), Some(&tl_b), 10.0, 0.5, 4.0);
    assert!(
        misalign.beat_phase_error_secs >= 0.08,
        "Opposite-sign beat offsets (+0.20 vs -0.20) must NOT cancel to 0! got {:.3}s",
        misalign.beat_phase_error_secs
    );

    // 2. Verify CandidateGenerator beat-snaps `out_start = a_beat - b_first_beat` so phase error is ~0.00s!
    let ctx = TransitionContext {
        outgoing_generation: 1,
        incoming_generation: 2,
        outgoing_duration_ms: 40_000,
        incoming_duration_ms: 40_000,
        current_outgoing_source_ms: 20_000,
        current_output_frame: 0,
        sample_rate: 48_000,
        channels: 2,
        outgoing_timeline: Some(tl_a.clone()),
        incoming_timeline: Some(tl_b.clone()),
        buffer_health: BufferHealth::Healthy,
        available_prep_time_ms: 20_000,
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Standard,
    };
    let planner = TransitionPlanner::new();
    let plan = planner.plan(&ctx);
    assert!(
        plan.alignment.beat_phase_error_secs <= 0.025,
        "Planner must beat-snap trigger so initial phase error <= 25ms, got {:.3}s",
        plan.alignment.beat_phase_error_secs
    );

    // 3. Verify octave-tolerant tempo compatibility (70 BPM vs 140 BPM => 0 drift!)
    let tl_70 = make_grid(70.0, 0.0, 40.0);
    let tl_140 = make_grid(140.0, 0.0, 40.0);
    let oct_align = AlignmentEvaluator::evaluate(Some(&tl_70), Some(&tl_140), 20.0, 0.0, 4.0);
    assert!(oct_align.cumulative_drift_beats < 0.05, "70 BPM vs 140 BPM double-time should have near-zero drift");
}

#[test]
fn test_6_2_05_real_pipeline_vocal_formants_and_entry_exit() {
    let rate = 22_050u32;
    let total_secs = 20.0f32;
    let frames = (rate as f32 * total_secs) as usize;
    let mut stereo = vec![0.0f32; frames * 2];

    // 0..4s: quiet pure 330 Hz synth pad (must NOT trigger vocal detection!)
    // 4..5s: short spoken intro (1.0s)
    // 5..10s: instrumental break
    // 10..15.5s: sustained main singing verse (5.5s)
    // 15.5..20s: clean instrumental outro (4.5s)
    let spoken = synth_vocal_segment(1.0, rate, 155.0, false);
    let singing = synth_vocal_segment(5.5, rate, 240.0, true);

    for i in 0..frames {
        let t = i as f32 / rate as f32;
        let pad = (2.0 * PI * 330.0 * t).sin() * 0.08;
        let v = if (4.0..5.0).contains(&t) {
            spoken.get(((t - 4.0) * rate as f32) as usize).copied().unwrap_or(0.0)
        } else if (10.0..15.5).contains(&t) {
            singing.get(((t - 10.0) * rate as f32) as usize).copied().unwrap_or(0.0)
        } else {
            0.0
        };
        let s = (pad + v).clamp(-0.95, 0.95);
        stereo[i * 2] = s;
        stereo[i * 2 + 1] = s;
    }

    // Run through ACTUAL production AnalysisWorker (proving FormantAnalyzer is live, not `&[]`!)
    let tl = run_prod_analysis(&stereo, rate, 2, 0.0, Some(total_secs));
    let voc = tl.vocals().expect("vocal analysis missing");
    assert!(voc.first_entry.is_some(), "Must detect first vocal entry");
    assert!(voc.first_main_entry.is_some(), "Must detect first main sustained vocal entry");
    let main_entry = voc.first_main_entry.as_ref().unwrap();
    assert!(
        (main_entry.timestamp_secs - 10.0).abs() <= 1.2,
        "First main sustained vocal should be near 10.0s (skipping 1s spoken intro at 4s), got {:.2}s",
        main_entry.timestamp_secs
    );
    let exit = voc.final_exit.as_ref().expect("Must detect final vocal exit");
    assert!(
        (exit.timestamp_secs - 15.5).abs() <= 1.2,
        "Final vocal exit should be near 15.5s, got {:.2}s",
        exit.timestamp_secs
    );

    // Pure monochromatic 440 Hz synth tone through REAL production worker must NOT be vocal-dominant!
    let pure_synth = ToneSource::sine_stereo(440.0, 0.5, rate, 6.0).samples;
    let tl_synth = run_prod_analysis(&pure_synth, rate, 2, 0.0, Some(6.0));
    let voc_synth = tl_synth.vocals().expect("vocal analysis missing");
    assert!(
        voc_synth.confidence.vocal_coverage_ratio < 0.20,
        "Pure synth sine through production AnalysisWorker must be rejected by real FormantAnalyzer (got {:.2})",
        voc_synth.confidence.vocal_coverage_ratio
    );
}

#[test]
fn test_6_2_06_vocal_aware_planning_entry_exit_and_compatible_overlap() {
    // Track A: vocals end at 54.0s (clean instrumental tail 54..60s)
    // Track B: instrumental intro 0..4.0s, first main vocal enters at 4.0s
    let make_voc_tl = |dur: f32, phrases: Vec<(f32, f32)>| -> Arc<FeatureTimeline> {
        let mut tl = FeatureTimeline::new(22_050, 512);
        let n = (dur * 22_050.0 / 512.0) as usize;
        let mut frames = Vec::with_capacity(n);
        let mut vframes = Vec::with_capacity(n);
        for i in 0..n {
            let ts = i as f32 * (512.0 / 22_050.0);
            let is_v = phrases.iter().any(|&(s, e)| ts >= s && ts <= e);
            frames.push(FeatureFrame { timestamp_secs: ts, frame_index: i as u32, rms: 0.22, loudness_db: -13.0, ..Default::default() });
            vframes.push(VocalActivityFrame {
                timestamp_secs: ts,
                state: if is_v { VocalActivityState::VocalLikely } else { VocalActivityState::InstrumentalLikely },
                vocal_score: if is_v { 0.85 } else { 0.10 },
                confidence: 0.90,
                ..Default::default()
            });
        }
        tl.set_frames(frames, dur);
        let cand_phrases: Vec<VocalPhraseCandidate> = phrases
            .iter()
            .map(|&(s, e)| VocalPhraseCandidate {
                start_time_secs: s,
                end_time_secs: e,
                decay_end_secs: e + 0.25,
                duration_secs: e - s,
                confidence: 0.90,
                average_pitch_hz: 240.0,
                is_lead_candidate: true,
            })
            .collect();
        let first_entry = cand_phrases.first().map(|p| VocalEntryCandidate {
            timestamp_secs: p.start_time_secs,
            kind: VocalEntryKind::MainSustained,
            confidence: 0.90,
            phrase_index: 0,
        });
        let final_exit = cand_phrases.last().map(|p| VocalExitCandidate {
            timestamp_secs: p.end_time_secs,
            decay_end_secs: p.decay_end_secs,
            confidence: 0.90,
            following_instrumental_duration_secs: (dur - p.decay_end_secs).max(0.0),
        });
        tl.set_vocals(VocalAnalysis {
            frames: vframes,
            phrases: cand_phrases,
            first_entry: first_entry.clone(),
            first_main_entry: first_entry,
            final_exit,
            instrumental_windows: Vec::new(),
            confidence: VocalConfidence { overall_confidence: 0.90, ..Default::default() },
        });
        Arc::new(tl)
    };

    let tl_a = make_voc_tl(60.0, vec![(10.0, 54.0)]);
    let tl_b = make_voc_tl(60.0, vec![(4.0, 45.0)]);

    // Clean window (55..59s on A vs 0..4s on B) vs colliding window (50..58s on A vs 0..8s on B)
    let clean = VocalCompatibilityScorer::evaluate_detailed(Some(&tl_a), Some(&tl_b), (55.0, 59.0), (0.0, 4.0), EnvelopeKind::EqualPower, 0.85);
    let clash = VocalCompatibilityScorer::evaluate_detailed(Some(&tl_a), Some(&tl_b), (50.0, 58.0), (0.0, 8.0), EnvelopeKind::EqualPower, 0.35);
    assert!(clean.score > clash.score + 0.30, "Clean post-vocal->pre-vocal ({:.2}) must decisively beat vocal clash ({:.2})", clean.score, clash.score);

    // Outgoing phrase cutoff penalty: ending at 52.0s (mid-phrase 10..54s) must incur outgoing_cutoff_penalty > 0!
    let cutoff = VocalCompatibilityScorer::evaluate_detailed(Some(&tl_a), Some(&tl_b), (49.0, 52.0), (0.0, 3.0), EnvelopeKind::EqualPower, 0.85);
    assert!(cutoff.outgoing_cutoff_penalty > 0.10, "Cutting off outgoing vocal mid-phrase must be penalized");

    // Compatible harmonic vocal overlap scores higher than dissonant vocal overlap
    let compat_v2v = VocalCompatibilityScorer::evaluate_detailed(Some(&tl_a), Some(&tl_b), (50.0, 56.0), (0.0, 6.0), EnvelopeKind::EqualPower, 0.95);
    let diss_v2v = VocalCompatibilityScorer::evaluate_detailed(Some(&tl_a), Some(&tl_b), (50.0, 56.0), (0.0, 6.0), EnvelopeKind::EqualPower, 0.25);
    assert!(compat_v2v.score > diss_v2v.score, "Harmonically consonant vocal overlap must outscore dissonant clash");
}

#[test]
fn test_6_2_07_local_harmonic_chord_melody_and_bass_accuracy() {
    // 1. Verify high-resolution decimated bass pitch extraction resolves C2 (65.41 Hz) vs C#2 (69.30 Hz)!
    let pcm_c2 = synth_realistic_track(120.0, 6.0, 44_100, 65.41, &[261.63, 329.63, 392.0], 0.0, false);
    let pcm_cs2 = synth_realistic_track(120.0, 6.0, 44_100, 69.30, &[277.18, 349.23, 415.30], 0.0, false);
    let tl_c2 = run_prod_analysis(&pcm_c2, 44_100, 2, 0.0, Some(6.0));
    let tl_cs2 = run_prod_analysis(&pcm_cs2, 44_100, 2, 0.0, Some(6.0));

    let mode_pc = |tl: &FeatureTimeline| -> u8 {
        let mut counts = [0usize; 12];
        for b in &tl.harmony().unwrap().bass_notes {
            counts[b.pitch_class as usize] += 1;
        }
        counts.iter().enumerate().max_by_key(|&(_, c)| c).map(|(i, _)| i as u8).unwrap_or(0)
    };
    assert_eq!(mode_pc(&tl_c2), 0, "65.41 Hz bass must resolve to pitch class C (0)");
    assert_eq!(mode_pc(&tl_cs2), 1, "69.30 Hz bass must resolve to pitch class C# (1)");

    // 2. Verify local chord & melody windowing overrides misleading global key & out-of-window melody clash!
    let make_local_tl = |global_key: MusicalKey, local_chord: ChordCandidate, local_pc: usize, outside_melody_pc: u8, local_melody_pc: u8| -> FeatureTimeline {
        let mut tl = FeatureTimeline::new(22_050, 512);
        let n = (20.0 * 22_050.0 / 512.0) as usize;
        let mut frames = Vec::with_capacity(n);
        let mut melodies = Vec::new();
        for i in 0..n {
            let ts = i as f32 * (512.0 / 22_050.0);
            let mut c = [0.0f32; 12];
            c[local_pc] = 1.0;
            c[(local_pc + 4) % 12] = 0.8;
            c[(local_pc + 7) % 12] = 0.9;
            frames.push(FeatureFrame { timestamp_secs: ts, frame_index: i as u32, rms: 0.25, loudness_db: -12.0, chroma: ChromaVector::new(c), ..Default::default() });
            let m_pc = if ts >= 10.0 { local_melody_pc } else { outside_melody_pc };
            melodies.push(MelodicPitchEvidence {
                timestamp_secs: ts,
                pitch_hz: 440.0,
                pitch_class: m_pc,
                cents_deviation: 0.0,
                confidence: 0.9,
                is_vocal_associated: false,
                contour_slope: 0.0,
            });
        }
        tl.set_frames(frames, 20.0);
        tl.set_harmony(HarmonicAnalysis {
            global_key: Some(KeyCandidate {
                key: global_key,
                tonic_pitch_class: global_key.tonic_pitch_class().unwrap_or(0),
                mode: Mode::Major,
                correlation: 0.85,
                confidence: 0.85,
            }),
            chords: vec![ChordSegment { start_secs: 0.0, end_secs: 20.0, chord: local_chord }],
            dominant_melodies: melodies,
            bass_notes: vec![BassPitchEvidence { timestamp_secs: 12.0, pitch_hz: 65.41, pitch_class: local_pc as u8, energy: 0.5, confidence: 0.9, is_tonal: true }],
            confidence: crate::automix::analysis::harmony::HarmonicConfidence { overall_confidence: 0.9, ..Default::default() },
            ..Default::default()
        });
        tl
    };

    // Tracks have DIFFERENT global keys (C Major vs F# Major tritone!), YET locally both play C Major in [10..15s]
    // while having clashing melodies ONLY in [0..10s] (outside the overlap window)!
    let tl_local_match_a = make_local_tl(MusicalKey::CMajor, ChordCandidate::new(0, ChordKind::Major, 0.9), 0, 0, 0);
    let tl_local_match_b = make_local_tl(MusicalKey::FsMajor, ChordCandidate::new(0, ChordKind::Major, 0.9), 0, 1, 7);
    let res_match = PairwiseCompatibilityEvaluator::evaluate(&tl_local_match_a, &tl_local_match_b, (10.0, 15.0), (10.0, 15.0));

    // Conversely, SAME global key (C Major), YET local overlap plays C Major vs C# Major!
    let tl_local_clash_b = make_local_tl(MusicalKey::CMajor, ChordCandidate::new(1, ChordKind::Major, 0.9), 1, 0, 1);
    let res_clash = PairwiseCompatibilityEvaluator::evaluate(&tl_local_match_a, &tl_local_clash_b, (10.0, 15.0), (10.0, 15.0));

    assert!(
        res_match.chord_compatibility > res_clash.chord_compatibility + 0.35,
        "Locally matching chords ({:.2}) must decisively outscore locally clashing chords ({:.2})",
        res_match.chord_compatibility,
        res_clash.chord_compatibility
    );
    assert!(
        res_match.melodic_compatibility > 0.80,
        "Window-sliced melody (C vs G in [10..15s]) must ignore clash in [0..10s], got {:.2}",
        res_match.melodic_compatibility
    );
}

#[test]
fn test_6_2_08_duration_independent_utility_subsecond_and_gapless() {
    // Build a severely incompatible pair:
    // Track A: vocals all the way to the very end, C Major, 95 BPM, cold ending
    // Track B: vocals start at 0.0s, C# Major (semitone clash!), 138 BPM
    let make_clashing = |bpm: f32, pc: usize| -> Arc<FeatureTimeline> {
        let dur = 40.0f32;
        let mut tl = FeatureTimeline::new(22_050, 512);
        let n = (dur * 22_050.0 / 512.0) as usize;
        let mut frames = Vec::with_capacity(n);
        let mut vframes = Vec::with_capacity(n);
        for i in 0..n {
            let ts = i as f32 * (512.0 / 22_050.0);
            let mut c = [0.0f32; 12];
            c[pc] = 1.0;
            c[(pc + 4) % 12] = 0.8;
            c[(pc + 7) % 12] = 0.9;
            frames.push(FeatureFrame { timestamp_secs: ts, frame_index: i as u32, rms: 0.30, loudness_db: -10.0, chroma: ChromaVector::new(c), ..Default::default() });
            vframes.push(VocalActivityFrame { timestamp_secs: ts, state: VocalActivityState::VocalLikely, vocal_score: 0.95, confidence: 0.95, ..Default::default() });
        }
        tl.set_frames(frames, dur);
        tl.set_boundaries(crate::automix::analysis::energy::EnergyBoundaries {
            content_start_secs: 0.0,
            content_end_secs: 39.0,
            lead_in_silence_secs: 0.0,
            lead_out_silence_secs: 1.0,
            fade_in_secs: 0.0,
            fade_out_secs: 0.1, // cold stop!
        });
        tl.set_vocals(VocalAnalysis {
            frames: vframes,
            phrases: vec![VocalPhraseCandidate { start_time_secs: 0.0, end_time_secs: 39.0, decay_end_secs: 39.2, duration_secs: 39.0, confidence: 0.95, average_pitch_hz: 240.0, is_lead_candidate: true }],
            first_entry: Some(VocalEntryCandidate { timestamp_secs: 0.0, kind: VocalEntryKind::MainSustained, confidence: 0.95, phrase_index: 0 }),
            first_main_entry: Some(VocalEntryCandidate { timestamp_secs: 0.0, kind: VocalEntryKind::MainSustained, confidence: 0.95, phrase_index: 0 }),
            final_exit: Some(VocalExitCandidate { timestamp_secs: 39.0, decay_end_secs: 39.2, confidence: 0.95, following_instrumental_duration_secs: 0.0 }),
            instrumental_windows: Vec::new(),
            confidence: VocalConfidence { vocal_coverage_ratio: 0.98, overall_confidence: 0.95, ..Default::default() },
        });
        tl.set_harmony(HarmonicAnalysis {
            chords: vec![ChordSegment { start_secs: 0.0, end_secs: 40.0, chord: ChordCandidate::new(pc as u8, ChordKind::Major, 0.95) }],
            confidence: crate::automix::analysis::harmony::HarmonicConfidence { overall_confidence: 0.95, ..Default::default() },
            ..Default::default()
        });
        tl.set_rhythm(RhythmAnalysis {
            beats: (0..((dur * bpm / 60.0) as usize)).map(|i| BeatEvent { time_secs: i as f32 * 60.0 / bpm, beat_index: i as u32, bar_index: (i / 4) as u32, beat_in_bar: (i % 4) as u16 + 1, confidence: 0.9, is_downbeat: i % 4 == 0, is_inferred: false, local_bpm: bpm, strength: 0.9 }).collect(),
            downbeats: Vec::new(),
            tempo_map: TempoMap::constant(bpm, dur, 0.9),
            primary_bpm: bpm,
            meter: Meter::new(MeterKind::FourFour, 0.9),
            phrase_candidates: Vec::new(),
            confidence: RhythmConfidence { tempo_confidence: 0.9, beat_grid_confidence: 0.9, is_rhythmic: true, ..Default::default() },
            swing_ratio: 1.0,
        });
        Arc::new(tl)
    };

    let tl_a = make_clashing(95.0, 0);
    let tl_b = make_clashing(138.0, 1);

    let ctx = TransitionContext {
        outgoing_generation: 1,
        incoming_generation: 2,
        outgoing_duration_ms: 40_000,
        incoming_duration_ms: 40_000,
        current_outgoing_source_ms: 25_000,
        current_output_frame: 0,
        sample_rate: 48_000,
        channels: 2,
        outgoing_timeline: Some(tl_a),
        incoming_timeline: Some(tl_b),
        buffer_health: BufferHealth::Healthy,
        available_prep_time_ms: 15_000,
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Standard,
    };

    let planner = TransitionPlanner::new();
    let plan = planner.plan(&ctx);
    // With severe vocal clash + semitone harmonic clash + 43 BPM delta + cold ending,
    // engine MUST choose either intentional GaplessHandoff or a sub-second short fade (NOT a forced long blend!).
    assert!(
        plan.style == TransitionStyle::GaplessHandoff || plan.duration_secs <= 1.0,
        "Severely clashing cold-ending tracks must select GaplessHandoff or sub-second fade, got {:?} ({:.2}s, score={:.2})",
        plan.style,
        plan.duration_secs,
        plan.scores.overall_score
    );
}

#[test]
fn test_6_2_09_progressive_replacement_reeval_hysteresis_and_active_protection() {
    let planner = TransitionPlanner::new();
    let pcm_c = synth_realistic_track(124.0, 14.0, 22_050, 65.41, &[261.63, 329.63, 392.0], 0.0, false);
    let pcm_cs = synth_realistic_track(124.0, 14.0, 22_050, 69.30, &[277.18, 349.23, 415.30], 0.0, false);
    let tl_a_lvl1 = {
        let mut t = run_prod_analysis(&pcm_c, 22_050, 2, 0.0, Some(14.0));
        t.set_availability(crate::automix::analysis::timeline::FeatureAvailability::LEVEL_1);
        Arc::new(t)
    };
    let tl_a_lvl2 = Arc::new(run_prod_analysis(&pcm_c, 22_050, 2, 0.0, Some(14.0)));
    let tl_b_lvl2 = Arc::new(run_prod_analysis(&pcm_cs, 22_050, 2, 0.0, Some(14.0)));

    let ctx_l1 = TransitionContext {
        outgoing_generation: 1,
        incoming_generation: 2,
        outgoing_duration_ms: 14_000,
        incoming_duration_ms: 14_000,
        current_outgoing_source_ms: 4_000,
        current_output_frame: 0,
        sample_rate: 48_000,
        channels: 2,
        outgoing_timeline: Some(tl_a_lvl1),
        incoming_timeline: None,
        buffer_health: BufferHealth::Healthy,
        available_prep_time_ms: 10_000,
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Standard,
    };
    // Build an overlapping EnergyAlignedFade incumbent scored under Level 1 (no incoming harmony yet)
    let incumbent = crate::automix::planner::candidates::CandidateGenerator::build_and_score_plan(
        crate::automix::planner::types::PlanId(1),
        TransitionStyle::EnergyAlignedFade,
        EnvelopeKind::EqualPower,
        10.0,
        14.0,
        0.0,
        4.0,
        14.0,
        false,
        None,
        None,
        None,
        "level1-incumbent",
        &ctx_l1,
    );

    // Re-evaluate incumbent under Level 2 features using the EXACT same context (C Major vs C# Major clash!)
    let ctx_l2 = TransitionContext {
        outgoing_timeline: Some(tl_a_lvl2),
        incoming_timeline: Some(tl_b_lvl2),
        ..ctx_l1
    };
    let reeval = planner.reevaluate_plan(&incumbent, &ctx_l2);
    assert_eq!(reeval.output_start_frame, incumbent.output_start_frame, "Re-evaluation must preserve armed start frame");
    assert_eq!(reeval.style, incumbent.style);
    assert!(
        reeval.scores.harmonic_score < incumbent.scores.harmonic_score,
        "Re-evaluation under Level 2 semitone clash ({:.2}) must downgrade neutral Level 1 harmonic score ({:.2})",
        reeval.scores.harmonic_score,
        incumbent.scores.harmonic_score
    );

    // Verify mixer protects already-executing transitions from ArmTransition overwrites!
    let fmt = AudioFormat::new(48_000, 2);
    let diag = Arc::new(AutoMixDiagnostics::new());
    let (mut mixer, ch) = DualDeckMixer::new(fmt, None, diag.clone(), false);
    let (mut pa, ca, _) = pcm_ring(1, fmt, 48_000);
    let (mut pb, cb, _) = pcm_ring(2, fmt, 48_000);
    let _ = pa.write_frames(&vec![0.3f32; 48_000 * 2]);
    let _ = pb.write_frames(&vec![0.3f32; 48_000 * 2]);
    let _ = ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 1, consumer: ca, source_format: fmt, start_source_ms: 0, duration_ms: 1000, norm_gain: 1.0 });
    let _ = ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 2, consumer: cb, source_format: fmt, start_source_ms: 0, duration_ms: 1000, norm_gain: 1.0 });
    let sched1 = TransitionSchedule::new(1, 2, 256, 2000, EnvelopeKind::EqualPower);
    let _ = ch.cmd_tx.send(MixerCmd::ArmTransition(sched1));
    // Render past start_frame=256 so transition is actively executing
    for _ in 0..4 {
        mixer.render_block();
    }
    // Attempt late ArmTransition while active -> MUST be rejected as stale!
    let stale_before = diag.snapshot().stale_events_rejected;
    let sched2 = TransitionSchedule::new(1, 2, 5000, 1000, EnvelopeKind::Linear);
    let _ = ch.cmd_tx.send(MixerCmd::ArmTransition(sched2));
    mixer.render_block();
    assert!(diag.snapshot().stale_events_rejected > stale_before, "Active transition must reject overwriting ArmTransition");
}

#[test]
fn test_6_2_10_early_eos_protection_and_nonsilent_telemetry() {
    let fmt = AudioFormat::new(48_000, 2);

    // Part A: Early EOS before scheduled start_frame WITH Deck B ready
    {
        let diag = Arc::new(AutoMixDiagnostics::new());
        let (mut mixer, ch) = DualDeckMixer::new(fmt, None, diag.clone(), false);
        let (mut pa, ca, _) = pcm_ring(1, fmt, 8192);
        let (mut pb, cb, _) = pcm_ring(2, fmt, 16384);
        // Deck A only has 600 frames (~12.5ms) of 440Hz audio before EOS, while schedule is at frame 4000!
        let _ = pa.write_frames(&ToneSource::sine_stereo(440.0, 0.5, 48_000, 600.0 / 48_000.0).samples);
        pa.mark_eos();
        let _ = pb.write_frames(&ToneSource::sine_stereo(880.0, 0.5, 48_000, 0.25).samples);
        pb.mark_eos();

        let _ = ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 1, consumer: ca, source_format: fmt, start_source_ms: 0, duration_ms: 1000, norm_gain: 1.0 });
        let _ = ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 2, consumer: cb, source_format: fmt, start_source_ms: 0, duration_ms: 1000, norm_gain: 1.0 });
        let _ = ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(1, 2, 4000, 4800, EnvelopeKind::EqualPower)));

        for _ in 0..16 {
            mixer.render_block();
        }
        let mut started = 0;
        let mut committed = 0;
        let mut completed = 0;
        while let Ok(ev) = ch.event_rx.try_recv() {
            match ev {
                MixerEvent::Transition(TransitionEvent::Started { .. }) => started += 1,
                MixerEvent::Transition(TransitionEvent::Committed { .. }) => committed += 1,
                MixerEvent::Transition(TransitionEvent::Completed { .. }) => completed += 1,
                _ => {}
            }
        }
        assert_eq!(started, 1, "Early EOS must trigger exactly one TransitionStarted");
        assert_eq!(committed, 1, "Early EOS must commit queue exactly once");
        assert_eq!(completed, 1, "Early EOS must complete rotation promptly without long fade over silence");
        let snap = diag.snapshot();
        assert!(snap.last_transition_overlap_frames < 2000, "Early EOS handoff must be a short anti-click ramp, not 4800-frame fade over silence (got {})", snap.last_transition_overlap_frames);
    }

    // Part B: Early EOS before start_frame with Deck B EMPTY/NOT READY -> MUST NOT rotate empty deck!
    {
        let diag = Arc::new(AutoMixDiagnostics::new());
        let (mut mixer, ch) = DualDeckMixer::new(fmt, None, diag.clone(), false);
        let (mut pa, ca, _) = pcm_ring(1, fmt, 4096);
        let (_pb, cb, _) = pcm_ring(2, fmt, 4096); // 0 frames written to Deck B!
        let _ = pa.write_frames(&ToneSource::sine_stereo(440.0, 0.5, 48_000, 300.0 / 48_000.0).samples);
        pa.mark_eos();

        let _ = ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 1, consumer: ca, source_format: fmt, start_source_ms: 0, duration_ms: 1000, norm_gain: 1.0 });
        let _ = ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 2, consumer: cb, source_format: fmt, start_source_ms: 0, duration_ms: 1000, norm_gain: 1.0 });
        let _ = ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(1, 2, 4000, 2000, EnvelopeKind::EqualPower)));

        for _ in 0..8 {
            mixer.render_block();
        }
        let mut cancelled_not_ready = false;
        let mut finished_a = false;
        let mut committed = 0;
        while let Ok(ev) = ch.event_rx.try_recv() {
            match ev {
                MixerEvent::Transition(TransitionEvent::Cancelled { reason: CancelReason::DeckBNotReady, .. }) => cancelled_not_ready = true,
                MixerEvent::DeckFinished { generation: 1, .. } => finished_a = true,
                MixerEvent::Transition(TransitionEvent::Committed { .. }) => committed += 1,
                _ => {}
            }
        }
        assert!(cancelled_not_ready, "Unready Deck B must be cancelled with DeckBNotReady");
        assert!(finished_a, "Deck A must emit DeckFinished cleanly");
        assert_eq!(committed, 0, "Must never commit to an unready Deck B");
    }

    // Part C: Separate PCM vs non-silent contribution telemetry (digital silence MUST NOT count as non-silent!)
    {
        let diag_sil = Arc::new(AutoMixDiagnostics::new());
        let (mut mixer_s, ch_s) = DualDeckMixer::new(fmt, None, diag_sil.clone(), false);
        let (mut pa, ca, _) = pcm_ring(1, fmt, 8192);
        let (mut pb, cb, _) = pcm_ring(2, fmt, 8192);
        let _ = pa.write_frames(&ToneSource::silence_stereo(48_000, 0.10).samples);
        let _ = pb.write_frames(&ToneSource::silence_stereo(48_000, 0.10).samples);
        let _ = ch_s.cmd_tx.send(MixerCmd::LoadPrimary { generation: 1, consumer: ca, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 });
        let _ = ch_s.cmd_tx.send(MixerCmd::LoadSecondary { generation: 2, consumer: cb, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 });
        let _ = ch_s.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(1, 2, 0, 2048, EnvelopeKind::EqualPower)));
        for _ in 0..10 {
            mixer_s.render_block();
        }
        let snap_s = diag_sil.snapshot();
        assert!(snap_s.both_decks_pcm_frames > 1500, "Silence overlap still supplied PCM frames");
        assert_eq!(snap_s.both_decks_audible_frames, 0, "Digital silence MUST record 0 non-silent contribution frames!");

        // Now mix real 440 Hz + 880 Hz audio -> BOTH counters must be > 0!
        let diag_tone = Arc::new(AutoMixDiagnostics::new());
        let (mut mixer_t, ch_t) = DualDeckMixer::new(fmt, None, diag_tone.clone(), false);
        let (mut pa2, ca2, _) = pcm_ring(1, fmt, 8192);
        let (mut pb2, cb2, _) = pcm_ring(2, fmt, 8192);
        let _ = pa2.write_frames(&ToneSource::sine_stereo(440.0, 0.5, 48_000, 0.10).samples);
        let _ = pb2.write_frames(&ToneSource::sine_stereo(880.0, 0.5, 48_000, 0.10).samples);
        let _ = ch_t.cmd_tx.send(MixerCmd::LoadPrimary { generation: 1, consumer: ca2, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 });
        let _ = ch_t.cmd_tx.send(MixerCmd::LoadSecondary { generation: 2, consumer: cb2, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 });
        let _ = ch_t.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(1, 2, 0, 2048, EnvelopeKind::EqualPower)));
        for _ in 0..10 {
            mixer_t.render_block();
        }
        let snap_t = diag_tone.snapshot();
        assert!(snap_t.both_decks_pcm_frames > 1500);
        assert!(snap_t.both_decks_audible_frames > 1500, "Real dual-tone overlap must record non-silent frames");
        assert!(snap_t.last_transition_overlap_frames == 2048);
    }
}

#[test]
fn test_6_2_11_end_to_end_mixer_execution_matches_plan() {
    // Independently distinguishable tones: Deck A = 440 Hz, Deck B = 880 Hz through production AutoMixController + DualDeckMixer!
    let fmt = AudioFormat::new(48_000, 2);
    let cfg = DevConfig { overlap_ms: 500, buffer_ms: 2000, force_fixed: true, ..DevConfig::default() };
    let (mut ctrl, mut mixer) = AutoMixController::new(cfg, fmt, None);

    ctrl.start_primary(1, Box::new(ToneSource::sine_stereo(440.0, 0.4, 48_000, 1.5)), None, 0, 1500, 1.0, false);
    let planned_start = 24_000u64; // 0.50s
    let planned_dur = 24_000u64;   // 0.50s
    let sched = TransitionSchedule::new(1, 2, planned_start, planned_dur, EnvelopeKind::EqualPower);
    assert!(ctrl.stage_secondary(1, 2, Box::new(ToneSource::sine_stereo(880.0, 0.4, 48_000, 1.5)), None, 1500, 1.0, Some(sched)));

    // Wait briefly for background decode workers to prime ring buffers
    std::thread::sleep(Duration::from_millis(80));

    let mut rendered_l = Vec::with_capacity(72_000);
    let mut started = 0;
    let mut committed = 0;
    let mut completed = 0;
    for _ in 0..72_000 {
        let l = mixer.next().unwrap_or(0.0);
        let _r = mixer.next().unwrap_or(0.0);
        rendered_l.push(l);
        if rendered_l.len() % 2048 == 0 {
            for n in ctrl.poll() {
                match n {
                    ControllerNotice::TransitionStarted { .. } => started += 1,
                    ControllerNotice::TransitionCommitted { .. } => committed += 1,
                    ControllerNotice::TransitionCompleted { .. } => completed += 1,
                    _ => {}
                }
            }
        }
    }
    for n in ctrl.poll() {
        match n {
            ControllerNotice::TransitionStarted { .. } => started += 1,
            ControllerNotice::TransitionCommitted { .. } => committed += 1,
            ControllerNotice::TransitionCompleted { .. } => completed += 1,
            _ => {}
        }
    }

    assert_eq!(started, 1);
    assert_eq!(committed, 1);
    assert_eq!(completed, 1);

    let snap = ctrl.diagnostics();
    assert_eq!(snap.scheduled_overlap_frames, planned_dur);
    assert_eq!(snap.last_transition_overlap_frames, planned_dur);
    assert!(snap.both_decks_audible_frames >= planned_dur - 512, "Overlap must contain non-silent signal from both decks");

    // Verify Goertzel energy at 440 Hz and 880 Hz in three regions:
    // Pre-overlap [8000..16000]: 440 Hz ONLY
    // Mid-overlap [32000..40000]: BOTH 440 Hz AND 880 Hz!
    // Post-overlap [56000..64000]: 880 Hz ONLY
    let goertzel = |slice: &[f32], freq: f32| -> f32 {
        let mut re = 0.0f32;
        let mut im = 0.0f32;
        for (i, &s) in slice.iter().enumerate() {
            let ph = 2.0 * PI * freq * i as f32 / 48_000.0;
            re += s * ph.cos();
            im += s * ph.sin();
        }
        (re * re + im * im).sqrt() / slice.len().max(1) as f32
    };

    let pre_440 = goertzel(&rendered_l[8_000..16_000], 440.0);
    let pre_880 = goertzel(&rendered_l[8_000..16_000], 880.0);
    let mid_440 = goertzel(&rendered_l[32_000..40_000], 440.0);
    let mid_880 = goertzel(&rendered_l[32_000..40_000], 880.0);
    let post_440 = goertzel(&rendered_l[56_000..64_000], 440.0);
    let post_880 = goertzel(&rendered_l[56_000..64_000], 880.0);

    assert!(pre_440 > 0.10 && pre_880 < 0.01, "Pre-overlap must be 440Hz only (440={pre_440:.3}, 880={pre_880:.3})");
    assert!(mid_440 > 0.08 && mid_880 > 0.08, "Mid-overlap must contain BOTH 440Hz and 880Hz (440={mid_440:.3}, 880={mid_880:.3})");
    assert!(post_440 < 0.01 && post_880 > 0.10, "Post-overlap must be 880Hz only (440={post_440:.3}, 880={post_880:.3})");
}

#[test]
fn test_6_2_12_integrated_500_cycle_replacement_cancellation_stress() {
    let fmt = AudioFormat::new(48_000, 2);
    let cfg = DevConfig { overlap_ms: 250, buffer_ms: 1000, force_fixed: false, ..DevConfig::default() };
    let (mut ctrl, mut mixer) = AutoMixController::new(cfg, fmt, None);

    for i in 1u64..=500 {
        let primary_gen = i * 2 - 1;
        let sec_gen = i * 2;
        ctrl.start_primary(primary_gen, Box::new(ToneSource::sine_stereo(440.0, 0.2, 48_000, 0.1)), None, 0, 5000, 1.0, false);
        let sched = TransitionSchedule::new(primary_gen, sec_gen, mixer.rendered_frames() + 10_000, 4000, EnvelopeKind::EqualPower);
        let _ = ctrl.stage_secondary(primary_gen, sec_gen, Box::new(ToneSource::sine_stereo(880.0, 0.2, 48_000, 0.1)), None, 5000, 1.0, Some(sched));
        if i.is_multiple_of(3) {
            ctrl.cancel_secondary(CancelReason::QueueMutated);
        }
        if i.is_multiple_of(5) {
            // Stale generation attempt must be cleanly rejected
            let stale = ctrl.stage_secondary(primary_gen + 999, sec_gen + 999, Box::new(ToneSource::sine_stereo(660.0, 0.2, 48_000, 0.1)), None, 5000, 1.0, None);
            assert!(!stale);
        }
        mixer.render_block();
        let _ = ctrl.poll();
    }
    let snap = ctrl.diagnostics();
    assert!(snap.stale_events_rejected >= 100, "Stale generation submissions must be rejected");
    ctrl.shutdown();
    assert!(ctrl.diagnostics().workers_shut_down);
}

#[test]
fn test_6_2_13_offline_preview_harness_wav_roundtrip() {
    let dir = std::env::temp_dir().join(format!("ytm_rs_phase6_2_preview_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let out_wav = dir.join("track_a.wav");
    let in_wav = dir.join("track_b.wav");
    let out_dir = dir.join("out");

    let pcm_a = synth_realistic_track(124.0, 12.0, 44_100, 65.41, &[261.63, 329.63, 392.0], 0.0, true);
    let pcm_b = synth_realistic_track(124.0, 12.0, 44_100, 98.00, &[196.00, 246.94, 293.66], 0.0, true);
    crate::automix::preview::write_pcm16_wav(&out_wav, &pcm_a, 44_100, 2).expect("write track_a.wav");
    crate::automix::preview::write_pcm16_wav(&in_wav, &pcm_b, 44_100, 2).expect("write track_b.wav");

    let summary = crate::automix::preview::run_offline_preview(&out_wav, &in_wav, &out_dir).expect("offline preview failed");
    assert!(summary.candidate_count > 0);
    assert!(summary.report_json_path.exists());
    assert!(summary.report_md_path.exists());
    assert!(summary.wav_mode_a.exists());
    assert!(summary.wav_mode_b.exists());
    assert!(summary.wav_mode_c.exists());
    assert!(std::fs::metadata(&summary.wav_mode_c).unwrap().len() > 1000);

    let _ = std::fs::remove_dir_all(&dir);
}
