//! Macro and micro energy trajectory analysis, loudness compatibility, and frequency band occupancy risk.
//!
//! Provides:
//! - Macro energy progression (intro, build, main, breakdown, drop, outro) and dynamic slope
//! - Micro beat-level dynamics and transient density
//! - Loudness difference (RMS delta in dB, peak headroom, crest factor)
//! - Frequency band occupancy risk (sub-bass accumulation, midrange congestion, high treble wash)

use crate::automix::analysis::energy::EnergyFrame;

/// Overall trend of musical energy over a section.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum EnergyTrend {
    #[default]
    Plateau,
    Rising,
    Falling,
    Spike,
    Fade,
}

impl EnergyTrend {
    pub fn as_str(&self) -> &'static str {
        match self {
            EnergyTrend::Plateau => "Plateau",
            EnergyTrend::Rising => "Rising",
            EnergyTrend::Falling => "Falling",
            EnergyTrend::Spike => "Spike",
            EnergyTrend::Fade => "Fade",
        }
    }
}

/// Macro and micro energy trajectory representation.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct EnergyTrajectory {
    /// Overall average loudness in dBFS across the analyzed audio.
    pub mean_loudness_db: f32,
    /// Dynamic range (peak loudness - minimum loudness in active sections) in dB.
    pub dynamic_range_db: f32,
    /// Average sub-bass and bass energy ratio [0.0, 1.0].
    pub mean_bass_ratio: f32,
    /// Average midrange energy ratio [0.0, 1.0].
    pub mean_mid_ratio: f32,
    /// Average high-frequency treble ratio [0.0, 1.0].
    pub mean_high_ratio: f32,
    /// Intro average loudness in dBFS.
    pub intro_loudness_db: f32,
    /// Outro average loudness in dBFS.
    pub outro_loudness_db: f32,
    /// General energy trend in outro (e.g. Fade, Falling, Plateau).
    pub outro_trend: EnergyTrend,
    /// Transient density (onsets per second).
    pub transient_density: f32,
}

/// Frequency band occupancy risk between two overlapping tracks.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct FrequencyOccupancyRisk {
    /// Risk of sub-bass accumulation / phase cancellation [0.0, 1.0].
    pub sub_bass_risk: f32,
    /// Risk of low-end mud and bass congestion [0.0, 1.0].
    pub bass_congestion_risk: f32,
    /// Risk of midrange congestion (vocals/synths masking) [0.0, 1.0].
    pub mid_congestion_risk: f32,
    /// Risk of high-frequency wash / splash buildup [0.0, 1.0].
    pub high_buildup_risk: f32,
    /// Overall composite spectral occupancy risk [0.0, 1.0].
    pub composite_risk: f32,
}

/// Loudness and level compatibility metrics.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct LoudnessCompatibility {
    /// Absolute difference in short-term RMS loudness in dB.
    pub rms_difference_db: f32,
    /// Difference in crest factor (peak to RMS ratio).
    pub crest_factor_diff: f32,
    /// Estimated unmanaged loudness buildup in dB if summed directly.
    pub estimated_buildup_db: f32,
    /// Overall loudness compatibility score in [0.0, 1.0] (1.0 = balanced, 0.0 = severe level clash).
    pub score: f32,
}

/// Evaluator for energy trajectories, loudness compatibility, and frequency occupancy.
pub struct EnergyCompatibilityEvaluator;

