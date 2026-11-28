//! Harmonicity and voiced acoustic evidence extraction.

/// Harmonicity estimator operating on short-time audio waveforms.
pub struct HarmonicityEstimator {
    min_lag: usize,
    max_lag: usize,
}

impl HarmonicityEstimator {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000) as f32;
        // Human vocal pitch range: 80 Hz (deep male bass) to 800 Hz (high soprano)
        let min_lag = (sr / 800.0).floor().max(2.0) as usize;
        let max_lag = (sr / 80.0).ceil() as usize;

        Self { min_lag, max_lag }
    }

    /// Compute normalized square difference function (NSDF) and harmonicity score.
    ///
    /// Returns (harmonicity [0.0, 1.0], best_lag, pitch_confidence [0.0, 1.0]).
    pub fn evaluate(&self, window: &[f32]) -> (f32, usize, f32) {
        let n = window.len();
        if n <= self.max_lag * 2 {
            return (0.0, 0, 0.0);
        }

        let max_lag = self.max_lag.min(n / 2);
        let min_lag = self.min_lag.min(max_lag);

        // Autocorrelation and energy computation
        let mut r = Vec::with_capacity(max_lag + 1);
        let mut m = Vec::with_capacity(max_lag + 1);

        for lag in 0..=max_lag {
            let mut sum_r = 0.0f32;
            let mut sum_m = 0.0f32;
            let count = n - lag;

            for i in 0..count {
                let x0 = window[i];
                let x1 = window[i + lag];
                sum_r += x0 * x1;
                sum_m += x0 * x0 + x1 * x1;
            }

            r.push(sum_r);
            m.push(sum_m);
        }

        // NSDF = 2 * r[lag] / m[lag]
        let mut best_lag = 0usize;
        let mut best_nsdf = -1.0f32;

        for lag in min_lag..=max_lag {
            let denom = m[lag].max(1e-6);
            let nsdf = (2.0 * r[lag]) / denom;

            if nsdf > best_nsdf {
                best_nsdf = nsdf;
                best_lag = lag;
            }
        }

        let harmonicity = best_nsdf.clamp(0.0, 1.0);
        let confidence = if harmonicity > 0.45 {
            ((harmonicity - 0.45) / 0.50).clamp(0.0, 1.0)
        } else {
            0.0
        };

        (harmonicity, best_lag, confidence)
    }
}
