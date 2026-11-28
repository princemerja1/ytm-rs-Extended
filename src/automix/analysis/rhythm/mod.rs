//! Phase 3: Native Rhythmic Intelligence, Adaptive Beat Tracking, Downbeats & Phrase Candidates.
//!
//! Submodules:
//! - `periodicity`: Multi-band rhythmic novelty combination and tempo estimation across 50–220 BPM.
//! - `beat`: Adaptive dynamic programming beat tracking with missing beat interpolation and swing estimation.
//! - `tempo_map`: Local tempo variations, segment demarcation, and time-dependent BPM querying.
//! - `meter`: Metric hypothesis evaluation (4/4, 3/4, 6/8, 5/4, 7/8, Unknown).
//! - `downbeat`: Independent downbeat tracking, bar phase search, and measure alignment.
//! - `phrase`: Heuristic musical phrase grouping (4, 8, 16-bar candidates and structural shifts).
//! - `confidence`: Formal confidence scoring and silence/noise/unmetered audio rejection.

pub mod beat;
pub mod confidence;
pub mod downbeat;
pub mod meter;
pub mod periodicity;
pub mod phrase;
pub mod tempo_map;

#[cfg(test)]
pub mod tests;

pub use beat::{BeatEvent, BeatTracker};
pub use confidence::RhythmConfidence;
pub use downbeat::{DownbeatDetector, DownbeatEvent};
pub use meter::{Meter, MeterKind};
pub use periodicity::{PeriodicityEstimator, RhythmPeriodicity};
pub use phrase::{PhraseCandidate, PhraseDetector, PhraseKind};
pub use tempo_map::{TempoMap, TempoSegment};

use crate::automix::analysis::timeline::FeatureTimeline;

/// Comprehensive native rhythmic intelligence analysis output.
#[derive(Clone, Debug, PartialEq)]
pub struct RhythmAnalysis {
    /// Ordered sequence of beat events.
    pub beats: Vec<BeatEvent>,
    /// Ordered sequence of downbeat events.
    pub downbeats: Vec<DownbeatEvent>,
    /// Global and segmented tempo map.
    pub tempo_map: TempoMap,
    /// Dominant primary tempo in Beats Per Minute.
    pub primary_bpm: f32,
    /// Estimated musical meter.
    pub meter: Meter,
    /// Structural phrase candidates (4/8/16-bar blocks).
    pub phrase_candidates: Vec<PhraseCandidate>,
    /// Multi-factor rhythmic confidence and validity indicators.
    pub confidence: RhythmConfidence,
    /// Estimated swing ratio (1.0 = straight, 1.5–2.0 = swing/shuffle).
    pub swing_ratio: f32,
}

impl Default for RhythmAnalysis {
    fn default() -> Self {
        Self {
            beats: Vec::new(),
            downbeats: Vec::new(),
            tempo_map: TempoMap::default(),
            primary_bpm: 120.0,
            meter: Meter::default(),
            phrase_candidates: Vec::new(),
            confidence: RhythmConfidence::default(),
            swing_ratio: 1.0,
        }
    }
}

/// Orchestrator for native rhythmic intelligence and beat tracking.
#[derive(Default)]
pub struct RhythmAnalyzer {
    periodicity_estimator: PeriodicityEstimator,
    beat_tracker: BeatTracker,
}

impl RhythmAnalyzer {
    pub fn new(min_bpm: f32, max_bpm: f32) -> Self {
        Self {
            periodicity_estimator: PeriodicityEstimator::new(min_bpm, max_bpm, 0.5),
            beat_tracker: BeatTracker::default(),
        }
    }

