//! Musical key estimation across 24 conventional major and minor keys.
//!
//! Uses Krumhansl-Schmuckler (K-S) and Temperley tonal pitch-class profiles,
//! computing Pearson correlation coefficients against enhanced chroma vectors.

use crate::automix::analysis::chroma::{ChromaVector, CHROMA_PITCH_NAMES};

/// Mode of a musical key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum Mode {
    #[default]
    Major,
    Minor,
    Unknown,
}

impl Mode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Mode::Major => "Major",
            Mode::Minor => "Minor",
            Mode::Unknown => "Unknown",
        }
    }
}

/// The 24 conventional musical keys plus Unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum MusicalKey {
    #[default]
    Unknown,
    // Major keys
    CMajor,
    DbMajor,
    DMajor,
    EbMajor,
    EMajor,
    FMajor,
    FsMajor,
    GMajor,
    AbMajor,
    AMajor,
    BbMajor,
    BMajor,
    // Minor keys
    CMinor,
    CsMinor,
    DMinor,
    EbMinor,
    EMinor,
    FMinor,
    FsMinor,
    GMinor,
    AbMinor,
    AMinor,
    BbMinor,
    BMinor,
}

impl MusicalKey {
    /// All 24 keys in conventional ordering.
    pub const ALL_24: [MusicalKey; 24] = [
        MusicalKey::CMajor,
        MusicalKey::DbMajor,
        MusicalKey::DMajor,
        MusicalKey::EbMajor,
        MusicalKey::EMajor,
        MusicalKey::FMajor,
        MusicalKey::FsMajor,
        MusicalKey::GMajor,
        MusicalKey::AbMajor,
        MusicalKey::AMajor,
        MusicalKey::BbMajor,
        MusicalKey::BMajor,
        MusicalKey::CMinor,
        MusicalKey::CsMinor,
        MusicalKey::DMinor,
        MusicalKey::EbMinor,
        MusicalKey::EMinor,
        MusicalKey::FMinor,
        MusicalKey::FsMinor,
        MusicalKey::GMinor,
        MusicalKey::AbMinor,
        MusicalKey::AMinor,
        MusicalKey::BbMinor,
        MusicalKey::BMinor,
    ];

    /// Construct from tonic pitch class (0..11) and mode.
    pub fn from_tonic_and_mode(tonic: u8, mode: Mode) -> Self {
        let t = (tonic % 12) as usize;
        match mode {
            Mode::Major => match t {
                0 => MusicalKey::CMajor,
                1 => MusicalKey::DbMajor,
                2 => MusicalKey::DMajor,
                3 => MusicalKey::EbMajor,
                4 => MusicalKey::EMajor,
                5 => MusicalKey::FMajor,
                6 => MusicalKey::FsMajor,
                7 => MusicalKey::GMajor,
                8 => MusicalKey::AbMajor,
                9 => MusicalKey::AMajor,
                10 => MusicalKey::BbMajor,
                11 => MusicalKey::BMajor,
                _ => unreachable!(),
            },
            Mode::Minor => match t {
                0 => MusicalKey::CMinor,
                1 => MusicalKey::CsMinor,
                2 => MusicalKey::DMinor,
                3 => MusicalKey::EbMinor,
                4 => MusicalKey::EMinor,
                5 => MusicalKey::FMinor,
                6 => MusicalKey::FsMinor,
                7 => MusicalKey::GMinor,
                8 => MusicalKey::AbMinor,
                9 => MusicalKey::AMinor,
                10 => MusicalKey::BbMinor,
                11 => MusicalKey::BMinor,
                _ => unreachable!(),
            },
            Mode::Unknown => MusicalKey::Unknown,
        }
    }

    /// Tonic pitch class index (0 for C, 1 for C#, ..., 11 for B).
    pub fn tonic_pitch_class(&self) -> Option<u8> {
        match self {
            MusicalKey::CMajor | MusicalKey::CMinor => Some(0),
            MusicalKey::DbMajor | MusicalKey::CsMinor => Some(1),
            MusicalKey::DMajor | MusicalKey::DMinor => Some(2),
            MusicalKey::EbMajor | MusicalKey::EbMinor => Some(3),
            MusicalKey::EMajor | MusicalKey::EMinor => Some(4),
            MusicalKey::FMajor | MusicalKey::FMinor => Some(5),
            MusicalKey::FsMajor | MusicalKey::FsMinor => Some(6),
            MusicalKey::GMajor | MusicalKey::GMinor => Some(7),
            MusicalKey::AbMajor | MusicalKey::AbMinor => Some(8),
            MusicalKey::AMajor | MusicalKey::AMinor => Some(9),
            MusicalKey::BbMajor | MusicalKey::BbMinor => Some(10),
            MusicalKey::BMajor | MusicalKey::BMinor => Some(11),
            MusicalKey::Unknown => None,
        }
    }

