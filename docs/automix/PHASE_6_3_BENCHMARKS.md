# YTM-RS Extended — Phase 6.3 Release Benchmarks (`PHASE_6_3_BENCHMARKS.md`)

> **Benchmark Runner:** Agent 10 / Lead Orchestrator  
> **Hardware:** ASUS ROG Strix G16 (`G614JIR`), Intel Core i9-14900HX (24C/32T), 16 GiB DDR5-5600, Windows 11 x64 (`26300`)  
> **Build Profile:** Release (`opt-level=3`, `strip=symbols`, `CARGO_PROFILE_RELEASE_LTO=off`, `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=32`, `rustc 1.97.0` / LLVM `22.1.6`)  
> **Comparison Anchor:** Phase 6.2 Verified Baseline (`b06d6e4`) vs Phase 6.3 Final (after Wave 6 adversarial repairs)  
> **Note on Physical Low-End Hardware:** Profiles C–G and OS affinity (`0x3` / `0xF`) are simulated on the development workstation; testing on physical dual/quad-core Category A/B laptops remains **`MANUAL VERIFICATION REQUIRED`**.

---

## 1. Feature Extraction Throughput & Memory (30.0 s Stereo Fixture, Profiles A – H)

| Profile | Category / Contention | Phase 6.2 (`b06d6e4`) Time / RT | Phase 6.3 Time / RT | Phase 6.2 Mem/min | Phase 6.3 Mem/min | Delta |
|---|---|---|---|---|---|---|
| **Profile A** | Cat C (`22.05 kHz`, hop 256, 0 cont) | `693.68 ms` (`43.25× RT`) | **`650.44 ms` (`46.12× RT`)** | `723.61 KiB` | **`730.34 KiB`** | `-6.2%` time, `+6.73 KiB/min` |
| **Profile B** | Cat B (`22.05 kHz`, hop 512, 0 cont) | `476.59 ms` (`62.95× RT`) | **`470.33 ms` (`63.78× RT`)** | `369.76 KiB` | **`376.49 KiB`** | `-1.3%` time, `+6.73 KiB/min` |
| **Profile C** | Cat B (Sim 4-Core, 4 threads cont) | `541.80 ms` (`55.37× RT`) | **`493.32 ms` (`60.81× RT`)** | `369.76 KiB` | **`376.49 KiB`** | `-8.9%` time, `+6.73 KiB/min` |
| **Profile D** | Cat A (Sim 2-Core, 2 threads cont) | `400.57 ms` (`74.89× RT`) | **`404.34 ms` (`74.20× RT`)** | `272.91 KiB` | **`279.63 KiB`** | `+0.9%` time, `+6.72 KiB/min` |
| **Profile E** | Cat A (16 MiB max, 0 cont) | `374.07 ms` (`80.20× RT`) | **`384.02 ms` (`78.12× RT`)** | `272.91 KiB` | **`279.63 KiB`** | `+2.7%` time, `+6.72 KiB/min` |
| **Profile F** | Cat B (8 threads contention) | `624.11 ms` (`48.07× RT`) | **`603.85 ms` (`49.68× RT`)** | `369.76 KiB` | **`376.49 KiB`** | `-3.2%` time, `+6.73 KiB/min` |
| **Profile G** | Cat A (16 threads contention) | `598.19 ms` (`50.15× RT`) | **`589.36 ms` (`50.90× RT`)** | `272.91 KiB` | **`279.63 KiB`** | `-1.5%` time, `+6.72 KiB/min` |
| **Profile H** | **AutoMix Disabled (Upstream)** | **`0.00 ms` (`0.00 KiB`)** | **`0.00 ms` (`0.00 KiB`)** | `0.00 KiB` | **`0.00 KiB`** | **Exact zero overhead** |

All profiles strictly exceed the `>= 2.0× RT` worst-case floor (**`46.12× – 78.12× RT`**, `23×–39×` margin) and stay well below the `< 1 MiB/min` retained timeline memory limit (`279.63 – 730.34 KiB/min`). The complete Layer-A `CompactStructuralContext` + arbitrary-N `RepetitionAnalysis` adds only **`+6.73 KiB/min`**.

---

## 2. OS Process Affinity, Planner Latency & 500-Cycle Lifecycle Stress (Release)

| Benchmark | Command | Phase 6.2 (`b06d6e4`) | Phase 6.3 Final | Target / Gate | Status |
|---|---|---|---|---|---|
| **OS CPU Affinity (2-core `0x3`, 4-core `0xF`)** | `cargo test --release --locked test_process_affinity_restriction_simulation -- --ignored --nocapture` | PASS (`0.05 s`) | **PASS (`0.05 s`)** | Zero drops / zero panic | **PASS** |
| **Transition Planner 500-Plan Stress** | `cargo test --release --locked test_planner_500_job_stress_and_determinism -- --nocapture` | `513.33 µs/plan` (`256.66 ms`) | **`1,136.12 µs/plan` (`568.06 ms`, 100% deterministic)** | `< 2,000 µs/plan` | **PASS** |
| **Phase 6.3 500-Cycle Integrated Lifecycle & Memory** | `cargo test --release --locked test_6_3_09_integrated_500_cycle_lifecycle_and_memory_stability -- --nocapture` | N/A (new in 6.3) | **`22.3 ms` total (`44.6 µs/cycle`), `400/400` commits, `100` cancels, `0` drop overflows, `last_tr_id=400`** | `0` leaks, `0` overflows, `< 40 KiB` compact, `< 1 MiB` timeline | **PASS** |
| **Peak `CompactStructuralContext` Memory** | `test_6_3_09` | N/A | **`12,384 B` (`12.1 KiB`)** | `<= 40 KiB` | **PASS** |
| **Peak `FeatureTimeline` Memory** | `test_6_3_09` | `< 1 MiB` | **`136,012 B` (`132.8 KiB`)** | `< 1 MiB` | **PASS** |

*Note on Planner Latency Delta (`513 µs -> 1,136 µs`):* Phase 6.3 evaluates joint outgoing-exit × incoming-entry candidates (up to 4 incoming entry points × redundant/outro exits), silence-aware pre/post-gain audible overlap trajectories, and repetition/future-content protection per candidate while staying comfortably below the `2,000 µs/plan` (`2.0 ms`) budget (`1.136 ms/plan`, 100% deterministic).