    /// Execute complete rhythmic analysis on an audio timeline and broadband onset envelope.
    pub fn analyze(
        &self,
        timeline: &FeatureTimeline,
        broadband_envelope: &[f32],
    ) -> RhythmAnalysis {
        let hop_duration = timeline.hop_duration_secs();

        // 1. Periodicity and Multi-band Novelty Extraction
        let periodicity = self.periodicity_estimator.analyze(
            broadband_envelope,
            timeline,
            hop_duration,
        );

        // 2. Dynamic Programming Beat Tracking
        let (mut beats, swing_ratio) = self.beat_tracker.track(
            &periodicity.combined_envelope,
            periodicity.primary_period_frames,
            hop_duration,
            periodicity.primary_confidence,
        );

        let source_offset = timeline.source_offset_secs();
        for b in &mut beats {
            b.time_secs += source_offset;
        }

        if beats.is_empty() {
            let conf = RhythmConfidence {
                rejection_reason: Some("No beats detected in audio signal".to_string()),
                ..Default::default()
            };
            return RhythmAnalysis {
                confidence: conf,
                primary_bpm: periodicity.primary_bpm,
                ..Default::default()
            };
        }

        // 3. Extract beat-synchronous metrics for meter and downbeat analysis
        let beat_times: Vec<f32> = beats.iter().map(|b| b.time_secs).collect();
        let beat_strengths: Vec<f32> = beats.iter().map(|b| b.strength).collect();
        let bass_ratios: Vec<f32> = beats
            .iter()
            .map(|b| {
                timeline
                    .frame_at_time(b.time_secs)
                    .map(|f| f.bass_ratio)
                    .unwrap_or(0.0)
            })
            .collect();

        // Compute chroma novelty at beat positions (harmonic change detection)
        let mut chroma_novelties = Vec::with_capacity(beats.len());
        for b in &beats {
            let t = b.time_secs;
            let f_pre = timeline.frame_at_time((t - 0.15).max(0.0));
            let f_post = timeline.frame_at_time(t + 0.15);
            if let (Some(pre), Some(post)) = (f_pre, f_post) {
                // Cosine distance between pre-beat and post-beat chroma vectors
                let dist = 1.0 - pre.chroma.cosine_similarity(&post.chroma);
                chroma_novelties.push(dist.max(0.0));
            } else {
                chroma_novelties.push(0.0);
            }
        }

        // 4. Meter estimation (4/4, 3/4, 6/8, 5/4, 7/8)
        let meter = Meter::estimate(&beat_strengths, &bass_ratios);

        // 5. Downbeat phase identification
        let (downbeats, best_phase, downbeat_conf) = DownbeatDetector::detect(
            &beat_times,
            &beat_strengths,
            &bass_ratios,
            &chroma_novelties,
            meter,
        );

        // 6. Annotate beat events with bar index and downbeat status
        let m = meter.numerator.max(1) as usize;
        for b in &mut beats {
            let idx = b.beat_index as usize;
            let is_downbeat = idx >= best_phase && (idx - best_phase).is_multiple_of(m);
            b.is_downbeat = is_downbeat;
            b.bar_index = if idx >= best_phase {
                ((idx - best_phase) / m) as u32
            } else {
                0
            };
            b.beat_in_bar = if idx >= best_phase {
                (((idx - best_phase) % m) + 1) as u16
            } else {
                (((idx + m - best_phase) % m) + 1) as u16
            };
        }

        // 7. Tempo Map Construction
        let tempo_map = TempoMap::from_beat_times(
            &beat_times,
            periodicity.primary_bpm,
            periodicity.primary_confidence,
        );

        // 8. Phrase Candidate Detection (evidence-driven using RMS + chroma novelty across bars)
        let rms_per_downbeat: Vec<f32> = downbeats
            .iter()
            .map(|db| {
                timeline
                    .frame_at_time(db.time_secs)
                    .map(|f| f.rms)
                    .unwrap_or(0.1)
            })
            .collect();

        let chroma_shift_per_downbeat: Vec<f32> = downbeats
            .iter()
            .map(|db| {
                let pre = timeline.frame_at_time((db.time_secs - 0.5).max(timeline.analyzed_start_secs()));
                let post = timeline.frame_at_time((db.time_secs + 0.5).min(timeline.analyzed_end_secs()));
                match (pre, post) {
                    (Some(a), Some(b)) => (1.0 - a.chroma.cosine_similarity(&b.chroma)).clamp(0.0, 1.0),
                    _ => 0.0,
                }
            })
            .collect();

        let phrase_candidates = PhraseDetector::detect_with_evidence(
            &downbeats,
            timeline.analyzed_start_secs(),
            timeline.analyzed_end_secs(),
            &rms_per_downbeat,
            &chroma_shift_per_downbeat,
        );

        // 9. Comprehensive Rhythmic Confidence & Rejection Scoring
        let mut intervals = Vec::with_capacity(beat_times.len().saturating_sub(1));
        for i in 1..beat_times.len() {
            intervals.push(beat_times[i] - beat_times[i - 1]);
        }

        let mean_dt: f32 = if !intervals.is_empty() {
            intervals.iter().sum::<f32>() / intervals.len() as f32
        } else {
            0.5
        };

        let var_dt: f32 = if !intervals.is_empty() {
            intervals
                .iter()
                .map(|&dt| (dt - mean_dt) * (dt - mean_dt))
                .sum::<f32>()
                / intervals.len() as f32
        } else {
            0.0
        };

        let interval_cv = var_dt.sqrt() / mean_dt.max(1e-6);

        // Overall RMS of timeline
        let frames = timeline.frames();
        let overall_rms = if !frames.is_empty() {
            frames.iter().map(|f| f.rms).sum::<f32>() / frames.len() as f32
        } else {
            0.1
        };

        let mut confidence = RhythmConfidence::evaluate(
            broadband_envelope,
            periodicity.acf_peak_ratio,
            interval_cv,
            overall_rms,
        );

        confidence.downbeat_confidence = downbeat_conf;
        confidence.phrase_confidence = if !phrase_candidates.is_empty() {
            phrase_candidates
                .iter()
                .map(|p| p.confidence)
                .sum::<f32>()
                / phrase_candidates.len() as f32
        } else {
            0.0
        };

        RhythmAnalysis {
            beats,
            downbeats,
            tempo_map,
            primary_bpm: periodicity.primary_bpm,
            meter,
            phrase_candidates,
            confidence,
            swing_ratio,
        }
    }
}
