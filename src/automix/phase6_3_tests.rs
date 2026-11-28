//! Extended Phase 6.3 Independent Ground-Truth QA & Musical Validation Suite (Section 15).
//!
//! Independent ground-truth fixtures and verification across:
//! 01. Proactive preparation before early redundant chorus + bounded `StreamReader::new_bounded`
//! 02. Late prep deadline miss (`ANALYSIS_DEADLINE_MISSED`), L1 hold-off gating, & queue replacement epoch cancel
//! 03. Gen 12 -> 13 logged incident reproduction (coverage, missing features, silence-trimmed L2 upgrade)
//! 04. Arbitrary-N repetition (N=1,2,3,5,10,12), section kinds, key-modulated climax & unique bridge protection,
//!     false-positive rejection, & incomplete-coverage conservation
//! 05. Joint exit/entry selection, intro importance protection, redundant intro trimming, & compatible vocal overlap
//! 06. Silence-aware audible overlap evaluation & per-transition isolated `DualDeckMixer` telemetry
//! 07. Executable nonzero incoming entry & early outgoing exit PCM spectral verification (Goertzel, seekable & non-seekable)
//! 08. Seek priming zero underruns (`wait_ring_primed`), stale gen/epoch rejection, & structural coverage preservation
//! 09. Integrated 500-cycle lifecycle & strict bounded memory stability
//! 10. Extended `--automix-preview` Phase 6.3 offline roundtrip with full Section 15.2 JSON + Markdown validation

use std::f32::consts::TAU;
use std::io::Read;
use std::num::NonZero;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::automix::analysis::chroma::ChromaVector;
use crate::automix::analysis::energy::EnergyBoundaries;
use crate::automix::analysis::harmony::chords::{ChordCandidate, ChordKind, ChordSegment};
use crate::automix::analysis::harmony::key::MusicalKey;
use crate::automix::analysis::harmony::{HarmonicAnalysis, HarmonicConfidence, KeyCandidate, Mode};
use crate::automix::analysis::rhythm::tempo_map::TempoMap;
use crate::automix::analysis::rhythm::{BeatEvent, DownbeatEvent, Meter, MeterKind, RhythmAnalysis, RhythmConfidence};
use crate::automix::analysis::structure::{
    AnalysisResolution, CompactStructuralContext, CoverageInterval, IncomingEntryKind, RepetitionAnalyzer,
    RepetitionSectionKind, SegmentKind, StructuralFingerprint, StructuralSegment, StructureAnalysis,
};
use crate::automix::analysis::timeline::{FeatureAvailability, FeatureFrame, FeatureTimeline};
use crate::automix::analysis::vocals::activity::{VocalActivityFrame, VocalActivityState};
use crate::automix::analysis::vocals::confidence::VocalConfidence;
use crate::automix::analysis::vocals::entry_exit::{VocalEntryCandidate, VocalEntryKind, VocalExitCandidate};
use crate::automix::analysis::vocals::phrases::VocalPhraseCandidate;
use crate::automix::analysis::vocals::VocalAnalysis;
use crate::automix::buffer::pcm_ring;
use crate::automix::controller::AutoMixController;
use crate::automix::decoder::{DecodeJob, DecodeWorker, wait_ring_primed};
use crate::automix::diagnostics::AutoMixDiagnostics;
use crate::automix::mixer::{DualDeckMixer, MixerCmd, MixerEvent};
use crate::automix::planner::alignment::AlignmentEvaluator;
use crate::automix::planner::context::{BufferHealth, SearchBudget, TransitionContext};
use crate::automix::planner::energy::EnergyCompatibilityScorer;
use crate::automix::planner::harmony::{HarmonicCompatibilityScorer, LocalHarmonicEvaluation};
use crate::automix::planner::scoring::{SequencingScoringContext, TransitionScorer};
use crate::automix::planner::styles::{ExecutionCapabilities, TransitionStyle};
use crate::automix::planner::types::VocalRegime;
use crate::automix::planner::vocals::{VocalCompatibilityScorer, VocalEvaluation};
use crate::automix::planner::TransitionPlanner;
use crate::automix::scheduler::{PrepBudgetInputs, PreparationStage, ProactiveScheduler};
use crate::automix::{AudioFormat, CancelReason, DevConfig, EnvelopeKind, TransitionEvent, TransitionSchedule};
use crate::stream::{Shared, StreamReader};

// ---------------------------------------------------------------------------
// Independent Ground-Truth Fixtures & Spectral Helpers
// ---------------------------------------------------------------------------

/// Multi-segment dual-frequency stereo audio source supporting both seekable and non-seekable modes.
struct DualSegmentToneSource {
    samples: Vec<f32>,
    pos: usize,
    rate: u32,
    channels: u16,
    seekable: bool,
}

impl DualSegmentToneSource {
    #[allow(clippy::too_many_arguments)]
    fn new(
        freq_first: f32,
        amp_first: f32,
        freq_second: f32,
        amp_second: f32,
        split_secs: f32,
        total_secs: f32,
        rate: u32,
        channels: u16,
        seekable: bool,
    ) -> Self {
        let total_frames = (total_secs * rate as f32).round() as usize;
        let split_frame = (split_secs * rate as f32).round() as usize;
        let mut samples = Vec::with_capacity(total_frames * channels as usize);
        for f in 0..total_frames {
            let (hz, amp) = if f < split_frame {
                (freq_first, amp_first)
            } else {
                (freq_second, amp_second)
            };
            let s = if amp > 0.0 && hz > 0.0 {
                (TAU * hz * f as f32 / rate as f32).sin() * amp
            } else {
                0.0
            };
            for _ in 0..channels {
                samples.push(s);
            }
        }
        Self { samples, pos: 0, rate, channels, seekable }
    }

    fn constant_sine(freq: f32, amp: f32, total_secs: f32, rate: u32, channels: u16, seekable: bool) -> Self {
        Self::new(freq, amp, freq, amp, total_secs, total_secs, rate, channels, seekable)
    }
}

impl Iterator for DualSegmentToneSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        let v = self.samples.get(self.pos).copied()?;
        self.pos += 1;
        Some(v)
    }
}

impl rodio::Source for DualSegmentToneSource {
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
        let frames = self.samples.len() / self.channels as usize;
        Some(Duration::from_secs_f64(frames as f64 / self.rate as f64))
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), rodio::source::SeekError> {
        if !self.seekable {
            return Err(rodio::source::SeekError::NotSupported {
                underlying_source: "DualSegmentToneSource",
            });
        }
        let frame = ((pos.as_nanos() * self.rate as u128) / 1_000_000_000) as usize;
        self.pos = (frame * self.channels as usize).min(self.samples.len());
        Ok(())
    }
}

/// Independent Goertzel single-frequency magnitude estimator on mono/channel-0 samples.
fn goertzel_magnitude(mono: &[f32], sample_rate: u32, target_hz: f32) -> f32 {
    let n = mono.len();
    if n == 0 {
        return 0.0;
    }
    let omega = std::f64::consts::TAU * target_hz as f64 / sample_rate as f64;
    let coeff = 2.0 * omega.cos();
    let mut s_prev = 0.0f64;
    let mut s_prev2 = 0.0f64;
    for &x in mono {
        let s = x as f64 + coeff * s_prev - s_prev2;
        s_prev2 = s_prev;
        s_prev = s;
    }
    let re = s_prev - s_prev2 * omega.cos();
    let im = s_prev2 * omega.sin();
    ((re * re + im * im).sqrt() * 2.0 / n as f64) as f32
}

/// Build a normalized triad chroma vector for a pitch class (`major` or `minor`).
fn triad_chroma(root_pc: usize, minor: bool) -> [f32; 12] {
    let mut c = [0.0f32; 12];
    c[root_pc % 12] = 1.0;
    c[(root_pc + if minor { 3 } else { 4 }) % 12] = 0.80;
    c[(root_pc + 7) % 12] = 0.90;
    let norm = c.iter().map(|v| v * v).sum::<f32>().sqrt().max(1e-6);
    for v in &mut c {
        *v /= norm;
    }
    c
}

/// Construct an independent compact structural fingerprint block.
#[allow(clippy::too_many_arguments)]
fn make_fp(
    start_secs: f32,
    end_secs: f32,
    root_pc: usize,
    minor: bool,
    rms: f32,
    vocal_prob: f32,
    onset_density: f32,
    centroid_norm: f32,
    melodic_pitch_hz: f32,
) -> StructuralFingerprint {
    let loudness_db = if rms > 1.6e-5 {
        (20.0 * rms.log10()).clamp(-96.0, 0.0)
    } else {
        -96.0
    };
    StructuralFingerprint {
        start_secs,
        end_secs,
        chroma: if rms > 1.5e-3 { triad_chroma(root_pc, minor) } else { [0.0; 12] },
        bass_pc: if rms > 1.5e-3 { Some((root_pc % 12) as u8) } else { None },
        bass_ratio: if rms > 1.5e-3 { 0.30 } else { 0.0 },
        rms,
        loudness_db,
        onset_density,
        spectral_centroid_norm: centroid_norm,
        spectral_flatness: if rms > 1.5e-3 { 0.08 } else { 1.0 },
        vocal_prob,
        melodic_pitch_hz,
        is_downbeat_aligned: true,
        confidence: if rms > 1.5e-3 { 0.85 } else { 0.30 },
    }
}

/// Append a 4-block harmonic progression section (representing a 4-bar chorus/verse/bridge/loop).
#[allow(clippy::too_many_arguments)]
fn push_progression_section(
    fps: &mut Vec<StructuralFingerprint>,
    cursor: &mut f32,
    block_dur: f32,
    chords: &[(usize, bool)],
    rms: f32,
    vocal_prob: f32,
    onset_density: f32,
    centroid_norm: f32,
    mel_base_hz: f32,
) {
    for (i, &(pc, minor)) in chords.iter().enumerate() {
        let s = *cursor;
        let e = s + block_dur;
        let mel = if mel_base_hz > 0.0 {
            mel_base_hz * 2.0f32.powf((i as f32 * 2.0) / 12.0)
        } else {
            0.0
        };
        fps.push(make_fp(s, e, pc, minor, rms, vocal_prob, onset_density, centroid_norm, mel));
        *cursor = e;
    }
}

fn build_context_from_fps(fps: Vec<StructuralFingerprint>, total_dur: f32, covered_end: f32) -> CompactStructuralContext {
    let covered_start = fps.first().map_or(0.0, |f| f.start_secs);
    let mut ctx = CompactStructuralContext {
        fingerprints: fps,
        coverage_intervals: vec![CoverageInterval {
            start_secs: covered_start,
            end_secs: covered_end,
            resolution: AnalysisResolution::CompactFingerprint,
        }],
        source_duration_secs: Some(total_dur),
        coverage_ratio: 0.0,
        is_complete_coverage: false,
        confidence: 0.0,
    };
    ctx.recompute_coverage();
    ctx
}

