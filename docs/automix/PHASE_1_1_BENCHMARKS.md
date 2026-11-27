# YTM-RS Extended — Phase 1.1 Performance & Benchmark Report

**Document ID:** `DOC-BENCH-1.1`  
**Status:** `VERIFIED / EMPIRICAL EXECUTION`  
**Hardware Target:** Intel Core i9-14900HX (24 Cores / 32 Threads), 16 GB DDR5 RAM, Windows 11 x64  
**Date:** November 2026  

---

## 1. Test Environment & Methodology

Benchmarks were executed in Release mode with compiler optimization flags:
```powershell
$env:CARGO_PROFILE_RELEASE_LTO = "off"
$env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "16"
cargo test --release --locked automix::validation_tests::bench_phase1_1_comparable_suite -- --ignored --nocapture
```

Audio parameters:
- Internal block size: **256 audio frames** (stereo, $f_s = 48,000\text{ Hz}$).
- Real-time block deadline: $\frac{256}{48000} \times 10^6 = \mathbf{5333.33\ \mu\text{s}}$ ($5.33\text{ ms}$).
- Iteration length per test: **2,000 blocks** ($10.66\text{ seconds}$ of audio per run).

---

## 2. Tested Configurations

1. **Config A (Baseline Upstream Single-Deck):** Single active deck playing into the audio pipeline without dual-deck infrastructure.
2. **Config B (Dual-Deck Idle / Single Playing):** Dual-deck mixer active with Deck A playing and Deck B initialized/idle (standard playback between transitions).
3. **Config C (Dual-Deck Active Mixing 48 kHz):** Dual-deck mixer actively crossfading Deck A and Deck B with EqualPower gain curves and downstream limiter.
4. **Config D (Dual-Deck Resampling + Active Mixing):** Deck A running 48-zero Kaiser sinc resampling ($44.1 \to 48.0\text{ kHz}$) while Deck B runs at $48.0\text{ kHz}$ with active crossfade mixing and limiter.

---

## 3. Four-Level CPU Contention Profiles

To evaluate performance under intense real-world workstation multitasking (compilation, Blender rendering, Unreal Engine, gaming):
- **Contention Level 1 (None):** Dedicated CPU cores without external background load.
- **Contention Level 2 (Moderate):** 4 active worker threads executing continuous transcendental floating-point arithmetic.
- **Contention Level 3 (Heavy):** 16 parallel worker threads saturating performance and efficiency cores.
- **Contention Level 4 (Burst Spikes):** 8 worker threads alternating between cyclic sleep and bursts of intensive computation to stress Windows thread scheduler preemption.

---

## 4. Empirical Benchmark Results

### 4.1 Contention Level 1: Clean Baseline (No External Load)
| Configuration | Mean ($\mu\text{s}$) | p95 ($\mu\text{s}$) | p99 ($\mu\text{s}$) | Max ($\mu\text{s}$) | CPU Load (%) | Headroom Factor |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Config A (Baseline 1-Deck)** | $1.4\ \mu\text{s}$ | $1\ \mu\text{s}$ | $1\ \mu\text{s}$ | $33\ \mu\text{s}$ | $0.03\%$ | $3809\times$ |
| **Config B (Dual-Deck Idle)** | $1.3\ \mu\text{s}$ | $1\ \mu\text{s}$ | $1\ \mu\text{s}$ | $6\ \mu\text{s}$ | $0.03\%$ | $4102\times$ |
| **Config C (Dual Mix 48k)** | $3.7\ \mu\text{s}$ | $5\ \mu\text{s}$ | $5\ \mu\text{s}$ | $253\ \mu\text{s}$ | $0.07\%$ | $1441\times$ |
| **Config D (Dual Mix Resample)** | $3.6\ \mu\text{s}$ | $4\ \mu\text{s}$ | $5\ \mu\text{s}$ | $13\ \mu\text{s}$ | $0.07\%$ | $1481\times$ |

### 4.2 Contention Level 2: Moderate Contention (4 Worker Threads)
| Configuration | Mean ($\mu\text{s}$) | p95 ($\mu\text{s}$) | p99 ($\mu\text{s}$) | Max ($\mu\text{s}$) | CPU Load (%) | Headroom Factor |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Config A (Baseline 1-Deck)** | $1.2\ \mu\text{s}$ | $1\ \mu\text{s}$ | $1\ \mu\text{s}$ | $4\ \mu\text{s}$ | $0.02\%$ | $4444\times$ |
| **Config B (Dual-Deck Idle)** | $1.3\ \mu\text{s}$ | $1\ \mu\text{s}$ | $2\ \mu\text{s}$ | $40\ \mu\text{s}$ | $0.02\%$ | $4102\times$ |
| **Config C (Dual Mix 48k)** | $4.2\ \mu\text{s}$ | $7\ \mu\text{s}$ | $7\ \mu\text{s}$ | $106\ \mu\text{s}$ | $0.08\%$ | $1270\times$ |
| **Config D (Dual Mix Resample)** | $5.0\ \mu\text{s}$ | $6\ \mu\text{s}$ | $7\ \mu\text{s}$ | $69\ \mu\text{s}$ | $0.09\%$ | $1066\times$ |

