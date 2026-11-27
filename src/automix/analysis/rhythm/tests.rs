//! Comprehensive tests for native rhythmic intelligence, beat tracking, downbeats, and phrases.

use std::f32::consts::PI;

use crate::automix::analysis::energy::{EnergyBoundaries, EnergyFrame};
use crate::automix::analysis::rhythm::meter::MeterKind;
use crate::automix::analysis::rhythm::RhythmAnalyzer;
use crate::automix::analysis::stft::SpectralFeatures;
use crate::automix::analysis::timeline::{FeatureFrame, FeatureTimeline};

/// Generate synthetic rhythm PCM audio (mono, 22050 Hz) with specified BPM, meter, swing, and pattern.
fn generate_rhythmic_audio(
    bpm: f32,
    duration_secs: f32,
    sample_rate: u32,
    beats_per_bar: u32,
    swing_ratio: f32,
    has_missing_beats: bool,
) -> Vec<f32> {
    let num_samples = (sample_rate as f32 * duration_secs) as usize;
    let mut audio = vec![0.0f32; num_samples];

    let beat_period_secs = 60.0 / bpm;
    let beat_period_samples = (beat_period_secs * sample_rate as f32) as usize;

    let mut beat_idx = 0usize;
    let mut cur_sample = 0usize;

    while cur_sample < num_samples {
        let beat_in_bar = beat_idx % beats_per_bar as usize;

        // Skip beats 16..20 if testing missing beats
        let is_dropped = has_missing_beats && (16..20).contains(&beat_idx);

        if !is_dropped {
            // Downbeat (beat 0) has heavy 60 Hz kick sine burst + transient
            if beat_in_bar == 0 {
                let kick_len = (sample_rate as f32 * 0.12) as usize;
                for s in 0..kick_len.min(num_samples - cur_sample) {
                    let t = s as f32 / sample_rate as f32;
                    let decay = (-t * 25.0).exp();
                    let freq = 120.0 * (1.0 - t * 6.0).max(0.4);
                    let val = (2.0 * PI * freq * t).sin() * decay * 0.95;
                    audio[cur_sample + s] += val;
                }
            } else if beat_in_bar == 2 && beats_per_bar == 4 {
                // Secondary kick / snare on beat 3
                let kick_len = (sample_rate as f32 * 0.08) as usize;
                for s in 0..kick_len.min(num_samples - cur_sample) {
                    let t = s as f32 / sample_rate as f32;
                    let decay = (-t * 30.0).exp();
                    let freq = 90.0 * (1.0 - t * 5.0).max(0.5);
                    let val = (2.0 * PI * freq * t).sin() * decay * 0.70;
                    audio[cur_sample + s] += val;
                }
            } else {
                // Snare / high transient on other beats (beats 2 & 4 in 4/4)
                let snare_len = (sample_rate as f32 * 0.06) as usize;
                for s in 0..snare_len.min(num_samples - cur_sample) {
                    let t = s as f32 / sample_rate as f32;
                    let decay = (-t * 40.0).exp();
                    // Noise + tone
                    let noise = (((s * 1103515245 + 12345) & 0x7fff) as f32 / 32768.0) * 2.0 - 1.0;
                    let tone = (2.0 * PI * 220.0 * t).sin();
                    audio[cur_sample + s] += (noise * 0.6 + tone * 0.4) * decay * 0.60;
                }
            }

            // Hi-hat offbeat with swing
            let swing_offset = if swing_ratio > 1.0 {
                (beat_period_samples as f32 * (swing_ratio / (1.0 + swing_ratio))) as usize
            } else {
                beat_period_samples / 2
            };

            let hat_sample = cur_sample + swing_offset;
            if hat_sample < num_samples {
                let hat_len = (sample_rate as f32 * 0.02) as usize;
                for s in 0..hat_len.min(num_samples - hat_sample) {
                    let t = s as f32 / sample_rate as f32;
                    let decay = (-t * 120.0).exp();
                    let noise = (((s * 214013 + 2531011) & 0x7fff) as f32 / 32768.0) * 2.0 - 1.0;
                    audio[hat_sample + s] += noise * decay * 0.35;
                }
            }
        }

        beat_idx += 1;
        cur_sample += beat_period_samples;
    }

    // Clamp
    for s in &mut audio {
        *s = s.clamp(-1.0, 1.0);
    }

    audio
}