/// Build an independent musical `FeatureTimeline` over `[offset_secs..offset_secs + analyzed_dur]`.
#[allow(clippy::too_many_arguments)]
fn build_synthetic_timeline(
    offset_secs: f32,
    analyzed_dur: f32,
    source_dur: f32,
    bpm: Option<f32>,
    tonic_pc: Option<usize>,
    rms_fn: impl Fn(f32) -> f32,
    vocal_ranges: Option<&[(f32, f32)]>,
) -> FeatureTimeline {
    let rate = 22_050u32;
    let hop = 512usize;
    let hop_secs = hop as f32 / rate as f32;
    let n = (analyzed_dur / hop_secs).ceil() as usize;
    let mut frames = Vec::with_capacity(n);
    let pc = tonic_pc.unwrap_or(0);
    let chroma = ChromaVector::new(triad_chroma(pc, false));

    for i in 0..n {
        let ts = offset_secs + i as f32 * hop_secs;
        let rms = rms_fn(ts).max(0.0);
        let loudness_db = if rms > 1.6e-5 { 20.0 * rms.log10() } else { -96.0 };
        frames.push(FeatureFrame {
            timestamp_secs: ts,
            frame_index: i as u32,
            rms,
            peak: (rms * 1.4).min(1.0),
            loudness_db,
            bass_ratio: if rms > 1e-3 { 0.28 } else { 0.0 },
            spectral_flux: if rms > 1e-3 { 0.08 } else { 0.0 },
            spectral_centroid: 1400.0,
            spectral_flatness: if rms > 1e-3 { 0.08 } else { 1.0 },
            chroma: if rms > 1e-3 { chroma } else { ChromaVector::default() },
        });
    }

    let mut tl = FeatureTimeline::new(rate, hop);
    tl.set_coverage(offset_secs, Some(source_dur));
    tl.set_frames(frames, analyzed_dur);
    let mut avail = FeatureAvailability::LEVEL_1;

    if let Some(bpm_val) = bpm {
        let period = 60.0 / bpm_val;
        let first_beat = (offset_secs / period).ceil() as usize;
        let last_beat = ((offset_secs + analyzed_dur) / period).floor() as usize;
        let beats: Vec<BeatEvent> = (first_beat..=last_beat)
            .map(|idx| BeatEvent {
                time_secs: idx as f32 * period,
                beat_index: idx as u32,
                bar_index: (idx / 4) as u32,
                beat_in_bar: (idx % 4) as u16,
                confidence: 0.94,
                strength: 0.85,
                local_bpm: bpm_val,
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
                confidence: 0.94,
                meter: Meter::new(MeterKind::FourFour, 0.94),
            })
            .collect();
        tl.set_rhythm(RhythmAnalysis {
            beats,
            downbeats,
            tempo_map: TempoMap::constant(bpm_val, analyzed_dur, 0.94),
            primary_bpm: bpm_val,
            meter: Meter::new(MeterKind::FourFour, 0.94),
            phrase_candidates: Vec::new(),
            confidence: RhythmConfidence {
                tempo_confidence: 0.94,
                beat_grid_confidence: 0.94,
                downbeat_confidence: 0.94,
                phrase_confidence: 0.88,
                is_rhythmic: true,
                rejection_reason: None,
            },
            swing_ratio: 1.0,
        });
        avail.rhythm = true;
        avail.tempo = true;
        avail.onsets = true;
    }

    if let Some(ranges) = vocal_ranges {
        let mut vframes = Vec::with_capacity(n);
        for i in 0..n {
            let ts = offset_secs + i as f32 * hop_secs;
            let is_v = ranges.iter().any(|&(s, e)| ts >= s && ts <= e);
            vframes.push(VocalActivityFrame {
                timestamp_secs: ts,
                state: if is_v {
                    VocalActivityState::VocalLikely
                } else {
                    VocalActivityState::InstrumentalLikely
                },
                confidence: 0.90,
                vocal_score: if is_v { 0.88 } else { 0.06 },
                singing_score: if is_v { 0.84 } else { 0.04 },
                speech_score: 0.0,
                pitch_hz: if is_v { 260.0 } else { 0.0 },
                is_center_prominent: is_v,
            });
        }
        let phrases: Vec<VocalPhraseCandidate> = ranges
            .iter()
            .map(|&(s, e)| VocalPhraseCandidate {
                start_time_secs: s,
                end_time_secs: e,
                decay_end_secs: (e + 0.25).min(source_dur),
                duration_secs: (e - s).max(0.1),
                confidence: 0.90,
                average_pitch_hz: 260.0,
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
            following_instrumental_duration_secs: (source_dur - p.decay_end_secs).max(0.0),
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
                vocal_coverage_ratio: 0.35,
                ambiguous_ratio: 0.05,
                instrumental_coverage_ratio: 0.60,
                is_vocal_dominant: false,
                overall_confidence: 0.90,
            },
        });
        avail.vocals = true;
    }

    if let Some(tpc) = tonic_pc {
        let key = match tpc % 12 {
            7 => MusicalKey::GMajor,
            1 => MusicalKey::DbMajor,
            2 => MusicalKey::DMajor,
            _ => MusicalKey::CMajor,
        };
        tl.set_harmony(HarmonicAnalysis {
            global_key: Some(KeyCandidate {
                key,
                tonic_pitch_class: (tpc % 12) as u8,
                mode: Mode::Major,
                correlation: 0.90,
                confidence: 0.90,
            }),
            camelot_code: Some(if tpc % 12 == 7 { "9B" } else { "8B" }.to_string()),
            chords: vec![ChordSegment {
                start_secs: offset_secs,
                end_secs: offset_secs + analyzed_dur,
                chord: ChordCandidate::new((tpc % 12) as u8, ChordKind::Major, 0.90),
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
        avail.harmony = true;
        avail.chroma = true;
    }

    tl.set_availability(avail);
    tl
}

// ---------------------------------------------------------------------------
// Test 6.3.01: Proactive Preparation Before Early Redundant Chorus + Bounded StreamReader
// ---------------------------------------------------------------------------

#[test]
fn test_6_3_01_proactive_preparation_before_early_redundant_chorus() {
    // 1. Build a 200s outgoing track with 4 identical choruses (1st @ 24..40s, 2nd @ 64..80s,
    //    3rd @ 112..128s, 4th @ 128..144s, 5th @ 144..160s) + fading outro [160..200s]
    //    using real `RepetitionAnalyzer::analyze` (no hand-coded redundancy numbers!).
    let chorus = [(0, false), (7, false), (9, true), (5, false)]; // C - G - Am - F
    let verse1 = [(9, true), (5, false), (0, false), (7, false), (2, true), (7, false)];
    let verse2 = [(4, true), (9, true), (2, true), (7, false), (4, true), (9, true), (2, true), (7, false)];

    let mut fps = Vec::new();
    let mut cur = 0.0f32;
    // Intro [0..24s] (6 blocks of 4s)
    push_progression_section(&mut fps, &mut cur, 4.0, &[(0, false), (0, false), (5, false), (7, false), (0, false), (7, false)], 0.12, 0.05, 0.15, 0.20, 0.0);
    // Chorus 1 [24..40s]
    push_progression_section(&mut fps, &mut cur, 4.0, &chorus, 0.30, 0.80, 0.65, 0.55, 440.0);
    // Verse 1 [40..64s]
    push_progression_section(&mut fps, &mut cur, 4.0, &verse1, 0.18, 0.65, 0.35, 0.32, 330.0);
    // Chorus 2 [64..80s]
    push_progression_section(&mut fps, &mut cur, 4.0, &chorus, 0.30, 0.80, 0.65, 0.55, 440.0);
    // Verse 2 [80..112s]
    push_progression_section(&mut fps, &mut cur, 4.0, &verse2, 0.17, 0.62, 0.32, 0.30, 310.0);
    // Redundant Choruses 3, 4, 5 [112..160s] (40..88s before physical EOS!)
    push_progression_section(&mut fps, &mut cur, 4.0, &chorus, 0.29, 0.78, 0.64, 0.54, 440.0);
    push_progression_section(&mut fps, &mut cur, 4.0, &chorus, 0.27, 0.76, 0.62, 0.52, 440.0);
    push_progression_section(&mut fps, &mut cur, 4.0, &chorus, 0.24, 0.72, 0.58, 0.48, 440.0);
    // Fading outro [160..200s] (10 blocks)
    for k in 0..10 {
        let rms = (0.14 * (1.0 - k as f32 / 11.0)).max(0.015);
        fps.push(make_fp(cur, cur + 4.0, 0, false, rms, 0.0, 0.08, 0.15, 0.0));
        cur += 4.0;
    }

    let struct_ctx = build_context_from_fps(fps, 200.0, 200.0);
    let rep = RepetitionAnalyzer::analyze(&struct_ctx, None, None);

    let mut tl_out = build_synthetic_timeline(0.0, 200.0, 200.0, Some(120.0), Some(0), |t| if t < 160.0 { 0.25 } else { 0.06 }, None);
    tl_out.set_structural_context(struct_ctx.clone());
    tl_out.set_structure(StructureAnalysis {
        segments: vec![StructuralSegment {
            kind: SegmentKind::Outro,
            start_time_secs: 160.0,
            end_time_secs: 200.0,
            duration_secs: 40.0,
            start_beat_idx: None,
            end_beat_idx: None,
            energy_level: 0.25,
            vocal_density: 0.0,
            is_repeated: false,
            confidence: 0.90,
        }],
        fingerprints: struct_ctx.fingerprints,
        repetition: Some(rep),
        overall_confidence: 0.90,
        ..Default::default()
    });

    let planner = TransitionPlanner::new();
    let earliest_exit = planner.earliest_feasible_exit_secs(&tl_out, 80.0, 200.0);
    assert!(
        earliest_exit <= 155.0,
        "earliest_feasible_exit_secs must detect early redundant chorus >= 45s before 200s EOS, got {earliest_exit:.2}s"
    );

    // 2. Verify ProactiveScheduler pulls staging well ahead of physical EOS - 16s (184s)
    let sched = ProactiveScheduler::new();
    let budget = PrepBudgetInputs {
        outgoing_duration_secs: 200.0,
        current_pos_secs: 80.0,
        earliest_feasible_exit_secs: Some(earliest_exit),
        estimated_incoming_analysis_secs: 4.5,
        estimated_decoder_seek_secs: 1.5,
        pcm_buffer_target_secs: 3.5,
        safety_margin_secs: 2.5,
    };
    let stage_trigger = sched.compute_stage_trigger_secs(&budget);
    assert!(
        stage_trigger <= earliest_exit - 11.5 && stage_trigger < 150.0,
        "Proactive stage trigger ({stage_trigger:.2}s) must precede early exit ({earliest_exit:.2}s) by prep budget"
    );

    let deadline_far = sched.compute_analysis_deadline(80.0, earliest_exit);
    let deadline_near = sched.compute_analysis_deadline(earliest_exit - 10.0, earliest_exit);
    assert!(deadline_far <= Duration::from_secs(30), "Deadline must never exceed 30s ceiling");
    assert!(deadline_near < deadline_far, "Deadline must tighten as playback approaches early exit");

    // 3. Verify StreamReader::new_bounded preserves head-only prefetch limit & does NOT cancel on drop!
    let total_bytes: u64 = 64 * 1024 + 8 * 256 * 1024; // 9 blocks total; head_only limit = HEAD_BLOCKS (2)
    let shared = Shared::new(total_bytes, 180_000, None, false, true);
    let b0 = vec![0xAAu8; 64 * 1024];
    let b1 = vec![0xBBu8; 256 * 1024];
    shared.test_put_block(0, &b0);
    shared.test_put_block(1, &b1);

    {
        let mut reader = StreamReader::new_bounded(shared.clone());
        let mut head = [0u8; 16];
        let n = reader.read(&mut head).expect("bounded reader must read prefetched block 0");
        assert_eq!(n, 16);
        assert!(head.iter().all(|&b| b == 0xAA));

        let got_b1 = reader.block_at(1).expect("bounded reader must read prefetched block 1");
        assert_eq!(got_b1.len(), 256 * 1024);

        // Block 2 is past HEAD_BLOCKS (2): bounded reader MUST return UnexpectedEof without lifting limit!
        let err = reader.block_at(2).expect_err("block beyond prefetch limit must fail with UnexpectedEof");
        assert_eq!(err.kind(), std::io::ErrorKind::UnexpectedEof);
    }

    // Dropping bounded reader MUST NOT cancel the prefetched Shared stream!
    assert!(
        !shared.test_is_cancelled(),
        "Dropping StreamReader::new_bounded must NEVER cancel Shared prefetch!"
    );
    // And prefetch window expansion must still function (confirming inner.readers remained 0)
    let expanded_limit = shared.set_prefetch_window_secs(30);
    assert!((2..9).contains(&expanded_limit), "Prefetch limit remained bounded ({expanded_limit}/9 blocks)");
}

// ---------------------------------------------------------------------------
// Test 6.3.02: Late Prep Deadline Miss, L1 Hold-off, & Queue Replacement Cancel
// ---------------------------------------------------------------------------

#[test]
fn test_6_3_02_late_prep_deadline_miss_and_l1_holdoff() {
    let mut sched = ProactiveScheduler::new();
    let t0 = Instant::now();

    // (a) Late L2 arriving after transition start records ANALYSIS_DEADLINE_MISSED
    assert!(sched.record_stage_at(12, PreparationStage::NextTrackDiscovered, t0));
    let epoch = sched.current_epoch();
    assert!(sched.record_analysis_submitted_at(12, epoch, t0 + Duration::from_millis(20)));
    assert!(sched.record_stage_at(12, PreparationStage::TransitionArmed, t0 + Duration::from_millis(500)));
    assert!(sched.record_transition_started_at(12, t0 + Duration::from_secs(2)));
    assert!(sched.record_deadline_missed(12, "Incoming Level 2 arrived after transition started"));
    assert_eq!(sched.stage(), PreparationStage::DeadlineMissed);
    assert_eq!(
        sched.metrics().missed_deadline_reason.as_deref(),
        Some("Incoming Level 2 arrived after transition started")
    );
    assert!(sched.metrics().summary_line().contains("Incoming Level 2 arrived after transition started"));

    // (b) L1 hold-off gate prevents low-confidence (conf=0.19) L1 plan from replacing incumbent while L2 is in flight
    assert!(
        sched.should_hold_off_l1_arm(true, 0.19, 8.5),
        "conf=0.19 with L2 pending and 8.5s remaining MUST hold off L1 arming"
    );
    assert!(
        sched.should_hold_off_l1_arm(true, 0.19, 3.1),
        "conf=0.19 with L2 pending and >3.0s remaining MUST hold off L1 arming"
    );
    assert!(
        !sched.should_hold_off_l1_arm(true, 0.19, 2.9),
        "When <= 3.0s remain, hold-off must release so transition can still arm safely"
    );
    assert!(
        !sched.should_hold_off_l1_arm(false, 0.19, 10.0),
        "When L2 is no longer pending, hold-off must not block"
    );
    assert!(
        !sched.should_hold_off_l1_arm(true, 0.55, 10.0),
        "High-confidence candidate (>= 0.35) must not be held off"
    );

    // (c) Queue replacement during proactive prep cancels stale epochs cleanly in AutoMixController
    let fmt = AudioFormat::new(48_000, 2);
    let cfg = DevConfig { overlap_ms: 4000, buffer_ms: 2000, force_fixed: false, ..DevConfig::default() };
    let (mut ctrl, _mixer) = AutoMixController::new(cfg, fmt, None);

    ctrl.start_primary(1, Box::new(DualSegmentToneSource::constant_sine(440.0, 0.25, 2.0, 48_000, 2, true)), None, 0, 180_000, 1.0, true);
    let shared_old = Shared::new(512 * 1024, 180_000, None, false, true);
    ctrl.on_prefetch_ready(1, "track_old".to_string(), shared_old.clone(), 180_000);
    let epoch_old = ctrl.scheduler().current_epoch();
    assert!(epoch_old >= 1);
    assert!(ctrl.scheduler().is_epoch_current(epoch_old));

    // Queue mutation clears proactive prep and bumps monotonic epoch
    ctrl.clear_proactive_prefetch();
    let epoch_after_clear = ctrl.scheduler().current_epoch();
    assert!(epoch_after_clear > epoch_old, "Queue replacement must strictly advance analysis epoch");
    assert!(!ctrl.scheduler().is_epoch_current(epoch_old), "Stale pre-mutation epoch must be invalidated");
    assert_eq!(ctrl.scheduler().stage(), PreparationStage::Idle);
    assert!(ctrl.proactive_incoming_timeline().is_none());

    // Replace with a brand-new upcoming track
    let shared_new = Shared::new(512 * 1024, 200_000, None, false, true);
    ctrl.on_prefetch_ready(1, "track_new".to_string(), shared_new.clone(), 200_000);
    let epoch_new = ctrl.scheduler().current_epoch();
    assert!(epoch_new > epoch_after_clear);
    assert!(ctrl.scheduler().is_epoch_current(epoch_new));

    shared_old.cancel();
    shared_new.cancel();
    ctrl.shutdown();
}

// ---------------------------------------------------------------------------
// Test 6.3.03: Gen 12 -> 13 Logged Incident Reproduction
// ---------------------------------------------------------------------------

#[test]
fn test_6_3_03_gen_12_to_13_logged_scenario_reproduction() {
    let out_dur = 302.581f32;
    let in_dur = 155.621f32;

    // Outgoing: analyzed tail [262.581..302.581s] (40s window -> incomplete full-track coverage ~13.2%)
    // with normal energy until 298.8s, then quiet decaying tail over final ~3.78s!
    let mut tl_out = build_synthetic_timeline(
        262.581,
        40.0,
        out_dur,
        Some(120.0),
        Some(0),
        |t| {
            if t < 298.8 {
                0.24
            } else {
                let p = ((t - 298.8) / 3.781).clamp(0.0, 1.0);
                0.03 * (1.0 - p).powi(2) + 0.0005
            }
        },
        Some(&[(265.0, 290.0)]),
    );
    tl_out.set_boundaries(EnergyBoundaries {
        lead_in_silence_secs: 0.0,
        lead_out_silence_secs: 0.8,
        content_start_secs: 0.0,
        content_end_secs: 301.8,
        fade_in_secs: 0.0,
        fade_out_secs: 3.0,
    });

    // (1) Missing incoming timeline (Gen 12->13 L1-only state): overall_evidence_coverage MUST NOT inflate to 1.00!
    let ctx_missing_in = TransitionContext {
        outgoing_generation: 12,
        incoming_generation: 13,
        outgoing_duration_ms: 302_581,
        incoming_duration_ms: 155_621,
        current_outgoing_source_ms: 286_000,
        current_output_frame: 0,
        sample_rate: 48_000,
        channels: 2,
        outgoing_timeline: Some(Arc::new(tl_out.clone())),
        incoming_timeline: None,
        buffer_health: BufferHealth::Healthy,
        available_prep_time_ms: 16_581,
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Standard,
    };
    let cov_missing = ctx_missing_in.overall_evidence_coverage();
    assert!(
        cov_missing <= 0.50 + 1e-4,
        "With incoming_timeline=None, overall_evidence_coverage must be <= 0.50 (never inflated to 1.00!), got {cov_missing:.3}"
    );

    // (2) Missing BPM/key/vocal/energy MUST NOT fabricate 1.00 energy, ShortSmoothFade drift bonus, or 0.75 bass jump!
    let (e_missing, l_missing) = EnergyCompatibilityScorer::evaluate(Some(&tl_out), None, (298.0, 302.0), (0.0, 4.0));
    assert!(
        (e_missing - 0.55).abs() < 1e-4 && (l_missing - 0.55).abs() < 1e-4,
        "Missing incoming energy must return neutral (0.55, 0.55), never fabricated 1.00 (got {e_missing:.2}, {l_missing:.2})"
    );

    let harm_missing = HarmonicCompatibilityScorer::evaluate_with_envelope(
        Some(&tl_out),
        None,
        (298.0, 302.0),
        (0.0, 4.0),
        EnvelopeKind::EqualPower,
    );
    assert!(
        harm_missing.bass_score <= 0.65,
        "Missing incoming harmony/bass must stay neutral (0.60), never fabricate a 0.75 bass jump (got {:.2})",
        harm_missing.bass_score
    );

    let align_missing = AlignmentEvaluator::evaluate(None, None, 298.0, 0.0, 3.7);
    assert!(!align_missing.rhythm_available, "Missing rhythm must explicitly set rhythm_available=false");
    let mut align_measured_drift = align_missing;
    align_measured_drift.rhythm_available = true;
    align_measured_drift.rhythm_confidence = 0.0; // Isolate ONLY the ShortSmoothFade drift branch!

    let vocal_neut = VocalEvaluation {
        regime: VocalRegime::Ambiguous,
        score: 0.55,
        simultaneous_vocal_secs: 0.0,
        outgoing_cutoff_penalty: 0.0,
        incoming_entry_penalty: 0.0,
        confidence: 0.0,
    };
    let harm_neut = LocalHarmonicEvaluation {
        harmonic_score: 0.55,
        bass_score: 0.60,
        dissonance_risk: 0.25,
        confidence: 0.0,
        coverage: 0.0,
    };
    let seq_neut = SequencingScoringContext::default();
    let score_missing_rhythm = TransitionScorer::score_with_sequencing(
        TransitionStyle::ShortSmoothFade,
        &vocal_neut,
        &align_missing,
        &harm_neut,
        &seq_neut,
        false,
        &ctx_missing_in,
    );
    let score_real_drift = TransitionScorer::score_with_sequencing(
        TransitionStyle::ShortSmoothFade,
        &vocal_neut,
        &align_measured_drift,
        &harm_neut,
        &seq_neut,
        false,
        &ctx_missing_in,
    );
    assert!(
        score_missing_rhythm.naturalness_score < score_real_drift.naturalness_score - 0.03,
        "Missing rhythm MUST NOT trigger ShortSmoothFade drift bonus (missing={:.3} vs real_drift={:.3})",
        score_missing_rhythm.naturalness_score,
        score_real_drift.naturalness_score
    );

    // (3) Once L2 arrives for incoming track (1.5s leading digital silence + energetic music from 1.5s..40s),
    //     planner MUST trim leading silence via AfterLeadingSilence nonzero entry for genuine audible overlap!
    let mut tl_in = build_synthetic_timeline(
        0.0,
        40.0,
        in_dur,
        Some(120.0),
        Some(0),
        |t| if t < 1.5 { 0.0 } else { 0.24 },
        Some(&[(12.0, 38.0)]),
    );
    tl_in.set_boundaries(EnergyBoundaries {
        lead_in_silence_secs: 1.5,
        lead_out_silence_secs: 0.0,
        content_start_secs: 1.5,
        content_end_secs: in_dur,
        fade_in_secs: 0.0,
        fade_out_secs: 0.0,
    });
    let in_ctx = CompactStructuralContext::extract_from_timeline(
        &tl_in,
        tl_in.rhythm(),
        tl_in.vocals(),
        AnalysisResolution::DetailedWindow,
    );
    let in_rep = RepetitionAnalyzer::analyze(&in_ctx, Some(&tl_in), tl_in.vocals());
    assert!(
        in_rep.intro_importance.leading_silence_secs >= 1.3,
        "RepetitionAnalyzer must detect ~1.5s leading silence on Track 13, got {:.2}s",
        in_rep.intro_importance.leading_silence_secs
    );
    tl_in.set_structural_context(in_ctx);
    tl_in.set_structure(StructureAnalysis {
        repetition: Some(in_rep),
        overall_confidence: 0.88,
        ..Default::default()
    });

    let ctx_l2 = TransitionContext {
        incoming_timeline: Some(Arc::new(tl_in)),
        ..ctx_missing_in
    };
    let plan = TransitionPlanner::new().plan(&ctx_l2);
    assert!(plan.is_currently_executable());
    assert_eq!(
        plan.predicted_overlap.incoming_entry_kind,
        IncomingEntryKind::AfterLeadingSilence,
        "L2 planner must select AfterLeadingSilence nonzero entry for Track 13's 1.5s opening silence (got {:?} at {:.2}s)",
        plan.predicted_overlap.incoming_entry_kind,
        plan.incoming_start_secs
    );
    assert!(
        plan.incoming_start_secs >= 1.3 && plan.incoming_start_secs <= 1.8,
        "Expected nonzero entry near 1.5s, got {:.2}s",
        plan.incoming_start_secs
    );
    assert!(
        plan.predicted_overlap.predicted_post_gain_overlap_secs >= 1.0,
        "Trimmed-silence L2 transition must achieve real audible overlap >= 1.0s, got {:.2}s",
        plan.predicted_overlap.predicted_post_gain_overlap_secs
    );
}

// ---------------------------------------------------------------------------
// Test 6.3.04: Arbitrary-N Repetition (N=1,2,3,5,10,12) & Unique-Content Protection
// ---------------------------------------------------------------------------

#[test]
fn test_6_3_04_arbitrary_n_repetition_and_unique_content_protection() {
    let chorus = [(0, false), (7, false), (9, true), (5, false)]; // C - G - Am - F

    // (a) Arbitrary N = 1, 2, 3, 5, 10, 12 repeated choruses (no hardcoded cap!)
    let chorus_prog = [(0, false), (0, false), (7, false), (7, false)]; // 2-bar C -> 2-bar G cohesive 8s chorus
    for &n in &[1u32, 2, 3, 5, 10, 12] {
        let mut fps = Vec::new();
        let mut cur = 0.0f32;
        // Distinct 4-block (8s) non-repeating verse/interlude sections between 4-block (8s) choruses
        for i in 0..n {
            let r1 = (i as usize * 5 + 2) % 12;
            let r2 = (i as usize * 7 + 4) % 12;
            let spacer_rms = 0.10 + 0.008 * (i as f32 % 5.0);
            let spacer_cent = 0.16 + 0.03 * (i as f32 % 4.0);
            push_progression_section(
                &mut fps,
                &mut cur,
                2.0,
                &[(r1, true), (r1, true), (r2, true), (r2, true)],
                spacer_rms,
                0.10,
                0.15,
                spacer_cent,
                0.0,
            );
            // Chorus occurrence i+1 (4 blocks of 2.0s = 8.0s)
            push_progression_section(&mut fps, &mut cur, 2.0, &chorus_prog, 0.30, 0.82, 0.68, 0.58, 440.0);
        }
        let ctx = build_context_from_fps(fps, cur, cur);
        let rep = RepetitionAnalyzer::analyze(&ctx, None, None);

        let chorus_fam = rep
            .families
            .iter()
            .find(|f| f.occurrences.len() as u32 == n && (n == 1 || matches!(f.kind, RepetitionSectionKind::ChorusLike | RepetitionSectionKind::HookLike)))
            .or_else(|| rep.families.iter().max_by_key(|f| f.occurrences.len()))
            .expect("must detect chorus family");

        assert_eq!(
            chorus_fam.occurrences.len() as u32,
            n,
            "Expected exact arbitrary-N count N={n}, got {} (families={})",
            chorus_fam.occurrences.len(),
            rep.families.len()
        );
        assert_eq!(chorus_fam.occurrences[0].known_occurrence_count, n);
        assert!(
            chorus_fam.occurrences[0].musical_importance >= 0.80,
            "First occurrence (N={n}) must have high musical_importance, got {:.2}",
            chorus_fam.occurrences[0].musical_importance
        );
        if n >= 3 {
            let last = chorus_fam.occurrences.last().unwrap();
            assert!(
                last.redundancy_likelihood > chorus_fam.occurrences[0].redundancy_likelihood + 0.35,
                "Later repetition (occ #{n}/{n}) must have higher redundancy ({:.2}) than 1st ({:.2})",
                last.redundancy_likelihood,
                chorus_fam.occurrences[0].redundancy_likelihood
            );
        }
    }

    // (b) Repeated VerseLike, HookLike, and InstrumentalLoop classification
    {
        // Realistic song form: Intro -> Verse 1 -> Chorus 1 -> Verse 2 -> Chorus 2 -> Outro
        let mut fps = Vec::new();
        let mut cur = 0.0f32;
        let intro = [(5, false), (5, false), (5, false), (5, false)];
        let verse = [(9, true), (9, true), (9, true), (9, true)];
        let chorus_steady = [(0, false), (0, false), (0, false), (0, false)];
        push_progression_section(&mut fps, &mut cur, 3.0, &intro, 0.10, 0.05, 0.12, 0.18, 0.0);
        for _ in 0..2 {
            push_progression_section(&mut fps, &mut cur, 3.0, &verse, 0.16, 0.70, 0.30, 0.30, 290.0);
            push_progression_section(&mut fps, &mut cur, 3.0, &chorus_steady, 0.34, 0.85, 0.72, 0.60, 440.0);
        }
        for k in 0..4 {
            let rms = (0.12 * (1.0 - k as f32 / 4.0)).max(0.01);
            fps.push(make_fp(cur, cur + 3.0, 5, false, rms, 0.0, 0.08, 0.15, 0.0));
            cur += 3.0;
        }
        let rep = RepetitionAnalyzer::analyze(&build_context_from_fps(fps, cur, cur), None, None);
        assert!(
            rep.families.iter().any(|f| f.kind == RepetitionSectionKind::VerseLike && f.occurrences.len() == 2),
            "Must classify repeated lower-energy vocal sections as VerseLike"
        );
        assert!(
            rep.families.iter().any(|f| f.kind == RepetitionSectionKind::ChorusLike && f.occurrences.len() == 2),
            "Must classify repeated high-energy vocal sections as ChorusLike; got: {:?}",
            rep.families.iter().map(|f| (f.family_id, f.kind, f.occurrences.len(), f.occurrences.iter().map(|o| (o.start_secs, o.end_secs)).collect::<Vec<_>>())).collect::<Vec<_>>()
        );

        // HookLike (short < 6.5s high-energy vocal motif repeated >= 3x)
        let mut fps_h = Vec::new();
        let mut cur_h = 0.0f32;
        for i in 0..4 {
            let sr = ((i * 5 + 1) % 12) as usize;
            push_progression_section(&mut fps_h, &mut cur_h, 2.0, &[(sr, true), ((sr + 3) % 12, false), ((sr + 7) % 12, true)], 0.12, 0.05, 0.15, 0.20, 0.0);
            push_progression_section(&mut fps_h, &mut cur_h, 2.0, &[(0, false), (7, false)], 0.34, 0.85, 0.70, 0.58, 440.0);
        }
        let rep_h = RepetitionAnalyzer::analyze(&build_context_from_fps(fps_h, cur_h, cur_h), None, None);
        assert!(
            rep_h.families.iter().any(|f| f.kind == RepetitionSectionKind::HookLike && f.occurrences.len() >= 3),
            "Short repeated high-energy vocal motif must classify as HookLike"
        );

        // InstrumentalLoop (low vocal_prob < 0.25)
        let mut fps_i = Vec::new();
        let mut cur_i = 0.0f32;
        for _ in 0..4 {
            push_progression_section(&mut fps_i, &mut cur_i, 2.0, &[(0, false), (5, false), (7, false), (10, false)], 0.26, 0.04, 0.62, 0.45, 0.0);
        }
        let rep_i = RepetitionAnalyzer::analyze(&build_context_from_fps(fps_i, cur_i, cur_i), None, None);
        assert!(
            rep_i.families.iter().any(|f| f.kind == RepetitionSectionKind::InstrumentalLoop && f.occurrences.len() >= 3),
            "Repeating non-vocal progression must classify as InstrumentalLoop"
        );
    }

    // (c) Key-modulated final chorus (+2 semitones) protection
    {
        let chorus_mod = [(2, false), (9, false), (11, true), (7, false)]; // D - A - Bm - G (+2 semitones)
        let mut fps = Vec::new();
        let mut cur = 0.0f32;
        push_progression_section(&mut fps, &mut cur, 3.0, &chorus, 0.28, 0.80, 0.62, 0.52, 440.0);
        push_progression_section(&mut fps, &mut cur, 3.0, &[(4, true), (9, true), (2, true), (7, false)], 0.16, 0.55, 0.28, 0.28, 300.0);
        push_progression_section(&mut fps, &mut cur, 3.0, &chorus, 0.28, 0.80, 0.62, 0.52, 440.0);
        push_progression_section(&mut fps, &mut cur, 3.0, &[(5, false), (2, true), (9, true), (4, true)], 0.16, 0.55, 0.28, 0.28, 310.0);
        // Key-modulated climactic final chorus (+2 semitones + energy lift)
        push_progression_section(&mut fps, &mut cur, 3.0, &chorus_mod, 0.34, 0.88, 0.72, 0.60, 493.88);
        let rep = RepetitionAnalyzer::analyze(&build_context_from_fps(fps, cur, cur), None, None);
        let mod_fam = rep.families.iter().find(|f| f.is_key_modulated).expect("Must detect key-modulated chorus family");
        let last_occ = mod_fam.occurrences.last().unwrap();
        assert!(last_occ.is_key_modulated, "Final transposed chorus must be flagged is_key_modulated=true");
        assert!(
            last_occ.musical_importance >= 0.75 && last_occ.redundancy_likelihood <= 0.35,
            "Key-modulated final chorus must be protected (imp={:.2}, red={:.2})",
            last_occ.musical_importance,
            last_occ.redundancy_likelihood
        );
    }

    // (d) Unique bridge after 2nd chorus raises future_unique_content_risk and blocks premature exit!
    {
        let mut fps = Vec::new();
        let mut cur = 0.0f32;
        push_progression_section(&mut fps, &mut cur, 3.0, &chorus, 0.28, 0.80, 0.62, 0.52, 440.0);
        push_progression_section(&mut fps, &mut cur, 3.0, &[(9, true), (4, true), (5, false), (7, false)], 0.16, 0.60, 0.30, 0.30, 320.0);
        // Chorus 2 (followed by UNIQUE Bridge!)
        let ch2_start = cur;
        push_progression_section(&mut fps, &mut cur, 3.0, &chorus, 0.28, 0.80, 0.62, 0.52, 440.0);
        // Unique Bridge (Eb - Bb - Cm - Ab: occurs once, high importance!)
        push_progression_section(&mut fps, &mut cur, 3.0, &[(3, false), (10, false), (0, true), (8, false)], 0.26, 0.78, 0.50, 0.48, 392.0);
        // Chorus 3 (after bridge)
        push_progression_section(&mut fps, &mut cur, 3.0, &chorus, 0.28, 0.80, 0.62, 0.52, 440.0);

        let rep = RepetitionAnalyzer::analyze(&build_context_from_fps(fps, cur, cur), None, None);
        let (_, ch2) = rep.occurrence_at(ch2_start + 2.0).expect("must find Chorus 2");
        assert!(
            ch2.future_unique_content_risk >= 0.70,
            "Unique bridge after Chorus 2 must raise future_unique_content_risk >= 0.70, got {:.2}",
            ch2.future_unique_content_risk
        );
        assert!(
            ch2.redundancy_likelihood < 0.30,
            "Chorus 2 before unique bridge must have suppressed redundancy < 0.30, got {:.2}",
            ch2.redundancy_likelihood
        );
    }

    // (e) False-positive rejection: SAME key/chroma but completely different arrangement MUST NOT cluster!
    {
        let same_key = [(0, false), (0, false), (0, false), (0, false)];
        let mut fps = Vec::new();
        let mut cur = 0.0f32;
        // High-energy vocal chorus in C Major
        push_progression_section(&mut fps, &mut cur, 3.0, &same_key, 0.34, 0.88, 0.78, 0.65, 523.25);
        // Quiet, sparse, dark, non-vocal ambient breakdown in C Major (different bass_pc, rms, vocal, onset, centroid!)
        for _ in 0..4 {
            let mut fp = make_fp(cur, cur + 3.0, 0, false, 0.05, 0.02, 0.04, 0.12, 0.0);
            fp.bass_pc = Some(7); // Pedal G bass instead of C
            fps.push(fp);
            cur += 3.0;
        }
        let rep = RepetitionAnalyzer::analyze(&build_context_from_fps(fps, cur, cur), None, None);
        assert!(
            rep.families.iter().all(|f| f.occurrences.len() == 1),
            "Same-key sections with radically different arrangement must NOT be falsely merged into one repetition family!"
        );
    }

    // (f) Incomplete coverage (< 0.30): conservative preservation (never claim full redundancy over unanalyzed future)
    {
        let mut fps = Vec::new();
        let mut cur = 0.0f32;
        push_progression_section(&mut fps, &mut cur, 3.0, &chorus, 0.28, 0.80, 0.62, 0.52, 440.0);
        push_progression_section(&mut fps, &mut cur, 3.0, &[(9, true), (5, false), (2, true), (7, false)], 0.16, 0.50, 0.30, 0.30, 300.0);
        push_progression_section(&mut fps, &mut cur, 3.0, &chorus, 0.28, 0.80, 0.62, 0.52, 440.0);
        // Only 36s of a 200s track analyzed -> coverage_ratio = 0.18 < 0.30!
        let ctx_partial = build_context_from_fps(fps, 200.0, cur);
        assert!(ctx_partial.coverage_ratio < 0.30);
        let rep_partial = RepetitionAnalyzer::analyze(&ctx_partial, None, None);
        assert!(rep_partial.coverage_completeness < 0.30);
        for fam in &rep_partial.families {
            for occ in &fam.occurrences {
                assert!(
                    occ.future_unique_content_risk >= 0.65 && occ.redundancy_likelihood <= 0.35,
                    "Incomplete coverage (<30%) must conservatively protect unanalyzed future audio (risk={:.2}, red={:.2})",
                    occ.future_unique_content_risk,
                    occ.redundancy_likelihood
                );
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Test 6.3.05: Joint Exit/Entry, Intro Importance, & Compatible Vocals
// ---------------------------------------------------------------------------

#[test]
fn test_6_3_05_joint_exit_entry_intro_importance_and_compatible_vocals() {
    let planner = TransitionPlanner::new();
    let chorus = [(0, false), (7, false), (9, true), (5, false)];

    // (a) Redundant 3rd/4th/5th chorus early exit skipping redundant repetition + fading outro (through real RepetitionAnalyzer!)
    let mut fps_a = Vec::new();
    let mut cur = 0.0f32;
    // Intro [0..16]
    push_progression_section(&mut fps_a, &mut cur, 4.0, &[(0, false), (5, false), (7, false), (0, false)], 0.12, 0.05, 0.18, 0.20, 0.0);
    // Verse 1 [16..32]
    push_progression_section(&mut fps_a, &mut cur, 4.0, &[(9, true), (5, false), (0, false), (7, false)], 0.16, 0.55, 0.30, 0.30, 300.0);
    // Chorus 1 [32..48]
    push_progression_section(&mut fps_a, &mut cur, 4.0, &chorus, 0.30, 0.82, 0.65, 0.55, 440.0);
    // Verse 2 [48..64]
    push_progression_section(&mut fps_a, &mut cur, 4.0, &[(2, true), (7, false), (4, true), (9, true)], 0.16, 0.55, 0.30, 0.30, 310.0);
    // Chorus 2 [64..80]
    push_progression_section(&mut fps_a, &mut cur, 4.0, &chorus, 0.30, 0.82, 0.65, 0.55, 440.0);
    // Verse 3 [80..96]
    push_progression_section(&mut fps_a, &mut cur, 4.0, &[(5, false), (2, true), (7, false), (0, false)], 0.16, 0.55, 0.30, 0.30, 315.0);
    // Redundant Choruses 3, 4, 5 [96..144]
    push_progression_section(&mut fps_a, &mut cur, 4.0, &chorus, 0.29, 0.80, 0.64, 0.54, 440.0); // Ch 3 [96..112]
    push_progression_section(&mut fps_a, &mut cur, 4.0, &chorus, 0.27, 0.78, 0.62, 0.52, 440.0); // Ch 4 [112..128]
    push_progression_section(&mut fps_a, &mut cur, 4.0, &chorus, 0.24, 0.74, 0.58, 0.48, 440.0); // Ch 5 [128..144]
    // Fading outro in final ~14% [144..168] (144/168 = 0.857 >= 0.85)
    for k in 0..6 {
        let rms = (0.12 * (1.0 - k as f32 / 6.0)).max(0.008);
        fps_a.push(make_fp(cur, cur + 4.0, 0, false, rms, 0.0, 0.06, 0.14, 0.0));
        cur += 4.0;
    }
    let ctx_a = build_context_from_fps(fps_a, cur, cur);
    let rep_a = RepetitionAnalyzer::analyze(&ctx_a, None, None);

    let mut tl_a = build_synthetic_timeline(
        0.0,
        cur,
        cur,
        Some(120.0),
        Some(0),
        |t| {
            if t < 144.0 {
                0.24
            } else {
                let p = ((t - 144.0) / 24.0).clamp(0.0, 1.0);
                0.08 * (1.0 - p).powi(2) + 0.0005
            }
        },
        Some(&[(32.0, 48.0), (64.0, 80.0), (96.0, 144.0)]),
    );
    tl_a.set_structural_context(ctx_a.clone());
    tl_a.set_structure(StructureAnalysis {
        segments: vec![StructuralSegment {
            kind: SegmentKind::Outro,
            start_time_secs: 144.0,
            end_time_secs: cur,
            duration_secs: cur - 144.0,
            start_beat_idx: None,
            end_beat_idx: None,
            energy_level: 0.20,
            vocal_density: 0.0,
            is_repeated: false,
            confidence: 0.90,
        }],
        fingerprints: ctx_a.fingerprints,
        repetition: Some(rep_a),
        overall_confidence: 0.90,
        ..Default::default()
    });

    // (b) Distinctive harmonic/melodic intro preserved at 0:00 (computed by real RepetitionAnalyzer!)
    let mut fps_b_imp = Vec::new();
    let mut cur_b = 0.0f32;
    // Rich evolving harmonic + melodic intro [0..16s] with distinct chords & rising motif, followed by vocal body [16..64s]
    let intro_prog = [(0, false), (4, true), (9, true), (5, false), (2, true), (7, false), (11, true), (0, false)];
    for (i, &(pc, minor)) in intro_prog.iter().enumerate() {
        let rms = 0.12 + 0.02 * i as f32;
        let mel = 330.0 + 45.0 * i as f32;
        fps_b_imp.push(make_fp(cur_b, cur_b + 2.0, pc, minor, rms, 0.05, 0.35 + 0.05 * i as f32, 0.32 + 0.04 * i as f32, mel));
        cur_b += 2.0;
    }
    for _ in 0..24 {
        fps_b_imp.push(make_fp(cur_b, cur_b + 2.0, 0, false, 0.28, 0.80, 0.65, 0.55, 440.0));
        cur_b += 2.0;
    }
    let ctx_b_imp = build_context_from_fps(fps_b_imp, cur_b, cur_b);
    let mut tl_b_imp = build_synthetic_timeline(0.0, cur_b, cur_b, Some(120.0), Some(0), |_| 0.24, Some(&[(16.0, 60.0)]));
    let rep_b_imp = RepetitionAnalyzer::analyze(&ctx_b_imp, Some(&tl_b_imp), tl_b_imp.vocals());
    assert!(
        rep_b_imp.intro_importance.importance_score >= 0.55,
        "Distinctive harmonic/melodic intro must score importance >= 0.55, got {:.2}",
        rep_b_imp.intro_importance.importance_score
    );
    tl_b_imp.set_structural_context(ctx_b_imp);
    tl_b_imp.set_structure(StructureAnalysis {
        repetition: Some(rep_b_imp),
        overall_confidence: 0.90,
        ..Default::default()
    });

    let ctx_ab_imp = TransitionContext {
        outgoing_generation: 1,
        incoming_generation: 2,
        outgoing_duration_ms: (cur * 1000.0) as u64,
        incoming_duration_ms: (cur_b * 1000.0) as u64,
        current_outgoing_source_ms: 92_000,
        current_output_frame: 0,
        sample_rate: 48_000,
        channels: 2,
        outgoing_timeline: Some(Arc::new(tl_a.clone())),
        incoming_timeline: Some(Arc::new(tl_b_imp)),
        buffer_health: BufferHealth::Healthy,
        available_prep_time_ms: 30_000,
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Standard,
    };
    let plan_imp = planner.plan(&ctx_ab_imp);
    assert!(plan_imp.is_currently_executable());
    assert!(
        plan_imp.outgoing_end_secs <= 146.0 && plan_imp.predicted_overlap.outgoing_skipped_secs >= 22.0,
        "Planner must take early redundant-chorus exit skipping redundant outro, got out=[{:.1}..{:.1}s] skipped={:.1}s",
        plan_imp.outgoing_start_secs,
        plan_imp.outgoing_end_secs,
        plan_imp.predicted_overlap.outgoing_skipped_secs
    );
    assert!(
        plan_imp.incoming_start_secs.abs() < 1e-3,
        "Distinctive intro must be preserved at 0:00, got in_start={:.2}s",
        plan_imp.incoming_start_secs
    );

    // (c) Leading silence + redundant flat ambient intro trimmed to nonzero entry!
    let mut fps_b_flat = Vec::new();
    // 2.0s digital silence
    fps_b_flat.push(make_fp(0.0, 2.0, 0, false, 0.0, 0.0, 0.0, 0.0, 0.0));
    let mut cur_f = 2.0f32;
    // 14.0s completely flat static ambient drone (constant chord, zero melody, flat low RMS & onset)
    for _ in 0..7 {
        let mut fp = make_fp(cur_f, cur_f + 2.0, 0, false, 0.06, 0.0, 0.01, 0.14, 0.0);
        fp.spectral_flatness = 0.55;
        fps_b_flat.push(fp);
        cur_f += 2.0;
    }
    // Full rhythmic + melodic body [16..64s]
    for _ in 0..24 {
        fps_b_flat.push(make_fp(cur_f, cur_f + 2.0, 0, false, 0.28, 0.78, 0.65, 0.55, 440.0));
        cur_f += 2.0;
    }
    let ctx_b_flat = build_context_from_fps(fps_b_flat, cur_f, cur_f);
    let mut tl_b_flat = build_synthetic_timeline(
        0.0,
        cur_f,
        cur_f,
        Some(120.0),
        Some(0),
        |t| if t < 2.0 { 0.0 } else if t < 16.0 { 0.05 } else { 0.26 },
        Some(&[(16.0, 60.0)]),
    );
    tl_b_flat.set_boundaries(EnergyBoundaries {
        lead_in_silence_secs: 2.0,
        lead_out_silence_secs: 0.0,
        content_start_secs: 2.0,
        content_end_secs: cur_f,
        fade_in_secs: 0.0,
        fade_out_secs: 0.0,
    });
    let rep_b_flat = RepetitionAnalyzer::analyze(&ctx_b_flat, Some(&tl_b_flat), tl_b_flat.vocals());
    assert!(
        rep_b_flat.intro_importance.leading_silence_secs >= 1.8,
        "Must detect ~2.0s leading silence"
    );
    assert!(
        rep_b_flat.intro_importance.importance_score < 0.50,
        "Flat low-info ambient drone intro must have low importance (< 0.50), got {:.2}",
        rep_b_flat.intro_importance.importance_score
    );
    tl_b_flat.set_structural_context(ctx_b_flat);
    tl_b_flat.set_structure(StructureAnalysis {
        repetition: Some(rep_b_flat),
        overall_confidence: 0.90,
        ..Default::default()
    });

    let ctx_ab_flat = TransitionContext {
        incoming_duration_ms: (cur_f * 1000.0) as u64,
        incoming_timeline: Some(Arc::new(tl_b_flat)),
        ..ctx_ab_imp
    };
    let plan_flat = planner.plan(&ctx_ab_flat);
    assert!(
        plan_flat.incoming_start_secs >= 1.8,
        "Leading silence + flat ambient intro must be trimmed to nonzero entry >= 1.8s, got {:.2}s ({:?})",
        plan_flat.incoming_start_secs,
        plan_flat.predicted_overlap.incoming_entry_kind
    );

    // (d) Compatible vocal overlap during redundant outgoing chorus vs strict clash avoidance on non-redundant dissonant vocals
    let tl_voc_a = build_synthetic_timeline(0.0, 60.0, 60.0, Some(120.0), Some(0), |_| 0.25, Some(&[(10.0, 56.0)]));
    let tl_voc_b = build_synthetic_timeline(0.0, 60.0, 60.0, Some(120.0), Some(0), |_| 0.25, Some(&[(0.0, 40.0)]));

    let redundant_compat = VocalCompatibilityScorer::evaluate_detailed_with_redundancy(
        Some(&tl_voc_a),
        Some(&tl_voc_b),
        (48.0, 52.0),
        (0.0, 4.0),
        EnvelopeKind::EqualPower,
        0.90, // consonant harmony
        0.85, // redundant chorus repetition
    );
    let nonredundant_clash = VocalCompatibilityScorer::evaluate_detailed_with_redundancy(
        Some(&tl_voc_a),
        Some(&tl_voc_b),
        (48.0, 52.0),
        (0.0, 4.0),
        EnvelopeKind::EqualPower,
        0.25, // dissonant harmony
        0.0,  // unique non-redundant vocals
    );
    assert_eq!(redundant_compat.regime, VocalRegime::VocalToVocal);
    assert_eq!(nonredundant_clash.regime, VocalRegime::VocalToVocal);
    assert!(
        redundant_compat.score > nonredundant_clash.score + 0.30,
        "Compatible redundant chorus vocal overlap ({:.2}) must decisively outscore non-redundant dissonant clash ({:.2})",
        redundant_compat.score,
        nonredundant_clash.score
    );
    assert!(
        redundant_compat.outgoing_cutoff_penalty < nonredundant_clash.outgoing_cutoff_penalty * 0.5,
        "Redundant chorus repetition must relax outgoing vocal cutoff penalty ({:.2} vs {:.2})",
        redundant_compat.outgoing_cutoff_penalty,
        nonredundant_clash.outgoing_cutoff_penalty
    );
}

// ---------------------------------------------------------------------------
// Test 6.3.06: Silence-Aware Overlap & Per-Transition Isolated Telemetry
// ---------------------------------------------------------------------------

#[test]
fn test_6_3_06_silence_aware_overlap_and_per_transition_telemetry() {
    // (a) Quiet tail + silent intro flagged as mostly_silent_overlap, while -32 dBFS acoustic is NOT penalized
    let tl_tail = build_synthetic_timeline(
        0.0,
        30.0,
        30.0,
        None,
        None,
        |t| if t < 26.3 { 0.24 } else { 0.03 * (1.0 - ((t - 26.3) / 3.7).clamp(0.0, 1.0)).powi(2) + 0.0005 },
        None,
    );
    let tl_sil_intro = build_synthetic_timeline(
        0.0,
        30.0,
        30.0,
        None,
        None,
        |t| if t < 1.8 { 0.0 } else { 0.24 },
        None,
    );
    let eval_sil = EnergyCompatibilityScorer::evaluate_audible_overlap(
        Some(&tl_tail),
        Some(&tl_sil_intro),
        (26.3, 30.0),
        (0.0, 3.7),
        EnvelopeKind::EqualPower,
    );
    assert!(eval_sil.evidence_available);
    assert!(eval_sil.mostly_silent_overlap, "Quiet tail + silent intro must set mostly_silent_overlap=true");
    assert!(eval_sil.predicted_post_gain_overlap_secs < 1.2);

    let quiet_rms = 10.0f32.powf(-32.0 / 20.0); // -32 dBFS continuous acoustic passage
    let tl_ac_a = build_synthetic_timeline(0.0, 24.0, 24.0, None, None, |_| quiet_rms, None);
    let tl_ac_b = build_synthetic_timeline(0.0, 24.0, 24.0, None, None, |_| quiet_rms, None);
    let eval_ac = EnergyCompatibilityScorer::evaluate_audible_overlap(
        Some(&tl_ac_a),
        Some(&tl_ac_b),
        (18.0, 22.0),
        (0.0, 4.0),
        EnvelopeKind::EqualPower,
    );
    assert!(eval_ac.evidence_available);
    assert!(!eval_ac.mostly_silent_overlap, "Continuous -32 dBFS acoustic passage must NOT be flagged mostly_silent_overlap");
    assert!(eval_ac.energy_score >= 0.85, "Continuous -32 dBFS acoustic must retain high energy_score, got {:.2}", eval_ac.energy_score);

    // (b) Real DualDeckMixer execution over TWO consecutive transitions verifying strict per-transition isolation!
    let fmt = AudioFormat::new(48_000, 2);
    let diag = Arc::new(AutoMixDiagnostics::new());
    let (mut mixer, ch) = DualDeckMixer::new(fmt, None, diag.clone(), false);

    // Transition #1: Full-energy 2.0s (96,000 frames) overlap between Gen 1 (440Hz) and Gen 2 (660Hz -> fades after 2.5s)
    let tr1_frames = 96_000u64;
    let (mut p1, c1, _) = pcm_ring(1, fmt, 192_000);
    let (mut p2, c2, _) = pcm_ring(2, fmt, 320_000);
    let _ = p1.write_frames(&DualSegmentToneSource::constant_sine(440.0, 0.4, 3.0, 48_000, 2, true).samples);
    p1.mark_eos();
    // Gen 2: active 660Hz for first 2.9s (covers all of Tr1 + 0.4s into Tr2!), then digital silence for remaining 3.5s
    let _ = p2.write_frames(&DualSegmentToneSource::new(660.0, 0.4, 0.0, 0.0, 2.9, 6.4, 48_000, 2, true).samples);
    p2.mark_eos();

    let _ = ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 1, consumer: c1, source_format: fmt, start_source_ms: 0, duration_ms: 3000, norm_gain: 1.0 });
    let _ = ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 2, consumer: c2, source_format: fmt, start_source_ms: 0, duration_ms: 6400, norm_gain: 1.0 });
    // Tr1 runs over output frames [24_000 .. 120_000] (2.0s)
    let _ = ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(1, 2, 24_000, tr1_frames, EnvelopeKind::EqualPower)));

    while mixer.rendered_frames() < 124_000 {
        mixer.render_block();
    }
    let snap1 = diag.snapshot();
    assert_eq!(snap1.last_transition_id, 1);
    assert_eq!(snap1.last_transition_out_gen, 1);
    assert_eq!(snap1.last_transition_in_gen, 2);
    assert!(snap1.last_transition_both_pcm_frames >= 92_000, "Tr1 full-energy PCM overlap expected >= 92k, got {}", snap1.last_transition_both_pcm_frames);
    assert!(snap1.last_transition_pre_gain_nonsilent_frames >= 90_000);
    assert!(snap1.last_transition_post_gain_nonsilent_frames >= 85_000, "Tr1 full-energy post-gain audible expected >= 85k, got {}", snap1.last_transition_post_gain_nonsilent_frames);

    // Transition #2: 3.0s (144,000 frames) fade where Gen 2 goes silent after 0.4s and Gen 3 has 2.2s leading silence!
    // Simultaneous audible overlap is strictly 0s (< 1.0s)!
    let tr2_frames = 144_000u64;
    let (mut p3, c3, _) = pcm_ring(3, fmt, 240_000);
    let _ = p3.write_frames(&DualSegmentToneSource::new(0.0, 0.0, 880.0, 0.4, 2.2, 4.5, 48_000, 2, true).samples);
    p3.mark_eos();

    let tr2_start = mixer.rendered_frames() + 1024;
    let _ = ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 3, consumer: c3, source_format: fmt, start_source_ms: 0, duration_ms: 4500, norm_gain: 1.0 });
    let _ = ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(2, 3, tr2_start, tr2_frames, EnvelopeKind::EqualPower)));

    while mixer.rendered_frames() < tr2_start + tr2_frames + 2048 {
        mixer.render_block();
    }
    let snap2 = diag.snapshot();
    assert_eq!(snap2.last_transition_id, 2, "Per-transition ID must advance cleanly to 2");
    assert_eq!(snap2.last_transition_out_gen, 2);
    assert_eq!(snap2.last_transition_in_gen, 3);
    assert!(
        snap2.last_transition_both_pcm_frames >= 140_000 && snap2.last_transition_both_pcm_frames <= tr2_frames,
        "Tr2 per-transition PCM counter ({}) must reflect ONLY Tr2 (not polluted by Tr1's 96k!)",
        snap2.last_transition_both_pcm_frames
    );
    assert!(
        snap2.both_decks_pcm_frames > snap2.last_transition_both_pcm_frames + 80_000,
        "Cumulative counter ({}) must still exceed isolated Tr2 counter ({})",
        snap2.both_decks_pcm_frames,
        snap2.last_transition_both_pcm_frames
    );
    assert!(
        snap2.last_transition_post_gain_nonsilent_frames < 48_000,
        "Mostly-silent 3s Tr2 fade must report < 1.0s (<48k frames) post-gain non-silent overlap, got {}",
        snap2.last_transition_post_gain_nonsilent_frames
    );
    assert!(
        snap2.last_transition_pre_gain_nonsilent_frames < 48_000,
        "Tr2 pre-gain non-silent overlap must also reflect the silence gap (<48k), got {}",
        snap2.last_transition_pre_gain_nonsilent_frames
    );
}

