//! Tempo map tracking, local tempo variations, and segment demarcation.

/// Discrete constant-tempo segment within a track.
#[derive(Clone, Debug, PartialEq)]
pub struct TempoSegment {
    /// Start time in seconds.
    pub start_time_secs: f32,
    /// End time in seconds.
    pub end_time_secs: f32,
    /// Estimated BPM within this segment.
    pub bpm: f32,
    /// Confidence in this segment's tempo estimation [0.0, 1.0].
    pub confidence: f32,
}

/// Tempo map representing global tempo, constancy, and time-varying segments.
#[derive(Clone, Debug, PartialEq)]
pub struct TempoMap {
    /// Overall primary BPM across the entire piece.
    pub global_bpm: f32,
    /// Whether tempo is steady (variation < 2.0% across the track).
    pub is_constant: bool,
    /// Time-varying tempo segments.
    pub segments: Vec<TempoSegment>,
    /// Minimum local BPM observed.
    pub min_bpm: f32,
    /// Maximum local BPM observed.
    pub max_bpm: f32,
}

impl Default for TempoMap {
    fn default() -> Self {
        Self {
            global_bpm: 120.0,
            is_constant: true,
            segments: Vec::new(),
            min_bpm: 120.0,
            max_bpm: 120.0,
        }
    }
}

impl TempoMap {
    /// Construct a constant tempo map for steady rhythm.
    pub fn constant(bpm: f32, duration_secs: f32, confidence: f32) -> Self {
        let bpm = bpm.clamp(40.0, 260.0);
        let segment = TempoSegment {
            start_time_secs: 0.0,
            end_time_secs: duration_secs.max(0.0),
            bpm,
            confidence,
        };
        Self {
            global_bpm: bpm,
            is_constant: true,
            segments: vec![segment],
            min_bpm: bpm,
            max_bpm: bpm,
        }
    }

    /// Build a tempo map from a sequence of beat intervals.
    pub fn from_beat_times(beat_times: &[f32], global_bpm: f32, confidence: f32) -> Self {
        if beat_times.len() < 2 {
            let dur = beat_times.last().copied().unwrap_or(0.0);
            return Self::constant(global_bpm, dur, confidence);
        }

        let mut local_bpms = Vec::with_capacity(beat_times.len() - 1);
        for i in 1..beat_times.len() {
            let dt = beat_times[i] - beat_times[i - 1];
            if dt > 0.15 && dt < 2.0 {
                let bpm = 60.0 / dt;
                local_bpms.push((beat_times[i - 1], beat_times[i], bpm));
            }
        }

        if local_bpms.is_empty() {
            let dur = beat_times.last().copied().unwrap_or(0.0);
            return Self::constant(global_bpm, dur, confidence);
        }

        let mut min_bpm = f32::MAX;
        let mut max_bpm = f32::MIN;
        for &(_, _, bpm) in &local_bpms {
            min_bpm = min_bpm.min(bpm);
            max_bpm = max_bpm.max(bpm);
        }

        let variation = (max_bpm - min_bpm) / global_bpm.max(1.0);
        let is_constant = variation < 0.04; // Less than 4% total variation

        // Segment clustering: merge consecutive beats that stay within 2.5% of running segment mean
        let mut segments = Vec::new();
        let mut seg_start = local_bpms[0].0;
        let mut seg_end = local_bpms[0].1;
        let mut seg_bpm_sum = local_bpms[0].2;
        let mut seg_count = 1usize;

        for &(t_start, t_end, bpm) in local_bpms.iter().skip(1) {
            let current_seg_bpm = seg_bpm_sum / seg_count as f32;
            if (bpm - current_seg_bpm).abs() / current_seg_bpm < 0.035 {
                // Continue current segment
                seg_end = t_end;
                seg_bpm_sum += bpm;
                seg_count += 1;
            } else {
                // Finalize segment
                segments.push(TempoSegment {
                    start_time_secs: seg_start,
                    end_time_secs: seg_end,
                    bpm: current_seg_bpm,
                    confidence,
                });
                seg_start = t_start;
                seg_end = t_end;
                seg_bpm_sum = bpm;
                seg_count = 1;
            }
        }

        if seg_count > 0 {
            segments.push(TempoSegment {
                start_time_secs: seg_start,
                end_time_secs: seg_end,
                bpm: seg_bpm_sum / seg_count as f32,
                confidence,
            });
        }

        Self {
            global_bpm,
            is_constant,
            segments,
            min_bpm,
            max_bpm,
        }
    }

    /// Query the estimated tempo at any time point in seconds (O(log S) binary search).
    pub fn bpm_at(&self, time_secs: f32) -> f32 {
        if self.segments.is_empty() {
            return self.global_bpm;
        }

        match self.segments.binary_search_by(|seg| {
            if time_secs < seg.start_time_secs {
                std::cmp::Ordering::Greater
            } else if time_secs > seg.end_time_secs {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        }) {
            Ok(idx) => self.segments[idx].bpm,
            Err(idx) => {
                if idx == 0 {
                    self.segments[0].bpm
                } else if idx >= self.segments.len() {
                    self.segments[self.segments.len() - 1].bpm
                } else {
                    self.segments[idx - 1].bpm
                }
            }
        }
    }
}
