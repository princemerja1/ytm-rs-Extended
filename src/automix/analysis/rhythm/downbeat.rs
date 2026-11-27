//! Downbeat tracking and bar phase identification.

use crate::automix::analysis::rhythm::meter::Meter;

/// Downbeat event denoting the beginning of a musical measure (bar).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DownbeatEvent {
    /// Timestamp in seconds.
    pub time_secs: f32,
    /// 0-indexed bar number across the analyzed track.
    pub bar_index: u32,
    /// Downbeat phase identification confidence [0.0, 1.0].
    pub confidence: f32,
    /// Metric signature for this bar.
    pub meter: Meter,
}

/// Downbeat detector searching for optimal bar phase alignment.
pub struct DownbeatDetector;

impl DownbeatDetector {
    /// Find downbeats given detected beat times, beat strengths, bass ratios, and chroma distances.
    ///
    /// Evaluates candidate bar phase alignments phi in 0..M (where M is beats per bar).
    /// Scores downbeat candidates using bass prominence, novelty strength, energy jumps,
    /// and harmonic changes (chords change primarily on downbeats).
    pub fn detect(
        beat_times: &[f32],
        beat_strengths: &[f32],
        bass_ratios: &[f32],
        chroma_novelties: &[f32],
        meter: Meter,
    ) -> (Vec<DownbeatEvent>, usize, f32) {
        if beat_times.is_empty() {
            return (Vec::new(), 0, 0.0);
        }

        let m = meter.numerator.max(1) as usize;
        let n = beat_times.len();

        if n < m {
            // Fewer beats than a full bar; treat first beat as downbeat
            let event = DownbeatEvent {
                time_secs: beat_times[0],
                bar_index: 0,
                confidence: 0.4,
                meter,
            };
            return (vec![event], 0, 0.4);
        }

        let mut phase_scores = vec![0.0f32; m];
        let mut phase_counts = vec![0usize; m];

        for i in 0..n {
            let phase = i % m;
            let str_val = beat_strengths.get(i).copied().unwrap_or(0.0);
            let bass_val = bass_ratios.get(i).copied().unwrap_or(0.0);
            let chr_val = chroma_novelties.get(i).copied().unwrap_or(0.0);

            // Composite downbeat evidence:
            // 40% Bass kick energy + 30% Chroma chord change + 30% Novelty strength
            let score = bass_val * 0.40 + chr_val * 0.30 + str_val * 0.30;
            phase_scores[phase] += score;
            phase_counts[phase] += 1;
        }

        // Normalize phase scores by count
        for p in 0..m {
            if phase_counts[p] > 0 {
                phase_scores[p] /= phase_counts[p] as f32;
            }
        }

        // Identify best phase
        let mut best_phase = 0usize;
        let mut best_score = phase_scores[0];
        let mut second_best_score = 0.0f32;

        for (p, &score) in phase_scores.iter().enumerate().take(m) {
            if score > best_score {
                second_best_score = best_score;
                best_score = score;
                best_phase = p;
            } else if score > second_best_score && p != best_phase {
                second_best_score = score;
            }
        }

        // Downbeat confidence from contrast against runner up
        let contrast = if best_score > 1e-6 {
            ((best_score - second_best_score) / best_score).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let confidence = (0.50 + contrast * 0.48).clamp(0.2, 0.98);

        // Generate downbeat events
        let mut downbeats = Vec::new();

        for (bar_index, i) in (best_phase..n).step_by(m).enumerate() {
            downbeats.push(DownbeatEvent {
                time_secs: beat_times[i],
                bar_index: bar_index as u32,
                confidence,
                meter,
            });
        }

        (downbeats, best_phase, confidence)
    }
}