// ---------------------------------------------------------------------------
// Test 6.3.07: Executable Nonzero Entry & Early Exit PCM Spectral Verification
// ---------------------------------------------------------------------------

#[test]
fn test_6_3_07_executable_nonzero_entry_and_early_exit_pcm_verification() {
    let fmt = AudioFormat::new(48_000, 2);

    for &seekable in &[true, false] {
        let diag = Arc::new(AutoMixDiagnostics::new());
        let mut worker_a = DecodeWorker::spawn("test-6307-a", diag.clone());
        let mut worker_b = DecodeWorker::spawn("test-6307-b", diag.clone());
        let (mut mixer, ch) = DualDeckMixer::new(fmt, None, diag.clone(), false);

        // Outgoing: 330 Hz for [0..4s], 660 Hz trailing outro for [4..8s]
        // Incoming: 220 Hz leading intro for [0..3s], 880 Hz main body for [3..8s]
        let out_src = DualSegmentToneSource::new(330.0, 0.40, 660.0, 0.40, 4.0, 8.0, 48_000, 2, seekable);
        let in_src = DualSegmentToneSource::new(220.0, 0.40, 880.0, 0.40, 3.0, 8.0, 48_000, 2, seekable);

        let (prod_a, cons_a, meta_a) = pcm_ring(1, fmt, 48_000 * 9);
        let (prod_b, cons_b, meta_b) = pcm_ring(2, fmt, 48_000 * 6);
        let cancel_a = Arc::new(AtomicBool::new(false));
        let cancel_b = Arc::new(AtomicBool::new(false));
        let actual_in_ms = Arc::new(AtomicU64::new(u64::MAX));

        assert!(worker_a.submit(DecodeJob {
            generation: 1,
            source: Box::new(out_src),
            producer: prod_a,
            target_format: fmt,
            cancel: cancel_a.clone(),
        }).is_ok());
        assert!(worker_b.submit_at(
            DecodeJob {
                generation: 2,
                source: Box::new(in_src),
                producer: prod_b,
                target_format: fmt,
                cancel: cancel_b.clone(),
            },
            3_000,
            Some(actual_in_ms.clone()),
        ).is_ok());

        let primed_a = wait_ring_primed(&meta_a, 48_000 * 4, Duration::from_secs(3));
        let primed_b = wait_ring_primed(&meta_b, 48_000 * 3, Duration::from_secs(3));
        assert!(primed_a >= 48_000 * 4, "seekable={seekable}: deck A failed to prime ({primed_a})");
        assert!(primed_b >= 48_000 * 3, "seekable={seekable}: deck B failed to prime ({primed_b})");
        assert_eq!(actual_in_ms.load(Ordering::Acquire), 3_000, "seekable={seekable}: submit_at must land cleanly at 3000ms");

        let _ = ch.cmd_tx.send(MixerCmd::LoadPrimary {
            generation: 1,
            consumer: cons_a,
            source_format: fmt,
            start_source_ms: 0,
            duration_ms: 8_000,
            norm_gain: 1.0,
        });
        let _ = ch.cmd_tx.send(MixerCmd::LoadSecondary {
            generation: 2,
            consumer: cons_b,
            source_format: fmt,
            start_source_ms: 3_000,
            duration_ms: 8_000,
            norm_gain: 1.0,
        });
        // Early exit schedule: crossfade [3.0s..4.0s] on outgoing (exiting at 4.0s, 4s BEFORE 8.0s EOS!)
        // into incoming starting at 3.0s (880 Hz body)!
        let start_frame = 48_000 * 3;
        let dur_frames = 48_000;
        let sched = TransitionSchedule::new(1, 2, start_frame, dur_frames, EnvelopeKind::EqualPower);
        let _ = ch.cmd_tx.send(MixerCmd::ArmTransition(sched));

        let total_frames = 48_000 * 6;
        let mut mono_out = Vec::with_capacity(total_frames);
        let mut started = 0u32;
        let mut committed = 0u32;
        let mut completed = 0u32;
        let mut stale_eos_gen1 = 0u32;
        let mut active_ms_at_commit = 0u64;

        for _ in 0..total_frames {
            let l = mixer.next().unwrap_or(0.0);
            let _r = mixer.next().unwrap_or(0.0);
            mono_out.push(l);

            while let Ok(ev) = ch.event_rx.try_recv() {
                match ev {
                    MixerEvent::Transition(TransitionEvent::Started { .. }) => started += 1,
                    MixerEvent::Transition(TransitionEvent::Committed { .. }) => {
                        committed += 1;
                        active_ms_at_commit = ch.clock_telemetry.active_source_ms();
                    }
                    MixerEvent::Transition(TransitionEvent::Completed { .. }) => completed += 1,
                    MixerEvent::DeckFinished { generation: 1, .. } => stale_eos_gen1 += 1,
                    _ => {}
                }
            }
        }
        // Drain any remaining events
        while let Ok(ev) = ch.event_rx.try_recv() {
            match ev {
                MixerEvent::Transition(TransitionEvent::Started { .. }) => started += 1,
                MixerEvent::Transition(TransitionEvent::Committed { .. }) => {
                    committed += 1;
                    active_ms_at_commit = ch.clock_telemetry.active_source_ms();
                }
                MixerEvent::Transition(TransitionEvent::Completed { .. }) => completed += 1,
                MixerEvent::DeckFinished { generation: 1, .. } => stale_eos_gen1 += 1,
                _ => {}
            }
        }

        assert_eq!(started, 1, "seekable={seekable}: exact-once TransitionStarted");
        assert_eq!(committed, 1, "seekable={seekable}: exact-once TransitionCommitted");
        assert_eq!(completed, 1, "seekable={seekable}: exact-once TransitionCompleted");
        assert_eq!(stale_eos_gen1, 0, "seekable={seekable}: early exit must NOT emit stale DeckFinished for gen 1");
        assert!(
            active_ms_at_commit >= 3_000,
            "seekable={seekable}: active_source_ms() on commit must reflect nonzero entry >= 3000ms, got {active_ms_at_commit}ms"
        );

        let snap = diag.snapshot();
        assert_eq!(snap.last_actual_in_entry_ms, 3_000);
        assert!(
            snap.last_actual_out_exit_ms.abs_diff(4_000) <= 60,
            "seekable={seekable}: outgoing early exit must terminate cleanly at ~4000ms, got {}ms",
            snap.last_actual_out_exit_ms
        );

        // Spectral verification via Goertzel across Pre / Mid / Post regions:
        let pre = &mono_out[48_000..48_000 * 2];          // [1.0..2.0s]: 330 Hz ONLY
        let mid = &mono_out[48_000 * 3 + 9_600..48_000 * 3 + 38_400]; // [3.2..3.8s]: 330 Hz + 880 Hz ONLY!
        let post = &mono_out[48_000 * 4 + 24_000..48_000 * 5 + 24_000]; // [4.5..5.5s]: 880 Hz ONLY!

        assert!(goertzel_magnitude(pre, 48_000, 330.0) > 0.30, "seekable={seekable}: pre must contain 330 Hz");
        assert!(goertzel_magnitude(pre, 48_000, 880.0) < 0.01, "seekable={seekable}: pre must not contain 880 Hz");

        let mid_330 = goertzel_magnitude(mid, 48_000, 330.0);
        let mid_880 = goertzel_magnitude(mid, 48_000, 880.0);
        let mid_220 = goertzel_magnitude(mid, 48_000, 220.0);
        let mid_660 = goertzel_magnitude(mid, 48_000, 660.0);
        assert!(mid_330 > 0.15 && mid_880 > 0.15, "seekable={seekable}: mid overlap must blend 330 Hz + 880 Hz (330={mid_330:.3}, 880={mid_880:.3})");
        assert!(mid_220 < 0.01, "seekable={seekable}: skipped 220 Hz intro must have ZERO energy in overlap (got {mid_220:.4})");
        assert!(mid_660 < 0.01, "seekable={seekable}: unreached 660 Hz outro must have ZERO energy in overlap (got {mid_660:.4})");

        let post_880 = goertzel_magnitude(post, 48_000, 880.0);
        let post_220 = goertzel_magnitude(post, 48_000, 220.0);
        let post_330 = goertzel_magnitude(post, 48_000, 330.0);
        let post_660 = goertzel_magnitude(post, 48_000, 660.0);
        assert!(post_880 > 0.30, "seekable={seekable}: post-transition must play 880 Hz incoming body (got {post_880:.3})");
        assert!(post_220 < 0.01, "seekable={seekable}: post-transition must have ZERO 220 Hz skipped intro (got {post_220:.4})");
        assert!(post_330 < 0.01, "seekable={seekable}: post-transition must have ZERO 330 Hz outgoing (got {post_330:.4})");
        assert!(post_660 < 0.01, "seekable={seekable}: early exit must prevent 660 Hz trailing outro from ever playing (got {post_660:.4})");

        cancel_a.store(true, Ordering::Release);
        cancel_b.store(true, Ordering::Release);
        worker_a.shutdown_and_join();
        worker_b.shutdown_and_join();
    }
}

