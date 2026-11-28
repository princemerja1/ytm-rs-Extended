//! Beat, downbeat, and metric alignment calculation.

use crate::automix::analysis::rhythm::MeterKind;
use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::planner::types::AlignmentMetrics;

/// Evaluates beat, downbeat, and phase alignment between outgoing and incoming tracks.
pub struct AlignmentEvaluator;

impl AlignmentEvaluator {
    /// Computes alignment metrics for a proposed transition between Track A and Track B.
    ///
    /// `time_a`: candidate transition start timestamp on Track A.
    /// `time_b`: candidate transition start timestamp on Track B (typically 0.0s).
    /// `duration_secs`: proposed overlap duration.
    pub fn evaluate(
        timeline_a: Option<&FeatureTimeline>,
        timeline_b: Option<&FeatureTimeline>,
        time_a: f32,
        time_b: f32,
        duration_secs: f32,
    ) -> AlignmentMetrics {
        let bpm_a = timeline_a
            .and_then(|t| t.rhythm())
            .map(|r| r.tempo_map.bpm_at(time_a))
            .unwrap_or(120.0);
        let bpm_b = timeline_b
            .and_then(|t| t.rhythm())
            .map(|r| r.tempo_map.bpm_at(time_b))
            .unwrap_or(120.0);

        let bpm_delta = (bpm_a - bpm_b).abs();
        let tempo_ratio = if bpm_a > 1e-3 { bpm_b / bpm_a } else { 1.0 };

        // 1. Beat phase error at trigger point
        let beat_error_a = timeline_a
            .and_then(|t| t.rhythm())
            .map(|r| {
                r.beats.iter()
                    .map(|b| (b.time_secs - time_a).abs())
                    .min_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal))
                    .unwrap_or(0.0)
            })
            .unwrap_or(0.0);
        let beat_error_b = timeline_b
            .and_then(|t| t.rhythm())
            .map(|r| {
                r.beats.iter()
                    .map(|b| (b.time_secs - time_b).abs())
                    .min_by(|x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal))
                    .unwrap_or(0.0)
            })
            .unwrap_or(0.0);
        let beat_phase_error = (beat_error_a - beat_error_b).abs();

        // 2. Downbeat (bar boundary) error
        let is_downbeat_a = timeline_a
            .and_then(|t| t.rhythm())
            .map(|r| r.downbeats.iter().any(|d| (d.time_secs - time_a).abs() < 0.08))
            .unwrap_or(false);
        let is_downbeat_b = timeline_b
            .and_then(|t| t.rhythm())
            .map(|r| r.downbeats.iter().any(|d| (d.time_secs - time_b).abs() < 0.08))
            .unwrap_or(false);

        let downbeat_error = if is_downbeat_a && is_downbeat_b {
            0.0
        } else if is_downbeat_a || is_downbeat_b {
            0.15
        } else {
            0.40
        };

        // 3. Expected cumulative drift in beats across overlap at native speeds
        // drift = (delta_bpm / 60) * duration_secs
        let cumulative_drift_beats = (bpm_delta / 60.0) * duration_secs;

        // 4. Meter compatibility
        let meter_a = timeline_a.and_then(|t| t.rhythm()).map(|r| r.meter.kind).unwrap_or(MeterKind::Unknown);
        let meter_b = timeline_b.and_then(|t| t.rhythm()).map(|r| r.meter.kind).unwrap_or(MeterKind::Unknown);
        let meter_compatible = meter_a == meter_b && meter_a != MeterKind::Unknown;

        AlignmentMetrics {
            beat_phase_error_secs: beat_phase_error,
            downbeat_error_secs: downbeat_error,
            cumulative_drift_beats,
            tempo_ratio,
            bpm_delta,
            meter_compatible,
        }
    }
}
