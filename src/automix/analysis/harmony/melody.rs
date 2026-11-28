//! Dominant melodic pitch evidence and melodic compatibility primitives.
//!
//! Tracks predominant melodic pitch candidates across frames (pitch class, cents deviation,
//! contour slope, vocal association), and evaluates pairwise melodic interval consonance.

use crate::automix::analysis::chroma::CHROMA_PITCH_NAMES;

/// Predominant melodic pitch evidence for a single analysis frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MelodicPitchEvidence {
    /// Timestamp in seconds.
    pub timestamp_secs: f32,
    /// Dominant fundamental frequency in Hz (0.0 if unvoiced/percussive).
    pub pitch_hz: f32,
    /// Pitch class index (0 for C, 1 for C#, ..., 11 for B).
    pub pitch_class: u8,
    /// Fractional deviation in cents [-50.0, +50.0].
    pub cents_deviation: f32,
    /// Pitch salience / confidence in [0.0, 1.0].
    pub confidence: f32,
    /// Whether this melodic pitch coincides with active vocal evidence.
    pub is_vocal_associated: bool,
    /// Pitch contour slope in semitones per second (positive = rising, negative = falling).
    pub contour_slope: f32,
}

impl Default for MelodicPitchEvidence {
    fn default() -> Self {
        Self {
            timestamp_secs: 0.0,
            pitch_hz: 0.0,
            pitch_class: 0,
            cents_deviation: 0.0,
            confidence: 0.0,
            is_vocal_associated: false,
            contour_slope: 0.0,
        }
    }
}

impl MelodicPitchEvidence {
    /// Pitch class name (e.g. "C", "F#").
    pub fn pitch_name(&self) -> &'static str {
        CHROMA_PITCH_NAMES[self.pitch_class as usize]
    }
}

/// Evaluator of pairwise melodic compatibility across overlap windows.
pub struct MelodicCompatibilityEvaluator;

impl MelodicCompatibilityEvaluator {
    /// Interval consonance table (index = semitone difference 0..=11):
    /// 0: Unison (1.00)
    /// 1: Minor 2nd (0.05 - clash)
    /// 2: Major 2nd (0.50 - mild passing tone)
    /// 3: Minor 3rd (0.90 - consonant)
    /// 4: Major 3rd (0.95 - highly consonant)
    /// 5: Perfect 4th (0.85 - consonant)
    /// 6: Tritone (0.15 - strong clash)
    /// 7: Perfect 5th (0.95 - highly consonant)
    /// 8: Minor 6th (0.85 - consonant)
    /// 9: Major 6th (0.90 - consonant)
    /// 10: Minor 7th (0.60 - harmonic color)
    /// 11: Major 7th (0.10 - sharp clash)
    const INTERVAL_CONSONANCE: [f32; 12] = [
        1.00, 0.05, 0.50, 0.90, 0.95, 0.85, 0.15, 0.95, 0.85, 0.90, 0.60, 0.10,
    ];

    /// Evaluates simultaneous melodic compatibility score in [0.0, 1.0].
    ///
    /// Takes two synchronized slices of melodic pitch evidence over an overlap window.
    pub fn evaluate(
        melodies_a: &[MelodicPitchEvidence],
        melodies_b: &[MelodicPitchEvidence],
    ) -> (f32, f32) {
        if melodies_a.is_empty() || melodies_b.is_empty() {
            // Neutral score if no melodic evidence
            return (0.75, 0.0);
        }

        let n = melodies_a.len().min(melodies_b.len());
        let mut total_score = 0.0f32;
        let mut total_weight = 0.0f32;
        let mut conflict_count = 0usize;

        for i in 0..n {
            let m_a = &melodies_a[i];
            let m_b = &melodies_b[i];

            // Only evaluate frames where both tracks have confident melodic pitches
            if m_a.confidence >= 0.30 && m_b.confidence >= 0.30 && m_a.pitch_hz > 50.0 && m_b.pitch_hz > 50.0 {
                let diff = (m_a.pitch_class as i8 - m_b.pitch_class as i8).unsigned_abs() as usize % 12;
                let consonance = Self::INTERVAL_CONSONANCE[diff];

                // Extra penalty if both are prominent vocal melodies clashing
                let vocal_penalty = if m_a.is_vocal_associated && m_b.is_vocal_associated && consonance < 0.50 {
                    0.25
                } else {
                    0.0
                };

                let frame_score = (consonance - vocal_penalty).clamp(0.0, 1.0);
                let w = m_a.confidence * m_b.confidence;

                total_score += frame_score * w;
                total_weight += w;

                if consonance <= 0.15 {
                    conflict_count += 1;
                }
            }
        }

        if total_weight < 1e-4 {
            (0.75, 0.0) // Neutral score, zero confidence
        } else {
            let conflict_penalty = (conflict_count as f32 / n.max(1) as f32 * 0.40).min(0.40);
            let avg_score = ((total_score / total_weight) - conflict_penalty).clamp(0.0, 1.0);
            let confidence = (total_weight / (n as f32 * 0.50)).min(1.0);
            (avg_score, confidence)
        }
    }
}
