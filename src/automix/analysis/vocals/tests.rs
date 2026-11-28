//! Unit tests for native vocal activity detection, pitch, formants, and phrases.

use std::f32::consts::PI;

use crate::automix::analysis::stft::{StftConfig, StftProcessor, WindowKind};
use crate::automix::analysis::timeline::{FeatureFrame, FeatureTimeline};
use crate::automix::analysis::vocals::activity::VocalActivityState;
use crate::automix::analysis::vocals::entry_exit::VocalEntryKind;
use crate::automix::analysis::vocals::VocalAnalyzer;

/// Generate synthetic singing audio (fundamental with vocal formants and vibrato).
fn generate_synthetic_singing(
    duration_secs: f32,
    sample_rate: u32,
    base_f0: f32,
    has_vibrato: bool,
) -> Vec<f32> {
    let num_samples = (duration_secs * sample_rate as f32) as usize;
    let mut audio = vec![0.0f32; num_samples];

    let vib_rate = 5.5f32; // 5.5 Hz natural vocal vibrato
    let vib_depth_semitones = 0.6f32;
    let mut phase = 0.0f32;

    for (s, sample) in audio.iter_mut().enumerate() {
        let t = s as f32 / sample_rate as f32;

        let f0 = if has_vibrato {
            let semi_mod = (2.0 * PI * vib_rate * t).sin() * (vib_depth_semitones * 0.5);
            base_f0 * 2.0f32.powf(semi_mod / 12.0)
        } else {
            base_f0
        };

        phase += 2.0 * PI * f0 / sample_rate as f32;
        if phase > 2.0 * PI {
            phase -= 2.0 * PI;
        }

        // Synthesize harmonic series with vowel formant shaping:
        // Formant peaks around 700 Hz (F1) and 1500 Hz (F2), singer's formant at 2800 Hz
        let mut val = 0.0f32;
        for h in 1..=12 {
            let freq = f0 * h as f32;
            if freq >= sample_rate as f32 * 0.45 {
                break;
            }

            // Formant filter envelope weights
            let f1_gain = (-0.5 * ((freq - 700.0) / 180.0).powi(2)).exp();
            let f2_gain = (-0.5 * ((freq - 1500.0) / 250.0).powi(2)).exp() * 0.7;
            let f3_gain = (-0.5 * ((freq - 2800.0) / 300.0).powi(2)).exp() * 0.5;
            let harmonic_gain = 0.25 + f1_gain + f2_gain + f3_gain;

            val += (phase * h as f32).sin() * (harmonic_gain / (h as f32).sqrt());
        }

        *sample = (val * 0.25).clamp(-1.0, 1.0);
    }

    audio
}

/// Helper to build FeatureTimeline and STFT magnitude spectra for vocal analysis.
fn build_test_timeline(
    mono_audio: &[f32],
    sample_rate: u32,
    hop_size: usize,
    n_fft: usize,
) -> (FeatureTimeline, Vec<Vec<f32>>) {
    let mut timeline = FeatureTimeline::new(sample_rate, hop_size);
    let hop_duration = hop_size as f32 / sample_rate as f32;
    let n_frames = mono_audio.len() / hop_size;

    let stft_config = StftConfig {
        sample_rate,
        n_fft,
        hop_size,
        window: WindowKind::Hann,
    };
    let mut stft = StftProcessor::new(stft_config);

    let mut frames = Vec::with_capacity(n_frames);
    let mut mag_specs = Vec::with_capacity(n_frames);

    let mut cursor = 0usize;
    for i in 0..n_frames {
        if cursor + n_fft > mono_audio.len() {
            break;
        }
        let window = &mono_audio[cursor..cursor + n_fft];
        let spectral = stft.process_frame(window);
        let mag = stft.magnitude_spectrum().to_vec();

        let mut sum_sq = 0.0f32;
        let mut peak = 0.0f32;
        for &s in window {
            sum_sq += s * s;
            peak = peak.max(s.abs());
        }
        let rms = (sum_sq / window.len() as f32).sqrt();

        let frame = FeatureFrame {
            timestamp_secs: i as f32 * hop_duration,
            frame_index: i as u32,
            rms,
            peak,
            loudness_db: if rms > 1e-5 { 20.0 * rms.log10() } else { -100.0 },
            bass_ratio: 0.1,
            spectral_flux: spectral.spectral_flux,
            spectral_centroid: spectral.spectral_centroid,
            spectral_flatness: spectral.spectral_flatness,
            chroma: Default::default(),
        };

        frames.push(frame);
        mag_specs.push(mag);
        cursor += hop_size;
    }

    let duration_secs = frames.len() as f32 * hop_duration;
    timeline.set_frames(frames, duration_secs);

    (timeline, mag_specs)
}

