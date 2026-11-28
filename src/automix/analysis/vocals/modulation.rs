//! Syllabic temporal modulation tracking.

/// Syllabic amplitude modulation tracker.
///
/// Human speech and singing exhibit characteristic amplitude modulation at 3.0 Hz - 8.0 Hz.
pub struct ModulationTracker {
    rms_history: Vec<f32>,
    history_capacity: usize,
    hop_duration_secs: f32,
}

impl ModulationTracker {
    pub fn new(hop_duration_secs: f32, window_duration_secs: f32) -> Self {
        let capacity = ((window_duration_secs / hop_duration_secs.max(1e-3)).ceil() as usize).max(16);
        Self {
            rms_history: Vec::with_capacity(capacity),
            history_capacity: capacity,
            hop_duration_secs,
        }
    }

    /// Feed a new frame RMS value.
    pub fn feed(&mut self, rms: f32) {
        if self.rms_history.len() >= self.history_capacity {
            self.rms_history.remove(0);
        }
        self.rms_history.push(rms);
    }

    /// Evaluate syllabic rate modulation strength in [0.0, 1.0].
    pub fn evaluate_modulation(&self) -> f32 {
        if self.rms_history.len() < 16 || self.hop_duration_secs <= 0.0 {
            return 0.0;
        }

        let n = self.rms_history.len();
        let mean_rms: f32 = self.rms_history.iter().sum::<f32>() / n as f32;
        if mean_rms < 1e-4 {
            return 0.0;
        }

        // Zero-mean RMS fluctuations
        let detrended: Vec<f32> = self.rms_history.iter().map(|&x| x - mean_rms).collect();

        // Autocorrelation over lags corresponding to 3.0 Hz - 8.0 Hz (period ~ 125 ms - 333 ms)
        let min_lag = ((1.0 / 8.0) / self.hop_duration_secs).floor().max(1.0) as usize;
        let max_lag = ((1.0 / 3.0) / self.hop_duration_secs).ceil() as usize;

        let mut r0 = 0.0f32;
        for &d in &detrended {
            r0 += d * d;
        }
        r0 /= n as f32;
        if r0 < 1e-6 {
            return 0.0;
        }

        let mut max_mod_acf = 0.0f32;
        for lag in min_lag..=max_lag.min(n / 2) {
            let mut sum = 0.0f32;
            let count = n - lag;
            for i in 0..count {
                sum += detrended[i] * detrended[i + lag];
            }
            let val = (sum / count as f32) / r0;
            if val > max_mod_acf {
                max_mod_acf = val;
            }
        }

        max_mod_acf.clamp(0.0, 1.0)
    }
}