    /// Mode of the key.
    pub fn mode(&self) -> Mode {
        match self {
            MusicalKey::CMajor
            | MusicalKey::DbMajor
            | MusicalKey::DMajor
            | MusicalKey::EbMajor
            | MusicalKey::EMajor
            | MusicalKey::FMajor
            | MusicalKey::FsMajor
            | MusicalKey::GMajor
            | MusicalKey::AbMajor
            | MusicalKey::AMajor
            | MusicalKey::BbMajor
            | MusicalKey::BMajor => Mode::Major,
            MusicalKey::CMinor
            | MusicalKey::CsMinor
            | MusicalKey::DMinor
            | MusicalKey::EbMinor
            | MusicalKey::EMinor
            | MusicalKey::FMinor
            | MusicalKey::FsMinor
            | MusicalKey::GMinor
            | MusicalKey::AbMinor
            | MusicalKey::AMinor
            | MusicalKey::BbMinor
            | MusicalKey::BMinor => Mode::Minor,
            MusicalKey::Unknown => Mode::Unknown,
        }
    }

    /// Standard string representation (e.g. "C Major", "A Minor").
    pub fn as_str(&self) -> &'static str {
        match self {
            MusicalKey::CMajor => "C Major",
            MusicalKey::DbMajor => "Db Major",
            MusicalKey::DMajor => "D Major",
            MusicalKey::EbMajor => "Eb Major",
            MusicalKey::EMajor => "E Major",
            MusicalKey::FMajor => "F Major",
            MusicalKey::FsMajor => "F# Major",
            MusicalKey::GMajor => "G Major",
            MusicalKey::AbMajor => "Ab Major",
            MusicalKey::AMajor => "A Major",
            MusicalKey::BbMajor => "Bb Major",
            MusicalKey::BMajor => "B Major",
            MusicalKey::CMinor => "C Minor",
            MusicalKey::CsMinor => "C# Minor",
            MusicalKey::DMinor => "D Minor",
            MusicalKey::EbMinor => "Eb Minor",
            MusicalKey::EMinor => "E Minor",
            MusicalKey::FMinor => "F Minor",
            MusicalKey::FsMinor => "F# Minor",
            MusicalKey::GMinor => "G Minor",
            MusicalKey::AbMinor => "Ab Minor",
            MusicalKey::AMinor => "A Minor",
            MusicalKey::BbMinor => "Bb Minor",
            MusicalKey::BMinor => "B Minor",
            MusicalKey::Unknown => "Unknown",
        }
    }
}

/// A ranked candidate key with statistical confidence.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyCandidate {
    pub key: MusicalKey,
    pub tonic_pitch_class: u8,
    pub mode: Mode,
    pub correlation: f32,
    pub confidence: f32,
}

/// Tonal profile weights for Krumhansl-Schmuckler and Temperley models.
pub struct KeyProfileTemplates {
    ks_major: [f32; 12],
    ks_minor: [f32; 12],
    temperley_major: [f32; 12],
    temperley_minor: [f32; 12],
}

impl Default for KeyProfileTemplates {
    fn default() -> Self {
        Self {
            // Krumhansl-Schmuckler key profiles (adapted for natural minor prominence in electronic/popular music)
            ks_major: [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88],
            ks_minor: [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 4.20, 2.20],
            // Temperley key profiles (adapted for natural minor prominence)
            temperley_major: [5.0, 2.0, 3.5, 2.0, 4.5, 4.0, 2.0, 4.5, 2.0, 3.5, 1.5, 4.0],
            temperley_minor: [5.0, 2.0, 3.5, 4.5, 2.0, 4.0, 2.0, 4.5, 3.5, 2.0, 3.8, 2.0],
        }
    }
}

