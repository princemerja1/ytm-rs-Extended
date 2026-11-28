//! Energy, loudness, and audible overlap continuity evaluation for transition candidates.

use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::EnvelopeKind;

/// Conservative neutral score returned when energy/loudness evidence is missing or uncovered.
const NEUTRAL_SCORE: f32 = 0.55;
/// Absolute RMS floor for audibility (~ -56.5 dBFS); dead digital silence is always below this.
const ABS_AUDIBLE_RMS_FLOOR: f32 = 1.5e-3;
/// Relative-to-track-median RMS threshold (~ -22 dB below the track's typical non-silent level).
const REL_AUDIBLE_RMS_FACTOR: f32 = 0.08;
/// Floor for dBFS conversion (10^(-96/20) ~= 1.585e-5).
const DB_FLOOR: f32 = -96.0;
const RMS_DB_FLOOR: f32 = 1.584_893_2e-5;

/// Detailed evaluation of audible overlap, energy continuity, and loudness balance
/// across a proposed transition window under a given crossfade envelope.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudibleOverlapEvaluation {
    pub energy_score: f32,
    pub loudness_score: f32,
    pub outgoing_pre_gain_rms_db: Option<f32>,
    pub incoming_pre_gain_rms_db: Option<f32>,
    pub predicted_post_gain_overlap_secs: f32,
    pub overlap_audibility_ratio: f32,
    pub energy_dip_db: f32,
    pub gain_buildup_db: f32,
    pub mostly_silent_overlap: bool,
    pub evidence_available: bool,
}

impl Default for AudibleOverlapEvaluation {
    fn default() -> Self {
        Self {
            energy_score: NEUTRAL_SCORE,
            loudness_score: NEUTRAL_SCORE,
            outgoing_pre_gain_rms_db: None,
            incoming_pre_gain_rms_db: None,
            predicted_post_gain_overlap_secs: 0.0,
            overlap_audibility_ratio: 0.0,
            energy_dip_db: 0.0,
            gain_buildup_db: 0.0,
            mostly_silent_overlap: false,
            evidence_available: false,
        }
    }
}

/// Evaluator of energy and loudness compatibility.
pub struct EnergyCompatibilityScorer;

impl EnergyCompatibilityScorer {
    /// Evaluates energy continuity and loudness balance, returning `(energy_score, loudness_score)`.
    ///
    /// Returns neutral-conservative `(0.55, 0.55)` when either timeline is unavailable or
    /// has no analyzed frames covering the requested window.
    pub fn evaluate(
        timeline_a: Option<&FeatureTimeline>,
        timeline_b: Option<&FeatureTimeline>,
        window_a: (f32, f32),
        window_b: (f32, f32),
    ) -> (f32, f32) {
        let (start_a, end_a) = window_a;
        let (start_b, end_b) = window_b;

        let (Some((loudness_a, energy_a)), Some((loudness_b, energy_b))) = (
            Self::window_energy(timeline_a, start_a, end_a),
            Self::window_energy(timeline_b, start_b, end_b),
        ) else {
            return (NEUTRAL_SCORE, NEUTRAL_SCORE);
        };

        Self::base_scores(loudness_a, energy_a, loudness_b, energy_b)
    }

