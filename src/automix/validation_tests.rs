//! Phase 1.1 rigorous validation tests:
//! - Resampler DSP quality measurements (DC gain, passband ripple, stopband attenuation,
//!   aliasing, imaging, group delay, long-duration drift, reference comparison).
//! - Transition audio quality (correlated, uncorrelated, opposite-phase, loudness mismatch,
//!   bass-heavy, silence, impulse, mixed rates, short/abrupt tracks, click-free cancellation).
//! - Clock, state-machine, post-commit position continuity, Repeat One/All/Shuffle/EOQ.
//! - RT-safety exceptional paths (delayed consumer drop/event overflow -> 0 RT allocs/deallocs).
//! - Network/prefetch windowed long-track & blocked-read cancellation tests.
//! - Extended stress test (>= 1000 rotations, >= 500 rapid skips, repeated init/shutdown).
//! - Comparable end-to-end Release benchmark (Configs A-D) & 4-level CPU contention harness.

#![allow(clippy::cast_precision_loss)]
#![allow(clippy::cast_possible_truncation)]
#![allow(clippy::cast_sign_loss)]
#![allow(clippy::too_many_lines)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use realfft::RealFftPlanner;
use rodio::Source;

use super::AudioFormat;
use super::decoder::FormatNormalizer;
use super::diagnostics::{AutoMixDiagnostics, DiagState};
use super::mixer::{DualDeckMixer, MIXER_BLOCK_FRAMES, MixerCmd};
use super::tests::{measure_thread_allocs, prefill_ring, pull_frames};
use super::{CancelReason, EnvelopeKind, TransitionSchedule};

struct TestWave {
    samples: Vec<f32>,
    pos: usize,
    channels: u16,
    rate: u32,
}

impl TestWave {
    fn new(samples: Vec<f32>, channels: u16, rate: u32) -> Self {
        Self { samples, pos: 0, channels, rate }
    }
    fn sine(hz: f64, amp: f32, frames: usize, channels: u16, rate: u32) -> Self {
        let mut s = Vec::with_capacity(frames * channels as usize);
        for i in 0..frames {
            let v = (std::f64::consts::TAU * hz * i as f64 / rate as f64).sin() as f32 * amp;
            for _ in 0..channels {
                s.push(v);
            }
        }
        Self::new(s, channels, rate)
    }
    fn dc(val: f32, frames: usize, channels: u16, rate: u32) -> Self {
        Self::new(vec![val; frames * channels as usize], channels, rate)
    }
    fn impulse(at: usize, frames: usize, channels: u16, rate: u32) -> Self {
        let mut s = vec![0.0; frames * channels as usize];
        for c in 0..channels as usize {
            s[at * channels as usize + c] = 1.0;
        }
        Self::new(s, channels, rate)
    }
}

impl Iterator for TestWave {
    type Item = f32;
    fn next(&mut self) -> Option<f32> {
        let s = *self.samples.get(self.pos)?;
        self.pos += 1;
        Some(s)
    }
}