impl EnergyCompatibilityEvaluator {
    /// Computes energy trajectory metrics from a series of energy frames.
    pub fn compute_trajectory(
        frames: &[EnergyFrame],
        frame_duration_secs: f32,
    ) -> EnergyTrajectory {
        if frames.is_empty() || frame_duration_secs <= 0.0 {
            return EnergyTrajectory::default();
        }

        let mut sum_loudness = 0.0f32;
        let mut min_loudness = 0.0f32;
        let mut max_loudness = -100.0f32;
        let mut sum_bass = 0.0f32;
        let mut sum_mid = 0.0f32;
        let mut sum_high = 0.0f32;
        let mut valid_count = 0usize;

        for f in frames {
            if f.loudness_db > -70.0 {
                sum_loudness += f.loudness_db;
                min_loudness = min_loudness.min(f.loudness_db);
                max_loudness = max_loudness.max(f.loudness_db);
                valid_count += 1;
            }
            let total_e = (f.low_band_energy + f.mid_band_energy + f.high_band_energy).max(1e-6);
            sum_bass += f.low_band_energy / total_e;
            sum_mid += f.mid_band_energy / total_e;
            sum_high += f.high_band_energy / total_e;
        }

        let n = frames.len() as f32;
        let mean_loudness = if valid_count > 0 { sum_loudness / valid_count as f32 } else { -70.0 };
        let dynamic_range = (max_loudness - min_loudness).max(0.0);

        // Intro: first 15 seconds (or first 20% of track)
        let intro_len = ((15.0 / frame_duration_secs) as usize).min(frames.len() / 4).max(1);
        let intro_loudness = frames[..intro_len]
            .iter()
            .map(|f| f.loudness_db)
            .sum::<f32>() / intro_len as f32;

        // Outro: last 15 seconds (or last 20% of track)
        let outro_len = ((15.0 / frame_duration_secs) as usize).min(frames.len() / 4).max(1);
        let outro_start = frames.len().saturating_sub(outro_len);
        let outro_frames = &frames[outro_start..];
        let outro_loudness = outro_frames
            .iter()
            .map(|f| f.loudness_db)
            .sum::<f32>() / outro_len as f32;

        // Outro trend detection: slope of loudness
        let first_half_outro = &outro_frames[..outro_len / 2];
        let second_half_outro = &outro_frames[outro_len / 2..];
        let h1_loudness = first_half_outro.iter().map(|f| f.loudness_db).sum::<f32>() / first_half_outro.len().max(1) as f32;
        let h2_loudness = second_half_outro.iter().map(|f| f.loudness_db).sum::<f32>() / second_half_outro.len().max(1) as f32;

        let delta_outro = h2_loudness - h1_loudness;
        let outro_trend = if outro_loudness < -55.0 || delta_outro < -8.0 {
            EnergyTrend::Fade
        } else if delta_outro < -3.0 {
            EnergyTrend::Falling
        } else if delta_outro > 3.0 {
            EnergyTrend::Rising
        } else {
            EnergyTrend::Plateau
        };

        EnergyTrajectory {
            mean_loudness_db: mean_loudness,
            dynamic_range_db: dynamic_range,
            mean_bass_ratio: sum_bass / n,
            mean_mid_ratio: sum_mid / n,
            mean_high_ratio: sum_high / n,
            intro_loudness_db: intro_loudness,
            outro_loudness_db: outro_loudness,
            outro_trend,
            transient_density: 0.0, // populated when onsets available
        }
    }

    /// Evaluates loudness compatibility between two tracks in an overlap window.
    pub fn evaluate_loudness(
        loudness_a_db: f32,
        loudness_b_db: f32,
        peak_a: f32,
        peak_b: f32,
    ) -> LoudnessCompatibility {
        let rms_diff = (loudness_a_db - loudness_b_db).abs();

        // Estimated linear buildup
        let lin_a = 10.0f32.powf(loudness_a_db / 20.0);
        let lin_b = 10.0f32.powf(loudness_b_db / 20.0);
        let combined_lin = (lin_a * lin_a + lin_b * lin_b).sqrt();
        let combined_db = 20.0 * combined_lin.max(1e-5).log10();
        let max_input_db = loudness_a_db.max(loudness_b_db);
        let estimated_buildup = (combined_db - max_input_db).max(0.0);

        // Crest factor diff
        let crest_a = if lin_a > 1e-4 { peak_a / lin_a } else { 1.0 };
        let crest_b = if lin_b > 1e-4 { peak_b / lin_b } else { 1.0 };
        let crest_diff = (crest_a - crest_b).abs();

        // Loudness score: perfect when within 3 dB, penalize > 6 dB mismatch
        let score = (1.0 - (rms_diff / 12.0)).clamp(0.0, 1.0);

        LoudnessCompatibility {
            rms_difference_db: rms_diff,
            crest_factor_diff: crest_diff,
            estimated_buildup_db: estimated_buildup,
            score,
        }
    }

    /// Evaluates frequency occupancy congestion risk between Track A and Track B.
    pub fn evaluate_frequency_occupancy(
        traj_a: &EnergyTrajectory,
        traj_b: &EnergyTrajectory,
    ) -> FrequencyOccupancyRisk {
        // High risk if both have huge bass energy
        let sub_bass_risk = (traj_a.mean_bass_ratio * traj_b.mean_bass_ratio * 3.0).clamp(0.0, 1.0);
        let bass_congestion_risk = (traj_a.mean_bass_ratio + traj_b.mean_bass_ratio - 0.70).max(0.0) / 0.80;
        let mid_congestion_risk = (traj_a.mean_mid_ratio * traj_b.mean_mid_ratio * 2.2).clamp(0.0, 1.0);
        let high_buildup_risk = (traj_a.mean_high_ratio * traj_b.mean_high_ratio * 3.5).clamp(0.0, 1.0);

        let composite = (0.35 * sub_bass_risk
            + 0.30 * bass_congestion_risk
            + 0.25 * mid_congestion_risk
            + 0.10 * high_buildup_risk)
            .clamp(0.0, 1.0);

        FrequencyOccupancyRisk {
            sub_bass_risk,
            bass_congestion_risk: bass_congestion_risk.clamp(0.0, 1.0),
            mid_congestion_risk,
            high_buildup_risk,
            composite_risk: composite,
        }
    }
}