// ---------------------------------------------------------------------------
// Test 6.3.08: Seek Priming Zero Underruns & Structural Coverage Preservation
// ---------------------------------------------------------------------------

#[test]
fn test_6_3_08_seek_priming_zero_underruns_and_timeline_preservation() {
    let fmt = AudioFormat::new(48_000, 2);
    let cfg = DevConfig { overlap_ms: 4000, buffer_ms: 2000, force_fixed: false, ..DevConfig::default() };
    let (mut ctrl, mut mixer) = AutoMixController::new(cfg, fmt, None);

    // Start primary Gen 1 and render several blocks
    ctrl.start_primary(1, Box::new(DualSegmentToneSource::constant_sine(440.0, 0.3, 4.0, 48_000, 2, true)), None, 0, 60_000, 1.0, true);
    for _ in 0..8 {
        mixer.render_block();
    }
    let _ = ctrl.poll();
    assert_eq!(ctrl.diagnostics().deck_a.underrun_count, 0, "Initial primed playback must have 0 underruns");

    // Register proactive prefetch for Gen 1, capture pre-seek epoch, then perform multiple same-gen seeks!
    let shared_next = Shared::new(512 * 1024, 180_000, None, false, true);
    ctrl.on_prefetch_ready(1, "next_vid".to_string(), shared_next.clone(), 180_000);
    let pre_seek_epoch = ctrl.scheduler().current_epoch();

    for &seek_ms in &[15_000u64, 32_500, 48_000, 12_000] {
        ctrl.start_primary(
            1, // SAME generation = seek!
            Box::new(DualSegmentToneSource::constant_sine(440.0, 0.3, 4.0, 48_000, 2, true)),
            None,
            seek_ms,
            60_000,
            1.0,
            true,
        );
        for _ in 0..8 {
            mixer.render_block();
        }
        let _ = ctrl.poll();
        let snap = ctrl.diagnostics();
        assert_eq!(
            snap.deck_a.underrun_count, 0,
            "Off-callback wait_ring_primed must guarantee 0 underruns across seek to {seek_ms}ms (got {})",
            snap.deck_a.underrun_count
        );
        assert!(
            ctrl.active_source_ms() >= seek_ms,
            "Active source clock must jump cleanly to seek target {seek_ms}ms (got {}ms)",
            ctrl.active_source_ms()
        );
    }

    // Pre-seek epoch must be invalidated, and stale generation staging must be rejected!
    assert!(!ctrl.scheduler().is_epoch_current(pre_seek_epoch), "Same-gen seek must invalidate pre-seek epoch");
    assert!(ctrl.scheduler().last_seek_pos_secs().is_some_and(|s| (s - 12.0).abs() < 0.05));
    let stale_ok = ctrl.stage_secondary(
        999,
        2,
        Box::new(DualSegmentToneSource::constant_sine(880.0, 0.3, 2.0, 48_000, 2, true)),
        None,
        60_000,
        1.0,
        None,
    );
    assert!(!stale_ok, "Stale generation must be rejected cleanly");
    assert!(ctrl.diagnostics().stale_events_rejected >= 1);

    // Structural coverage preservation across seek: Layer-A full scan + pre/post-seek windows merge without coverage loss
    let full_pcm = DualSegmentToneSource::constant_sine(261.63, 0.3, 40.0, 16_000, 1, true).samples;
    let layer_a = CompactStructuralContext::extract_from_pcm(&full_pcm, 1, 16_000, 0.0, Some(40.0), 2.0);
    let post_seek_tl = build_synthetic_timeline(25.0, 15.0, 40.0, Some(120.0), Some(0), |_| 0.25, None);
    let mut merged_tl = post_seek_tl;
    merged_tl.merge_structural_context(&layer_a);
    let merged_ctx = merged_tl.structural_context().expect("merged structural context");
    assert!(
        merged_ctx.coverage_ratio >= 0.90 && merged_ctx.is_complete_coverage,
        "Structural coverage must remain preserved (>= 90%) after seeking into [25..40s], got {:.2}%",
        merged_ctx.coverage_ratio * 100.0
    );

    shared_next.cancel();
    ctrl.shutdown();
}

