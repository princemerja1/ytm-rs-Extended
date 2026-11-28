//! Compact multi-resolution structural fingerprints and coverage tracking (Phase 6.3).
//!
//! Layer A: Bounded compact structural fingerprints (~84 bytes/block, < 4 KiB/min) enabling
//! full-track repetition detection and unique-content protection across arbitrary track lengths
//! without retaining full-track PCM or full-resolution spectrograms.

use crate::automix::analysis::chroma::ChromaExtractor;
use crate::automix::analysis::energy::EnergyTracker;
use crate::automix::analysis::preprocess::AudioPreprocessor;
use crate::automix::analysis::rhythm::RhythmAnalysis;
use crate::automix::analysis::stft::{StftConfig, StftProcessor, WindowKind};
use crate::automix::analysis::timeline::FeatureTimeline;
use crate::automix::analysis::vocals::{FormantAnalyzer, VocalAnalysis};

/// Maximum number of compact structural fingerprints retained per track (~10+ minutes at 2-bar/2.5s blocks).
pub const MAX_STRUCTURAL_FINGERPRINTS: usize = 320;

/// Resolution tier of an analyzed coverage interval.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum AnalysisResolution {
    /// Coarse compact structural fingerprint scan across broad track spans.
    #[default]
    CompactFingerprint,
    /// Full Level 1/2 high-resolution transition window analysis.
    DetailedWindow,
}

/// Explicit source-time coverage interval with resolution metadata.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CoverageInterval {
    pub start_secs: f32,
    pub end_secs: f32,
    pub resolution: AnalysisResolution,
}

impl CoverageInterval {
    #[inline]
    pub fn duration_secs(&self) -> f32 {
        (self.end_secs - self.start_secs).max(0.0)
    }
}

/// Compact multi-descriptor structural block (~104 bytes) representing one bar or ~2.0 s window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StructuralFingerprint {
    /// Absolute source start timestamp in seconds.
    pub start_secs: f32,
    /// Absolute source end timestamp in seconds.
    pub end_secs: f32,
    /// Normalized 12-bin harmonic pitch-class profile.
    pub chroma: [f32; 12],
    /// Dominant bass pitch class (0..11) if tonal low-end is present, else `None`.
    pub bass_pc: Option<u8>,
    /// Normalized low-end bass ratio [0.0, 1.0].
    pub bass_ratio: f32,
    /// Mean RMS energy in [0.0, 1.0].
    pub rms: f32,
    /// Mean loudness in dBFS.
    pub loudness_db: f32,
    /// Mean spectral flux / onset activity density.
    pub onset_density: f32,
    /// Normalized spectral centroid in [0.0, 1.0] (relative to 6000 Hz).
    pub spectral_centroid_norm: f32,
    /// Mean spectral flatness in [0.0, 1.0].
    pub spectral_flatness: f32,
    /// Mean vocal activity probability [0.0, 1.0].
    pub vocal_prob: f32,
    /// Dominant melodic pitch in Hz (0.0 if unavailable/unvoiced).
    pub melodic_pitch_hz: f32,
    /// Whether boundaries align to detected beat/downbeat grid.
    pub is_downbeat_aligned: bool,
    /// Feature validity confidence in [0.0, 1.0].
    pub confidence: f32,
}

impl Default for StructuralFingerprint {
    fn default() -> Self {
        Self {
            start_secs: 0.0,
            end_secs: 0.0,
            chroma: [0.0; 12],
            bass_pc: None,
            bass_ratio: 0.0,
            rms: 0.0,
            loudness_db: -96.0,
            onset_density: 0.0,
            spectral_centroid_norm: 0.0,
            spectral_flatness: 1.0,
            vocal_prob: 0.0,
            melodic_pitch_hz: 0.0,
            is_downbeat_aligned: false,
            confidence: 0.0,
        }
    }
}

impl StructuralFingerprint {
    #[inline]
    pub fn duration_secs(&self) -> f32 {
        (self.end_secs - self.start_secs).max(0.0)
    }

    /// True if this block represents digital silence or near-silent dead air (< -58 dBFS).
    #[inline]
    pub fn is_silent(&self) -> bool {
        self.rms < 1.2e-3 || self.loudness_db < -58.0
    }
}

/// Bounded, mergeable compact structural context for a track across one or more analyzed intervals.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CompactStructuralContext {
    /// Ordered, non-overlapping compact fingerprints sorted by `start_secs` (bounded to `MAX_STRUCTURAL_FINGERPRINTS`).
    pub fingerprints: Vec<StructuralFingerprint>,
    /// Explicit source-time intervals covered (never pretends partial coverage is complete!).
    pub coverage_intervals: Vec<CoverageInterval>,
    /// Full source track duration in seconds, if known.
    pub source_duration_secs: Option<f32>,
    /// Fraction [0.0, 1.0] of `source_duration_secs` covered by structural fingerprints.
    pub coverage_ratio: f32,
    /// True only when structural fingerprints cover >= 90% of known track duration.
    pub is_complete_coverage: bool,
    /// Overall fingerprint validity confidence [0.0, 1.0].
    pub confidence: f32,
}

/// Streaming per-block accumulator for `CompactStructuralContext::extract_from_pcm`.
/// Holds only scalar sums and fixed-size arrays — zero heap allocations per frame.
struct CompactBlockAccumulator {
    start_frame_idx: usize,
    frame_count: usize,
    chroma_sum: [f32; 12],
    bass_pc_votes: [f32; 12],
    bass_ratio_sum: f32,
    rms_sum: f32,
    loud_sum: f32,
    flux_sum: f32,
    cent_sum: f32,
    flat_sum: f32,
    vocal_sum: f32,
    mel_hz_weighted_sum: f32,
    mel_weight_sum: f32,
}

impl CompactBlockAccumulator {
    fn new(start_frame_idx: usize) -> Self {
        Self {
            start_frame_idx,
            frame_count: 0,
            chroma_sum: [0.0; 12],
            bass_pc_votes: [0.0; 12],
            bass_ratio_sum: 0.0,
            rms_sum: 0.0,
            loud_sum: 0.0,
            flux_sum: 0.0,
            cent_sum: 0.0,
            flat_sum: 0.0,
            vocal_sum: 0.0,
            mel_hz_weighted_sum: 0.0,
            mel_weight_sum: 0.0,
        }
    }

    fn reset(&mut self, next_start_frame_idx: usize) {
        self.start_frame_idx = next_start_frame_idx;
        self.frame_count = 0;
        self.chroma_sum = [0.0; 12];
        self.bass_pc_votes = [0.0; 12];
        self.bass_ratio_sum = 0.0;
        self.rms_sum = 0.0;
        self.loud_sum = 0.0;
        self.flux_sum = 0.0;
        self.cent_sum = 0.0;
        self.flat_sum = 0.0;
        self.vocal_sum = 0.0;
        self.mel_hz_weighted_sum = 0.0;
        self.mel_weight_sum = 0.0;
    }

