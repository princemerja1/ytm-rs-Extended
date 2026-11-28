//! Shared Short-Time Fourier Transform (STFT) pipeline for musical feature extraction.
//!
//! Uses `realfft` for FFT forward transformation with zero allocations during steady-state
//! processing, Hann windowing, and instant computation of spectral flux, centroid, and flatness.

use std::f32::consts::PI;
use std::sync::Arc;

use realfft::num_complex::Complex;
use realfft::{RealFftPlanner, RealToComplex};

/// Window function used for STFT framing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum WindowKind {
    #[default]
    Hann,
    Hamming,
    Blackman,
}

impl WindowKind {
    pub fn generate(&self, len: usize) -> Vec<f32> {
        if len == 0 {
            return Vec::new();
        }
        let inv_n = 1.0 / (len - 1).max(1) as f32;
        match self {
            Self::Hann => (0..len)
                .map(|i| 0.5 * (1.0 - (2.0 * PI * i as f32 * inv_n).cos()))
                .collect(),
            Self::Hamming => (0..len)
                .map(|i| 0.54 - 0.46 * (2.0 * PI * i as f32 * inv_n).cos())
                .collect(),
            Self::Blackman => (0..len)
                .map(|i| {
                    0.42 - 0.5 * (2.0 * PI * i as f32 * inv_n).cos()
                        + 0.08 * (4.0 * PI * i as f32 * inv_n).cos()
                })
                .collect(),
        }
    }
}

/// Configuration parameters for STFT analysis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StftConfig {
    pub sample_rate: u32,
    pub n_fft: usize,
    pub hop_size: usize,
    pub window: WindowKind,
}

impl Default for StftConfig {
    fn default() -> Self {
        Self {
            sample_rate: 22_050,
            n_fft: 1024,
            hop_size: 512,
            window: WindowKind::Hann,
        }
    }
}

impl StftConfig {
    pub fn for_rate(sample_rate: u32) -> Self {
        match sample_rate {
            r if r <= 16_000 => Self {
                sample_rate: r,
                n_fft: 1024,
                hop_size: 256,
                window: WindowKind::Hann,
            },
            r if r <= 24_000 => Self {
                sample_rate: r,
                n_fft: 1024,
                hop_size: 512,
                window: WindowKind::Hann,
            },
            r => Self {
                sample_rate: r,
                n_fft: 2048,
                hop_size: 512,
                window: WindowKind::Hann,
            },
        }
    }

    /// Frequency resolution in Hertz per FFT bin (`sample_rate / n_fft`).
    #[inline]
    pub fn bin_resolution(&self) -> f32 {
        self.sample_rate as f32 / self.n_fft as f32
    }

    /// Center frequency in Hertz for bin index `k`.
    #[inline]
    pub fn bin_frequency(&self, k: usize) -> f32 {
        k as f32 * self.bin_resolution()
    }

    /// Number of complex spectrum bins (`n_fft / 2 + 1`).
    #[inline]
    pub fn spectrum_bins(&self) -> usize {
        self.n_fft / 2 + 1
    }

    /// Frame duration in seconds (`hop_size / sample_rate`).
    #[inline]
    pub fn hop_duration_secs(&self) -> f32 {
        self.hop_size as f32 / self.sample_rate as f32
    }
}

/// Instantaneous spectral metrics computed from a single STFT magnitude frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SpectralFeatures {
    /// Half-wave rectified spectral difference from the previous frame.
    pub spectral_flux: f32,
    /// Log-compressed low-band (30-250 Hz) onset flux (kick / bass attacks).
    pub low_band_flux: f32,
    /// Log-compressed mid-band (250-2500 Hz) onset flux (snare / chord / percussive attacks).
    pub mid_band_flux: f32,
    /// Log-compressed broadband spectral flux (SuperFlux-style dynamic compression).
    pub log_spectral_flux: f32,
    /// Center of mass of the spectrum in Hertz (brightness indicator).
    pub spectral_centroid: f32,
    /// Ratio of geometric to arithmetic mean of spectrum (tonal vs noise).
    pub spectral_flatness: f32,
    /// Normalized High Frequency Content measure (scale-matched to spectral flux).
    pub high_frequency_content: f32,
    /// Total spectral frame power.
    pub total_energy: f32,
}

/// Shared STFT processing engine with preallocated work buffers.
pub struct StftProcessor {
    config: StftConfig,
    plan: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    /// Preallocated time-domain windowed scratch buffer (`n_fft`).
    windowed_buf: Vec<f32>,
    /// Preallocated complex frequency spectrum (`n_fft / 2 + 1`).
    complex_spec: Vec<Complex<f32>>,
    /// Current frame magnitude spectrum (`n_fft / 2 + 1`).
    magnitude: Vec<f32>,
    /// Previous frame magnitude spectrum (`n_fft / 2 + 1`) for flux computation.
    prev_magnitude: Vec<f32>,
    /// Frame counter processed so far.
    frame_count: usize,
}

