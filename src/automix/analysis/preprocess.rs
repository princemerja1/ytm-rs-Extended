//! Audio preprocessing for musical feature extraction:
//! - Multi-channel interleaved PCM downmixing to mono
//! - Anti-aliased band-limited rational resampling / decimation
//! - Zero memory reallocation during streaming chunk processing

use std::f64::consts::PI;

/// Sinc filter half-width in zero-crossings for analysis downsampler.
/// 16 zero-crossings provide ~60 dB stopband rejection with minimal CPU cost on low-end hardware.
const SINC_ZEROS: usize = 16;
/// Oversampling resolution for precomputed sinc table.
const SINC_RES: usize = 64;
/// Kaiser window beta for analysis resampler.
const KAISER_BETA: f64 = 6.0;

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0f64;
    let mut term = 1.0f64;
    let half_x = 0.5 * x;
    for k in 1..=24 {
        let f = half_x / k as f64;
        term *= f * f;
        sum += term;
        if term < 1e-12 {
            break;
        }
    }
    sum
}

/// Precomputed Kaiser-windowed sinc kernel for anti-aliased downsampling.
#[derive(Clone, Debug)]
pub struct ResamplerKernel {
    table: Vec<f32>,
    pub half_width: usize,
    cutoff: f64,
}

impl ResamplerKernel {
    pub fn new(src_rate: u32, dst_rate: u32) -> Self {
        let ratio = dst_rate as f64 / src_rate as f64;
        let cutoff = ratio.min(1.0) * 0.90; // 90% Nyquist anti-aliasing cutoff
        let width = SINC_ZEROS as f64 / cutoff;
        let half = width.ceil() as usize;
        let len = (width * SINC_RES as f64).ceil() as usize + 2;
        let inv_i0_beta = 1.0 / bessel_i0(KAISER_BETA);
        let mut table = Vec::with_capacity(len);

        for i in 0..len {
            let x = i as f64 / SINC_RES as f64;
            let val = if x < width {
                let sinc = if x == 0.0 {
                    1.0
                } else {
                    let px = PI * cutoff * x;
                    px.sin() / px
                };
                let w = 1.0 - (x / width).powi(2);
                let kaiser = if w > 0.0 {
                    bessel_i0(KAISER_BETA * w.sqrt()) * inv_i0_beta
                } else {
                    0.0
                };
                (sinc * kaiser * cutoff) as f32
            } else {
                0.0f32
            };
            table.push(val);
        }

        Self {
            table,
            half_width: half,
            cutoff,
        }
    }

    #[inline(always)]
    pub fn lookup(&self, dist: f64) -> f32 {
        let abs_d = dist.abs();
        let idx_f = abs_d * SINC_RES as f64;
        let idx = idx_f as usize;
        if idx + 1 < self.table.len() {
            let frac = (idx_f - idx as f64) as f32;
            self.table[idx] * (1.0 - frac) + self.table[idx + 1] * frac
        } else if idx < self.table.len() {
            self.table[idx]
        } else {
            0.0
        }
    }
}

/// Streaming audio preprocessor for converting arbitrary multi-channel PCM to
/// single-channel analysis audio at a standardized sample rate (e.g. 16 kHz or 22.05 kHz).
pub struct AudioPreprocessor {
    src_channels: usize,
    src_rate: u32,
    dst_rate: u32,
    kernel: Option<ResamplerKernel>,
    /// Accumulated mono history for continuous sinc interpolation.
    history: Vec<f32>,
    /// Fractional phase in input sample units.
    phase: f64,
    /// Scratch buffer for mono conversion to avoid reallocations.
    mono_scratch: Vec<f32>,
}

impl AudioPreprocessor {
    pub fn new(src_channels: u16, src_rate: u32, dst_rate: u32) -> Self {
        let src_channels = (src_channels as usize).max(1);
        let kernel = if src_rate != dst_rate {
            Some(ResamplerKernel::new(src_rate, dst_rate))
        } else {
            None
        };
        let half = kernel.as_ref().map_or(0, |k| k.half_width);
        let mut history = Vec::with_capacity(half * 4 + 4096);
        history.resize(half, 0.0);

        Self {
            src_channels,
            src_rate,
            dst_rate,
            kernel,
            history,
            // Start phase at `half` so output sample 0 aligns directly with input sample 0 (zero group-delay bias).
            phase: half as f64,
            mono_scratch: Vec::with_capacity(4096),
        }
    }

    pub fn src_channels(&self) -> usize {
        self.src_channels
    }

    pub fn src_rate(&self) -> u32 {
        self.src_rate
    }

    pub fn dst_rate(&self) -> u32 {
        self.dst_rate
    }

    /// Reset internal history and phase (e.g. when seeking or changing tracks).
    pub fn reset(&mut self) {
        let half = self.kernel.as_ref().map_or(0, |k| k.half_width);
        self.history.clear();
        self.history.resize(half, 0.0);
        self.phase = half as f64;
        self.mono_scratch.clear();
    }