    #[allow(clippy::too_many_arguments)]
    fn push_frame(
        &mut self,
        mags: &[f32],
        bin_res: f32,
        min_bass_bin: usize,
        max_bass_bin: usize,
        min_mel_bin: usize,
        max_mel_bin: usize,
        chroma: &[f32; 12],
        rms: f32,
        loudness_db: f32,
        bass_ratio: f32,
        spectral_flux: f32,
        spectral_centroid: f32,
        spectral_flatness: f32,
        formant_ratio: f32,
        singers_ratio: f32,
    ) {
        self.frame_count += 1;
        for (dst, &val) in self.chroma_sum.iter_mut().zip(chroma.iter()) {
            *dst += val;
        }
        self.rms_sum += rms;
        self.loud_sum += loudness_db;
        self.bass_ratio_sum += bass_ratio;
        self.flux_sum += spectral_flux;
        self.cent_sum += spectral_centroid;
        self.flat_sum += spectral_flatness;

        // Heuristic mid-band vocal proxy combining formant concentration and singer's formant ratio
        let vocal_proxy = if rms < 5e-3 {
            0.0
        } else {
            (formant_ratio * 0.72 + singers_ratio * 0.28).clamp(0.0, 0.85)
        };
        self.vocal_sum += vocal_proxy;

        // Dominant low-end bass pitch class via parabolic-refined spectral peak in 40..250 Hz
        if rms >= 1e-3 && bass_ratio > 0.04 && max_bass_bin > min_bass_bin && max_bass_bin + 1 < mags.len() {
            let mut bass_mag_sum = 0.0f32;
            let mut best_k = 0usize;
            let mut best_mag = 0.0f32;
            for k in min_bass_bin..=max_bass_bin {
                let m = mags[k];
                bass_mag_sum += m;
                if m >= mags[k - 1] && m >= mags[k + 1] && m > best_mag {
                    best_mag = m;
                    best_k = k;
                }
            }
            let mean_bass_mag = bass_mag_sum / (max_bass_bin - min_bass_bin + 1) as f32;
            if best_k > 0 && best_mag > mean_bass_mag * 1.5 && best_mag > 1e-5 {
                let y_l = (mags[best_k - 1] + 1e-9).ln();
                let y_c = (best_mag + 1e-9).ln();
                let y_r = (mags[best_k + 1] + 1e-9).ln();
                let denom = y_l - 2.0 * y_c + y_r;
                let delta = if denom.abs() > 1e-6 {
                    (0.5 * (y_l - y_r) / denom).clamp(-0.5, 0.5)
                } else {
                    0.0
                };
                let freq = (best_k as f32 + delta) * bin_res;
                if freq >= 35.0 {
                    let midi = 69.0 + 12.0 * (freq / 440.0).log2();
                    let pc = (((midi.round() as i32) % 12) + 12) % 12;
                    self.bass_pc_votes[pc as usize] += best_mag * bass_ratio;
                }
            }
        }

        // Lightweight tonal melodic peak in 220..2000 Hz
        if rms >= 5e-3
            && spectral_flatness < 0.40
            && max_mel_bin > min_mel_bin
            && max_mel_bin + 1 < mags.len()
        {
            let mut mel_mag_sum = 0.0f32;
            let mut best_k = 0usize;
            let mut best_mag = 0.0f32;
            for k in min_mel_bin..=max_mel_bin {
                let m = mags[k];
                mel_mag_sum += m;
                if m >= mags[k - 1] && m >= mags[k + 1] && m > best_mag {
                    best_mag = m;
                    best_k = k;
                }
            }
            let mean_mel_mag = mel_mag_sum / (max_mel_bin - min_mel_bin + 1) as f32;
            if best_k > 0 && best_mag > mean_mel_mag * 2.5 && best_mag > 1e-5 {
                let y_l = (mags[best_k - 1] + 1e-9).ln();
                let y_c = (best_mag + 1e-9).ln();
                let y_r = (mags[best_k + 1] + 1e-9).ln();
                let denom = y_l - 2.0 * y_c + y_r;
                let delta = if denom.abs() > 1e-6 {
                    (0.5 * (y_l - y_r) / denom).clamp(-0.5, 0.5)
                } else {
                    0.0
                };
                let freq = (best_k as f32 + delta) * bin_res;
                if freq >= 200.0 {
                    let w = (best_mag / (mean_mel_mag + 1e-6)).min(10.0) * rms;
                    self.mel_hz_weighted_sum += freq * w;
                    self.mel_weight_sum += w;
                }
            }
        }
    }

    fn finalize(&self, offset: f32, hop_secs: f32, raw_span_secs: f32) -> StructuralFingerprint {
        let n = self.frame_count.max(1) as f32;
        let start_secs = offset + self.start_frame_idx as f32 * hop_secs;
        let end_secs = (offset + (self.start_frame_idx + self.frame_count) as f32 * hop_secs)
            .min(offset + raw_span_secs)
            .max(start_secs);

        let mut chroma = self.chroma_sum;
        let mut c_norm = 0.0f32;
        for c in &mut chroma {
            *c /= n;
            c_norm += *c * *c;
        }
        let c_norm = c_norm.sqrt();
        if c_norm > 1e-6 {
            for c in &mut chroma {
                *c /= c_norm;
            }
        }

        let total_bass_votes: f32 = self.bass_pc_votes.iter().sum();
        let bass_pc = self
            .bass_pc_votes
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
            .filter(|&(_, &w)| w > 1e-4 && w > total_bass_votes * 0.22)
            .map(|(idx, _)| idx as u8);

        let rms = self.rms_sum / n;
        let melodic_pitch_hz = if self.mel_weight_sum > 0.0 {
            self.mel_hz_weighted_sum / self.mel_weight_sum
        } else {
            0.0
        };
        // Confidence intentionally sits below DetailedWindow (0.65/0.85 active, 0.30 silent)
        // so high-res detailed windows always supersede compact blocks during `merge_from`.
        let confidence = if rms < 1e-4 { 0.25 } else { 0.55 };

        StructuralFingerprint {
            start_secs,
            end_secs,
            chroma,
            bass_pc,
            bass_ratio: (self.bass_ratio_sum / n).clamp(0.0, 1.0),
            rms,
            loudness_db: (self.loud_sum / n).clamp(-96.0, 0.0),
            onset_density: (self.flux_sum / n).max(0.0),
            spectral_centroid_norm: ((self.cent_sum / n) / 6000.0).clamp(0.0, 1.0),
            spectral_flatness: (self.flat_sum / n).clamp(0.0, 1.0),
            vocal_prob: (self.vocal_sum / n).clamp(0.0, 1.0),
            melodic_pitch_hz,
            is_downbeat_aligned: false,
            confidence,
        }
    }
}