impl StftProcessor {
    pub fn new(config: StftConfig) -> Self {
        let mut planner = RealFftPlanner::<f32>::new();
        let plan = planner.plan_fft_forward(config.n_fft);
        let window = config.window.generate(config.n_fft);
        let bins = config.spectrum_bins();

        Self {
            config,
            plan,
            window,
            windowed_buf: vec![0.0; config.n_fft],
            complex_spec: vec![Complex::new(0.0, 0.0); bins],
            magnitude: vec![0.0; bins],
            prev_magnitude: vec![0.0; bins],
            frame_count: 0,
        }
    }

    pub fn config(&self) -> &StftConfig {
        &self.config
    }

    pub fn frame_count(&self) -> usize {
        self.frame_count
    }

    pub fn magnitude_spectrum(&self) -> &[f32] {
        &self.magnitude
    }

    /// Reset internal state (e.g. at track boundaries).
    pub fn reset(&mut self) {
        self.frame_count = 0;
        self.magnitude.fill(0.0);
        self.prev_magnitude.fill(0.0);
    }

    /// Process a single analysis window of length `n_fft` into the internal
    /// magnitude spectrum and calculate spectral features.
    ///
    /// Performs ZERO heap allocations.
    pub fn process_frame(&mut self, time_window: &[f32]) -> SpectralFeatures {
        let n = self.config.n_fft;
        debug_assert!(time_window.len() >= n, "time_window must have at least n_fft samples");

        // 1. Apply precomputed window
        for (i, &w) in self.window.iter().enumerate().take(n) {
            self.windowed_buf[i] = time_window[i] * w;
        }

        // 2. Compute forward real-to-complex FFT
        let _ = self.plan.process(&mut self.windowed_buf, &mut self.complex_spec);

        // 3. Compute magnitude spectrum and swap previous frame
        std::mem::swap(&mut self.prev_magnitude, &mut self.magnitude);

        let bins = self.complex_spec.len();
        let mut total_mag = 0.0f32;
        let mut weighted_sum = 0.0f32;
        let mut flux_acc = 0.0f32;
        let mut log_flux_acc = 0.0f32;
        let mut low_flux_acc = 0.0f32;
        let mut mid_flux_acc = 0.0f32;
        let mut hfc_acc = 0.0f32;
        let mut power_sum = 0.0f32;
        let mut log_power_sum = 0.0f32;

        let bin_res = self.config.bin_resolution();
        let eps = 1e-9f32;
        let inv_bins = 1.0 / (bins.max(1) as f32);
        // Scale-aware log compression factor (~0.05 at n_fft=1024) because realfft magnitudes
        // are unnormalized (O(n_fft)); avoids over-compressing kicks down to noise-floor level.
        let log_gamma = 50.0 / (n.max(1) as f32);

        for (k, c) in self.complex_spec.iter().enumerate() {
            let mag = (c.re * c.re + c.im * c.im).sqrt();
            self.magnitude[k] = mag;

            total_mag += mag;
            let freq = k as f32 * bin_res;
            weighted_sum += freq * mag;

            // Half-wave rectified linear and log-compressed multi-band spectral flux
            if self.frame_count > 0 {
                let prev = self.prev_magnitude[k];
                let diff = mag - prev;
                if diff > 0.0 {
                    flux_acc += diff;
                    // Scale-aware log-magnitude compression ln(1 + gamma*mag) preserves kick/snare dynamic contrast
                    let log_diff = (1.0 + log_gamma * mag).ln() - (1.0 + log_gamma * prev).ln();
                    if log_diff > 0.0 {
                        log_flux_acc += log_diff;
                        if (30.0..=250.0).contains(&freq) {
                            low_flux_acc += log_diff;
                        } else if (250.0..=2500.0).contains(&freq) {
                            mid_flux_acc += log_diff;
                        }
                    }
                }
            }

            // Normalized High Frequency Content: (k / N) * |X(k)| (linear scale-matched to flux)
            let power = mag * mag;
            power_sum += power;
            hfc_acc += ((k as f32 + 1.0) * inv_bins) * mag;
            log_power_sum += (power + eps).ln();
        }

        // Spectral Centroid
        let spectral_centroid = if total_mag > eps {
            weighted_sum / total_mag
        } else {
            0.0
        };

        // Spectral Flatness (Wiener entropy)
        let bins_f = bins as f32;
        let geometric_mean = (log_power_sum / bins_f).exp();
        let arithmetic_mean = power_sum / bins_f;
        let spectral_flatness = if arithmetic_mean > eps {
            (geometric_mean / arithmetic_mean).clamp(0.0, 1.0)
        } else {
            0.0
        };

        self.frame_count += 1;

        SpectralFeatures {
            spectral_flux: flux_acc,
            low_band_flux: low_flux_acc,
            mid_band_flux: mid_flux_acc,
            log_spectral_flux: log_flux_acc,
            spectral_centroid,
            spectral_flatness,
            high_frequency_content: hfc_acc,
            total_energy: power_sum,
        }
    }
}
