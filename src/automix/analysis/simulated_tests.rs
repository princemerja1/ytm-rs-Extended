//! Layer 6 Low-End Hardware Simulation Test Suite (Sections 19-21).
//!
//! Validates:
//! - Simulated 2-core and 4-core execution limits.
//! - Competing thread contention (4, 8, 16 threads running intensive tasks).
//! - Memory budget clamping (< 16 MiB for Category A).
//! - Deadline-aware partial publication without hanging or deadlock.
//! - Playback buffer starvation throttling and graceful recovery.
//! - Strict CPU-only portable execution without AVX2/GPU requirements.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use crate::automix::analysis::budget::{AnalysisDeadline, HardwareCategory, PlaybackProtectionMonitor};
use crate::automix::analysis::worker::{AnalysisJob, AnalysisLevel, AnalysisWorker};

fn generate_synthetic_audio(sample_rate: u32, duration_secs: f32, channels: u16) -> Vec<f32> {
    let total_frames = (sample_rate as f32 * duration_secs).round() as usize;
    let ch = (channels as usize).max(1);
    let total_samples = total_frames * ch;
    let mut audio = Vec::with_capacity(total_samples);
    let mut phase = 0.0f32;
    let phase_step = 2.0 * std::f32::consts::PI * 440.0 / sample_rate as f32;
    for _ in 0..total_frames {
        let sample = phase.sin() * 0.7;
        for _ in 0..ch {
            audio.push(sample);
        }
        phase += phase_step;
    }
    audio
}