impl CompactStructuralContext {
    /// Fast, bounded Layer-A compact structural scanner over raw interleaved PCM.
    ///
    /// Streams audio in small chunks through `AudioPreprocessor` (16 kHz mono),
    /// `StftProcessor` (n_fft=1024, hop=1024), `EnergyTracker`, `ChromaExtractor`, and
    /// `FormantAnalyzer`, emitting compact `StructuralFingerprint` blocks across wide spans
    /// (up to 6–10+ minutes) in milliseconds without retaining raw PCM or full STFT frames.
    pub fn extract_from_pcm(
        audio_samples: &[f32],
        channels: u16,
        sample_rate: u32,
        source_offset_secs: f32,
        source_duration_secs: Option<f32>,
        block_secs: f32,
    ) -> Self {
        const SCAN_SAMPLE_RATE: u32 = 16_000;
        const SCAN_N_FFT: usize = 1024;
        const SCAN_HOP_SIZE: usize = 1024;
        const INPUT_CHUNK_FRAMES: usize = 4096;

        if audio_samples.is_empty() || channels == 0 || sample_rate == 0 {
            return Self::default();
        }
        let ch = channels as usize;
        let total_input_frames = audio_samples.len() / ch;
        if total_input_frames == 0 {
            return Self::default();
        }

        let offset = source_offset_secs.max(0.0);
        let raw_span_secs = total_input_frames as f32 / sample_rate as f32;
        if raw_span_secs <= 1e-4 {
            return Self::default();
        }

        let stft_config = StftConfig {
            sample_rate: SCAN_SAMPLE_RATE,
            n_fft: SCAN_N_FFT,
            hop_size: SCAN_HOP_SIZE,
            window: WindowKind::Hann,
        };
        let hop_secs = stft_config.hop_duration_secs();
        let requested_block_secs = block_secs.clamp(0.5, 16.0);
        let est_total_frames = ((raw_span_secs / hop_secs).ceil() as usize).max(1);
        let requested_frames_per_block = ((requested_block_secs / hop_secs).round() as usize).max(1);
        // Dynamically widen blocks on very long spans so full coverage fits within MAX_STRUCTURAL_FINGERPRINTS
        let min_frames_for_budget = (est_total_frames + (MAX_STRUCTURAL_FINGERPRINTS - 2))
            / (MAX_STRUCTURAL_FINGERPRINTS - 1);
        let frames_per_block = requested_frames_per_block.max(min_frames_for_budget);

        let mut preprocessor = AudioPreprocessor::new(channels, sample_rate, SCAN_SAMPLE_RATE);
        let mut stft = StftProcessor::new(stft_config);
        let energy_tracker = EnergyTracker::new(&stft_config);
        let chroma_extractor = ChromaExtractor::new(&stft_config);
        let formant_analyzer = FormantAnalyzer::new(SCAN_SAMPLE_RATE, SCAN_N_FFT);

        let bin_res = stft_config.bin_resolution();
        let bins = stft_config.spectrum_bins();
        let min_bass_bin = ((40.0 / bin_res).ceil() as usize).max(1);
        let max_bass_bin = ((250.0 / bin_res).floor() as usize).min(bins.saturating_sub(2));
        let min_mel_bin = ((220.0 / bin_res).ceil() as usize).max(1);
        let max_mel_bin = ((2_000.0 / bin_res).floor() as usize).min(bins.saturating_sub(2));

        let mut mono_buf: Vec<f32> = Vec::with_capacity(SCAN_N_FFT * 4);
        let expected_blocks = est_total_frames.div_ceil(frames_per_block).min(MAX_STRUCTURAL_FINGERPRINTS);
        let mut fingerprints: Vec<StructuralFingerprint> = Vec::with_capacity(expected_blocks);
        let mut acc = CompactBlockAccumulator::new(0);

        let chunk_samples = INPUT_CHUNK_FRAMES * ch;
        let usable_len = total_input_frames * ch;
        let mut cursor = 0usize;
        let mut frame_idx = 0usize;

        while cursor < usable_len {
            let end = (cursor + chunk_samples).min(usable_len);
            preprocessor.process_interleaved(&audio_samples[cursor..end], &mut mono_buf);
            cursor = end;

            let mut consumed = 0usize;
            while consumed + SCAN_N_FFT <= mono_buf.len() {
                let window = &mono_buf[consumed..consumed + SCAN_N_FFT];
                let spec = stft.process_frame(window);
                let mags = stft.magnitude_spectrum();
                let energy = energy_tracker.process_frame(window, mags);
                let chroma = chroma_extractor.extract_frame(mags);
                let (formant_ratio, singers_ratio, _tilt) = formant_analyzer.evaluate(mags);

                acc.push_frame(
                    mags,
                    bin_res,
                    min_bass_bin,
                    max_bass_bin,
                    min_mel_bin,
                    max_mel_bin,
                    &chroma.values,
                    energy.rms,
                    energy.loudness_db,
                    energy.bass_ratio,
                    spec.spectral_flux,
                    spec.spectral_centroid,
                    spec.spectral_flatness,
                    formant_ratio,
                    singers_ratio,
                );

                consumed += SCAN_HOP_SIZE;
                frame_idx += 1;

                if acc.frame_count >= frames_per_block && fingerprints.len() < MAX_STRUCTURAL_FINGERPRINTS {
                    fingerprints.push(acc.finalize(offset, hop_secs, raw_span_secs));
                    acc.reset(frame_idx);
                }
            }

            if consumed > 0 {
                mono_buf.drain(..consumed);
            }
        }

        // Handle ultra-short clips (< 1024 samples at 16 kHz) cleanly with zero-padded single frame
        if frame_idx == 0 && !mono_buf.is_empty() {
            mono_buf.resize(SCAN_N_FFT, 0.0);
            let window = &mono_buf[..SCAN_N_FFT];
            let spec = stft.process_frame(window);
            let mags = stft.magnitude_spectrum();
            let energy = energy_tracker.process_frame(window, mags);
            let chroma = chroma_extractor.extract_frame(mags);
            let (formant_ratio, singers_ratio, _tilt) = formant_analyzer.evaluate(mags);
            acc.push_frame(
                mags,
                bin_res,
                min_bass_bin,
                max_bass_bin,
                min_mel_bin,
                max_mel_bin,
                &chroma.values,
                energy.rms,
                energy.loudness_db,
                energy.bass_ratio,
                spec.spectral_flux,
                spec.spectral_centroid,
                spec.spectral_flatness,
                formant_ratio,
                singers_ratio,
            );
        }

        // Flush any remaining accumulated frames into a final block
        if acc.frame_count > 0 && fingerprints.len() < MAX_STRUCTURAL_FINGERPRINTS {
            fingerprints.push(acc.finalize(offset, hop_secs, raw_span_secs));
        }

        // Align trailing edge to exact raw span end when within 2.5 hops (avoids tiny sub-hop tail gap)
        let span_end = offset + raw_span_secs;
        if let Some(last) = fingerprints.last_mut()
            && span_end > last.end_secs
            && (span_end - last.end_secs) <= hop_secs * 2.5
        {
            last.end_secs = span_end;
        }

        // Guarantee tight bounded heap allocation (< 40 KiB)
        if fingerprints.capacity() > MAX_STRUCTURAL_FINGERPRINTS {
            fingerprints.shrink_to(MAX_STRUCTURAL_FINGERPRINTS);
        }

        let mut ctx = Self {
            fingerprints,
            coverage_intervals: vec![CoverageInterval {
                start_secs: offset,
                end_secs: span_end,
                resolution: AnalysisResolution::CompactFingerprint,
            }],
            source_duration_secs,
            coverage_ratio: 0.0,
            is_complete_coverage: false,
            confidence: 0.0,
        };
        ctx.recompute_coverage();
        ctx
    }

