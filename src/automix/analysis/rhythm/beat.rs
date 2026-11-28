//! Adaptive beat tracking with dynamic programming, missing beat interpolation, and swing detection.

/// Individual beat event along the timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BeatEvent {
    /// Timestamp in seconds.
    pub time_secs: f32,
    /// Monotonically increasing beat sequence number (0-indexed).
    pub beat_index: u32,
    /// Measure index containing this beat.
    pub bar_index: u32,
    /// 1-indexed position of this beat within the measure (e.g. 1..=4 for 4/4).
    pub beat_in_bar: u16,
    /// Tracking confidence for this beat [0.0, 1.0].
    pub confidence: f32,
    /// Whether this beat is the downbeat (first beat of the measure).
    pub is_downbeat: bool,
    /// Whether this beat was inferred/interpolated over low onset evidence.
    pub is_inferred: bool,
    /// Local instantaneous tempo in BPM at this beat.
    pub local_bpm: f32,
    /// Onset/rhythmic strength at this beat location.
    pub strength: f32,
}

/// Adaptive beat tracker using dynamic programming phase optimization.
pub struct BeatTracker {
    transition_penalty_weight: f32,
}

impl Default for BeatTracker {
    fn default() -> Self {
        Self {
            transition_penalty_weight: 120.0,
        }
    }
}

impl BeatTracker {
    pub fn new(transition_penalty_weight: f32) -> Self {
        Self {
            transition_penalty_weight: transition_penalty_weight.clamp(20.0, 500.0),
        }
    }

