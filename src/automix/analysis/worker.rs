//! Single background analysis worker thread (`automix-analysis`).
//!
//! Executes progressive Level 1 / Level 2 musical feature extraction off the audio and UI threads,
//! with cooperative chunked yielding, cancellation tokens, and partial result publication.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossbeam_channel::{bounded, Receiver, Sender};

use crate::automix::analysis::budget::{AnalysisDeadline, HardwareCategory, PlaybackProtectionMonitor};
use crate::automix::analysis::chroma::ChromaExtractor;
use crate::automix::analysis::energy::EnergyTracker;
use crate::automix::analysis::harmony::HarmonicAnalyzer;
use crate::automix::analysis::onset::{OnsetDetector, OnsetDetectorConfig};
use crate::automix::analysis::preprocess::AudioPreprocessor;
use crate::automix::analysis::rhythm::RhythmAnalyzer;
use crate::automix::analysis::stft::{StftConfig, StftProcessor};
use crate::automix::analysis::structure::StructureAnalyzer;
use crate::automix::analysis::tempo::TempoEstimator;
use crate::automix::analysis::timeline::{FeatureAvailability, FeatureFrame, FeatureTimeline};
use crate::automix::analysis::vocals::{FormantAnalyzer, VocalAnalyzer};

/// Target analysis depth level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum AnalysisLevel {
    /// Level 0: Unanalyzed or queued.
    #[default]
    Level0,
    /// Level 1: Energy, loudness, silence boundaries, and spectral features.
    Level1,
    /// Level 2: Musical onsets, preliminary tempo, chroma vectors, and summary profiles.
    Level2,
}

/// Job specification sent to the analysis worker.
pub struct AnalysisJob {
    pub job_id: u64,
    pub audio_samples: Vec<f32>,
    pub channels: u16,
    pub sample_rate: u32,
    pub target_level: AnalysisLevel,
    pub deadline: AnalysisDeadline,
    pub category: HardwareCategory,
    pub cancellation_token: Arc<AtomicBool>,
    /// Absolute source timestamp (seconds) corresponding to sample 0 of `audio_samples`.
    pub source_offset_secs: f32,
    /// Full track duration in seconds, if known (used to separate analyzed span from total length).
    pub source_duration_secs: Option<f32>,
}

/// Progressive result published by the worker during analysis.
#[derive(Clone, Debug)]
pub struct AnalysisProgress {
    pub job_id: u64,
    pub level_completed: AnalysisLevel,
    pub timeline: Arc<FeatureTimeline>,
    pub is_final: bool,
    pub error: Option<String>,
}

/// Analysis worker managing the background `"automix-analysis"` thread.
pub struct AnalysisWorker {
    tx: Sender<AnalysisJob>,
    rx_progress: Receiver<AnalysisProgress>,
    _thread: Option<JoinHandle<()>>,
    monitor: PlaybackProtectionMonitor,
}

