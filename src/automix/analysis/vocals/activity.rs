//! Vocal activity classification, multi-feature fusion, and temporal hysteresis.

use crate::automix::analysis::vocals::features::VocalFrameFeatures;

/// Categorical vocal activity state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum VocalActivityState {
    /// High-confidence musical singing or vocal presence.
    VocalLikely,
    /// Confident instrumental-only region (safe for mixing).
    InstrumentalLikely,
    /// Region with uncertain or conflicting vocal/instrumental evidence.
    Ambiguous,
    /// Inaudible silence (RMS < -60 dBFS).
    Silence,
    /// Unanalyzed or unavailable data.
    #[default]
    Unavailable,
}

impl VocalActivityState {
    pub fn is_vocal(&self) -> bool {
        matches!(self, Self::VocalLikely)
    }

    pub fn is_safe_instrumental(&self) -> bool {
        matches!(self, Self::InstrumentalLikely)
    }
}

/// Vocal activity estimate for a single time frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct VocalActivityFrame {
    pub timestamp_secs: f32,
    pub state: VocalActivityState,
    /// Composite vocal evidence score in [0.0, 1.0] (heuristic evidence, not probability).
    pub vocal_score: f32,
    /// Singing-specific evidence score [0.0, 1.0] (harmonicity + formants + vibrato).
    pub singing_score: f32,
    /// Speech-specific evidence score [0.0, 1.0] (syllabic modulation + voiced/unvoiced alternation).
    pub speech_score: f32,
    /// Estimation confidence [0.0, 1.0].
    pub confidence: f32,
    /// Dominant pitch frequency in Hz (0.0 if unvoiced/absent).
    pub pitch_hz: f32,
    /// Whether vocal energy is centered (Mid-dominant) vs panned wide (Side-dominant).
    pub is_center_prominent: bool,
}

/// Classifier fusing multi-feature evidence into smoothed vocal activity frames.
pub struct VocalActivityClassifier {
    min_vocal_frames: usize,
    min_gap_frames: usize,
}

impl VocalActivityClassifier {
    pub fn new(hop_duration_secs: f32) -> Self {
        let hop = hop_duration_secs.max(1e-3);
        let min_vocal_frames = (0.25 / hop).round().max(2.0) as usize; // Minimum 250 ms
        let min_gap_frames = (0.20 / hop).round().max(2.0) as usize;   // Minimum 200 ms
        Self {
            min_vocal_frames,
            min_gap_frames,
        }
    }

    /// Classify a full sequence of extracted frame features.
    pub fn classify(&self, frames: &[VocalFrameFeatures]) -> Vec<VocalActivityFrame> {
        if frames.is_empty() {
            return Vec::new();
        }

        let mut raw_frames = Vec::with_capacity(frames.len());

        for f in frames {
            // Silence check: RMS < 1e-3 (-60 dBFS)
            if f.rms < 1e-3 {
                raw_frames.push(VocalActivityFrame {
                    timestamp_secs: f.timestamp_secs,
                    state: VocalActivityState::Silence,
                    vocal_score: 0.0,
                    singing_score: 0.0,
                    speech_score: 0.0,
                    confidence: 0.95,
                    pitch_hz: 0.0,
                    is_center_prominent: false,
                });
                continue;
            }

            // Singing evidence: harmonicity + formant concentration + pitch confidence
            // A pure monochromatic oscillator has high harmonicity but lacks harmonic distribution or vibrato
            let is_monochromatic = f.formant_energy_ratio <= 0.25;
            let harmonic_weight = if is_monochromatic { 0.10 } else { 0.40 };
            let pitch_weight = if is_monochromatic { 0.10 } else { 0.25 };
            let singing_evidence = f.harmonicity * harmonic_weight
                + f.formant_energy_ratio * 0.35
                + f.pitch_confidence * pitch_weight;

            // Speech evidence: syllabic modulation + formant concentration
            let speech_evidence = f.syllabic_modulation * 0.50
                + f.formant_energy_ratio * 0.35
                + (1.0 - f.harmonicity) * 0.15;

            // Center prominence: center vocals typically have higher Mid than Side
            let is_center_prominent = f.mid_side_ratio > 0.55;
            let center_weight = if is_center_prominent { 0.10 } else { 0.0 };

            // Composite vocal score:
            let composite_score = (singing_evidence.max(speech_evidence * 0.85) + center_weight).clamp(0.0, 1.0);

            // Raw preliminary state classification
            let state = if composite_score >= 0.52 {
                VocalActivityState::VocalLikely
            } else if composite_score >= 0.32 {
                VocalActivityState::Ambiguous
            } else {
                VocalActivityState::InstrumentalLikely
            };

            let conf = if matches!(state, VocalActivityState::Ambiguous) {
                0.40
            } else {
                0.75 + (composite_score - 0.5).abs() * 0.4
            }.clamp(0.2, 0.98);

            raw_frames.push(VocalActivityFrame {
                timestamp_secs: f.timestamp_secs,
                state,
                vocal_score: composite_score,
                singing_score: singing_evidence,
                speech_score: speech_evidence,
                confidence: conf,
                pitch_hz: if f.pitch_confidence > 0.40 { f.pitch_hz } else { 0.0 },
                is_center_prominent,
            });
        }

        // Temporal smoothing & gap filling:
        // 1. Bridge short non-vocal gaps between vocal frames (min_gap_frames)
        let n = raw_frames.len();
        let mut i = 0;
        while i < n {
            if raw_frames[i].state.is_vocal() {
                let _vocal_start = i;
                while i < n && raw_frames[i].state.is_vocal() {
                    i += 1;
                }
                let vocal_end = i;

                // Look ahead for the next vocal segment
                let gap_start = vocal_end;
                while i < n && !raw_frames[i].state.is_vocal() && !matches!(raw_frames[i].state, VocalActivityState::Silence) {
                    i += 1;
                }
                let gap_end = i;

                if i < n && raw_frames[i].state.is_vocal() && (gap_end - gap_start) <= self.min_gap_frames {
                    // Bridge the gap as Ambiguous / Vocal
                    for frame in &mut raw_frames[gap_start..gap_end] {
                        frame.state = VocalActivityState::Ambiguous;
                        frame.vocal_score = frame.vocal_score.max(0.40);
                    }
                }
            } else {
                i += 1;
            }
        }

        // 2. Suppress isolated transient vocal spikes shorter than min_vocal_frames
        let mut k = 0;
        while k < n {
            if raw_frames[k].state.is_vocal() {
                let start = k;
                while k < n && raw_frames[k].state.is_vocal() {
                    k += 1;
                }
                let span = k - start;
                if span < self.min_vocal_frames {
                    for frame in &mut raw_frames[start..k] {
                        // Mark brief transients as Ambiguous rather than confirmed VocalLikely
                        frame.state = VocalActivityState::Ambiguous;
                    }
                }
            } else {
                k += 1;
            }
        }

        raw_frames
    }
}