    /// Evaluates audible post-gain overlap, energy dip, gain buildup, and dynamic continuity
    /// by sampling up to 24 evenly spaced points along `[0.0..1.0]` and applying `envelope.gains(p)`
    /// to real analyzed frame RMS values from both timelines.
    pub fn evaluate_audible_overlap(
        timeline_a: Option<&FeatureTimeline>,
        timeline_b: Option<&FeatureTimeline>,
        window_a: (f32, f32),
        window_b: (f32, f32),
        envelope: EnvelopeKind,
    ) -> AudibleOverlapEvaluation {
        let (start_a, end_a) = window_a;
        let (start_b, end_b) = window_b;
        let dur_a = (end_a - start_a).max(0.0);
        let dur_b = (end_b - start_b).max(0.0);
        let duration = dur_a.min(dur_b);

        let win_a = Self::window_energy(timeline_a, start_a, end_a);
        let win_b = Self::window_energy(timeline_b, start_b, end_b);

        let outgoing_pre_gain_rms_db = win_a.map(|(_, rms)| Self::rms_to_db(rms));
        let incoming_pre_gain_rms_db = win_b.map(|(_, rms)| Self::rms_to_db(rms));

        let (Some(tl_a), Some(tl_b), Some((loudness_a, energy_a)), Some((loudness_b, energy_b))) =
            (timeline_a, timeline_b, win_a, win_b)
        else {
            return AudibleOverlapEvaluation {
                outgoing_pre_gain_rms_db,
                incoming_pre_gain_rms_db,
                ..Default::default()
            };
        };

        if duration <= 1e-4 {
            return AudibleOverlapEvaluation {
                outgoing_pre_gain_rms_db,
                incoming_pre_gain_rms_db,
                ..Default::default()
            };
        }

        let (base_energy_score, loudness_score) =
            Self::base_scores(loudness_a, energy_a, loudness_b, energy_b);

        let ref_rms_a = Self::track_reference_rms(tl_a);
        let ref_rms_b = Self::track_reference_rms(tl_b);
        let thresh_a = ABS_AUDIBLE_RMS_FLOOR.max(REL_AUDIBLE_RMS_FACTOR * ref_rms_a);
        let thresh_b = ABS_AUDIBLE_RMS_FLOOR.max(REL_AUDIBLE_RMS_FACTOR * ref_rms_b);

        let steps: usize = ((duration / 0.05).ceil() as usize).clamp(4, 24);
        let step_dt = duration / steps as f32;

        let mut valid_steps = 0usize;
        let mut audible_overlap_steps = 0usize;
        let mut first_valid_a_rms: Option<f32> = None;
        let mut last_valid_b_rms: Option<f32> = None;
        let mut min_combined_db = f32::INFINITY;
        let mut max_combined_db = f32::NEG_INFINITY;

        for i in 0..steps {
            let p = (i as f32 + 0.5) / steps as f32;
            let t_a = start_a + p * duration;
            let t_b = start_b + p * duration;

            let (Some(fa), Some(fb)) = (tl_a.frame_at_time(t_a), tl_b.frame_at_time(t_b)) else {
                continue;
            };

            let rms_a = fa.rms.max(0.0);
            let rms_b = fb.rms.max(0.0);
            if first_valid_a_rms.is_none() {
                first_valid_a_rms = Some(rms_a);
            }
            last_valid_b_rms = Some(rms_b);

            let (g_a, g_b) = envelope.gains(p);
            let post_a = g_a * rms_a;
            let post_b = g_b * rms_b;
            let combined_rms = (post_a * post_a + post_b * post_b).sqrt();
            let combined_db = Self::rms_to_db(combined_rms);

            if combined_db < min_combined_db {
                min_combined_db = combined_db;
            }
            if combined_db > max_combined_db {
                max_combined_db = combined_db;
            }

            if post_a > thresh_a && post_b > thresh_b {
                audible_overlap_steps += 1;
            }
            valid_steps += 1;
        }

        if valid_steps == 0 {
            return AudibleOverlapEvaluation {
                outgoing_pre_gain_rms_db,
                incoming_pre_gain_rms_db,
                ..Default::default()
            };
        }

        let evidence_available = valid_steps * 2 >= steps;
        let predicted_post_gain_overlap_secs = audible_overlap_steps as f32 * step_dt;
        let overlap_audibility_ratio =
            (predicted_post_gain_overlap_secs / duration).clamp(0.0, 1.0);

        let track_a_start_db = Self::rms_to_db(first_valid_a_rms.unwrap_or(0.0));
        let track_b_end_db = Self::rms_to_db(last_valid_b_rms.unwrap_or(0.0));
        let min_ref_db = track_a_start_db.min(track_b_end_db);
        let max_ref_db = track_a_start_db.max(track_b_end_db);

        let energy_dip_db = (min_combined_db - min_ref_db).min(0.0);
        let gain_buildup_db = (max_combined_db - max_ref_db).max(0.0);

        let mostly_silent_overlap =
            duration >= 1.0 && overlap_audibility_ratio < 0.35 && evidence_available;

        // Smoothly adjust energy_score when a multi-second overlap falls mostly across
        // digital silence or drops sharply in the middle, without penalizing genuinely
        // quiet musical tracks whose relative energy stays continuous.
        let energy_score = if evidence_available {
            let dur_weight = ((duration - 0.5) / 1.0).clamp(0.0, 1.0);
            let audibility_scale = if overlap_audibility_ratio < 0.55 {
                let t = (overlap_audibility_ratio / 0.55).clamp(0.0, 1.0);
                let target = 0.35 + 0.65 * t;
                1.0 - dur_weight * (1.0 - target)
            } else {
                1.0
            };
            let dip_excess = (-energy_dip_db - 6.0).max(0.0);
            let dip_penalty = (dip_excess / 24.0).clamp(0.0, 0.30) * dur_weight;
            (base_energy_score * audibility_scale - dip_penalty).clamp(0.15, 1.0)
        } else {
            NEUTRAL_SCORE
        };

        let loudness_score = if evidence_available {
            loudness_score
        } else {
            NEUTRAL_SCORE
        };

        AudibleOverlapEvaluation {
            energy_score,
            loudness_score,
            outgoing_pre_gain_rms_db,
            incoming_pre_gain_rms_db,
            predicted_post_gain_overlap_secs,
            overlap_audibility_ratio,
            energy_dip_db,
            gain_buildup_db,
            mostly_silent_overlap,
            evidence_available,
        }
    }

