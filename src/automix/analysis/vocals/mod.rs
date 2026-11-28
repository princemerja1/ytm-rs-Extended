//! Phase 4: Native Vocal Activity Detection & Lead Vocal Phrase Modeling.
//!
//! Submodules:
//! - `features`: Per-frame acoustic vocal evidence representations.
//! - `harmonicity`: Normalized autocorrelation / NSDF pitch harmonicity and voicedness.
//! - `pitch`: Dominant fundamental pitch candidate tracking and vibrato detection.
//! - `formants`: Spectral formant filterbank and singer's formant concentration.
//! - `modulation`: Syllabic envelope modulation tracking (3.0 Hz - 8.0 Hz).
//! - `activity`: Multi-feature evidence fusion, hysteresis, and categorical activity states.
//! - `phrases`: Acoustic vocal phrase candidate grouping and reverb tail modeling.
//! - `entry_exit`: First meaningful entry, final exit, and candidate instrumental windows.
//! - `confidence`: Overall vocal coverage, uncertainty metrics, and confidence estimation.

pub mod activity;
pub mod confidence;
pub mod entry_exit;
pub mod features;
pub mod formants;
pub mod harmonicity;
pub mod modulation;
pub mod phrases;
pub mod pitch;

#[cfg(test)]
pub mod tests;

pub use activity::{VocalActivityClassifier, VocalActivityFrame, VocalActivityState};
pub use confidence::VocalConfidence;
pub use entry_exit::{
    InstrumentalWindowCandidate, VocalEntryCandidate, VocalEntryExitDetector, VocalEntryKind,
    VocalExitCandidate,
};
pub use features::VocalFrameFeatures;
pub use formants::FormantAnalyzer;
pub use harmonicity::HarmonicityEstimator;
pub use modulation::ModulationTracker;
pub use phrases::{VocalPhraseCandidate, VocalPhraseDetector};
pub use pitch::PitchTracker;

use crate::automix::analysis::timeline::FeatureTimeline;

/// Comprehensive native vocal intelligence analysis output.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VocalAnalysis {
    /// Frame-by-frame vocal activity classifications.
    pub frames: Vec<VocalActivityFrame>,
    /// Continuous vocal phrase candidates with reverb tail models.
    pub phrases: Vec<VocalPhraseCandidate>,
    /// Inferred first vocal entry candidate (may be a short spoken intro or ad-lib).
    pub first_entry: Option<VocalEntryCandidate>,
    /// Inferred first sustained main vocal phrase entry (for pre-vocal intro transitions).
    pub first_main_entry: Option<VocalEntryCandidate>,
    /// Inferred final vocal exit candidate before track end.
    pub final_exit: Option<VocalExitCandidate>,
    /// Candidate instrumental-only transition windows suitable for mixing.
    pub instrumental_windows: Vec<InstrumentalWindowCandidate>,
    /// Overall statistical confidence and coverage summary.
    pub confidence: VocalConfidence,
}

/// Orchestrator for native vocal activity detection and phrase modeling.
pub struct VocalAnalyzer {
    sample_rate: u32,
    n_fft: usize,
    hop_size: usize,
    hop_duration_secs: f32,
    harmonicity_estimator: HarmonicityEstimator,
    pitch_tracker: PitchTracker,
    formant_analyzer: FormantAnalyzer,
    classifier: VocalActivityClassifier,
}

impl VocalAnalyzer {
    pub fn new(sample_rate: u32, n_fft: usize, hop_size: usize) -> Self {
        let hop_duration_secs = if sample_rate > 0 {
            hop_size as f32 / sample_rate as f32
        } else {
            0.0232
        };

        Self {
            sample_rate,
            n_fft,
            hop_size,
            hop_duration_secs,
            harmonicity_estimator: HarmonicityEstimator::new(sample_rate),
            pitch_tracker: PitchTracker::new(sample_rate),
            formant_analyzer: FormantAnalyzer::new(sample_rate, n_fft),
            classifier: VocalActivityClassifier::new(hop_duration_secs),
        }
    }

    /// Extract vocal features and produce complete `VocalAnalysis`.
    ///
    /// Takes raw mono audio, optional side channel (for mid-side stereo distribution),
    /// pre-calculated feature timeline, and optional STFT magnitude frames.
    /// If `stft_magnitude_frames` is empty, computes STFT magnitudes on-the-fly so
    /// formant analysis is never silently bypassed.
    pub fn analyze(
        &self,
        mono_audio: &[f32],
        side_audio: Option<&[f32]>,
        timeline: &FeatureTimeline,
        stft_magnitude_frames: &[Vec<f32>],
    ) -> VocalAnalysis {
        let precomputed: Vec<(f32, f32, f32)> = if !stft_magnitude_frames.is_empty() {
            stft_magnitude_frames.iter().map(|m| self.formant_analyzer.evaluate(m)).collect()
        } else {
            // Compute real STFT formant features on-the-fly if caller omitted magnitude spectra
            let cfg = crate::automix::analysis::stft::StftConfig {
                sample_rate: self.sample_rate,
                n_fft: self.n_fft,
                hop_size: self.hop_size,
                window: crate::automix::analysis::stft::WindowKind::Hann,
            };
            let mut stft = crate::automix::analysis::stft::StftProcessor::new(cfg);
            let n_frames = timeline.frames().len();
            let mut out = Vec::with_capacity(n_frames);
            let mut cursor = 0usize;
            for _ in 0..n_frames {
                if cursor + self.n_fft > mono_audio.len() {
                    break;
                }
                let _ = stft.process_frame(&mono_audio[cursor..cursor + self.n_fft]);
                out.push(self.formant_analyzer.evaluate(stft.magnitude_spectrum()));
                cursor += self.hop_size;
            }
            out
        };
        self.analyze_with_formants(mono_audio, side_audio, timeline, &precomputed)
    }

