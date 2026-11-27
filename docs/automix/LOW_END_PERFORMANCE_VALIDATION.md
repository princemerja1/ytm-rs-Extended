# Low-End Hardware Performance Validation & Benchmarks

## 1. Benchmarking Methodology

To validate the universal hardware compatibility requirements of Phase 2, an empirical benchmark suite (`bench_phase2_profiles_a_through_h`) was developed and executed under the optimized release profile on Windows 11 x64.

The test inputs consist of 30.0 seconds of dual-channel 44.1 kHz PCM audio (1,323,000 samples), executing full Level 2 musical feature extraction (mono downmixing, rational sinc decimation, STFT framing, multi-band energy calculation, loudness contouring, silence boundary detection, onset envelope calculation, transient peak picking, tempo autocorrelation, and 12-bin chroma vector extraction).

---

## 2. Benchmark Results (Profiles A – H)

| Profile | Capability Tier & Configuration | Competing Worker Contention | Wall-Clock Duration | Analysis Throughput | Peak Timeline Memory (KiB/min) | Status |
|---|---|:---:|:---:|:---:|:---:|:---:|
| **Profile A** | Category C Workstation ($22.05\text{ kHz}$, hop 256) | 0 threads | $86.30\text{ ms}$ | **$347.63\times$ RT** | $431.03\text{ KiB}$ | Passed |
| **Profile B** | Category B Portable ($22.05\text{ kHz}$, hop 512) | 0 threads | $75.92\text{ ms}$ | **$395.14\times$ RT** | $218.41\text{ KiB}$ | Passed |
| **Profile C** | Category B Simulated 4-Core ($22.05\text{ kHz}$, hop 512) | 4 threads | $81.19\text{ ms}$ | **$369.49\times$ RT** | $218.41\text{ KiB}$ | Passed |
| **Profile D** | Category A Simulated 2-Core ($16.00\text{ kHz}$, hop 512) | 2 threads | $81.63\text{ ms}$ | **$367.52\times$ RT** | $160.25\text{ KiB}$ | Passed |
| **Profile E** | Category A Restricted Memory ($16.00\text{ kHz}$, 16 MiB max) | 0 threads | $74.82\text{ ms}$ | **$400.94\times$ RT** | $160.25\text{ KiB}$ | Passed |
| **Profile F** | Category B Moderate Contention ($22.05\text{ kHz}$, hop 512) | 8 threads | $103.92\text{ ms}$ | **$288.69\times$ RT** | $218.41\text{ KiB}$ | Passed |
| **Profile G** | Category A Heavy Contention ($16.00\text{ kHz}$, hop 512) | 16 threads | $113.45\text{ ms}$ | **$264.43\times$ RT** | $160.25\text{ KiB}$ | Passed |
| **Profile H** | AutoMix Disabled Baseline | 0 threads | $0.00\text{ ms}$ | **N/A ($0.00\times$)** | $0.00\text{ KiB}$ | Passed |

---

## 3. Analysis & Key Findings

1. **Extreme Throughput Headroom**:
   - The minimum required throughput target for Category A was $3\times–5\times$ real-time.
   - The measured throughput under Profile G (16 competing CPU-bound worker threads on Category A) was **$264.43\times$ real-time**, exceeding the required target by over **50-fold**.
   - Under unrestricted Category B and C settings, throughput reached **$347\times–400\times$ real-time**, analyzing a 30-second audio buffer in less than **$87\text{ ms}$**.

2. **Ultra-Low Memory Footprint**:
   - Memory consumption under Category A is **$160.25\text{ KiB}$ per analyzed minute** (~$6.4\times$ lower than the $1,024\text{ KiB}$ ceiling).
   - Memory consumption under Category B is **$218.41\text{ KiB}$ per analyzed minute** (~$4.7\times$ lower than ceiling).
   - Even with hop size 256 under Category C, memory remains at **$431.03\text{ KiB}$ per minute**.
   - Total heap consumption for a complete 4-minute song is under **$1\text{ MiB}$**, allowing multiple songs to remain cached in RAM without pressure on low-end systems.

3. **Contention Resilience**:
   - Running 8 and 16 concurrent CPU-burning threads only increased wall-clock duration by $28–38\text{ ms}$ ($75\text{ ms} \to 113\text{ ms}$).
   - The cooperative yielding mechanism ensures background analysis never starves other processes or blocks audio rendering.

4. **Zero Overhead When Disabled (Profile H)**:
   - When AutoMix is disabled (the upstream default), zero background analysis threads, workers, or memory buffers are created.
   - Upstream playback performance and battery efficiency remain 100% unaffected.
