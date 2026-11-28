# Baseline Performance Report (`PERFORMANCE_BASELINE.md`)

> **Classification:** Section 2 reports **Verified Measurements** collected from `target\release\ytm-rs.exe` on 2026-11-26. Section 3 explicitly marks metrics that require **Manual / Live-Streaming Verification** and provides the exact repeatable procedure to measure them. **No fabricated or extrapolated numbers appear in this document.**

---

## 1. Measurement Environment & Conditions

- **Binary Tested:** `target\release\ytm-rs.exe` — built from unmodified upstream `14d62b7` with `opt-level=3`, `strip=true`, `CARGO_PROFILE_RELEASE_LTO=off`, `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16` (`rustc 1.97.0`, LLVM `22.1.6`, MSVC `14.44.35207`).
- **Release Binary Size:** `49,392,640 bytes` (**47.10 MiB**). *(Debug binary size: `74,113,536 bytes` / **70.68 MiB**.)*
- **Hardware:** ASUS ROG Strix G16 (`G614JIR`), Intel Core i9-14900HX (24C/32T), 16 GiB DDR5-5600, NVIDIA GeForce RTX 4070 Laptop GPU (8,188 MiB, driver `621.14`), Windows 11 x64 Build `26300`, AC Power (100% battery).
- **Renderer Active (verified in `ytm-rs.log`):** OpenGL (`NVIDIA GeForce RTX 4070 Laptop GPU/PCIe/SSE2`, `3.3.0 NVIDIA 621.14`).
- **Isolation:** Fresh temporary `YTM_DATA_DIR` (unauthenticated anonymous session, `YTM_MUTE=1`, `YTM_MEM=10`). Home feed loaded over network during initial 10 s warmup.
- **CPU Normalization Convention:**
  - **System-normalized App CPU %** = `(delta TotalProcessorTime / (delta WallTime * 32 logical cores)) * 100` (matches Windows Task Manager scale).
  - **Single-core Equivalent %** = `(delta TotalProcessorTime / delta WallTime) * 100`.

---

## 2. Measured Baseline Results (Verified)

### Run A: True-Idle Steady-State Benchmark (No `YTM_SCRIPT` ticker; 10 s warmup + 15.22 s @ 1 Hz sampling)

| Metric | Application-Specific (Average) | Application-Specific (Peak) | Total System Context | Notes / Measurement Method |
|---|---|---|---|---|
| **Warm Window-Ready Startup Time** | `58.9 ms` | — | — | Process start -> `MainWindowHandle != 0` (Run 2 warm OS disk cache) |
| **Cold Window-Ready Startup Time** (Run B) | `670.7 ms` | — | — | First launch after build -> `MainWindowHandle != 0` |
| **Idle CPU Utilization (Task Manager %)** | **`0.003%`** | **`0.048%`** | `13.0%` | `Process.TotalProcessorTime` over 15.22 s; `App::logic` schedules zero idle repaints |
| **Idle CPU Utilization (1-core equiv.)** | **`0.103%`** | — | — | Confirms negligible background polling when idle |
| **Idle RAM — Working Set** | **`140.15 MB`** | **`140.75 MB`** | 16,000 MB total | Includes OpenGL driver + egui font atlas (`16384x32`) + 11 GPU textures (`4.2 MB`) |
| **Idle RAM — Private Bytes** | **`128.52 MB`** | **`129.44 MB`** | — | `Process.PrivateMemorySize64` |
| **Idle GPU Utilization** | **`0.00%`** | — | `13%` (`nvidia-smi`, `9.11 W`) | `\GPU Engine(pid_*)\Utilization Percentage` |
| **Idle GPU Local VRAM** | **`38.97 MB`** | — | `944 MiB` (`nvidia-smi` total) | `\GPU Process Memory(pid_*)\Local Usage` |
| **Idle Thread Count** | **`31.2`** (min `31`) | **`34`** | — | `Process.Threads.Count` (includes OS/OpenGL/Tokio/audio/notify/deeplink threads) |
| **Idle Disk Activity (15 s window)** | Read `0.00 KB/s`, Write `0.02 KB/s` | — | — | `Win32_Process` `ReadTransferCount` / `WriteTransferCount` (`0 KB` read, `0.28 KB` written in 15.22 s) |
| **Audio Buffers (`YTM_MEM` log)** | `0` active buffers | — | — | Confirmed via `ytm-rs.log` (`0 audio buffers`) |

### Run B: Active UI Repaint Benchmark (~33 fps via `YTM_SCRIPT` + Framebuffer Screenshot)
*Condition:* `YTM_SCRIPT="24:q"` keeps egui repainting every 30 ms (~33 fps), approximating active UI repaint cost without active audio decoding.

