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
        let bin_2500 = self.hz_to_bin(2500.0);
        let bin_3500 = self.hz_to_bin(3500.0);
        let bin_4000 = self.hz_to_bin(4000.0);

        let mut total_energy = 0.0f32;
        let mut formant_energy = 0.0f32;
        let mut singers_energy = 0.0f32;
        let mut low_energy = 0.0f32;
        let mut high_energy = 0.0f32;

        let mut max_bin_pwr = 0.0f32;
        let mut second_bin_pwr = 0.0f32;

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
            if i >= bin_2500 && i <= bin_3500 {
                singers_energy += pwr;
            }
            if i < bin_150 {
                low_energy += pwr;
            } else if i > bin_4000 {
                high_energy += pwr;
            }
        }

        // Monochromatic tone penalty: if top 2 bins contain > 80% of energy, it's a pure sine/synth
        let mono_penalty = if total_energy > 1e-6 && (max_bin_pwr + second_bin_pwr) / total_energy > 0.80 {
            0.15f32
        } else {
            1.0f32
        };

        let formant_ratio = if total_energy > 1e-6 {
            ((formant_energy / total_energy) * mono_penalty).clamp(0.0, 1.0)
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