    /// Extract compact bar/2s-synchronous fingerprints from a `FeatureTimeline`.
    pub fn extract_from_timeline(
        timeline: &FeatureTimeline,
        rhythm: Option<&RhythmAnalysis>,
        vocals: Option<&VocalAnalysis>,
        resolution: AnalysisResolution,
    ) -> Self {
        let frames = timeline.frames();
        if frames.is_empty() {
            return Self::default();
        }
        let a_start = timeline.analyzed_start_secs();
        let a_end = timeline.analyzed_end_secs();
        if a_end <= a_start {
            return Self::default();
        }

        let mut spans: Vec<(f32, f32, bool)> = Vec::new();
        if let Some(r) = rhythm
            && r.confidence.is_rhythmic
            && r.downbeats.len() >= 2
        {
            for w in r.downbeats.windows(2) {
                let s = w[0].time_secs.max(a_start);
                let e = w[1].time_secs.min(a_end);
                if e - s >= 0.4 {
                    spans.push((s, e, true));
                }
            }
            if let Some(last) = r.downbeats.last()
                && a_end - last.time_secs >= 0.5
            {
                spans.push((last.time_secs.max(a_start), a_end, true));
            }
        }

        // Fallback uniform ~2.0 s grid anchored to `a_start` (never 0.0 on offset timelines!)
        if spans.is_empty() {
            let step = 2.0f32;
            let mut cur = a_start;
            while cur + 0.35 < a_end && spans.len() < MAX_STRUCTURAL_FINGERPRINTS {
                let next = (cur + step).min(a_end);
                spans.push((cur, next, false));
                cur = next;
            }
        }

        let harmony = timeline.harmony();
        let mut fingerprints = Vec::with_capacity(spans.len().min(MAX_STRUCTURAL_FINGERPRINTS));
        for (s, e, aligned) in spans.into_iter().take(MAX_STRUCTURAL_FINGERPRINTS) {
            let slice = timeline.frame_slice(s, e);
            if slice.is_empty() {
                continue;
            }
            let n = slice.len() as f32;
            let mut chroma = [0.0f32; 12];
            let mut rms_sum = 0.0f32;
            let mut loud_sum = 0.0f32;
            let mut bass_sum = 0.0f32;
            let mut flux_sum = 0.0f32;
            let mut cent_sum = 0.0f32;
            let mut flat_sum = 0.0f32;
            for f in slice {
                for (k, &v) in f.chroma.values.iter().enumerate() {
                    chroma[k] += v;
                }
                rms_sum += f.rms;
                loud_sum += f.loudness_db;
                bass_sum += f.bass_ratio;
                flux_sum += f.spectral_flux;
                cent_sum += f.spectral_centroid;
                flat_sum += f.spectral_flatness;
            }
            let mut c_norm = 0.0f32;
            for c in &mut chroma {
                *c /= n;
                c_norm += *c * *c;
            }
            let c_norm = c_norm.sqrt();
            if c_norm > 1e-6 {
                for c in &mut chroma {
                    *c /= c_norm;
                }
            }

            let vocal_prob = if let Some(v) = vocals {
                let mut v_sum = 0.0f32;
                let mut v_cnt = 0usize;
                for vf in &v.frames {
                    if vf.timestamp_secs >= s && vf.timestamp_secs <= e {
                        v_sum += vf.vocal_score;
                        v_cnt += 1;
                    }
                }
                if v_cnt > 0 { (v_sum / v_cnt as f32).clamp(0.0, 1.0) } else { 0.0 }
            } else {
                0.0
            };

            let (bass_pc, melodic_pitch_hz) = if let Some(h) = harmony {
                let mut pc_votes = [0.0f32; 12];
                for bn in &h.bass_notes {
                    if bn.timestamp_secs >= s && bn.timestamp_secs <= e && bn.confidence > 0.25 {
                        pc_votes[(bn.pitch_class as usize) % 12] += bn.confidence;
                    }
                }
                let best_pc = pc_votes
                    .iter()
                    .enumerate()
                    .max_by(|a, b| a.1.partial_cmp(b.1).unwrap_or(std::cmp::Ordering::Equal))
                    .filter(|&(_, &w)| w > 0.25)
                    .map(|(idx, _)| idx as u8);

                let mut mel_sum = 0.0f32;
                let mut mel_w = 0.0f32;
                for m in &h.dominant_melodies {
                    if m.timestamp_secs >= s && m.timestamp_secs <= e && m.confidence > 0.25 && m.pitch_hz > 40.0 {
                        mel_sum += m.pitch_hz * m.confidence;
                        mel_w += m.confidence;
                    }
                }
                (best_pc, if mel_w > 0.0 { mel_sum / mel_w } else { 0.0 })
            } else {
                (None, 0.0)
            };

            let rms = rms_sum / n;
            let conf = if rms < 1e-4 { 0.30 } else if aligned { 0.85 } else { 0.65 };

            fingerprints.push(StructuralFingerprint {
                start_secs: s,
                end_secs: e,
                chroma,
                bass_pc,
                bass_ratio: (bass_sum / n).clamp(0.0, 1.0),
                rms,
                loudness_db: (loud_sum / n).clamp(-96.0, 0.0),
                onset_density: (flux_sum / n).max(0.0),
                spectral_centroid_norm: ((cent_sum / n) / 6000.0).clamp(0.0, 1.0),
                spectral_flatness: (flat_sum / n).clamp(0.0, 1.0),
                vocal_prob,
                melodic_pitch_hz,
                is_downbeat_aligned: aligned,
                confidence: conf,
            });
        }

        let mut ctx = Self {
            fingerprints,
            coverage_intervals: vec![CoverageInterval {
                start_secs: a_start,
                end_secs: a_end,
                resolution,
            }],
            source_duration_secs: timeline.source_duration_secs(),
            coverage_ratio: 0.0,
            is_complete_coverage: false,
            confidence: 0.0,
        };
        ctx.recompute_coverage();
        ctx
    }

