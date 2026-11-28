//! Bass note extraction and bassline compatibility analysis.
//!
//! Separates low-frequency pitch evidence (30-250 Hz) from kick transients,
//! identifying dominant bass pitch classes and preventing low-end muddy clashes.

use crate::automix::analysis::chroma::{ChromaVector, CHROMA_PITCH_NAMES};

/// Bass pitch evidence for a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BassPitchEvidence {
    pub timestamp_secs: f32,
    pub pitch_hz: f32,
    pub pitch_class: u8,
    pub energy: f32,
    pub confidence: f32,
    pub is_tonal: bool,
}

impl Default for BassPitchEvidence {
    fn default() -> Self {
        Self {
            timestamp_secs: 0.0,
            pitch_hz: 0.0,
            pitch_class: 0,
            energy: 0.0,
            confidence: 0.0,
            is_tonal: false,
        }
    }
}

impl BassPitchEvidence {
    pub fn pitch_name(&self) -> &'static str {
        CHROMA_PITCH_NAMES[self.pitch_class as usize]
    }
}

/// Evaluator of bassline compatibility between two audio tracks.
pub struct BassCompatibilityEvaluator;

impl BassCompatibilityEvaluator {
    /// Evaluates bass compatibility in [0.0, 1.0].
    ///
    /// Rules:
    /// - Unison (same root bass note): 1.00
    /// - Octave / 5th (7 semitones): 0.85
    /// - 4th / 3rd (4, 5 semitones): 0.70
    /// - Semitone conflict (1 or 11 semitones): 0.05 (critical low-frequency beating / mud)
    /// - Whole tone / other: 0.30 - 0.45
    pub fn evaluate(bass_chroma_a: &ChromaVector, bass_chroma_b: &ChromaVector) -> f32 {
        let mag_a: f32 = bass_chroma_a.values.iter().sum();
        let mag_b: f32 = bass_chroma_b.values.iter().sum();

        if mag_a < 1e-4 || mag_b < 1e-4 {
            // If one track has no bass, there is no bass clash!
            return 0.90;
        }

        let p_a = bass_chroma_a.dominant_pitch_class();
        let p_b = bass_chroma_b.dominant_pitch_class();

        let semitone_diff = (p_a as i8 - p_b as i8).unsigned_abs() as usize % 12;

        match semitone_diff {
            0 => 1.00, // Identical root
            7 => 0.85, // Perfect 5th
            5 => 0.75, // Perfect 4th
            4 | 3 => 0.65, // Major/Minor 3rd
            2 | 10 => 0.40, // 2nd/7th
            1 | 11 => 0.05, // Critical semitone clash
            6 => 0.15, // Tritone clash
            _ => 0.35,
        }
    }
}

