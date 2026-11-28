//! Spectral formant and envelope characterization for vocal presence.

/// Formant energy analyzer operating on STFT magnitude spectra.
pub struct FormantAnalyzer {
    sample_rate: u32,
    n_fft: usize,
}

impl FormantAnalyzer {
    pub fn new(sample_rate: u32, n_fft: usize) -> Self {
        Self { sample_rate, n_fft }
    }

    /// Convert frequency in Hz to FFT bin index.
    #[inline(always)]
    fn hz_to_bin(&self, hz: f32) -> usize {
        let bin = (hz * self.n_fft as f32 / self.sample_rate as f32).round() as usize;
        bin.min(self.n_fft / 2)
    }

    /// Evaluate formant energy ratios from magnitude spectrum.
    ///
    /// Returns (formant_energy_ratio [0.0, 1.0], singers_formant_ratio [0.0, 1.0], spectral_tilt).
    pub fn evaluate(&self, mag_spec: &[f32]) -> (f32, f32, f32) {
        if mag_spec.is_empty() {
            return (0.0, 0.0, 0.0);
        }

        let bin_150 = self.hz_to_bin(150.0);
        let bin_300 = self.hz_to_bin(300.0);
        let bin_900 = self.hz_to_bin(900.0);
        let bin_2500 = self.hz_to_bin(2500.0);
        let bin_3500 = self.hz_to_bin(3500.0);
        let bin_4000 = self.hz_to_bin(4000.0);

        let mut total_energy = 0.0f32;
        let mut formant_energy = 0.0f32;
        let mut f1_energy = 0.0f32;
        let mut f2_energy = 0.0f32;
        let mut singers_energy = 0.0f32;
        let mut low_energy = 0.0f32;
        let mut high_energy = 0.0f32;

        let mut max_bin_pwr = 0.0f32;
        let mut second_bin_pwr = 0.0f32;
        let mut vocal_log_sum = 0.0f32;
        let mut vocal_bin_count = 0usize;

        for (i, &mag) in mag_spec.iter().enumerate() {
            let pwr = mag * mag;
            total_energy += pwr;

            if pwr > max_bin_pwr {
                second_bin_pwr = max_bin_pwr;
                max_bin_pwr = pwr;
            } else if pwr > second_bin_pwr {
                second_bin_pwr = pwr;
            }

            if i >= bin_150 && i <= bin_4000 {
                formant_energy += pwr;
            }
            if i >= bin_300 && i <= bin_900 {
                f1_energy += pwr;
            }
            if i > bin_900 && i <= bin_2500 {
                f2_energy += pwr;
            }
            if i >= bin_2500 && i <= bin_3500 {
                singers_energy += pwr;
            }
            if i >= bin_300 && i <= bin_3500 {
                vocal_log_sum += (pwr + 1e-10).ln();
                vocal_bin_count += 1;
            }
            if i < bin_150 {
                low_energy += pwr;
            } else if i > bin_4000 {
                high_energy += pwr;
            }
        }

        // 1. Monochromatic tone penalty: if top 2 bins contain > 75% of energy, it's a pure sine/synth
        let mono_penalty = if total_energy > 1e-6 && (max_bin_pwr + second_bin_pwr) / total_energy > 0.75 {
            0.12f32
        } else {
            1.0f32
        };

        // 2. Vocal-band flatness penalty: broadband white noise / heavily distorted wall-of-sound has high flatness
        let vocal_arith = if vocal_bin_count > 0 {
            (f1_energy + f2_energy + singers_energy) / vocal_bin_count as f32
        } else {
            0.0
        };
        let vocal_geom = if vocal_bin_count > 0 {
            (vocal_log_sum / vocal_bin_count as f32).exp()
        } else {
            0.0
        };
        let vocal_flatness = if vocal_arith > 1e-9 {
            (vocal_geom / vocal_arith).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let noise_penalty = if vocal_flatness > 0.55 {
            (1.0 - (vocal_flatness - 0.55) * 1.8).clamp(0.15, 1.0)
        } else {
            1.0
        };

        // 3. Multi-formant balance: singing exhibits energy across both F1 (300-900 Hz) and F2/F3 (900-3500 Hz)
        let f12_total = f1_energy + f2_energy + singers_energy;
        let formant_balance = if f12_total > 1e-6 {
            let f1_share = f1_energy / f12_total;
            let f23_share = (f2_energy + singers_energy) / f12_total;
            // Balanced formant envelope (not purely low boom or purely high hiss)
            if f1_share > 0.08 && f23_share > 0.08 {
                1.0
            } else {
                0.55
            }
        } else {
            0.0
        };

        let formant_ratio = if total_energy > 1e-6 {
            ((formant_energy / total_energy) * mono_penalty * noise_penalty * formant_balance).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let singers_ratio = if formant_energy > 1e-6 {
            (singers_energy / formant_energy).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let spectral_tilt = if low_energy > 1e-6 {
            (high_energy / low_energy).clamp(0.0, 10.0)
        } else {
            1.0
        };

        (formant_ratio, singers_ratio, spectral_tilt)
    }
}