    /// Merge another compact structural context (e.g., an earlier intro/mid scan) into `self`,
    /// preserving higher-confidence / detailed fingerprints where intervals overlap and maintaining bounds.
    pub fn merge_from(&mut self, other: &Self) {
        if other.fingerprints.is_empty() && other.coverage_intervals.is_empty() {
            return;
        }
        if self.source_duration_secs.is_none() {
            self.source_duration_secs = other.source_duration_secs;
        }
        // REV-14: Maintain strict non-overlapping invariant across multi-resolution merges:
        // if an incoming fingerprint overlaps multiple existing fingerprints (e.g., a 4s downbeat block
        // overlapping two 2s compact blocks), replace ALL lower-confidence overlapping blocks or skip `fp`.
        for &fp in &other.fingerprints {
            let is_overlapping = |existing: &StructuralFingerprint| {
                let ov = existing.end_secs.min(fp.end_secs) - existing.start_secs.max(fp.start_secs);
                let min_dur = existing.duration_secs().min(fp.duration_secs()).max(0.2);
                ov >= min_dur * 0.5
            };
            let blocked_by_higher_conf = self
                .fingerprints
                .iter()
                .any(|ex| is_overlapping(ex) && ex.confidence >= fp.confidence);
            if !blocked_by_higher_conf {
                self.fingerprints.retain(|ex| !is_overlapping(ex));
                self.fingerprints.push(fp);
            }
        }
        self.fingerprints.sort_by(|a, b| a.start_secs.partial_cmp(&b.start_secs).unwrap_or(std::cmp::Ordering::Equal));
        if self.fingerprints.len() > MAX_STRUCTURAL_FINGERPRINTS {
            // Retain earliest (intro) + evenly decimated body + latest (outro) within strict bound
            let keep_head = 64.min(self.fingerprints.len());
            let keep_tail = 128.min(self.fingerprints.len().saturating_sub(keep_head));
            let mid_len = self.fingerprints.len().saturating_sub(keep_head + keep_tail);
            let mid_budget = MAX_STRUCTURAL_FINGERPRINTS - keep_head - keep_tail;
            let mut compact = Vec::with_capacity(MAX_STRUCTURAL_FINGERPRINTS);
            compact.extend_from_slice(&self.fingerprints[..keep_head]);
            if mid_len > 0 && mid_budget > 0 {
                let step = (mid_len as f32 / mid_budget as f32).max(1.0);
                let mut idx = 0.0f32;
                while (idx as usize) < mid_len && compact.len() < keep_head + mid_budget {
                    compact.push(self.fingerprints[keep_head + idx as usize]);
                    idx += step;
                }
            }
            let tail_start = self.fingerprints.len() - keep_tail;
            compact.extend_from_slice(&self.fingerprints[tail_start..]);
            self.fingerprints = compact;
        }
        if self.fingerprints.capacity() > MAX_STRUCTURAL_FINGERPRINTS {
            self.fingerprints.shrink_to(MAX_STRUCTURAL_FINGERPRINTS);
        }

        self.coverage_intervals.extend_from_slice(&other.coverage_intervals);
        self.recompute_coverage();
    }

    /// Recompute merged coverage ratio, completeness, and overall confidence.
    pub fn recompute_coverage(&mut self) {
        if self.coverage_intervals.is_empty() {
            self.coverage_ratio = 0.0;
            self.is_complete_coverage = false;
            self.confidence = 0.0;
            return;
        }
        self.coverage_intervals.sort_by(|a, b| a.start_secs.partial_cmp(&b.start_secs).unwrap_or(std::cmp::Ordering::Equal));
        let mut merged: Vec<CoverageInterval> = Vec::with_capacity(self.coverage_intervals.len());
        for iv in &self.coverage_intervals {
            if let Some(last) = merged.last_mut()
                && iv.start_secs <= last.end_secs + 0.5
                && iv.resolution == last.resolution
            {
                last.end_secs = last.end_secs.max(iv.end_secs);
                continue;
            }
            merged.push(*iv);
        }
        self.coverage_intervals = merged;

        // Compute total unique union duration across all resolutions
        let mut union_spans: Vec<(f32, f32)> = self.coverage_intervals.iter().map(|i| (i.start_secs, i.end_secs)).collect();
        union_spans.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let mut covered = 0.0f32;
        let mut cur: Option<(f32, f32)> = None;
        for (s, e) in union_spans {
            match cur {
                Some((cs, ce)) if s <= ce + 0.25 => cur = Some((cs, ce.max(e))),
                Some((cs, ce)) => {
                    covered += (ce - cs).max(0.0);
                    cur = Some((s, e));
                }
                None => cur = Some((s, e)),
            }
        }
        if let Some((cs, ce)) = cur {
            covered += (ce - cs).max(0.0);
        }

        let total_dur = self.source_duration_secs.unwrap_or_else(|| {
            self.coverage_intervals.iter().map(|i| i.end_secs).fold(0.0f32, f32::max)
        });
        let raw_ratio = if total_dur > 1e-3 {
            (covered / total_dur).clamp(0.0, 1.0)
        } else {
            0.0
        };
        // REV-14: When total source duration is unknown, never inflate coverage_ratio to 1.0.
        self.coverage_ratio = if self.source_duration_secs.is_some() {
            raw_ratio
        } else {
            raw_ratio.min(0.50)
        };
        self.is_complete_coverage = self.source_duration_secs.is_some() && self.coverage_ratio >= 0.90;
        self.confidence = if self.fingerprints.is_empty() {
            0.0
        } else {
            let mean_c: f32 = self.fingerprints.iter().map(|f| f.confidence).sum::<f32>() / self.fingerprints.len() as f32;
            (mean_c * (0.4 + 0.6 * self.coverage_ratio)).clamp(0.0, 1.0)
        };
    }

    /// Fraction [0.0, 1.0] of `[start_secs, end_secs]` covered by any structural interval.
    pub fn covers_range(&self, start_secs: f32, end_secs: f32) -> f32 {
        let dur = end_secs - start_secs;
        if dur <= 1e-4 || self.coverage_intervals.is_empty() {
            return 0.0;
        }
        let mut covered = 0.0f32;
        let mut last_end = start_secs;
        for iv in &self.coverage_intervals {
            let s = iv.start_secs.max(last_end);
            let e = iv.end_secs.min(end_secs);
            if e > s {
                covered += e - s;
                last_end = e;
            }
        }
        (covered / dur).clamp(0.0, 1.0)
    }

    pub fn memory_footprint_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.fingerprints.capacity() * std::mem::size_of::<StructuralFingerprint>()
            + self.coverage_intervals.capacity() * std::mem::size_of::<CoverageInterval>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    use crate::automix::analysis::chroma::ChromaVector;
    use crate::automix::analysis::rhythm::{DownbeatEvent, Meter, RhythmAnalysis, RhythmConfidence};
    use crate::automix::analysis::structure::boundaries::{
        StructuralBoundaryDetector, StructuralBoundaryKind,
    };
    use crate::automix::analysis::structure::novelty::StructuralNovelty;
    use crate::automix::analysis::structure::segments::{
        SegmentKind, StructuralSegmentClassifier,
    };
    use crate::automix::analysis::structure::similarity::BoundedSelfSimilarity;
    use crate::automix::analysis::timeline::{FeatureFrame, FeatureTimeline};
    use crate::automix::analysis::vocals::{VocalAnalysis, VocalExitCandidate};