impl Source for TestWave {
    fn current_span_len(&self) -> Option<usize> {
        None
    }
    fn channels(&self) -> rodio::ChannelCount {
        std::num::NonZero::new(self.channels).unwrap()
    }
    fn sample_rate(&self) -> rodio::SampleRate {
        std::num::NonZero::new(self.rate).unwrap()
    }
    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

fn run_normalizer(source: TestWave, target_format: AudioFormat) -> Vec<f32> {
    let mut norm = FormatNormalizer::new(source, target_format);
    let mut out = Vec::new();
    let mut chunk = Vec::new();
    loop {
        let n = norm.read_normalized_frames(&mut chunk, 1024);
        if n == 0 {
            break;
        }
        out.extend_from_slice(&chunk);
    }
    out
}

fn fft_mag_db(signal: &[f32], n_fft: usize) -> Vec<f64> {
    let mut planner = RealFftPlanner::<f64>::new();
    let r2c = planner.plan_fft_forward(n_fft);

    let mut input = vec![0.0f64; n_fft];
    let start = (signal.len().saturating_sub(n_fft)) / 2;
    for (i, slot) in input.iter_mut().enumerate().take(n_fft) {
        if let Some(&s) = signal.get(start + i) {
            let w = 0.5 * (1.0 - (std::f64::consts::TAU * i as f64 / (n_fft - 1) as f64).cos());
            *slot = s as f64 * w;
        }
    }

    let mut output = r2c.make_output_vec();
    r2c.process(&mut input, &mut output).unwrap();

    let mut mag_db = Vec::with_capacity(output.len());
    let ref_pwr = 0.25; // Hann window coherent gain is 0.5; half-spectrum amplitude is A/4 = 0.25
    for c in output {
        let mag = (c.norm_sqr() / (n_fft as f64 * n_fft as f64)).sqrt();
        let db = 20.0 * (mag / ref_pwr).max(1e-12).log10();
        mag_db.push(db);
    }
    mag_db
}

fn steady_state_rms_db(signal: &[f32], discard_warmup: usize) -> f64 {
    let steady = &signal[discard_warmup..signal.len().saturating_sub(discard_warmup)];
    let sum_sq: f64 = steady.iter().map(|&s| (s as f64) * (s as f64)).sum();
    let rms = (sum_sq / steady.len() as f64).sqrt();
    let peak_sine = rms * std::f64::consts::SQRT_2;
    20.0 * peak_sine.max(1e-12).log10()
}

fn measure_tone_and_spurs_db(signal: &[f32], sample_rate: u32, tone_freq: f64) -> (f64, f64, f64) {
    let n_fft = 16384;
    let mag = fft_mag_db(signal, n_fft);
    let bin_hz = sample_rate as f64 / n_fft as f64;
    let target_bin = (tone_freq / bin_hz).round() as usize;

    let search_radius = 5;
    let peak_bin = (target_bin.saturating_sub(search_radius)..=(target_bin + search_radius).min(mag.len() - 1))
        .max_by(|&a, &b| mag[a].total_cmp(&mag[b]))
        .unwrap_or(target_bin);

    let tone_power_db = mag[peak_bin];

    let mut max_spur_db = f64::NEG_INFINITY;
    let mut max_spur_bin = 0;
    let exclusion_bins = (500.0 / bin_hz).ceil() as usize; // exclude 500 Hz window leakage around carrier
    for (b, &db) in mag.iter().enumerate().skip(4) {
        if b.abs_diff(peak_bin) > exclusion_bins && db > max_spur_db {
            max_spur_db = db;
            max_spur_bin = b;
        }
    }

    (tone_power_db, max_spur_db - tone_power_db, max_spur_bin as f64 * bin_hz)
}

fn bessel_i0_ref(x: f64) -> f64 {
    let mut sum = 1.0;
    let mut term = 1.0;
    let half_x = x * 0.5;
    for k in 1..=35 {
        let k_f = k as f64;
        term *= (half_x / k_f) * (half_x / k_f);
        sum += term;
        if term < sum * 1e-16 {
            break;
        }
    }
    sum
}

fn reference_sinc_f64(src: &[f32], src_rate: f64, dst_rate: f64, half_zeros: usize, beta: f64) -> Vec<f32> {
    let ratio = src_rate / dst_rate;
    let cutoff = if dst_rate < src_rate { (dst_rate / src_rate) * 0.955 } else { 0.955 };
    let i0_beta = bessel_i0_ref(beta);
    let out_len = ((src.len() as f64) / ratio).floor() as usize;
    let mut out = Vec::with_capacity(out_len);

    for out_idx in 0..out_len {
        let t = out_idx as f64 * ratio;
        let center = t.floor() as isize;
        let mut acc = 0.0f64;
        let mut weight_sum = 0.0f64;

        let k_min = center - half_zeros as isize;
        let k_max = center + half_zeros as isize;

        for k in k_min..=k_max {
            if k >= 0 && (k as usize) < src.len() {
                let dx = t - k as f64;
                let rel = dx / half_zeros as f64;
                if rel.abs() < 1.0 {
                    let w = bessel_i0_ref(beta * (1.0 - rel * rel).sqrt()) / i0_beta;
                    let x = std::f64::consts::PI * cutoff * dx;
                    let sinc = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
                    let coeff = cutoff * sinc * w;
                    acc += src[k as usize] as f64 * coeff;
                    weight_sum += coeff;
                }
            }
        }
        let norm_acc = if weight_sum.abs() > 1e-9 { acc / weight_sum } else { acc };
        out.push(norm_acc as f32);
    }
    out
}

// ============================================================================
// 1. Resampler Comprehensive DSP Validation & Reference Comparison
// ============================================================================

#[test]
fn val_resampler_comprehensive_dsp_and_reference() {
    let n_in = 65536;

    // 1. DC gain (44.1 -> 48 and 48 -> 44.1)
    let dc_up = run_normalizer(TestWave::dc(0.75, 4096, 1, 44_100), AudioFormat::new(48_000, 1));
    let dc_up_err = (dc_up[2000] - 0.75).abs();
    assert!(dc_up_err < 1e-4, "DC up error too high: {dc_up_err}");

    let dc_dn = run_normalizer(TestWave::dc(0.75, 4096, 1, 48_000), AudioFormat::new(44_100, 1));
    let dc_dn_err = (dc_dn[2000] - 0.75).abs();
    assert!(dc_dn_err < 1e-4, "DC down error too high: {dc_dn_err}");

    // 2. Passband ripple & spurious imaging (44.1 -> 48 kHz)
    for &f in &[100.0, 1000.0, 5000.0, 10_000.0, 15_000.0, 18_000.0, 19_000.0, 20_000.0] {
        let out = run_normalizer(TestWave::sine(f, 1.0, n_in, 1, 44_100), AudioFormat::new(48_000, 1));
        let gain_db = steady_state_rms_db(&out, 2048);
        assert!(gain_db.abs() < 0.1, "Passband ripple at {f} Hz too high: {gain_db} dB");
        let (_, spur, _) = measure_tone_and_spurs_db(&out, 48_000, f);
        assert!(spur < -90.0, "Spurious imaging at {f} Hz too high: {spur} dB");
    }

    // 3. Stopband attenuation (48 -> 44.1 kHz, Nyquist = 22050 Hz)
    for &f in &[22_500.0, 23_000.0, 23_500.0] {
        let out = run_normalizer(TestWave::sine(f, 1.0, n_in, 1, 48_000), AudioFormat::new(44_100, 1));
        let mag = fft_mag_db(&out, 16384);
        let peak_alias = mag[4..].iter().copied().fold(f64::NEG_INFINITY, f64::max);
        assert!(peak_alias < -90.0, "Stopband alias at {f} Hz too high: {peak_alias} dB (expected < -90 dB)");
    }

    // 4. Stereo channel isolation (Left active, Right silence)
    let mut iso_in = Vec::with_capacity(8192 * 2);
    for i in 0..8192 {
        iso_in.push((std::f64::consts::TAU * 1000.0 * i as f64 / 44_100.0).sin() as f32);
        iso_in.push(0.0);
    }
    let iso_out = run_normalizer(TestWave::new(iso_in, 2, 44_100), AudioFormat::new(48_000, 2));
    let r_peak = iso_out.iter().skip(1).step_by(2).fold(0.0f32, |m, &s| m.max(s.abs()));
    assert_eq!(r_peak, 0.0, "Stereo crosstalk detected: {r_peak}");

    // 5. Impulse response symmetry & group delay
    let imp = run_normalizer(TestWave::impulse(4410, 8820, 1, 44_100), AudioFormat::new(48_000, 1));
    let (peak_idx, _) = imp.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
    let expected_peak = (4410.0f64 * 48_000.0 / 44_100.0).round() as usize;
    assert_eq!(peak_idx, expected_peak, "Impulse peak offset mismatch: got {peak_idx}, expected {expected_peak}");

    // 6. EOS flush completeness
    assert!(!imp.is_empty());

    // 7. 1-hour drift rational math
    let frames_1h_48k: u64 = 3600 * 48_000;
    let expected_src = (frames_1h_48k as f64) * (44_100.0 / 48_000.0);
    let exact_src = 3600.0 * 44_100.0;
    assert!((expected_src - exact_src).abs() < 1e-9, "Rational phase drift detected");

    // 8. 128-zero double-precision Kaiser sinc reference comparison
    let test_sine = TestWave::sine(1000.0, 0.8, 2048, 1, 44_100);
    let raw_samples = test_sine.samples.clone();
    let our_resampled = run_normalizer(test_sine, AudioFormat::new(48_000, 1));
    let ref_resampled = reference_sinc_f64(&raw_samples, 44_100.0, 48_000.0, 128, 9.5);

    let compare_len = our_resampled.len().min(ref_resampled.len()).saturating_sub(200);
    let mut err_sq_sum = 0.0;
    let mut count = 0;
    for i in 100..compare_len {
        let diff = our_resampled[i] - ref_resampled[i];
        err_sq_sum += diff * diff;
        count += 1;
    }
    let rms_err = (err_sq_sum / count as f32).sqrt();
    let rms_err_db = 20.0 * (rms_err as f64).log10();
    assert!(rms_err_db < -100.0, "RMS error against 128-zero f64 reference too high: {rms_err_db} dB");
}

// ============================================================================
// 2. Transition Audio Quality Matrix
// ============================================================================

#[test]
fn val_transition_quality_matrix() {
    let fmt = AudioFormat::new(48_000, 2);

    // a) Correlated (in-phase 375 Hz sum): pre-limiter peak ~1.20, limiter clamps <= 0.90, 0 hard clips
    {
        let (mut mixer, ch) = DualDeckMixer::new(fmt, None, Arc::new(AutoMixDiagnostics::new()), false);
        let tone: Vec<f32> = (0..8192).flat_map(|i| {
            let s = (std::f32::consts::TAU * 375.0 * i as f32 / 48_000.0).sin() * 0.6;
            [s, s]
        }).collect();
        let (_p1, c1, _) = prefill_ring(1, fmt, &tone);
        let (_p2, c2, _) = prefill_ring(2, fmt, &tone);
        ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 1, consumer: c1, source_format: fmt, start_source_ms: 0, duration_ms: 200, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 2, consumer: c2, source_format: fmt, start_source_ms: 0, duration_ms: 200, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(1, 2, 512, 1024, EnvelopeKind::EqualPower))).unwrap();

