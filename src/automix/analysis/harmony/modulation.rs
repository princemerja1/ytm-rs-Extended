//! Regional musical key tracking and key modulation detection.
//!
//! Analyzes regional tonal centers over bounded windows (e.g. Intro, Outro, and 16-bar segments)
//! to detect modulations and evaluate tonal stability.

use crate::automix::analysis::chroma::ChromaVector;
use crate::automix::analysis::harmony::key::{KeyCandidate, KeyEstimator, MusicalKey};

/// Regional key estimate over a specific time window.
#[derive(Clone, Debug, PartialEq)]
pub struct RegionalKeyEstimate {
    /// Start of time window in seconds.
    pub start_secs: f32,
    /// End of time window in seconds.
    pub end_secs: f32,
    /// Estimated key candidate.
    pub key: KeyCandidate,
    /// Tonal stability within the window [0.0, 1.0].
    pub stability: f32,
}

/// A detected modulation event where the musical tonal center shifts.
#[derive(Clone, Debug, PartialEq)]
pub struct ModulationEvent {
    /// Timestamp (seconds) where key transition occurs.
    pub timestamp_secs: f32,
    /// Previous key.
    pub from_key: MusicalKey,
    /// New key.
    pub to_key: MusicalKey,
    /// Detection confidence [0.0, 1.0].
    pub confidence: f32,
}

/// Regional key and modulation analyzer.
pub struct ModulationAnalyzer {
    key_estimator: KeyEstimator,
    window_duration_secs: f32,
    hop_secs: f32,
}

impl Default for ModulationAnalyzer {
    fn default() -> Self {
        Self::new(15.0, 5.0)
    }
}

impl ModulationAnalyzer {
    pub fn new(window_duration_secs: f32, hop_secs: f32) -> Self {
        Self {
            key_estimator: KeyEstimator::default(),
            window_duration_secs,
            hop_secs,
        }
    }

    /// Analyzes regional keys across a track using sliding windows.
    pub fn analyze_regional_keys(
        &self,
        chroma_frames: &[ChromaVector],
        frame_duration_secs: f32,
    ) -> Vec<RegionalKeyEstimate> {
        if chroma_frames.is_empty() || frame_duration_secs <= 0.0 {
            return Vec::new();
        }

        let total_duration = chroma_frames.len() as f32 * frame_duration_secs;
        let frames_per_window = ((self.window_duration_secs / frame_duration_secs).round() as usize).max(1);
        let frames_per_hop = ((self.hop_secs / frame_duration_secs).round() as usize).max(1);

        let mut regional_keys = Vec::new();

        let mut start_frame = 0usize;
        while start_frame < chroma_frames.len() {
            let end_frame = (start_frame + frames_per_window).min(chroma_frames.len());
            let slice = &chroma_frames[start_frame..end_frame];

            // Average chroma over window
            let mut sum_chroma = [0.0f32; 12];
            for c in slice {
                for (i, val) in sum_chroma.iter_mut().enumerate() {
                    *val += c.values[i];
                }
            }

            let avg_chroma = ChromaVector::new(sum_chroma);
            let candidates = self.key_estimator.estimate_keys(&avg_chroma);

            if let Some(top) = candidates.first() {
                let start_secs = start_frame as f32 * frame_duration_secs;
                let end_secs = (end_frame as f32 * frame_duration_secs).min(total_duration);

                // Stability: consistency of chroma within the window
                let stability = (top.confidence * (top.correlation.max(0.0))).clamp(0.0, 1.0);

                regional_keys.push(RegionalKeyEstimate {
                    start_secs,
                    end_secs,
                    key: top.clone(),
                    stability,
                });
            }

            start_frame += frames_per_hop;
        }

        regional_keys
    }

    /// Identifies key modulations from sequential regional key estimates.
    pub fn detect_modulations(
        regional_keys: &[RegionalKeyEstimate],
    ) -> Vec<ModulationEvent> {
        let mut modulations = Vec::new();
        if regional_keys.len() < 2 {
            return modulations;
        }

        let mut current_key = regional_keys[0].key.key;

        for window in regional_keys.iter().skip(1) {
            let new_key = window.key.key;

            if new_key != MusicalKey::Unknown
                && current_key != MusicalKey::Unknown
                && new_key != current_key
                && window.key.confidence >= 0.40
            {
                modulations.push(ModulationEvent {
                    timestamp_secs: window.start_secs,
                    from_key: current_key,
                    to_key: new_key,
                    confidence: window.key.confidence,
                });
                current_key = new_key;
            }
        }

        modulations
    }
}