    /// Synthesize a 120-second mono PCM track at `sr` Hz with 5 distinct musical sections:
    /// - Intro  [0..16s]:   low-energy C2/C3 bass pad (bass_pc = C = 0)
    /// - Chorus1[16..44s]:  high-energy C-major chord + multi-formant mid-band vocal proxy
    /// - Verse  [44..72s]:  medium-energy A-minor chord + A2 bass (bass_pc = A = 9)
    /// - Chorus2[72..100s]: repeats Chorus 1 (C-major + high energy)
    /// - Outro  [100..120s]: low-energy sparse fade on C3
    fn synthesize_two_minute_track(sr: u32) -> Vec<f32> {
        let total_secs = 120usize;
        let total_samples = total_secs * sr as usize;
        let mut pcm = vec![0.0f32; total_samples];
        let sr_f = sr as f32;

        for (i, sample) in pcm.iter_mut().enumerate() {
            let t = i as f32 / sr_f;
            let val = if t < 16.0 {
                // Intro: quiet low bass C2 (65.41 Hz) + subtle C3 (130.81 Hz)
                0.08 * (TAU * 65.41 * t).sin() + 0.04 * (TAU * 130.81 * t).sin()
            } else if (16.0..44.0).contains(&t) || (72.0..100.0).contains(&t) {
                // Chorus 1 & 2: C2 bass + C4/E4/G4 chord + multi-formant vocal proxy (F1 ~523 Hz, F2 ~1318 Hz, F3 ~2793 Hz)
                let bass = 0.25 * (TAU * 65.41 * t).sin();
                let chord = 0.22 * (TAU * 261.63 * t).sin()
                    + 0.18 * (TAU * 329.63 * t).sin()
                    + 0.18 * (TAU * 392.00 * t).sin();
                let vocal_formants = 0.16 * (TAU * 523.25 * t).sin()
                    + 0.14 * (TAU * 783.99 * t).sin()
                    + 0.12 * (TAU * 1318.51 * t).sin()
                    + 0.10 * (TAU * 2793.83 * t).sin();
                (bass + chord + vocal_formants) * 0.70
            } else if (44.0..72.0).contains(&t) {
                // Verse: A2 bass (110.0 Hz) + A3/C4/E4/D5 (distinct harmonic profile)
                let bass = 0.20 * (TAU * 110.00 * t).sin();
                let chord = 0.16 * (TAU * 220.00 * t).sin()
                    + 0.14 * (TAU * 440.00 * t).sin()
                    + 0.14 * (TAU * 587.33 * t).sin();
                (bass + chord) * 0.65
            } else {
                // Outro: decaying quiet low pad
                let fade = (1.0 - ((t - 100.0) / 20.0)).clamp(0.15, 1.0);
                fade * (0.07 * (TAU * 65.41 * t).sin() + 0.03 * (TAU * 130.81 * t).sin())
            };
            *sample = val.clamp(-0.98, 0.98);
        }

        pcm
    }

    fn avg_chroma_in_range(fps: &[StructuralFingerprint], start: f32, end: f32) -> [f32; 12] {
        let mut sum = [0.0f32; 12];
        let mut count = 0.0f32;
        for fp in fps {
            let mid = 0.5 * (fp.start_secs + fp.end_secs);
            if mid >= start && mid <= end {
                for (d, &v) in sum.iter_mut().zip(fp.chroma.iter()) {
                    *d += v;
                }
                count += 1.0;
            }
        }
        if count > 0.0 {
            let mut norm = 0.0f32;
            for v in &mut sum {
                *v /= count;
                norm += *v * *v;
            }
            let norm = norm.sqrt();
            if norm > 1e-6 {
                for v in &mut sum {
                    *v /= norm;
                }
            }
        }
        sum
    }

    fn avg_metric_in_range<F: Fn(&StructuralFingerprint) -> f32>(
        fps: &[StructuralFingerprint],
        start: f32,
        end: f32,
        f: F,
    ) -> f32 {
        let mut sum = 0.0f32;
        let mut count = 0usize;
        for fp in fps {
            let mid = 0.5 * (fp.start_secs + fp.end_secs);
            if mid >= start && mid <= end {
                sum += f(fp);
                count += 1;
            }
        }
        if count > 0 { sum / count as f32 } else { 0.0 }
    }

    #[test]
    fn test_extract_from_pcm_two_minute_structured_track() {
        let pcm = synthesize_two_minute_track(16_000);
        let ctx = CompactStructuralContext::extract_from_pcm(
            &pcm,
            1,
            16_000,
            0.0,
            Some(120.0),
            2.0,
        );

        assert!(!ctx.fingerprints.is_empty(), "must produce compact fingerprints");
        assert!(
            ctx.fingerprints.len() <= MAX_STRUCTURAL_FINGERPRINTS,
            "fingerprint count {} must stay <= {}",
            ctx.fingerprints.len(),
            MAX_STRUCTURAL_FINGERPRINTS
        );
        assert!(
            ctx.memory_footprint_bytes() < 40 * 1024,
            "memory footprint {} bytes must stay < 40 KiB",
            ctx.memory_footprint_bytes()
        );
        assert!(
            ctx.coverage_ratio >= 0.99,
            "full-track scan coverage_ratio {} must be ~1.0",
            ctx.coverage_ratio
        );
        assert!(ctx.is_complete_coverage, "full-track scan must be complete coverage");
        assert_eq!(ctx.coverage_intervals.len(), 1);
        assert_eq!(ctx.coverage_intervals[0].resolution, AnalysisResolution::CompactFingerprint);
        assert!((ctx.coverage_intervals[0].start_secs - 0.0).abs() < 1e-3);
        assert!((ctx.coverage_intervals[0].end_secs - 120.0).abs() < 0.05);

        // Timestamps strictly ordered and cover full track
        assert!(ctx.fingerprints.first().unwrap().start_secs < 0.05);
        assert!((ctx.fingerprints.last().unwrap().end_secs - 120.0).abs() < 0.15);
        for w in ctx.fingerprints.windows(2) {
            assert!(
                w[0].end_secs <= w[1].start_secs + 1e-3,
                "fingerprints must be ordered and non-overlapping: {} > {}",
                w[0].end_secs,
                w[1].start_secs
            );
        }

        // Distinct section energy profiles
        let intro_rms = avg_metric_in_range(&ctx.fingerprints, 2.0, 14.0, |f| f.rms);
        let chorus1_rms = avg_metric_in_range(&ctx.fingerprints, 18.0, 42.0, |f| f.rms);
        let verse_rms = avg_metric_in_range(&ctx.fingerprints, 46.0, 70.0, |f| f.rms);
        let chorus2_rms = avg_metric_in_range(&ctx.fingerprints, 74.0, 98.0, |f| f.rms);
        let outro_rms = avg_metric_in_range(&ctx.fingerprints, 102.0, 118.0, |f| f.rms);

        assert!(chorus1_rms > intro_rms * 2.5, "chorus1 ({chorus1_rms}) must be louder than intro ({intro_rms})");
        assert!(chorus2_rms > outro_rms * 2.5, "chorus2 ({chorus2_rms}) must be louder than outro ({outro_rms})");
        assert!(verse_rms > intro_rms * 1.5, "verse ({verse_rms}) must be louder than intro ({intro_rms})");

        // Distinct chroma profiles: Chorus 1 ~= Chorus 2, Chorus 1 != Verse
        let c1_chroma = avg_chroma_in_range(&ctx.fingerprints, 18.0, 42.0);
        let c2_chroma = avg_chroma_in_range(&ctx.fingerprints, 74.0, 98.0);
        let verse_chroma = avg_chroma_in_range(&ctx.fingerprints, 46.0, 70.0);

        let sim_c1_c2 = BoundedSelfSimilarity::cosine_similarity(&c1_chroma, &c2_chroma);
        let sim_c1_verse = BoundedSelfSimilarity::cosine_similarity(&c1_chroma, &verse_chroma);
        assert!(sim_c1_c2 > 0.95, "chorus 1 & 2 chroma similarity ({sim_c1_c2}) must be > 0.95");
        assert!(
            sim_c1_verse < 0.70,
            "chorus 1 vs verse chroma similarity ({sim_c1_verse}) must be distinctly lower"
        );

        // Dominant bass_pc distinguishes C (0) in intro/chorus vs A (9) in verse
        let intro_c_votes = ctx
            .fingerprints
            .iter()
            .filter(|f| f.start_secs >= 2.0 && f.end_secs <= 14.0 && f.bass_pc == Some(0))
            .count();
        let verse_a_votes = ctx
            .fingerprints
            .iter()
            .filter(|f| f.start_secs >= 46.0 && f.end_secs <= 70.0 && f.bass_pc == Some(9))
            .count();
        assert!(intro_c_votes >= 3, "intro must detect dominant C bass pitch class");
        assert!(verse_a_votes >= 6, "verse must detect dominant A bass pitch class");

        // Bass ratio higher in bass-only intro than broadband chorus; mid-band vocal proxy higher in chorus than bass-only intro
        let intro_bass = avg_metric_in_range(&ctx.fingerprints, 2.0, 14.0, |f| f.bass_ratio);
        let chorus_bass = avg_metric_in_range(&ctx.fingerprints, 18.0, 42.0, |f| f.bass_ratio);
        assert!(
            intro_bass > chorus_bass + 0.25,
            "bass-only intro bass_ratio ({intro_bass}) should exceed broadband chorus ({chorus_bass})"
        );

        let intro_vocal = avg_metric_in_range(&ctx.fingerprints, 2.0, 14.0, |f| f.vocal_prob);
        let chorus_vocal = avg_metric_in_range(&ctx.fingerprints, 18.0, 42.0, |f| f.vocal_prob);
        assert!(
            chorus_vocal > intro_vocal + 0.10,
            "multi-formant chorus vocal proxy ({chorus_vocal}) should exceed bass-only intro ({intro_vocal})"
        );
    }