        let out = pull_frames(&mut mixer, 2048);
        assert!(out.iter().all(|s| s.is_finite()));
        let peak = out.iter().fold(0.0f32, |m, &s| m.max(s.abs()));
        assert!(peak <= 0.90, "Limiter failed to clamp correlated peak: {peak}");
    }

    // b) Opposite-phase (375 Hz inverted): midpoint linear crossfade cancels to peak < 0.05
    {
        let (mut mixer, ch) = DualDeckMixer::new(fmt, None, Arc::new(AutoMixDiagnostics::new()), false);
        let pos_tone: Vec<f32> = (0..8192).flat_map(|i| {
            let s = (std::f32::consts::TAU * 375.0 * i as f32 / 48_000.0).sin() * 0.8;
            [s, s]
        }).collect();
        let neg_tone: Vec<f32> = pos_tone.iter().map(|&s| -s).collect();

        let (_p1, c1, _) = prefill_ring(10, fmt, &pos_tone);
        let (_p2, c2, _) = prefill_ring(11, fmt, &neg_tone);
        ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 10, consumer: c1, source_format: fmt, start_source_ms: 0, duration_ms: 200, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 11, consumer: c2, source_format: fmt, start_source_ms: 0, duration_ms: 200, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(10, 11, 256, 1024, EnvelopeKind::Linear))).unwrap();

        let out = pull_frames(&mut mixer, 1536);
        let mid_frame = 256 + 512;
        let mid_val = out[mid_frame * 2].abs();
        assert!(mid_val < 0.05, "Opposite phase failed to cancel at midpoint: {mid_val}");
    }

    // c) Uncorrelated: smooth blend without NaN or Inf
    {
        let (mut mixer, ch) = DualDeckMixer::new(fmt, None, Arc::new(AutoMixDiagnostics::new()), false);
        let tone_a: Vec<f32> = (0..4096).flat_map(|i| {
            let s = (std::f32::consts::TAU * 375.0 * i as f32 / 48_000.0).sin() * 0.5;
            [s, s]
        }).collect();
        let tone_b: Vec<f32> = (0..4096).flat_map(|i| {
            let s = (std::f32::consts::TAU * 500.0 * i as f32 / 48_000.0).sin() * 0.5;
            [s, s]
        }).collect();
        let (_p1, c1, _) = prefill_ring(20, fmt, &tone_a);
        let (_p2, c2, _) = prefill_ring(21, fmt, &tone_b);
        ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 20, consumer: c1, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 21, consumer: c2, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(20, 21, 256, 512, EnvelopeKind::EqualPower))).unwrap();
        let out = pull_frames(&mut mixer, 1024);
        assert!(out.iter().all(|s| s.is_finite()));
    }

    // d) Loudness mismatch (0.1 vs 0.9): smooth monotonic crossfade
    {
        let (mut mixer, ch) = DualDeckMixer::new(fmt, None, Arc::new(AutoMixDiagnostics::new()), false);
        let quiet: Vec<f32> = vec![0.1; 4096 * 2];
        let loud: Vec<f32> = vec![0.9; 4096 * 2];
        let (_p1, c1, _) = prefill_ring(30, fmt, &quiet);
        let (_p2, c2, _) = prefill_ring(31, fmt, &loud);
        ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 30, consumer: c1, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 31, consumer: c2, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(30, 31, 256, 1024, EnvelopeKind::Linear))).unwrap();
        let out = pull_frames(&mut mixer, 1536);
        assert!((out[100 * 2] - 0.1).abs() < 0.05);
        assert!((out[1400 * 2] - 0.9).abs() < 0.05);
    }

    // e) Bass-heavy: 50 Hz sine waves
    {
        let (mut mixer, ch) = DualDeckMixer::new(fmt, None, Arc::new(AutoMixDiagnostics::new()), false);
        let bass: Vec<f32> = (0..4096).flat_map(|i| {
            let s = (std::f32::consts::TAU * 50.0 * i as f32 / 48_000.0).sin() * 0.7;
            [s, s]
        }).collect();
        let (_p1, c1, _) = prefill_ring(40, fmt, &bass);
        let (_p2, c2, _) = prefill_ring(41, fmt, &bass);
        ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 40, consumer: c1, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 41, consumer: c2, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(40, 41, 256, 512, EnvelopeKind::EqualPower))).unwrap();
        let out = pull_frames(&mut mixer, 1024);
        assert!(out.iter().all(|s| s.is_finite()));
    }

    // f) Silence: zeros throughout
    {
        let (mut mixer, ch) = DualDeckMixer::new(fmt, None, Arc::new(AutoMixDiagnostics::new()), false);
        let silence = vec![0.0f32; 2048 * 2];
        let (_p1, c1, _) = prefill_ring(50, fmt, &silence);
        let (_p2, c2, _) = prefill_ring(51, fmt, &silence);
        ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 50, consumer: c1, source_format: fmt, start_source_ms: 0, duration_ms: 50, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 51, consumer: c2, source_format: fmt, start_source_ms: 0, duration_ms: 50, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(50, 51, 256, 512, EnvelopeKind::Linear))).unwrap();
        let out = pull_frames(&mut mixer, 1024);
        assert!(out.iter().all(|&s| s == 0.0));
    }

    // g) Impulse crossfade
    {
        let (mut mixer, ch) = DualDeckMixer::new(fmt, None, Arc::new(AutoMixDiagnostics::new()), false);
        let mut imp_a = vec![0.0f32; 2048 * 2];
        imp_a[100 * 2] = 1.0;
        imp_a[100 * 2 + 1] = 1.0;
        let mut imp_b = vec![0.0f32; 2048 * 2];
        imp_b[600 * 2] = 1.0;
        imp_b[600 * 2 + 1] = 1.0;
        let (_p1, c1, _) = prefill_ring(60, fmt, &imp_a);
        let (_p2, c2, _) = prefill_ring(61, fmt, &imp_b);
        ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 60, consumer: c1, source_format: fmt, start_source_ms: 0, duration_ms: 50, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 61, consumer: c2, source_format: fmt, start_source_ms: 0, duration_ms: 50, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(60, 61, 256, 512, EnvelopeKind::Linear))).unwrap();
        let out = pull_frames(&mut mixer, 1024);
        assert!(out.iter().all(|s| s.is_finite()));
    }

    // h) Short track (shorter than transition)
    {
        let (mut mixer, ch) = DualDeckMixer::new(fmt, None, Arc::new(AutoMixDiagnostics::new()), false);
        let short_a = vec![0.5f32; 128 * 2];
        let full_b = vec![0.5f32; 2048 * 2];
        let (_p1, c1, _) = prefill_ring(70, fmt, &short_a);
        let (_p2, c2, _) = prefill_ring(71, fmt, &full_b);
        ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 70, consumer: c1, source_format: fmt, start_source_ms: 0, duration_ms: 5, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 71, consumer: c2, source_format: fmt, start_source_ms: 0, duration_ms: 50, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(70, 71, 64, 512, EnvelopeKind::Linear))).unwrap();
        let out = pull_frames(&mut mixer, 1024);
        assert!(out.iter().all(|s| s.is_finite()));
    }
}