#[test]
fn test_synthetic_singing_voice_detection() {
    let sample_rate = 22050;
    let hop_size = 512;
    let n_fft = 1024;
    let duration = 6.0f32;

    // 220 Hz (A3) female/male singing voice with natural vibrato
    let audio = generate_synthetic_singing(duration, sample_rate, 220.0, true);
    let (timeline, mag_specs) = build_test_timeline(&audio, sample_rate, hop_size, n_fft);

    let analyzer = VocalAnalyzer::new(sample_rate, n_fft, hop_size);
    let analysis = analyzer.analyze(&audio, None, &timeline, &mag_specs);

    assert!(analysis.confidence.is_vocal_dominant, "Synthetic singing must be recognized as vocal dominant");
    assert!(analysis.confidence.vocal_coverage_ratio > 0.65, "Expected vocal coverage > 65%, got {:.2}", analysis.confidence.vocal_coverage_ratio);
    assert!(!analysis.phrases.is_empty(), "Expected at least 1 detected vocal phrase");
    let first_phrase = &analysis.phrases[0];
    assert!(first_phrase.is_lead_candidate, "Vibrato singing must be a lead candidate");
    assert!((first_phrase.average_pitch_hz - 220.0).abs() <= 15.0, "Pitch should match 220 Hz base, got {}", first_phrase.average_pitch_hz);
}

#[test]
fn test_instrument_sine_and_saw_discrimination() {
    let sample_rate = 22050;
    let hop_size = 512;
    let n_fft = 1024;
    let duration = 5.0f32;

    // Pure 440 Hz sine wave (instrument tone without vocal formants or vibrato)
    let num_samples = (duration * sample_rate as f32) as usize;
    let mut sine_audio = vec![0.0f32; num_samples];
    for (s, val) in sine_audio.iter_mut().enumerate() {
        let t = s as f32 / sample_rate as f32;
        *val = (2.0 * PI * 440.0 * t).sin() * 0.5;
    }

    let (timeline, mag_specs) = build_test_timeline(&sine_audio, sample_rate, hop_size, n_fft);
    let analyzer = VocalAnalyzer::new(sample_rate, n_fft, hop_size);
    let analysis = analyzer.analyze(&sine_audio, None, &timeline, &mag_specs);

    // Pure sine lacks formant structure and vibrato; it must NOT be classified as confident lead vocal
    let vocal_frames = analysis.frames.iter().filter(|f| matches!(f.state, VocalActivityState::VocalLikely)).count();
    let vocal_ratio = vocal_frames as f32 / analysis.frames.len().max(1) as f32;
    assert!(vocal_ratio < 0.25, "Pure sine wave must not be classified as confident lead singing (got ratio {:.2})", vocal_ratio);
}

#[test]
fn test_first_vocal_entry_and_exit_detection() {
    let sample_rate = 22050;
    let hop_size = 512;
    let n_fft = 1024;
    let total_duration = 20.0f32;
    let num_samples = (total_duration * sample_rate as f32) as usize;
    let mut audio = vec![0.0f32; num_samples];

    // Track layout:
    // 0.0s - 4.0s: Instrumental intro (silence)
    // 4.0s - 5.0s: Short spoken intro phrase (1.0s)
    // 5.0s - 10.0s: Instrumental break (5.0s)
    // 10.0s - 16.0s: Main singing verse (6.0s)
    // 16.0s - 20.0s: Instrumental outro (4.0s)

    let spoken_samples = generate_synthetic_singing(1.0, sample_rate, 150.0, false);
    let start_spoken = (4.0 * sample_rate as f32) as usize;
    for (i, &s) in spoken_samples.iter().enumerate() {
        if start_spoken + i < num_samples {
            audio[start_spoken + i] = s;
        }
    }

    let singing_samples = generate_synthetic_singing(6.0, sample_rate, 261.63, true); // Middle C with vibrato
    let start_singing = (10.0 * sample_rate as f32) as usize;
    for (i, &s) in singing_samples.iter().enumerate() {
        if start_singing + i < num_samples {
            audio[start_singing + i] = s;
        }
    }

    let (timeline, mag_specs) = build_test_timeline(&audio, sample_rate, hop_size, n_fft);
    let analyzer = VocalAnalyzer::new(sample_rate, n_fft, hop_size);
    let analysis = analyzer.analyze(&audio, None, &timeline, &mag_specs);

    // Verify first entry candidate
    assert!(analysis.first_entry.is_some(), "Must detect first vocal entry candidate");
    let entry = analysis.first_entry.unwrap();
    // Short spoken intro should be detected at ~4.0s
    assert!((entry.timestamp_secs - 4.0).abs() <= 0.6, "First entry should be near 4.0s, got {:.2}s", entry.timestamp_secs);
    assert_eq!(entry.kind, VocalEntryKind::ShortSpokenIntro);

    // Verify final exit candidate
    assert!(analysis.final_exit.is_some(), "Must detect final vocal exit candidate");
    let exit = analysis.final_exit.unwrap();
    assert!((exit.timestamp_secs - 16.0).abs() <= 0.8, "Exit should be near 16.0s, got {:.2}s", exit.timestamp_secs);
    assert!(exit.following_instrumental_duration_secs >= 3.0, "Following instrumental should be >= 3.0s, got {:.2}s", exit.following_instrumental_duration_secs);

    // Verify instrumental transition windows
    assert!(!analysis.instrumental_windows.is_empty(), "Must detect instrumental transition windows");
    // Should have an intro window and an outro window
    let has_intro_window = analysis.instrumental_windows.iter().any(|w| w.start_time_secs < 1.0 && w.duration_secs >= 3.0);
    let has_outro_window = analysis.instrumental_windows.iter().any(|w| w.end_time_secs >= 19.0 && w.duration_secs >= 3.0);
    assert!(has_intro_window, "Should have detected clean intro instrumental window");
    assert!(has_outro_window, "Should have detected clean outro instrumental window");
}