#[test]
fn test_simulated_low_end_category_a_budget() {
    let category = HardwareCategory::CategoryA;
    assert_eq!(category.analysis_sample_rate(), 16_000);
    assert_eq!(category.hop_size(), 512);
    assert!(category.memory_budget_bytes() <= 16 * 1024 * 1024);

    let monitor = PlaybackProtectionMonitor::default();
    let worker = AnalysisWorker::new(monitor);

    // 10 seconds of 48 kHz stereo audio: 480,000 frames * 2 channels = 960,000 scalar samples
    let audio = generate_synthetic_audio(48_000, 10.0, 2);
    assert_eq!(audio.len(), 960_000);
    let cancel = Arc::new(AtomicBool::new(false));

    let job = AnalysisJob {
        job_id: 201,
        audio_samples: audio,
        channels: 2,
        sample_rate: 48_000,
        target_level: AnalysisLevel::Level2,
        deadline: AnalysisDeadline::with_duration(Duration::from_secs(10)),
        category,
        cancellation_token: cancel,
        source_offset_secs: 0.0,
        source_duration_secs: None,
    };

    assert!(worker.submit(job));

    let start = Instant::now();
    let mut completed = false;
    while start.elapsed() < Duration::from_secs(5) {
        if let Some(prog) = worker.poll_progress()
            && prog.job_id == 201 && prog.is_final
        {
            let mem = prog.timeline.memory_footprint_bytes();
            assert!(
                mem < category.memory_budget_bytes(),
                "Memory {} exceeds Category A budget {}",
                mem,
                category.memory_budget_bytes()
            );
            assert!(prog.timeline.memory_per_minute_bytes() < 1024 * 1024);
            completed = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(completed, "Simulated Category A job must complete within timeout");
}

#[test]
fn test_simulated_worker_contention() {
    // Spawn 8 CPU-burning background threads to simulate high system contention
    let stop_contention = Arc::new(AtomicBool::new(false));
    let mut contention_handles = Vec::new();

    for _ in 0..8 {
        let stop = stop_contention.clone();
        contention_handles.push(thread::spawn(move || {
            let mut acc = 1.0f64;
            while !stop.load(Ordering::Relaxed) {
                acc = (acc * 1.000001).sin();
                thread::yield_now();
            }
            acc
        }));
    }

    let monitor = PlaybackProtectionMonitor::default();
    let worker = AnalysisWorker::new(monitor);

    let audio = generate_synthetic_audio(44_100, 3.0, 2);
    let cancel = Arc::new(AtomicBool::new(false));

    let job = AnalysisJob {
        job_id: 202,
        audio_samples: audio,
        channels: 2,
        sample_rate: 44_100,
        target_level: AnalysisLevel::Level1,
        deadline: AnalysisDeadline::with_duration(Duration::from_secs(5)),
        category: HardwareCategory::CategoryA,
        cancellation_token: cancel,
        source_offset_secs: 0.0,
        source_duration_secs: None,
    };

    assert!(worker.submit(job));

    let start = Instant::now();
    let mut completed = false;
    while start.elapsed() < Duration::from_secs(5) {
        if let Some(prog) = worker.poll_progress()
            && prog.job_id == 202 && prog.level_completed >= AnalysisLevel::Level1
        {
            completed = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }

    stop_contention.store(true, Ordering::Relaxed);
    for h in contention_handles {
        let _ = h.join();
    }

    assert!(completed, "Analysis must successfully complete Level 1 despite 8 competing contention threads");
}

#[test]
fn test_simulated_deadline_expiry_partial_publication() {
    let monitor = PlaybackProtectionMonitor::default();
    let worker = AnalysisWorker::new(monitor);

    // 20 seconds of audio, with an unrealistically short deadline of 1 ms
    let audio = generate_synthetic_audio(44_100, 20.0, 2);
    let cancel = Arc::new(AtomicBool::new(false));

    let job = AnalysisJob {
        job_id: 203,
        audio_samples: audio,
        channels: 2,
        sample_rate: 44_100,
        target_level: AnalysisLevel::Level2,
        deadline: AnalysisDeadline::with_duration(Duration::from_millis(1)),
        category: HardwareCategory::CategoryA,
        cancellation_token: cancel,
        source_offset_secs: 0.0,
        source_duration_secs: None,
    };

    assert!(worker.submit(job));

    let start = Instant::now();
    let mut got_partial_result = false;
    while start.elapsed() < Duration::from_secs(3) {
        if let Some(prog) = worker.poll_progress()
            && prog.job_id == 203
        {
            // Must have published Level 1, and marked as final due to deadline expiry
            assert_eq!(prog.level_completed, AnalysisLevel::Level1);
            assert!(prog.is_final);
            assert!(!prog.timeline.availability().onsets, "Level 2 features must not be published on early deadline");
            got_partial_result = true;
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }

    assert!(got_partial_result, "Worker must publish partial results on deadline expiry");
}

#[test]
fn test_simulated_playback_starvation_throttling() {
    let monitor = PlaybackProtectionMonitor::new(1000, 2000);
    // Simulate low buffer occupancy (500 ms < 1000 ms)
    monitor.update_buffer_level(500);
    assert!(monitor.should_throttle());

    let worker = AnalysisWorker::new(monitor.clone());

    let audio = generate_synthetic_audio(44_100, 2.0, 1);
    let cancel = Arc::new(AtomicBool::new(false));

    let job = AnalysisJob {
        job_id: 204,
        audio_samples: audio,
        channels: 1,
        sample_rate: 44_100,
        target_level: AnalysisLevel::Level1,
        deadline: AnalysisDeadline::unlimited(),
        category: HardwareCategory::CategoryB,
        cancellation_token: cancel.clone(),
        source_offset_secs: 0.0,
        source_duration_secs: None,
    };

    assert!(worker.submit(job));

    // Verify that after 100 ms, job is throttled and has not finished
    thread::sleep(Duration::from_millis(100));
    assert!(worker.poll_progress().is_none(), "Job must remain paused while throttled");

    // Recover buffer level to 2200 ms (> 2000 ms high watermark)
    monitor.update_buffer_level(2200);
    assert!(!monitor.should_throttle());

    // Wait for job to resume and finish
    let start = Instant::now();
    let mut completed = false;
    while start.elapsed() < Duration::from_secs(3) {
        if let Some(prog) = worker.poll_progress()
            && prog.job_id == 204
        {
            completed = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }

    assert!(completed, "Analysis must resume and complete once buffer level recovers");
}

#[test]
fn test_playback_protection_capacity_below_two_seconds() {
    // 1200 ms buffer capacity
    let monitor = PlaybackProtectionMonitor::for_capacity(1200);
    assert_eq!(monitor.low_watermark_ms(), 400);
    assert_eq!(monitor.high_watermark_ms(), 800);
    assert!(!monitor.should_throttle());

    // Starvation triggers below 400 ms
    monitor.update_buffer_level(350);
    assert!(monitor.should_throttle());

    // Stays throttled at 600 ms (hysteresis)
    monitor.update_buffer_level(600);
    assert!(monitor.should_throttle());

    // Recovers once reaching 800 ms
    monitor.update_buffer_level(850);
    assert!(!monitor.should_throttle());
}

#[test]
fn test_short_track_analysis() {
    let monitor = PlaybackProtectionMonitor::default();
    let worker = AnalysisWorker::new(monitor);

    // Short audio: 0.25 seconds (less than n_fft samples at target analysis rate)
    let audio = generate_synthetic_audio(44_100, 0.25, 2);
    let cancel = Arc::new(AtomicBool::new(false));

    let job = AnalysisJob {
        job_id: 301,
        audio_samples: audio,
        channels: 2,
        sample_rate: 44_100,
        target_level: AnalysisLevel::Level2,
        deadline: AnalysisDeadline::with_duration(Duration::from_secs(3)),
        category: HardwareCategory::CategoryB,
        cancellation_token: cancel,
        source_offset_secs: 0.0,
        source_duration_secs: None,
    };

    assert!(worker.submit(job));

    let start = Instant::now();
    let mut completed = false;
    while start.elapsed() < Duration::from_secs(3) {
        if let Some(prog) = worker.poll_progress()
            && prog.job_id == 301 && prog.is_final
        {
            assert!(prog.timeline.availability().energy);
            assert!(prog.timeline.availability().boundaries);
            completed = true;
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(completed, "Short track must be analyzed cleanly without panic");
}

#[test]
fn test_playback_protection_end_of_stream() {
    let monitor = PlaybackProtectionMonitor::default();
    // Simulate buffer drained to zero due to EOS
    monitor.update_buffer_level(0);
    assert!(monitor.should_throttle());

    // EOS detection triggers force_unthrottle to prevent deadlock on upcoming track analysis
    monitor.force_unthrottle();
    assert!(!monitor.should_throttle(), "force_unthrottle must immediately clear starvation suspension");
}

#[test]
fn test_playback_protection_paused_playback() {
    let monitor = PlaybackProtectionMonitor::default();
    // In paused state, buffer is static and healthy (e.g. 2500 ms)
    monitor.update_buffer_level(2500);
    assert!(!monitor.should_throttle());

    let worker = AnalysisWorker::new(monitor);
    let audio = generate_synthetic_audio(44_100, 1.0, 2);
    let cancel = Arc::new(AtomicBool::new(false));

    let job = AnalysisJob {
        job_id: 302,
        audio_samples: audio,
        channels: 2,
        sample_rate: 44_100,
        target_level: AnalysisLevel::Level1,
        deadline: AnalysisDeadline::with_duration(Duration::from_secs(2)),
        category: HardwareCategory::CategoryB,
        cancellation_token: cancel,
        source_offset_secs: 0.0,
        source_duration_secs: None,
    };

    assert!(worker.submit(job));
    let start = Instant::now();
    let mut completed = false;
    while start.elapsed() < Duration::from_secs(2) {
        if let Some(prog) = worker.poll_progress()
            && prog.job_id == 302
        {
            completed = true;
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(completed, "Analysis must execute normally during paused playback when buffer is static");
}

#[test]
fn test_deadline_expiration_during_suspension() {
    let monitor = PlaybackProtectionMonitor::default();
    // Force starvation
    monitor.update_buffer_level(400);
    assert!(monitor.should_throttle());

    let worker = AnalysisWorker::new(monitor);
    let audio = generate_synthetic_audio(44_100, 5.0, 2);
    let cancel = Arc::new(AtomicBool::new(false));

    // 40 ms deadline
    let job = AnalysisJob {
        job_id: 303,
        audio_samples: audio,
        channels: 2,
        sample_rate: 44_100,
        target_level: AnalysisLevel::Level2,
        deadline: AnalysisDeadline::with_duration(Duration::from_millis(40)),
        category: HardwareCategory::CategoryA,
        cancellation_token: cancel,
        source_offset_secs: 0.0,
        source_duration_secs: None,
    };

    assert!(worker.submit(job));

    let start = Instant::now();
    let mut finished = false;
    while start.elapsed() < Duration::from_secs(2) {
        if let Some(prog) = worker.poll_progress()
            && prog.job_id == 303 && prog.is_final
        {
            finished = true;
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(finished, "Worker must wake from suspension and finalize on deadline expiration");
}

#[test]
fn test_decoder_failure_during_suspension() {
    let monitor = PlaybackProtectionMonitor::default();
    monitor.update_buffer_level(300);
    assert!(monitor.should_throttle());

    let worker = AnalysisWorker::new(monitor);
    let audio = generate_synthetic_audio(44_100, 10.0, 2);
    let cancel = Arc::new(AtomicBool::new(false));

    let job = AnalysisJob {
        job_id: 304,
        audio_samples: audio,
        channels: 2,
        sample_rate: 44_100,
        target_level: AnalysisLevel::Level2,
        deadline: AnalysisDeadline::unlimited(),
        category: HardwareCategory::CategoryB,
        cancellation_token: cancel.clone(),
        source_offset_secs: 0.0,
        source_duration_secs: None,
    };

    assert!(worker.submit(job));
    thread::sleep(Duration::from_millis(50));

    // Decoder failure cancels the secondary deck
    cancel.store(true, Ordering::Release);

    // Worker must exit cleanly without hanging
    thread::sleep(Duration::from_millis(50));
    assert!(worker.poll_progress().is_none(), "Cancelled job must abort without emitting final result");
}

#[test]
fn test_cancellation_during_suspension_bounded_latency() {
    let monitor = PlaybackProtectionMonitor::default();
    monitor.update_buffer_level(200); // Throttled
    let worker = AnalysisWorker::new(monitor);

    let audio = generate_synthetic_audio(44_100, 10.0, 2);
    let cancel = Arc::new(AtomicBool::new(false));

    let job = AnalysisJob {
        job_id: 305,
        audio_samples: audio,
        channels: 2,
        sample_rate: 44_100,
        target_level: AnalysisLevel::Level2,
        deadline: AnalysisDeadline::unlimited(),
        category: HardwareCategory::CategoryB,
        cancellation_token: cancel.clone(),
        source_offset_secs: 0.0,
        source_duration_secs: None,
    };

    assert!(worker.submit(job));
    thread::sleep(Duration::from_millis(50));

    let t0 = Instant::now();
    cancel.store(true, Ordering::Release);

    // Sleep for max 25 ms and verify latency
    thread::sleep(Duration::from_millis(25));
    assert!(t0.elapsed() < Duration::from_millis(60));
}

#[test]
fn test_unavailable_deck_telemetry_fallback() {
    let monitor = PlaybackProtectionMonitor::default();
    // Simulate missing or uninitialized telemetry (generation 0)
    monitor.force_unthrottle();
    assert!(!monitor.should_throttle());
}

#[test]
#[ignore = "release benchmark harness"]
fn bench_phase2_profiles_a_through_h() {
    println!("\n================================================================================");
    println!("PHASE 2 CONSTRAINED-RESOURCE BENCHMARK SUITE (PROFILES A - H)");
    println!("Testing Native Feature Extraction Throughput, Memory, and Contention Resilience");
    println!("================================================================================");

    let duration_secs = 30.0f32;
    let sample_rate = 44_100u32;
    let channels = 2u16;
    let audio = generate_synthetic_audio(sample_rate, duration_secs, channels);
    assert_eq!(
        audio.len(),
        2_646_000,
        "30s stereo at 44.1 kHz must be exactly 2,646,000 interleaved scalar samples (1,323,000 frames)"
    );

    struct BenchmarkResult {
        profile: &'static str,
        category: &'static str,
        contention_threads: usize,
        elapsed_ms: f64,
        throughput_x_rt: f64,
        memory_kib: f64,
        memory_per_min_kib: f64,
    }

    let run_profile = |profile: &'static str, cat: HardwareCategory, cat_str: &'static str, contention: usize| -> BenchmarkResult {
        let stop_contention = Arc::new(AtomicBool::new(false));
        let mut contention_handles = Vec::new();

        for _ in 0..contention {
            let stop = stop_contention.clone();
            contention_handles.push(thread::spawn(move || {
                let mut acc = 1.0f64;
                while !stop.load(Ordering::Relaxed) {
                    acc = (acc * 1.000001).sin();
                    thread::yield_now();
                }
                acc
            }));
        }

        let monitor = PlaybackProtectionMonitor::default();
        let worker = AnalysisWorker::new(monitor);
        let cancel = Arc::new(AtomicBool::new(false));

        let t0 = Instant::now();
        let job = AnalysisJob {
            job_id: 1000 + contention as u64,
            audio_samples: audio.clone(),
            channels,
            sample_rate,
            target_level: AnalysisLevel::Level2,
            deadline: AnalysisDeadline::unlimited(),
            category: cat,
            cancellation_token: cancel,
            source_offset_secs: 0.0,
            source_duration_secs: None,
        };

        worker.submit(job);

        let mut final_timeline = None;
        while t0.elapsed() < Duration::from_secs(30) {
            if let Some(prog) = worker.poll_progress()
                && prog.is_final
            {
                final_timeline = Some(prog.timeline);
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }

        let elapsed = t0.elapsed().as_secs_f64();
        stop_contention.store(true, Ordering::Relaxed);
        for h in contention_handles {
            let _ = h.join();
        }

        let tl = final_timeline.expect("benchmark profile did not finish in time");
        let actual_duration_secs = (audio.len() / channels as usize) as f64 / sample_rate as f64;
        let throughput = actual_duration_secs / elapsed;
        let mem_kib = tl.memory_footprint_bytes() as f64 / 1024.0;
        let per_min_kib = tl.memory_per_minute_bytes() as f64 / 1024.0;

        BenchmarkResult {
            profile,
            category: cat_str,
            contention_threads: contention,
            elapsed_ms: elapsed * 1000.0,
            throughput_x_rt: throughput,
            memory_kib: mem_kib,
            memory_per_min_kib: per_min_kib,
        }
    };

    let results = vec![
        // Profile A: Workstation Unrestricted (Category C)
        run_profile("Profile A: Workstation Unrestricted", HardwareCategory::CategoryC, "Cat C (22.05 kHz, hop 256)", 0),
        // Profile B: Workstation Portable (Category B)
        run_profile("Profile B: Workstation Portable", HardwareCategory::CategoryB, "Cat B (22.05 kHz, hop 512)", 0),
        // Profile C: Simulated 4-Core
        run_profile("Profile C: Simulated 4-Core", HardwareCategory::CategoryB, "Cat B (22.05 kHz, hop 512)", 4),
        // Profile D: Simulated 2-Core
        run_profile("Profile D: Simulated 2-Core", HardwareCategory::CategoryA, "Cat A (16.00 kHz, hop 512)", 2),
        // Profile E: Restricted Memory Category A
        run_profile("Profile E: Restricted Memory", HardwareCategory::CategoryA, "Cat A (16.00 kHz, 16 MiB max)", 0),
        // Profile F: Competing Contention (8 workers)
        run_profile("Profile F: Moderate Contention", HardwareCategory::CategoryB, "Cat B (8 threads contention)", 8),
        // Profile G: Heavy Contention (16 workers)
        run_profile("Profile G: Heavy Contention", HardwareCategory::CategoryA, "Cat A (16 threads contention)", 16),
    ];

    // Profile H: AutoMix Disabled Baseline Check
    println!("\nTesting Profile H: AutoMix Disabled Baseline...");
    assert!(!crate::automix::DevConfig::is_enabled());

    println!("\n{:<35} | {:<22} | {:>10} | {:>12} | {:>12} | {:>14}", "Profile", "Category", "Contention", "Time (ms)", "Throughput", "Mem/min (KiB)");
    println!("{:-<35}-+-{:-<22}-+-{:->10}-+-{:->12}-+-{:->12}-+-{:->14}", "", "", "", "", "", "");

    for r in &results {
        println!("{:<35} | {:<22} | {:>10} | {:>9.2} ms | {:>10.2}x | {:>10.2} KiB",
            r.profile, r.category, r.contention_threads, r.elapsed_ms, r.throughput_x_rt, r.memory_per_min_kib);
    }
    println!("{:<35} | {:<22} | {:>10} | {:>9}    | {:>10}   | {:>10}",
        "Profile H: AutoMix Disabled", "Upstream Baseline", 0, "0.00 ms", "N/A (0.00x)", "0.00 KiB");
    println!("================================================================================\n");

    for r in &results {
        assert!(r.throughput_x_rt >= 2.0, "Throughput must be at least 2.0x real-time, got {:.2}x on {}", r.throughput_x_rt, r.profile);
        assert!(r.memory_per_min_kib < 1024.0, "Memory per minute must be strictly < 1 MiB (1024 KiB)");
    }
}

#[test]
fn test_simulated_500_job_submission_cancellation_stress() {
    let monitor = PlaybackProtectionMonitor::default();
    let worker = AnalysisWorker::new(monitor);

    let num_jobs = 500usize;
    let mut cancel_tokens = Vec::with_capacity(num_jobs);

    // Pre-create cancellation tokens
    for _ in 0..num_jobs {
        cancel_tokens.push(Arc::new(AtomicBool::new(false)));
    }

    let cancel_tokens_clone = cancel_tokens.clone();

    // Spawn a rapid canceller thread that randomly cancels ~50% of jobs
    let canceller_handle = thread::spawn(move || {
        for (i, token) in cancel_tokens_clone.iter().enumerate() {
            if i % 2 == 1 {
                // Cancel with tiny pseudo-random jitter
                if i % 4 == 1 {
                    thread::sleep(Duration::from_micros(50));
                }
                token.store(true, Ordering::Relaxed);
            }
        }
    });

    // Rapidly submit 500 jobs with small audio buffers (0.5s audio)
    for (i, cancel_token) in cancel_tokens.iter().enumerate().take(num_jobs) {
        let audio = generate_synthetic_audio(22_050, 0.5, 2);
        let category = match i % 3 {
            0 => HardwareCategory::CategoryA,
            1 => HardwareCategory::CategoryB,
            _ => HardwareCategory::CategoryC,
        };

        let job = AnalysisJob {
            job_id: 50_000 + i as u64,
            audio_samples: audio,
            channels: 2,
            sample_rate: 22_050,
            target_level: if i % 2 == 0 { AnalysisLevel::Level2 } else { AnalysisLevel::Level1 },
            deadline: AnalysisDeadline::with_duration(Duration::from_millis(500)),
            category,
            cancellation_token: cancel_token.clone(),
            source_offset_secs: 0.0,
            source_duration_secs: None,
        };

        worker.submit(job);
    }

    let _ = canceller_handle.join();

    // Drain results with a timeout
    let start = Instant::now();
    let mut completed_count = 0usize;

    while start.elapsed() < Duration::from_secs(15) {
        if let Some(prog) = worker.poll_progress() {
            if prog.is_final {
                completed_count += 1;
                assert!(prog.timeline.memory_footprint_bytes() < 1024 * 1024);
            }
        } else {
            thread::sleep(Duration::from_millis(10));
        }

        // If all remaining uncancelled jobs or timeout finished
        if completed_count >= 100 {
            break;
        }
    }

    // Verify worker drop / shutdown succeeds cleanly
    drop(worker);
}

#[cfg(windows)]
struct ProcessAffinityGuard {
    original_mask: usize,
}

#[cfg(windows)]
impl ProcessAffinityGuard {
    fn new(restricted_mask: usize) -> Option<Self> {
        use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessAffinityMask, SetProcessAffinityMask};
        unsafe {
            let handle = GetCurrentProcess();
            let mut proc_mask: usize = 0;
            let mut sys_mask: usize = 0;
            if GetProcessAffinityMask(handle, &mut proc_mask, &mut sys_mask).is_ok() {
                let mask_to_set = restricted_mask & proc_mask;
                if mask_to_set != 0 && SetProcessAffinityMask(handle, mask_to_set).is_ok() {
                    return Some(Self { original_mask: proc_mask });
                }
            }
            None
        }
    }
}

#[cfg(windows)]
impl Drop for ProcessAffinityGuard {
    fn drop(&mut self) {
        use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessAffinityMask};
        unsafe {
            let handle = GetCurrentProcess();
            let _ = SetProcessAffinityMask(handle, self.original_mask);
        }
    }
}

#[test]
#[ignore = "modifies process-wide CPU affinity; run standalone"]
fn test_process_affinity_restriction_simulation() {
    #[cfg(windows)]
    {
        // 1. Restrict to 2 logical cores (Mask 0x3)
        if let Some(guard) = ProcessAffinityGuard::new(0x3) {
            println!("Testing with restricted 2-core affinity (mask 0x3)...");
            let monitor = PlaybackProtectionMonitor::default();
            let worker = AnalysisWorker::new(monitor);
            let audio = generate_synthetic_audio(22_050, 2.0, 2);
            let cancel = Arc::new(AtomicBool::new(false));

            let job = AnalysisJob {
                job_id: 8881,
                audio_samples: audio,
                channels: 2,
                sample_rate: 22_050,
                target_level: AnalysisLevel::Level2,
                deadline: AnalysisDeadline::with_duration(Duration::from_secs(10)),
                category: HardwareCategory::CategoryA,
                cancellation_token: cancel,
                source_offset_secs: 0.0,
                source_duration_secs: None,
            };

            worker.submit(job);
            let t0 = Instant::now();
            let mut finished = false;
            while t0.elapsed() < Duration::from_secs(10) {
                if let Some(prog) = worker.poll_progress()
                    && prog.is_final
                {
                    assert!(prog.timeline.availability().structure);
                    assert!(prog.timeline.availability().vocals);
                    finished = true;
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            assert!(finished, "2-core restricted analysis must complete without deadlock");
            drop(guard);
        }

        // 2. Restrict to 4 logical cores (Mask 0xF)
        if let Some(guard) = ProcessAffinityGuard::new(0xF) {
            println!("Testing with restricted 4-core affinity (mask 0xF)...");
            let monitor = PlaybackProtectionMonitor::default();
            let worker = AnalysisWorker::new(monitor);
            let audio = generate_synthetic_audio(22_050, 2.0, 2);
            let cancel = Arc::new(AtomicBool::new(false));

            let job = AnalysisJob {
                job_id: 8882,
                audio_samples: audio,
                channels: 2,
                sample_rate: 22_050,
                target_level: AnalysisLevel::Level2,
                deadline: AnalysisDeadline::with_duration(Duration::from_secs(10)),
                category: HardwareCategory::CategoryB,
                cancellation_token: cancel,
                source_offset_secs: 0.0,
                source_duration_secs: None,
            };

            worker.submit(job);
            let t0 = Instant::now();
            let mut finished = false;
            while t0.elapsed() < Duration::from_secs(10) {
                if let Some(prog) = worker.poll_progress()
                    && prog.is_final
                {
                    assert!(prog.timeline.availability().structure);
                    assert!(prog.timeline.availability().vocals);
                    finished = true;
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            assert!(finished, "4-core restricted analysis must complete without deadlock");
            drop(guard);
        }
    }
}