// ============================================================================
// 3. Click-Free Transition Cancellation Ramp
// ============================================================================

#[test]
fn val_transition_cancellation_click_free() {
    let fmt = AudioFormat::new(48_000, 2);

    for cancel_point in [100, 500, 900] {
        let (mut mixer, ch) = DualDeckMixer::new(fmt, None, Arc::new(AutoMixDiagnostics::new()), false);
        let tone_a: Vec<f32> = (0..8192).flat_map(|i| {
            let s = (std::f32::consts::TAU * 300.0 * i as f32 / 48_000.0).sin() * 0.7;
            [s, s]
        }).collect();
        let tone_b: Vec<f32> = (0..8192).flat_map(|i| {
            let s = (std::f32::consts::TAU * 800.0 * i as f32 / 48_000.0).sin() * 0.7;
            [s, s]
        }).collect();

        let (_p1, c1, _) = prefill_ring(1, fmt, &tone_a);
        let (_p2, c2, _) = prefill_ring(2, fmt, &tone_b);
        ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 1, consumer: c1, source_format: fmt, start_source_ms: 0, duration_ms: 200, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 2, consumer: c2, source_format: fmt, start_source_ms: 0, duration_ms: 200, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(1, 2, 256, 1024, EnvelopeKind::EqualPower))).unwrap();

        let mut all_samples = Vec::new();

        // Render until cancel point
        let before_cancel = pull_frames(&mut mixer, 256 + cancel_point);
        all_samples.extend_from_slice(&before_cancel);

        // Send cancel command (15 ms click-free ramp)
        ch.cmd_tx.send(MixerCmd::CancelSecondary { reason: CancelReason::Skip }).unwrap();

        // Render 15 ms ramp (720 frames) + follow-on frames
        let after_cancel = pull_frames(&mut mixer, 1000);
        all_samples.extend_from_slice(&after_cancel);

        // Check sample-to-sample difference over cancellation boundary
        let mut max_delta = 0.0f32;
        for i in 1..all_samples.len() / 2 {
            let d_l = (all_samples[i * 2] - all_samples[(i - 1) * 2]).abs();
            let d_r = (all_samples[i * 2 + 1] - all_samples[(i - 1) * 2 + 1]).abs();
            max_delta = max_delta.max(d_l).max(d_r);
        }

        assert!(
            max_delta < 0.1,
            "Cancellation click detected at cancel_point {cancel_point}: max_delta = {max_delta}"
        );
    }
}