    /// Extract vocal features using precomputed per-frame `(formant_ratio, singers_ratio, tilt)` tuples
    /// (zero redundant STFT computation and minimal memory overhead in `AnalysisWorker`).
    pub fn analyze_with_formants(
        &self,
        mono_audio: &[f32],
        side_audio: Option<&[f32]>,
        timeline: &FeatureTimeline,
        formant_frames: &[(f32, f32, f32)],
    ) -> VocalAnalysis {
        let n_frames = timeline.frames().len();
        if n_frames == 0 || mono_audio.len() < self.n_fft {
            return VocalAnalysis::default();
        }

        let mut extracted_features = Vec::with_capacity(n_frames);
        let mut modulation_tracker = ModulationTracker::new(self.hop_duration_secs, 1.0);
        let mut pitch_history = Vec::with_capacity(32);

        let mut cursor = 0usize;
        for (frame_idx, base_frame) in timeline.frames().iter().enumerate() {
            if cursor + self.n_fft > mono_audio.len() {
                break;
            }

            let window = &mono_audio[cursor..cursor + self.n_fft];

            // 1. Harmonicity & Pitch Candidate
            let (harmonicity, best_lag, pitch_conf) = self.harmonicity_estimator.evaluate(window);
            let pitch_hz = self.pitch_tracker.lag_to_hz(best_lag);

            if pitch_history.len() >= 32 {
                pitch_history.remove(0);
            }
            pitch_history.push(if pitch_conf > 0.35 { pitch_hz } else { 0.0 });

            // Vibrato detection
            let (has_vibrato, _, _) = PitchTracker::detect_vibrato(&pitch_history, self.hop_duration_secs);
            let vibrato_boost = if has_vibrato { 0.15 } else { 0.0 };

            // 2. Formant Energy Analysis (real spectral formants, never hardcoded!)
            let (formant_ratio, singers_ratio, tilt) = formant_frames
                .get(frame_idx)
                .copied()
                .unwrap_or((0.0, 0.0, 1.0));

            // 3. Syllabic Modulation
            modulation_tracker.feed(base_frame.rms);
            let syllabic_mod = modulation_tracker.evaluate_modulation();

            // 4. Vocal-Band Mid-Side Stereo Panning Ratio (first-difference HPF suppresses centered kick/sub-bass)
            let mid_side_ratio = if let Some(side) = side_audio {
                if cursor + self.n_fft <= side.len() {
                    let side_window = &side[cursor..cursor + self.n_fft];
                    let mut mid_sum_sq = 0.0f32;
                    let mut side_sum_sq = 0.0f32;
                    for k in 1..self.n_fft {
                        let dm = window[k] - window[k - 1];
                        let ds = side_window[k] - side_window[k - 1];
                        mid_sum_sq += dm * dm;
                        side_sum_sq += ds * ds;
                    }
                    mid_sum_sq / (mid_sum_sq + side_sum_sq + 1e-6)
                } else {
                    0.5
                }
            } else {
                0.75 // Neutral-center mono default
            };

            extracted_features.push(VocalFrameFeatures {
                timestamp_secs: base_frame.timestamp_secs,
                pitch_hz,
                pitch_confidence: (pitch_conf + vibrato_boost).clamp(0.0, 1.0),
                harmonicity: (harmonicity + vibrato_boost).clamp(0.0, 1.0),
                formant_energy_ratio: formant_ratio,
                singers_formant_ratio: singers_ratio,
                spectral_tilt: tilt,
                mid_side_ratio,
                syllabic_modulation: syllabic_mod,
                rms: base_frame.rms,
            });

            cursor += self.hop_size;
        }

        // 5. Activity Classification
        let activity_frames = self.classifier.classify(&extracted_features);

        // 6. Phrase Candidate Grouping
        let phrases = VocalPhraseDetector::detect(&activity_frames, self.hop_duration_secs);

        // 7. Entry, Exit, and Instrumental Windows (using exact analyzed source range)
        let (first_entry, final_exit, instrumental_windows) = VocalEntryExitDetector::detect_in_range(
            &phrases,
            timeline.analyzed_start_secs(),
            timeline.analyzed_end_secs(),
        );
        let first_main_entry = VocalEntryExitDetector::find_first_main_entry(&phrases, first_entry.as_ref());

        // 8. Statistical Confidence & Coverage
        let confidence = VocalConfidence::evaluate(&activity_frames);

        VocalAnalysis {
            frames: activity_frames,
            phrases,
            first_entry,
            first_main_entry,
            final_exit,
            instrumental_windows,
            confidence,
        }
    }
}
