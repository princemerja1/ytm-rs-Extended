//! Developer-only local real-music analysis & offline transition preview harness (Phase 6.2).
//!
//! Reuses the EXACT production `AnalysisWorker::analyze_sync`, `TransitionPlanner`,
//! `CandidateGenerator`, and `DualDeckMixer` without introducing any future DSP (Phases 7-10).
//!
//! CLI invocation (developer-only):
//!   `ytm-rs.exe --automix-preview <outgoing_audio> <incoming_audio> <output_dir>`
//!
//! Exports:
//! - `<output_dir>/analysis_report.json` (structured analysis, candidates, scores, selected plan)
//! - `<output_dir>/analysis_report.md` (human-readable engineering inspection report)
//! - `<output_dir>/preview_mode_a_original.wav` (gapless sequential handoff)
//! - `<output_dir>/preview_mode_b_fixed_5s.wav` (fixed 5.0s equal-power crossfade)
//! - `<output_dir>/preview_mode_c_intelligent_6_2.wav` (selected Phase 6.2 transition plan)

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use rodio::Source;

use crate::automix::analysis::budget::{AnalysisDeadline, HardwareCategory};
use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::analysis::worker::{AnalysisJob, AnalysisLevel, AnalysisWorker};
use crate::automix::buffer::pcm_ring;
use crate::automix::diagnostics::AutoMixDiagnostics;
use crate::automix::mixer::{DualDeckMixer, MixerCmd};
use crate::automix::planner::candidates::CandidateGenerator;
use crate::automix::planner::constraints::ConstraintValidator;
use crate::automix::planner::context::{BufferHealth, SearchBudget, TransitionContext};
use crate::automix::planner::diagnostics::PlannerDiagnostics;
use crate::automix::planner::styles::ExecutionCapabilities;
use crate::automix::planner::types::TransitionPlan;
use crate::automix::planner::TransitionPlanner;
use crate::automix::{AudioFormat, EnvelopeKind, TransitionSchedule};

pub const CLI_FLAG: &str = "--automix-preview";

/// Decoded interleaved f32 audio buffer from a local file.
pub struct DecodedFile {
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub channels: u16,
    pub duration_secs: f32,
}

/// Summary returned by the offline preview harness.
#[derive(Debug)]
pub struct PreviewSummary {
    pub outgoing_duration_secs: f32,
    pub incoming_duration_secs: f32,
    pub analysis_ms: f64,
    pub planning_ms: f64,
    pub selected_plan: TransitionPlan,
    pub candidate_count: usize,
    pub report_json_path: std::path::PathBuf,
    pub report_md_path: std::path::PathBuf,
    pub wav_mode_a: std::path::PathBuf,
    pub wav_mode_b: std::path::PathBuf,
    pub wav_mode_c: std::path::PathBuf,
}

/// Decode a local WAV, MP3, AAC, or M4A file into interleaved f32 PCM.
pub fn decode_local_audio(path: &Path) -> Result<DecodedFile> {
    if path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("wav"))
        && let Ok(wav) = read_pcm_wav(path)
    {
        return Ok(wav);
    }

    let file = File::open(path).with_context(|| format!("failed to open audio file: {}", path.display()))?;
    let dec = rodio::Decoder::try_from(file).with_context(|| format!("failed to decode audio file: {}", path.display()))?;
    let sample_rate = dec.sample_rate().get().max(1);
    let channels = dec.channels().get().max(1);
    let samples: Vec<f32> = dec.collect();
    let frames = samples.len() / channels as usize;
    let duration_secs = frames as f32 / sample_rate as f32;
    if samples.is_empty() {
        bail!("decoded zero audio samples from {}", path.display());
    }
    Ok(DecodedFile { samples, sample_rate, channels, duration_secs })
}

