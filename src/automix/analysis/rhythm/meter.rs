//! Meter identification (4/4, 3/4, 6/8, 5/4, 7/8, or Unknown).

/// Nominal musical meter classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum MeterKind {
    #[default]
    FourFour,
    ThreeFour,
    SixEight,
    FiveFour,
    SevenEight,
    Unknown,
}

impl MeterKind {
    pub fn name(&self) -> &'static str {
        match self {
            Self::FourFour => "4/4",
            Self::ThreeFour => "3/4",
            Self::SixEight => "6/8",
            Self::FiveFour => "5/4",
            Self::SevenEight => "7/8",
            Self::Unknown => "Unknown",
        }
    }

    pub fn beats_per_bar(&self) -> u16 {
        match self {
            Self::FourFour => 4,
            Self::ThreeFour => 3,
            Self::SixEight => 6,
            Self::FiveFour => 5,
            Self::SevenEight => 7,
            Self::Unknown => 4, // Default fallback
        }
    }
}

/// Meter specification with numerator, denominator, and statistical confidence.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Meter {
    pub kind: MeterKind,
    pub numerator: u16,
    pub denominator: u16,
    pub confidence: f32,
}

impl Default for Meter {
    fn default() -> Self {
        Self {
            kind: MeterKind::FourFour,
            numerator: 4,
            denominator: 4,
            confidence: 0.5,
        }
    }
}

impl Meter {
    pub fn new(kind: MeterKind, confidence: f32) -> Self {
        let (num, den) = match kind {
            MeterKind::FourFour => (4, 4),
            MeterKind::ThreeFour => (3, 4),
            MeterKind::SixEight => (6, 8),
            MeterKind::FiveFour => (5, 4),
            MeterKind::SevenEight => (7, 8),
            MeterKind::Unknown => (4, 4),
        };
        Self {
            kind,
            numerator: num,
            denominator: den,
            confidence: confidence.clamp(0.0, 1.0),
        }
    }

    /// Estimate meter from beat-synchronous onset strengths and energy accents.
    ///
    /// Evaluates candidate bar lengths M in [3, 4, 5, 6, 7] by correlating beat strengths
    /// at lag M, and checking downbeat vs weak-beat accent ratios.
    pub fn estimate(beat_strengths: &[f32], bass_ratios: &[f32]) -> Self {
        if beat_strengths.len() < 8 {
            return Self::default();
        }

        let n = beat_strengths.len();
        let candidate_lengths = [3usize, 4, 5, 6, 7];
        let mut scores = [0.0f32; 8];

        for &m in &candidate_lengths {
            if n <= m * 2 {
                continue;
            }

            // 1. Periodicity correlation at lag m across beat strengths
            let count = n - m;
            let mut corr_sum = 0.0f32;
            for i in 0..count {
                corr_sum += beat_strengths[i] * beat_strengths[i + m];
            }
            let norm_corr = corr_sum / count as f32;

            // 2. Metric accent patterning: evaluate downbeat prominence at stride m
            let mut best_accent_contrast = 0.0f32;
            for phase in 0..m {
                let mut downbeat_accent = 0.0f32;
                let mut downbeat_count = 0usize;
                let mut weak_accent = 0.0f32;
                let mut weak_count = 0usize;

                for (i, &str_val) in beat_strengths.iter().enumerate().take(n) {
                    let weight = str_val + bass_ratios.get(i).copied().unwrap_or(0.0);
                    if i % m == phase {
                        downbeat_accent += weight;
                        downbeat_count += 1;
                    } else {
                        weak_accent += weight;
                        weak_count += 1;
                    }
                }

                if downbeat_count > 0 && weak_count > 0 {
                    let down_avg = downbeat_accent / downbeat_count as f32;
                    let weak_avg = weak_accent / weak_count as f32;
                    let contrast = (down_avg - weak_avg).max(0.0);
                    if contrast > best_accent_contrast {
                        best_accent_contrast = contrast;
                    }
                }
            }

            // Composite score for meter hypothesis
            scores[m] = norm_corr * 0.5 + best_accent_contrast * 0.5;
        }

        // Apply Bayesian style common-meter prior:
        // ~85% of modern Western music is 4/4; ~10% is 3/4 or 6/8; ~5% is odd time.
        scores[4] *= 1.35;
        scores[3] *= 1.10;
        scores[6] *= 1.05;

        let mut best_m = 4usize;
        let mut best_score = scores[4];

        for &m in &candidate_lengths {
            if scores[m] > best_score {
                best_score = scores[m];
                best_m = m;
            }
        }

        let sum_scores: f32 = candidate_lengths.iter().map(|&m| scores[m]).sum();
        let confidence = if sum_scores > 1e-6 {
            (best_score / sum_scores).clamp(0.3, 0.98)
        } else {
            0.5
        };

        let kind = if confidence < 0.35 || best_score < 0.05 {
            MeterKind::Unknown
        } else {
            match best_m {
                3 => MeterKind::ThreeFour,
                4 => MeterKind::FourFour,
                5 => MeterKind::FiveFour,
                6 => MeterKind::SixEight,
                7 => MeterKind::SevenEight,
                _ => MeterKind::Unknown,
            }
        };

        Self::new(kind, confidence)
    }
}