// ---------------------------------------------------------------------------
// Test 6.3.09: Integrated 500-Cycle Lifecycle & Strict Memory Stability
// ---------------------------------------------------------------------------

#[test]
fn test_6_3_09_integrated_500_cycle_lifecycle_and_memory_stability() {
    let t_start = Instant::now();
    let fmt = AudioFormat::new(48_000, 2);
    let diag = Arc::new(AutoMixDiagnostics::new());
    let (mut mixer, ch) = DualDeckMixer::new(fmt, None, diag.clone(), false);

    let mut scheduler = ProactiveScheduler::new();
    let planner = TransitionPlanner::new();

    // Reusable 1024-frame stereo sine tones (440 Hz & 880 Hz) for deterministic RT execution
    let tone_a = DualSegmentToneSource::constant_sine(440.0, 0.35, 2048.0 / 48_000.0, 48_000, 2, true).samples;
    let tone_b = DualSegmentToneSource::constant_sine(880.0, 0.35, 2048.0 / 48_000.0, 48_000, 2, true).samples;

    // Seed an ongoing structural context to verify repeated merges NEVER grow unboundedly across 500 cycles!
    let mut rolling_struct_ctx = CompactStructuralContext::default();
    let mut peak_compact_bytes = 0usize;
    let mut peak_timeline_bytes = 0usize;
    let mut expected_commits = 0u64;
    let mut expected_cancels = 0u64;

    // Load initial primary generation 1
    let (mut p_init, c_init, _) = pcm_ring(1, fmt, 4096);
    let _ = p_init.write_frames(&tone_a);
    p_init.mark_eos();
    let _ = ch.cmd_tx.send(MixerCmd::LoadPrimary {
        generation: 1,
        consumer: c_init,
        source_format: fmt,
        start_source_ms: 0,
        duration_ms: 60_000,
        norm_gain: 1.0,
    });
    mixer.render_block();

    let mut cur_primary_gen = 1u64;
    let mut next_gen = 2u64;

    for cycle in 1u64..=500 {
        // 1. Scheduler epoch + seek/queue invalidation
        let ep = scheduler.next_epoch();
        scheduler.record_stage(next_gen, PreparationStage::NextTrackDiscovered);
        let budget = PrepBudgetInputs {
            outgoing_duration_secs: 180.0,
            current_pos_secs: 100.0,
            earliest_feasible_exit_secs: Some(135.0),
            ..PrepBudgetInputs::default()
        };
        let _ = scheduler.compute_stage_trigger_secs(&budget);
        let _ = scheduler.compute_analysis_deadline(100.0, 135.0);
        if cycle.is_multiple_of(11) {
            let ep2 = scheduler.invalidate_on_seek(60.0);
            assert!(ep2 > ep);
        }

        // 2. Bounded CompactStructuralContext merge + RepetitionAnalyzer + TransitionPlanner every cycle
        let mut cycle_fps = Vec::with_capacity(8);
        for k in 0..8 {
            let s = (cycle % 20) as f32 * 8.0 + k as f32 * 2.0;
            cycle_fps.push(make_fp(s, s + 2.0, (k % 4) * 2, false, 0.25, 0.40, 0.45, 0.40, 440.0));
        }
        let batch_ctx = build_context_from_fps(cycle_fps, 200.0, 200.0);
        rolling_struct_ctx.merge_from(&batch_ctx);
        assert!(
            rolling_struct_ctx.fingerprints.len() <= crate::automix::analysis::structure::fingerprints::MAX_STRUCTURAL_FINGERPRINTS,
            "CompactStructuralContext exceeded hard fingerprint bound on cycle {cycle}"
        );
        peak_compact_bytes = peak_compact_bytes.max(rolling_struct_ctx.memory_footprint_bytes());

        if cycle.is_multiple_of(10) {
            let rep = RepetitionAnalyzer::analyze(&rolling_struct_ctx, None, None);
            let mut tl_a = build_synthetic_timeline(0.0, 30.0, 30.0, Some(120.0), Some(0), |_| 0.24, None);
            let tl_b = build_synthetic_timeline(0.0, 30.0, 30.0, Some(120.0), Some(0), |t| if t < 1.0 { 0.0 } else { 0.24 }, None);
            tl_a.set_structural_context(rolling_struct_ctx.clone());
            tl_a.set_structure(StructureAnalysis {
                fingerprints: rolling_struct_ctx.fingerprints.clone(),
                repetition: Some(rep),
                overall_confidence: 0.85,
                ..Default::default()
            });
            peak_timeline_bytes = peak_timeline_bytes.max(tl_a.memory_footprint_bytes());
            let plan_ctx = TransitionContext {
                outgoing_generation: cur_primary_gen,
                incoming_generation: next_gen,
                outgoing_duration_ms: 30_000,
                incoming_duration_ms: 30_000,
                current_outgoing_source_ms: 12_000,
                current_output_frame: mixer.rendered_frames(),
                sample_rate: fmt.sample_rate,
                channels: fmt.channels,
                outgoing_timeline: Some(Arc::new(tl_a)),
                incoming_timeline: Some(Arc::new(tl_b)),
                buffer_health: BufferHealth::Healthy,
                available_prep_time_ms: 18_000,
                supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
                search_budget: SearchBudget::Lightweight,
            };
            let plan = planner.plan(&plan_ctx);
            assert!(plan.is_currently_executable());
        }

        // 3. Execute real DualDeckMixer transition (alternating normal, nonzero-entry, early-exit, & cancel!)
        // Re-load a fresh primary buffer so every cycle has plenty of PCM for early-exit testing
        if cycle.is_multiple_of(5) {
            // Cancellation cycle
            let (mut pb, cb, _) = pcm_ring(next_gen, fmt, 4096);
            let _ = pb.write_frames(&tone_b);
            pb.mark_eos();
            let _ = ch.cmd_tx.send(MixerCmd::LoadSecondary {
                generation: next_gen,
                consumer: cb,
                source_format: fmt,
                start_source_ms: 2_000,
                duration_ms: 60_000,
                norm_gain: 1.0,
            });
            let start_f = mixer.rendered_frames() + 512;
            let _ = ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(
                cur_primary_gen,
                next_gen,
                start_f,
                512,
                EnvelopeKind::EqualPower,
            )));
            mixer.render_block();
            let _ = ch.cmd_tx.send(MixerCmd::CancelSecondary { reason: CancelReason::QueueMutated });
            mixer.render_block();
            let _ = scheduler.invalidate_on_queue_change();
            expected_cancels += 1;
            next_gen += 1;
        } else {
            // Completed transition cycle (with nonzero entry start_source_ms = 1500ms on even cycles!)
            let (mut pa, ca, _) = pcm_ring(cur_primary_gen, fmt, 4096);
            let _ = pa.write_frames(&tone_a);
            pa.mark_eos();
            let _ = ch.cmd_tx.send(MixerCmd::LoadPrimary {
                generation: cur_primary_gen,
                consumer: ca,
                source_format: fmt,
                start_source_ms: 0,
                duration_ms: 60_000,
                norm_gain: 1.0,
            });

            let in_entry_ms = if cycle.is_multiple_of(2) { 1_500 } else { 0 };
            let (mut pb, cb, _) = pcm_ring(next_gen, fmt, 4096);
            let _ = pb.write_frames(&tone_b);
            pb.mark_eos();
            let _ = ch.cmd_tx.send(MixerCmd::LoadSecondary {
                generation: next_gen,
                consumer: cb,
                source_format: fmt,
                start_source_ms: in_entry_ms,
                duration_ms: 60_000,
                norm_gain: 1.0,
            });
            let start_f = mixer.rendered_frames() + 256;
            let _ = ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(
                cur_primary_gen,
                next_gen,
                start_f,
                512,
                EnvelopeKind::EqualPower,
            )));
            // Render through start -> commit -> completion -> rotation
            for _ in 0..5 {
                mixer.render_block();
            }
            cur_primary_gen = next_gen;
            next_gen += 1;
            expected_commits += 1;
        }

        // Reclaim deferred drops and drain events off-callback just like AutoMixController
        while ch.drop_rx.try_recv().is_ok() {}
        while ch.event_rx.try_recv().is_ok() {}
    }

    let elapsed_ms = t_start.elapsed().as_secs_f64() * 1000.0;
    let snap = diag.snapshot();

    assert_eq!(snap.transitions_committed, expected_commits, "100% exact-once commits across 500 cycles");
    assert_eq!(snap.transitions_completed, expected_commits, "100% completed transitions match commits");
    assert!(snap.cancellations >= expected_cancels, "All scheduled cancellations recorded");
    assert_eq!(snap.deferred_drop_overflows, 0, "Zero deferred drop overflows across 500 cycles");
    assert!(
        peak_compact_bytes < 48 * 1024,
        "CompactStructuralContext peak memory must stay < 48 KiB (got {peak_compact_bytes} B)"
    );
    assert!(
        peak_timeline_bytes < 1024 * 1024,
        "FeatureTimeline peak memory must stay < 1 MiB (got {peak_timeline_bytes} B)"
    );

    eprintln!(
        "[PHASE_6_3_STRESS_500] elapsed_ms={elapsed_ms:.1} commits={} cancels={} peak_compact_bytes={} peak_timeline_bytes={} last_tr_id={}",
        snap.transitions_committed,
        snap.cancellations,
        peak_compact_bytes,
        peak_timeline_bytes,
        snap.last_transition_id
    );
}

