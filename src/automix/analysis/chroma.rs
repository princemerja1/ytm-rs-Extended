//! Chroma vector extraction (12-semitone pitch class profiles).
//!
//! Maps STFT magnitude spectra to 12 harmonic pitch classes (C, C#, D, D#, E, F, F#, G, G#, A, A#, B)
//! with precomputed bin-to-pitch tables and L2 unit vector normalization.

use crate::automix::analysis::stft::StftConfig;

/// Pitch class labels for convenience and logging.
pub const CHROMA_PITCH_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];

/// 12-element normalized harmonic pitch class distribution.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChromaVector {
    pub values: [f32; 12],
}

impl Default for ChromaVector {
    fn default() -> Self {
        Self { values: [0.0; 12] }
    }
}

impl ChromaVector {
    pub fn new(values: [f32; 12]) -> Self {
        Self { values }
    }

    /// Dominant pitch class index in `0..12`.
    pub fn dominant_pitch_class(&self) -> usize {
        let mut best_idx = 0;
        let mut best_val = self.values[0];
        for (i, &v) in self.values.iter().enumerate().skip(1) {
            if v > best_val {
                best_val = v;
                best_idx = i;
            }
        }
        best_idx
    }

    /// Dominant pitch class name (e.g. "C", "F#", "A").
    pub fn dominant_pitch_name(&self) -> &'static str {
        CHROMA_PITCH_NAMES[self.dominant_pitch_class()]
    }

    /// Cosine similarity between two chroma vectors [0.0, 1.0].
    pub fn cosine_similarity(&self, other: &Self) -> f32 {
        let dot: f32 = self.values.iter().zip(other.values.iter()).map(|(&a, &b)| a * b).sum();
        let norm_a: f32 = self.values.iter().map(|&a| a * a).sum::<f32>().sqrt();
        let norm_b: f32 = other.values.iter().map(|&b| b * b).sum::<f32>().sqrt();
        if norm_a > 1e-6 && norm_b > 1e-6 {
            (dot / (norm_a * norm_b)).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

/// Precomputed mapping from STFT bin index to semitone index.
struct ChromaBinMapping {
    bin_index: usize,
    semitone: usize,
    weight: f32,
}

/// Chroma extractor preallocating mapping tables.
pub struct ChromaExtractor {
    mappings: Vec<ChromaBinMapping>,
    f_min: f32,
    f_max: f32,
}

impl ChromaExtractor {
    pub fn new(config: &StftConfig) -> Self {
        // Standard musical range: A1 (55 Hz) to C8 (4186 Hz)
        let f_min = 55.0f32;
        let f_max = (config.sample_rate as f32 * 0.45).min(4_186.0);
        let bin_res = config.bin_resolution();
        let bins = config.spectrum_bins();

        let mut mappings = Vec::new();

        for k in 0..bins {
            let freq = k as f32 * bin_res;
            if freq >= f_min && freq <= f_max {
                // MIDI note number = 69 + 12 * log2(freq / 440.0)
                let midi = 69.0 + 12.0 * (freq / 440.0).log2();
                let semitone_round = midi.round() as i32;
                let semitone = (((semitone_round % 12) + 12) % 12) as usize;

                // Center proximity weighting (triangular rolloff from semitone center)
                let dist = (midi - semitone_round as f32).abs();
                let weight = (1.0 - dist * 2.0).max(0.1);

                mappings.push(ChromaBinMapping {
                    bin_index: k,
                    semitone,
                    weight,
                });
            }
        }

        Self {
            mappings,
            f_min,
            f_max,
        }
    }

    pub fn f_min(&self) -> f32 {
        self.f_min
    }

    pub fn f_max(&self) -> f32 {
        self.f_max
    }

    /// Extract a normalized 12-element chroma vector from an STFT magnitude spectrum.
    ///
    /// Performs ZERO heap allocations.
    pub fn extract_frame(&self, magnitude_spectrum: &[f32]) -> ChromaVector {
        let mut raw = [0.0f32; 12];

        for m in &self.mappings {
            if m.bin_index < magnitude_spectrum.len() {
                let mag = magnitude_spectrum[m.bin_index];
                // Energy is power (|X|^2)
                raw[m.semitone] += mag * mag * m.weight;
            }
        }

        // L2 normalization
        let sum_sq: f32 = raw.iter().map(|&v| v * v).sum();
        if sum_sq > 1e-9 {
            let inv_norm = 1.0 / sum_sq.sqrt();
            for v in raw.iter_mut() {
                *v *= inv_norm;
            }
        }

        ChromaVector::new(raw)
    }

    /// Average multiple chroma vectors into a single normalized summary chroma vector.
    pub fn summarize(&self, frames: &[ChromaVector]) -> ChromaVector {
        if frames.is_empty() {
            return ChromaVector::default();
        }

        let mut sum = [0.0f32; 12];
        for f in frames {
            for (i, &v) in f.values.iter().enumerate() {
                sum[i] += v;
            }
        }

        let sum_sq: f32 = sum.iter().map(|&v| v * v).sum();
        if sum_sq > 1e-9 {
            let inv_norm = 1.0 / sum_sq.sqrt();
            for v in sum.iter_mut() {
                *v *= inv_norm;
            }
        }

        ChromaVector::new(sum)
    }
}