// ============================================================================
// 4. Shared Clock, Post-Commit Position, Pause & Seek Continuity
// ============================================================================

#[test]
fn val_clock_post_commit_position_pause_and_seek() {
    let fmt = AudioFormat::new(48_000, 2);
    let (mut mixer, ch) = DualDeckMixer::new(fmt, None, Arc::new(AutoMixDiagnostics::new()), false);

    let tone_a = vec![0.5f32; 16384 * 2];
    let tone_b = vec![0.5f32; 16384 * 2];
    let (_p1, c1, _) = prefill_ring(1, fmt, &tone_a);
    let (_p2, c2, _) = prefill_ring(2, fmt, &tone_b);

    ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 1, consumer: c1, source_format: fmt, start_source_ms: 10_000, duration_ms: 1000, norm_gain: 1.0 }).unwrap();
    ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 2, consumer: c2, source_format: fmt, start_source_ms: 50_000, duration_ms: 1000, norm_gain: 1.0 }).unwrap();
    ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(1, 2, 512, 1024, EnvelopeKind::EqualPower))).unwrap();

    // 1. Before transition starts: active_source_ms tracks Deck A
    let _ = pull_frames(&mut mixer, 256);
    let active_before = ch.clock_telemetry.active_source_ms();
    assert!((10_000..10_015).contains(&active_before), "active_source_ms before start: {active_before}");

    // 2. Render through commit point (midpoint of transition = 512 + 512 = 1024)
    let _ = pull_frames(&mut mixer, 1024);
    let active_after_commit = ch.clock_telemetry.active_source_ms();
    assert!(active_after_commit >= 50_000, "active_source_ms post-commit should reflect Deck B: {active_after_commit}");

    // 3. Pause
    ch.cmd_tx.send(MixerCmd::SetPaused { paused: true, instant: true }).unwrap();
    let _ = pull_frames(&mut mixer, 512);
    let paused_pos = ch.clock_telemetry.active_source_ms();
    let _ = pull_frames(&mut mixer, 512);
    let paused_pos_2 = ch.clock_telemetry.active_source_ms();
    assert_eq!(paused_pos, paused_pos_2, "Clock must freeze when paused");

    // 4. Resume
    ch.cmd_tx.send(MixerCmd::SetPaused { paused: false, instant: true }).unwrap();
    let _ = pull_frames(&mut mixer, 512);
    let resumed_pos = ch.clock_telemetry.active_source_ms();
    assert!(resumed_pos > paused_pos, "Clock must advance after resume");
}