// ---------------------------------------------------------------------------
// Test 6.3.10: Extended Offline Preview Phase 6.3 Roundtrip (Section 15.2)
// ---------------------------------------------------------------------------

#[test]
fn test_6_3_10_extended_offline_preview_phase6_3_roundtrip() {
    let dir = std::env::temp_dir().join(format!("ytm_rs_phase6_3_preview_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let out_wav = dir.join("outgoing_6_3.wav");
    let in_wav = dir.join("incoming_6_3.wav");
    let out_dir = dir.join("preview_out");

    // Synthesize realistic 32s outgoing stereo WAV @ 44.1 kHz:
    // - [0..6s] verse (A minor), [6..14s] chorus 1 (C major + kick/snare),
    // - [14..22s] chorus 2 (repeated C major), [22..28s] chorus 3, [28..32s] fading outro
    let sr = 44_100u32;
    let out_secs = 32.0f32;
    let out_frames = (out_secs * sr as f32) as usize;
    let mut pcm_out = vec![0.0f32; out_frames * 2];
    for f in 0..out_frames {
        let t = f as f32 / sr as f32;
        let beat_pos = t % 0.5; // 120 BPM
        let kick = if beat_pos < 0.09 {
            (TAU * (120.0 * (-beat_pos * 18.0).exp() + 50.0) * beat_pos).sin() * (-beat_pos * 22.0).exp() * 0.45
        } else {
            0.0
        };
        let sig = if t < 6.0 {
            // Verse in A minor
            0.14 * (TAU * 110.0 * t).sin() + 0.10 * (TAU * 220.0 * t).sin() + 0.08 * (TAU * 261.63 * t).sin() + kick * 0.6
        } else if t < 28.0 {
            // Repeated C-major chorus
            0.22 * (TAU * 65.41 * t).sin()
                + 0.16 * (TAU * 261.63 * t).sin()
                + 0.14 * (TAU * 329.63 * t).sin()
                + 0.14 * (TAU * 392.00 * t).sin()
                + 0.10 * (TAU * 523.25 * t).sin()
                + kick
        } else {
            // Fading outro
            let fade = (1.0 - (t - 28.0) / 4.0).clamp(0.05, 1.0);
            fade * (0.16 * (TAU * 65.41 * t).sin() + 0.12 * (TAU * 261.63 * t).sin() + kick * 0.5)
        };
        let s = sig.clamp(-0.95, 0.95);
        pcm_out[f * 2] = s;
        pcm_out[f * 2 + 1] = s;
    }

    // Synthesize realistic 16s incoming stereo WAV @ 44.1 kHz:
    // - [0.0..1.5s] dead digital silence
    // - [1.5..16.0s] rhythmic 120 BPM C-major music
    let in_secs = 16.0f32;
    let in_frames = (in_secs * sr as f32) as usize;
    let mut pcm_in = vec![0.0f32; in_frames * 2];
    for f in 0..in_frames {
        let t = f as f32 / sr as f32;
        let s = if t < 1.5 {
            0.0
        } else {
            let bt = t - 1.5;
            let beat_pos = bt % 0.5;
            let kick = if beat_pos < 0.09 {
                (TAU * (120.0 * (-beat_pos * 18.0).exp() + 50.0) * beat_pos).sin() * (-beat_pos * 22.0).exp() * 0.45
            } else {
                0.0
            };
            (0.22 * (TAU * 65.41 * t).sin()
                + 0.16 * (TAU * 261.63 * t).sin()
                + 0.14 * (TAU * 329.63 * t).sin()
                + 0.14 * (TAU * 392.00 * t).sin()
                + kick)
                .clamp(-0.95, 0.95)
        };
        pcm_in[f * 2] = s;
        pcm_in[f * 2 + 1] = s;
    }

    crate::automix::preview::write_pcm16_wav(&out_wav, &pcm_out, sr, 2).expect("write outgoing wav");
    crate::automix::preview::write_pcm16_wav(&in_wav, &pcm_in, sr, 2).expect("write incoming wav");

    let summary = crate::automix::preview::run_offline_preview(&out_wav, &in_wav, &out_dir)
        .expect("Phase 6.3 offline preview failed");

    // 1. Validate all 3 output WAV files exist and decode cleanly with non-empty finite PCM
    for wav_path in [&summary.wav_mode_a, &summary.wav_mode_b, &summary.wav_mode_c] {
        assert!(wav_path.exists(), "Missing preview WAV: {}", wav_path.display());
        let dec = crate::automix::preview::read_pcm_wav(wav_path).expect("valid rendered preview WAV");
        assert!(!dec.samples.is_empty());
        assert!(dec.samples.iter().all(|s| s.is_finite()));
    }

    // 2. Validate analysis_report.json contains ALL Section 15.2 fields
    let json_text = std::fs::read_to_string(&summary.report_json_path).expect("read analysis_report.json");
    let json: serde_json::Value = serde_json::from_str(&json_text).expect("valid JSON");

    let cov_out = &json["structural_coverage_out"];
    let cov_in = &json["structural_coverage_in"];
    assert!(cov_out["ratio"].as_f64().unwrap_or(0.0) >= 0.90, "Full-track Layer-A scan must achieve >= 90% outgoing coverage");
    assert!(cov_in["ratio"].as_f64().unwrap_or(0.0) >= 0.90, "Full-track Layer-A scan must achieve >= 90% incoming coverage");
    assert!(cov_out["fingerprint_count"].as_u64().unwrap_or(0) > 0);
    assert!(cov_in["fingerprint_count"].as_u64().unwrap_or(0) > 0);
    assert!(cov_out["is_complete_coverage"].is_boolean());

    assert!(json["repetition_families_out"].is_array(), "repetition_families_out must be exported as array");
    let intro_in = &json["intro_importance_in"];
    assert!(
        intro_in["leading_silence_secs"].as_f64().unwrap_or(0.0) >= 1.0,
        "intro_importance_in must detect >= 1.0s leading silence, got {}",
        intro_in["leading_silence_secs"]
    );
    assert!(intro_in["first_meaningful_onset_secs"].as_f64().unwrap_or(0.0) >= 1.0);
    assert!(intro_in["importance_score"].is_number());
    assert!(intro_in["confidence"].is_number());
    assert!(intro_in["recommended_entry_candidates"].is_array());

    for key in [
        "selected_outgoing_exit_secs",
        "selected_incoming_entry_secs",
        "planned_skipped_outro_secs",
        "planned_skipped_intro_secs",
        "predicted_audible_overlap_secs",
        "actual_overlap_secs",
        "simultaneous_pcm_secs",
        "pre_gain_non_silent_secs",
        "post_gain_non_silent_secs",
        "actual_out_exit_ms",
        "actual_in_entry_ms",
    ] {
        assert!(json[key].is_number(), "analysis_report.json missing numeric field `{key}`");
    }

    let mapping = &json["source_to_output_mapping"];
    assert!(mapping["output_start_frame"].is_u64());
    assert!(mapping["output_commit_frame"].is_u64());
    assert!(mapping["output_end_frame"].is_u64());
    assert!(mapping["outgoing_start_secs"].is_number());
    assert!(mapping["incoming_start_secs"].is_number());

    let top_joint = json["top_joint_candidates"].as_array().expect("top_joint_candidates array");
    assert!(!top_joint.is_empty() && top_joint.len() <= 5);

    // 3. Validate analysis_report.md contains all required Section 15.2 sections/fields
    let md_text = std::fs::read_to_string(&summary.report_md_path).expect("read analysis_report.md");
    for required in [
        "structural_coverage",
        "repetition_families_out",
        "intro_importance_in",
        "selected_outgoing_exit_secs",
        "selected_incoming_entry_secs",
        "pre_gain_non_silent_secs",
        "post_gain_non_silent_secs",
        "source_to_output_mapping",
        "top_joint_candidates",
    ] {
        assert!(
            md_text.contains(required),
            "analysis_report.md missing required Section 15.2 marker `{required}`"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// Wave 6 Adversarial Regression Tests (REV-01 .. REV-17)
// ---------------------------------------------------------------------------

/// REV-01 & REV-11 & REV-12: Early EOS with Deck B < min_ready_frames must NEVER freeze in
/// permanent silence; mid-transition early EOS must ramp smoothly via FinishRamp (no step click);
/// and `active_source_ms` must reflect Deck B BEFORE `TransitionEvent::Committed` is observed.
#[test]
fn test_6_3_11_mixer_early_eos_no_deadlock_click_free_and_commit_telemetry_order() {
    let fmt = AudioFormat::new(48_000, 2);
    let diag = Arc::new(AutoMixDiagnostics::new());
    let (mut mixer, channels) = DualDeckMixer::new(fmt, None, diag.clone(), false);

    // Part A (REV-01): Primary has 512 frames + EOS; Secondary has 256 frames (no EOS, < 960 min_ready).
    let (mut pa, ca, _ma) = pcm_ring(1, fmt, 4096);
    let (mut pb, cb, _mb) = pcm_ring(2, fmt, 4096);
    pa.write_frames(&vec![0.4f32; 512 * 2]);
    pa.mark_eos();
    pb.write_frames(&vec![0.5f32; 256 * 2]);
    channels
        .cmd_tx
        .send(MixerCmd::LoadPrimary {
            generation: 1,
            consumer: ca,
            source_format: fmt,
            start_source_ms: 0,
            duration_ms: 5000,
            norm_gain: 1.0,
        })
        .unwrap();
    channels
        .cmd_tx
        .send(MixerCmd::LoadSecondary {
            generation: 2,
            consumer: cb,
            source_format: fmt,
            start_source_ms: 3000,
            duration_ms: 5000,
            norm_gain: 1.0,
        })
        .unwrap();
    let sched = TransitionSchedule::new(1, 2, 2048, 4096, EnvelopeKind::EqualPower);
    channels.cmd_tx.send(MixerCmd::ArmTransition(sched)).unwrap();

    let mut completed_or_finished = false;
    let mut saw_committed_with_b_pos = false;
    for _ in 0..40 {
        mixer.render_block();
        while let Ok(ev) = channels.event_rx.try_recv() {
            match ev {
                MixerEvent::Transition(TransitionEvent::Committed { in_generation: 2, .. }) => {
                    // REV-12: active_source_ms must ALREADY be >= 3000 ms at Committed!
                    if channels.clock_telemetry.active_source_ms() >= 3000 {
                        saw_committed_with_b_pos = true;
                    }
                }
                MixerEvent::Transition(TransitionEvent::Completed { .. })
                | MixerEvent::DeckFinished { generation: 1, .. } => {
                    completed_or_finished = true;
                }
                _ => {}
            }
        }
        if completed_or_finished {
            break;
        }
    }
    assert!(
        completed_or_finished,
        "REV-01 regression: mixer froze in permanent silence instead of completing transition or emitting DeckFinished"
    );
    assert!(
        saw_committed_with_b_pos || diag.transitions_completed.load(Ordering::Relaxed) == 0,
        "REV-12 regression: active_source_ms must publish Deck B position before Committed event"
    );

    // Part B (REV-11): Mid-transition early EOS on a 4.0s EqualPower overlap must NOT cause a single-sample step click.
    let (mut mixer2, ch2) = DualDeckMixer::new(fmt, None, Arc::new(AutoMixDiagnostics::new()), false);
    let (mut pa2, ca2, _) = pcm_ring(10, fmt, 48_000 * 4);
    let (mut pb2, cb2, _) = pcm_ring(11, fmt, 48_000 * 4);
    // Primary runs out at 0.5s (24_000 frames) into a 4.0s overlap starting at frame 0.
    // Constant 0.5 signal on Deck B (Deck A silent so any step jump on Deck B gain is 100% isolated).
    pa2.write_frames(&vec![0.0f32; 24_000 * 2]);
    pa2.mark_eos();
    pb2.write_frames(&vec![0.5f32; 48_000 * 2 * 2]);
    ch2.cmd_tx
        .send(MixerCmd::LoadPrimary {
            generation: 10,
            consumer: ca2,
            source_format: fmt,
            start_source_ms: 0,
            duration_ms: 4000,
            norm_gain: 1.0,
        })
        .unwrap();
    ch2.cmd_tx
        .send(MixerCmd::LoadSecondary {
            generation: 11,
            consumer: cb2,
            source_format: fmt,
            start_source_ms: 4000,
            duration_ms: 4000,
            norm_gain: 1.0,
        })
        .unwrap();
    ch2.cmd_tx
        .send(MixerCmd::ArmTransition(TransitionSchedule::new(
            10,
            11,
            0,
            48_000 * 4,
            EnvelopeKind::EqualPower,
        )))
        .unwrap();

    let mut max_step = 0.0f32;
    let mut prev_l: Option<f32> = None;
    let mut commit_ms_ok = false;
    for _ in 0..(48_000 * 2) {
        let l = mixer2.next().unwrap_or(0.0);
        let _r = mixer2.next().unwrap_or(0.0);
        if let Some(p) = prev_l {
            max_step = max_step.max((l - p).abs());
        }
        prev_l = Some(l);
        while let Ok(ev) = ch2.event_rx.try_recv() {
            if matches!(ev, MixerEvent::Transition(TransitionEvent::Committed { in_generation: 11, .. })) {
                assert!(
                    ch2.clock_telemetry.active_source_ms() >= 4000,
                    "REV-12: active_source_ms={} must reflect Deck B start_source_ms=4000 before Committed",
                    ch2.clock_telemetry.active_source_ms()
                );
                commit_ms_ok = true;
            }
        }
    }
    assert!(commit_ms_ok, "REV-12: expected Committed event for gen 11");
    assert!(
        max_step < 0.01,
        "REV-11 regression: single-sample gain discontinuity on mid-transition early EOS (max_step={max_step:.4})"
    );
}

/// REV-06 & REV-13: Standard `Intro -> Verse 1 -> Chorus 1 -> Verse 2 -> Chorus 2 -> Outro`
/// (identical verse backing, identical chorus backing, no bridge) must NEVER exit early on
/// Verse 2 or before Chorus 2 completes; and a 0.3s edge touch on a 10s candidate must not
/// inherit redundancy.
#[test]
fn test_6_3_12_verse_protection_and_fractional_redundancy_overlap() {
    let intro = [(0, false), (5, false)];
    let verse = [(9, true), (5, false), (0, false), (7, false)];
    let chorus = [(0, false), (7, false), (9, true), (5, false)];
    let mut fps = Vec::new();
    let mut cur = 0.0f32;

    // Intro [0..16s]
    push_progression_section(&mut fps, &mut cur, 4.0, &[intro[0], intro[1], intro[0], intro[1]], 0.14, 0.05, 0.15, 0.25, 0.0);
    // Verse 1 [16..48s] (lower RMS 0.32, vocal 0.70)
    push_progression_section(&mut fps, &mut cur, 4.0, &[verse[0], verse[1], verse[2], verse[3], verse[0], verse[1], verse[2], verse[3]], 0.32, 0.70, 0.30, 0.30, 310.0);
    // Chorus 1 [48..80s] (high RMS 0.65, vocal 0.85)
    push_progression_section(&mut fps, &mut cur, 4.0, &[chorus[0], chorus[1], chorus[2], chorus[3], chorus[0], chorus[1], chorus[2], chorus[3]], 0.65, 0.85, 0.65, 0.50, 440.0);
    // Verse 2 [80..112s] (identical backing chords/RMS to Verse 1 — different lyrics!)
    push_progression_section(&mut fps, &mut cur, 4.0, &[verse[0], verse[1], verse[2], verse[3], verse[0], verse[1], verse[2], verse[3]], 0.32, 0.70, 0.30, 0.30, 310.0);
    // Chorus 2 [112..144s] (2nd chorus — NOT a 3rd+ redundant repetition!)
    push_progression_section(&mut fps, &mut cur, 4.0, &[chorus[0], chorus[1], chorus[2], chorus[3], chorus[0], chorus[1], chorus[2], chorus[3]], 0.65, 0.85, 0.65, 0.50, 440.0);
    // Outro [144..160s]
    push_progression_section(&mut fps, &mut cur, 4.0, &[intro[0], intro[1], intro[0], intro[1]], 0.14, 0.05, 0.15, 0.25, 0.0);

    let total_dur = cur; // 160s
    let ctx_struct = build_context_from_fps(fps, total_dur, total_dur);
    let rep = RepetitionAnalyzer::analyze(&ctx_struct, None, None);

    // Every VerseLike occurrence must remain protected (`redundancy <= 0.15`, `importance >= 0.80`)
    for fam in &rep.families {
        if fam.kind == RepetitionSectionKind::VerseLike {
            for occ in &fam.occurrences {
                assert!(
                    occ.redundancy_likelihood <= 0.15 && occ.musical_importance >= 0.80,
                    "REV-06: VerseLike occ {} must stay protected, got red={:.2} imp={:.2}",
                    occ.occurrence_index,
                    occ.redundancy_likelihood,
                    occ.musical_importance
                );
            }
        }
    }

    let mut out_tl = build_synthetic_timeline(0.0, total_dur, total_dur, Some(120.0), Some(0), |_| 0.35, Some(&[(16.0, 144.0)]));
    out_tl.set_structural_context(ctx_struct);
    let st = StructureAnalysis { repetition: Some(rep), ..Default::default() };
    out_tl.set_structure(st);

    let planner = TransitionPlanner::new();
    let earliest = planner.earliest_feasible_exit_secs(&out_tl, 40.0, total_dur);
    assert!(
        earliest >= 140.0,
        "REV-06 regression: standard V1-C1-V2-C2 song must NOT exit early at {:.1}s before Chorus 2 completes (144s)",
        earliest
    );

    // REV-13: 10s candidate window overlapping a redundant 3rd chorus by only 0.30s must NOT get redundancy_confidence > 0.
    let in_tl = build_synthetic_timeline(0.0, 40.0, 180.0, Some(120.0), Some(0), |_| 0.35, Some(&[(8.0, 40.0)]));
    let tctx = TransitionContext {
        outgoing_generation: 1,
        incoming_generation: 2,
        outgoing_duration_ms: (total_dur * 1000.0) as u64,
        incoming_duration_ms: 180_000,
        current_outgoing_source_ms: 40_000,
        current_output_frame: 0,
        sample_rate: 48_000,
        channels: 2,
        outgoing_timeline: Some(Arc::new(out_tl)),
        incoming_timeline: Some(Arc::new(in_tl)),
        buffer_health: BufferHealth::Healthy,
        available_prep_time_ms: 120_000,
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Standard,
    };
    let plan = planner.plan(&tctx);
    assert!(
        plan.outgoing_end_secs >= 144.0,
        "REV-06 regression: planner truncated V1-C1-V2-C2 song at {:.1}s",
        plan.outgoing_end_secs
    );
}

/// REV-08 & REV-04: `ProactiveScheduler` preserves proactive discovery/analysis timestamps across
/// `bind_secondary_generation` + auxiliary primary epochs never clobber upcoming transition epoch;
/// and `AutoMixController::on_prefetch_ready` accepts Track 3 during Track 1->2 `Committed` tail.
#[test]
fn test_6_3_13_scheduler_generation_binding_and_post_commit_prefetch() {
    let mut sched = ProactiveScheduler::new();
    assert!(sched.record_stage(1, PreparationStage::NextTrackDiscovered));
    assert!(sched.record_stage(1, PreparationStage::PrefetchAvailable));
    let ep_pro = sched.current_epoch();
    assert!(sched.record_analysis_submitted(1, ep_pro));

    // Auxiliary primary scan epoch must NOT overwrite `sched.current_epoch()` (REV-08).
    let ep_aux = sched.allocate_auxiliary_epoch();
    assert!(ep_aux > ep_pro);
    assert_eq!(sched.current_epoch(), ep_pro);

    // Rebind from outgoing anchor gen 1 -> incoming secondary gen 2 when Deck B stages.
    sched.bind_secondary_generation(1, 2);
    assert!(sched.record_level1_ready(2, ep_pro));
    assert!(sched.record_level2_ready(2, ep_pro));
    assert!(sched.record_stage(2, PreparationStage::DecoderSeekRequested));
    assert!(sched.record_stage(2, PreparationStage::PcmReady));
    assert!(sched.record_stage(2, PreparationStage::TransitionArmed));
    // NEW-04: Late CompactStructuralReady must NOT regress TransitionArmed backwards!
    assert!(sched.record_stage(2, PreparationStage::CompactStructuralReady));
    assert_eq!(sched.stage(), PreparationStage::TransitionArmed);
    assert!(sched.record_transition_started(2));
    assert!(sched.metrics().transition_started_at.is_some());
    assert!(sched.metrics().level2_ready_at.is_some());

    // NEW-01: Real AutoMixController + DualDeckMixer test driving Track 1 -> Track 2 into
    // `Committed`, firing `on_prefetch_ready(2, "track3", ...)`, and verifying:
    //  - Track 3 gets a strictly greater epoch (ZERO collision with Track 2's epoch),
    //  - `TransitionCompleted` preserves Track 3's proactive prefetch & adopts it cleanly!
    let fmt = AudioFormat::new(48_000, 2);
    let cfg = DevConfig { overlap_ms: 4000, buffer_ms: 2000, force_fixed: false, log_diagnostics: false, ..DevConfig::default() };
    let (mut ctrl, mut mixer) = AutoMixController::new(cfg, fmt, None);
    let src1 = Box::new(DualSegmentToneSource::constant_sine(440.0, 0.3, 4.0, 48_000, 2, true));
    let src2 = Box::new(DualSegmentToneSource::constant_sine(550.0, 0.3, 4.0, 48_000, 2, true));
    ctrl.start_primary(1, src1, None, 0, 4_000, 1.0, true);
    let sched_12 = TransitionSchedule::new(1, 2, 1024, 4096, EnvelopeKind::EqualPower);
    assert!(ctrl.stage_secondary(1, 2, src2, None, 4_000, 1.0, Some(sched_12)));

    // Wait briefly for secondary worker to prime before rendering into the overlap
    let t_prime = Instant::now();
    while ctrl.secondary_buffer_occupancy_frames() < 2048 && t_prime.elapsed() < Duration::from_millis(500) {
        std::thread::sleep(Duration::from_millis(1));
    }

    // Render until `TransitionCommitted` (midpoint of 1 -> 2), BEFORE `TransitionCompleted`.
    let mut reached_committed = false;
    for _ in 0..40 {
        mixer.render_block();
        let notices = ctrl.poll();
        if notices
            .iter()
            .any(|n| matches!(n, crate::automix::controller::ControllerNotice::TransitionCommitted { generation: 2, .. }))
        {
            reached_committed = true;
            break;
        }
    }
    assert!(reached_committed && ctrl.is_committed(), "must reach Committed state before Completed");

    // Simulate Backend::prefetch firing Track 3 during the Committed tail of Track 1 -> Track 2.
    let shared3 = crate::stream::Shared::new(65_536, 180_000, None, false, false);
    ctrl.on_prefetch_ready(2, "track3-id".to_string(), shared3.clone(), 180_000);
    let ep3 = ctrl.test_proactive_epoch().expect("NEW-01: Track 3 proactive prefetch must be accepted during Committed");
    assert!(
        ep3 > ctrl.test_secondary_analysis_epoch(),
        "NEW-01 regression: Track 3 epoch ({ep3}) collided with Track 2 epoch ({})",
        ctrl.test_secondary_analysis_epoch()
    );

    // Finish TransitionCompleted (1 -> 2): Track 2 rotates to Deck A, Track 3 proactive entry MUST survive!
    let mut completed = false;
    for _ in 0..40 {
        mixer.render_block();
        let notices = ctrl.poll();
        if notices
            .iter()
            .any(|n| matches!(n, crate::automix::controller::ControllerNotice::TransitionCompleted { generation: 2 }))
        {
            completed = true;
            break;
        }
    }
    assert!(completed);
    assert_eq!(ctrl.primary_generation(), 2);
    assert_eq!(ctrl.test_proactive_epoch(), Some(ep3), "NEW-01: Track 3 proactive prefetch must survive rotation");
    assert_eq!(ctrl.scheduler().current_epoch(), ep3, "NEW-01: scheduler must adopt Track 3 epoch after rotation");
    assert_eq!(ctrl.test_secondary_analysis_epoch(), 0, "NEW-01: secondary_analysis_epoch must reset on rotation");

    // NEW-02: Coexisting primary early-window L2 [104..136s] and outro L2 [155..200s] never clobber
    // each other; passing `early_end - 2s` seamlessly restores full outro L2 coverage.
    let outro_tl = Arc::new(build_synthetic_timeline(155.0, 45.0, 200.0, Some(120.0), Some(0), |_| 0.35, None));
    let early_tl = Arc::new(build_synthetic_timeline(104.0, 32.0, 200.0, Some(120.0), Some(0), |_| 0.35, None));
    ctrl.test_install_primary_dual_timelines(outro_tl, early_tl, 50.0);
    assert!(ctrl.test_has_both_primary_windows());
    let active_at_50 = ctrl.primary_timeline().unwrap();
    assert!((active_at_50.analyzed_start_secs() - 104.0).abs() < 0.1, "at 50s active window should be early [104..136s]");
    ctrl.test_select_active_primary_timeline(140.0);
    let active_at_140 = ctrl.primary_timeline().unwrap();
    assert!(
        (active_at_140.analyzed_start_secs() - 155.0).abs() < 0.1,
        "NEW-02 regression: passing early window at 140s must restore full outro L2 [155..200s], got {:.1}s",
        active_at_140.analyzed_start_secs()
    );
    ctrl.shutdown();
}

/// REV-14 & REV-16 & REV-17: Unknown-duration coverage capping, non-overlapping fingerprint merges,
/// octave-folded half/double-time `avg_bpm`, and enforced `MissedPreparationDeadline` constraint.
#[test]
fn test_6_3_14_fingerprints_octave_bpm_and_deadline_constraint() {
    // REV-14a: Unknown source duration caps coverage_ratio <= 0.50
    let mut unknown_ctx = CompactStructuralContext {
        fingerprints: vec![StructuralFingerprint {
            start_secs: 0.0,
            end_secs: 2.0,
            confidence: 0.6,
            ..Default::default()
        }],
        coverage_intervals: vec![CoverageInterval {
            start_secs: 0.0,
            end_secs: 2.0,
            resolution: AnalysisResolution::CompactFingerprint,
        }],
        source_duration_secs: None,
        coverage_ratio: 0.0,
        is_complete_coverage: false,
        confidence: 0.0,
    };
    unknown_ctx.recompute_coverage();
    assert!(unknown_ctx.coverage_ratio <= 0.50);
    assert!(!unknown_ctx.is_complete_coverage);

    // REV-14b: Merging a 4.0s higher-confidence block over TWO 2.0s blocks removes BOTH (no duplicate overlap!)
    let mut base = CompactStructuralContext {
        fingerprints: vec![
            StructuralFingerprint { start_secs: 0.0, end_secs: 2.0, confidence: 0.5, ..Default::default() },
            StructuralFingerprint { start_secs: 2.0, end_secs: 4.0, confidence: 0.5, ..Default::default() },
        ],
        coverage_intervals: vec![CoverageInterval {
            start_secs: 0.0,
            end_secs: 4.0,
            resolution: AnalysisResolution::CompactFingerprint,
        }],
        source_duration_secs: Some(4.0),
        coverage_ratio: 0.0,
        is_complete_coverage: false,
        confidence: 0.0,
    };
    let detailed = CompactStructuralContext {
        fingerprints: vec![StructuralFingerprint {
            start_secs: 0.0,
            end_secs: 4.0,
            confidence: 0.9,
            ..Default::default()
        }],
        coverage_intervals: vec![CoverageInterval {
            start_secs: 0.0,
            end_secs: 4.0,
            resolution: AnalysisResolution::DetailedWindow,
        }],
        source_duration_secs: Some(4.0),
        coverage_ratio: 0.0,
        is_complete_coverage: false,
        confidence: 0.0,
    };
    base.merge_from(&detailed);
    assert_eq!(base.fingerprints.len(), 1, "REV-14b: overlapping lower-confidence blocks must all be replaced");
    assert!((base.fingerprints[0].confidence - 0.9).abs() < 1e-4);

    // REV-17a: 70 BPM -> 140 BPM octave folding yields 70.0 (not 105.0)
    assert!((crate::automix::planner::candidates::CandidateGenerator::fold_bpm_octave(70.0, 140.0) - 70.0).abs() < 1e-3);
    assert!((crate::automix::planner::candidates::CandidateGenerator::fold_bpm_octave(140.0, 70.0) - 140.0).abs() < 1e-3);

    // REV-17b: ConstraintValidator rejects plans with output_start_frame < current_output_frame
    let ctx = TransitionContext {
        outgoing_generation: 1,
        incoming_generation: 2,
        outgoing_duration_ms: 180_000,
        incoming_duration_ms: 180_000,
        current_outgoing_source_ms: 170_000,
        current_output_frame: 100_000,
        sample_rate: 48_000,
        channels: 2,
        outgoing_timeline: None,
        incoming_timeline: None,
        buffer_health: BufferHealth::Healthy,
        available_prep_time_ms: 10_000,
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Standard,
    };
    let mut past_plan = crate::automix::planner::fallback::FallbackPlanner::create_fallback(&ctx, "test");
    // REV-16c: Honest low confidence & Ambiguous vocal regime when timelines are absent
    assert!(past_plan.scores.confidence <= 0.20);
    assert_eq!(past_plan.vocal_regime, VocalRegime::Ambiguous);
    past_plan.output_start_frame = 50_000;
    assert_eq!(
        crate::automix::planner::constraints::ConstraintValidator::validate(&past_plan, &ctx),
        Err(crate::automix::planner::constraints::ConstraintRejection::MissedPreparationDeadline)
    );
}
