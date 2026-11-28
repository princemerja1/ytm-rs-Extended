//! Comprehensive synthetic MIR unit tests for harmonic intelligence.

use std::f32::consts::PI;

use crate::automix::analysis::chroma::ChromaVector;
use crate::automix::analysis::harmony::bass::BassCompatibilityEvaluator;
use crate::automix::analysis::harmony::camelot::CamelotCode;
use crate::automix::analysis::harmony::chords::{ChordKind, ChordRecognizer};
use crate::automix::analysis::harmony::compatibility::{PairwiseCompatibilityEvaluator};
use crate::automix::analysis::harmony::dissonance::DissonanceEstimator;
use crate::automix::analysis::harmony::key::{KeyEstimator, Mode, MusicalKey};
use crate::automix::analysis::harmony::tuning::{TuningEstimate, TuningEstimator};
use crate::automix::analysis::timeline::{FeatureFrame, FeatureTimeline};

#[test]
fn test_tuning_offset_estimation() {
    let estimator = TuningEstimator::default();

    // 1. Synthetic 440 Hz (exact A4, 0 cents offset)
    let mut peaks_440 = Vec::new();
    let mut weights = Vec::new();
    for _ in 0..20 {
        peaks_440.push(vec![(440.0, 1.0), (880.0, 0.5), (1320.0, 0.3)]);
        weights.push(0.9);
    }
    let est_440 = estimator.estimate(&peaks_440, &weights);
    assert!(est_440.is_valid);
    assert!(est_440.offset_cents.abs() < 1.0, "Expected ~0 cents, got {:.2}", est_440.offset_cents);

    // 2. Synthetic +25 cents sharp: f = 440 * 2^(25/1200) = 446.40 Hz
    let sharp_f = 440.0 * 2.0f32.powf(25.0 / 1200.0);
    let mut peaks_sharp = Vec::new();
    for _ in 0..20 {
        peaks_sharp.push(vec![(sharp_f, 1.0), (sharp_f * 2.0, 0.5)]);
    }
    let est_sharp = estimator.estimate(&peaks_sharp, &weights);
    assert!(est_sharp.is_valid);
    assert!((est_sharp.offset_cents - 25.0).abs() < 1.5, "Expected ~25 cents, got {:.2}", est_sharp.offset_cents);

    // 3. Synthetic -30 cents flat: f = 440 * 2^(-30/1200) = 432.42 Hz
    let flat_f = 440.0 * 2.0f32.powf(-30.0 / 1200.0);
    let mut peaks_flat = Vec::new();
    for _ in 0..20 {
        peaks_flat.push(vec![(flat_f, 1.0), (flat_f * 2.0, 0.5)]);
    }
    let est_flat = estimator.estimate(&peaks_flat, &weights);
    assert!(est_flat.is_valid);
    assert!((est_flat.offset_cents - (-30.0)).abs() < 1.5, "Expected ~ -30 cents, got {:.2}", est_flat.offset_cents);
}

#[test]
fn test_camelot_and_open_key_mapping() {
    // Test all 24 keys have valid, non-null Camelot and Open Key codes
    for &key in &MusicalKey::ALL_24 {
        let cam = CamelotCode::from_key(key).expect("Every conventional key must have a Camelot code");
        assert!((1..=12).contains(&cam.number));
        assert!(cam.letter == 'A' || cam.letter == 'B');
        assert_ne!(cam.as_str(), "Unknown");
        assert_ne!(cam.as_open_key_str(), "Unknown");
    }

    // Specific mappings check:
    // 8A = A Minor, 8B = C Major
    let c_maj = CamelotCode::from_key(MusicalKey::CMajor).unwrap();
    assert_eq!(c_maj.as_str(), "8B");
    assert_eq!(c_maj.as_open_key_str(), "8d");

    let a_min = CamelotCode::from_key(MusicalKey::AMinor).unwrap();
    assert_eq!(a_min.as_str(), "8A");
    assert_eq!(a_min.as_open_key_str(), "8m");

    // Relative Major/Minor score: 8A <-> 8B should score 0.95
    assert!((a_min.compatibility_score(&c_maj) - 0.95).abs() < 1e-4);

    // Adjacent Camelot: 8B -> 9B (G Major) should score 0.90
    let g_maj = CamelotCode::from_key(MusicalKey::GMajor).unwrap();
    assert_eq!(g_maj.as_str(), "9B");
    assert!((c_maj.compatibility_score(&g_maj) - 0.90).abs() < 1e-4);

    // Circular wraparound: 12B (E Major) -> 1B (B Major) should score 0.90
    let e_maj = CamelotCode::from_key(MusicalKey::EMajor).unwrap();
    let b_maj = CamelotCode::from_key(MusicalKey::BMajor).unwrap();
    assert_eq!(e_maj.as_str(), "12B");
    assert_eq!(b_maj.as_str(), "1B");
    assert!((e_maj.compatibility_score(&b_maj) - 0.90).abs() < 1e-4);
}