/// Helper to construct a synthetic FeatureTimeline and broadband novelty envelope from synthetic audio.
fn build_synthetic_timeline(
    audio: &[f32],
    sample_rate: u32,
    hop_size: usize,
) -> (FeatureTimeline, Vec<f32>) {
    let mut timeline = FeatureTimeline::new(sample_rate, hop_size);
    let hop_duration = hop_size as f32 / sample_rate as f32;
    let n_frames = audio.len() / hop_size;

    let mut frames = Vec::with_capacity(n_frames);
    let mut envelope = Vec::with_capacity(n_frames);

    let mut prev_energy = 0.0f32;

    for i in 0..n_frames {
        let start = i * hop_size;
        let end = (start + hop_size).min(audio.len());
        let slice = &audio[start..end];

        let mut sum_sq = 0.0f32;
        let mut peak = 0.0f32;
        for &s in slice {
            sum_sq += s * s;
            peak = peak.max(s.abs());
        }
        let rms = (sum_sq / slice.len().max(1) as f32).sqrt();

        // Approximate low-frequency kick presence by autocorrelation at small lag
        let mut kick_corr = 0.0f32;
        if slice.len() > 16 {
            for k in 0..slice.len() - 16 {
                kick_corr += slice[k] * slice[k + 16];
            }
            kick_corr /= (slice.len() - 16) as f32;
        }
        let bass_ratio = (kick_corr / (rms * rms + 1e-4)).clamp(0.0, 1.0);

        // Simple spectral flux approximation (energy increase)
        let flux = (rms - prev_energy).max(0.0);
        prev_energy = rms;

        let frame = FeatureFrame {
            timestamp_secs: i as f32 * hop_duration,
            frame_index: i as u32,
            rms,
            peak,
            loudness_db: if rms > 1e-5 { 20.0 * rms.log10() } else { -100.0 },
            bass_ratio,
            spectral_flux: flux,
            spectral_centroid: 1200.0,
            spectral_flatness: 0.1,
            chroma: Default::default(),
        };

        frames.push(frame);
        envelope.push(flux * 2.0 + (if bass_ratio > 0.35 { rms * 1.0 } else { rms * 0.4 }));
    }

    let duration_secs = n_frames as f32 * hop_duration;
    timeline.set_frames(frames, duration_secs);

    (timeline, envelope)
}

#[test]
fn test_tempo_exact_120_bpm() {
    let sample_rate = 22050;
    let hop_size = 512;
    let audio = generate_rhythmic_audio(120.0, 16.0, sample_rate, 4, 1.0, false);
    let (timeline, envelope) = build_synthetic_timeline(&audio, sample_rate, hop_size);

    let analyzer = RhythmAnalyzer::default();
    let rhythm = analyzer.analyze(&timeline, &envelope);

    assert!(rhythm.confidence.is_rhythmic);
    assert!((rhythm.primary_bpm - 120.0).abs() <= 1.0, "Expected ~120 BPM, got {}", rhythm.primary_bpm);
    assert!(rhythm.confidence.tempo_confidence > 0.70);
    assert!(rhythm.beats.len() >= 28, "Expected ~32 beats in 16s at 120 BPM, got {}", rhythm.beats.len());
}

#[test]
fn test_tempo_exact_128_bpm_house() {
    let sample_rate = 22050;
    let hop_size = 512;
    let audio = generate_rhythmic_audio(128.0, 15.0, sample_rate, 4, 1.0, false);
    let (timeline, envelope) = build_synthetic_timeline(&audio, sample_rate, hop_size);

    let analyzer = RhythmAnalyzer::default();
    let rhythm = analyzer.analyze(&timeline, &envelope);

    assert!(rhythm.confidence.is_rhythmic);
    assert!((rhythm.primary_bpm - 128.0).abs() <= 1.0, "Expected ~128 BPM, got {}", rhythm.primary_bpm);
}

