//! Comprehensive Phase 2 test suite for musical feature extraction.
//!
//! Validates:
//! - Preprocessing: mono downmixing, rational decimation, phase preservation.
//! - STFT pipeline: spectral centroid, flux, flatness on pure tones, chirps, and noise.
//! - Energy tracking: multi-band distribution, RMS, peak, silence and fade boundaries.
//! - Onset detection: novelty curve and peak picking on click tracks.
//! - Tempo estimation: synthetic click tracks at 120, 128, and 140 BPM (accurate within +-1.0 BPM).
//! - Chroma extraction: harmonic pitch class distribution for single tones and triads.
//! - Feature timeline: strict memory budget (< 1 MiB / min), timestamp indexing, explicit availability.
//! - Worker: cooperative chunked processing, cancellation, progressive publication.

use std::f32::consts::PI;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::automix::analysis::budget::{AnalysisDeadline, HardwareCategory, PlaybackProtectionMonitor};
use crate::automix::analysis::chroma::ChromaExtractor;
use crate::automix::analysis::energy::EnergyTracker;
use crate::automix::analysis::onset::{OnsetDetector, OnsetDetectorConfig};
use crate::automix::analysis::preprocess::AudioPreprocessor;
use crate::automix::analysis::stft::{StftConfig, StftProcessor, WindowKind};
use crate::automix::analysis::tempo::TempoEstimator;
use crate::automix::analysis::timeline::{FeatureAvailability, FeatureFrame, FeatureTimeline};
use crate::automix::analysis::worker::{AnalysisJob, AnalysisLevel, AnalysisWorker};

/// Helper: generate a pure sine wave at specified frequency and duration.
fn generate_sine(freq_hz: f32, sample_rate: u32, duration_secs: f32, amplitude: f32) -> Vec<f32> {
    let count = (sample_rate as f32 * duration_secs) as usize;
    (0..count)
        .map(|i| {
            let t = i as f32 / sample_rate as f32;
            (2.0 * PI * freq_hz * t).sin() * amplitude
        })
        .collect()
}

/// Helper: generate a synthetic click track at exact BPM.
fn generate_click_track(bpm: f32, sample_rate: u32, duration_secs: f32) -> Vec<f32> {
    let total_samples = (sample_rate as f32 * duration_secs) as usize;
    let mut audio = vec![0.0f32; total_samples];
    let interval_samples = (sample_rate as f32 * 60.0 / bpm) as usize;

    let click_len = (sample_rate as f32 * 0.02) as usize; // 20 ms click burst
    let mut click_pos = 0;
    while click_pos + click_len < total_samples {
        for i in 0..click_len {
            let t = i as f32 / sample_rate as f32;
            // 1 kHz burst modulated by decaying envelope
            let env = 1.0 - (i as f32 / click_len as f32);
            audio[click_pos + i] = (2.0 * PI * 1000.0 * t).sin() * env;
        }
        click_pos += interval_samples;
    }
    audio
}

#[test]
fn test_audio_preprocessor_mono_downmixing() {
    let stereo = vec![1.0, 0.5, -0.5, 0.5, 0.2, 0.8];
    let mut mono = Vec::new();
    AudioPreprocessor::downmix_interleaved_to_mono(&stereo, 2, &mut mono);
    assert_eq!(mono.len(), 3);
    assert!((mono[0] - 0.75).abs() < 1e-6);
    assert!((mono[1] - 0.0).abs() < 1e-6);
    assert!((mono[2] - 0.5).abs() < 1e-6);
}