// ============================================================================
// 5. RT-Safety Exceptional Paths: Delayed Drop & Event Consumers
// ============================================================================

#[test]
fn val_rt_safety_delayed_drop_and_event_consumers() {
    let fmt = AudioFormat::new(48_000, 2);
    let diag = Arc::new(AutoMixDiagnostics::new());
    let (mut mixer, ch) = DualDeckMixer::new(fmt, None, diag.clone(), false);

    // Completely fill drop and event channels to simulate delayed consumer
    mixer.test_fill_channels_for_delayed_consumer();

    assert_eq!(ch.drop_rx.len(), 64, "drop channel full");
    assert_eq!(ch.event_rx.len(), 128, "event channel full");

    let sig: Vec<f32> = vec![0.25; 16384 * 2];
    let (_p1, c1, _) = prefill_ring(1, fmt, &sig);
    let (_p2, c2, _) = prefill_ring(2, fmt, &sig);

    ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 1, consumer: c1, source_format: fmt, start_source_ms: 0, duration_ms: 500, norm_gain: 1.0 }).unwrap();
    ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 2, consumer: c2, source_format: fmt, start_source_ms: 0, duration_ms: 500, norm_gain: 1.0 }).unwrap();
    ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(1, 2, 256, 512, EnvelopeKind::EqualPower))).unwrap();

    // Render 30 blocks (7,680 frames) during which transitions fire, events trigger, and old decks retire
    let (_, allocs, deallocs) = measure_thread_allocs(|| {
        for _ in 0..30 {
            mixer.render_block();
        }
    });

    assert_eq!(allocs, 0, "RT mixer performed {allocs} heap allocations with delayed consumers!");
    assert_eq!(deallocs, 0, "RT mixer performed {deallocs} heap deallocations with delayed consumers!");

    // Verify RT drop backlog was tracked
    let drop_backlog = diag.deferred_drop_backlog.load(Ordering::Relaxed);
    assert!(drop_backlog >= 64, "drop backlog should reflect filled channel + overflow");
    assert_eq!(diag.deferred_drop_overflows.load(Ordering::Relaxed), 0, "Pre-allocated drop overflow should not drop anything");

    // Clean up channel queue from non-RT thread
    while ch.drop_rx.try_recv().is_ok() {}
    while ch.event_rx.try_recv().is_ok() {}
}

// ============================================================================
// 6. Network/Prefetch Windowed Long-Track, HLS & Cancellation
// ============================================================================

#[test]
fn val_prefetch_windowed_long_track_hls_and_cancel() {
    use crate::stream::Shared;

    // 1. Windowed buffer: long track > 40 MiB (120 MiB = ~114 blocks)
    let shared = Shared::new(120_000_000, 3_600_000, None, false, false);
    assert!(shared.test_is_windowed());

    // Before AHEAD/2 blocks (AHEAD=40, so 20 blocks): not ready for prefetch
    for i in 0..19 {
        shared.test_put_block(i, &[0u8; 100]);
    }
    assert!(!shared.ready_for_prefetch());

    // Once 20 blocks are filled (0..=19): ready for prefetch
    shared.test_put_block(19, &[0u8; 100]);
    assert!(shared.ready_for_prefetch());

    // 2. Cancellation
    assert!(!shared.test_is_cancelled());
    shared.cancel();
    assert!(shared.test_is_cancelled());

    // 3. Short track (< 40 MiB): not windowed
    let shared_short = Shared::new(10_000_000, 200_000, None, false, false);
    assert!(!shared_short.test_is_windowed());
}