    /// Convert multi-channel interleaved slice to mono in-place into `output`.
    pub fn downmix_interleaved_to_mono(interleaved: &[f32], channels: usize, output: &mut Vec<f32>) {
        let frames = interleaved.len() / channels;
        output.clear();
        output.reserve(frames);

        if channels == 1 {
            output.extend_from_slice(&interleaved[..frames]);
        } else if channels == 2 {
            let inv_2 = 0.5f32;
            // Phase cancellation protection: detect if Mid energy is severely cancelled by out-of-phase audio
            let mut sum_mid_sq = 0.0f32;
            let mut sum_side_sq = 0.0f32;
            for chunk in interleaved.chunks_exact(2) {
                let m = (chunk[0] + chunk[1]) * inv_2;
                let s = (chunk[0] - chunk[1]) * inv_2;
                sum_mid_sq += m * m;
                sum_side_sq += s * s;
            }

            let use_side_blend = sum_side_sq > 1e-4 && sum_mid_sq < 0.05 * sum_side_sq;

            for chunk in interleaved.chunks_exact(2) {
                let m = (chunk[0] + chunk[1]) * inv_2;
                let val = if use_side_blend {
                    // Blend in side component to restore cancelled out-of-phase audio
                    m + (chunk[0] - chunk[1]) * 0.5 * inv_2
                } else {
                    m
                };
                output.push(val);
            }
        } else {
            let inv_ch = 1.0f32 / channels as f32;
            for chunk in interleaved.chunks_exact(channels) {
                let sum: f32 = chunk.iter().sum();
                output.push(sum * inv_ch);
            }
        }
    }

    /// Decompose stereo interleaved PCM into Mid (L+R)/2 and Side (L-R)/2 channels.
    pub fn downmix_interleaved_to_mid_side(
        interleaved: &[f32],
        mid: &mut Vec<f32>,
        side: &mut Vec<f32>,
    ) {
        let frames = interleaved.len() / 2;
        mid.clear();
        mid.reserve(frames);
        side.clear();
        side.reserve(frames);

        let inv_2 = 0.5f32;
        for chunk in interleaved.chunks_exact(2) {
            mid.push((chunk[0] + chunk[1]) * inv_2);
            side.push((chunk[0] - chunk[1]) * inv_2);
        }
    }

    /// Process an incoming chunk of interleaved multi-channel PCM, appending the
    /// downsampled mono output samples to `dst_out`.
    pub fn process_interleaved(&mut self, interleaved: &[f32], dst_out: &mut Vec<f32>) {
        let mut scratch = std::mem::take(&mut self.mono_scratch);
        Self::downmix_interleaved_to_mono(interleaved, self.src_channels, &mut scratch);
        self.process_mono(&scratch, dst_out);
        self.mono_scratch = scratch;
    }

    /// Process a mono stream, resampling to `dst_rate`.
    pub fn process_mono(&mut self, mono_in: &[f32], dst_out: &mut Vec<f32>) {
        let kernel = match &self.kernel {
            Some(k) => k,
            None => {
                // Same rate: pass through directly
                dst_out.extend_from_slice(mono_in);
                return;
            }
        };

        if mono_in.is_empty() {
            return;
        }

        self.history.extend_from_slice(mono_in);
        let half = kernel.half_width;
        let step = self.src_rate as f64 / self.dst_rate as f64;

        while (self.phase as usize) + half < self.history.len() {
            let center = self.phase;
            let center_idx = center.floor() as usize;
            let frac = center - center_idx as f64;

            let start = center_idx.saturating_sub(half);
            let end = (center_idx + half + 1).min(self.history.len());

            let mut acc = 0.0f32;
            let mut w_sum = 0.0f32;

            for j in start..end {
                let dist = (j as f64 - center_idx as f64) - frac;
                let w = kernel.lookup(dist);
                acc += self.history[j] * w;
                w_sum += w;
            }

            let sample = if w_sum.abs() > 1e-6 {
                acc / w_sum
            } else {
                acc
            };

            dst_out.push(sample);
            self.phase += step;
        }

        // Keep last `half` samples for seamless overlap with the next chunk
        let consumed = self.phase.floor() as usize;
        let drain_amount = consumed.saturating_sub(half);
        if drain_amount > 2048 {
            self.history.drain(..drain_amount);
            self.phase -= drain_amount as f64;
        }
    }

    /// One-shot utility to preprocess a complete audio buffer to mono at target rate.
    pub fn preprocess_all(
        interleaved: &[f32],
        src_channels: u16,
        src_rate: u32,
        dst_rate: u32,
    ) -> Vec<f32> {
        let mut preprocessor = Self::new(src_channels, src_rate, dst_rate);
        let mut out = Vec::with_capacity((interleaved.len() / (src_channels as usize).max(1) * dst_rate as usize) / src_rate as usize + 64);
        preprocessor.process_interleaved(interleaved, &mut out);
        out
    }
}
