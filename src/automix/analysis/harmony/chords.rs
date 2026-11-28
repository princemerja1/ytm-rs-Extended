//! Local chord candidate recognition and progression modeling.
//!
//! Recognizes major, minor, diminished, augmented, suspended, and seventh chords
//! using template matching, bass-pitch confirmation, and temporal smoothing.

use crate::automix::analysis::chroma::{ChromaVector, CHROMA_PITCH_NAMES};

/// Kind of musical chord.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum ChordKind {
    #[default]
    Unknown,
    NoChord,
    Major,
    Minor,
    Diminished,
    Augmented,
    Sus2,
    Sus4,
    Dom7,
    Maj7,
    Min7,
}

impl ChordKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            ChordKind::Major => "maj",
            ChordKind::Minor => "min",
            ChordKind::Diminished => "dim",
            ChordKind::Augmented => "aug",
            ChordKind::Sus2 => "sus2",
            ChordKind::Sus4 => "sus4",
            ChordKind::Dom7 => "7",
            ChordKind::Maj7 => "maj7",
            ChordKind::Min7 => "min7",
            ChordKind::NoChord => "N.C.",
            ChordKind::Unknown => "Unknown",
        }
    }

    /// Semitone intervals relative to root.
    pub fn intervals(&self) -> &'static [usize] {
        match self {
            ChordKind::Major => &[0, 4, 7],
            ChordKind::Minor => &[0, 3, 7],
            ChordKind::Diminished => &[0, 3, 6],
            ChordKind::Augmented => &[0, 4, 8],
            ChordKind::Sus2 => &[0, 2, 7],
            ChordKind::Sus4 => &[0, 5, 7],
            ChordKind::Dom7 => &[0, 4, 7, 10],
            ChordKind::Maj7 => &[0, 4, 7, 11],
            ChordKind::Min7 => &[0, 3, 7, 10],
            ChordKind::NoChord | ChordKind::Unknown => &[],
        }
    }
}

/// A recognized chord candidate.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct ChordCandidate {
    /// Root pitch class (0 for C, 1 for C#, ..., 11 for B).
    pub root: u8,
    /// Kind of chord.
    pub kind: ChordKind,
    /// Confidence score in [0.0, 1.0].
    pub confidence: f32,
}

impl ChordCandidate {
    pub const NO_CHORD: Self = Self {
        root: 0,
        kind: ChordKind::NoChord,
        confidence: 0.0,
    };

    pub fn new(root: u8, kind: ChordKind, confidence: f32) -> Self {
        Self {
            root: root % 12,
            kind,
            confidence: confidence.clamp(0.0, 1.0),
        }
    }

    /// Name of chord (e.g. "C maj", "A min7").
    pub fn name(&self) -> String {
        match self.kind {
            ChordKind::NoChord => "N.C.".to_string(),
            ChordKind::Unknown => "Unknown".to_string(),
            _ => format!("{} {}", CHROMA_PITCH_NAMES[self.root as usize], self.kind.as_str()),
        }
    }
}

/// A contiguous time segment of an estimated chord.
#[derive(Clone, Debug, PartialEq)]
pub struct ChordSegment {
    pub start_secs: f32,
    pub end_secs: f32,
    pub chord: ChordCandidate,
}

/// Precomputed binary templates for chord matching.
pub struct ChordRecognizer {
    templates: Vec<(u8, ChordKind, ChromaVector)>,
}

impl Default for ChordRecognizer {
    fn default() -> Self {
        Self::new()
    }
}

impl ChordRecognizer {
    pub fn new() -> Self {
        let mut templates = Vec::with_capacity(12 * 9);

        let kinds = [
            ChordKind::Major,
            ChordKind::Minor,
            ChordKind::Diminished,
            ChordKind::Augmented,
            ChordKind::Sus2,
            ChordKind::Sus4,
            ChordKind::Dom7,
            ChordKind::Maj7,
            ChordKind::Min7,
        ];

        for root in 0..12u8 {
            for &kind in &kinds {
                let mut vec = [0.0f32; 12];
                for &interval in kind.intervals() {
                    let pitch = (root as usize + interval) % 12;
                    vec[pitch] = 1.0;
                }
                // Normalize template
                let norm = (vec.iter().map(|&v| v * v).sum::<f32>()).sqrt();
                for v in &mut vec {
                    *v /= norm;
                }
                templates.push((root, kind, ChromaVector::new(vec)));
            }
        }

        Self { templates }
    }

    /// Evaluates the best chord match for a given chroma vector.
    ///
    /// `bass_pitch_class`: optional bass fundamental pitch class index to weight root note.
    pub fn recognize(
        &self,
        chroma: &ChromaVector,
        bass_pitch_class: Option<u8>,
    ) -> ChordCandidate {
        let mag: f32 = chroma.values.iter().sum();
        if mag < 0.10 {
            return ChordCandidate::NO_CHORD;
        }

        let mut best_score = -1.0f32;
        let mut best_root = 0u8;
        let mut best_kind = ChordKind::Unknown;

        for (root, kind, template) in &self.templates {
            let sim = chroma.cosine_similarity(template);

            // Add bonus if bass note matches chord root
            let bass_bonus = if let Some(bass) = bass_pitch_class {
                if bass == *root {
                    0.12
                } else if kind.intervals().iter().any(|&inv| (*root as usize + inv) % 12 == bass as usize) {
                    0.05 // Inversion bonus
                } else {
                    -0.08 // Bass conflict penalty
                }
            } else {
                0.0
            };

            let score = sim + bass_bonus;
            if score > best_score {
                best_score = score;
                best_root = *root;
                best_kind = *kind;
            }
        }

        if best_score < 0.45 {
            ChordCandidate {
                root: 0,
                kind: ChordKind::Unknown,
                confidence: best_score.max(0.0),
            }
        } else {
            ChordCandidate::new(best_root, best_kind, best_score.clamp(0.0, 1.0))
        }
    }

    /// Smooths a slice of frame-level chord candidates using temporal median filtering.
    pub fn smooth_chords(chords: &[ChordCandidate], window_radius: usize) -> Vec<ChordCandidate> {
        if chords.is_empty() {
            return Vec::new();
        }

        let mut smoothed = Vec::with_capacity(chords.len());

        for i in 0..chords.len() {
            let start = i.saturating_sub(window_radius);
            let end = (i + window_radius + 1).min(chords.len());
            let window = &chords[start..end];

            // Majority voting on (root, kind)
            let mut best_candidate = chords[i];
            let mut best_count = 0usize;

            for &cand in window {
                if cand.kind == ChordKind::NoChord || cand.kind == ChordKind::Unknown {
                    continue;
                }
                let count = window.iter().filter(|&&c| c.root == cand.root && c.kind == cand.kind).count();
                if count > best_count {
                    best_count = count;
                    best_candidate = cand;
                }
            }

            smoothed.push(best_candidate);
        }

        smoothed
    }
}