| Metric | Overall (0–24 s, 6 samples) | Steady-State (>= 10 s, 4 samples) |
|---|---|---|
| **App CPU % (Task Manager scale)** | avg `0.63%`, peak `2.48%` | avg `0.26%`, peak `0.32%` |
| **App CPU % (1-core equiv.)** | avg `20.20%`, peak `79.48%` | avg `8.31%`, peak `10.21%` |
| **App Working Set / Private Bytes** | avg `154.99` / `132.71 MB` | avg `156.61` / `134.15 MB` |
| **App GPU Utilization / VRAM** | avg `2.57%` (peak `6.1%`) / `32.48 MB` | avg `3.22%` (peak `6.1%`) / `29.23 MB` (peak `38.97 MB`) |
| **Thread Count** | min `32`, avg `36.0`, peak `40` | avg `35.5`, peak `40` |
| **UI Framebuffer Capture** | **PASS** (`1,784,566 bytes` PNG verified visually) | Clean shutdown `ExitCode = 0` |

---

## 3. Unavailable / Pending Playback Metrics

The following metrics require live YouTube Music streaming playback (or manually loaded local offline `.m4a` playback) and are **NOT FABRICATED** in Phase 0:

| Metric | Status | Reason |
|---|---|---|
| **Playback CPU Utilization** (normal playback, visualizer off vs on) | **PENDING / MANUAL VERIFICATION REQUIRED** | Requires interactive track playback in running app (no automated auth/streaming bypass performed) |
| **Playback RAM Consumption** (during Opus/AAC streaming + prefetch) | **PENDING / MANUAL VERIFICATION REQUIRED** | Same as above; note from code audit: typical `< 40 MiB` track holds ~3–10 MB compressed in `Shared` + 320 KiB prefetch |
| **Existing Crossfade Performance** (CPU/RAM/dropouts during 5 s overlap) | **PENDING / MANUAL VERIFICATION REQUIRED** | Requires two consecutive tracks playing live with Settings › Playback › Crossfade enabled |

---

## 4. Phase 3 Feature Extraction & Rhythmic Analysis Performance (Profiles A – H)

Measured with complete Level 2 feature extraction and Phase 3 native rhythmic intelligence active across the standardized 30.0-second stereo 44.1 kHz benchmark fixture ($1,323,000$ frames, $2,646,000$ scalar `f32` samples):

| Profile | Target Capability Tier | Background Worker Contention | Wall-Clock Time | Analysis Throughput | Retained Timeline Memory |
| :--- | :--- | :---: | :---: | :---: | :---: |
| **Profile A** | Category C Workstation ($22.05\text{ kHz}$, hop 256) | 0 threads | $161.92\text{ ms}$ | **$185.27\times$ RT** | $435.91\text{ KiB/min}$ |
| **Profile B** | Category B Portable ($22.05\text{ kHz}$, hop 512) | 0 threads | $152.04\text{ ms}$ | **$197.32\times$ RT** | $224.37\text{ KiB/min}$ |
| **Profile C** | Category B Simulated 4-Core ($22.05\text{ kHz}$, hop 512) | 4 threads | $166.50\text{ ms}$ | **$180.18\times$ RT** | $224.37\text{ KiB/min}$ |
| **Profile D** | Category A Simulated 2-Core ($16.00\text{ kHz}$, hop 512) | 2 threads | $153.67\text{ ms}$ | **$195.22\times$ RT** | $165.46\text{ KiB/min}$ |
| **Profile E** | Category A Restricted Memory ($16.00\text{ kHz}$, 16 MiB max) | 0 threads | $147.68\text{ ms}$ | **$203.14\times$ RT** | $165.46\text{ KiB/min}$ |
| **Profile F** | Category B Moderate Contention ($22.05\text{ kHz}$, hop 512) | 8 threads | $194.27\text{ ms}$ | **$154.42\times$ RT** | $224.37\text{ KiB/min}$ |
| **Profile G** | Category A Heavy Contention ($16.00\text{ kHz}$, hop 512) | 16 threads | $212.90\text{ ms}$ | **$140.91\times$ RT** | $165.46\text{ KiB/min}$ |
| **Profile H** | AutoMix Disabled Baseline | 0 threads | $0.00\text{ ms}$ | **N/A ($0.00\times$)** | $0.00\text{ KiB}$ |
| **Audio Buffer Behavior / Underrun Rate** | **UNAVAILABLE (No upstream underrun counter)** | Upstream `audio.rs` logs errors/device-loss but does not expose callback duration or underrun counters; instrumentation will be added in Phase 1 (`src/automix/diagnostics.rs`) |
| **Network Activity (Playback)** | **PENDING / MANUAL VERIFICATION REQUIRED** | Requires live streaming session |
| **UI Responsiveness (Frame Time P95/P99)** | **UNAVAILABLE (No upstream frame-time telemetry)** | Visual smoothness verified during startup/Home load; numeric frame-time histograms require Phase 1+ instrumentation |

