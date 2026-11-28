# Future AutoMix Architecture Proposal (`AUTOMIX_ARCHITECTURE.md`)

> **Classification:** **Mixed — Verified Phase 1–6.2 Implementation & Proposed Phase 7–15 Design.**  
> - **Implemented in Phases 1–6.2 (Verified, behind `YTM_AUTOMIX_DEV`, disabled by default):** Subsystems **#1 (Adapter)**, **#2 (Dual-Deck Mixer with Early-EOS & Active-Transition Guards)**, **#3 (Shared Audio Clock)**, **#4 (Energy, Loudness & Silence)**, **#5 (Native Vocal Activity Analyzer with Live STFT Formants & Bounded Phrases)**, **#6 (Tempo, Multi-Band Log Flux, 4× ACF Horizon & Adaptive Beat-Grid)**, **#7 (Local Harmonic, 4×-Decimated Bass FFT, Window-Scoped Melody & Energy Compatibility)**, **#8 (Role-Scoped Outro/Intro Structure & Offset-Aware Timeline)**, **#9 (Music-Anchored Transition Candidate Generator)**, **#10 (Duration-Independent Transition Quality Evaluator & Same-Feature-Set Re-Evaluation)**, **#18 (Transition State Machine)**, and **#19 (Diagnostics with Post-Gain Non-Silent Overlap Telemetry + `--automix-preview` Offline Harness)** under `src/automix/` (see `PHASE_6_2_REPORT.md` and `MUSICAL_INTELLIGENCE_ACCURACY_AUDIT.md`).  
> - **Proposed for Phases 7–15:** Subsystems #11–#17, and #20 (Phase 7 strictly suspended pending Phase 6.2 listening sign-off).

---

## 1. Architectural Placement Within Upstream `ytm-rs`

