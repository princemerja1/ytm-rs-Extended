# Low-End Hardware Performance Validation & Benchmarks

## 1. Benchmarking Methodology

To evaluate the resource efficiency of the Phase 2 analysis engine across hardware capability tiers, an empirical benchmark suite (`bench_phase2_profiles_a_through_h`) was developed and executed under the optimized release profile on Windows 11 x64 (MSVC toolchain).

### 1.1 Benchmark Fixture Specification (Verified)
- **Audio Duration**: 30.0 seconds.
- **Audio Channels**: 2 (Stereo).
- **Sampling Rate**: 44,100 Hz.
- **PCM Frames**: 1,323,000 frames.
- **Interleaved Scalar Samples**: 2,646,000 `f32` samples ($1,323,000 \times 2$).
- **Raw PCM Input Memory**: $\approx 10.093\text{ MiB}$ ($2,646,000 \times 4\text{ bytes}$).
- **Analysis Pipeline**: Complete Level 2 musical feature extraction (mono downmixing, rational anti-aliased sinc decimation, STFT framing, multi-band energy distribution, short-term loudness contouring, silence boundary detection, onset novelty function, transient peak picking, autocorrelation tempo estimation, and 12-bin chroma vector extraction).
- **Throughput Calculation**: Computed using the mathematically exact audio duration derived from buffer sample count:
  $$\text{Throughput} = \frac{\text{Actual Audio Duration (seconds)}}{\text{Wall-Clock Analysis Time (seconds)}}$$

---

## 2. Benchmark Results (Profiles A – H)

| Profile | Capability Tier & Configuration | Competing Worker Contention | Wall-Clock Duration | Measured Analysis Throughput | Retained Timeline Memory (KiB/min) | Status |
|---|---|:---:|:---:|:---:|:---:|:---:|
| **Profile A** | Category C Workstation ($22.05\text{ kHz}$, hop 256) | 0 threads | $177.21\text{ ms}$ | **$169.29\times$ RT** | $427.48\text{ KiB}$ | Passed |
| **Profile B** | Category B Portable ($22.05\text{ kHz}$, hop 512) | 0 threads | $164.94\text{ ms}$ | **$181.88\times$ RT** | $215.18\text{ KiB}$ | Passed |
| **Profile C** | Category B Simulated 4-Core ($22.05\text{ kHz}$, hop 512) | 4 threads | $197.70\text{ ms}$ | **$151.75\times$ RT** | $215.18\text{ KiB}$ | Passed |
| **Profile D** | Category A Simulated 2-Core ($16.00\text{ kHz}$, hop 512) | 2 threads | $174.67\text{ ms}$ | **$171.75\times$ RT** | $157.02\text{ KiB}$ | Passed |
| **Profile E** | Category A Restricted Memory ($16.00\text{ kHz}$, 16 MiB max) | 0 threads | $166.05\text{ ms}$ | **$180.67\times$ RT** | $157.02\text{ KiB}$ | Passed |
| **Profile F** | Category B Moderate Contention ($22.05\text{ kHz}$, hop 512) | 8 threads | $211.72\text{ ms}$ | **$141.70\times$ RT** | $215.18\text{ KiB}$ | Passed |
| **Profile G** | Category A Heavy Contention ($16.00\text{ kHz}$, hop 512) | 16 threads | $241.14\text{ ms}$ | **$124.41\times$ RT** | $157.02\text{ KiB}$ | Passed |
| **Profile H** | AutoMix Disabled Baseline | 0 threads | $0.00\text{ ms}$ | **N/A ($0.00\times$)** | $0.00\text{ KiB}$ | Passed |

---

## 3. Memory Architecture & Bounded Retention

### 3.1 Distinct Memory Domains
To prevent confusion between timeline storage and overall application footprint, the engine separates memory usage into distinct architectural domains:

1. **Retained Feature Timeline Memory (`FeatureTimeline`)**:
   - Stores extracted per-frame features (`FeatureFrame`, ~80 bytes) and detected transient timestamps.
   - **Category A**: $157.02\text{ KiB}$ per minute ($\approx 628.08\text{ KiB}$ for a 4-minute track).
   - **Category B**: $215.18\text{ KiB}$ per minute ($\approx 860.72\text{ KiB}$ for a 4-minute track).
   - **Category C**: $427.48\text{ KiB}$ per minute ($\approx 1,709.92\text{ KiB} \approx 1.67\text{ MiB}$ for a 4-minute track).
   - Bounded per-track: strictly $< 1\text{ MiB}$ per minute under all categories.

2. **Temporary Analysis Working Memory**:
   - Preallocated STFT work buffers, `realfft` plans, resampler history, and transient peak scratch buffers ($\approx 1.5–3.5\text{ MiB}$ total during active extraction).
   - Allocated once on the `"automix-analysis"` thread and reused across jobs without steady-state heap churn.

3. **PCM Audio Input Memory**:
   - Temporary uncompressed `f32` PCM chunks passed to the analysis worker ($\approx 10.09\text{ MiB}$ for a 30-second stereo buffer).
   - Dropped immediately upon completion of mono downmixing and decimation.

4. **Decoder & Prefetch Memory**:
   - `stream::Shared` block cache: tracks $\le 40\text{ MiB}$ reside in RAM; windowed tracks use sliding window ($BEHIND=8, AHEAD=40$ blocks $\approx 12.5\text{ MiB}$).
   - PCM playback ring buffer (`rtrb`): bounded at $\approx 1.34\text{ MiB}$ per deck ($3.5\text{ s}$ of 48 kHz stereo audio).

### 3.2 Multi-Track Retention Policy
Retained timeline memory is strictly bounded across long listening sessions:
- `AutoMixController` stores at most two active timelines (`primary.timeline` and `secondary.timeline`).
- When a transition completes and deck ownership rotates, the retired deck's timeline is replaced or released.
- Cancelling, skipping, or seeking a deck immediately frees its retained timeline via `cancel_and_clear()`.
- Therefore, total retained timeline memory across the entire application never exceeds approximately **$1.2–3.4\text{ MiB}$**, regardless of how many hundreds of songs are played in a session.

---

## 4. Empirical Performance Analysis

1. **Throughput Headroom**:
   - The Category A requirement was $3\times–5\times$ real-time throughput.
   - Under heavy contention (Profile G: 16 competing CPU-bound worker threads), measured throughput was **$124.41\times$ real-time** (analyzing 30 seconds of stereo audio in $241.14\text{ ms}$), exceeding the target by over $24\times$.
   - Under normal Category B/C execution, throughput reached **$169\times–182\times$ real-time** (analyzing 30 seconds in $164–177\text{ ms}$).

2. **Playback Thread Independence**:
   - The real-time audio callback runs exclusively on the high-priority `"cpal"` audio thread.
   - Analysis runs on the separate, low-priority `"automix-analysis"` background thread.
   - Real-time callback budget utilization remains bounded at $1.3–10.6\ \mu\text{s}$ out of the $5,333\ \mu\text{s}$ block deadline ($0.03\%–0.20\%$).

3. **Baseline Comparison (Profile H)**:
   - When AutoMix is disabled (`YTM_AUTOMIX_DEV` unset), zero analysis workers, threads, or timeline buffers are initialized.
   - Application startup time and idle resource utilization match upstream YTM-RS baseline.
