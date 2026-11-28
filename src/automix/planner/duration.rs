//! Music-dependent overlap duration calculation and candidate duration selection.

/// Computes musical and temporal duration candidates based on track tempo, meter, and windows.
pub struct DurationSelector;

impl DurationSelector {
    /// Generates candidate overlap durations in seconds based on available musical evidence.
    ///
    /// `bpm`: estimated tempo of track (or average tempo between tracks).
    /// `max_allowed_secs`: maximum duration constrained by available audio and buffer.
    pub fn select_durations(bpm: Option<f32>, max_allowed_secs: f32) -> Vec<f32> {
        let mut durations = Vec::with_capacity(8);

        // Musical blends and smooth fades are fundamental options (minimum 1.0s)
        if max_allowed_secs >= 1.50 {
            durations.push(1.50); // Short smooth fade
        }
        if max_allowed_secs >= 3.00 {
            durations.push(3.00); // Standard quick fade
        }

        if let Some(tempo) = bpm {
            if (50.0..=220.0).contains(&tempo) {
                let beat_sec = 60.0 / tempo;
                let bar_sec = beat_sec * 4.0; // Assume 4/4 meter nominal

                // 1-bar, 2-bar, 4-bar, and 8-bar musical durations
                let d_1bar = bar_sec;
                let d_2bar = bar_sec * 2.0;
                let d_4bar = bar_sec * 4.0;
                let d_8bar = bar_sec * 8.0;

                if d_1bar <= max_allowed_secs && d_1bar >= 1.0 {
                    durations.push(d_1bar);
                }
                if d_2bar <= max_allowed_secs && d_2bar >= 2.0 {
                    durations.push(d_2bar);
                }
                if d_4bar <= max_allowed_secs && d_4bar >= 4.0 {
                    durations.push(d_4bar);
                }
                if d_8bar <= max_allowed_secs && d_8bar >= 8.0 {
                    durations.push(d_8bar);
                }
            }
        } else {
            // Non-tempo musical fallback durations
            if max_allowed_secs >= 4.0 {
                durations.push(4.0);
            }
            if max_allowed_secs >= 6.0 {
                durations.push(6.0);
            }
            if max_allowed_secs >= 8.0 {
                durations.push(8.0);
            }
            if max_allowed_secs >= 12.0 {
                durations.push(12.0);
            }
        }

        // Deduplicate and filter strictly within [1.0, max_allowed_secs]
        durations.retain(|&d| d >= 1.00 && d <= max_allowed_secs);
        durations.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        durations.dedup_by(|a, b| (*a - *b).abs() < 0.25);

        durations
    }
}
