//! Phase 5: Native Harmonic, Melodic & Energy Compatibility Intelligence.
//!
//! Provides pure Rust CPU DSP for:
//! - Automatic tuning estimation (relative to A4 = 440 Hz)
//! - Enhanced chroma extraction & Harmonic Pitch Class Profiles (HPCP)
//! - 24-key global and regional key estimation (K-S and Temperley profiles)
//! - Camelot Wheel and Open Key mappings with circular adjacency
//! - Local chord candidate recognition (major, minor, diminished, augmented, sus, 7th)
//! - Key modulation tracking and tonal stability
//! - Dominant melodic pitch and contour tracking
//! - Dissonance and bounded psychoacoustic roughness estimation
//! - Low-frequency bassline extraction and bass compatibility
//! - Macro/micro energy trajectories, loudness delta, and frequency band occupancy risk
//! - Vocal-aware pairwise musical compatibility scoring

pub mod bass;
pub mod camelot;
pub mod chords;
pub mod chroma;
pub mod compatibility;
pub mod confidence;
pub mod dissonance;
pub mod energy;
pub mod key;
pub mod melody;
pub mod modulation;
pub mod tuning;

#[cfg(test)]
pub mod tests;

pub use bass::{BassCompatibilityEvaluator, BassPitchEvidence};
pub use camelot::CamelotCode;
pub use chords::{ChordCandidate, ChordKind, ChordRecognizer, ChordSegment};
pub use chroma::{EnhancedChromaExtractor, EnhancedChromaVector};
pub use compatibility::{PairwiseCompatibilityEvaluator, PairwiseCompatibilityResult};
pub use confidence::HarmonicConfidence;
pub use dissonance::DissonanceEstimator;
pub use energy::{EnergyCompatibilityEvaluator, EnergyTrajectory, EnergyTrend, FrequencyOccupancyRisk, LoudnessCompatibility};
pub use key::{KeyCandidate, KeyEstimator, Mode, MusicalKey};
pub use melody::{MelodicCompatibilityEvaluator, MelodicPitchEvidence};
pub use modulation::{ModulationAnalyzer, ModulationEvent, RegionalKeyEstimate};
pub use tuning::{TuningEstimate, TuningEstimator};

use crate::automix::analysis::chroma::ChromaVector;
use crate::automix::analysis::energy::EnergyFrame;
use crate::automix::analysis::timeline::FeatureTimeline;

/// Availability flags for harmonic features.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct HarmonicAvailability {
    pub tuning: bool,
    pub key: bool,
    pub chords: bool,
    pub melody: bool,
    pub bass: bool,
    pub energy: bool,
}

/// Composite harmonic analysis results for an audio track.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct HarmonicAnalysis {
    /// Estimated tuning offset in cents from 440 Hz.
    pub tuning: TuningEstimate,
    /// Highest-scoring estimated global musical key.
    pub global_key: Option<KeyCandidate>,
    /// Ranked candidate musical keys.
    pub key_candidates: Vec<KeyCandidate>,
    /// Camelot Wheel code (e.g. "8A", "11B").
    pub camelot_code: Option<String>,
    /// Open Key code (e.g. "8m", "11d").
    pub open_key_code: Option<String>,
    /// Regional key estimates across windows.
    pub regional_keys: Vec<RegionalKeyEstimate>,
    /// Contiguous chord segments.
    pub chords: Vec<ChordSegment>,
    /// Dominant melodic pitch evidence per frame/beat.
    pub dominant_melodies: Vec<MelodicPitchEvidence>,
    /// Dominant bassline pitch evidence per frame/beat.
    pub bass_notes: Vec<BassPitchEvidence>,
    /// Macro and micro energy trajectory.
    pub energy_trajectory: EnergyTrajectory,
    /// Statistical confidence in harmonic results.
    pub confidence: HarmonicConfidence,
}

