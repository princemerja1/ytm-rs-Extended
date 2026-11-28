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
use crate::automix::analysis::vocals::VocalAnalyzer;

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
        let (tx, rx) = bounded::<AnalysisJob>(2);
        let (tx_progress, rx_progress) = bounded::<AnalysisProgress>(4);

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
        let onset_config = OnsetDetectorConfig::default();
        let mut onset_detector = OnsetDetector::new(onset_config, stft_config.hop_duration_secs());

        let mut feature_frames = Vec::with_capacity(mono_audio.len() / hop_size + 16);
        let mut energy_frames = Vec::with_capacity(mono_audio.len() / hop_size + 16);
        let mut chroma_frames = Vec::with_capacity(mono_audio.len() / hop_size + 16);
        let mut peaks_per_frame = Vec::with_capacity(mono_audio.len() / hop_size + 16);
        let mut harmonicity_weights = Vec::with_capacity(mono_audio.len() / hop_size + 16);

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
            let energy = energy_tracker.process_frame(window, stft.magnitude_spectrum());
            let chroma = chroma_extractor.extract_frame(stft.magnitude_spectrum());

            onset_detector.feed_frame(&spectral);

            let mags = stft.magnitude_spectrum();
            let mut frame_peaks = Vec::with_capacity(8);
            let bin_res = stft_config.bin_resolution();
            for k in 1..mags.len().saturating_sub(1) {
                if mags[k] > mags[k - 1] && mags[k] > mags[k + 1] && mags[k] > 0.01 {
                    let f_hz = k as f32 * bin_res;
                    frame_peaks.push((f_hz, mags[k]));
                }
            }
            frame_peaks.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            frame_peaks.truncate(8);
            peaks_per_frame.push(frame_peaks);

            let tonal_weight = (1.0 - spectral.spectral_flatness).clamp(0.0, 1.0);
            harmonicity_weights.push(tonal_weight);

            let time_secs = feature_frames.len() as f32 * stft_config.hop_duration_secs();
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

            cursor += hop_size;
            processed_frames_in_chunk += hop_size;

            if processed_frames_in_chunk >= chunk_frames {
                processed_frames_in_chunk = 0;
                thread::yield_now();
            }
        }

        let duration_secs = feature_frames.len() as f32 * stft_config.hop_duration_secs();
        let boundaries = energy_tracker.detect_boundaries(&energy_frames, stft_config.hop_duration_secs());

        let mut timeline = FeatureTimeline::new(target_rate, hop_size);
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
        let vocals = vocal_analyzer.analyze(&mono_audio, side_audio.as_deref(), &timeline, &[]);
        timeline.set_vocals(vocals);

        // Phase 4: Native Musical Structure Intelligence & Section Modeling
        let structure_analyzer = StructureAnalyzer::new();
        let structure = structure_analyzer.analyze(&timeline, timeline.rhythm(), timeline.vocals());
        timeline.set_structure(structure);

        // Phase 5: Native Harmonic, Melodic & Energy Compatibility Intelligence
        let harmonic_analyzer = HarmonicAnalyzer::new();
        let harmony = harmonic_analyzer.analyze(
            &timeline,
            &energy_frames,
            &peaks_per_frame,
            &harmonicity_weights,
            stft_config.hop_duration_secs(),
        );
        timeline.set_harmony(harmony);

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