    #[test]
    fn test_extract_from_pcm_bounded_memory_and_stereo_resampling() {
        // 1. Stereo 44.1 kHz partial offset window [30..36s] of a 240s track
        let sr = 44_100u32;
        let frames = (6 * sr) as usize;
        let mut stereo = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let t = i as f32 / sr as f32;
            let l = 0.35 * (TAU * 110.0 * t).sin() + 0.20 * (TAU * 440.0 * t).sin();
            let r = 0.35 * (TAU * 110.0 * t).sin() + 0.20 * (TAU * 329.63 * t).sin();
            stereo.push(l);
            stereo.push(r);
        }
        let partial = CompactStructuralContext::extract_from_pcm(
            &stereo,
            2,
            sr,
            30.0,
            Some(240.0),
            2.0,
        );
        assert_eq!(partial.coverage_intervals.len(), 1);
        assert!((partial.coverage_intervals[0].start_secs - 30.0).abs() < 1e-3);
        assert!((partial.coverage_intervals[0].end_secs - 36.0).abs() < 0.05);
        assert!(!partial.is_complete_coverage, "6s out of 240s must not claim complete coverage");
        assert!((partial.coverage_ratio - (6.0 / 240.0)).abs() < 0.01);
        assert!(partial.fingerprints.iter().all(|f| f.start_secs >= 29.99 && f.end_secs <= 36.05));