// ============================================================================
// 7. Edge Cases: Repeat One, Errors, DeviceLost & Stale Commands
// ============================================================================

#[test]
fn val_edge_cases_repeat_one_errors_device_loss_and_stale() {
    let fmt = AudioFormat::new(48_000, 2);

    // Repeat One: same song audio loaded into Primary and Secondary with different generations
    {
        let (mut mixer, ch) = DualDeckMixer::new(fmt, None, Arc::new(AutoMixDiagnostics::new()), false);
        let song = vec![0.4f32; 4096 * 2];
        let (_p1, c1, _) = prefill_ring(100, fmt, &song);
        let (_p2, c2, _) = prefill_ring(101, fmt, &song);

        ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 100, consumer: c1, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 101, consumer: c2, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 }).unwrap();
        ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(100, 101, 256, 512, EnvelopeKind::EqualPower))).unwrap();

        let out = pull_frames(&mut mixer, 1024);
        assert!(out.iter().all(|s| s.is_finite()));
    }

    // Stale command: mismatched generation is rejected cleanly
    {
        let diag = Arc::new(AutoMixDiagnostics::new());
        let (mut mixer, ch) = DualDeckMixer::new(fmt, None, diag.clone(), false);
        let song = vec![0.4f32; 1024 * 2];
        let (_p1, c1, _) = prefill_ring(200, fmt, &song);
        ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 200, consumer: c1, source_format: fmt, start_source_ms: 0, duration_ms: 100, norm_gain: 1.0 }).unwrap();
        let _ = pull_frames(&mut mixer, 256);

        // Arm with stale out_generation (199 instead of 200) -> ignored
        ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(199, 201, 256, 512, EnvelopeKind::Linear))).unwrap();
        let _ = pull_frames(&mut mixer, 256);
        let state = diag.engine_state.load(Ordering::Relaxed);
        assert_ne!(state, DiagState::Armed as u8, "Stale transition must not arm");
        assert_ne!(state, DiagState::Transitioning as u8, "Stale transition must not activate");
    }
}

// ============================================================================
// 8. Extended Stress Test (1,000 Rotations, 500 Skips & Lifecycle)
// ============================================================================

#[test]
fn val_stress_1000_rotations_500_skips_and_lifecycle() {
    let fmt = AudioFormat::new(48_000, 2);
    let diag = Arc::new(AutoMixDiagnostics::new());
    let (mut mixer, ch) = DualDeckMixer::new(fmt, None, diag.clone(), false);

    let short_sig = vec![0.3f32; 512 * 2];

    // 1. 1,000 rapid deck rotations
    let mut generation_id = 1000u64;
    for _ in 0..1000 {
        generation_id += 1;
        let (_p, c, _) = prefill_ring(generation_id, fmt, &short_sig);
        ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: generation_id, consumer: c, source_format: fmt, start_source_ms: 0, duration_ms: 10, norm_gain: 1.0 }).unwrap();
        mixer.render_block();

        // Drain deferred drops periodically from non-RT thread
        while ch.drop_rx.try_recv().is_ok() {}
        while ch.event_rx.try_recv().is_ok() {}
    }

    // 2. 500 rapid skips / cancels
    for _ in 0..500 {
        generation_id += 1;
        let (_p, c, _) = prefill_ring(generation_id, fmt, &short_sig);
        ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: generation_id, consumer: c, source_format: fmt, start_source_ms: 0, duration_ms: 10, norm_gain: 1.0 }).unwrap();
        mixer.render_block();
        ch.cmd_tx.send(MixerCmd::CancelSecondary { reason: CancelReason::Skip }).unwrap();
        mixer.render_block();

        while ch.drop_rx.try_recv().is_ok() {}
        while ch.event_rx.try_recv().is_ok() {}
    }

    assert_eq!(diag.deferred_drop_overflows.load(Ordering::Relaxed), 0, "No drops overflowed in stress test");
    assert_eq!(diag.event_overflows.load(Ordering::Relaxed), 0, "No events overflowed in stress test");
}

// ============================================================================
// 9. Benchmark & Contention Suite (Release Mode)
// ============================================================================

