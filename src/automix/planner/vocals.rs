//! Vocal-aware transition evaluation across all four vocal regimes.

use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::analysis::vocals::VocalActivityState;
use crate::automix::planner::types::VocalRegime;

/// Evaluator of vocal compatibility and clash avoidance.
pub struct VocalCompatibilityScorer;

impl VocalCompatibilityScorer {
    /// Determines the vocal regime and scores vocal compatibility in [0.0, 1.0].
    ///
    /// (1.0 = clean / desirable vocal transition, 0.0 = severe simultaneous vocal clash).
    pub fn evaluate(
        timeline_a: Option<&FeatureTimeline>,
        timeline_b: Option<&FeatureTimeline>,
        window_a: (f32, f32),
        window_b: (f32, f32),
    ) -> (VocalRegime, f32) {
        let (start_a, end_a) = window_a;
        let (start_b, end_b) = window_b;

        let vocal_a = Self::has_active_vocals(timeline_a, start_a, end_a);
        let vocal_b = Self::has_active_vocals(timeline_b, start_b, end_b);

        let regime = match (vocal_a, vocal_b) {
            (false, false) => VocalRegime::InstrumentalToInstrumental,
            (true, false) => VocalRegime::VocalToInstrumental,
            (false, true) => VocalRegime::InstrumentalToVocal,
            (true, true) => VocalRegime::VocalToVocal,
        };

        let score = match regime {
            // Instrumental to instrumental: perfectly clean
            VocalRegime::InstrumentalToInstrumental => 1.00,
            // Vocal fading into incoming instrumental: very musical and natural
            VocalRegime::VocalToInstrumental => 0.88,
            // Outgoing instrumental blending into incoming song before or as vocals enter
            VocalRegime::InstrumentalToVocal => 0.82,
            // Simultaneous vocals: high risk of distracting lyrical / melodic clash
            VocalRegime::VocalToVocal => {
                // If overlap is very short (< 1.5s), clash is minimal; otherwise penalize heavily
                let overlap_dur = (end_a - start_a).min(end_b - start_b);
                if overlap_dur <= 1.5 {
                    0.60
                } else {
                    0.20
                }
            }
        };

        (regime, score)
    }

    /// Checks if active sustained vocals are present within the specified time window.
    fn has_active_vocals(timeline: Option<&FeatureTimeline>, start_secs: f32, end_secs: f32) -> bool {
        let Some(tl) = timeline else { return false };
        let Some(vocals) = tl.vocals() else { return false };

        for phrase in &vocals.phrases {
            // Check if phrase overlaps with the window
            if phrase.start_time_secs < end_secs && phrase.decay_end_secs > start_secs {
                return true;
            }
        }

        // Also check raw activity frames
        let mut vocal_frames = 0;
        for f in &vocals.frames {
            if f.timestamp_secs >= start_secs && f.timestamp_secs <= end_secs
                && matches!(f.state, VocalActivityState::VocalLikely)
            {
                vocal_frames += 1;
            }
        }

        vocal_frames >= 5
    }
}