#[test]
fn test_global_key_estimation_major_and_minor() {
    let estimator = KeyEstimator::default();

    // 1. Synthetic C Major Chroma (Strong C, E, G; moderate D, F, A, B)
    let mut c_chroma = [0.0f32; 12];
    c_chroma[0] = 1.0; // C
    c_chroma[2] = 0.5; // D
    c_chroma[4] = 0.9; // E
    c_chroma[5] = 0.6; // F
    c_chroma[7] = 0.95; // G
    c_chroma[9] = 0.5; // A
    c_chroma[11] = 0.4; // B
    let (key_c, conf_c) = estimator.best_key(&ChromaVector::new(c_chroma));
    assert_eq!(key_c, MusicalKey::CMajor);
    assert!(conf_c >= 0.40, "Confidence should be strong, got {:.2}", conf_c);

    // 2. Synthetic A Minor Chroma (Strong A, C, E; moderate B, D, F, G)
    let mut a_min_chroma = [0.0f32; 12];
    a_min_chroma[9] = 1.0; // A
    a_min_chroma[11] = 0.5; // B
    a_min_chroma[0] = 0.9; // C
    a_min_chroma[2] = 0.6; // D
    a_min_chroma[4] = 0.95; // E
    a_min_chroma[5] = 0.5; // F
    a_min_chroma[7] = 0.7; // G
    let candidates = estimator.estimate_keys(&ChromaVector::new(a_min_chroma));
    for c in &candidates[..5] {
        println!("{:?}: corr={:.3}, conf={:.3}", c.key, c.correlation, c.confidence);
    }
    let (key_a, conf_a) = estimator.best_key(&ChromaVector::new(a_min_chroma));
    assert_eq!(key_a, MusicalKey::AMinor);
    assert!(conf_a >= 0.40, "Confidence should be strong, got {:.2}", conf_a);
}

#[test]
fn test_chord_candidate_recognition() {
    let recognizer = ChordRecognizer::new();

    // 1. C Major Triad: C (0), E (4), G (7)
    let mut c_vec = [0.0f32; 12];
    c_vec[0] = 1.0;
    c_vec[4] = 1.0;
    c_vec[7] = 1.0;
    let chord_c = recognizer.recognize(&ChromaVector::new(c_vec), Some(0));
    assert_eq!(chord_c.root, 0);
    assert_eq!(chord_c.kind, ChordKind::Major);
    assert_eq!(chord_c.name(), "C maj");

    // 2. A Minor Triad: A (9), C (0), E (4)
    let mut a_vec = [0.0f32; 12];
    a_vec[9] = 1.0;
    a_vec[0] = 1.0;
    a_vec[4] = 1.0;
    let chord_a = recognizer.recognize(&ChromaVector::new(a_vec), Some(9));
    assert_eq!(chord_a.root, 9);
    assert_eq!(chord_a.kind, ChordKind::Minor);
    assert_eq!(chord_a.name(), "A min");

    // 3. G Dominant 7th: G (7), B (11), D (2), F (5)
    let mut g7_vec = [0.0f32; 12];
    g7_vec[7] = 1.0;
    g7_vec[11] = 1.0;
    g7_vec[2] = 1.0;
    g7_vec[5] = 1.0;
    let chord_g7 = recognizer.recognize(&ChromaVector::new(g7_vec), Some(7));
    assert_eq!(chord_g7.root, 7);
    assert_eq!(chord_g7.kind, ChordKind::Dom7);
    assert_eq!(chord_g7.name(), "G 7");
}

