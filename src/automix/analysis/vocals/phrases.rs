//! Vocal phrase candidate detection and decay tail modeling.

use crate::automix::analysis::vocals::activity::VocalActivityFrame;

/// Continuous acoustic vocal phrase candidate.
#[derive(Clone, Debug, PartialEq)]
pub struct VocalPhraseCandidate {
    /// Start timestamp of active vocal presence in seconds.
    pub start_time_secs: f32,
    /// End timestamp of active vocal presence in seconds (before decay).
    pub end_time_secs: f32,
    /// Estimated end of acoustic decay / reverb tail in seconds.
    pub decay_end_secs: f32,
    /// Active vocal duration in seconds (`end_time_secs - start_time_secs`).
    pub duration_secs: f32,
    /// Boundary and detection confidence score [0.0, 1.0].
    pub confidence: f32,
    /// Average fundamental pitch in Hz (0.0 if predominantly unvoiced/speech).
    pub average_pitch_hz: f32,
    /// Inferred lead vocal prominence candidate based on center dominance and pitch continuity.
    pub is_lead_candidate: bool,
}

/// Detector identifying vocal phrase boundaries from classified activity frames.
pub struct VocalPhraseDetector;

impl VocalPhraseDetector {
    /// Detect continuous vocal phrase candidates from classified frames.
    pub fn detect(frames: &[VocalActivityFrame], hop_duration_secs: f32) -> Vec<VocalPhraseCandidate> {
        if frames.is_empty() {
            return Vec::new();
        }

        let mut phrases = Vec::new();
        let n = frames.len();
        let mut i = 0;

        let min_phrase_frames = (0.35 / hop_duration_secs.max(1e-3)).round().max(2.0) as usize; // >= 350 ms
        let max_ambig_bridge = (0.30 / hop_duration_secs.max(1e-3)).round().max(2.0) as usize; // <= 300 ms breath/consonant gap
        let decay_tail_secs = 0.25f32; // Default 250 ms conservative reverb decay margin

        while i < n {
            if frames[i].state.is_vocal() {
                let start_idx = i;
                let mut last_vocal_idx = i;
                let mut pitch_sum = 0.0f32;
                let mut pitch_count = 0usize;
                let mut center_count = 0usize;
                let mut conf_sum = 0.0f32;
                let mut ambig_run = 0usize;

                while i < n {
                    if frames[i].state.is_vocal() {
                        last_vocal_idx = i;
                        ambig_run = 0;
                        if frames[i].pitch_hz > 0.0 {
                            pitch_sum += frames[i].pitch_hz;
                            pitch_count += 1;
                        }
                        if frames[i].is_center_prominent {
                            center_count += 1;
                        }
                        conf_sum += frames[i].confidence;
                        i += 1;
                    } else if matches!(frames[i].state, crate::automix::analysis::vocals::activity::VocalActivityState::Ambiguous)
                        && ambig_run < max_ambig_bridge
                    {
                        ambig_run += 1;
                        i += 1;
                    } else {
                        break;
                    }
                }

                // Trim trailing ambiguous frames so phrase ends cleanly on the last confirmed vocal frame!
                let end_idx = last_vocal_idx;
                let span = end_idx.saturating_sub(start_idx) + 1;

                if span >= min_phrase_frames {
                    let start_time = frames[start_idx].timestamp_secs;
                    let end_time = frames[end_idx].timestamp_secs + hop_duration_secs;
                    let avg_pitch = if pitch_count > 0 { pitch_sum / pitch_count as f32 } else { 0.0 };
                    let is_lead = center_count >= (span / 2) && pitch_count >= (span / 3);
                    let avg_conf = conf_sum / span as f32;

                    phrases.push(VocalPhraseCandidate {
                        start_time_secs: start_time,
                        end_time_secs: end_time,
                        decay_end_secs: end_time + decay_tail_secs,
                        duration_secs: (end_time - start_time).max(0.0),
                        confidence: avg_conf,
                        average_pitch_hz: avg_pitch,
                        is_lead_candidate: is_lead,
                    });
                }
            } else {
                i += 1;
            }
        }

        phrases
    }
}
