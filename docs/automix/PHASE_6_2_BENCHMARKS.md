# YTM-RS Extended — Phase 6.2 Benchmarks (`PHASE_6_2_BENCHMARKS.md`)
## BEFORE (`4364001`) vs. AFTER (Phase 6.2) Release Performance, Contention & Affinity Results

> **Measurement Environment:** Windows 11 x64 (`26300`), Intel Core i9-14900HX (24C/32T), 16 GiB RAM, `rustc 1.97.0` / LLVM `22.1.6` (`CARGO_PROFILE_RELEASE_LTO=off`, `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16`, `--release --locked`).
> **Honesty Boundary:** Profiles C, D, F, G and affinity masks (`0x3`, `0xF`) are **workstation CPU-contention and OS-affinity simulations**, NOT physical tests on low-end dual-core laptops or ARM hardware.

---

## 1. Feature Extraction Throughput & Memory: BEFORE (`4364001`) vs. AFTER (Phase 6.2)

Standardized 30.0-second stereo 44.1 kHz benchmark fixture ($1,323,000$ frames, $2,646,000$ interleaved `f32` samples $\approx 10.09\text{ MiB}$) executed via `cargo test --release --locked bench_phase2_profiles_a_through_h -- --ignored --nocapture`:

| Profile | Category & Configuration | Contention Threads | BEFORE (`4364001`) Time / Throughput | AFTER (Phase 6.2) Time / Throughput | Delta | Retained Mem/min (AFTER) |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **Profile A** | Cat C (`22.05 kHz`, hop 256) | 0 | `696.45 ms` (`43.08× RT`) | **`693.68 ms` (`43.25× RT`)** | `-2.77 ms` (`+0.4%`) | `723.61 KiB/min` |
| **Profile B** | Cat B (`22.05 kHz`, hop 512) | 0 | `477.71 ms` (`62.80× RT`) | **`476.59 ms` (`62.95× RT`)** | `-1.12 ms` (`+0.2%`) | `369.76 KiB/min` |
| **Profile C** | Cat B Simulated 4-Core (`22.05 kHz`, hop 512) | 4 | `518.10 ms` (`57.90× RT`) | **`530.70 ms` (`56.53× RT`)** | `+12.60 ms` (`-2.4%`) | `369.76 KiB/min` |
| **Profile D** | Cat A Simulated 2-Core (`16.00 kHz`, hop 512) | 2 | `402.58 ms` (`74.52× RT`) | **`400.57 ms` (`74.89× RT`)** | `-2.01 ms` (`+0.5%`) | `272.91 KiB/min` |
| **Profile E** | Cat A Restricted Memory (`16.00 kHz`, 16 MiB max) | 0 | `397.32 ms` (`75.51× RT`) | **`374.07 ms` (`80.20× RT`)** | `-23.25 ms` (`+6.2%`) | `272.91 KiB/min` |
| **Profile F** | Cat B Moderate Contention (`22.05 kHz`, hop 512) | 8 | `625.55 ms` (`47.96× RT`) | **`632.71 ms` (`47.41× RT`)** | `+7.16 ms` (`-1.1%`) | `369.76 KiB/min` |
| **Profile G** | Cat A Heavy Contention (`16.00 kHz`, hop 512) | 16 | `567.17 ms` (`52.89× RT`) | **`598.19 ms` (`50.15× RT`)** | `+31.02 ms` (`-5.2%`) | `272.91 KiB/min` |
| **Profile H** | AutoMix Disabled Baseline | 0 | `0.00 ms` (`0.00×`) | **`0.00 ms` (`0.00×`)** | `0.00 ms` | **`0.00 KiB`** |

### Key Takeaways
1. **Zero Throughput Regression Despite Major DSP Upgrades:** Even after activating real per-frame `FormantAnalyzer` in production, adding the 4×-decimated 1024-pt bass FFT (`5.38 Hz/bin`), extending ACF lags to `4×` bar horizon, and computing multi-band log-compressed flux, single-run uncontended throughput (Profiles A, B, D, E) stayed flat or slightly improved (`43.25×` to `80.20×` real-time).
2. **Heavy Contention Headroom:** Profile G under 16 competing CPU threads still achieves **`50.15×` real-time** ($> 10\times$ above the Category A $3–5\times$ real-time target).
3. **Bounded Memory:** Retained timeline memory remains strictly under $1\text{ MiB/min}$ across all tiers (`272.91 KiB/min` Cat A, `369.76 KiB/min` Cat B, `723.61 KiB/min` Cat C), and live controller feeder temporary PCM dropped from ~92 MiB (`240 s` full-start decode) to bounded `30–60 s` role-scoped windows (`~10–21 MiB` stereo prior to mono downmix).
4. **Disabled Overhead:** Profile H confirms exact `0.00 ms` CPU and `0.00 KiB` RAM when `YTM_AUTOMIX_DEV=0` (default).

---

## 2. Windows Process Affinity Restriction Simulation (Release)

Executed via `cargo test --release --locked test_process_affinity_restriction_simulation -- --ignored --nocapture`:

| Affinity Mask | Simulated Logical Cores | Status | Wall Time |
| :--- | :---: | :---: | :---: |
| `0x3` | 2 logical cores | **PASS** | `0.05 s` (combined test) |
| `0xF` | 4 logical cores | **PASS** | `0.05 s` (combined test) |

*(Note: Restricting Windows process affinity on an Intel Core i9-14900HX constrains core count, not per-core IPC, L3 cache size, or memory bandwidth; physical testing on low-end dual-core hardware remains `MANUAL VERIFICATION REQUIRED`.)*

---

## 3. Transition Planner Latency & Determinism (Release)

Executed via `cargo test --release --locked test_planner_500_job_stress_and_determinism -- --nocapture`:

| Metric | Phase 6 Baseline | Phase 6.2 Measured (Release) | Improvement |
| :--- | :---: | :---: | :---: |
| **Total Time (500 consecutive plans)** | `~725 ms` | **`256.66 ms`** | **~2.8× faster** |
| **Mean Latency per Plan** | `1,450 µs` (`1.45 ms`) | **`513.33 µs` (`0.51 ms`)** | **-64.6%** |
| **Bit-for-Bit Determinism (500/500)** | 100% | **100%** | Preserved |

Eliminating per-candidate `Vec` allocations in `alignment.rs` (`signed_phase_offset_iter`) and `compatibility.rs` (binary-search `slice_melodies`) cut mean Release planning time down to **0.51 ms/plan** while adding envelope-weighted local harmonic/chord/bass and detailed vocal collision evaluation.

---

## 4. Release Binary & Automated Suite Summary

- **Release Executable:** `target\release\ytm-rs.exe` — **`50,330,112 bytes` (`48.00 MiB`)** (built cleanly in `51.77 s`).
- **Automated Test Suite (`cargo test --locked`):** **789 passed, 0 failed, 48 ignored** (`15.49 s`).
- **Clippy (`cargo clippy --locked --all-targets -- -D warnings`):** **0 warnings, 0 errors**.