    fn base_scores(loudness_a: f32, energy_a: f32, loudness_b: f32, energy_b: f32) -> (f32, f32) {
        // Loudness delta: within 3 dB is ideal; > 6 dB difference incurs penalty
        let loudness_delta = (loudness_a - loudness_b).abs();
        let loudness_score = (1.0 - (loudness_delta / 12.0)).clamp(0.20, 1.0);

        // Energy continuity: smooth progression is preferred
        let energy_score = if energy_a > 1e-4 && energy_b > 1e-4 {
            let energy_ratio = energy_b / energy_a;
            (1.0 - (energy_ratio - 1.0).abs() * 0.40).clamp(0.30, 1.0)
        } else if energy_a <= 1e-4 && energy_b <= 1e-4 {
            // Both windows digitally silent: conservative neutral, never fake 1.00
            NEUTRAL_SCORE
        } else {
            // One window digitally silent while the other has active audio
            0.35
        };

        (energy_score, loudness_score)
    }

    /// Zero-allocation window energy lookup returning `Some((mean_loudness_db, mean_rms))`,
    /// or `None` if timeline is missing or no analyzed frames cover `[start, end]`.
    fn window_energy(timeline: Option<&FeatureTimeline>, start: f32, end: f32) -> Option<(f32, f32)> {
        let tl = timeline?;
        let frames = tl.frame_slice(start, end);
        if frames.is_empty() {
            return None;
        }

        let inv_len = 1.0 / frames.len() as f32;
        let mut loudness_sum = 0.0f32;
        let mut rms_sum = 0.0f32;
        for f in frames {
            loudness_sum += f.loudness_db;
            rms_sum += f.rms;
        }

        Some((loudness_sum * inv_len, rms_sum * inv_len))
    }

    /// Computes median RMS across non-silent analyzed frames (`rms > ABS_AUDIBLE_RMS_FLOOR`)
    /// using bounded O(1) stack storage (zero heap allocations).
    fn track_reference_rms(tl: &FeatureTimeline) -> f32 {
        let frames = tl.frames();
        let mut non_silent_count = 0usize;
        for f in frames {
            if f.rms > ABS_AUDIBLE_RMS_FLOOR {
                non_silent_count += 1;
            }
        }
        if non_silent_count == 0 {
            return 0.0;
        }

        const MAX_SAMPLES: usize = 64;
        let mut samples = [0.0f32; MAX_SAMPLES];
        let target = non_silent_count.min(MAX_SAMPLES);
        let mut collected = 0usize;
        let mut seen_non_silent = 0usize;

        for f in frames {
            if f.rms > ABS_AUDIBLE_RMS_FLOOR {
                let next_pick = (collected * non_silent_count) / target;
                if seen_non_silent == next_pick {
                    samples[collected] = f.rms;
                    collected += 1;
                    if collected == target {
                        break;
                    }
                }
                seen_non_silent += 1;
            }
        }

        if collected == 0 {
            return 0.0;
        }
        samples[..collected].sort_by(|a, b| a.total_cmp(b));
        samples[collected / 2]
    }