    /// Track beat positions across the combined rhythmic novelty envelope.
    ///
    /// Uses dynamic programming with quadratic log-interval penalties to jointly maximize
    /// onset novelty alignment and tempo periodicity constancy.
    pub fn track(
        &self,
        envelope: &[f32],
        target_period_frames: f32,
        hop_duration_secs: f32,
        tempo_confidence: f32,
    ) -> (Vec<BeatEvent>, f32) {
        let n = envelope.len();
        let tau = target_period_frames.max(2.0);

        if n < (tau * 1.5) as usize || hop_duration_secs <= 0.0 {
            return (Vec::new(), 1.0);
        }

        let max_env = envelope.iter().copied().fold(0.0f32, f32::max).max(1e-6);

        // Normalized envelope for DP
        let norm_env: Vec<f32> = envelope.iter().map(|&x| (x / max_env).max(0.0)).collect();

        let mut dp = norm_env.clone();
        let mut parent = vec![0usize; n];

        let min_delta = (0.50 * tau).round().max(1.0) as usize;
        let max_delta = (2.00 * tau).round() as usize;
        let alpha = self.transition_penalty_weight;

        // DP Forward pass
        #[allow(clippy::needless_range_loop)]
        for t in min_delta..n {
            let mut best_score = -f32::INFINITY;
            let mut best_prev = 0usize;

            let search_start = t.saturating_sub(max_delta);
            let search_end = t.saturating_sub(min_delta);

            for prev in search_start..=search_end {
                let delta = t - prev;
                let ratio = delta as f32 / tau;
                let penalty = alpha * (ratio.ln()).powi(2);
                let score = dp[prev] - penalty;

                if score > best_score {
                    best_score = score;
                    best_prev = prev;
                }
            }

            if best_score > -f32::INFINITY {
                dp[t] = norm_env[t] + best_score;
                parent[t] = best_prev;
            }
        }

        // DP Backward trace: find best terminal frame in the final window [n - 1.5*tau, n)
        let search_window_start = n.saturating_sub((1.5 * tau).round() as usize);
        let mut best_terminal = n - 1;
        let mut best_term_score = -f32::INFINITY;

        for (t, &score) in dp.iter().enumerate().skip(search_window_start) {
            if score > best_term_score {
                best_term_score = score;
                best_terminal = t;
            }
        }

        let mut beat_frames = Vec::new();
        let mut cur = best_terminal;
        while cur > 0 {
            beat_frames.push(cur);
            cur = parent[cur];
        }
        beat_frames.reverse();

        if beat_frames.is_empty() {
            return (Vec::new(), 1.0);
        }

        // Missing beat interpolation and event construction
        let mut events = Vec::new();
        let mut global_beat_idx = 0u32;
        let nominal_bpm = 60.0 / (tau * hop_duration_secs);

        for i in 0..beat_frames.len() {
            let frame = beat_frames[i];
            // Sub-hop parabolic refinement when the beat sits on a local onset peak
            let refined_frame = if frame > 0 && frame + 1 < norm_env.len() {
                let y_l = norm_env[frame - 1];
                let y_c = norm_env[frame];
                let y_r = norm_env[frame + 1];
                if y_c >= y_l && y_c >= y_r {
                    let denom = y_l - 2.0 * y_c + y_r;
                    if denom.abs() > 1e-6 {
                        let delta = (0.5 * (y_l - y_r) / denom).clamp(-0.5, 0.5);
                        frame as f32 + delta
                    } else {
                        frame as f32
                    }
                } else {
                    frame as f32
                }
            } else {
                frame as f32
            };
            let time_secs = (refined_frame * hop_duration_secs).max(0.0);

            // Check if there was a multi-beat gap prior to this frame
            if i > 0 {
                let prev_frame = beat_frames[i - 1];
                let gap_frames = frame - prev_frame;
                let gap_ratio = gap_frames as f32 / tau;

                if gap_ratio > 1.75 {
                    // Interpolate missing beat(s)
                    let num_missing = (gap_ratio.round() as usize).saturating_sub(1);
                    for m in 1..=num_missing {
                        let interp_frame = prev_frame + (gap_frames * m) / (num_missing + 1);
                        let interp_time = interp_frame as f32 * hop_duration_secs;
                        let interp_strength = envelope.get(interp_frame).copied().unwrap_or(0.1);

                        events.push(BeatEvent {
                            time_secs: interp_time,
                            beat_index: global_beat_idx,
                            bar_index: 0,
                            beat_in_bar: 1,
                            confidence: (tempo_confidence * 0.40).clamp(0.1, 0.65),
                            is_downbeat: false,
                            is_inferred: true,
                            local_bpm: nominal_bpm,
                            strength: interp_strength,
                        });
                        global_beat_idx += 1;
                    }
                }
            }

            let strength = envelope.get(frame).copied().unwrap_or(0.0);
            let local_bpm = if i > 0 {
                let prev_time = beat_frames[i - 1] as f32 * hop_duration_secs;
                let dt = (time_secs - prev_time).max(1e-3);
                60.0 / dt
            } else {
                nominal_bpm
            };

            // If onset evidence at this DP beat location is weak (e.g., beatless intro or silence), tag as inferred
            let rel_strength = (strength / max_env).clamp(0.0, 1.0);
            let is_inferred = rel_strength < 0.18;
            let conf_factor = if is_inferred {
                (0.20 + rel_strength).min(0.45)
            } else {
                0.60 + 0.40 * rel_strength
            };
            let conf = (tempo_confidence * conf_factor).clamp(0.08, 0.98);

            events.push(BeatEvent {
                time_secs,
                beat_index: global_beat_idx,
                bar_index: 0,
                beat_in_bar: 1,
                confidence: conf,
                is_downbeat: false,
                is_inferred,
                local_bpm: local_bpm.clamp(30.0, 300.0),
                strength,
            });
            global_beat_idx += 1;
        }

        // Swing ratio estimation: inspect 8th-note subdivision energy distribution
        let swing_ratio = Self::estimate_swing(envelope, &beat_frames, hop_duration_secs);

        (events, swing_ratio)
    }

    /// Estimate swing ratio (1.0 = straight even 8ths, 1.5–2.0 = swung 8ths / triplet feel).
    fn estimate_swing(envelope: &[f32], beat_frames: &[usize], _hop_duration_secs: f32) -> f32 {
        if beat_frames.len() < 8 {
            return 1.0;
        }

        let mut straight_energy = 0.0f32;
        let mut swing_energy = 0.0f32;
        let mut pairs = 0usize;

        for i in 0..beat_frames.len() - 1 {
            let b0 = beat_frames[i];
            let b1 = beat_frames[i + 1];
            let span = b1.saturating_sub(b0);
            if span < 6 {
                continue;
            }

            // Straight midpoint: 50%
            let straight_mid = b0 + span / 2;
            // Swing subdivision: 66% (triplet offbeat)
            let swing_sub = b0 + (span * 2) / 3;

            straight_energy += envelope.get(straight_mid).copied().unwrap_or(0.0);
            swing_energy += envelope.get(swing_sub).copied().unwrap_or(0.0);
            pairs += 1;
        }

        if pairs > 0 && swing_energy > straight_energy * 1.35 {
            // Distinct swing prominence
            let ratio = 1.0 + ((swing_energy - straight_energy) / swing_energy.max(1e-6)) * 0.7;
            ratio.clamp(1.0, 2.0)
        } else {
            1.0 // Straight rhythm
        }
    }
}