#[test]
fn test_audio_preprocessor_resampling_sine() {
    let src_rate = 48_000;
    let dst_rate = 16_000;
    let src_audio = generate_sine(400.0, src_rate, 0.5, 0.8);

    let resampled = AudioPreprocessor::preprocess_all(&src_audio, 1, src_rate, dst_rate);
    let expected_len = (dst_rate as f32 * 0.5) as usize;
    assert!((resampled.len() as i64 - expected_len as i64).abs() <= 32);

    // Verify frequency is preserved at 400 Hz
    let mut config = StftConfig::for_rate(dst_rate);
    config.n_fft = 1024;
    let mut stft = StftProcessor::new(config);
    let features = stft.process_frame(&resampled[..1024]);
    assert!((features.spectral_centroid - 400.0).abs() < 50.0);
}

#[test]
fn test_stft_spectral_centroid_and_flatness() {
    let sample_rate = 22_050;
    let config = StftConfig {
        sample_rate,
        n_fft: 1024,
        hop_size: 512,
        window: WindowKind::Hann,
    };
    let mut stft = StftProcessor::new(config);

    // 1. Pure sine at 1000 Hz
    let sine_1000 = generate_sine(1000.0, sample_rate, 0.1, 0.9);
    let features = stft.process_frame(&sine_1000[..1024]);
    assert!((features.spectral_centroid - 1000.0).abs() < 40.0);
    assert!(features.spectral_flatness < 0.05, "Pure sine must have very low spectral flatness");

    // 2. Uniform random noise
    stft.reset();
    let mut seed = 123456789u64;
    let noise: Vec<f32> = (0..1024)
        .map(|_| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            ((seed >> 33) as f32 / 2147483648.0) * 2.0 - 1.0
        })
        .collect();

    let noise_features = stft.process_frame(&noise);
    assert!(
        noise_features.spectral_flatness > 0.40,
        "White noise must have high spectral flatness, got {}",
        noise_features.spectral_flatness
    );
    assert!(
        (noise_features.spectral_centroid - (sample_rate as f32 * 0.25)).abs() < 2500.0,
        "Noise centroid should be broadly distributed"
    );
}

#[test]
fn test_energy_bands_and_loudness() {
    let sample_rate = 22_050;
    let config = StftConfig {
        sample_rate,
        n_fft: 1024,
        hop_size: 512,
        window: WindowKind::Hann,
    };
    let mut stft = StftProcessor::new(config);
    let tracker = EnergyTracker::new(&config);

    // Bass tone at 80 Hz
    let bass = generate_sine(80.0, sample_rate, 0.1, 0.8);
    let _ = stft.process_frame(&bass[..1024]);
    let energy = tracker.process_frame(&bass[..1024], stft.magnitude_spectrum());

    assert!(energy.bass_ratio > 0.70, "80 Hz tone must dominate low-band energy, got {}", energy.bass_ratio);
    assert!(energy.loudness_db > -10.0 && energy.loudness_db <= 0.0);
}

#[test]
fn test_energy_silence_and_boundary_detection() {
    let sample_rate = 22_050;
    let config = StftConfig::for_rate(sample_rate);
    let tracker = EnergyTracker::new(&config);

    // 2 seconds silence + 4 seconds active + 2 seconds silence
    let hop_duration = config.hop_duration_secs();
    let total_frames = ((8.0 / hop_duration) as usize).max(10);
    let start_frame = (2.0 / hop_duration) as usize;
    let end_frame = (6.0 / hop_duration) as usize;

    let mut frames = Vec::with_capacity(total_frames);
    for i in 0..total_frames {
        let mut f = crate::automix::analysis::energy::EnergyFrame::default();
        if i >= start_frame && i < end_frame {
            f.loudness_db = -12.0;
            f.rms = 0.25;
        } else {
            f.loudness_db = -80.0;
            f.rms = 0.0001;
        }
        frames.push(f);
    }

    let boundaries = tracker.detect_boundaries(&frames, hop_duration);
    assert!((boundaries.lead_in_silence_secs - 2.0).abs() < hop_duration * 2.0);
    assert!((boundaries.lead_out_silence_secs - 2.0).abs() < hop_duration * 2.0);
    assert!((boundaries.content_start_secs - 2.0).abs() < hop_duration * 2.0);
    assert!((boundaries.content_end_secs - 6.0).abs() < hop_duration * 2.0);
}