/// Minimal uncompressed 16-bit PCM / 32-bit float WAV reader (zero external dependencies).
pub fn read_pcm_wav(path: &Path) -> Result<DecodedFile> {
    let mut r = BufReader::new(File::open(path)?);
    let mut hdr = [0u8; 12];
    r.read_exact(&mut hdr)?;
    if &hdr[0..4] != b"RIFF" || &hdr[8..12] != b"WAVE" {
        bail!("not a RIFF/WAVE file");
    }
    let mut channels = 0u16;
    let mut sample_rate = 0u32;
    let mut bits_per_sample = 0u16;
    let mut audio_format = 0u16;
    let mut samples = Vec::new();

    loop {
        let mut chdr = [0u8; 8];
        if r.read_exact(&mut chdr).is_err() {
            break;
        }
        let id = &chdr[0..4];
        let size = u32::from_le_bytes([chdr[4], chdr[5], chdr[6], chdr[7]]) as usize;
        if id == b"fmt " {
            let mut fmt = vec![0u8; size];
            r.read_exact(&mut fmt)?;
            if fmt.len() < 16 {
                bail!("truncated fmt chunk");
            }
            audio_format = u16::from_le_bytes([fmt[0], fmt[1]]);
            channels = u16::from_le_bytes([fmt[2], fmt[3]]);
            sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
            bits_per_sample = u16::from_le_bytes([fmt[14], fmt[15]]);
        } else if id == b"data" {
            let mut raw = vec![0u8; size];
            r.read_exact(&mut raw)?;
            if audio_format == 1 && bits_per_sample == 16 {
                samples.reserve(size / 2);
                for b in raw.chunks_exact(2) {
                    samples.push(i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0);
                }
            } else if audio_format == 3 && bits_per_sample == 32 {
                samples.reserve(size / 4);
                for b in raw.chunks_exact(4) {
                    samples.push(f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
                }
            } else {
                bail!("unsupported WAV format={audio_format}, bits={bits_per_sample}");
            }
        } else {
            let mut skip = vec![0u8; size + (size & 1)];
            let _ = r.read_exact(&mut skip);
        }
    }

    if channels == 0 || sample_rate == 0 || samples.is_empty() {
        bail!("incomplete WAV file");
    }
    let frames = samples.len() / channels as usize;
    Ok(DecodedFile {
        samples,
        sample_rate,
        channels,
        duration_secs: frames as f32 / sample_rate as f32,
    })
}

/// Write interleaved f32 samples to a 16-bit PCM WAV file.
pub fn write_pcm16_wav(path: &Path, samples: &[f32], sample_rate: u32, channels: u16) -> Result<()> {
    let mut w = BufWriter::new(File::create(path)?);
    let data_bytes = (samples.len() * 2) as u32;
    let riff_size = 36u32.saturating_add(data_bytes);
    let byte_rate = sample_rate * channels as u32 * 2;
    let block_align = channels * 2;

    w.write_all(b"RIFF")?;
    w.write_all(&riff_size.to_le_bytes())?;
    w.write_all(b"WAVE")?;
    w.write_all(b"fmt ")?;
    w.write_all(&16u32.to_le_bytes())?;
    w.write_all(&1u16.to_le_bytes())?; // PCM
    w.write_all(&channels.to_le_bytes())?;
    w.write_all(&sample_rate.to_le_bytes())?;
    w.write_all(&byte_rate.to_le_bytes())?;
    w.write_all(&block_align.to_le_bytes())?;
    w.write_all(&16u16.to_le_bytes())?;
    w.write_all(b"data")?;
    w.write_all(&data_bytes.to_le_bytes())?;

    for &s in samples {
        let clamped = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        w.write_all(&clamped.to_le_bytes())?;
    }
    w.flush()?;
    Ok(())
}

/// Render an offline transition preview using the EXACT production `DualDeckMixer`.
fn render_mixer_preview(
    out_audio: &[f32],
    in_audio: &[f32],
    format: AudioFormat,
    start_frame: u64,
    duration_frames: u64,
    envelope: EnvelopeKind,
) -> Vec<f32> {
    let ch = format.channels as usize;
    let out_frames = out_audio.len() / ch;
    let in_frames = in_audio.len() / ch;
    let diag = Arc::new(AutoMixDiagnostics::new());
    let (mut mixer, channels) = DualDeckMixer::new(format, None, diag, false);

    let (mut prod_a, cons_a, _) = pcm_ring(1, format, out_frames.max(2048) + 1024);
    let (mut prod_b, cons_b, _) = pcm_ring(2, format, in_frames.max(2048) + 1024);

    let _ = prod_a.write_frames(out_audio);
    prod_a.mark_eos();
    let _ = prod_b.write_frames(in_audio);
    prod_b.mark_eos();

    let out_dur_ms = format.ms_for_frames(out_frames as u64);
    let in_dur_ms = format.ms_for_frames(in_frames as u64);

    let _ = channels.cmd_tx.send(MixerCmd::LoadPrimary {
        generation: 1,
        consumer: cons_a,
        source_format: format,
        start_source_ms: 0,
        duration_ms: out_dur_ms,
        norm_gain: 1.0,
    });
    let _ = channels.cmd_tx.send(MixerCmd::LoadSecondary {
        generation: 2,
        consumer: cons_b,
        source_format: format,
        start_source_ms: 0,
        duration_ms: in_dur_ms,
        norm_gain: 1.0,
    });
    let sched = TransitionSchedule::new(1, 2, start_frame, duration_frames.max(1), envelope);
    let _ = channels.cmd_tx.send(MixerCmd::ArmTransition(sched));

    let total_render_frames = (start_frame as usize + in_frames).min(out_frames + in_frames);
    let mut rendered = Vec::with_capacity(total_render_frames * ch);
    for _ in 0..(total_render_frames * ch) {
        if let Some(s) = mixer.next() {
            rendered.push(s);
        } else {
            break;
        }
    }
    rendered
}

/// Resample/channel-normalize a decoded file to target `AudioFormat` for mixer preview rendering.
fn normalize_to_format(file: &DecodedFile, target: AudioFormat) -> Vec<f32> {
    let src_ch = file.channels as usize;
    let dst_ch = target.channels as usize;
    let src_frames = file.samples.len() / src_ch;
    let ratio = file.sample_rate as f64 / target.sample_rate as f64;
    let dst_frames = ((src_frames as f64) / ratio).floor() as usize;
    let mut out = Vec::with_capacity(dst_frames * dst_ch);
    for f in 0..dst_frames {
        let pos = f as f64 * ratio;
        let i0 = (pos.floor() as usize).min(src_frames.saturating_sub(1));
        let i1 = (i0 + 1).min(src_frames.saturating_sub(1));
        let frac = (pos - i0 as f64) as f32;
        for c in 0..dst_ch {
            let sc = c.min(src_ch - 1);
            let s0 = file.samples[i0 * src_ch + sc];
            let s1 = file.samples[i1 * src_ch + sc];
            out.push(s0 + (s1 - s0) * frac);
        }
    }
    out
}

/// Run the full production analysis, transition planning, diagnostic export, and 3-mode offline preview render.
pub fn run_offline_preview(
    outgoing_path: &Path,
    incoming_path: &Path,
    out_dir: &Path,
) -> Result<PreviewSummary> {
    std::fs::create_dir_all(out_dir)?;

    let out_file = decode_local_audio(outgoing_path)?;
    let in_file = decode_local_audio(incoming_path)?;
    let category = HardwareCategory::detect();
    let window_secs = category.analysis_window_secs().1;

    // Slice bounded analysis windows matching live production feeder behavior!
    let out_offset_secs = if out_file.duration_secs > window_secs + 5.0 {
        out_file.duration_secs - window_secs
    } else {
        0.0
    };
    let out_start_sample = ((out_offset_secs * out_file.sample_rate as f32) as usize) * out_file.channels as usize;
    let out_slice = out_file.samples[out_start_sample.min(out_file.samples.len())..].to_vec();

    let in_end_sample = (((window_secs.min(in_file.duration_secs)) * in_file.sample_rate as f32) as usize)
        * in_file.channels as usize;
    let in_slice = in_file.samples[..in_end_sample.min(in_file.samples.len())].to_vec();

    let t_ana = Instant::now();
    let tl_out = AnalysisWorker::analyze_sync(AnalysisJob {
        job_id: 1,
        audio_samples: out_slice,
        channels: out_file.channels,
        sample_rate: out_file.sample_rate,
        target_level: AnalysisLevel::Level2,
        deadline: AnalysisDeadline::with_duration(Duration::from_secs(30)),
        category,
        cancellation_token: Arc::new(AtomicBool::new(false)),
        source_offset_secs: out_offset_secs,
        source_duration_secs: Some(out_file.duration_secs),
    })
    .context("outgoing analysis failed")?;

    let tl_in = AnalysisWorker::analyze_sync(AnalysisJob {
        job_id: 2,
        audio_samples: in_slice,
        channels: in_file.channels,
        sample_rate: in_file.sample_rate,
        target_level: AnalysisLevel::Level2,
        deadline: AnalysisDeadline::with_duration(Duration::from_secs(30)),
        category,
        cancellation_token: Arc::new(AtomicBool::new(false)),
        source_offset_secs: 0.0,
        source_duration_secs: Some(in_file.duration_secs),
    })
    .context("incoming analysis failed")?;
    let analysis_ms = t_ana.elapsed().as_secs_f64() * 1000.0;

    // Plan transition from ~25s before end of outgoing track
    let plan_pos_secs = (out_file.duration_secs - 25.0).max(0.0);
    let render_format = AudioFormat::new(48_000, 2);
    let ctx = TransitionContext {
        outgoing_generation: 1,
        incoming_generation: 2,
        outgoing_duration_ms: (out_file.duration_secs * 1000.0).round() as u64,
        incoming_duration_ms: (in_file.duration_secs * 1000.0).round() as u64,
        current_outgoing_source_ms: (plan_pos_secs * 1000.0).round() as u64,
        current_output_frame: 0,
        sample_rate: render_format.sample_rate,
        channels: render_format.channels,
        outgoing_timeline: Some(Arc::new(tl_out.clone())),
        incoming_timeline: Some(Arc::new(tl_in.clone())),
        buffer_health: BufferHealth::Healthy,
        available_prep_time_ms: ((out_file.duration_secs - plan_pos_secs).max(0.0) * 1000.0) as u64,
        supported_capabilities: ExecutionCapabilities::phase1_5_baseline(),
        search_budget: SearchBudget::Standard,
    };

    let t_plan = Instant::now();
    let mut all_candidates = CandidateGenerator::generate_candidates(&ctx);
    all_candidates.sort_by(|a, b| b.scores.overall_score.partial_cmp(&a.scores.overall_score).unwrap_or(std::cmp::Ordering::Equal));
    let planner = TransitionPlanner::new();
    let selected_plan = planner.plan(&ctx);
    let planning_ms = t_plan.elapsed().as_secs_f64() * 1000.0;

    // Build JSON and Markdown reports
    let report_json_path = out_dir.join("analysis_report.json");
    let report_md_path = out_dir.join("analysis_report.md");

    let json = build_json_report(outgoing_path, incoming_path, &tl_out, &tl_in, &all_candidates, &selected_plan, &ctx, analysis_ms, planning_ms);
    std::fs::write(&report_json_path, serde_json::to_string_pretty(&json)?)?;

    let md = build_markdown_report(outgoing_path, incoming_path, &tl_out, &tl_in, &all_candidates, &selected_plan, &ctx, analysis_ms, planning_ms);
    std::fs::write(&report_md_path, md)?;

    // Render 3 offline transition preview WAVs around the transition excerpt (last 18s of A -> first 18s of B)
    let out_norm = normalize_to_format(&out_file, render_format);
    let in_norm = normalize_to_format(&in_file, render_format);
    let ch = render_format.channels as usize;
    let rate = render_format.sample_rate as f32;

    let clip_a_start_secs = (out_file.duration_secs - 18.0).max(0.0).min(selected_plan.outgoing_start_secs.max(0.0));
    let clip_a_start_frame = (clip_a_start_secs * rate).round() as usize;
    let clip_a_end_frame = ((out_file.duration_secs * rate).round() as usize).min(out_norm.len() / ch);
    let clip_a = &out_norm[(clip_a_start_frame * ch).min(out_norm.len())..(clip_a_end_frame * ch).min(out_norm.len())];

    let clip_b_frames = ((18.0 * rate).round() as usize).min(in_norm.len() / ch);
    let clip_b = &in_norm[..clip_b_frames * ch];
    let clip_a_frames = clip_a.len() / ch;

    // Mode A: Original gapless handoff (10ms micro-ramp at end of A)
    let mode_a_dur = (render_format.sample_rate as u64 / 100).max(16);
    let mode_a_start = (clip_a_frames as u64).saturating_sub(mode_a_dur);
    let wav_a_pcm = render_mixer_preview(clip_a, clip_b, render_format, mode_a_start, mode_a_dur, EnvelopeKind::Linear);
    let wav_mode_a = out_dir.join("preview_mode_a_original.wav");
    write_pcm16_wav(&wav_mode_a, &wav_a_pcm, render_format.sample_rate, render_format.channels)?;

    // Mode B: Fixed 5-second equal-power crossfade
    let mode_b_dur = (5.0 * rate).round() as u64;
    let mode_b_start = (clip_a_frames as u64).saturating_sub(mode_b_dur.min(clip_a_frames as u64 / 2));
    let wav_b_pcm = render_mixer_preview(clip_a, clip_b, render_format, mode_b_start, mode_b_dur.min(clip_a_frames as u64), EnvelopeKind::EqualPower);
    let wav_mode_b = out_dir.join("preview_mode_b_fixed_5s.wav");
    write_pcm16_wav(&wav_mode_b, &wav_b_pcm, render_format.sample_rate, render_format.channels)?;

    // Mode C: Phase 6.2 Intelligent Plan
    let mode_c_start = (((selected_plan.outgoing_start_secs - clip_a_start_secs).max(0.0)) * rate).round() as u64;
    let mode_c_dur = ((selected_plan.duration_secs * rate).round() as u64).max(16);
    let wav_c_pcm = render_mixer_preview(clip_a, clip_b, render_format, mode_c_start.min(clip_a_frames as u64), mode_c_dur, selected_plan.envelope);
    let wav_mode_c = out_dir.join("preview_mode_c_intelligent_6_2.wav");
    write_pcm16_wav(&wav_mode_c, &wav_c_pcm, render_format.sample_rate, render_format.channels)?;

    Ok(PreviewSummary {
        outgoing_duration_secs: out_file.duration_secs,
        incoming_duration_secs: in_file.duration_secs,
        analysis_ms,
        planning_ms,
        selected_plan,
        candidate_count: all_candidates.len(),
        report_json_path,
        report_md_path,
        wav_mode_a,
        wav_mode_b,
        wav_mode_c,
    })
}

fn summarize_timeline_json(tl: &FeatureTimeline) -> serde_json::Value {
    let rhythm = tl.rhythm().map(|r| {
        serde_json::json!({
            "primary_bpm": r.primary_bpm,
            "meter": format!("{:?}", r.meter.kind),
            "confidence": r.confidence.beat_grid_confidence,
            "beats_secs": r.beats.iter().map(|b| (b.time_secs * 1000.0).round() / 1000.0).collect::<Vec<_>>(),
            "downbeats_secs": r.downbeats.iter().map(|d| (d.time_secs * 1000.0).round() / 1000.0).collect::<Vec<_>>(),
            "phrase_boundaries_secs": r.phrase_candidates.iter().map(|p| (p.start_time_secs * 1000.0).round() / 1000.0).collect::<Vec<_>>(),
        })
    });
    let vocals = tl.vocals().map(|v| {
        serde_json::json!({
            "first_entry_secs": v.first_entry.as_ref().map(|e| e.timestamp_secs),
            "first_main_entry_secs": v.first_main_entry.as_ref().map(|e| e.timestamp_secs),
            "final_exit_secs": v.final_exit.as_ref().map(|e| e.timestamp_secs),
            "final_exit_decay_secs": v.final_exit.as_ref().map(|e| e.decay_end_secs),
            "phrase_count": v.phrases.len(),
            "phrases": v.phrases.iter().map(|p| serde_json::json!({
                "start": p.start_time_secs,
                "end": p.end_time_secs,
                "decay_end": p.decay_end_secs,
                "is_lead": p.is_lead_candidate,
                "confidence": p.confidence
            })).collect::<Vec<_>>(),
            "vocal_coverage_ratio": v.confidence.vocal_coverage_ratio,
        })
    });
    let harmony = tl.harmony().map(|h| {
        serde_json::json!({
            "global_key": h.global_key.as_ref().map(|k| k.key.as_str()),
            "camelot": h.camelot_code,
            "tuning_cents": h.tuning.offset_cents,
            "confidence": h.confidence.overall_confidence,
            "regional_keys": h.regional_keys.iter().map(|rk| serde_json::json!({
                "start": rk.start_secs,
                "end": rk.end_secs,
                "key": rk.key.key.as_str(),
                "confidence": rk.key.confidence
            })).collect::<Vec<_>>(),
            "chords": h.chords.iter().take(64).map(|c| serde_json::json!({
                "start": c.start_secs,
                "end": c.end_secs,
                "chord": c.chord.name(),
                "confidence": c.chord.confidence
            })).collect::<Vec<_>>(),
        })
    });
    let energy = tl.boundaries().map(|b| {
        serde_json::json!({
            "content_start_secs": b.content_start_secs,
            "content_end_secs": b.content_end_secs,
            "lead_in_silence_secs": b.lead_in_silence_secs,
            "lead_out_silence_secs": b.lead_out_silence_secs,
            "fade_in_secs": b.fade_in_secs,
            "fade_out_secs": b.fade_out_secs,
        })
    });
    serde_json::json!({
        "analyzed_start_secs": tl.analyzed_start_secs(),
        "analyzed_end_secs": tl.analyzed_end_secs(),
        "source_duration_secs": tl.source_duration_secs(),
        "frame_count": tl.frames().len(),
        "memory_bytes": tl.memory_footprint_bytes(),
        "rhythm": rhythm,
        "vocals": vocals,
        "harmony": harmony,
        "energy_boundaries": energy,
    })
}

#[allow(clippy::too_many_arguments)]
fn build_json_report(
    out_path: &Path,
    in_path: &Path,
    tl_out: &FeatureTimeline,
    tl_in: &FeatureTimeline,
    candidates: &[TransitionPlan],
    selected: &TransitionPlan,
    ctx: &TransitionContext,
    analysis_ms: f64,
    planning_ms: f64,
) -> serde_json::Value {
    let cand_json: Vec<serde_json::Value> = candidates
        .iter()
        .take(15)
        .map(|c| {
            let rejection = ConstraintValidator::validate(c, ctx).err().map(|e| e.as_str());
            serde_json::json!({
                "style": c.style.as_str(),
                "executable": c.is_currently_executable(),
                "rejection_reason": rejection,
                "outgoing_window": [c.outgoing_start_secs, c.outgoing_end_secs],
                "incoming_window": [c.incoming_start_secs, c.incoming_end_secs],
                "duration_secs": c.duration_secs,
                "vocal_regime": c.vocal_regime.as_str(),
                "beat_phase_error_secs": c.alignment.beat_phase_error_secs,
                "downbeat_error_secs": c.alignment.downbeat_error_secs,
                "cumulative_drift_beats": c.alignment.cumulative_drift_beats,
                "scores": {
                    "rhythm": c.scores.rhythm_score,
                    "phrase": c.scores.phrase_score,
                    "vocal": c.scores.vocal_score,
                    "harmonic": c.scores.harmonic_score,
                    "bass": c.scores.bass_score,
                    "energy": c.scores.energy_score,
                    "loudness": c.scores.loudness_score,
                    "naturalness": c.scores.naturalness_score,
                    "confidence": c.scores.confidence,
                    "overall": c.scores.overall_score,
                },
                "rationale": c.rationale,
            })
        })
        .collect();

    serde_json::json!({
        "outgoing_file": out_path.file_name().and_then(|n| n.to_str()).unwrap_or("outgoing"),
        "incoming_file": in_path.file_name().and_then(|n| n.to_str()).unwrap_or("incoming"),
        "analysis_ms": analysis_ms,
        "planning_ms": planning_ms,
        "outgoing_analysis": summarize_timeline_json(tl_out),
        "incoming_analysis": summarize_timeline_json(tl_in),
        "candidate_count": candidates.len(),
        "top_candidates": cand_json,
        "selected_plan": {
            "style": selected.style.as_str(),
            "duration_secs": selected.duration_secs,
            "outgoing_window": [selected.outgoing_start_secs, selected.outgoing_end_secs],
            "incoming_window": [selected.incoming_start_secs, selected.incoming_end_secs],
            "overall_score": selected.scores.overall_score,
            "confidence": selected.scores.confidence,
            "rationale": selected.rationale,
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn build_markdown_report(
    out_path: &Path,
    in_path: &Path,
    tl_out: &FeatureTimeline,
    tl_in: &FeatureTimeline,
    candidates: &[TransitionPlan],
    selected: &TransitionPlan,
    ctx: &TransitionContext,
    analysis_ms: f64,
    planning_ms: f64,
) -> String {
    let mut md = String::with_capacity(2048);
    md.push_str("# YTM-RS Extended Phase 6.2 — Offline Real-Music Validation Report\n\n");
    md.push_str(&format!("- **Outgoing:** `{}` (analyzed `{:.2}s .. {:.2}s`)\n", out_path.display(), tl_out.analyzed_start_secs(), tl_out.analyzed_end_secs()));
    md.push_str(&format!("- **Incoming:** `{}` (analyzed `{:.2}s .. {:.2}s`)\n", in_path.display(), tl_in.analyzed_start_secs(), tl_in.analyzed_end_secs()));
    md.push_str(&format!("- **Timing:** Analysis `{:.1} ms`, Planning `{:.2} ms`\n\n", analysis_ms, planning_ms));
    md.push_str("## Selected Plan\n\n```\n");
    md.push_str(&PlannerDiagnostics::format_inspection(selected));
    md.push_str("\n```\n\n## Top Candidates\n\n");
    for (i, c) in candidates.iter().take(10).enumerate() {
        let rej = ConstraintValidator::validate(c, ctx).err().map(|e| e.as_str()).unwrap_or("OK");
        md.push_str(&format!("{}. [{}] {}\n", i + 1, rej, PlannerDiagnostics::format_summary(c)));
    }
    md
}

