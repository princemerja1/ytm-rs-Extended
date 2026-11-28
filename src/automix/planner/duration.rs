//! Music-dependent overlap duration calculation and candidate duration selection.
//!
//! Distinguishes:
//! - True gapless handoff / anti-click micro-ramp (handled explicitly by CandidateGenerator: 0.010s)
//! - Very short musical transition (0.45s - 0.85s) for cold endings, tight vocal intros, or clashing pairs
//! - Short smooth crossfade (1.5s - 3.0s)
//! - Tempo-derived bar blends (1-bar, 2-bar, 4-bar, 8-bar)
//! - Incoming pre-vocal intro matched duration

/// Computes musical and temporal duration candidates based on track tempo, meter, and windows.
pub struct DurationSelector;

impl DurationSelector {
    /// Generates candidate overlap durations in seconds based on available musical evidence.
    ///
    /// `bpm`: estimated tempo of track (or average tempo between tracks).
    /// `max_allowed_secs`: maximum duration constrained by available audio and buffer.
    pub fn select_durations(bpm: Option<f32>, max_allowed_secs: f32) -> Vec<f32> {
        Self::select_durations_with_intro(bpm, None, max_allowed_secs)
    }

    /// Generates candidate overlap durations including optional incoming pre-vocal intro length.
    pub fn select_durations_with_intro(
        bpm: Option<f32>,
        incoming_intro_secs: Option<f32>,
        max_allowed_secs: f32,
    ) -> Vec<f32> {
        let mut durations = Vec::with_capacity(10);

        // Very short musical transition (for cold endings, abrupt vocal intros, or incompatible tracks)
        if max_allowed_secs >= 0.45 {
            durations.push(0.45);
        }
        if max_allowed_secs >= 0.85 {
            durations.push(0.85);
        }

        // Short smooth crossfades
        if max_allowed_secs >= 1.50 {
            durations.push(1.50);
        }
        if max_allowed_secs >= 3.00 {
            durations.push(3.00);
        }

        // Incoming pre-vocal intro matched duration: finish blend cleanly right before main vocal enters!
        if let Some(intro) = incoming_intro_secs
            && intro >= 0.50
            && intro <= max_allowed_secs
        {
            durations.push(intro);
        }

        if let Some(tempo) = bpm {
            if (50.0..=220.0).contains(&tempo) {
                let beat_sec = 60.0 / tempo;
                let bar_sec = beat_sec * 4.0;

                // 1-bar, 2-bar, 4-bar, and 8-bar musical durations
                for &bars in &[1.0f32, 2.0, 4.0, 8.0] {
                    let d = bar_sec * bars;
                    if d <= max_allowed_secs && d >= 1.0 {
                        durations.push(d);
                    }
                }
            }
        } else {
            for &d in &[4.0f32, 6.0, 8.0, 12.0] {
                if d <= max_allowed_secs {
                    durations.push(d);
                }
            }
        }

        // Deduplicate and filter strictly within [0.35, max_allowed_secs]
        durations.retain(|&d| d >= 0.35 && d <= max_allowed_secs);
        durations.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        durations.dedup_by(|a, b| (*a - *b).abs() < 0.20);

        durations
    }
}
