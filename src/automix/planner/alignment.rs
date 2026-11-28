//! Beat, downbeat, and metric alignment calculation (signed circular phase & octave-aware native drift).

use crate::automix::analysis::rhythm::MeterKind;
use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::planner::types::AlignmentMetrics;

/// Evaluates beat, downbeat, and phase alignment between outgoing and incoming tracks.
pub struct AlignmentEvaluator;

impl AlignmentEvaluator {
    /// Returns the signed offset `(nearest_event_time - ref_time)` wrapped into `[-period/2, +period/2]`,
    /// scanning an iterator directly with ZERO heap allocations.
    fn signed_phase_offset_iter(mut events: impl Iterator<Item = f32>, ref_time: f32, period: f32) -> Option<f32> {
        if period <= 1e-3 {
            return None;
        }
        let mut best_t = events.next()?;
        let mut best_dist = (best_t - ref_time).abs();
        for t in events {
            let d = (t - ref_time).abs();
            if d < best_dist {
                best_dist = d;
                best_t = t;
            }
        }
        let mut diff = (best_t - ref_time).rem_euclid(period);
        if diff > period * 0.5 {
            diff -= period;
        }
        Some(diff)
    }

    /// Circular distance between two signed phase offsets modulo `period` in `[0, period/2]`.
    fn circular_phase_distance(off_a: f32, off_b: f32, period: f32) -> f32 {
        if period <= 1e-3 {
            return (off_a - off_b).abs();
        }
        let d = (off_a - off_b).rem_euclid(period);
        d.min(period - d)
    }

    /// Computes alignment metrics for a proposed transition between Track A and Track B.
    ///
    /// `time_a`: candidate transition start timestamp on Track A (absolute source seconds).
    /// `time_b`: candidate transition start timestamp on Track B (typically 0.0s).
    /// `duration_secs`: proposed overlap duration.
    pub fn evaluate(
        timeline_a: Option<&FeatureTimeline>,
        timeline_b: Option<&FeatureTimeline>,
        time_a: f32,
        time_b: f32,
        duration_secs: f32,
    ) -> AlignmentMetrics {
        let rhythm_a = timeline_a.and_then(|t| t.rhythm()).filter(|r| r.confidence.is_rhythmic && !r.beats.is_empty());
        let rhythm_b = timeline_b.and_then(|t| t.rhythm()).filter(|r| r.confidence.is_rhythmic && !r.beats.is_empty());

        let cov_a = timeline_a.map_or(0.0, |t| t.coverage_ratio(time_a, time_a + duration_secs.max(0.1)));
        let cov_b = timeline_b.map_or(0.0, |t| t.coverage_ratio(time_b, time_b + duration_secs.max(0.1)));
        let coverage = (cov_a * cov_b).sqrt();

        let (Some(ra), Some(rb)) = (rhythm_a, rhythm_b) else {
            return AlignmentMetrics {
                beat_phase_error_secs: 0.25,
                downbeat_error_secs: 0.50,
                cumulative_drift_beats: 0.50,
                tempo_ratio: 1.0,
                bpm_delta: 0.0,
                meter_compatible: false,
                rhythm_confidence: 0.0,
                rhythm_available: false,
                measured_outgoing_bpm: rhythm_a.map(|r| r.tempo_map.bpm_at(time_a).clamp(40.0, 240.0)),
                measured_incoming_bpm: rhythm_b.map(|r| r.tempo_map.bpm_at(time_b).clamp(40.0, 240.0)),
            };
        };

        let bpm_a = ra.tempo_map.bpm_at(time_a).clamp(40.0, 240.0);
        let bpm_b = rb.tempo_map.bpm_at(time_b).clamp(40.0, 240.0);

        // Octave-aware tempo relationship (e.g., 70 BPM half-time aligns cleanly with 140 BPM double-time)
        let d_direct = (bpm_a - bpm_b).abs();
        let d_double_b = (bpm_a - bpm_b * 2.0).abs();
        let d_half_b = (bpm_a - bpm_b * 0.5).abs();
        let (eff_bpm_b, bpm_delta) = if d_double_b < d_direct && d_double_b <= d_half_b {
            (bpm_b * 2.0, d_double_b)
        } else if d_half_b < d_direct {
            (bpm_b * 0.5, d_half_b)
        } else {
            (bpm_b, d_direct)
        };

        let tempo_ratio = if bpm_a > 1e-3 { eff_bpm_b / bpm_a } else { 1.0 };
        let period_a = 60.0 / bpm_a;
        let period_b = 60.0 / eff_bpm_b.max(40.0);
        let avg_period = 0.5 * (period_a + period_b);

        // 1. Signed circular beat phase alignment (zero-allocation scan over beats)
        let has_conf_a = ra.beats.iter().any(|b| !b.is_inferred);
        let has_conf_b = rb.beats.iter().any(|b| !b.is_inferred);
        let off_a = Self::signed_phase_offset_iter(
            ra.beats.iter().filter(|b| !has_conf_a || !b.is_inferred).map(|b| b.time_secs),
            time_a,
            period_a,
        );
        let off_b = Self::signed_phase_offset_iter(
            rb.beats.iter().filter(|b| !has_conf_b || !b.is_inferred).map(|b| b.time_secs),
            time_b,
            period_b,
        );

        let beat_phase_error = match (off_a, off_b) {
            (Some(oa), Some(ob)) => Self::circular_phase_distance(oa, ob, avg_period),
            _ => 0.25,
        };

        // 2. Signed circular downbeat (bar boundary) alignment (zero-allocation scan)
        let meter_a = ra.meter.kind;
        let meter_b = rb.meter.kind;
        let meter_compatible = meter_a == meter_b && meter_a != MeterKind::Unknown;
        let bar_beats = ra.meter.numerator.max(1) as f32;
        let bar_period = avg_period * bar_beats;

        let downbeat_error = if meter_compatible {
            match (
                Self::signed_phase_offset_iter(ra.downbeats.iter().map(|d| d.time_secs), time_a, period_a * bar_beats),
                Self::signed_phase_offset_iter(rb.downbeats.iter().map(|d| d.time_secs), time_b, period_b * bar_beats),
            ) {
                (Some(da), Some(db)) => Self::circular_phase_distance(da, db, bar_period),
                _ => 0.45,
            }
        } else {
            0.50
        };

        // 3. Expected cumulative drift in beats across overlap at native playback speeds
        let cumulative_drift_beats = (bpm_delta / 60.0) * duration_secs;

        // 4. Combined rhythmic confidence weighted by actual window coverage
        let raw_conf = (ra.confidence.beat_grid_confidence * rb.confidence.beat_grid_confidence).sqrt();
        let rhythm_confidence = (raw_conf * coverage).clamp(0.0, 1.0);

        AlignmentMetrics {
            beat_phase_error_secs: beat_phase_error,
            downbeat_error_secs: downbeat_error,
            cumulative_drift_beats,
            tempo_ratio,
            bpm_delta,
            meter_compatible,
            rhythm_confidence,
            rhythm_available: true,
            measured_outgoing_bpm: Some(bpm_a),
            measured_incoming_bpm: Some(bpm_b),
        }
    }
}
