# YTM-RS Extended — Product Requirements (`PRODUCT_REQUIREMENTS.md`)

> **Status:** Phase 0 Baseline Specification (No AutoMix implementation started)  
> **Classification Legend:** Every section explicitly marks **Verified Facts** (from upstream `ytm-rs` v0.4.0 @ `14d62b7`) vs **Target Requirements / Proposed Behavior** (for YTM-RS Extended Phases 1–15).

---

## 1. Product Vision & Scope

**Project Name:** YTM-RS Extended  
**Upstream Foundation:** [`grapedjuice/ytm-rs`](https://github.com/grapedjuice/ytm-rs) (`GPL-3.0-only`, verified in `Cargo.toml` L5 and `LICENSE`).  
**Primary Upcoming Feature:** **Intelligent AutoMix** — a fully automatic, local-first, DJ-style music transition engine inspired by Apple Music AutoMix.

### Core Design Philosophy (Target Requirements)
1. **Musical quality over algorithmic complexity:** A clean beat-matched or energy-matched fade is always preferable to an over-processed transition with artifacts.
2. **Content-adaptive, never one-size-fits-all:** Never force every song pair into a fixed transition duration (unlike upstream's static 1–12 s linear crossfade) or a fixed tempo-stretch percentage.
3. **Vocal respect:** Never unnecessarily remove, skip, or collide meaningful vocals. Vocal overlap is permitted **only** when musically compatible (harmonic alignment, phrase/call-and-response compatibility, non-clashing spectral/melodic contour).
4. **Zero-configuration primary UX:** Fully automatic operation governed by a single **AutoMix** toggle in the UI, preserving upstream's clean native interface without unrelated UI redesigns.
5. **Local-first & privacy-preserving:** All audio analysis, DSP, and optional local AI inference execute locally on the user's machine. Network dependency remains strictly limited to upstream's existing YouTube Music streaming/API and user-enabled integrations. No mandatory cloud AI services, no mandatory Python runtime in production, and no mandatory GPU dependency for standard playback.
6. **Non-intrusive coexistence:** Must coexist cleanly alongside competitive gaming (e.g., VALORANT), Unreal Engine, Blender, CGI/VFX rendering, general multitasking, and battery-powered laptop operation.

---

## 2. Functional Requirements (Phases 1–15 Target Capabilities)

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

## 3. Non-Functional & Performance Requirements (Provisional Targets)

> **Classification:** Provisional Engineering Targets (to be validated and refined with real measurements in Phases 1–15; NOT guaranteed claims).

| Metric | Provisional Target | Notes |
|---|---|---|
| Steady-state additional CPU (normal playback, AutoMix enabled) | <= 1–2 percentage points over baseline | Measured in Release build during non-transition playback |
| Steady-state additional RAM | ~30–80 MB | Bounded decoded ring buffers + analysis state |
| Real-time audio callback discipline | **Zero** AI inference, **zero** network I/O, **zero** blocking DB/disk I/O, **zero** unbounded heap allocations, **zero** `Condvar::wait` | Decode and analysis offloaded from cpal callback |
| GPU utilization during gaming / 3D rendering | **Zero** unnecessary GPU inference | Resource manager detects GPU load / battery / foreground high-load apps and restricts to Tier 1/2 CPU or skips Tier 3 |
| AutoMix disabled overhead | **Zero** background analysis threads/tasks and **zero** extra DSP CPU | Clean bypass path |
| Bounded concurrency & storage | Bounded worker pools, bounded ring buffers, bounded SQLite/cache storage | Automatic cancellation when queue changes or track is skipped |
| Audio reliability | Zero avoidable dropouts; basic playback reliability always outranks advanced transition quality | Automatic timeout/fallback to simpler tier if preparation misses deadline |
| Platform compatibility | Primary development & optimization target: Windows 11 x64; preserve upstream Linux and macOS compatibility wherever practical | No Windows-only core DSP logic; platform-specific resource/GPU probes behind `cfg` traits |
| Licensing & attribution | Fully compatible with upstream `GPL-3.0-only` (`LICENSE`); preserve all upstream attribution and copyright notices | Verify license compatibility of every crate and ML model weight before adoption |

---

## 4. Explicit Non-Goals for Phase 0

- No AutoMix audio mixing, beat detection, AI inference, or UI changes are implemented in Phase 0.
- No new production crates, ML frameworks, CUDA toolkits, or model weights are added in Phase 0.
- No changes to upstream authentication (`vault.rs`, `login.rs`, `webmusic.rs`, `ytmapi.rs`), streaming access logic, or `Cargo.lock` dependencies.
