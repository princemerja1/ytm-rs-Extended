//! Confidence scoring and unpitched / beatless audio rejection for rhythmic analysis.

/// Formal rhythmic confidence scores and validity indicators.
#[derive(Clone, Debug, PartialEq)]
pub struct RhythmConfidence {
    /// Confidence in primary tempo estimation [0.0, 1.0].
    pub tempo_confidence: f32,
    /// Confidence in beat grid alignment and regularity [0.0, 1.0].
    pub beat_grid_confidence: f32,
    /// Confidence in downbeat phase identification [0.0, 1.0].
    pub downbeat_confidence: f32,
    /// Confidence in phrase boundary grouping [0.0, 1.0].
    pub phrase_confidence: f32,
    /// Whether the signal contains discernible, periodic musical rhythm.
    /// False for silence, pure white/pink noise, unmetered ambient soundscapes, or speech.
    pub is_rhythmic: bool,
    /// Optional explanatory diagnostic reason when rhythmic rejection triggers.
    pub rejection_reason: Option<String>,
}

impl Default for RhythmConfidence {
    fn default() -> Self {
        Self {
            tempo_confidence: 0.0,
            beat_grid_confidence: 0.0,
            downbeat_confidence: 0.0,
            phrase_confidence: 0.0,
            is_rhythmic: false,
            rejection_reason: Some("Unanalyzed".to_string()),
        }
    }
}

impl RhythmConfidence {
    /// Composite rhythm confidence across tempo, grid, downbeat, and phrases.
    pub fn composite(&self) -> f32 {
        if !self.is_rhythmic {
            return 0.0;
        }
        (self.tempo_confidence * 0.35
            + self.beat_grid_confidence * 0.35
            + self.downbeat_confidence * 0.20
            + self.phrase_confidence * 0.10)
            .clamp(0.0, 1.0)
    }

    /// Evaluate rhythmic validity from envelope statistics and periodicity sharpness.
    pub fn evaluate(
        envelope: &[f32],
        norm_acf_peak: f32,
        beat_interval_cv: f32,
        overall_rms: f32,
    ) -> Self {
        // 1. Silence check: RMS < -60 dBFS (~0.001 linear)
        if overall_rms < 1e-3 {
            return Self {
                tempo_confidence: 0.0,
                beat_grid_confidence: 0.0,
                downbeat_confidence: 0.0,
                phrase_confidence: 0.0,
                is_rhythmic: false,
                rejection_reason: Some("Signal energy is below audible threshold (silence)".to_string()),
            };
        }

        if envelope.len() < 32 {
            return Self {
                tempo_confidence: 0.0,
                beat_grid_confidence: 0.0,
                downbeat_confidence: 0.0,
                phrase_confidence: 0.0,
                is_rhythmic: false,
                rejection_reason: Some("Envelope duration is too short for rhythmic analysis".to_string()),
            };
        }

        // 2. Crest factor of novelty envelope (peakiness vs mean)
        let mean_env: f32 = envelope.iter().sum::<f32>() / envelope.len() as f32;
        let max_env: f32 = envelope.iter().copied().fold(0.0f32, f32::max);
        let variance: f32 = envelope
            .iter()
            .map(|&x| (x - mean_env) * (x - mean_env))
            .sum::<f32>()
            / envelope.len() as f32;
        let std_dev = variance.sqrt();

        let crest = if std_dev > 1e-6 {
            (max_env - mean_env) / std_dev
        } else {
            0.0
        };

        // If envelope is completely flat (e.g. constant tone, unmodulated noise)
        if crest < 1.4 || max_env < 1e-4 {
            return Self {
                tempo_confidence: 0.0,
                beat_grid_confidence: 0.0,
                downbeat_confidence: 0.0,
                phrase_confidence: 0.0,
                is_rhythmic: false,
                rejection_reason: Some(
                    "Novelty envelope has negligible crest factor (flat unaccented signal)".to_string(),
                ),
            };
        }

        // 3. Autocorrelation periodicity sharpness
        // norm_acf_peak is normalized peak ACF in tempo lag window [0.0, 1.0]
        if norm_acf_peak < 0.18 {
            return Self {
                tempo_confidence: 0.05,
                beat_grid_confidence: 0.05,
                downbeat_confidence: 0.0,
                phrase_confidence: 0.0,
                is_rhythmic: false,
                rejection_reason: Some(
                    "Autocorrelation shows no distinct periodic peak (aperiodic / noise)".to_string(),
                ),
            };
        }

        // Compute sub-confidences
        let tempo_conf = ((norm_acf_peak - 0.18) / 0.65).clamp(0.1, 1.0);
        let grid_conf = (1.0 - (beat_interval_cv * 2.5)).clamp(0.05, 1.0);

        Self {
            tempo_confidence: tempo_conf,
            beat_grid_confidence: grid_conf,
            downbeat_confidence: 0.0, // Populated after downbeat phase search
            phrase_confidence: 0.0,   // Populated after phrase analysis
            is_rhythmic: true,
            rejection_reason: None,
        }
    }
}