#[test]
fn test_dissonance_and_bass_conflict() {
    // 1. Consonant Interval: C (0) and G (7) perfect 5th
    let mut chroma_c = [0.0f32; 12];
    chroma_c[0] = 1.0;
    let mut chroma_g = [0.0f32; 12];
    chroma_g[7] = 1.0;

    let diss_5th = DissonanceEstimator::evaluate_chroma_dissonance(&chroma_c, &chroma_g);
    assert!(diss_5th <= 0.10, "5th should have very low dissonance, got {:.2}", diss_5th);

    // 2. Dissonant Clash: C (0) and C# (1) semitone clash
    let mut chroma_cs = [0.0f32; 12];
    chroma_cs[1] = 1.0;

    let diss_semitone = DissonanceEstimator::evaluate_chroma_dissonance(&chroma_c, &chroma_cs);
    assert!(diss_semitone >= 0.85, "Semitone should have high dissonance clash, got {:.2}", diss_semitone);

    // 3. Bass conflict: Bass note C (0) vs Bass note C# (1)
    let bass_compat_clash = BassCompatibilityEvaluator::evaluate(&ChromaVector::new(chroma_c), &ChromaVector::new(chroma_cs));
    assert_eq!(bass_compat_clash, 0.05, "Semitone bass conflict must return severe clash score (0.05)");

    // 4. Bass harmony: Bass note C (0) vs Bass note C (0)
    let bass_compat_unison = BassCompatibilityEvaluator::evaluate(&ChromaVector::new(chroma_c), &ChromaVector::new(chroma_c));
    assert_eq!(bass_compat_unison, 1.00, "Unison bass must score 1.00");
}

#[test]
fn test_pairwise_musical_compatibility() {
    let mut timeline_a = FeatureTimeline::new(22_050, 512);
    let mut timeline_b = FeatureTimeline::new(22_050, 512);

    // Populate timeline A with C Major frames
    let mut frames_a = Vec::with_capacity(50);
    for i in 0..50 {
        let ts = i as f32 * 0.10;
        let mut chroma = ChromaVector::default();
        chroma.values[0] = 1.0; // C
        chroma.values[4] = 0.8; // E
        chroma.values[7] = 0.9; // G
        frames_a.push(FeatureFrame {
            timestamp_secs: ts,
            frame_index: i as u32,
            loudness_db: -14.0,
            chroma,
            ..Default::default()
        });
    }
    timeline_a.set_frames(frames_a, 5.0);

    // Populate timeline B with G Major frames (Camelot adjacent: 8B -> 9B)
    let mut frames_b = Vec::with_capacity(50);
    for i in 0..50 {
        let ts = i as f32 * 0.10;
        let mut chroma = ChromaVector::default();
        chroma.values[7] = 1.0; // G
        chroma.values[11] = 0.8; // B
        chroma.values[2] = 0.9; // D
        frames_b.push(FeatureFrame {
            timestamp_secs: ts,
            frame_index: i as u32,
            loudness_db: -14.0,
            chroma,
            ..Default::default()
        });
    }
    timeline_b.set_frames(frames_b, 5.0);

    let result = PairwiseCompatibilityEvaluator::evaluate(
        &timeline_a,
        &timeline_b,
        (0.0, 5.0),
        (0.0, 5.0),
    );

    assert!(result.local_chroma_compatibility > 0.0);
    assert!(result.dissonance_risk < 0.35, "C Maj and G Maj overlap should be consonant");
    assert!(result.overall_score >= 0.50, "C Maj and G Maj should have high overall compatibility");
}

#[test]
fn test_silence_and_noise_rejection() {
    let estimator = KeyEstimator::default();

    // 1. All-zero chroma (pure silence)
    let (key_silence, conf_silence) = estimator.best_key(&ChromaVector::default());
    assert_eq!(key_silence, MusicalKey::Unknown);
    assert_eq!(conf_silence, 0.0);

    // 2. Uniform flat chroma (white noise / unpitched noise: all 12 pitch classes equal)
    let noise_vec = [1.0f32 / 12.0f32.sqrt(); 12];
    let (key_noise, conf_noise) = estimator.best_key(&ChromaVector::new(noise_vec));
    assert_eq!(key_noise, MusicalKey::Unknown);
    assert!(conf_noise < 0.20, "Flat noise should produce zero/low confidence, got {:.2}", conf_noise);
}