/// Key estimator calculating Pearson correlation against tonal profiles.
#[derive(Default)]
pub struct KeyEstimator {
    templates: KeyProfileTemplates,
}

impl KeyEstimator {
    /// Computes Pearson correlation coefficient between two 12-element vectors.
    fn pearson_correlation(x: &[f32; 12], y: &[f32; 12]) -> f32 {
        let mean_x = x.iter().sum::<f32>() / 12.0;
        let mean_y = y.iter().sum::<f32>() / 12.0;

        let mut num = 0.0f32;
        let mut den_x = 0.0f32;
        let mut den_y = 0.0f32;

        for i in 0..12 {
            let dx = x[i] - mean_x;
            let dy = y[i] - mean_y;
            num += dx * dy;
            den_x += dx * dx;
            den_y += dy * dy;
        }

        let den = (den_x * den_y).sqrt();
        if den > 1e-6 {
            (num / den).clamp(-1.0, 1.0)
        } else {
            0.0
        }
    }

    /// Evaluates all 24 key correlations for an aggregate chroma vector.
    pub fn estimate_keys(&self, chroma: &ChromaVector) -> Vec<KeyCandidate> {
        let chroma_mag = chroma.values.iter().sum::<f32>();
        if chroma_mag < 1e-4 {
            return Vec::new();
        }

        let mut candidates = Vec::with_capacity(24);

        for tonic in 0..12u8 {
            // Rotate chroma so tonic aligns with index 0
            let mut rotated_chroma = [0.0f32; 12];
            for (i, val) in rotated_chroma.iter_mut().enumerate() {
                *val = chroma.values[(i + tonic as usize) % 12];
            }

            // Correlation with Major profiles (blended KS + Temperley)
            let corr_ks_maj = Self::pearson_correlation(&rotated_chroma, &self.templates.ks_major);
            let corr_temp_maj = Self::pearson_correlation(&rotated_chroma, &self.templates.temperley_major);
            let corr_maj = 0.60 * corr_ks_maj + 0.40 * corr_temp_maj;

            candidates.push(KeyCandidate {
                key: MusicalKey::from_tonic_and_mode(tonic, Mode::Major),
                tonic_pitch_class: tonic,
                mode: Mode::Major,
                correlation: corr_maj,
                confidence: 0.0, // calculated below
            });

            // Correlation with Minor profiles (blended KS + Temperley)
            let corr_ks_min = Self::pearson_correlation(&rotated_chroma, &self.templates.ks_minor);
            let corr_temp_min = Self::pearson_correlation(&rotated_chroma, &self.templates.temperley_minor);
            let corr_min = 0.60 * corr_ks_min + 0.40 * corr_temp_min;

            candidates.push(KeyCandidate {
                key: MusicalKey::from_tonic_and_mode(tonic, Mode::Minor),
                tonic_pitch_class: tonic,
                mode: Mode::Minor,
                correlation: corr_min,
                confidence: 0.0, // calculated below
            });
        }

        // Sort descending by correlation score
        candidates.sort_by(|a, b| b.correlation.partial_cmp(&a.correlation).unwrap_or(std::cmp::Ordering::Equal));

        // Calculate confidence based on separation margin between top candidates
        if let Some(top) = candidates.first() {
            let top_corr = top.correlation;
            let second_corr = candidates.get(1).map(|c| c.correlation).unwrap_or(0.0);
            let separation = (top_corr - second_corr).max(0.0);

            // Normalize confidence into [0.0, 1.0]
            let base_conf = (top_corr.max(0.0) * 0.65 + (separation * 3.5).min(0.35)).clamp(0.0, 1.0);

            for c in &mut candidates {
                let rel_score = (c.correlation / top_corr.max(1e-4)).clamp(0.0, 1.0);
                c.confidence = base_conf * rel_score;
            }
        }

        candidates
    }

    /// Returns the single best key estimate, or `MusicalKey::Unknown` if ambiguous or low correlation.
    pub fn best_key(&self, chroma: &ChromaVector) -> (MusicalKey, f32) {
        let candidates = self.estimate_keys(chroma);
        match candidates.first() {
            Some(top) if top.correlation >= 0.40 && top.confidence >= 0.20 => (top.key, top.confidence),
            _ => (MusicalKey::Unknown, 0.0),
        }
    }
}

