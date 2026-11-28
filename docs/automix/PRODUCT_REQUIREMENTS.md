# YTM-RS Extended — Product Requirements (`PRODUCT_REQUIREMENTS.md`)

> **Status:** Phase 6.2 Complete (Musical Intelligence Accuracy, Transition Timing, Vocal Awareness, Local Harmonic Compatibility & Planner Refinement Verified; Awaiting User Listening Re-Test Before Phase 7) / Global Engineering Requirements Amendment Active  
> **Classification Legend:** Every section explicitly marks **Verified Facts** (from upstream `ytm-rs` v0.4.0 @ `14d62b7`) vs **Target Requirements / Proposed Behavior** (for YTM-RS Extended Phases 1–15).

---

## 1. Product Vision & Universal Hardware Mandate

**Project Name:** YTM-RS Extended  
**Upstream Foundation:** [`grapedjuice/ytm-rs`](https://github.com/grapedjuice/ytm-rs) (`GPL-3.0-only`, verified in `Cargo.toml` L5 and `LICENSE`).  
**Primary Upcoming Feature:** **Intelligent AutoMix** — a fully automatic, local-first, DJ-style music transition engine inspired by Apple Music AutoMix.

### Global Engineering Amendment: Universal Hardware Compatibility
YTM-RS Extended is a public open-source project designed for broad real-world deployment, **not** an application designed exclusively for high-performance workstations.
- **Development vs Minimum Hardware:** The project owner's workstation (Intel Core i9-14900HX, 16 GB RAM, RTX 4070 Laptop GPU) serves strictly as a development and high-performance benchmarking target. It is **never** the minimum requirement or architectural baseline.
- **Universal Playback Compatibility:** Any computer capable of running upstream `ytm-rs` must remain capable of running ordinary playback in YTM-RS Extended without degradation or regressions.
- **Adaptive Transition Selection:** If a system cannot execute an advanced transition safely, the engine automatically selects a less computationally demanding musical transition. If no safe overlap is feasible, it falls back to upstream-compatible playback. Playback reliability is mandatory; transition complexity is adaptive.
- **GPU Independence:** The entire essential AutoMix engine operates without a dedicated GPU. Phase 2 is 100% CPU-based. Future GPU acceleration will be strictly optional.

### Hardware Validation Categories
1. **Category A — Resource-Constrained Systems:**
   - *Targets:* Older dual-core or quad-core CPUs, ~4 GB RAM, integrated graphics, no AVX2 requirement, limited memory headroom.
   - *Target Capabilities:* Ordinary playback, lightweight native musical analysis, energy/silence-aware transitions, preliminary tempo estimation, beat/harmonic transitions where resources permit, automatic throttling, and safe fallback.
2. **Category B — Mainstream Systems:**
   - *Targets:* 4 to 8 CPU cores, ~8–16 GB RAM, integrated or dedicated graphics.
   - *Target Capabilities:* Full native musical analysis, beat and phrase alignment, harmonic compatibility, dynamic EQ, adaptive tempo correction, lightweight vocal-aware analysis, advanced transitions when feasible.
3. **Category C — High-Performance Systems:**
   - *Targets:* 8+ CPU cores, $\ge 16\text{ GB}$ RAM, optional dedicated GPU.
   - *Target Capabilities:* Full native musical analysis, high-resolution selective analysis, advanced melodic and vocal compatibility, selective AI-assisted stem processing in future phases, complex transition planning.

*Note:* Categories are engineering validation targets. Processing levels are determined dynamically via runtime capability and deadline monitoring, never hard-coded solely by CPU core count, RAM size, or GPU model.

---

## 2. Internal Adaptive Processing Architecture (Levels 0–4)

The AutoMix engine employs a unified, internally adaptive processing hierarchy:
- **Level 0 — Upstream-Compatible Fallback:** Standard gapless or fixed-duration linear crossfade with zero additional analysis overhead. Used during critical system contention, thermal throttling, or when analysis cannot meet deadlines.
- **Level 1 — Essential Native AutoMix:** Silence detection, energy tracking, short-term loudness, lightweight spectral centroid, preliminary tempo candidates, and low-cost transition strategies (energy drop, cut, filter-out).
- **Level 2 — Intelligent Native AutoMix:** Beat-grid and downbeat alignment, phrase detection, harmonic key compatibility, dynamic EQ automation, bass swapping, and adaptive tempo correction.
- **Level 3 — Advanced Musical Intelligence:** Higher-resolution selective spectral analysis, detailed melodic/chord contour compatibility, vocal activity envelope detection, and complex vocal-to-instrumental or vocal-to-vocal transitions.
- **Level 4 — Optional AI Assistance (Future Phases):** Selective transition-window stem separation (vocals/drums/bass/other), advanced vocal isolation, and stem-aware mixing. Strictly optional; never a prerequisite for core AutoMix.

*Phase 2 Implementation Scope:* Implement the native analysis foundations (Levels 1–2) and the resource-budget interfaces necessary to support progressive, adaptive execution. Expose one simple **AutoMix toggle** in the UI, not complex DJ parameters.

---

## 3. Capability-Based Scheduling & Playback Protection

1. **Measured Workload Scheduling:** Rather than assuming static hardware capabilities, scheduling decisions adapt dynamically based on:
   - Observed analysis throughput (audio duration analyzed per real-world second).
   - Playback ring buffer occupancy and buffer underrun telemetry.
   - Remaining preparation time before transition deadline ($T_{\text{transition}} - T_{\text{current}}$).
   - Available system memory and CPU contention.
   - Low-overhead telemetry and infrequent polling to prevent monitoring overhead.
2. **Progressive Analysis Pipeline:** Features are extracted in strict priority order:
   $$\text{Silence/Energy} \to \text{RMS/Peak} \to \text{Frequency Bands} \to \text{Onsets} \to \text{Tempo Candidates} \to \text{Chroma/Key} \to \text{High-Res}$$
   Partial results are published incrementally. Missing features are explicitly flagged (never represented as valid $0.0$ values).
3. **Adaptive Analysis Windows & Resolution:**
   - Candidate sample rates: 16 kHz, 22.05 kHz, 24 kHz (independent of 48 kHz playback output).
   - Analysis windows: 15–30 s (resource-constrained), 30–45 s (standard), 45–60 s (extended contextual).
4. **Memory Optimization:**
   - Temporary analysis budgets: 8–16 MiB (Category A), 16–32 MiB (Category B), 32–64 MiB (Category C).
   - Streaming PCM analysis using preallocated reusable scratch buffers.
   - Compact feature structs retaining $< 1\text{ MiB}$ of feature data per analyzed minute.
5. **Single Background Analysis Worker:** Exactly one background analysis worker thread by default across all hardware categories. Bounded chunks with cooperative yielding and cancellation.
6. **Playback Protection & Hysteresis:** If playback ring buffer occupancy drops into critical low-water territory, analysis is instantly throttled or paused. Resumes only after buffer health recovers with stabilizing hysteresis.

---

## 4. Cross-Platform & CPU Instruction Compatibility

- **Supported Platforms:** Preserve upstream-supported platforms including Windows, Linux, and macOS across x86-64 and ARM64 architectures.
- **No Mandatory Vector Extensions:** No global requirement for AVX, AVX2, AVX-512, AVX-VNNI, or FMA.
- **Runtime CPU Detection:** Use runtime feature detection (`is_x86_feature_detected!`, etc.) for optional SIMD acceleration with portable scalar fallbacks.
- **Distribution Builds:** Public release binaries must never be built with `target-cpu=native`. Minimum CPU instruction sets must match upstream defaults.
- **Platform Abstractions:** Platform-specific resource monitoring (e.g. Windows PDH or Linux `/proc`) must reside behind isolated traits with portable, graceful fallbacks.

---

## 5. Functional Requirements (Phases 1–15 Target Capabilities)

### 2.1 Musical Intelligence & Analysis
- **FR-01 Beat & BPM Detection:** Automatically estimate global and local tempo (BPM), tempo stability, and beat timestamps on transition-relevant regions (outro of outgoing track A, intro of incoming track B), handling half-time / double-time ambiguity.
- **FR-02 Beat-Grid & Downbeat Alignment:** Detect bar boundaries (downbeats) and phase-align consecutive beat grids to sample accuracy during transition overlap.
- **FR-03 Musical Phrase Detection:** Identify structural phrase boundaries (4/8/16/32-bar phrasing) so transitions enter and exit on natural musical boundaries rather than mid-bar.
- **FR-04 Intro & Outro Detection:** Detect acoustic intros, outros, beat-only beds, fade-outs, cold endings, and silence boundaries (integrating with upstream's existing container padding trim and optional SponsorBlock/skip-silence behaviors).
- **FR-05 Vocal Activity & Vocal Phrase Detection:** Estimate frame-level vocal presence probability and phrase boundaries for Track A's outro and Track B's intro.
- **FR-06 Context-Aware Vocal Mixing:** Support all four vocal transition regimes:
  - Instrumental-to-instrumental (extended beat/harmonic blend).
  - Vocal-to-instrumental (let outgoing vocals finish cleanly or ride over incoming instrumental bed).
  - Instrumental-to-vocal (align incoming vocal entry to outgoing phrase/energy drop).
  - Vocal-to-vocal (permitted when harmonically, rhythmically, and melodically compatible—otherwise deferred or resolved via selective stem/EQ separation).
- **FR-07 Harmonic & Key Compatibility:** Estimate musical key/mode (Camelot / Open Key wheel compatibility, relative major/minor, energy-boost shifts) and local chroma/chord/melodic compatibility within the candidate overlap window.
- **FR-08 Energy & Loudness Awareness:** Track short-term loudness (LUFS/RMS), spectral energy, and dynamic contour to match transition style to energy trajectory (build-up, sustain, wind-down, dramatic drop).

### 2.2 Transition Planning & DSP Execution
- **FR-09 Candidate Generation & Scoring:** Generate multiple candidate `(out_point_A, in_point_B, overlap_duration, transition_style)` plans and score them using beat/phrase alignment, tempo delta, harmonic/melodic compatibility, vocal clash risk, energy continuity, and remaining time budget.
- **FR-10 Music-Dependent Timing & Duration:** Automatically select transition length (from near-gapless/0.5 s for incompatible or cold-ending tracks up to 8–24+ s for phrase-matched dance/electronic/pop transitions).
- **FR-11 Adaptive Pitch-Preserving Tempo Correction:** Apply smooth, bounded pitch-preserving time stretching (gradual tempo ramp toward target BPM, returning smoothly to native BPM) only when BPM ratio falls within musically natural bounds; fall back to non-beatmatched transitions (e.g., echo-out, filter-out, energy cut, or phrase fade) when tempos are incompatible.
- **FR-12 Dynamic EQ Automation & Bass Swapping:** Apply independent per-deck EQ curves during overlap, including phase-clean bass swapping (preventing low-end mud/clipping from two simultaneous kick/sub-bass lines) and midrange vocal pocket carving.
- **FR-13 Controlled Transition Effects:** Support subtle, parameterized echo/delay tail, reverb tail, and resonant high-pass/low-pass filter sweeps when musically appropriate (e.g., bridging incompatible tempos or keys, or smoothing cold endings).
- **FR-14 Selective Local AI Stem Separation (Tier 3):** Automatically invoke local stem separation (vocals/drums/bass/other) **only** on the short transition window (with context margin), **only** when Tier 1/2 analysis predicts significant musical benefit (e.g., vocal clash resolution or clean acapella/instrumental bridge), and **only** when the resource manager permits it.

### 2.3 System Integration & Reliability
- **FR-15 Persistent Analysis Caching:** Cache computed musical metadata (BPM, beat grid, downbeats, key, chroma, vocal envelope, intro/outro points, energy curve) locally keyed by canonical track/stream identity, with bounded disk budget and LRU eviction.
- **FR-16 Automatic Resource Management & Graceful Fallback:** Monitor CPU load, RAM pressure, GPU contention (e.g., active games/3D rendering), and battery/power state; automatically degrade from Tier 3 → Tier 2 → Tier 1 → standard gapless/crossfade without ever stalling playback.
- **FR-17 Upstream Feature Preservation:** All existing `ytm-rs` features (verified in `README.md` L58–L91 and `src/ui/mod.rs`) must continue working unchanged when AutoMix is off, and must interoperate cleanly when AutoMix is on:
  - Play/pause/resume (with pause fade), seek, volume (linear/log), queue editing, drag-reorder, shuffle/smart-shuffle, repeat (off/all/one), autoplay, gapless, existing manual crossfade, normalization (`Off`/`Normal`/`Quiet` + limiter), 10-band graphic EQ, stereo DSP (crossfeed/mono/balance), manual playback speed & keep-pitch, SponsorBlock, offline `.m4a` downloads, Listen Together (jam), OS media controls (SMTC/MPRIS/Now Playing), Discord/Last.fm/ListenBrainz, lyrics sync, and "Play on" (local sound cards + AirPlay 1/2).
- **FR-18 Minimal AutoMix UI Integration:** Single AutoMix toggle (mutually coordinated with manual crossfade / gapless / jam guest mode), with optional subtle status indicator and diagnostic view for development/tuning.

---

---

## 6. Non-Functional & Performance Targets (Hardware Category Aware)

> **Classification:** Category-Aware Engineering Targets (validated and refined with real measurements; NOT static workstation minimums).

### 6.1 Analysis Throughput Targets (Decoded PCM)
- **Category A (Resource-Constrained Profile):** $\approx 3–5\times$ real-time or better.
- **Category B (Mainstream Profile):** $\approx 10\times$ real-time or better.
- **Category C (High-Performance Profile):** $\approx 20\times$ real-time or better.

*Evaluation Principle:* Slower analysis throughput is completely acceptable if it meets the transition deadline without disrupting playback. Musical accuracy and playback reliability always take precedence over benchmark throughput.

### 6.2 Non-Functional Requirements Table

| Metric | Target Specification | Enforcement Mechanism |
|---|---|---|
| **Ordinary Playback Overhead** | $0.0\text{ dB}$ audio alteration; $\le 0.05\%$ extra CPU | Exact upstream passthrough when single-deck active |
| **Real-Time Audio Callback Discipline** | **Zero** heap allocations, **zero** deallocations, **zero** blocking locks, **zero** analysis work, **zero** I/O | Level RTS-1 compliance; all analysis offloaded to single background worker |
| **Analysis Memory Footprint** | $8–16\text{ MiB}$ (Cat A), $16–32\text{ MiB}$ (Cat B), $32–64\text{ MiB}$ (Cat C) | Preallocated streaming scratch buffers; $< 1\text{ MiB}$ retained features per analyzed minute |
| **Thread Model** | Exactly **1** background analysis worker by default | Cooperative yielding; no thread explosion based on CPU core count |
| **GPU Independence** | **Zero** mandatory GPU runtime, drivers, or model weights | Phase 2 is 100% CPU-based; future GPU components strictly optional |
| **Playback Reliability** | 100% uninterrupted audio playback | Automatic throttling/pausing of analysis when playback ring buffer drops below low-water mark |
| **Deadline Miss Behavior** | Graceful degradation to lower tier or upstream crossfade | Partial feature publication; missing features explicitly marked; zero playback blocking |
| **AutoMix Disabled Overhead** | Exactly **0** background worker threads; **0** extra CPU | Immediate worker shutdown and buffer release upon AutoMix disable |
| **Platform Portability** | Preserves Windows, Linux, and macOS across x86-64 and ARM64 | No Windows-only APIs in core DSP/analysis; portable fallback implementations |
| **CPU Instruction Sets** | Runs on baseline x86-64 / ARM64 without requiring AVX2/FMA | Runtime CPU feature detection for optional SIMD; no `target-cpu=native` for public releases |
| **Licensing Compliance** | Fully compatible with upstream `GPL-3.0-only` (`LICENSE`) | Strict license audit for all crates and models; preserve all original copyright notices |