#[test]
fn test_tempo_exact_90_bpm_hiphop() {
    let sample_rate = 22050;
    let hop_size = 512;
    let audio = generate_rhythmic_audio(90.0, 16.0, sample_rate, 4, 1.0, false);
    let (timeline, envelope) = build_synthetic_timeline(&audio, sample_rate, hop_size);

    let analyzer = RhythmAnalyzer::default();
    let rhythm = analyzer.analyze(&timeline, &envelope);

    assert!(rhythm.confidence.is_rhythmic);
    assert!((rhythm.primary_bpm - 90.0).abs() <= 1.5, "Expected ~90 BPM, got {}", rhythm.primary_bpm);
}

#[test]
fn test_tempo_exact_175_bpm_dnb() {
    let sample_rate = 22050;
    let hop_size = 512;
    let audio = generate_rhythmic_audio(175.0, 14.0, sample_rate, 4, 1.0, false);
    let (timeline, envelope) = build_synthetic_timeline(&audio, sample_rate, hop_size);

    let analyzer = RhythmAnalyzer::default();
    let rhythm = analyzer.analyze(&timeline, &envelope);

    assert!(rhythm.confidence.is_rhythmic);
    // In Drum & Bass, human perception oscillates between 175 BPM (fast tactus) and 87.5 BPM (half-time)
    let err_fast = (rhythm.primary_bpm - 175.0).abs();
    let err_half = (rhythm.primary_bpm - 87.5).abs();
    assert!(
        err_fast <= 2.0 || err_half <= 2.0,
        "Expected 175 or 87.5 BPM (half-time DnB octave), got {}",
        rhythm.primary_bpm
    );
}

#[test]
fn test_tempo_exact_60_bpm_slow() {
    let sample_rate = 22050;
    let hop_size = 512;
    let audio = generate_rhythmic_audio(60.0, 20.0, sample_rate, 4, 1.0, false);
    let (timeline, envelope) = build_synthetic_timeline(&audio, sample_rate, hop_size);

    let analyzer = RhythmAnalyzer::new(50.0, 200.0);
    let rhythm = analyzer.analyze(&timeline, &envelope);

    assert!(rhythm.confidence.is_rhythmic);
    // 60 BPM or 120 octave
    let err_base = (rhythm.primary_bpm - 60.0).abs();
    let err_octave = (rhythm.primary_bpm - 120.0).abs();
    assert!(err_base <= 1.5 || err_octave <= 1.5, "Expected 60 or 120 BPM, got {}", rhythm.primary_bpm);
}

#[test]
fn test_meter_3_4_waltz() {
    let sample_rate = 22050;
    let hop_size = 512;
    let audio = generate_rhythmic_audio(130.0, 16.0, sample_rate, 3, 1.0, false);
    let (timeline, envelope) = build_synthetic_timeline(&audio, sample_rate, hop_size);

    let analyzer = RhythmAnalyzer::default();
    let rhythm = analyzer.analyze(&timeline, &envelope);

    assert!(rhythm.confidence.is_rhythmic);
    assert_eq!(rhythm.meter.kind, MeterKind::ThreeFour);
    assert_eq!(rhythm.meter.numerator, 3);
}

#[test]
fn test_downbeat_alignment_and_bars() {
    let sample_rate = 22050;
    let hop_size = 512;
    let audio = generate_rhythmic_audio(120.0, 16.0, sample_rate, 4, 1.0, false);
    let (timeline, envelope) = build_synthetic_timeline(&audio, sample_rate, hop_size);

    let analyzer = RhythmAnalyzer::default();
    let rhythm = analyzer.analyze(&timeline, &envelope);

    assert!(!rhythm.downbeats.is_empty(), "Should have detected downbeats");
    // Verify first downbeat has bar_index 0
    assert_eq!(rhythm.downbeats[0].bar_index, 0);

    // Verify downbeat interval corresponds to 4 beats at 120 BPM (~2.0 seconds)
    if rhythm.downbeats.len() >= 2 {
        let bar_dt = rhythm.downbeats[1].time_secs - rhythm.downbeats[0].time_secs;
        assert!((bar_dt - 2.0).abs() <= 0.20, "Expected ~2.0s bar interval, got {}", bar_dt);
    }

    // Verify downbeat flag on individual beats
    let downbeat_beats: Vec<_> = rhythm.beats.iter().filter(|b| b.is_downbeat).collect();
    assert_eq!(downbeat_beats.len(), rhythm.downbeats.len());
}