### 4.3 Contention Level 3: Heavy Contention (16 Saturating Worker Threads)
| Configuration | Mean ($\mu\text{s}$) | p95 ($\mu\text{s}$) | p99 ($\mu\text{s}$) | Max ($\mu\text{s}$) | CPU Load (%) | Headroom Factor |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Config A (Baseline 1-Deck)** | $2.5\ \mu\text{s}$ | $2\ \mu\text{s}$ | $3\ \mu\text{s}$ | $115\ \mu\text{s}$ | $0.05\%$ | $2133\times$ |
| **Config B (Dual-Deck Idle)** | $3.0\ \mu\text{s}$ | $3\ \mu\text{s}$ | $4\ \mu\text{s}$ | $229\ \mu\text{s}$ | $0.06\%$ | $1777\times$ |
| **Config C (Dual Mix 48k)** | $8.7\ \mu\text{s}$ | $13\ \mu\text{s}$ | $14\ \mu\text{s}$ | $100\ \mu\text{s}$ | $0.16\%$ | $613\times$ |
| **Config D (Dual Mix Resample)** | $10.6\ \mu\text{s}$ | $13\ \mu\text{s}$ | $15\ \mu\text{s}$ | $111\ \mu\text{s}$ | $0.20\%$ | $503\times$ |

### 4.4 Contention Level 4: Burst Spikes (8 Rapid Bursting Threads)
| Configuration | Mean ($\mu\text{s}$) | p95 ($\mu\text{s}$) | p99 ($\mu\text{s}$) | Max ($\mu\text{s}$) | CPU Load (%) | Headroom Factor |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| **Config A (Baseline 1-Deck)** | $1.9\ \mu\text{s}$ | $2\ \mu\text{s}$ | $2\ \mu\text{s}$ | $19\ \mu\text{s}$ | $0.04\%$ | $2807\times$ |
| **Config B (Dual-Deck Idle)** | $1.9\ \mu\text{s}$ | $2\ \mu\text{s}$ | $2\ \mu\text{s}$ | $7\ \mu\text{s}$ | $0.04\%$ | $2807\times$ |
| **Config C (Dual Mix 48k)** | $4.9\ \mu\text{s}$ | $6\ \mu\text{s}$ | $7\ \mu\text{s}$ | $22\ \mu\text{s}$ | $0.09\%$ | $1088\times$ |
| **Config D (Dual Mix Resample)** | $4.9\ \mu\text{s}$ | $8\ \mu\text{s}$ | $10\ \mu\text{s}$ | $26\ \mu\text{s}$ | $0.09\%$ | $1088\times$ |

---

## 5. Key Findings & Performance Analysis

1. **Zero Observable Idle Overhead:**
   Comparing Config A (Upstream Single Deck) and Config B (Dual-Deck Idle), the mean render duration is identical within measurement noise ($1.4\ \mu\text{s}$ vs $1.3\ \mu\text{s}$, $0.03\%$ CPU). Having the second deck armed in an idle state imposes no CPU penalty.
2. **Negligible Active Mixing Overhead:**
   Under active crossfading between two audio streams (Config C), the mean block rendering time increases by only $\sim 2.3\ \mu\text{s}$ ($3.7\ \mu\text{s}$ total), consuming less than $0.08\%$ of a single CPU core.
3. **Resampler Efficiency:**
   The 48-zero Kaiser sinc filter (Config D) runs in $\sim 3.6\ \mu\text{s}$ mean in clean state and $\sim 10.6\ \mu\text{s}$ under maximum 16-thread CPU contention. At $10.6\ \mu\text{s}$, it uses only **$0.20\%$** of the available $5333\ \mu\text{s}$ block deadline.
4. **Safety Margin Against Buffer Underrun:**
   Even in the worst-case observed spike across all tests ($253\ \mu\text{s}$ during thread preemption), the audio callback finished in $< 5\%$ of the $5.33\text{ ms}$ real-time budget, providing a **$21\times$ safety margin** against audio dropouts.