impl AnalysisWorker {
    pub fn new(monitor: PlaybackProtectionMonitor) -> Self {
        let (tx, rx) = bounded::<AnalysisJob>(4);
        let (tx_progress, rx_progress) = bounded::<AnalysisProgress>(8);

        let thread_monitor = monitor.clone();
        let handle = thread::Builder::new()
            .name("automix-analysis".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    Self::run_job(job, &tx_progress, &thread_monitor);
                }
            })
            .expect("failed to spawn automix-analysis worker thread");

        Self {
            tx,
            rx_progress,
            _thread: Some(handle),
            monitor,
        }
    }

    pub fn submit(&self, job: AnalysisJob) -> bool {
        self.tx.try_send(job).is_ok()
    }

    pub fn sender(&self) -> Sender<AnalysisJob> {
        self.tx.clone()
    }

    pub fn poll_progress(&self) -> Option<AnalysisProgress> {
        self.rx_progress.try_recv().ok()
    }

    pub fn monitor(&self) -> &PlaybackProtectionMonitor {
        &self.monitor
    }

    /// Execute a single `AnalysisJob` synchronously through the exact production pipeline.
    /// Used by the offline real-music preview harness and deterministic accuracy benchmarks.
    pub fn analyze_sync(job: AnalysisJob) -> Option<FeatureTimeline> {
        let (tx, rx) = bounded::<AnalysisProgress>(4);
        let monitor = PlaybackProtectionMonitor::default();
        Self::run_job(job, &tx, &monitor);
        drop(tx);
        let mut last = None;
        while let Ok(p) = rx.recv() {
            last = Some((*p.timeline).clone());
        }
        last
    }

    /// High-resolution 4x-decimated bass peak extraction (32-250 Hz, ~5.4 Hz/bin + parabolic interpolation).
    /// Adds negligible CPU cost (~5% of main STFT) while resolving adjacent bass semitones accurately.
    fn extract_highres_bass_peaks(
        mono_audio: &[f32],
        sample_rate: u32,
        hop_size: usize,
        num_frames: usize,
    ) -> Vec<(f32, f32)> {
        if mono_audio.len() < 4096 || sample_rate < 8000 || num_frames == 0 {
            return Vec::new();
        }
        let decim = 4usize;
        let bass_rate = sample_rate as f32 / decim as f32;
        let decim_len = mono_audio.len() / decim;
        let mut bass_audio = Vec::with_capacity(decim_len);
        // Simple 4-tap box/LPF decimation suppresses energy well above 250 Hz while keeping 30-250 Hz crisp
        for chunk in mono_audio.chunks_exact(decim) {
            bass_audio.push((chunk[0] + chunk[1] + chunk[2] + chunk[3]) * 0.25);
        }

        let bass_fft = 1024usize;
        if bass_audio.len() < bass_fft {
            return Vec::new();
        }

        let bass_hop = (hop_size / decim).max(1);
        let cfg = StftConfig {
            sample_rate: bass_rate.round() as u32,
            n_fft: bass_fft,
            hop_size: bass_hop,
            window: crate::automix::analysis::stft::WindowKind::Hann,
        };
        let mut stft = StftProcessor::new(cfg);
        let bin_res = bass_rate / bass_fft as f32;
        let min_bin = ((32.0 / bin_res).floor() as usize).max(1);
        let max_bin = ((250.0 / bin_res).ceil() as usize).min(bass_fft / 2 - 1);

        let mut out = vec![(0.0f32, 0.0f32); num_frames];
        // Stride every 2 main frames to halve CPU cost (bass notes change much slower than 20ms)
        let mut f = 0usize;
        while f < num_frames {
            let center_decim = (f * hop_size) / decim;
            let start = center_decim.saturating_sub(bass_fft / 4);
            if start + bass_fft > bass_audio.len() {
                break;
            }
            let _ = stft.process_frame(&bass_audio[start..start + bass_fft]);
            let mags = stft.magnitude_spectrum();
            let mut best = (0.0f32, 0.0f32);
            for k in min_bin..=max_bin {
                let m_c = mags[k];
                if m_c > mags[k - 1] && m_c > mags[k + 1] && m_c > best.1 {
                    let y_l = (mags[k - 1] + 1e-9).ln();
                    let y_c = (m_c + 1e-9).ln();
                    let y_r = (mags[k + 1] + 1e-9).ln();
                    let denom = y_l - 2.0 * y_c + y_r;
                    let delta = if denom.abs() > 1e-6 {
                        (0.5 * (y_l - y_r) / denom).clamp(-0.5, 0.5)
                    } else {
                        0.0
                    };
                    best = ((k as f32 + delta) * bin_res, m_c / (bass_fft as f32 * 0.25));
                }
            }
            out[f] = best;
            if f + 1 < num_frames {
                out[f + 1] = best;
            }
            f += 2;
        }
        out
    }

    /// Worker job processing loop.
    fn run_job(
        job: AnalysisJob,
        tx_progress: &Sender<AnalysisProgress>,
        monitor: &PlaybackProtectionMonitor,
    ) {
        if job.cancellation_token.load(Ordering::Relaxed) {
            return;
        }

        let target_rate = job.category.analysis_sample_rate();
        let hop_size = job.category.hop_size();
        let chunk_frames = job.category.cooperative_chunk_frames();
        let source_offset = job.source_offset_secs.max(0.0);

        // 1. Preprocess: downmix and resample
        let mut mono_audio = AudioPreprocessor::preprocess_all(
            &job.audio_samples,
            job.channels,
            job.sample_rate,
            target_rate,
        );

        let n_fft = 1024;
        if !mono_audio.is_empty() && mono_audio.len() < n_fft {
            mono_audio.resize(n_fft, 0.0);
        }

        if job.cancellation_token.load(Ordering::Relaxed) {
            return;
        }

        let stft_config = StftConfig {
            sample_rate: target_rate,
            n_fft,
            hop_size,
            window: crate::automix::analysis::stft::WindowKind::Hann,
        };

        let mut stft = StftProcessor::new(stft_config);
        let energy_tracker = EnergyTracker::new(&stft_config);
        let chroma_extractor = ChromaExtractor::new(&stft_config);
        let formant_analyzer = FormantAnalyzer::new(target_rate, n_fft);
        let onset_config = OnsetDetectorConfig::default();
        let mut onset_detector = OnsetDetector::new(onset_config, stft_config.hop_duration_secs());
        onset_detector.set_time_offset(source_offset);

        let est_frames = mono_audio.len() / hop_size + 16;
        let mut feature_frames = Vec::with_capacity(est_frames);
        let mut energy_frames = Vec::with_capacity(est_frames);
        let mut chroma_frames = Vec::with_capacity(est_frames);
        let mut formant_frames = Vec::with_capacity(est_frames);
        let mut peaks_per_frame = Vec::with_capacity(est_frames);
        let mut harmonicity_weights = Vec::with_capacity(est_frames);

        let n_fft = stft_config.n_fft;
        let mut cursor = 0;
        let mut processed_frames_in_chunk = 0;

        // Cooperative framing loop
        while cursor + n_fft <= mono_audio.len() {
            // Check cancellation
            if job.cancellation_token.load(Ordering::Relaxed) {
                return;
            }

            // Playback protection throttling: if buffer is starving, yield CPU
            while monitor.should_throttle() {
                if job.cancellation_token.load(Ordering::Relaxed) {
                    return;
                }
                if job.deadline.is_expired() {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }

            // Check deadline
            if job.deadline.is_expired() {
                break;
            }

            let window = &mono_audio[cursor..cursor + n_fft];
            let spectral = stft.process_frame(window);
            let mags = stft.magnitude_spectrum();
            let energy = energy_tracker.process_frame(window, mags);
            let chroma = chroma_extractor.extract_frame(mags);
            let formants = formant_analyzer.evaluate(mags);

            onset_detector.feed_frame(&spectral);

            // Extract spectral peaks with quadratic log-magnitude parabolic sub-bin interpolation
            let mut frame_peaks = Vec::with_capacity(8);
            let bin_res = stft_config.bin_resolution();
            for k in 1..mags.len().saturating_sub(1) {
                let m_c = mags[k];
                if m_c > mags[k - 1] && m_c > mags[k + 1] && m_c > 0.01 {
                    let y_l = (mags[k - 1] + 1e-9).ln();
                    let y_c = (m_c + 1e-9).ln();
                    let y_r = (mags[k + 1] + 1e-9).ln();
                    let denom = y_l - 2.0 * y_c + y_r;
                    let delta = if denom.abs() > 1e-6 {
                        (0.5 * (y_l - y_r) / denom).clamp(-0.5, 0.5)
                    } else {
                        0.0
                    };
                    let f_hz = (k as f32 + delta) * bin_res;
                    frame_peaks.push((f_hz, m_c));
                }
            }
            frame_peaks.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            frame_peaks.truncate(8);
            peaks_per_frame.push(frame_peaks);

            let tonal_weight = (1.0 - spectral.spectral_flatness).clamp(0.0, 1.0);
            harmonicity_weights.push(tonal_weight);

            let time_secs = source_offset + feature_frames.len() as f32 * stft_config.hop_duration_secs();
            let frame = FeatureFrame::from_components(
                time_secs,
                feature_frames.len(),
                &energy,
                &spectral,
                &chroma,
            );

            feature_frames.push(frame);
            energy_frames.push(energy);
            chroma_frames.push(chroma);
            formant_frames.push(formants);

            cursor += hop_size;
            processed_frames_in_chunk += hop_size;

            if processed_frames_in_chunk >= chunk_frames {
                processed_frames_in_chunk = 0;
                thread::yield_now();
            }
        }

        let duration_secs = feature_frames.len() as f32 * stft_config.hop_duration_secs();
        let mut boundaries = energy_tracker.detect_boundaries(&energy_frames, stft_config.hop_duration_secs());
        boundaries.content_start_secs += source_offset;
        boundaries.content_end_secs += source_offset;

        let mut timeline = FeatureTimeline::new(target_rate, hop_size);
        timeline.set_coverage(source_offset, job.source_duration_secs);
        timeline.set_frames(feature_frames, duration_secs);
        timeline.set_boundaries(boundaries);
        timeline.set_availability(FeatureAvailability::LEVEL_1);

        // Publish Level 1 results
        let is_level_1_final = job.target_level <= AnalysisLevel::Level1 || job.deadline.is_expired();
        let _ = tx_progress.send(AnalysisProgress {
            job_id: job.job_id,
            level_completed: AnalysisLevel::Level1,
            timeline: Arc::new(timeline.clone()),
            is_final: is_level_1_final,
            error: None,
        });

        if is_level_1_final || job.cancellation_token.load(Ordering::Relaxed) {
            return;
        }

        // Level 2: Onsets, Preliminary Tempo, Summary Chroma, and Native Rhythmic Intelligence
        let transients = onset_detector.detect_peaks().to_vec();
        let tempo_estimator = TempoEstimator::default();
        let tempo = tempo_estimator.estimate(onset_detector.envelope(), stft_config.hop_duration_secs());
        let summary_chroma = chroma_extractor.summarize(&chroma_frames);

        timeline.set_transients(transients);
        timeline.set_tempo(tempo);
        timeline.set_summary_chroma(summary_chroma);

        // Phase 3: Native Rhythmic Intelligence (Dynamic Programming Beat Tracking, Meter, Downbeats, Phrases)
        let rhythm_analyzer = RhythmAnalyzer::default();
        let rhythm = rhythm_analyzer.analyze(&timeline, onset_detector.envelope());
        timeline.set_rhythm(rhythm);

        // Phase 4: Native Vocal Activity Detection & Lead Vocal Phrase Modeling
        // Uses precomputed STFT formant features from the main pass (zero extra STFT overhead!).
        let side_audio = if job.channels == 2 {
            let mut mid = Vec::new();
            let mut side = Vec::new();
            AudioPreprocessor::downmix_interleaved_to_mid_side(&job.audio_samples, &mut mid, &mut side);
            if target_rate != job.sample_rate {
                let mut resampler = AudioPreprocessor::new(1, job.sample_rate, target_rate);
                let mut resampled = Vec::with_capacity(side.len());
                resampler.process_mono(&side, &mut resampled);
                Some(resampled)
            } else {
                Some(side)
            }
        } else {
            None
        };

        let vocal_analyzer = VocalAnalyzer::new(target_rate, n_fft, hop_size);
        let vocals = vocal_analyzer.analyze_with_formants(
            &mono_audio,
            side_audio.as_deref(),
            &timeline,
            &formant_frames,
        );
        timeline.set_vocals(vocals);

        // Phase 5: Native Harmonic, Melodic & Energy Compatibility Intelligence
        // Run BEFORE structural fingerprinting so Layer-A/B structural context and arbitrary-N
        // repetition clustering receive high-resolution bass pitch classes and melodic contours!
        let highres_bass = Self::extract_highres_bass_peaks(
            &mono_audio,
            target_rate,
            hop_size,
            timeline.frames().len(),
        );
        let harmonic_analyzer = HarmonicAnalyzer::new();
        let harmony = harmonic_analyzer.analyze_with_bass(
            &timeline,
            &energy_frames,
            &peaks_per_frame,
            if highres_bass.is_empty() { None } else { Some(&highres_bass) },
            &harmonicity_weights,
            stft_config.hop_duration_secs(),
        );
        timeline.set_harmony(harmony);

        // Phase 4 / 6.3: Native Musical Structure, Compact Fingerprints & Arbitrary-N Repetition Intelligence
        let mut structural_ctx = crate::automix::analysis::structure::CompactStructuralContext::extract_from_timeline(
            &timeline,
            timeline.rhythm(),
            timeline.vocals(),
            crate::automix::analysis::structure::AnalysisResolution::DetailedWindow,
        );
        if let Some(existing) = timeline.structural_context() {
            structural_ctx.merge_from(existing);
        }
        timeline.set_structural_context(structural_ctx);

        let structure_analyzer = StructureAnalyzer::new();
        let structure = structure_analyzer.analyze(&timeline, timeline.rhythm(), timeline.vocals());
        timeline.set_structure(structure);

        timeline.set_availability(FeatureAvailability::LEVEL_2);

        let _ = tx_progress.send(AnalysisProgress {
            job_id: job.job_id,
            level_completed: AnalysisLevel::Level2,
            timeline: Arc::new(timeline),
            is_final: true,
            error: None,
        });
    }
}