#[test]
fn test_missing_beat_interpolation() {
    let sample_rate = 22050;
    let hop_size = 512;
    // Generate audio with missing beats 16..20
    let audio = generate_rhythmic_audio(120.0, 16.0, sample_rate, 4, 1.0, true);
    let (timeline, envelope) = build_synthetic_timeline(&audio, sample_rate, hop_size);

    let analyzer = RhythmAnalyzer::default();
    let rhythm = analyzer.analyze(&timeline, &envelope);

    // Should have interpolated beats with is_inferred = true
    let inferred_beats: Vec<_> = rhythm.beats.iter().filter(|b| b.is_inferred).collect();
    assert!(!inferred_beats.is_empty(), "Should have interpolated missing beats");
    for inf in inferred_beats {
        assert!(inf.confidence <= 0.60, "Inferred beat should have lower confidence");
    }
}

#[test]
fn test_swing_detection() {
    let sample_rate = 22050;
    let hop_size = 512;
    // Generate swung audio with 1.6 ratio (triplet feel)
    let audio = generate_rhythmic_audio(100.0, 16.0, sample_rate, 4, 1.6, false);
    let (timeline, envelope) = build_synthetic_timeline(&audio, sample_rate, hop_size);

    let analyzer = RhythmAnalyzer::default();
    let rhythm = analyzer.analyze(&timeline, &envelope);

    assert!(rhythm.confidence.is_rhythmic);
    assert!(rhythm.swing_ratio > 1.15, "Expected detected swing > 1.15, got {}", rhythm.swing_ratio);
}

#[test]
fn test_phrase_candidates_detection() {
    let sample_rate = 22050;
    let hop_size = 512;
    // 32 seconds = 16 bars at 120 BPM
    let audio = generate_rhythmic_audio(120.0, 32.0, sample_rate, 4, 1.0, false);
    let (timeline, envelope) = build_synthetic_timeline(&audio, sample_rate, hop_size);

    let analyzer = RhythmAnalyzer::default();
    let rhythm = analyzer.analyze(&timeline, &envelope);

    assert!(!rhythm.phrase_candidates.is_empty(), "Should have phrase candidates");
    // Verify total bars across phrases
    let total_bars: u32 = rhythm.phrase_candidates.iter().map(|p| p.bar_count).sum();
    assert!(total_bars >= 12, "Expected >= 12 bars in phrase structure, got {}", total_bars);
}

#[test]
fn test_rejection_of_silence() {
    let sample_rate = 22050;
    let hop_size = 512;
    let audio = vec![0.0f32; sample_rate as usize * 10]; // 10s pure silence
    let (timeline, envelope) = build_synthetic_timeline(&audio, sample_rate, hop_size);

    let analyzer = RhythmAnalyzer::default();
    let rhythm = analyzer.analyze(&timeline, &envelope);

    assert!(!rhythm.confidence.is_rhythmic, "Silence must be rejected");
    assert!(rhythm.confidence.rejection_reason.is_some());
    assert_eq!(rhythm.confidence.composite(), 0.0);
}

#[test]
fn test_rejection_of_flat_noise() {
    let sample_rate = 22050;
    let hop_size = 512;
    let mut audio = vec![0.0f32; sample_rate as usize * 10];
    let mut seed = 123456789u32;
    for s in &mut audio {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *s = (seed as f32 / u32::MAX as f32) * 0.1 - 0.05;
    }
    let (timeline, envelope) = build_synthetic_timeline(&audio, sample_rate, hop_size);

    let analyzer = RhythmAnalyzer::default();
    let rhythm = analyzer.analyze(&timeline, &envelope);

    assert!(!rhythm.confidence.is_rhythmic, "Unmodulated white noise must be rejected as unmetered");
}

