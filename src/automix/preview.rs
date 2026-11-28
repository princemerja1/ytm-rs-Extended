//! Developer-only local real-music analysis & offline transition preview harness (Phase 6.2 / 6.3).
//!
//! Reuses the EXACT production `CompactStructuralContext::extract_from_pcm`, `AnalysisWorker::analyze_sync`,
//! `StructureAnalyzer::update_repetition_from_context`, `TransitionPlanner`, `CandidateGenerator`, and
//! `DualDeckMixer` without introducing any future DSP (Phases 7-10).
//!
//! CLI invocation (developer-only):
//!   `ytm-rs.exe --automix-preview <outgoing_audio> <incoming_audio> <output_dir>`
//!
//! Exports:
//! - `<output_dir>/analysis_report.json` (structured analysis, Layer-A/B structural coverage, repetition families, intro importance, joint candidates, Mode C execution telemetry & source-to-output mapping)
//! - `<output_dir>/analysis_report.md` (human-readable engineering inspection report)
//! - `<output_dir>/preview_mode_a_original.wav` (gapless sequential handoff)
//! - `<output_dir>/preview_mode_b_fixed_5s.wav` (fixed 5.0s equal-power crossfade)
//! - `<output_dir>/preview_mode_c_intelligent_6_2.wav` (selected intelligent transition plan honoring nonzero entry & early exit)

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use rodio::Source;

use crate::automix::analysis::budget::{AnalysisDeadline, HardwareCategory};
use crate::automix::analysis::structure::{CompactStructuralContext, StructureAnalyzer};
use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::analysis::worker::{AnalysisJob, AnalysisLevel, AnalysisWorker};
use crate::automix::buffer::pcm_ring;
use crate::automix::diagnostics::{AutoMixDiagnostics, DiagnosticsSnapshot};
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