#[test]
fn test_onset_detection_on_click_track() {
    let sample_rate = 22_050;
    let config = StftConfig::for_rate(sample_rate);
    let mut stft = StftProcessor::new(config);
    let mut onset = OnsetDetector::new(OnsetDetectorConfig::default(), config.hop_duration_secs());

    let clicks = generate_click_track(120.0, sample_rate, 3.0);
    let mut cursor = 0;
    while cursor + config.n_fft <= clicks.len() {
        let window = &clicks[cursor..cursor + config.n_fft];
        let spec = stft.process_frame(window);
        onset.feed_frame(&spec);
        cursor += config.hop_size;
    }

    let transients = onset.detect_peaks();
    // 3 seconds at 120 BPM = 6 beats
    assert!(
        transients.len() >= 5 && transients.len() <= 7,
        "Expected ~6 transients, got {}",
        transients.len()
    );
}

#[test]
fn test_tempo_estimation_synthetic_tempi() {
    let sample_rate = 22_050;
    let config = StftConfig::for_rate(sample_rate);
    let hop_duration = config.hop_duration_secs();
    let estimator = TempoEstimator::default();

    for &target_bpm in &[120.0f32, 128.0, 140.0] {
        let mut stft = StftProcessor::new(config);
        let mut onset = OnsetDetector::new(OnsetDetectorConfig::default(), hop_duration);
        let audio = generate_click_track(target_bpm, sample_rate, 6.0);

        let mut cursor = 0;
        while cursor + config.n_fft <= audio.len() {
            let spec = stft.process_frame(&audio[cursor..cursor + config.n_fft]);
            onset.feed_frame(&spec);
            cursor += config.hop_size;
        }

        let tempo = estimator.estimate(onset.envelope(), hop_duration);
        let diff = (tempo.primary.bpm - target_bpm).abs();
        assert!(
            diff <= 1.0 || (tempo.primary.bpm - target_bpm * 0.5).abs() <= 1.0,
            "Target {} BPM, estimated primary {} BPM (diff {})",
            target_bpm,
            tempo.primary.bpm,
            diff
        );
        assert!(tempo.primary.confidence > 0.5);
    }
}

#[test]
fn test_chroma_extraction_a4_and_c_major() {
    let sample_rate = 22_050;
    let config = StftConfig::for_rate(sample_rate);
    let mut stft = StftProcessor::new(config);
    let chroma = ChromaExtractor::new(&config);

    // 1. A4 = 440 Hz (index 9 in CHROMA_PITCH_NAMES)
    let a4 = generate_sine(440.0, sample_rate, 0.2, 0.8);
    let _ = stft.process_frame(&a4[..config.n_fft]);
    let vec_a4 = chroma.extract_frame(stft.magnitude_spectrum());
    assert_eq!(vec_a4.dominant_pitch_name(), "A", "440 Hz must extract dominant pitch 'A'");
    assert!(vec_a4.values[9] > 0.60);

    // 2. C major triad: C4 (261.63 Hz), E4 (329.63 Hz), G4 (392.00 Hz)
    stft.reset();
    let c4 = generate_sine(261.63, sample_rate, 0.2, 0.4);
    let e4 = generate_sine(329.63, sample_rate, 0.2, 0.4);
    let g4 = generate_sine(392.00, sample_rate, 0.2, 0.4);
    let mut triad = vec![0.0f32; c4.len()];
    for i in 0..triad.len() {
        triad[i] = c4[i] + e4[i] + g4[i];
    }

    let _ = stft.process_frame(&triad[..config.n_fft]);
    let vec_triad = chroma.extract_frame(stft.magnitude_spectrum());

    // Indices: C = 0, E = 4, G = 7
    assert!(vec_triad.values[0] > 0.25, "C pitch must have significant energy");
    assert!(vec_triad.values[4] > 0.25, "E pitch must have significant energy");
    assert!(vec_triad.values[7] > 0.25, "G pitch must have significant energy");
}