#[test]
fn test_stereo_anti_phase_cancellation_protection() {
    let sample_rate = 22050;
    let hop_size = 512;
    let n_fft = 1024;
    let duration = 4.0f32;

    // Generate mono singing voice
    let mono_singing = generate_synthetic_singing(duration, sample_rate, 220.0, true);

    // Create opposite-phase stereo: Left = +singing, Right = -singing (pure anti-phase stereo)
    let mut stereo_interleaved = Vec::with_capacity(mono_singing.len() * 2);
    for &s in &mono_singing {
        stereo_interleaved.push(s);
        stereo_interleaved.push(-s);
    }

    // Downmix with anti-phase protection
    let mut protected_mono = Vec::new();
    crate::automix::analysis::preprocess::AudioPreprocessor::downmix_interleaved_to_mono(
        &stereo_interleaved,
        2,
        &mut protected_mono,
    );

    // Verify protected mono is NOT digital silence!
    let max_sample = protected_mono.iter().copied().fold(0.0f32, f32::max);
    assert!(max_sample > 0.05, "Anti-phase stereo downmix must not collapse into digital silence, got max {:.4}", max_sample);

    let (timeline, mag_specs) = build_test_timeline(&protected_mono, sample_rate, hop_size, n_fft);
    let analyzer = VocalAnalyzer::new(sample_rate, n_fft, hop_size);
    let analysis = analyzer.analyze(&protected_mono, None, &timeline, &mag_specs);

    assert!(analysis.confidence.vocal_coverage_ratio > 0.40, "Protected anti-phase signal must preserve vocal features");
}

#[test]
fn test_silence_and_noise_rejection() {
    let sample_rate = 22050;
    let hop_size = 512;
    let n_fft = 1024;
    let duration = 5.0f32;

    // 1. Digital silence
    let silence = vec![0.0f32; (duration * sample_rate as f32) as usize];
    let (timeline_s, mag_specs_s) = build_test_timeline(&silence, sample_rate, hop_size, n_fft);
    let analyzer = VocalAnalyzer::new(sample_rate, n_fft, hop_size);
    let analysis_s = analyzer.analyze(&silence, None, &timeline_s, &mag_specs_s);

    assert_eq!(analysis_s.confidence.vocal_coverage_ratio, 0.0);
    assert!(!analysis_s.confidence.is_vocal_dominant);
    assert!(analysis_s.phrases.is_empty());

    // 2. Flat white noise
    let mut noise = vec![0.0f32; (duration * sample_rate as f32) as usize];
    let mut seed = 987654321u32;
    for s in &mut noise {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *s = (seed as f32 / u32::MAX as f32) * 0.1 - 0.05;
    }
    let (timeline_n, mag_specs_n) = build_test_timeline(&noise, sample_rate, hop_size, n_fft);
    let analysis_n = analyzer.analyze(&noise, None, &timeline_n, &mag_specs_n);

    assert!(analysis_n.confidence.vocal_coverage_ratio < 0.10, "Noise must have negligible vocal coverage");
    assert!(!analysis_n.confidence.is_vocal_dominant);
}