#[test]
fn test_partial_window_analysis() {
    let sample_rate = 22050;
    let hop_size = 512;
    let audio = generate_rhythmic_audio(124.0, 20.0, sample_rate, 4, 1.0, false);
    let (full_timeline, full_envelope) = build_synthetic_timeline(&audio, sample_rate, hop_size);

    // Slice timeline to first 8 seconds (~16 beats)
    let frames_slice = full_timeline.frame_slice(0.0, 8.0).to_vec();
    let mut sliced_timeline = FeatureTimeline::new(sample_rate, hop_size);
    let sliced_duration = frames_slice.len() as f32 * full_timeline.hop_duration_secs();
    sliced_timeline.set_frames(frames_slice, sliced_duration);

    let sliced_envelope = full_envelope[0..sliced_timeline.frames().len()].to_vec();

    let analyzer = RhythmAnalyzer::default();
    let rhythm = analyzer.analyze(&sliced_timeline, &sliced_envelope);

    assert!(rhythm.confidence.is_rhythmic);
    assert!((rhythm.primary_bpm - 124.0).abs() <= 1.5, "Expected ~124 BPM on slice, got {}", rhythm.primary_bpm);
}

#[test]
fn test_beat_tracking_mir_precision_recall_and_timing_accuracy() {
    let bpm = 120.0;
    let duration_secs = 20.0;
    let sample_rate = 22050;
    let hop_size = 512;
    let audio = generate_rhythmic_audio(bpm, duration_secs, sample_rate, 4, 1.0, false);
    let (timeline, envelope) = build_synthetic_timeline(&audio, sample_rate, hop_size);

    let analyzer = RhythmAnalyzer::default();
    let rhythm = analyzer.analyze(&timeline, &envelope);

    assert!(rhythm.confidence.is_rhythmic);

    // Compute ground-truth beat timestamps
    let beat_period = 60.0 / bpm;
    let mut ground_truth = Vec::new();
    let mut t = 0.0f32;
    while t < duration_secs {
        ground_truth.push(t);
        t += beat_period;
    }

    let detected: Vec<f32> = rhythm.beats.iter().map(|b| b.time_secs).collect();
    let tolerance_secs = 0.050; // Strict 50ms window (tighter than MIREX 70ms)

    let mut matched_gt = vec![false; ground_truth.len()];
    let mut timing_errors = Vec::new();

    for &d in &detected {
        let mut best_err = f32::MAX;
        let mut best_gt = None;

        for (g_idx, &g) in ground_truth.iter().enumerate() {
            if matched_gt[g_idx] {
                continue;
            }
            let err = (d - g).abs();
            if err <= tolerance_secs && err < best_err {
                best_err = err;
                best_gt = Some(g_idx);
            }
        }

        if let Some(g_idx) = best_gt {
            matched_gt[g_idx] = true;
            timing_errors.push(best_err);
        }
    }

    let tp = timing_errors.len() as f32;
    let precision = tp / detected.len().max(1) as f32;
    let recall = tp / ground_truth.len().max(1) as f32;
    let f1 = if precision + recall > 1e-6 {
        2.0 * precision * recall / (precision + recall)
    } else {
        0.0
    };

    timing_errors.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median_error = timing_errors[timing_errors.len() / 2];
    let p95_error = timing_errors[(timing_errors.len() as f32 * 0.95) as usize];

    assert!(precision >= 0.95, "Expected precision >= 0.95, got {:.3}", precision);
    assert!(recall >= 0.95, "Expected recall >= 0.95, got {:.3}", recall);
    assert!(f1 >= 0.95, "Expected F1 >= 0.95, got {:.3}", f1);
    assert!(median_error <= 0.015, "Expected median error <= 15ms, got {:.3}s", median_error);
    assert!(p95_error <= 0.035, "Expected P95 error <= 35ms, got {:.3}s", p95_error);
}