Upstream `ytm-rs` is a single binary crate (`Cargo.toml` L1–L7) with clean domain modules (`src/audio/`, `src/backend.rs`, `src/stream.rs`, `src/ui/`). To preserve upstream maintainability and simplify future upstream rebases:
- Keep all new AutoMix logic isolated under **`src/automix/`** (or a single internal workspace crate only if compilation/test isolation later proves beneficial; default recommendation is a cohesive `src/automix/` module tree to avoid complicating upstream's `Cargo.toml` and `build.rs` packaging).
- Keep upstream touchpoints surgical and opt-in:
  - `src/audio.rs`: `AudioCmd` / `AudioEvent` extensions + routing hook into `output.mixer` (keeping `Bridge`, `eq`, `stereo`, `limiter`, `Output`, `destination`, and `airplay` untouched).
  - `src/backend.rs`: extended prefetch window + background AutoMix analysis/staging trigger when AutoMix is enabled.
  - `src/ui/`: single AutoMix toggle in Playback settings (`app.ron` persistence), queue-advance handling on `TransitionCommitted`, and optional diagnostics panel.

---

## 2. Conceptual Architecture Diagram

```mermaid
flowchart TB
    subgraph UI["UI Thread (src/ui/)"]
        Settings["20. Minimal AutoMix Settings"]
        Queue["Queue & Playback Orchestrator"]
        DiagUI["19. Diagnostics View (dev/opt-in)"]
    end

    subgraph Control["Backend / Control Plane (Tokio 'net' + Bounded Worker Pool)"]
        Adapter["1. Playback Integration Adapter"]
        Scheduler["16. Background Analysis Scheduler"]
        ResMgr["15. Automatic Resource Manager"]
        Cache["17. Persistent Analysis Cache (SQLite)"]
    end

    subgraph Analysis["Offline / Lookahead Progressive Analysis Pipeline (Single Bounded Worker)"]
        L1["Level 1: Essential Native<br/>4. Energy & Silence Analyzer<br/>6. Preliminary Tempo Estimator"]
        L2["Level 2: Intelligent Native<br/>6. Beat-Grid & Downbeat<br/>7. Harmonic Compatibility<br/>8. Structure & Phrasing"]
        L3["Level 3: Advanced Intelligence<br/>5. Vocal Activity Analyzer<br/>Selective High-Res Melodic Analysis"]
        L4["Level 4: Optional AI Assistance<br/>14. Selective Stem Separation<br/>(Transition Window Only, Optional GPU)"]
        Planner["9. Transition Candidate Generator<br/>10. Transition Quality Evaluator"]
    end

    subgraph Realtime["Audio Engine & Real-Time Callback (ZERO I/O, ZERO AI, ZERO Locks)"]
        DecA["Deck A Decode Thread -> SPSC Ring"]
        DecB["Deck B Decode Thread -> SPSC Ring"]
        SM["18. Transition State Machine"]
        Clock["3. Shared Audio Clock (Sample Counter)"]
        DSP["11. Adaptive DSP (Per-Deck EQ, Gain, FX)<br/>12. Pitch-Preserving Time-Stretcher"]
        Mixer["2. Dual-Deck Audio Mixer (rodio::Source)"]
    end

    subgraph UpstreamOut["Unchanged Upstream Output Chain (src/audio.rs)"]
        Bridge["Bridge: User 10-band EQ -> Stereo -> Limiter"]
        Sinks["Local cpal (WASAPI/CoreAudio/ALSA) | AirPlay 1 & 2"]
    end

    Settings --> Adapter
    Queue <--> Adapter
    Adapter <--> SM
    Adapter --> Scheduler
    ResMgr --> Scheduler
    Scheduler <--> Cache
    Scheduler --> L1 --> L2 --> L3 --> L4
    L1 --> Planner
    L2 --> Planner
    L3 --> Planner
    L4 --> Planner
    Planner --> Adapter
    Adapter --> DecA
    Adapter --> DecB
    DecA --> Mixer
    DecB --> Mixer
    SM --> Mixer
    Clock --> Mixer
    DSP --> Mixer
    Mixer --> Bridge --> Sinks
    Mixer -. "Lock-free Telemetry & Underrun Guard" .-> ResMgr
    Mixer -. "Lock-free Telemetry" .-> DiagUI
```

---

## 3. Five-Tier Adaptive Processing Hierarchy (Levels 0–4)

To guarantee universal hardware compatibility across resource-constrained laptops, mainstream PCs, and high-performance workstations, AutoMix employs an internally selectable 5-level adaptive processing hierarchy:

| Level | Name | Target Capabilities | Hardware Fit | Memory Budget | Fallback Trigger |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Level 0** | **Upstream Fallback** | Standard gapless or fixed-duration linear crossfade | Any system running upstream `ytm-rs` | $0\text{ MiB}$ extra | Critical CPU contention, buffer underrun threat, or missed deadline |
| **Level 1** | **Essential Native** | Silence detection, energy contour, RMS/peak tracking, preliminary tempo, energy drop/cut | Category A (Older dual/quad core, ~4 GB RAM) | $8–16\text{ MiB}$ | Incompatible tempo/key or analysis deadline approaching |
| **Level 2** | **Intelligent Native** | Beat-grid alignment, downbeat tracking, phrase detection, harmonic key compatibility, dynamic EQ, bass swapping | Category B (Mainstream 4–8 cores, 8–16 GB RAM) | $16–32\text{ MiB}$ | Complex vocal clash or low musical confidence |
| **Level 3** | **Advanced Musical Intelligence** | High-resolution spectral analysis, detailed melodic contour, vocal activity envelope detection | Category C (High-performance 8+ cores, $\ge 16\text{ GB}$ RAM) | $32–64\text{ MiB}$ | Resource pressure or thermal throttling |
| **Level 4** | **Optional AI Assistance** | Selective transition-window stem separation, advanced vocal isolation, stem mixing | Category C with optional GPU acceleration | Dynamic / Bounded | Lack of compatible GPU/NPU or high memory contention |

---

## 4. Progressive Analysis & Capability-Based Scheduling

1. **Single Background Analysis Worker (`automix-analysis`):** Exactly one dedicated background worker thread by default. Prevents thread pool proliferation, thread thrashing, and core starvation on low-end dual-core or quad-core systems.
2. **Progressive Feature Extraction Pipeline:**
   $$\text{Silence/Energy} \xrightarrow{\text{Level 1}} \text{RMS/Peak} \xrightarrow{\text{Level 1}} \text{Onsets/BPM} \xrightarrow{\text{Level 2}} \text{Beats/Phrases} \xrightarrow{\text{Level 2}} \text{Chroma/Key} \xrightarrow{\text{Level 3}} \text{Vocals/Melody}$$
   Each feature group publishes incrementally. If a transition deadline arrives before Level 3 completes, transition planning executes using valid Level 1–2 features rather than aborting.
3. **Playback Protection Throttling:** The real-time playback callback writes lock-free buffer occupancy metrics to `AutoMixDiagnostics`. If buffer headroom falls below a safety threshold ($< 1.0\text{ s}$ of audio), the analysis worker yields cooperatively or pauses until buffer health recovers.
4. **Adaptive Analysis Windows:** 15–30 s for Category A, 30–45 s for Category B, and 45–60 s for Category C, evaluated on downsampled PCM (16 kHz, 22.05 kHz, or 24 kHz) using preallocated scratch buffers.

---

## 5. Mapping the 20 Conceptual Subsystems

| # | Conceptual Subsystem | Proposed Module Location | Core Responsibility |
|---|---|---|---|
| 1 | **Playback Integration Adapter** | `src/automix/adapter.rs` (+ thin hooks in `src/audio.rs`, `src/backend.rs`, `src/ui/playback.rs`) | Bridges upstream `Queue`, `Backend` (`stream::Shared`), SponsorBlock segments, and `AudioHandle` to AutoMix without altering non-AutoMix playback paths. |
| 2 | **Dual-Deck Audio Mixer** | `src/automix/mixer.rs` | Implements `rodio::Source` at device format (`channels`, `sample_rate`). Pulls from Deck A & Deck B lock-free SPSC PCM ring buffers (plus optional stem rings for Tier 3), sums decks + transition FX bus, and outputs directly into `Output.mixer` upstream of `Bridge`. |
| 3 | **Shared Audio Clock** | `src/automix/clock.rs` | Single monotonic output frame counter (`u64`) on the audio callback thread plus sample-accurate per-deck musical position tracking (accounting for time-stretch ratio). Eliminates 100 ms polling jitter. |
| 4 | **Musical Feature Analyzer** | `src/automix/analysis/features.rs` | Tier 1 native DSP using `realfft`: STFT, spectral flux, onset strength envelope, short-term LUFS/RMS loudness, spectral centroid/flatness, dynamic range, and silence/fade boundary detection. |
| 5 | **Vocal Activity Analyzer** | `src/automix/analysis/vocals.rs` | Frame-level vocal activity curve (`0.0..1.0`) and vocal phrase intervals over Track A outro & Track B intro. Tier 1 spectral/harmonic-percussive heuristic fallback; Tier 2 lightweight ONNX vocal activity classifier. |
| 6 | **Beat-Grid & Downbeat Analyzer** | `src/automix/analysis/rhythm.rs` | Tempo estimation (multi-band onset autocorrelation + comb filterbank), beat tracking (DP), half/double-time disambiguation, tempo stability score, and downbeat/bar-phase estimation (Tier 1 DSP + optional Tier 2 beat/downbeat model). |
| 7 | **Harmonic Compatibility Analyzer** | `src/automix/analysis/harmony.rs` | Constant-Q / log-spaced chromagram, global key & mode (Krumhansl-Schmuckler / Temperley profiles mapped to Camelot wheel), plus fine-grained **local chord/chroma cosine & voice-leading compatibility** across candidate overlap windows. |
| 8 | **Musical Structure Analyzer** | `src/automix/analysis/structure.rs` | Self-similarity / novelty curve segmentation + phrase-grid snapping (4/8/16/32 bars) to classify intro, outro, beat-only bed, vocal section, build-up, breakdown, and cold ending. |
| 9 | **Transition Candidate Generator** | `src/automix/planner/candidates.rs` | Generates bounded set of transition candidates across styles (`BeatMatchBlend`, `BassSwapBlend`, `VocalBridge`, `StemVocalOverInstrumental`, `EchoOut`, `FilterSweep`, `PhraseFade`, `GaplessCut`) respecting SponsorBlock skips and minimum/maximum musical windows. |
| 10 | **Transition Quality Evaluator** | `src/automix/planner/scorer.rs` | Multi-factor musical scoring function (beat alignment error, tempo stretch penalty, local harmonic/melodic compatibility, vocal clash risk, energy continuity, fade/ending fit) selecting the highest-scoring executable `TransitionPlan`. |
| 11 | **Adaptive DSP Processor** | `src/automix/dsp/effects.rs` | Pre-allocated, allocation-free per-deck 3-band Linkwitz-Riley / biquad dynamic EQ (bass swap, vocal pocket), resonant HPF/LPF sweep, smooth gain envelopes (equal-power / S-curve), and shared tempo-synced ping-pong/stereo delay + light algorithmic reverb send bus. |
| 12 | **Pitch-Preserving Time-Stretching Processor** | `src/automix/dsp/stretch.rs` | Per-deck independent pitch-preserving time stretcher (multiplying user global speed × AutoMix beat-match ramp). Evaluates Signalsmith Stretch / SoundTouch (Phase 7) vs upstream WSOLA (`src/audio/tempo.rs`). Pure 1.0x zero-cost passthrough outside active tempo ramps. |
| 13 | **Optional Local AI Inference Engine** | `src/automix/ai/runtime.rs` | Lazy-loaded, bounded ONNX Runtime (`ort`) wrapper with CPU default and optional DirectML/CUDA execution provider selection under `ResourceManager` control. Unloads idle sessions to reclaim RAM/VRAM. Zero AI on audio thread. |
| 14 | **Selective Stem Separation Engine** | `src/automix/ai/stems.rs` | Tier 3 window-scoped stem separation (only the transition slice + ~2–4 s context margin, never full tracks). Activated automatically only when scorer predicts high musical gain (e.g., resolving a vocal clash or building an acapella/instrumental bridge) and resources permit. |
| 15 | **Automatic Resource Manager** | `src/automix/resources.rs` | Cross-platform trait with Windows 11 implementation (`GetSystemPowerStatus`, DXGI/NVML/PDH GPU & CPU utilization probes, memory status, gaming/3D workload heuristics). Determines allowed tier (`Tier1`, `Tier2`, `Tier3`), thread priority (`THREAD_PRIORITY_BELOW_NORMAL`), and memory/time budgets. |
| 16 | **Background Analysis Scheduler** | `src/automix/scheduler.rs` | Bounded worker pool (1–2 low-priority threads, never starving UI/audio/games), priority queue (current Track A outro -> next Track B intro), generation-based instant cancellation on skip/queue edit, and hard wall-clock deadlines before transition trigger. |
| 17 | **Persistent Analysis Cache** | `src/automix/cache.rs` | SQLite (`rusqlite`, WAL mode) database in `data_dir()/automix_cache.db` keyed by `(video_id, duration_bucket, schema_version)`. Stores compact binary/JSON feature summaries (not raw audio), with strict size cap (e.g., 50–100 MB) and LRU eviction. |
| 18 | **Transition State Machine** | `src/automix/state.rs` | Explicit deterministic states (`Idle`, `SingleDeck`, `Analyzing`, `Armed`, `Transitioning`, `Committing`, `FallbackFade`, `Aborted`) ensuring clean handling of pause, seek, skip mid-transition, repeat-one, device loss, sleep timer, and jam guest mode. |
| 19 | **Diagnostics & Performance Instrumentation** | `src/automix/diagnostics.rs` | Lock-free ring/counters for audio callback timing, ring-buffer fill levels, underruns, analysis latency, selected tier, chosen transition style/score, and active resource policy; surfaced in logs (`YTM_LOG`) and optional dev overlay. |
| 20 | **Minimal AutoMix Settings Integration** | `src/ui/pages.rs` & `src/ui/mod.rs` | Single **AutoMix** toggle in Settings › Playback (persisted in `app.ron`). When enabled, gracefully supersedes fixed manual crossfade; automatically yields to jam guest mode and podcast feeds. |

---

## 4. Three-Tier Optimization & Graceful Degradation Strategy

```text
Tier 3: Selective Advanced AI (Window-Scoped Stem Separation)
   ▲ Activated ONLY IF: musical benefit > threshold AND time budget >= margin
   │ AND on AC power AND GPU/CPU headroom available (no gaming/Unreal/Blender load)
   │
Tier 2: Lightweight Local AI (Vocal Activity, Downbeat, Structure)
   ▲ Activated ONLY IF: CPU/RAM headroom available AND model weights present
   │ (CPU inference on low-priority worker thread; < 100-300 ms per window)
   │
Tier 1: Native DSP (FFT Spectral Features, Onset/BPM, Chroma/Key, Dynamic EQ, Tempo Match)
   ▲ Always available, pure Rust, zero external runtime dependencies, works on battery & under heavy load
   │
Fallback: Clean Equal-Power Phrase Fade / Upstream Gapless
   ▲ Triggered automatically if Track B fails to buffer in time, stream stalls, or track is a podcast/short clip
```

### Automatic Degradation Triggers (Windows 11 Target Environment)
1. **Gaming / CGI / VFX Workload Detection (VALORANT, Unreal Engine, Blender, renders):**
   - High GPU 3D/Compute utilization (> 35–40%) or high VRAM occupancy (> 65% of 8 GB) -> **Disable GPU EP & Tier 3 immediately**; unload cached GPU ORT sessions so VRAM returns to the foreground app.
   - Sustained system CPU load (> 70%) -> throttle scheduler to 1 below-normal thread, restrict to **Tier 1 Native DSP**.
2. **Battery-Powered Laptop Operation (`GetSystemPowerStatus` ACLineStatus == 0):**
   - Disable Tier 3 stem separation and GPU inference; limit to Tier 1 (and optionally cached Tier 2 results).
3. **Low Free Memory (e.g., < 1.5 GB available RAM on 16 GB laptop):**
   - Evict unused in-memory analysis PCM buffers immediately, skip Tier 3, enforce strict ring-buffer caps.
4. **Preparation Deadline Miss / Network Stall:**
   - If Deck B has not buffered its transition window by `T_trigger - safety_margin`, cancel stem/AI work and execute a safe Tier 1 fade or standard gapless/end-of-track transition. **Basic playback never blocks or glitches.**

---

## 5. Key Edge-Case & Interaction Policies (Proposed)

- **Seeking during `Armed` or `Transitioning`:** Seeking Deck A outside the armed region disarms and re-evaluates; seeking during an active overlap immediately commits or aborts the overlap cleanly with a 20–40 ms anti-click ramp.
- **Manual Skip (`Next`/`Prev`) or Queue Edit:** Cancels in-flight analysis/staging for the obsolete next track via monotonic generation token (`AtomicU64`), and either performs a fast anti-click cutover or quick handoff.
- **Pause / Resume during Overlap:** Both decks pause and resume sample-synchronously through the shared audio clock and unified pause-fade ramp.
- **Listen Together (Jam Guest Mode):** AutoMix automatically yields when acting as a jam guest (`jam.guest()`), because playback timing is slave-synced to the host.
- **Podcasts / Spoken Word (`shared.feed` or speech-dominant classification):** Automatically bypasses tempo stretching and beat-matched overlapping in favor of clean gapless/short fade.
- **AirPlay ("Play on"):** `DualDeckMixer` runs upstream of `Bridge`, so AirPlay 1/2 receives the finished mixed stereo stream identically to local sound cards; UI visual/lyric timing continues subtracting `AudioStatus::latency()` (2 s for AirPlay).