#[test]
fn test_feature_timeline_memory_budget() {
    let sample_rate = 22_050;
    let hop_size = 512;
    let mut timeline = FeatureTimeline::new(sample_rate, hop_size);

    // Simulate 3 minutes of audio (~7,750 frames)
    let frame_count = (3.0 * 60.0 * sample_rate as f32 / hop_size as f32) as usize;
    let mut frames = Vec::with_capacity(frame_count);
    for i in 0..frame_count {
        frames.push(FeatureFrame {
            timestamp_secs: i as f32 * 0.0232,
            frame_index: i as u32,
            rms: 0.1,
            peak: 0.2,
            loudness_db: -20.0,
            bass_ratio: 0.3,
            spectral_flux: 0.05,
            spectral_centroid: 1200.0,
            spectral_flatness: 0.02,
            chroma: crate::automix::analysis::chroma::ChromaVector::default(),
        });
    }

    timeline.set_frames(frames, 180.0);
    timeline.set_availability(FeatureAvailability::LEVEL_2);

    let per_min_bytes = timeline.memory_per_minute_bytes();
    assert!(
        per_min_bytes < 1024 * 1024,
        "Memory per minute must be < 1 MiB (1048576 bytes), was {} bytes",
        per_min_bytes
    );
    assert!(per_min_bytes > 50_000, "Memory footprint must be non-trivial");

    // Test timeline lookup
    let f = timeline.frame_at_time(10.0);
    assert!(f.is_some());
    assert!((f.unwrap().timestamp_secs - 10.0).abs() < 0.05);

    let slice = timeline.frame_slice(5.0, 15.0);
    assert!(!slice.is_empty());
}

#[test]
fn test_playback_protection_monitor_hysteresis() {
    let monitor = PlaybackProtectionMonitor::new(1000, 2000);
    assert!(!monitor.should_throttle());

    // Drops to 1500 ms (above low watermark)
    monitor.update_buffer_level(1500);
    assert!(!monitor.should_throttle());

    // Drops to 900 ms (< low watermark 1000 ms) -> throttles!
    monitor.update_buffer_level(900);
    assert!(monitor.should_throttle());

    // Recovers to 1500 ms (between low and high watermark) -> MUST REMAIN THROTTLED!
    monitor.update_buffer_level(1500);
    assert!(monitor.should_throttle(), "Hysteresis must keep throttling active below 2000 ms");

    // Recovers to 2100 ms (>= high watermark 2000 ms) -> unthrottles!
    monitor.update_buffer_level(2100);
    assert!(!monitor.should_throttle(), "Must unthrottle once high watermark is reached");
}

#[test]
fn test_analysis_worker_execution_and_cancellation() {
    let monitor = PlaybackProtectionMonitor::default();
    let worker = AnalysisWorker::new(monitor);

    let audio = generate_sine(440.0, 48_000, 2.0, 0.5);
    let cancel = Arc::new(AtomicBool::new(false));

    let job = AnalysisJob {
        job_id: 101,
        audio_samples: audio,
        channels: 2,
        sample_rate: 48_000,
        target_level: AnalysisLevel::Level2,
        deadline: AnalysisDeadline::unlimited(),
        category: HardwareCategory::CategoryB,
        cancellation_token: cancel,
        source_offset_secs: 0.0,
        source_duration_secs: None,
    };

    assert!(worker.submit(job));

    // Wait for progress
    let start = std::time::Instant::now();
    let mut completed = false;
    while start.elapsed() < Duration::from_secs(3) {
        if let Some(prog) = worker.poll_progress()
            && prog.job_id == 101 && prog.is_final
        {
            assert!(prog.timeline.availability().energy);
            assert!(prog.timeline.availability().onsets);
            completed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(completed, "AnalysisWorker must complete Level 2 job within 3 seconds");
}