/// Rendered offline preview PCM plus exact per-transition `DualDeckMixer` telemetry.
struct RenderedPreview {
    pcm: Vec<f32>,
    #[allow(dead_code)]
    diagnostics: DiagnosticsSnapshot,
    output_start_frame: u64,
    output_commit_frame: u64,
    output_end_frame: u64,
    actual_overlap_secs: f32,
    simultaneous_pcm_secs: f32,
    pre_gain_non_silent_secs: f32,
    post_gain_non_silent_secs: f32,
    actual_out_exit_ms: u64,
    actual_in_entry_ms: u64,
    clip_out_start_secs: f32,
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

/// Render an offline transition preview using the EXACT production `DualDeckMixer`,
/// preserving exact outgoing/incoming source timestamps and per-transition telemetry.
#[allow(clippy::too_many_arguments)]
fn render_mixer_preview(
    out_audio: &[f32],
    in_audio: &[f32],
    format: AudioFormat,
    out_start_source_ms: u64,
    in_start_source_ms: u64,
    out_full_duration_ms: u64,
    in_full_duration_ms: u64,
    start_frame: u64,
    duration_frames: u64,
    envelope: EnvelopeKind,
) -> RenderedPreview {
    let ch = format.channels as usize;
    let out_frames = out_audio.len() / ch;
    let in_frames = in_audio.len() / ch;
    let diag = Arc::new(AutoMixDiagnostics::new());
    let (mut mixer, channels) = DualDeckMixer::new(format, None, diag.clone(), false);

    let (mut prod_a, cons_a, _) = pcm_ring(1, format, out_frames.max(2048) + 1024);
    let (mut prod_b, cons_b, _) = pcm_ring(2, format, in_frames.max(2048) + 1024);

    let _ = prod_a.write_frames(out_audio);
    prod_a.mark_eos();
    let _ = prod_b.write_frames(in_audio);
    prod_b.mark_eos();

    let out_dur_ms = out_full_duration_ms.max(out_start_source_ms + format.ms_for_frames(out_frames as u64));
    let in_dur_ms = in_full_duration_ms.max(in_start_source_ms + format.ms_for_frames(in_frames as u64));

    let _ = channels.cmd_tx.send(MixerCmd::LoadPrimary {
        generation: 1,
        consumer: cons_a,
        source_format: format,
        start_source_ms: out_start_source_ms,
        duration_ms: out_dur_ms,
        norm_gain: 1.0,
    });
    let _ = channels.cmd_tx.send(MixerCmd::LoadSecondary {
        generation: 2,
        consumer: cons_b,
        source_format: format,
        start_source_ms: in_start_source_ms,
        duration_ms: in_dur_ms,
        norm_gain: 1.0,
    });
    let sched = TransitionSchedule::new(1, 2, start_frame, duration_frames.max(1), envelope);
    let _ = channels.cmd_tx.send(MixerCmd::ArmTransition(sched));

    let min_finish_frames = (sched.end_frame as usize).saturating_add(512);
    let total_render_frames = (start_frame as usize + in_frames).max(min_finish_frames).min(out_frames + in_frames + 512);
    let mut rendered = Vec::with_capacity(total_render_frames * ch);
    for _ in 0..(total_render_frames * ch) {
        if let Some(s) = mixer.next() {
            rendered.push(s);
        } else {
            break;
        }
    }

    let snap = diag.snapshot();
    let sr = format.sample_rate.max(1) as f32;
    RenderedPreview {
        pcm: rendered,
        output_start_frame: snap.transition_start_frame,
        output_commit_frame: snap.transition_commit_frame,
        output_end_frame: snap.transition_end_frame,
        actual_overlap_secs: snap.last_transition_overlap_frames as f32 / sr,
        simultaneous_pcm_secs: snap.last_transition_both_pcm_frames as f32 / sr,
        pre_gain_non_silent_secs: snap.last_transition_pre_gain_nonsilent_frames as f32 / sr,
        post_gain_non_silent_secs: snap.last_transition_post_gain_nonsilent_frames as f32 / sr,
        actual_out_exit_ms: snap.last_actual_out_exit_ms,
        actual_in_entry_ms: snap.last_actual_in_entry_ms,
        clip_out_start_secs: out_start_source_ms as f32 / 1000.0,
        diagnostics: snap,
    }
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

/// Run the full production Layer-A + Layer-B analysis, transition planning, 3-mode offline preview render,
/// and Section 15.2 JSON + Markdown diagnostic export.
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

    // 1. Layer-A compact structural fingerprint extraction across FULL decoded audio BEFORE Layer-B merge!
    let t_ana = Instant::now();
    let compact_out = CompactStructuralContext::extract_from_pcm(
        &out_file.samples,
        out_file.channels,
        out_file.sample_rate,
        0.0,
        Some(out_file.duration_secs),
        2.0,
    );
    let compact_in = CompactStructuralContext::extract_from_pcm(
        &in_file.samples,
        in_file.channels,
        in_file.sample_rate,
        0.0,
        Some(in_file.duration_secs),
        2.0,
    );

    // 2. Slice bounded Layer-B detailed analysis windows matching live production feeder behavior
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

    let mut tl_out = AnalysisWorker::analyze_sync(AnalysisJob {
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

    let mut tl_in = AnalysisWorker::analyze_sync(AnalysisJob {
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

    // 3. Merge Layer-A full-track compact structural contexts into Layer-B timelines & refresh repetition/intro analysis
    tl_out.merge_structural_context(&compact_out);
    if let Some(merged_out) = tl_out.structural_context().cloned() {
        let mut st = tl_out.structure().cloned().unwrap_or_default();
        StructureAnalyzer::update_repetition_from_context(&mut st, &merged_out, Some(&tl_out), tl_out.vocals());
        tl_out.set_structure(st);
    }

    tl_in.merge_structural_context(&compact_in);
    if let Some(merged_in) = tl_in.structural_context().cloned() {
        let mut st = tl_in.structure().cloned().unwrap_or_default();
        StructureAnalyzer::update_repetition_from_context(&mut st, &merged_in, Some(&tl_in), tl_in.vocals());
        tl_in.set_structure(st);
    }
    let analysis_ms = t_ana.elapsed().as_secs_f64() * 1000.0;

    // 4. Plan transition from ahead of the earliest feasible musical exit (supporting early redundant-chorus exits!)
    let planner = TransitionPlanner::new();
    let earliest_exit = planner.earliest_feasible_exit_secs(&tl_out, 0.0, out_file.duration_secs);
    let plan_pos_secs = (earliest_exit - 12.0).min((out_file.duration_secs - 25.0).max(0.0)).max(0.0);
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
    let selected_plan = planner.plan(&ctx);
    let planning_ms = t_plan.elapsed().as_secs_f64() * 1000.0;

    // 5. Render 3 offline transition preview WAVs through production DualDeckMixer
    let out_norm = normalize_to_format(&out_file, render_format);
    let in_norm = normalize_to_format(&in_file, render_format);
    let ch = render_format.channels as usize;
    let rate = render_format.sample_rate as f32;
    let out_total_frames = out_norm.len() / ch;
    let in_total_frames = in_norm.len() / ch;
    let out_full_dur_ms = (out_file.duration_secs * 1000.0).round() as u64;
    let in_full_dur_ms = (in_file.duration_secs * 1000.0).round() as u64;

    // Modes A & B baseline excerpts (last 18s of A -> first 18s of B at 0:00)
    let clip_ab_start_secs = (out_file.duration_secs - 18.0).max(0.0);
    let clip_ab_start_frame = ((clip_ab_start_secs * rate).round() as usize).min(out_total_frames);
    let clip_ab_end_frame = ((out_file.duration_secs * rate).round() as usize).min(out_total_frames);
    let clip_ab_a = &out_norm[clip_ab_start_frame * ch..clip_ab_end_frame * ch];
    let clip_ab_a_frames = clip_ab_a.len() / ch;
    let clip_ab_a_start_ms = (clip_ab_start_secs * 1000.0).round() as u64;

    let clip_ab_b_frames = ((18.0 * rate).round() as usize).min(in_total_frames);
    let clip_ab_b = &in_norm[..clip_ab_b_frames * ch];

    // Mode A: Original gapless handoff (10ms micro-ramp at end of A)
    let mode_a_dur = (render_format.sample_rate as u64 / 100).max(16);
    let mode_a_start = (clip_ab_a_frames as u64).saturating_sub(mode_a_dur);
    let mode_a_res = render_mixer_preview(
        clip_ab_a,
        clip_ab_b,
        render_format,
        clip_ab_a_start_ms,
        0,
        out_full_dur_ms,
        in_full_dur_ms,
        mode_a_start,
        mode_a_dur,
        EnvelopeKind::Linear,
    );
    let wav_mode_a = out_dir.join("preview_mode_a_original.wav");
    write_pcm16_wav(&wav_mode_a, &mode_a_res.pcm, render_format.sample_rate, render_format.channels)?;

    // Mode B: Fixed 5-second equal-power crossfade
    let mode_b_dur = (5.0 * rate).round() as u64;
    let mode_b_start = (clip_ab_a_frames as u64).saturating_sub(mode_b_dur.min(clip_ab_a_frames as u64 / 2));
    let mode_b_res = render_mixer_preview(
        clip_ab_a,
        clip_ab_b,
        render_format,
        clip_ab_a_start_ms,
        0,
        out_full_dur_ms,
        in_full_dur_ms,
        mode_b_start,
        mode_b_dur.min(clip_ab_a_frames as u64),
        EnvelopeKind::EqualPower,
    );
    let wav_mode_b = out_dir.join("preview_mode_b_fixed_5s.wav");
    write_pcm16_wav(&wav_mode_b, &mode_b_res.pcm, render_format.sample_rate, render_format.channels)?;

    // Mode C: Phase 6.2/6.3 Intelligent Plan — HONORS plan.incoming_start_secs (nonzero seek) & plan.outgoing_end_secs (early exit)!
    let clip_c_a_start_secs = (selected_plan.outgoing_start_secs - 10.0)
        .max(0.0)
        .min((out_file.duration_secs - 18.0).max(0.0).min(selected_plan.outgoing_start_secs.max(0.0)));
    let clip_c_a_start_frame = ((clip_c_a_start_secs * rate).round() as usize).min(out_total_frames);
    let clip_c_a_end_secs = (selected_plan.outgoing_end_secs + 1.0).min(out_file.duration_secs);
    let clip_c_a_end_frame = ((clip_c_a_end_secs * rate).round() as usize)
        .max(clip_c_a_start_frame)
        .min(out_total_frames);
    let clip_c_a = &out_norm[clip_c_a_start_frame * ch..clip_c_a_end_frame * ch];
    let clip_c_a_frames = clip_c_a.len() / ch;
    let clip_c_a_start_ms = (clip_c_a_start_secs * 1000.0).round() as u64;

    let in_entry_secs = selected_plan
        .incoming_start_secs
        .clamp(0.0, (in_file.duration_secs - 0.1).max(0.0));
    let in_entry_frame = ((in_entry_secs * rate).round() as usize).min(in_total_frames.saturating_sub(1));
    let in_entry_ms = (in_entry_secs * 1000.0).round() as u64;
    let clip_c_b_end_frame = (in_entry_frame + (18.0 * rate).round() as usize).min(in_total_frames);
    let clip_c_b = &in_norm[in_entry_frame * ch..clip_c_b_end_frame * ch];

    let mode_c_start = (((selected_plan.outgoing_start_secs - clip_c_a_start_secs).max(0.0)) * rate).round() as u64;
    let mode_c_dur = ((selected_plan.duration_secs * rate).round() as u64).max(16);
    let mode_c_res = render_mixer_preview(
        clip_c_a,
        clip_c_b,
        render_format,
        clip_c_a_start_ms,
        in_entry_ms,
        out_full_dur_ms,
        in_full_dur_ms,
        mode_c_start.min(clip_c_a_frames as u64),
        mode_c_dur,
        selected_plan.envelope,
    );
    let wav_mode_c = out_dir.join("preview_mode_c_intelligent_6_2.wav");
    write_pcm16_wav(&wav_mode_c, &mode_c_res.pcm, render_format.sample_rate, render_format.channels)?;

    // 6. Export Section 15.2 JSON and Markdown reports with full structural & execution telemetry
    let report_json_path = out_dir.join("analysis_report.json");
    let report_md_path = out_dir.join("analysis_report.md");

    let json = build_json_report(
        outgoing_path,
        incoming_path,
        &tl_out,
        &tl_in,
        &all_candidates,
        &selected_plan,
        &ctx,
        &mode_c_res,
        render_format.sample_rate,
        analysis_ms,
        planning_ms,
    );
    std::fs::write(&report_json_path, serde_json::to_string_pretty(&json)?)?;

    let md = build_markdown_report(
        outgoing_path,
        incoming_path,
        &tl_out,
        &tl_in,
        &all_candidates,
        &selected_plan,
        &ctx,
        &mode_c_res,
        render_format.sample_rate,
        analysis_ms,
        planning_ms,
    );
    std::fs::write(&report_md_path, md)?;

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

fn summarize_structural_coverage_json(tl: &FeatureTimeline) -> serde_json::Value {
    if let Some(ctx) = tl.structural_context() {
        serde_json::json!({
            "ratio": ctx.coverage_ratio,
            "is_complete_coverage": ctx.is_complete_coverage,
            "fingerprint_count": ctx.fingerprints.len(),
            "confidence": ctx.confidence,
            "source_duration_secs": ctx.source_duration_secs,
            "memory_bytes": ctx.memory_footprint_bytes(),
            "intervals": ctx.coverage_intervals.iter().map(|iv| serde_json::json!({
                "start_secs": iv.start_secs,
                "end_secs": iv.end_secs,
                "resolution": format!("{:?}", iv.resolution),
            })).collect::<Vec<_>>(),
        })
    } else {
        serde_json::json!({
            "ratio": 0.0,
            "is_complete_coverage": false,
            "fingerprint_count": 0,
            "confidence": 0.0,
            "source_duration_secs": tl.source_duration_secs(),
            "memory_bytes": 0,
            "intervals": [],
        })
    }
}

fn summarize_repetition_families_json(tl: &FeatureTimeline) -> serde_json::Value {
    let families = tl
        .structure()
        .and_then(|s| s.repetition.as_ref())
        .map(|r| r.families.as_slice())
        .unwrap_or(&[]);

    serde_json::Value::Array(
        families
            .iter()
            .map(|fam| {
                serde_json::json!({
                    "family_id": fam.family_id,
                    "kind": format!("{:?}", fam.kind),
                    "occurrence_count": fam.occurrences.len(),
                    "similarity": fam.average_similarity,
                    "is_key_modulated": fam.is_key_modulated,
                    "representative_duration_secs": fam.representative_duration_secs,
                    "occurrences": fam.occurrences.iter().map(|o| serde_json::json!({
                        "section_id": o.section_id,
                        "occurrence_index": o.occurrence_index,
                        "known_occurrence_count": o.known_occurrence_count,
                        "start_secs": o.start_secs,
                        "end_secs": o.end_secs,
                        "redundancy": o.redundancy_likelihood,
                        "unique_content_risk": o.future_unique_content_risk,
                        "musical_importance": o.musical_importance,
                        "arrangement_lift": o.arrangement_lift,
                        "is_key_modulated": o.is_key_modulated,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect(),
    )
}

fn summarize_intro_importance_json(tl: &FeatureTimeline) -> serde_json::Value {
    if let Some(intro) = tl.structure().and_then(|s| s.repetition.as_ref()).map(|r| &r.intro_importance) {
        serde_json::json!({
            "leading_silence_secs": intro.leading_silence_secs,
            "first_meaningful_onset_secs": intro.first_meaningful_onset_secs,
            "intro_end_secs": intro.intro_end_secs,
            "importance_score": intro.importance_score,
            "confidence": intro.confidence,
            "motif_distinctiveness": intro.motif_distinctiveness,
            "harmonic_development": intro.harmonic_development,
            "structural_buildup": intro.structural_buildup,
            "low_info_redundancy": intro.low_info_redundancy,
            "recommended_entry_candidates": intro.recommended_entry_candidates.iter().map(|c| serde_json::json!({
                "timestamp_secs": c.timestamp_secs,
                "kind": c.kind.as_str(),
                "preserves_important_intro": c.preserves_important_intro,
                "confidence": c.confidence,
            })).collect::<Vec<_>>(),
        })
    } else {
        serde_json::json!({
            "leading_silence_secs": 0.0,
            "first_meaningful_onset_secs": 0.0,
            "intro_end_secs": 0.0,
            "importance_score": 0.5,
            "confidence": 0.0,
            "recommended_entry_candidates": [],
        })
    }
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
        "structural_coverage": summarize_structural_coverage_json(tl),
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
    mode_c: &RenderedPreview,
    render_sample_rate: u32,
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
                "incoming_entry_kind": c.predicted_overlap.incoming_entry_kind.as_str(),
                "duration_secs": c.duration_secs,
                "predicted_audible_overlap_secs": c.predicted_overlap.predicted_post_gain_overlap_secs,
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

    let top_joint_candidates: Vec<serde_json::Value> = candidates
        .iter()
        .take(5)
        .enumerate()
        .map(|(idx, c)| {
            let rejection = ConstraintValidator::validate(c, ctx).err().map(|e| e.as_str());
            serde_json::json!({
                "rank": idx + 1,
                "style": c.style.as_str(),
                "executable": c.is_currently_executable(),
                "rejection_reason": rejection,
                "outgoing_start_secs": c.outgoing_start_secs,
                "outgoing_exit_secs": c.outgoing_end_secs,
                "incoming_entry_secs": c.incoming_start_secs,
                "incoming_end_secs": c.incoming_end_secs,
                "incoming_entry_kind": c.predicted_overlap.incoming_entry_kind.as_str(),
                "duration_secs": c.duration_secs,
                "predicted_audible_overlap_secs": c.predicted_overlap.predicted_post_gain_overlap_secs,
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
            })
        })
        .collect();

    let out_dur_secs = ctx.outgoing_duration_ms as f32 / 1000.0;
    let planned_skipped_outro_secs = (out_dur_secs - selected.outgoing_end_secs).max(0.0);
    let planned_skipped_intro_secs = selected.incoming_start_secs.max(0.0);

    let sr = render_sample_rate.max(1) as f32;
    let commit_offset_secs = mode_c.output_commit_frame.saturating_sub(mode_c.output_start_frame) as f32 / sr;
    let end_offset_secs = mode_c.output_end_frame.saturating_sub(mode_c.output_start_frame) as f32 / sr;
    let mapped_out_start = mode_c.clip_out_start_secs + (mode_c.output_start_frame as f32 / sr);
    let mapped_out_commit = mapped_out_start + commit_offset_secs;
    let mapped_out_end = mapped_out_start + end_offset_secs;
    let mapped_in_start = mode_c.actual_in_entry_ms as f32 / 1000.0;
    let mapped_in_commit = mapped_in_start + commit_offset_secs;
    let mapped_in_end = mapped_in_start + end_offset_secs;

    let source_to_output_mapping = serde_json::json!({
        "sample_rate": render_sample_rate,
        "clip_outgoing_start_secs": mode_c.clip_out_start_secs,
        "output_start_frame": mode_c.output_start_frame,
        "output_commit_frame": mode_c.output_commit_frame,
        "output_end_frame": mode_c.output_end_frame,
        "outgoing_start_secs": mapped_out_start,
        "outgoing_commit_secs": mapped_out_commit,
        "outgoing_end_secs": mapped_out_end,
        "incoming_start_secs": mapped_in_start,
        "incoming_commit_secs": mapped_in_commit,
        "incoming_end_secs": mapped_in_end,
    });

    serde_json::json!({
        "outgoing_file": out_path.file_name().and_then(|n| n.to_str()).unwrap_or("outgoing"),
        "incoming_file": in_path.file_name().and_then(|n| n.to_str()).unwrap_or("incoming"),
        "analysis_ms": analysis_ms,
        "planning_ms": planning_ms,
        "structural_coverage_out": summarize_structural_coverage_json(tl_out),
        "structural_coverage_in": summarize_structural_coverage_json(tl_in),
        "repetition_families_out": summarize_repetition_families_json(tl_out),
        "intro_importance_in": summarize_intro_importance_json(tl_in),
        "selected_outgoing_exit_secs": selected.outgoing_end_secs,
        "selected_incoming_entry_secs": selected.incoming_start_secs,
        "planned_skipped_outro_secs": planned_skipped_outro_secs,
        "planned_skipped_intro_secs": planned_skipped_intro_secs,
        "predicted_audible_overlap_secs": selected.predicted_overlap.predicted_post_gain_overlap_secs,
        "actual_overlap_secs": mode_c.actual_overlap_secs,
        "simultaneous_pcm_secs": mode_c.simultaneous_pcm_secs,
        "pre_gain_non_silent_secs": mode_c.pre_gain_non_silent_secs,
        "post_gain_non_silent_secs": mode_c.post_gain_non_silent_secs,
        "actual_out_exit_ms": mode_c.actual_out_exit_ms,
        "actual_in_entry_ms": mode_c.actual_in_entry_ms,
        "source_to_output_mapping": source_to_output_mapping,
        "top_joint_candidates": top_joint_candidates,
        "outgoing_analysis": summarize_timeline_json(tl_out),
        "incoming_analysis": summarize_timeline_json(tl_in),
        "candidate_count": candidates.len(),
        "top_candidates": cand_json,
        "selected_plan": {
            "style": selected.style.as_str(),
            "duration_secs": selected.duration_secs,
            "outgoing_window": [selected.outgoing_start_secs, selected.outgoing_end_secs],
            "incoming_window": [selected.incoming_start_secs, selected.incoming_end_secs],
            "incoming_entry_kind": selected.predicted_overlap.incoming_entry_kind.as_str(),
            "predicted_audible_overlap_secs": selected.predicted_overlap.predicted_post_gain_overlap_secs,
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
    mode_c: &RenderedPreview,
    render_sample_rate: u32,
    analysis_ms: f64,
    planning_ms: f64,
) -> String {
    let mut md = String::with_capacity(4096);
    let out_dur_secs = ctx.outgoing_duration_ms as f32 / 1000.0;
    let planned_skipped_outro_secs = (out_dur_secs - selected.outgoing_end_secs).max(0.0);
    let planned_skipped_intro_secs = selected.incoming_start_secs.max(0.0);

    md.push_str("# YTM-RS Extended Phase 6.3 — Offline Real-Music Validation Report\n\n");
    md.push_str(&format!("- **Outgoing:** `{}` (Layer-B analyzed `{:.2}s .. {:.2}s`)\n", out_path.display(), tl_out.analyzed_start_secs(), tl_out.analyzed_end_secs()));
    md.push_str(&format!("- **Incoming:** `{}` (Layer-B analyzed `{:.2}s .. {:.2}s`)\n", in_path.display(), tl_in.analyzed_start_secs(), tl_in.analyzed_end_secs()));
    md.push_str(&format!("- **Timing:** Analysis `{:.1} ms`, Planning `{:.2} ms`\n\n", analysis_ms, planning_ms));

    // Structural Coverage (Layer A + B)
    md.push_str("## Structural Coverage (`structural_coverage`)\n\n");
    if let Some(c) = tl_out.structural_context() {
        md.push_str(&format!(
            "- **structural_coverage_out:** ratio=`{:.1}%`, complete=`{}`, fingerprints=`{}`, confidence=`{:.2}`\n",
            c.coverage_ratio * 100.0,
            c.is_complete_coverage,
            c.fingerprints.len(),
            c.confidence
        ));
    } else {
        md.push_str("- **structural_coverage_out:** unavailable\n");
    }
    if let Some(c) = tl_in.structural_context() {
        md.push_str(&format!(
            "- **structural_coverage_in:** ratio=`{:.1}%`, complete=`{}`, fingerprints=`{}`, confidence=`{:.2}`\n\n",
            c.coverage_ratio * 100.0,
            c.is_complete_coverage,
            c.fingerprints.len(),
            c.confidence
        ));
    } else {
        md.push_str("- **structural_coverage_in:** unavailable\n\n");
    }

    // Repetition Families (Outgoing)
    md.push_str("## Outgoing Repetition Families (`repetition_families_out`)\n\n");
    let fams = tl_out
        .structure()
        .and_then(|s| s.repetition.as_ref())
        .map(|r| r.families.as_slice())
        .unwrap_or(&[]);
    if fams.is_empty() {
        md.push_str("- None detected.\n\n");
    } else {
        for fam in fams {
            md.push_str(&format!(
                "- **Family {}** (`{:?}`): occurrences=`{}`, similarity=`{:.2}`, key_modulated=`{}`\n",
                fam.family_id,
                fam.kind,
                fam.occurrences.len(),
                fam.average_similarity,
                fam.is_key_modulated
            ));
            for occ in &fam.occurrences {
                md.push_str(&format!(
                    "  - Occ #{}/{}: `{:.2}s..{:.2}s` | redundancy=`{:.2}` | unique_content_risk=`{:.2}` | musical_importance=`{:.2}`\n",
                    occ.occurrence_index,
                    occ.known_occurrence_count,
                    occ.start_secs,
                    occ.end_secs,
                    occ.redundancy_likelihood,
                    occ.future_unique_content_risk,
                    occ.musical_importance
                ));
            }
        }
        md.push('\n');
    }

    // Incoming Intro Importance
    md.push_str("## Incoming Intro Importance (`intro_importance_in`)\n\n");
    if let Some(intro) = tl_in.structure().and_then(|s| s.repetition.as_ref()).map(|r| &r.intro_importance) {
        md.push_str(&format!(
            "- `leading_silence_secs`: `{:.2}s`, `first_meaningful_onset_secs`: `{:.2}s`, `importance_score`: `{:.2}`, `confidence`: `{:.2}`\n",
            intro.leading_silence_secs,
            intro.first_meaningful_onset_secs,
            intro.importance_score,
            intro.confidence
        ));
        md.push_str("- `recommended_entry_candidates`:\n");
        for cand in &intro.recommended_entry_candidates {
            md.push_str(&format!(
                "  - `{:.2}s` (`{}`) preserves_important_intro=`{}` confidence=`{:.2}`\n",
                cand.timestamp_secs,
                cand.kind.as_str(),
                cand.preserves_important_intro,
                cand.confidence
            ));
        }
        md.push('\n');
    } else {
        md.push_str("- Unavailable.\n\n");
    }

    // Selected Plan & Execution Telemetry
    md.push_str("## Selected Plan & Mode C Execution Telemetry\n\n");
    md.push_str(&format!("- `selected_outgoing_exit_secs`: `{:.2}s` (window `{:.2}s..{:.2}s`)\n", selected.outgoing_end_secs, selected.outgoing_start_secs, selected.outgoing_end_secs));
    md.push_str(&format!("- `selected_incoming_entry_secs`: `{:.2}s` (`{}`)\n", selected.incoming_start_secs, selected.predicted_overlap.incoming_entry_kind.as_str()));
    md.push_str(&format!("- `planned_skipped_outro_secs`: `{:.2}s`\n", planned_skipped_outro_secs));
    md.push_str(&format!("- `planned_skipped_intro_secs`: `{:.2}s`\n", planned_skipped_intro_secs));
    md.push_str(&format!("- `predicted_audible_overlap_secs`: `{:.2}s`\n", selected.predicted_overlap.predicted_post_gain_overlap_secs));
    md.push_str(&format!("- `actual_overlap_secs`: `{:.2}s`\n", mode_c.actual_overlap_secs));
    md.push_str(&format!("- `simultaneous_pcm_secs`: `{:.2}s`\n", mode_c.simultaneous_pcm_secs));
    md.push_str(&format!("- `pre_gain_non_silent_secs`: `{:.2}s`\n", mode_c.pre_gain_non_silent_secs));
    md.push_str(&format!("- `post_gain_non_silent_secs`: `{:.2}s`\n", mode_c.post_gain_non_silent_secs));
    md.push_str(&format!("- `actual_out_exit_ms`: `{}` ms\n", mode_c.actual_out_exit_ms));
    md.push_str(&format!("- `actual_in_entry_ms`: `{}` ms\n\n", mode_c.actual_in_entry_ms));

    // Source-to-output mapping
    let sr = render_sample_rate.max(1) as f32;
    let commit_off = mode_c.output_commit_frame.saturating_sub(mode_c.output_start_frame) as f32 / sr;
    let end_off = mode_c.output_end_frame.saturating_sub(mode_c.output_start_frame) as f32 / sr;
    let out_start_mapped = mode_c.clip_out_start_secs + (mode_c.output_start_frame as f32 / sr);
    let in_start_mapped = mode_c.actual_in_entry_ms as f32 / 1000.0;
    md.push_str("## Source-to-Output Mapping (`source_to_output_mapping`)\n\n");
    md.push_str(&format!(
        "- Output frames (`{} Hz`): start=`{}`, commit=`{}`, end=`{}`\n",
        render_sample_rate, mode_c.output_start_frame, mode_c.output_commit_frame, mode_c.output_end_frame
    ));
    md.push_str(&format!(
        "- Mapped Outgoing source: start=`{:.2}s`, commit=`{:.2}s`, end=`{:.2}s`\n",
        out_start_mapped,
        out_start_mapped + commit_off,
        out_start_mapped + end_off
    ));
    md.push_str(&format!(
        "- Mapped Incoming source: start=`{:.2}s`, commit=`{:.2}s`, end=`{:.2}s`\n\n",
        in_start_mapped,
        in_start_mapped + commit_off,
        in_start_mapped + end_off
    ));

    md.push_str("### Detailed Plan Inspection\n\n```\n");
    md.push_str(&PlannerDiagnostics::format_inspection(selected));
    md.push_str("\n```\n\n## Top Joint Candidates (`top_joint_candidates`)\n\n");
    for (i, c) in candidates.iter().take(5).enumerate() {
        let rej = ConstraintValidator::validate(c, ctx).err().map(|e| e.as_str()).unwrap_or("OK");
        md.push_str(&format!(
            "{}. [{}] style=`{}` out=`{:.2}s..{:.2}s` in=`{:.2}s..{:.2}s` (`{}`) dur=`{:.2}s` overall=`{:.2}` conf=`{:.2}`\n",
            i + 1,
            rej,
            c.style.as_str(),
            c.outgoing_start_secs,
            c.outgoing_end_secs,
            c.incoming_start_secs,
            c.incoming_end_secs,
            c.predicted_overlap.incoming_entry_kind.as_str(),
            c.duration_secs,
            c.scores.overall_score,
            c.scores.confidence
        ));
    }
    md.push_str("\n## Top Candidates (Extended)\n\n");
    for (i, c) in candidates.iter().take(10).enumerate() {
        let rej = ConstraintValidator::validate(c, ctx).err().map(|e| e.as_str()).unwrap_or("OK");
        md.push_str(&format!("{}. [{}] {}\n", i + 1, rej, PlannerDiagnostics::format_summary(c)));
    }
    md
}
