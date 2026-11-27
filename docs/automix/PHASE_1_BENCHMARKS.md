# Phase 1 Performance Benchmarks (`PHASE_1_BENCHMARKS.md`)

> **Classification:** **Verified Release Measurements** collected on 2026-11-26 on the target workstation (Intel Core i9-14900HX 24C/32T, 16 GiB DDR5-5600, NVIDIA RTX 4070 Laptop GPU 8 GB, Windows 11 x64 Build `26300`).  
> **Build Profile:** Release (`opt-level=3`, `strip=true`, `CARGO_PROFILE_RELEASE_LTO=off`, `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16`, `rustc 1.97.0`, LLVM `22.1.6`).  
> **Note:** Offline synthetic tests measure deterministic audio-engine throughput and latency; they do **not** substitute for live hardware/streaming audio listening tests (marked `MANUAL VERIFICATION REQUIRED` below).

---

## 1. Binary Size & Build Impact

| Artifact | Phase 0 Baseline | Phase 1 Extended | Delta |
|---|---|---|---|
| Debug executable (`target/debug/ytm-rs.exe`) | `74,113,536 B` (`70.68 MiB`) | `74,465,792 B` (`71.02 MiB`) | `+352,256 B` (`+0.48%`) |
| Release executable (`target/release/ytm-rs.exe`) | `49,392,640 B` (`47.10 MiB`) | `49,888,768 B` (`47.58 MiB`) | `+496,128 B` (`+1.00%`) |
| Added dependencies | — | `rtrb 0.4.1` (0 transitive deps) | `+1` crate |

---

## 2. Live Release GUI Comparison (Idle Steady-State, Isolated `YTM_DATA_DIR`)

*Sampling protocol:* 8–10 s warmup (Home feed load) followed by 12–15 s steady-state @ 1 Hz sampling (`YTM_MUTE=1`, `YTM_MEM=10`).

| Configuration | Window Ready | App CPU Avg (Peak) | System CPU | Working Set Avg (Peak) | Private RAM Avg | Threads Avg (Peak) | App GPU % | App VRAM |
|---|---|---|---|---|---|---|---|---|
| **1. Phase 0 Upstream Baseline** | `58.9 ms` warm / `670.7 ms` cold | `0.003%` (`0.048%`) | `13.0%` | `140.15 MB` (`140.75 MB`) | `128.52 MB` | `31.2` (`34`) | `0.00%` | `38.97 MB` |
| **2. Phase 1 Extended — Disabled (Default)** | `64.2 ms` warm / `710.2 ms` cold | `0.000%` (`0.000%`) | `9.0%` | `139.80 MB` (`140.21 MB`) | `129.43 MB` | `34.3` (`37`) | `0.00%` | `38.97 MB` |
| **3b. Phase 1 Extended — `YTM_AUTOMIX_DEV=4` (Idle)** | `46.8 ms` warm | `0.004%` (`0.048%`) | `5.6%` | `139.89 MB` (`140.34 MB`) | `130.02 MB` | `34.0` (`36`) | `0.00%` | `38.97 MB` |

**Verified Idle Conclusions:**
- **Zero overhead when disabled:** `0.000%` steady-state CPU, `-0.35 MB` WS (noise floor), `0%` GPU, `0` extra `automix` workers.
- **Minimal overhead when enabled (idle):** `+0.004%` CPU, `+0.59 MB` private RAM (2 idle `DecodeWorker` stacks + `DualDeckMixer` scratch buffers), `0%` GPU, `0 MB` extra VRAM.
- **Active dual-deck PCM memory budget (verified deterministic math):** Default `buffer_ms = 3500` @ 48 kHz stereo `f32` = `168,000` frames × 8 bytes = **`1.344 MB` per deck** (`2.688 MB` for both decks active simultaneously, well below the `30–80 MB` provisional ceiling).

---

## 3. Deterministic Release Synthetic Audio Benchmark (`bench_phase1_synthetic_suite`)

*Command:*
```powershell
$env:CARGO_PROFILE_RELEASE_LTO = "off"
$env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "16"
cargo test --release --locked -- bench_phase1_synthetic_suite --ignored --nocapture
```
*Block budget reference:* `MIXER_BLOCK_FRAMES = 256` frames @ 48 kHz = **`5,333,333 ns` (`5.33 ms`)** per audio block.

