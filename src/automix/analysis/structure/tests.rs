//! Unit tests for native musical structure intelligence, boundaries, and segmentation.

use crate::automix::analysis::chroma::ChromaVector;
use crate::automix::analysis::rhythm::{BeatEvent, DownbeatEvent, RhythmAnalysis};
use crate::automix::analysis::structure::boundaries::StructuralBoundaryKind;
use crate::automix::analysis::structure::segments::SegmentKind;
use crate::automix::analysis::structure::StructureAnalyzer;
use crate::automix::analysis::timeline::{FeatureFrame, FeatureTimeline};

/// Helper to generate synthetic timeline with specified energy and chroma sections.
fn generate_test_timeline(
    duration_secs: f32,
    sample_rate: u32,
    hop_size: usize,
    sections: &[(f32, f32, f32, [f32; 12])], // (start, end, rms, chroma)
) -> FeatureTimeline {
    let mut timeline = FeatureTimeline::new(sample_rate, hop_size);
    let hop_duration = hop_size as f32 / sample_rate as f32;
    let n_frames = (duration_secs / hop_duration).ceil() as usize;

    let mut frames = Vec::with_capacity(n_frames);
    for i in 0..n_frames {
        let t = i as f32 * hop_duration;
        let mut rms = 0.05f32;
        let mut chroma_vals = [0.0f32; 12];

        for &(start, end, section_rms, section_chroma) in sections {
            if t >= start && t < end {
                rms = section_rms;
                chroma_vals = section_chroma;
                break;
            }
        }

        let chroma_vec = ChromaVector {
            values: chroma_vals,
        };

        frames.push(FeatureFrame {
            timestamp_secs: t,
            frame_index: i as u32,
            rms,
            peak: rms * 1.5,
            loudness_db: 20.0 * rms.log10().max(-4.0),
            bass_ratio: 0.3,
            spectral_flux: 0.1,
            spectral_centroid: 1200.0,
            spectral_flatness: 0.1,
            chroma: chroma_vec,
        });
    }

    timeline.set_frames(frames, duration_secs);
    timeline
}

#[test]
fn test_intro_and_outro_segmentation() {
    let sample_rate = 22050;
    let hop_size = 512;
    let duration = 32.0f32;

    let mut c_major = [0.0f32; 12];
    c_major[0] = 1.0; // C
    c_major[4] = 0.8; // E
    c_major[7] = 0.9; // G

    let sections = vec![
        (0.0, 8.0, 0.15, c_major),   // Intro: Low energy
        (8.0, 24.0, 0.65, c_major),  // Verse/Chorus: High energy
        (24.0, 32.0, 0.12, c_major), // Outro: Low energy
    ];

    let timeline = generate_test_timeline(duration, sample_rate, hop_size, &sections);
    let analyzer = StructureAnalyzer::new();
    let analysis = analyzer.analyze(&timeline, None, None);

    assert!(!analysis.segments.is_empty(), "Must produce structural segments");
    assert!(analysis.intro_segment.is_some(), "Must detect intro segment");
    let intro = analysis.intro_segment.unwrap();
    assert_eq!(intro.kind, SegmentKind::Intro);
    assert!(intro.start_time_secs < 1.0, "Intro must start near 0.0s");

    assert!(analysis.outro_segment.is_some(), "Must detect outro segment");
    let outro = analysis.outro_segment.unwrap();
    assert_eq!(outro.kind, SegmentKind::Outro);
    assert!(outro.end_time_secs >= 31.0, "Outro must extend to track end");
}

#[test]
fn test_beat_synchronous_snapping() {
    let sample_rate = 22050;
    let hop_size = 512;
    let duration = 20.0f32;

    let mut c_major = [0.0f32; 12];
    c_major[0] = 1.0;
    let mut f_major = [0.0f32; 12];
    f_major[5] = 1.0;

    let sections = vec![
        (0.0, 8.08, 0.20, c_major), // Boundary slightly off-grid at 8.08s
        (8.08, 20.0, 0.70, f_major),
    ];

    let timeline = generate_test_timeline(duration, sample_rate, hop_size, &sections);

    // Build synthetic rhythm analysis: 120 BPM = 0.5s beats, downbeats every 2.0s
    let mut rhythm = RhythmAnalysis::default();
    for b in 0..40 {
        let t = b as f32 * 0.5;
        rhythm.beats.push(BeatEvent {
            time_secs: t,
            beat_index: b as u32,
            bar_index: (b / 4) as u32,
            beat_in_bar: (b % 4 + 1) as u16,
            confidence: 0.95,
            is_downbeat: b % 4 == 0,
            is_inferred: false,
            local_bpm: 120.0,
            strength: 1.0,
        });
        if b % 4 == 0 {
            rhythm.downbeats.push(DownbeatEvent {
                time_secs: t,
                bar_index: (b / 4) as u32,
                confidence: 0.95,
                meter: crate::automix::analysis::rhythm::Meter::default(),
            });
        }
    }

    let analyzer = StructureAnalyzer::new();
    let analysis = analyzer.analyze(&timeline, Some(&rhythm), None);

    assert!(!analysis.boundaries.is_empty(), "Must find structural boundaries");
    // Check if any boundary snapped to 8.0s downbeat
    let downbeat_boundary = analysis.boundaries.iter().find(|b| (b.timestamp_secs - 8.0).abs() < 0.15);
    assert!(downbeat_boundary.is_some(), "Boundary at 8.08s should snap to 8.0s downbeat");
    let b = downbeat_boundary.unwrap();
    assert_eq!(b.rhythmic_support, 1.0, "Snapped downbeat boundary must have rhythmic_support = 1.0");
    assert!(b.nearest_downbeat_idx.is_some(), "Must record downbeat index");
}

#[test]
fn test_repeated_section_detection() {
    let sample_rate = 22050;
    let hop_size = 512;
    let duration = 48.0f32;

    let mut c_major = [0.0f32; 12];
    c_major[0] = 1.0;
    c_major[4] = 0.8;
    c_major[7] = 0.9;

    let mut g_major = [0.0f32; 12];
    g_major[7] = 1.0;
    g_major[11] = 0.8;
    g_major[2] = 0.9;

    let sections = vec![
        (0.0, 8.0, 0.15, c_major),   // Intro
        (8.0, 18.0, 0.60, c_major),  // Chorus 1 (C Major)
        (18.0, 28.0, 0.50, g_major), // Verse (G Major)
        (28.0, 38.0, 0.60, c_major), // Chorus 2 (C Major repeated)
        (38.0, 48.0, 0.10, c_major), // Outro
    ];

    let timeline = generate_test_timeline(duration, sample_rate, hop_size, &sections);
    let analyzer = StructureAnalyzer::new();
    let analysis = analyzer.analyze(&timeline, None, None);

    let repeated = analysis.segments.iter().find(|s| s.is_repeated || matches!(s.kind, SegmentKind::RepeatedSection));
    assert!(repeated.is_some(), "Chorus 2 must be identified as a repeated section");
}

#[test]
fn test_empty_and_short_audio_graceful_handling() {
    let sample_rate = 22050;
    let hop_size = 512;
    let empty_timeline = FeatureTimeline::new(sample_rate, hop_size);

    let analyzer = StructureAnalyzer::new();
    let analysis = analyzer.analyze(&empty_timeline, None, None);
    assert!(analysis.segments.is_empty());
    assert!(analysis.boundaries.is_empty());
}