impl HarmonicAnalysis {
    /// Calculates the memory footprint in bytes.
    pub fn memory_footprint_bytes(&self) -> usize {
        let base = std::mem::size_of::<Self>();
        let key_cand_bytes = self.key_candidates.len() * std::mem::size_of::<KeyCandidate>();
        let regional_bytes = self.regional_keys.len() * std::mem::size_of::<RegionalKeyEstimate>();
        let chord_bytes = self.chords.len() * std::mem::size_of::<ChordSegment>();
        let melody_bytes = self.dominant_melodies.len() * std::mem::size_of::<MelodicPitchEvidence>();
        let bass_bytes = self.bass_notes.len() * std::mem::size_of::<BassPitchEvidence>();
        base + key_cand_bytes + regional_bytes + chord_bytes + melody_bytes + bass_bytes
    }
}

/// Coordinator for harmonic analysis.
#[derive(Default)]
pub struct HarmonicAnalyzer {
    key_estimator: KeyEstimator,
    chord_recognizer: ChordRecognizer,
    modulation_analyzer: ModulationAnalyzer,
}

impl HarmonicAnalyzer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Analyzes harmonic, melodic, and energy primitives from feature timeline data.
    pub fn analyze(
        &self,
        timeline: &FeatureTimeline,
        energy_frames: &[EnergyFrame],
        peaks_per_frame: &[Vec<(f32, f32)>],
        harmonicity_weights: &[f32],
        frame_duration_secs: f32,
    ) -> HarmonicAnalysis {
        // 1. Tuning offset estimation
        let tuning_estimator = TuningEstimator::default();
        let tuning = tuning_estimator.estimate(peaks_per_frame, harmonicity_weights);

        // 2. Aggregate chroma across active musical frames
        let mut sum_chroma = [0.0f32; 12];
        let mut tonal_frames_count = 0usize;

        for frame in timeline.frames() {
            let h = harmonicity_weights.get(frame.frame_index as usize).copied().unwrap_or(0.5);
            if h >= 0.20 && frame.loudness_db > -60.0 {
                for (i, val) in sum_chroma.iter_mut().enumerate() {
                    *val += frame.chroma.values[i] * h;
                }
                tonal_frames_count += 1;
            }
        }

        let mean_chroma = if tonal_frames_count > 0 {
            let norm = (sum_chroma.iter().map(|&v| v * v).sum::<f32>()).sqrt();
            if norm > 1e-6 {
                for v in &mut sum_chroma {
                    *v /= norm;
                }
            }
            ChromaVector::new(sum_chroma)
        } else {
            ChromaVector::default()
        };

        // 3. Global Key Candidates
        let key_candidates = self.key_estimator.estimate_keys(&mean_chroma);
        let global_key = key_candidates.first().cloned();

        let (camelot_code, open_key_code) = if let Some(ref top) = global_key {
            if top.correlation >= 0.35 {
                let cam = CamelotCode::from_key(top.key);
                (cam.map(|c| c.as_str().to_string()), cam.map(|c| c.as_open_key_str().to_string()))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

        // 4. Regional Key & Modulation Tracking
        let chroma_frames: Vec<ChromaVector> = timeline.frames().iter().map(|f| f.chroma).collect();
        let regional_keys = self.modulation_analyzer.analyze_regional_keys(&chroma_frames, frame_duration_secs);

        // 5. Chord Recognition per Frame/Segment
        let mut frame_chords = Vec::with_capacity(timeline.frames().len());
        for frame in timeline.frames() {
            let chord = self.chord_recognizer.recognize(&frame.chroma, None);
            frame_chords.push(chord);
        }

        // Apply temporal median smoothing (window radius 3 frames ~ 70-100 ms)
        let smoothed_chords = ChordRecognizer::smooth_chords(&frame_chords, 3);

        // Compress consecutive identical chords into segments
        let mut chord_segments = Vec::new();
        if !smoothed_chords.is_empty() {
            let mut seg_start = 0.0f32;
            let mut current_chord = smoothed_chords[0];

            for (i, &chord) in smoothed_chords.iter().enumerate().skip(1) {
                if chord.root != current_chord.root || chord.kind != current_chord.kind {
                    let end_secs = i as f32 * frame_duration_secs;
                    chord_segments.push(ChordSegment {
                        start_secs: seg_start,
                        end_secs,
                        chord: current_chord,
                    });
                    seg_start = end_secs;
                    current_chord = chord;
                }
            }

            chord_segments.push(ChordSegment {
                start_secs: seg_start,
                end_secs: timeline.frames().len() as f32 * frame_duration_secs,
                chord: current_chord,
            });
        }

        // 6. Dominant Melodic Pitch Evidence
        let mut dominant_melodies = Vec::with_capacity(peaks_per_frame.len());
        for (i, peaks) in peaks_per_frame.iter().enumerate() {
            let ts = i as f32 * frame_duration_secs;
            // Find highest peak in melodic range (150 - 2000 Hz)
            let mut best_peak = (0.0f32, 0.0f32);
            for &(freq, mag) in peaks {
                if (150.0..=2000.0).contains(&freq) && mag > best_peak.1 {
                    best_peak = (freq, mag);
                }
            }

            if best_peak.1 > 1e-4 {
                let midi = TuningEstimator::hz_to_midi(best_peak.0);
                let pc = (midi.round() as usize) % 12;
                let cents = TuningEstimator::midi_to_cents_deviation(midi);
                let is_vocal = timeline.vocals().map(|v| {
                    v.frames.get(i).map(|vf| vf.state == crate::automix::analysis::vocals::VocalActivityState::VocalLikely).unwrap_or(false)
                }).unwrap_or(false);

                dominant_melodies.push(MelodicPitchEvidence {
                    timestamp_secs: ts,
                    pitch_hz: best_peak.0,
                    pitch_class: pc as u8,
                    cents_deviation: cents,
                    confidence: (best_peak.1 * 5.0).min(1.0),
                    is_vocal_associated: is_vocal,
                    contour_slope: 0.0,
                });
            }
        }

        // 7. Bass Pitch Evidence
        let mut bass_notes = Vec::with_capacity(peaks_per_frame.len());
        for (i, peaks) in peaks_per_frame.iter().enumerate() {
            let ts = i as f32 * frame_duration_secs;
            // Find dominant peak in bass range (30 - 250 Hz)
            let mut best_bass = (0.0f32, 0.0f32);
            for &(freq, mag) in peaks {
                if (30.0..=250.0).contains(&freq) && mag > best_bass.1 {
                    best_bass = (freq, mag);
                }
            }

            if best_bass.1 > 1e-4 {
                let midi = TuningEstimator::hz_to_midi(best_bass.0);
                let pc = (midi.round() as usize) % 12;
                let is_tonal = harmonicity_weights.get(i).copied().unwrap_or(0.0) >= 0.35;

                bass_notes.push(BassPitchEvidence {
                    timestamp_secs: ts,
                    pitch_hz: best_bass.0,
                    pitch_class: pc as u8,
                    energy: best_bass.1,
                    confidence: (best_bass.1 * 4.0).min(1.0),
                    is_tonal,
                });
            }
        }

        // 8. Macro/Micro Energy Trajectory
        let energy_trajectory = EnergyCompatibilityEvaluator::compute_trajectory(energy_frames, frame_duration_secs);

        // 9. Statistical Confidence
        let key_conf = global_key.as_ref().map(|k| k.confidence).unwrap_or(0.0);
        let chord_conf = if !chord_segments.is_empty() {
            chord_segments.iter().map(|c| c.chord.confidence).sum::<f32>() / chord_segments.len() as f32
        } else {
            0.0
        };
        let tonal_coverage = (tonal_frames_count as f32 / timeline.frames().len().max(1) as f32).clamp(0.0, 1.0);

        let confidence = HarmonicConfidence::new(key_conf, chord_conf, &tuning, tonal_coverage);

        HarmonicAnalysis {
            tuning,
            global_key,
            key_candidates,
            camelot_code,
            open_key_code,
            regional_keys,
            chords: chord_segments,
            dominant_melodies,
            bass_notes,
            energy_trajectory,
            confidence,
        }
    }
}
