//! Camelot Wheel and Open Key notation mapping for harmonic mixing.
//!
//! Implements 24 conventional major and minor key mappings, circular adjacency,
//! enharmonic equivalents, and harmonic transition compatibility priors.

use crate::automix::analysis::harmony::key::{Mode, MusicalKey};

/// Camelot Wheel code representation (e.g. "8A" for A Minor, "8B" for C Major).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CamelotCode {
    /// Number in 1..=12 (corresponding to clock position).
    pub number: u8,
    /// Letter: 'A' for minor, 'B' for major.
    pub letter: char,
}

impl CamelotCode {
    pub const fn new(number: u8, letter: char) -> Self {
        Self { number, letter }
    }

    /// Converts to standard Camelot string representation (e.g. "8A", "11B").
    pub fn as_str(&self) -> &'static str {
        match (self.number, self.letter) {
            (1, 'A') => "1A",
            (2, 'A') => "2A",
            (3, 'A') => "3A",
            (4, 'A') => "4A",
            (5, 'A') => "5A",
            (6, 'A') => "6A",
            (7, 'A') => "7A",
            (8, 'A') => "8A",
            (9, 'A') => "9A",
            (10, 'A') => "10A",
            (11, 'A') => "11A",
            (12, 'A') => "12A",
            (1, 'B') => "1B",
            (2, 'B') => "2B",
            (3, 'B') => "3B",
            (4, 'B') => "4B",
            (5, 'B') => "5B",
            (6, 'B') => "6B",
            (7, 'B') => "7B",
            (8, 'B') => "8B",
            (9, 'B') => "9B",
            (10, 'B') => "10B",
            (11, 'B') => "11B",
            (12, 'B') => "12B",
            _ => "Unknown",
        }
    }

    /// Converts to Open Key notation string (e.g. "8m" for 8A, "8d" for 8B).
    pub fn as_open_key_str(&self) -> &'static str {
        match (self.number, self.letter) {
            (1, 'A') => "1m",
            (2, 'A') => "2m",
            (3, 'A') => "3m",
            (4, 'A') => "4m",
            (5, 'A') => "5m",
            (6, 'A') => "6m",
            (7, 'A') => "7m",
            (8, 'A') => "8m",
            (9, 'A') => "9m",
            (10, 'A') => "10m",
            (11, 'A') => "11m",
            (12, 'A') => "12m",
            (1, 'B') => "1d",
            (2, 'B') => "2d",
            (3, 'B') => "3d",
            (4, 'B') => "4d",
            (5, 'B') => "5d",
            (6, 'B') => "6d",
            (7, 'B') => "7d",
            (8, 'B') => "8d",
            (9, 'B') => "9d",
            (10, 'B') => "10d",
            (11, 'B') => "11d",
            (12, 'B') => "12d",
            _ => "Unknown",
        }
    }

    /// Maps a `MusicalKey` to its canonical Camelot code.
    pub fn from_key(key: MusicalKey) -> Option<Self> {
        let code = match key {
            // Minor Keys (A)
            MusicalKey::AbMinor => Self::new(1, 'A'),
            MusicalKey::EbMinor => Self::new(2, 'A'),
            MusicalKey::BbMinor => Self::new(3, 'A'),
            MusicalKey::FMinor => Self::new(4, 'A'),
            MusicalKey::CMinor => Self::new(5, 'A'),
            MusicalKey::GMinor => Self::new(6, 'A'),
            MusicalKey::DMinor => Self::new(7, 'A'),
            MusicalKey::AMinor => Self::new(8, 'A'),
            MusicalKey::EMinor => Self::new(9, 'A'),
            MusicalKey::BMinor => Self::new(10, 'A'),
            MusicalKey::FsMinor => Self::new(11, 'A'),
            MusicalKey::CsMinor => Self::new(12, 'A'),

            // Major Keys (B)
            MusicalKey::BMajor => Self::new(1, 'B'),
            MusicalKey::FsMajor => Self::new(2, 'B'),
            MusicalKey::DbMajor => Self::new(3, 'B'),
            MusicalKey::AbMajor => Self::new(4, 'B'),
            MusicalKey::EbMajor => Self::new(5, 'B'),
            MusicalKey::BbMajor => Self::new(6, 'B'),
            MusicalKey::FMajor => Self::new(7, 'B'),
            MusicalKey::CMajor => Self::new(8, 'B'),
            MusicalKey::GMajor => Self::new(9, 'B'),
            MusicalKey::DMajor => Self::new(10, 'B'),
            MusicalKey::AMajor => Self::new(11, 'B'),
            MusicalKey::EMajor => Self::new(12, 'B'),

            MusicalKey::Unknown => return None,
        };
        Some(code)
    }

    /// Maps tonic pitch class (0..11) and mode to Camelot code.
    pub fn from_tonic_and_mode(tonic: u8, mode: Mode) -> Option<Self> {
        let key = MusicalKey::from_tonic_and_mode(tonic, mode);
        Self::from_key(key)
    }

    /// Computes circular clock distance (0 to 6) between two Camelot numbers.
    #[inline]
    pub fn circular_distance(n1: u8, n2: u8) -> u8 {
        let diff = (n1 as i16 - n2 as i16).unsigned_abs() as u8;
        diff.min(12 - diff)
    }

    /// Evaluates DJ harmonic transition compatibility prior score in [0.0, 1.0].
    ///
    /// Compatibility rules:
    /// - Identical key (e.g. 8A -> 8A): 1.00
    /// - Relative major/minor (e.g. 8A <-> 8B): 0.95
    /// - Adjacent number / Circle of Fifths step (+/- 1) (e.g. 8A -> 7A or 9A): 0.90
    /// - Diagonal step (+/- 1 with mode change) (e.g. 8A -> 7B or 9B): 0.80
    /// - Two-step jump (+/- 2, energy boost): 0.65
    /// - Semi-tone clash (distance 7 or 5 in circle of fifths): 0.15 - 0.25
    /// - Tritone clash (distance 6): 0.20
    pub fn compatibility_score(&self, other: &Self) -> f32 {
        let dist = Self::circular_distance(self.number, other.number);
        let same_mode = self.letter == other.letter;

        if same_mode {
            match dist {
                0 => 1.00, // Identical key
                1 => 0.90, // Adjacent Camelot (Dominant or Subdominant)
                2 => 0.65, // Energy boost (+2) or drop (-2)
                3 => 0.45,
                4 => 0.35,
                5 => 0.25,
                6 => 0.20, // Tritone opposite
                _ => 0.10,
            }
        } else {
            match dist {
                0 => 0.95, // Relative Major / Minor (same notes)
                1 => 0.80, // Diagonal step
                2 => 0.50,
                3 => 0.35,
                4 => 0.25,
                5 => 0.20,
                6 => 0.15,
                _ => 0.10,
            }
        }
    }
}

