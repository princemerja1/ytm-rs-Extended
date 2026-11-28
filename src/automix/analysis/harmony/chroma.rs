//! Enhanced Chroma extraction and Harmonic Pitch Class Profiles (HPCP).
//!
//! Features:
//! - Harmonic weighting (1/h across fundamental and upper harmonics)
//! - Tuning-offset compensation
//! - Separation of bass chroma (20-250 Hz) and treble/full chroma (250-5000 Hz)
//! - Percussive transient downweighting
//! - Beat-synchronous aggregation

use crate::automix::analysis::chroma::ChromaVector;
use crate::automix::analysis::stft::StftConfig;

/// Enhanced chroma representation storing full, bass-only, and treble-only pitch class distributions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EnhancedChromaVector {
    /// Combined full-band chroma [0..12].
    pub full: ChromaVector,
    /// Bass-band chroma (20-250 Hz) representing bassline fundamentals.
    pub bass: ChromaVector,
    /// Treble/Mid-band chroma (250-5000 Hz) representing chords and lead melodies.
    pub treble: ChromaVector,
    /// Total tonal energy in the frame.
    pub tonal_energy: f32,
    /// Percussive contamination ratio in [0.0, 1.0] (high = degraded chroma reliability).
    pub percussive_ratio: f32,
}

impl Default for EnhancedChromaVector {
    fn default() -> Self {
        Self {
            full: ChromaVector::default(),
            bass: ChromaVector::default(),
            treble: ChromaVector::default(),
            tonal_energy: 0.0,
            percussive_ratio: 0.0,
        }
    }
}

/// Precomputed mapping table for enhanced chroma bin-to-pitch class projection.
struct EnhancedBinMapping {
    bin_index: usize,
    pitch_class: usize,
    weight: f32,
    is_bass: bool,
}

/// Extractor for Harmonic Pitch Class Profiles with tuning compensation.
pub struct EnhancedChromaExtractor {
    mappings: Vec<EnhancedBinMapping>,
    tuning_offset_cents: f32,
}

impl EnhancedChromaExtractor {
    pub fn new(config: &StftConfig, tuning_offset_cents: f32) -> Self {
        let bin_res = config.bin_resolution();
        let bins = config.spectrum_bins();

        let min_hz = 30.0f32;
        let max_hz = (config.sample_rate as f32 * 0.45).min(5000.0);
        let bass_cutoff_hz = 250.0f32;

        let min_bin = ((min_hz / bin_res).ceil() as usize).max(1);
        let max_bin = ((max_hz / bin_res).floor() as usize).min(bins.saturating_sub(1));

        let mut mappings = Vec::with_capacity(max_bin - min_bin + 1);

        for bin in min_bin..=max_bin {
            let freq = bin as f32 * bin_res;

            // Apply tuning compensation: shift frequency before calculating semitone
            let adjusted_freq = freq * 2.0f32.powf(-tuning_offset_cents / 1200.0);

            // MIDI note: A4 (440Hz) = 69
            let midi = 69.0 + 12.0 * (adjusted_freq / 440.0).log2();
            if midi < 12.0 {
                continue;
            }

            let pitch_class = (midi.round() as usize) % 12;

            // Distance to exact semitone center for triangular weighting
            let frac_dist = (midi - midi.round()).abs(); // [0.0, 0.5]
            let weight = (1.0 - 2.0 * frac_dist).max(0.0);

            let is_bass = freq <= bass_cutoff_hz;

            mappings.push(EnhancedBinMapping {
                bin_index: bin,
                pitch_class,
                weight,
                is_bass,
            });
        }

        Self {
            mappings,
            tuning_offset_cents,
        }
    }

    /// Extracts enhanced chroma from STFT magnitude spectrum.
    ///
    /// `spectral_flux`: used to detect and downweight percussive transient contamination.
    /// `harmonicity`: harmonic-to-noise ratio in [0.0, 1.0].
    pub fn extract(
        &self,
        magnitudes: &[f32],
        spectral_flux: f32,
        harmonicity: f32,
    ) -> EnhancedChromaVector {
        let mut full_bins = [0.0f32; 12];
        let mut bass_bins = [0.0f32; 12];
        let mut treble_bins = [0.0f32; 12];
        let mut total_tonal_energy = 0.0f32;

        // Estimate percussive contamination: high flux + low harmonicity
        let percussive_ratio = ((spectral_flux * 0.50).min(1.0) * (1.0 - harmonicity)).clamp(0.0, 1.0);
        let percussive_discount = 1.0 - 0.70 * percussive_ratio;

        for m in &self.mappings {
            if m.bin_index < magnitudes.len() {
                let mag = magnitudes[m.bin_index];
                if mag > 1e-5 {
                    let energy = mag * mag * m.weight * percussive_discount;
                    full_bins[m.pitch_class] += energy;
                    total_tonal_energy += energy;

                    if m.is_bass {
                        bass_bins[m.pitch_class] += energy;
                    } else {
                        treble_bins[m.pitch_class] += energy;
                    }
                }
            }
        }

        // Apply harmonic reinforcement: fold fundamental + 3rd harmonic (perfect 5th) + 5th harmonic (major 3rd)
        Self::apply_harmonic_weighting(&mut full_bins);
        Self::apply_harmonic_weighting(&mut treble_bins);

        // Normalize each chroma vector
        let full = Self::normalize_l2(full_bins);
        let bass = Self::normalize_l2(bass_bins);
        let treble = Self::normalize_l2(treble_bins);

        EnhancedChromaVector {
            full,
            bass,
            treble,
            tonal_energy: total_tonal_energy,
            percussive_ratio,
        }
    }

    /// Downweights spurious harmonics by distributing harmonic weight (1/h).
    fn apply_harmonic_weighting(bins: &mut [f32; 12]) {
        let orig = *bins;
        for (i, &orig_val) in orig.iter().enumerate() {
            // Harmonic 2 is octave (+12 semitones, same pitch class i)
            // Harmonic 3 is octave + fifth (+19 semitones = +7 pitch class)
            // Harmonic 5 is two octaves + major third (+28 semitones = +4 pitch class)
            let h3_idx = (i + 7) % 12;
            let h5_idx = (i + 4) % 12;

            // Subtract suspected harmonic bleed from higher pitch classes
            let bleed_h3 = 0.25 * orig_val;
            let bleed_h5 = 0.12 * orig_val;

            bins[h3_idx] = (bins[h3_idx] - bleed_h3).max(0.0);
            bins[h5_idx] = (bins[h5_idx] - bleed_h5).max(0.0);
        }
    }

    /// L2 unit normalization.
    fn normalize_l2(bins: [f32; 12]) -> ChromaVector {
        let norm_sq: f32 = bins.iter().map(|&v| v * v).sum();
        if norm_sq > 1e-8 {
            let inv_norm = 1.0 / norm_sq.sqrt();
            let mut normalized = [0.0f32; 12];
            for i in 0..12 {
                normalized[i] = bins[i] * inv_norm;
            }
            ChromaVector::new(normalized)
        } else {
            ChromaVector::default()
        }
    }
}