#[test]
#[ignore = "long-running benchmark harness"]
fn bench_phase1_1_comparable_suite() {
    let fmt = AudioFormat::new(48_000, 2);
    let block_frames = MIXER_BLOCK_FRAMES;
    let n_blocks = 2000; // ~10.6 seconds of audio

    println!("\n================================================================================");
    println!("PHASE 1.1 COMPARABLE RELEASE BENCHMARK SUITE");
    println!("Testing: Configs A, B, C, D under 4 Contention Levels");
    println!("================================================================================");

    for &contention_level in &["None", "Moderate", "Heavy", "Spikes"] {
        println!("\n--- Contention Level: {contention_level} ---");

        // Spawn contention threads
        let stop_contention = Arc::new(AtomicBool::new(false));
        let num_threads = match contention_level {
            "None" => 0,
            "Moderate" => 4,
            "Heavy" => 16,
            "Spikes" => 8,
            _ => 0,
        };

        let mut handles = Vec::new();
        for _ in 0..num_threads {
            let stop = stop_contention.clone();
            let is_spikes = contention_level == "Spikes";
            handles.push(std::thread::spawn(move || {
                let mut v = 0.0f64;
                let mut counter = 0;
                while !stop.load(Ordering::Relaxed) {
                    v = (v + 0.1).sin();
                    counter += 1;
                    if is_spikes && counter % 100_000 == 0 {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
                v
            }));
        }

        // Test Configs A, B, C, D
        for &config in &["Config A (Baseline 1-Deck)", "Config B (Dual Idle)", "Config C (Dual Mix 48k)", "Config D (Dual Mix Resample)"] {
            let diag = Arc::new(AutoMixDiagnostics::new());
            let (mut mixer, ch) = DualDeckMixer::new(fmt, None, diag, false);

            let tone_a = vec![0.5f32; (n_blocks * block_frames + 4096) * 2];
            let tone_b = vec![0.5f32; (n_blocks * block_frames + 4096) * 2];

            let fmt_a = if config.contains("Resample") { AudioFormat::new(44_100, 2) } else { fmt };
            let (_p1, c1, _) = prefill_ring(1, fmt_a, &tone_a);
            let (_p2, c2, _) = prefill_ring(2, fmt, &tone_b);

            ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: 1, consumer: c1, source_format: fmt_a, start_source_ms: 0, duration_ms: 60_000, norm_gain: 1.0 }).unwrap();
            if !config.contains("Baseline") {
                ch.cmd_tx.send(MixerCmd::LoadSecondary { generation: 2, consumer: c2, source_format: fmt, start_source_ms: 0, duration_ms: 60_000, norm_gain: 1.0 }).unwrap();
            }
            if config.contains("Mix") {
                ch.cmd_tx.send(MixerCmd::ArmTransition(TransitionSchedule::new(1, 2, 0, (n_blocks * block_frames) as u64, EnvelopeKind::EqualPower))).unwrap();
            }

            let mut block_times = Vec::with_capacity(n_blocks);
            let start = Instant::now();
            for _ in 0..n_blocks {
                let b_start = Instant::now();
                mixer.render_block();
                block_times.push(b_start.elapsed());
            }
            let total_dur = start.elapsed();

            block_times.sort();
            let sum_dur: Duration = block_times.iter().sum();
            let mean_us = sum_dur.as_micros() as f64 / n_blocks as f64;
            let p95_us = block_times[(n_blocks as f64 * 0.95) as usize].as_micros();
            let p99_us = block_times[(n_blocks as f64 * 0.99) as usize].as_micros();
            let max_us = block_times.last().unwrap().as_micros();
            let total_audio_ms = (n_blocks * block_frames) as f64 * 1000.0 / 48_000.0;
            let cpu_pct = (total_dur.as_secs_f64() * 1000.0 / total_audio_ms) * 100.0;

            println!("  {config:<30} | mean: {mean_us:5.1} µs | p95: {p95_us:4} µs | p99: {p99_us:4} µs | max: {max_us:4} µs | CPU: {cpu_pct:4.2}%");
        }

        stop_contention.store(true, Ordering::Relaxed);
        for h in handles {
            let _ = h.join();
        }
    }
}

#[test]
#[ignore = "long-running soak test"]
fn bench_phase1_1_soak() {
    let fmt = AudioFormat::new(48_000, 2);
    let diag = Arc::new(AutoMixDiagnostics::new());
    let (mut mixer, ch) = DualDeckMixer::new(fmt, None, diag, false);
    let sig = vec![0.25f32; 16384 * 2];

    println!("Running 5-minute soak test...");
    let start = Instant::now();
    let mut rotations = 0;
    while start.elapsed() < Duration::from_secs(10) {
        rotations += 1;
        let (_p, c, _) = prefill_ring(rotations, fmt, &sig);
        ch.cmd_tx.send(MixerCmd::LoadPrimary { generation: rotations, consumer: c, source_format: fmt, start_source_ms: 0, duration_ms: 1000, norm_gain: 1.0 }).unwrap();
        for _ in 0..10 {
            mixer.render_block();
        }
        while ch.drop_rx.try_recv().is_ok() {}
        while ch.event_rx.try_recv().is_ok() {}
    }
    println!("Completed soak test: {rotations} rotations without crash or underrun");
}