        // 2. Very long 12-minute span at 16 kHz still stays strictly <= MAX_STRUCTURAL_FINGERPRINTS & < 40 KiB
        let long_samples = vec![0.15f32; 12 * 60 * 16_000];
        let long_ctx = CompactStructuralContext::extract_from_pcm(
            &long_samples,
            1,
            16_000,
            0.0,
            Some(720.0),
            2.0,
        );
        assert!(
            long_ctx.fingerprints.len() <= MAX_STRUCTURAL_FINGERPRINTS,
            "12-minute scan must remain <= MAX_STRUCTURAL_FINGERPRINTS, got {}",
            long_ctx.fingerprints.len()
        );
        assert!(
            long_ctx.memory_footprint_bytes() < 40 * 1024,
            "12-minute scan footprint {} bytes must stay < 40 KiB",
            long_ctx.memory_footprint_bytes()
        );
        assert!(long_ctx.is_complete_coverage);
        assert!((long_ctx.fingerprints.last().unwrap().end_secs - 720.0).abs() < 0.5);
    }

    #[test]
    fn test_merge_from_compact_full_track_with_detailed_outro() {
        // 1. Compact full-track scan [0..120s]
        let pcm = synthesize_two_minute_track(16_000);
        let compact_full = CompactStructuralContext::extract_from_pcm(
            &pcm,
            1,
            16_000,
            0.0,
            Some(120.0),
            2.0,
        );
        let initial_block_count = compact_full.fingerprints.len();

        // 2. High-res detailed outro timeline [90..120s] with downbeats every 2.0s
        let sr = 22_050u32;
        let hop = 512usize;
        let hop_secs = hop as f32 / sr as f32;
        let mut outro_tl = FeatureTimeline::new(sr, hop);
        outro_tl.set_coverage(90.0, Some(120.0));

        let n_frames = (30.0 / hop_secs).ceil() as usize;
        let mut frames = Vec::with_capacity(n_frames);
        let mut c_chroma = [0.0f32; 12];
        c_chroma[0] = 1.0;
        for i in 0..n_frames {
            let t = 90.0 + i as f32 * hop_secs;
            let rms = if t < 100.0 { 0.55 } else { 0.12 };
            frames.push(FeatureFrame {
                timestamp_secs: t,
                frame_index: i as u32,
                rms,
                peak: rms * 1.4,
                loudness_db: 20.0 * rms.log10(),
                bass_ratio: 0.4,
                spectral_flux: 0.15,
                spectral_centroid: 1400.0,
                spectral_flatness: 0.12,
                chroma: ChromaVector::new(c_chroma),
            });
        }
        outro_tl.set_frames(frames, 30.0);

        let mut rhythm = RhythmAnalysis {
            confidence: RhythmConfidence {
                is_rhythmic: true,
                tempo_confidence: 0.92,
                beat_grid_confidence: 0.92,
                downbeat_confidence: 0.92,
                ..Default::default()
            },
            ..Default::default()
        };
        for bar in 0..15 {
            rhythm.downbeats.push(DownbeatEvent {
                time_secs: 90.0 + bar as f32 * 2.0,
                bar_index: bar as u32,
                confidence: 0.95,
                meter: Meter::default(),
            });
        }

        let detailed_outro = CompactStructuralContext::extract_from_timeline(
            &outro_tl,
            Some(&rhythm),
            None,
            AnalysisResolution::DetailedWindow,
        );
        assert!(!detailed_outro.is_complete_coverage);
        assert!((detailed_outro.coverage_ratio - 0.25).abs() < 0.02);

        // Merge detailed outro into full compact scan
        let mut merged = compact_full.clone();
        merged.merge_from(&detailed_outro);

        assert!(merged.is_complete_coverage, "merged context must preserve complete coverage");
        assert!(merged.coverage_ratio >= 0.99);
        assert!(
            merged.coverage_intervals.iter().any(|iv| iv.resolution == AnalysisResolution::CompactFingerprint),
            "must preserve compact interval provenance"
        );
        assert!(
            merged.coverage_intervals.iter().any(|iv| iv.resolution == AnalysisResolution::DetailedWindow),
            "must preserve detailed outro interval provenance"
        );
        assert!(
            (merged.fingerprints.len() as isize - initial_block_count as isize).abs() <= 2,
            "merging overlapping outro must replace rather than duplicate blocks: initial={initial_block_count}, merged={}",
            merged.fingerprints.len()
        );
        assert!(merged.memory_footprint_bytes() < 40 * 1024);

        // Verify detailed outro blocks superseded compact blocks in [90..120s]
        let outro_aligned_count = merged
            .fingerprints
            .iter()
            .filter(|f| f.start_secs >= 89.5 && f.is_downbeat_aligned && f.confidence >= 0.80)
            .count();
        assert!(
            outro_aligned_count >= 12,
            "detailed downbeat-aligned outro blocks must supersede compact blocks, got {outro_aligned_count}"
        );

        // Verify reverse merge direction (compact merged into detailed outro) also avoids duplicates & keeps detailed blocks
        let mut reverse_merged = detailed_outro.clone();
        reverse_merged.merge_from(&compact_full);
        assert!(reverse_merged.is_complete_coverage);
        assert!(reverse_merged.coverage_ratio >= 0.99);
        let rev_aligned = reverse_merged
            .fingerprints
            .iter()
            .filter(|f| f.start_secs >= 89.5 && f.is_downbeat_aligned && f.confidence >= 0.80)
            .count();
        assert!(rev_aligned >= 12, "reverse merge must retain high-confidence detailed outro blocks");
    }

    #[test]
    fn test_offset_window_structure_pipeline_regression() {
        // Offset beatless tail window [240..300s] of a 300s track:
        // [240..280s] high-energy C-major body, [280..300s] low-energy G-major outro.
        let sr = 22_050u32;
        let hop = 512usize;
        let hop_secs = hop as f32 / sr as f32;
        let window_start = 240.0f32;
        let window_dur = 60.0f32;

        let mut c_major = [0.0f32; 12];
        c_major[0] = 1.0;
        c_major[4] = 0.8;
        c_major[7] = 0.9;

        let mut g_major = [0.0f32; 12];
        g_major[7] = 1.0;
        g_major[11] = 0.8;
        g_major[2] = 0.9;

        let mut timeline = FeatureTimeline::new(sr, hop);
        timeline.set_coverage(window_start, Some(300.0));

        let n_frames = (window_dur / hop_secs).ceil() as usize;
        let mut frames = Vec::with_capacity(n_frames);
        for i in 0..n_frames {
            let t = window_start + i as f32 * hop_secs;
            let (rms, chroma) = if t < 280.0 {
                (0.65f32, c_major)
            } else {
                (0.12f32, g_major)
            };
            frames.push(FeatureFrame {
                timestamp_secs: t,
                frame_index: i as u32,
                rms,
                peak: rms * 1.4,
                loudness_db: 20.0 * rms.log10(),
                bass_ratio: 0.3,
                spectral_flux: 0.1,
                spectral_centroid: 1200.0,
                spectral_flatness: 0.1,
                chroma: ChromaVector::new(chroma),
            });
        }
        timeline.set_frames(frames, window_dur);

        let vocals = VocalAnalysis {
            final_exit: Some(VocalExitCandidate {
                timestamp_secs: 280.0,
                decay_end_secs: 281.0,
                confidence: 0.90,
                following_instrumental_duration_secs: 20.0,
            }),
            ..Default::default()
        };

        // 1. Beatless fallback in BoundedSelfSimilarity must anchor to [240..300s], never [0..60s]
        let vectors = BoundedSelfSimilarity::extract_vectors(&timeline, None, Some(&vocals));
        assert!(vectors.len() >= 118, "expected ~120 half-second vectors, got {}", vectors.len());
        assert!((vectors.first().unwrap().timestamp_secs - 240.0).abs() < 0.01);
        assert!(vectors.last().unwrap().timestamp_secs >= 299.0);
        assert!(
            vectors[10].energy > 0.50,
            "offset vector energy must be populated (not empty slice 0.0), got {}",
            vectors[10].energy
        );
        assert!(
            vectors[100].energy > 0.05 && vectors[100].energy < 0.25,
            "outro vector energy must reflect low-energy tail, got {}",
            vectors[100].energy
        );

        // 2. Novelty & boundary refinement (passing window_dur = 60.0 just like StructureAnalyzer)
        let novelty = StructuralNovelty::compute_novelty_curve(&vectors, 4);
        let peaks = StructuralNovelty::find_peaks(&novelty, 8, 0.10);
        assert!(!peaks.is_empty(), "must detect structural transition peak near 280s");

        let boundaries = StructuralBoundaryDetector::refine_boundaries(
            &peaks,
            &vectors,
            &novelty,
            window_dur,
            None,
            Some(&vocals),
        );
        assert!(
            !boundaries.iter().any(|b| b.kind == StructuralBoundaryKind::IntroToEndOfIntro),
            "offset tail window [240..300s] must NEVER emit IntroToEndOfIntro"
        );
        let outro_boundary = boundaries
            .iter()
            .find(|b| b.kind == StructuralBoundaryKind::OutroStart && (b.timestamp_secs - 280.0).abs() < 2.0);
        assert!(
            outro_boundary.is_some(),
            "expected OutroStart boundary near 280.0s, got {:?}",
            boundaries
        );

        // 3. Segment classification must use absolute timestamps and never label [240..280s] as Intro
        let segments = StructuralSegmentClassifier::classify_segments(
            &boundaries,
            &vectors,
            &timeline,
            Some(&vocals),
        );
        assert!(segments.len() >= 2, "expected at least 2 segments in [240..300s]");
        assert!(
            !segments.iter().any(|s| s.kind == SegmentKind::Intro),
            "offset tail window [240..300s] must NEVER classify any segment as Intro: {:?}",
            segments
        );
        assert_eq!(segments.last().unwrap().kind, SegmentKind::Outro);
        assert!((segments.last().unwrap().start_time_secs - 280.0).abs() < 2.0);
        assert!((segments.last().unwrap().end_time_secs - 300.0).abs() < 0.5);
    }
}