---

## 4. Repeatable Procedure for Measuring Playback & Crossfade Baseline

Run `target\release\ytm-rs.exe` normally (or with an isolated `YTM_DATA_DIR`), start playing a playlist (first with Crossfade off, then with Crossfade = 5 s), and execute this PowerShell sampler against the running `ytm-rs` process for 60 seconds:

```powershell
$proc = Get-Process -Name ytm-rs | Select-Object -First 1
$cores = (Get-CimInstance Win32_Processor).NumberOfLogicalProcessors
$sw = [Diagnostics.Stopwatch]::StartNew()
$c0 = $proc.TotalProcessorTime.TotalSeconds; $t0 = $sw.Elapsed.TotalSeconds
$ws = @(); $pm = @(); $th = @(); $cpu = @()
$pc = $c0; $pt = $t0
1..60 | ForEach-Object {
    Start-Sleep -Seconds 1
    $proc.Refresh()
    $nt = $sw.Elapsed.TotalSeconds; $nc = $proc.TotalProcessorTime.TotalSeconds
    $cpu += [math]::Round((($nc - $pc) / (($nt - $pt) * $cores)) * 100.0, 3)
    $pc = $nc; $pt = $nt
    $ws += [math]::Round($proc.WorkingSet64 / 1MB, 2)
    $pm += [math]::Round($proc.PrivateMemorySize64 / 1MB, 2)
    $th += $proc.Threads.Count
}
$proc.Refresh()
$avgCpu = [math]::Round((($proc.TotalProcessorTime.TotalSeconds - $c0) / (($sw.Elapsed.TotalSeconds - $t0) * $cores)) * 100.0, 3)
"Playback 60s: AppCpu avg=${avgCpu}% peak=$(($cpu|Measure-Object -Max).Maximum)% | WS avg=$([math]::Round(($ws|Measure-Object -Avg).Average,1))MB peak=$(($ws|Measure-Object -Max).Maximum)MB | Priv avg=$([math]::Round(($pm|Measure-Object -Avg).Average,1))MB | Threads avg=$([math]::Round(($th|Measure-Object -Avg).Average,1)) peak=$(($th|Measure-Object -Max).Maximum)"
```

---

## 5. Comparison Anchor & Phase 1 Verified Delta

*Full Phase 1 synthetic (configs 1, 3–7) and live Release GUI benchmarks are recorded in `docs/automix/PHASE_1_BENCHMARKS.md`.*

| Resource | Phase 0 Idle Baseline | Phase 1 Disabled (Default) | Phase 1 Enabled (`YTM_AUTOMIX_DEV=4`, Idle) | Provisional Future AutoMix Budget |
|---|---|---|---|---|
| Release binary size | `47.10 MiB` (`49,392,640 B`) | `47.58 MiB` (`49,888,768 B`) | Same binary (`+484 KiB`) | — |
| Steady-state CPU | `0.003%` idle (`0.26%` @ 33 fps UI) | **`0.000%`** idle | **`0.004%`** idle | <= `+1–2` pp during normal playback |
| Steady-state RAM | `140.15 MB` WS / `128.52 MB` Priv | `139.80 MB` WS / `129.43 MB` Priv | `139.89 MB` WS / `130.02 MB` Priv (`+2.69 MB` PCM rings when 2 decks active) | `+30–80 MB` bounded |
| GPU Utilization / VRAM | `0.00%` / `38.97 MB` | `0.00%` / `38.97 MB` | `0.00%` / `38.97 MB` (**0 GPU**) | `0%` GPU AI during gaming/rendering/battery |
| RT Mixer Block Time (256 frames = `5.33 ms`) | Upstream `3.7 µs` median | Unchanged upstream path | Single-deck `1.1 µs`, Active overlap `4.2 µs` (`0.084%` RT budget), `0` allocs | Zero avoidable dropouts |

---

## 6. Phase 5 Musical Intelligence Performance Baseline

Measured Release benchmark results across simulated hardware profiles (Profiles A through H) with all Phase 1–5 feature extraction active:

```
Profile                             | Category               | Contention |    Time (ms) |   Throughput |  Mem/min (KiB)
------------------------------------+------------------------+------------+--------------+--------------+---------------
Profile A: Workstation Unrestricted | Cat C (22.05 kHz, hop 256) |          0 |    708.90 ms |      42.32x |     723.70 KiB
Profile B: Workstation Portable     | Cat B (22.05 kHz, hop 512) |          0 |    475.17 ms |      63.14x |     369.92 KiB
Profile C: Simulated 4-Core         | Cat B (22.05 kHz, hop 512) |          4 |    564.85 ms |      53.11x |     369.92 KiB
Profile D: Simulated 2-Core         | Cat A (16.00 kHz, hop 512) |          2 |    384.02 ms |      78.12x |     273.01 KiB
Profile E: Restricted Memory        | Cat A (16.00 kHz, 16 MiB max) |          0 |    369.67 ms |      81.15x |     273.01 KiB
Profile F: Moderate Contention      | Cat B (8 threads contention) |          8 |    683.94 ms |      43.86x |     369.92 KiB
Profile G: Heavy Contention         | Cat A (16 threads contention) |         16 |    775.04 ms |      38.71x |     273.01 KiB
Profile H: AutoMix Disabled         | Upstream Baseline      |          0 |   0.00 ms    | N/A (0.00x)   |   0.00 KiB
```

---

## 7. Phase 6.2 Verified Performance Anchor (Release, `2026-11-28`)

Measured after Phase 6.2 DSP upgrades (live production formants, 4×-decimated 1024-pt bass FFT, 4× ACF horizon, zero-allocation planner hot paths) — see `docs/automix/PHASE_6_2_BENCHMARKS.md` for full BEFORE (`4364001`) vs AFTER deltas:

| Metric | Phase 6.2 Verified Release Result |
|---|---|
| **Release Binary Size (`target\release\ytm-rs.exe`)** | `50,330,112 bytes` (`48.00 MiB`) |
| **Profile A (Cat C, 22.05 kHz, hop 256, 0 cont)** | `693.68 ms` (`43.25× RT`, `723.61 KiB/min`) |
| **Profile B (Cat B, 22.05 kHz, hop 512, 0 cont)** | `476.59 ms` (`62.95× RT`, `369.76 KiB/min`) |
| **Profile D (Cat A, 16 kHz, hop 512, 2 cont)** | `400.57 ms` (`74.89× RT`, `272.91 KiB/min`) |
| **Profile E (Cat A, 16 MiB max, 0 cont)** | `374.07 ms` (`80.20× RT`, `272.91 KiB/min`) |
| **Profile G (Cat A, 16 threads contention)** | `598.19 ms` (`50.15× RT`, `272.91 KiB/min`) |
| **Profile H (AutoMix Disabled)** | `0.00 ms` CPU, `0.00 KiB` RAM |
| **Transition Planner (500-plan stress, Release)** | **`513.33 µs/plan`** (`256.66 ms` total, 100% deterministic) |
| **Process Affinity Simulation (2-core `0x3` / 4-core `0xF`)** | **PASS** (`0.05 s`) |

---

## 8. Phase 6.3 Verified Performance Anchor (Release, `2026-11-29`)

Measured after Phase 6.3 multi-resolution structural fingerprints, arbitrary-N repetition analysis, joint exit/entry planning, and silence-aware overlap evaluation (`LTO=off`, `CGU=32`, `opt-level=3`) — see `docs/automix/PHASE_6_3_BENCHMARKS.md` for full BEFORE (`b06d6e4`) vs AFTER deltas:

| Metric | Phase 6.3 Verified Release Result |
|---|---|
| **Profile A (Cat C, 22.05 kHz, hop 256, 0 cont)** | `650.44 ms` (`46.12× RT`, `730.34 KiB/min`) |
| **Profile B (Cat B, 22.05 kHz, hop 512, 0 cont)** | `470.33 ms` (`63.78× RT`, `376.49 KiB/min`) |
| **Profile C (Cat B, Sim 4-Core, 4 cont)** | `493.32 ms` (`60.81× RT`, `376.49 KiB/min`) |
| **Profile D (Cat A, 16 kHz, hop 512, 2 cont)** | `404.34 ms` (`74.20× RT`, `279.63 KiB/min`) |
| **Profile E (Cat A, 16 MiB max, 0 cont)** | `384.02 ms` (`78.12× RT`, `279.63 KiB/min`) |
| **Profile F (Cat B, 8 threads contention)** | `603.85 ms` (`49.68× RT`, `376.49 KiB/min`) |
| **Profile G (Cat A, 16 threads contention)** | `589.36 ms` (`50.90× RT`, `279.63 KiB/min`) |
| **Profile H (AutoMix Disabled)** | `0.00 ms` CPU, `0.00 KiB` RAM |
| **Transition Planner (500-plan stress, Release)** | **`1,136.12 µs/plan`** (`568.06 ms` total, 100% deterministic) |
| **Phase 6.3 500-Cycle Lifecycle & Memory Stress** | **`22.3 ms`** (`400/400` commits, `100` cancels, `0` drop overflows, peak compact `12.1 KiB`, peak timeline `132.8 KiB`) |
| **Process Affinity Simulation (2-core `0x3` / 4-core `0xF`)** | **PASS** (`0.05 s`) |
