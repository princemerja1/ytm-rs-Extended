# Phase 3 Constrained-Resource Benchmarks Report

## 1. Benchmark Execution Environment

- **Host Hardware**: Intel Core i9-14900HX (24 cores / 32 threads, up to 5.8 GHz), 16 GB DDR5 RAM, RTX 4070 Laptop GPU.
- **Operating System**: Windows 11 Home 64-bit (Build 26100).
- **Rust Toolchain**: `rustc 1.97.0` (MSVC x86_64-pc-windows-msvc).
- **Release Settings**: Optimized release profile (`opt-level = 3`, `codegen-units = 16`, `lto = off`).
- **Benchmark Fixture**: Mathematically calibrated 30.0-second stereo audio buffer at 44.1 kHz ($1,323,000$ PCM frames, $2,646,000$ `f32` scalar samples, $\approx 10.093\text{ MiB}$ raw PCM memory).
- **Analysis Scope**: Complete Level 2 musical analysis including rational sinc downsampling, STFT processing, multi-band energy distribution, onset novelty envelope, transient peak picking, autocorrelation tempo estimation, 12-semitone chroma vector extraction, AND Phase 3 native rhythmic intelligence (multi-band periodicity comb filterbank, Ellis DP beat tracking, meter hypothesis evaluation, downbeat phase tracking, tempo mapping, and phrase candidate grouping).

---

## 2. Empirical Benchmark Results (Profiles A through H)

| Profile | Capability Tier & Configuration | Background Worker Contention | Wall-Clock Time | Measured Analysis Throughput | Retained Timeline Memory | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **Profile A** | Category C Workstation ($22.05\text{ kHz}$, hop 256) | 0 threads | $161.92\text{ ms}$ | **$185.27\times$ RT** | $435.91\text{ KiB/min}$ | **PASSED** |
| **Profile B** | Category B Portable ($22.05\text{ kHz}$, hop 512) | 0 threads | $152.04\text{ ms}$ | **$197.32\times$ RT** | $224.37\text{ KiB/min}$ | **PASSED** |
| **Profile C** | Category B Simulated 4-Core ($22.05\text{ kHz}$, hop 512) | 4 threads | $166.50\text{ ms}$ | **$180.18\times$ RT** | $224.37\text{ KiB/min}$ | **PASSED** |
| **Profile D** | Category A Simulated 2-Core ($16.00\text{ kHz}$, hop 512) | 2 threads | $153.67\text{ ms}$ | **$195.22\times$ RT** | $165.46\text{ KiB/min}$ | **PASSED** |
| **Profile E** | Category A Restricted Memory ($16.00\text{ kHz}$, 16 MiB max) | 0 threads | $147.68\text{ ms}$ | **$203.14\times$ RT** | $165.46\text{ KiB/min}$ | **PASSED** |
| **Profile F** | Category B Moderate Contention ($22.05\text{ kHz}$, hop 512) | 8 threads | $194.27\text{ ms}$ | **$154.42\times$ RT** | $224.37\text{ KiB/min}$ | **PASSED** |
| **Profile G** | Category A Heavy Contention ($16.00\text{ kHz}$, hop 512) | 16 threads | $212.90\text{ ms}$ | **$140.91\times$ RT** | $165.46\text{ KiB/min}$ | **PASSED** |
| **Profile H** | AutoMix Disabled Baseline | 0 threads | $0.00\text{ ms}$ | **N/A ($0.00\times$)** | $0.00\text{ KiB}$ | **PASSED** |

---

## 3. Analysis of Performance & Resource Footprint

### 3.1 Throughput Headroom
- Under extreme 16-thread background CPU contention on Category A (Profile G), analysis throughput is **$140.91\times$ real-time**.
- A full 4-minute track is analyzed in **$1.70\text{ seconds}$** of background CPU time.
- The throughput requirement of $\ge 2.0\times$ real-time is exceeded by **$70.4\times$**.

### 3.2 Memory Boundedness
- Rhythmic data structures (`BeatEvent`, `DownbeatEvent`, `PhraseCandidate`, `TempoSegment`) introduce negligible storage overhead:
  - Category A: $165.46\text{ KiB/min}$ ($\approx 661.84\text{ KiB}$ for a 4-minute track).
  - Category B: $224.37\text{ KiB/min}$ ($\approx 897.48\text{ KiB}$ for a 4-minute track).
  - Category C: $435.91\text{ KiB/min}$ ($\approx 1.70\text{ MiB}$ for a 4-minute track).
- All profiles remain well below the strict $1.0\text{ MiB}$ per analyzed minute ceiling (Category A consumes $< 17\%$ of the budget).

### 3.3 Comparison with Phase 2 Baseline
| Metric | Phase 2 Baseline | Phase 3 (with Native Rhythm) | Delta |
| :--- | :---: | :---: | :---: |
| **Profile A Time** | $177.21\text{ ms}$ | $161.92\text{ ms}$ | $-15.29\text{ ms}$ (faster) |
| **Profile B Time** | $164.94\text{ ms}$ | $152.04\text{ ms}$ | $-12.90\text{ ms}$ (faster) |
| **Profile G Time** | $241.14\text{ ms}$ | $212.90\text{ ms}$ | $-28.24\text{ ms}$ (faster) |
| **Category A Mem/min** | $157.02\text{ KiB}$ | $165.46\text{ KiB}$ | $+8.44\text{ KiB}$ |
| **Category B Mem/min** | $215.18\text{ KiB}$ | $224.37\text{ KiB}$ | $+9.19\text{ KiB}$ |
| **Category C Mem/min** | $427.48\text{ KiB}$ | $435.91\text{ KiB}$ | $+8.43\text{ KiB}$ |