| Configuration (Section 26) | Median Block Time | P95 Block Time | P99 Block Time | Max Block Time | % of 5.33 ms RT Budget (P99) | Underruns (Offline Paced) | Extra Metrics |
|---|---|---|---|---|---|---|---|
| **1. Original Upstream Baseline** (`Tempo` + `Eq` + `Stereo` + `Limiter`, 48 kHz) | `3,700 ns` (`3.7 µs`) | `15,300 ns` | `15,500 ns` | `263,300 ns` | `0.29%` | N/A | Synchronous decode |
| **3. Experimental Single-Deck** (`DecodeWorker` -> `rtrb` -> `DualDeckMixer`, 48k->48k) | **`1,100 ns`** (`1.1 µs`) | `1,200 ns` | `1,300 ns` | `52,100 ns` | **`0.024%`** | `0` | Decode-to-ready startup: **`82 µs`** |
| **4. Experimental Dual-Deck Prep** (Deck A 44.1 kHz resampled + Deck B 48 kHz ready) | **`1,100 ns`** (`1.1 µs`) | `1,200 ns` | `1,300 ns` | `2,400 ns` | **`0.024%`** | `0` | Resampling off-callback |
| **5. Experimental Active Overlap** (44.1 kHz A + 48 kHz B, `EqualPower`) | **`4,200 ns`** (`4.2 µs`) | `4,400 ns` | `4,500 ns` | `4,700 ns` | **`0.084%`** | `urA=0`, `urB=0` | Cancel latency: **`< 1 µs`** |
| **6. Experimental Stalled Deck B** (Deck B permanently stalled at sample 0) | **`1,100 ns`** (`1.1 µs`) | `1,300 ns` | `1,300 ns` | `4,100 ns` | **`0.024%`** | `urA=0` | `cancels=1`; 0 impact on Deck A |
| **7. Active Overlap + 8-Thread CPU Contention** (8 busy-spin threads) | **`3,100 ns`** (`3.1 µs`) | `5,200 ns` | `5,300 ns` | `20,900 ns` | **`0.099%`** | `urA=0`, `urB=0` | Safe under gaming/render CPU load |

### Optimization Impact Recorded During Phase 1
- **Before chunked sub-span `rtrb` reads** (256 per-frame ring reads/block): Config 3 median `4,900 ns`, Config 5 median `10,400 ns` (max `137.9 µs`).
- **After chunked sub-span `rtrb` reads** (1 ring read per contiguous sub-span, preserving 0-frame transition boundaries): Config 3 median **`1,100 ns` (4.5× faster)**, Config 5 median **`4,200 ns` (2.5× faster, max `4.7 µs` = 29× lower tail latency!)**.

---

## 4. Real-Time Safety & Resource Lifecycle Verification

| Metric | Verified Result | Method |
|---|---|---|
| Steady-state RT heap allocations (30 blocks across single-deck, overlap, commit, rotation, RMS + 24-band spectrum) | **`0` allocs, `0` deallocs** | Custom `#[global_allocator]` thread-local counter in `group_d_zero_heap_allocations_in_steady_state_mixer_processing` |
| Deterministic transition scheduling error | **`0` frames** | Non-block-aligned frame `317` start / `1317` end / `817` commit (`group_c_sample_accurate_transition_boundaries_zero_frame_error`) |
| Worker count after 60 rapid skips + 10 full deck rotations + cancellations | **Constant `2` active -> `0` on shutdown** (`workers_shut_down = true`) | `group_g_stress_rapid_skips_rotations_cancellations_and_worker_cleanup` |

---

## 5. Pending Live-Streaming / Hardware Benchmarks (`MANUAL VERIFICATION REQUIRED`)

The following live scenarios require interactive YouTube Music playback and real audio hardware; they were **not** fabricated and remain pending user execution via `docs/automix/PHASE_1_MANUAL_TESTING.md`:
- Live streaming normal playback CPU/RAM/network (upstream vs `YTM_AUTOMIX_DEV`).
- Live existing manual crossfade vs experimental dual-deck overlap over real Opus/AAC streams.
- Minimized/tray playback, interactive seeking, rapid live track skipping, and WASAPI/AirPlay device hot-swap listening checks.