    #[inline]
    fn rms_to_db(rms: f32) -> f32 {
        if rms > RMS_DB_FLOOR {
            (20.0 * rms.log10()).max(DB_FLOOR)
        } else {
            DB_FLOOR
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::automix::analysis::timeline::FeatureFrame;

    fn build_timeline(duration_secs: f32, rms_fn: impl Fn(f32) -> f32) -> FeatureTimeline {
        let sample_rate = 22_050u32;
        let hop_size = 512usize;
        let hop_secs = hop_size as f32 / sample_rate as f32;
        let num_frames = (duration_secs / hop_secs).ceil() as usize;
        let mut frames = Vec::with_capacity(num_frames);
        for i in 0..num_frames {
            let ts = i as f32 * hop_secs;
            let rms = rms_fn(ts).max(0.0);
            let loudness_db = if rms > 1e-6 { 20.0 * rms.log10() } else { -120.0 };
            frames.push(FeatureFrame {
                timestamp_secs: ts,
                frame_index: i as u32,
                rms,
                peak: (rms * 1.414).min(1.0),
                loudness_db,
                ..Default::default()
            });
        }
        let mut tl = FeatureTimeline::new(sample_rate, hop_size);
        tl.set_frames(frames, duration_secs);
        tl
    }

    #[test]
    fn test_missing_or_empty_windows_return_neutral_never_one() {
        let tl_a = build_timeline(20.0, |_| 0.20);
        let empty_tl = FeatureTimeline::new(22_050, 512);

        // 1. Both timelines None
        let (e_none, l_none) = EnergyCompatibilityScorer::evaluate(None, None, (10.0, 14.0), (0.0, 4.0));
        assert!((e_none - 0.55).abs() < 1e-5, "Expected neutral 0.55, got {e_none}");
        assert!((l_none - 0.55).abs() < 1e-5, "Expected neutral 0.55, got {l_none}");

        // 2. One timeline empty
        let (e_empty, l_empty) =
            EnergyCompatibilityScorer::evaluate(Some(&tl_a), Some(&empty_tl), (10.0, 14.0), (0.0, 4.0));
        assert!((e_empty - 0.55).abs() < 1e-5);
        assert!((l_empty - 0.55).abs() < 1e-5);

        // 3. Out-of-coverage 10ms window (like GaplessHandoff on uncovered tail)
        let (e_uncov, l_uncov) =
            EnergyCompatibilityScorer::evaluate(Some(&tl_a), Some(&tl_a), (180.0, 180.01), (0.0, 0.01));
        assert!((e_uncov - 0.55).abs() < 1e-5, "Uncovered window must return 0.55, got {e_uncov}");
        assert!((l_uncov - 0.55).abs() < 1e-5, "Uncovered window must return 0.55, got {l_uncov}");

        // 4. evaluate_audible_overlap reports evidence_available = false & neutral 0.55
        let eval = EnergyCompatibilityScorer::evaluate_audible_overlap(
            Some(&tl_a),
            Some(&empty_tl),
            (10.0, 14.0),
            (0.0, 4.0),
            EnvelopeKind::EqualPower,
        );
        assert!(!eval.evidence_available);
        assert!(!eval.mostly_silent_overlap);
        assert!((eval.energy_score - 0.55).abs() < 1e-5);
        assert!((eval.loudness_score - 0.55).abs() < 1e-5);
        assert!(eval.outgoing_pre_gain_rms_db.is_some());
        assert!(eval.incoming_pre_gain_rms_db.is_none());
    }

    #[test]
    fn test_quiet_tail_plus_silent_intro_flags_mostly_silent_overlap() {
        // Track A: full body at 0.22 (-13 dBFS) until 26.3s, then quiet decaying tail over [26.3..30.0s]
        let tl_a = build_timeline(30.0, |t| {
            if t < 26.3 {
                0.22
            } else {
                let p = ((t - 26.3) / 3.7).clamp(0.0, 1.0);
                // Rapidly decaying tail from 0.04 down to 0.001
                0.04 * (1.0 - p).powi(2) + 0.001
            }
        });

        // Track B: 1.5s digital silence intro (-96 dBFS), then full-energy body at 0.22
        let tl_b = build_timeline(30.0, |t| {
            if t < 1.5 {
                0.0
            } else {
                0.22
            }
        });

        let eval = EnergyCompatibilityScorer::evaluate_audible_overlap(
            Some(&tl_a),
            Some(&tl_b),
            (26.3, 30.0),
            (0.0, 3.7),
            EnvelopeKind::EqualPower,
        );

        assert!(eval.evidence_available);
        assert!(
            eval.predicted_post_gain_overlap_secs < 1.2,
            "Expected low predicted post-gain overlap, got {:.2}s",
            eval.predicted_post_gain_overlap_secs
        );
        assert!(
            eval.overlap_audibility_ratio < 0.35,
            "Expected low overlap audibility ratio, got {:.2}",
            eval.overlap_audibility_ratio
        );
        assert!(
            eval.mostly_silent_overlap,
            "3.7s overlap over quiet tail + 1.5s silent intro must set mostly_silent_overlap"
        );
        assert!(
            eval.energy_score < 0.55,
            "Mostly silent multi-second overlap should smoothly lower energy_score, got {:.2}",
            eval.energy_score
        );
    }

    #[test]
    fn test_quiet_acoustic_passage_not_falsely_penalized() {
        // -32 dBFS continuous RMS ~= 10^(-32/20) ~= 0.02512
        let quiet_rms = 10.0f32.powf(-32.0 / 20.0);
        let tl_a = build_timeline(24.0, |_| quiet_rms);
        let tl_b = build_timeline(24.0, |_| quiet_rms);

        let eval = EnergyCompatibilityScorer::evaluate_audible_overlap(
            Some(&tl_a),
            Some(&tl_b),
            (18.0, 22.0),
            (0.0, 4.0),
            EnvelopeKind::EqualPower,
        );

        assert!(eval.evidence_available);
        assert!(
            !eval.mostly_silent_overlap,
            "Continuous -32 dBFS acoustic passage must NOT trigger mostly_silent_overlap (ratio={:.2})",
            eval.overlap_audibility_ratio
        );
        assert!(
            eval.overlap_audibility_ratio >= 0.70,
            "Continuous -32 dBFS acoustic overlap should be clearly audible, got ratio {:.2}",
            eval.overlap_audibility_ratio
        );
        assert!(
            eval.energy_score >= 0.85,
            "Continuous quiet acoustic track must not receive false silence penalty, got {:.2}",
            eval.energy_score
        );
        assert!(
            eval.energy_dip_db.abs() < 0.5,
            "Equal-power blend of steady tracks should have ~0 dB dip, got {:.2} dB",
            eval.energy_dip_db
        );
    }

    #[test]
    fn test_full_energy_overlap_high_audibility_and_continuity() {
        let tl_a = build_timeline(30.0, |_| 0.25);
        let tl_b = build_timeline(30.0, |_| 0.25);

        let eval = EnergyCompatibilityScorer::evaluate_audible_overlap(
            Some(&tl_a),
            Some(&tl_b),
            (22.0, 26.0),
            (0.0, 4.0),
            EnvelopeKind::EqualPower,
        );

        assert!(eval.evidence_available);
        assert!(!eval.mostly_silent_overlap);
        assert!(
            eval.overlap_audibility_ratio >= 0.70,
            "Expected overlap_audibility_ratio >= 0.70, got {:.2}",
            eval.overlap_audibility_ratio
        );
        assert!(
            eval.predicted_post_gain_overlap_secs >= 2.8,
            "Expected >= 2.8s audible overlap out of 4.0s, got {:.2}s",
            eval.predicted_post_gain_overlap_secs
        );
        assert!(eval.energy_score >= 0.90, "Expected high energy continuity, got {:.2}", eval.energy_score);
        assert!(eval.loudness_score >= 0.95, "Expected high loudness match, got {:.2}", eval.loudness_score);
        assert!(eval.energy_dip_db.abs() < 0.5);
        assert!(eval.gain_buildup_db < 0.5);
    }
}
