# YTM-RS Extended — Project Context (`PROJECT_CONTEXT.md`)

> **Audience:** Future coding agents and human engineers starting Phase 7+. Read this file first before modifying any code.  
> **Last Updated:** 2026-11-29 (**Phase 6.3 Complete & Automated Gates Verified — Agent 11 `GO`** — Awaiting User Listening Evaluation Before Phase 7).

---

## 1. Repository & Git State (Verified)

- **Workspace Path:** `E:\Projects\CodeLab\System_tools\ytm-rs`
- **Primary Development Repository (`origin`):** `https://github.com/princemerja1/ytm-rs-Extended.git` (Project owner's fork)
- **Upstream Reference Repository (`upstream`):** `https://github.com/grapedjuice/ytm-rs.git` (Original project)
- **Upstream Base Version & Commit SHA:** `v0.4.0` @ `14d62b7f7b85de2ada94d39695bd819c1de299b2` (`2026-11-26 01:19:28 +0100`, *"Play on: where the music plays, this computer or speakers on the network (#333)"*)
- **Active Local Development Branch:** `feature/intelligent-automix` (branched from `main` @ `14d62b7`)
- **Current Local Checkpoint Commit:** `feature/intelligent-automix` (*Phase 6.3 proactive repetition-aware sequencing, multi-resolution structural fingerprints, silence-aware audible overlap, executable nonzero incoming entry & early outgoing exit, and adversarial defect hardening complete*)
- **Historical Foundation Checkpoints:** `ffdcfc65281da7cab4082cfcfd2bd7969d8939ff` (Phase 1.1), `93314fe` (Phase 2), `b4bf2b9` (Phase 2.1), `3e2e621` (Phase 3), `febceb8` (Phase 3 verification), `260b01f` / `ce6b261` (Phase 4), `31c056b` (Phase 5), `71062a1` (Phase 6), `6db8ab9` (Phase 6.1), `4364001` (Phase 6.1-B/C), `b06d6e4` (Phase 6.2).
- **License:** `GPL-3.0-only` (`Cargo.toml` L5, `LICENSE`). Preserve all upstream copyright/attribution and verify GPL-3.0 compatibility for every new dependency and model weight.

### Development Policy
1. **Primary Fork Development:** All extended features, AutoMix capabilities, and enhancements are developed and tracked in the owner's repository (`origin`).
2. **Upstream Reference Role:** The original repository (`upstream`) serves strictly as an upstream reference for tracking upstream fixes and changes.
3. **Review Before Integration:** Upstream changes must be reviewed and audited before any manual rebase or cherry-pick. Never automatically merge upstream branches.
4. **Isolated AutoMix Architecture:** All dual-deck, DSP, and AutoMix code must remain strictly isolated under `src/automix/`, minimal touch points in `src/audio.rs`, `src/backend.rs`, `src/stream.rs`, and gated behind `YTM_AUTOMIX_DEV`.
5. **Licensing & Attribution:** Maintain full upstream attribution, original author credits, and strict `GPL-3.0-only` compliance.
6. **Push Restrictions:**
   - **NEVER** push directly to the upstream repository (`upstream`).
   - **NEVER** force-push (`git push --force` or `--force-with-lease`).
   - Push to the owner's fork (`origin`) **ONLY** after explicit user authorization.

---

## 2. Architecture Cheat Sheet (Verified Facts)

- **Single binary crate:** `ytm-rs` (Rust edition 2024, `eframe`/`egui` 0.37, vendored `vendor/{epaint,souvlaki,winit}`).
- **Audio Engine (`src/audio.rs`, `src/audio/{eq,limiter,spectrum,stereo,tempo}.rs`):**
  - Dedicated `"audio"` control thread polling `AudioCmd` every 10–100 ms while playing.
  - `Output` owns `rodio::mixer::Mixer` and hands its `MixerSource` via `Output.slot` into `Bridge` (`eq::Eq` -> `stereo::Stereo` -> `limiter::Limiter`) -> either local `MixerDeviceSink` (`cpal`) OR remote `destination::Stream` (AirPlay 1/2).
  - **CRITICAL FACT FOR PHASE 1:** Upstream `TrackDecoder::next()` (`src/stream.rs`, `src/opus.rs`, `src/hls.rs`) ran synchronously inside the real-time cpal callback and blocked on `StreamReader::block_at()` (`Mutex` + `Condvar::wait` on network I/O). `AudioStatus.speed` was one shared `Arc<Speed>`, `eq::Eq` was post-mixer only, and crossfade (`AudioEvent::Ending` -> UI -> `Handoff` -> `Start`) had ~100 ms+ jitter.
  - **CRITICAL ARCHITECTURAL RULE:** Do **NOT** replace `rodio`, `cpal`, `symphonia`, `rusty-opus`, `Bridge`, or `destination`/`airplay`. Insert an isolated `DualDeckMixer` (`impl rodio::Source`) feeding `Output.mixer` upstream of `Bridge`, with off-callback decode threads + lock-free SPSC PCM ring buffers.
- **Stream & Prefetch (`src/stream.rs`, `src/backend.rs`):**
  - `stream::Shared` buffers tracks in `64 KiB` first + `256 KiB` blocks (or HLS segments) using 4 Tokio workers on the 2-thread `"net"` runtime. Tracks `<= 40 MiB` stay fully in RAM; `> 40 MiB` use a sliding window (`BEHIND=8`, `AHEAD=40`).
  - Added `ready_for_prefetch()` and `wait_ready_for_prefetch()` on `stream::Shared` (Defect D-05) allowing long windowed tracks to begin prefetching once $AHEAD/2 = 20\text{ blocks}$ buffer ahead.
- **UI & Queue (`src/ui/{mod,playback,queue,responses,actions}.rs`):**
  - `ui::App` owns `Queue`, `generation`, and `app.ron` settings persistence.
  - `active_source_ms` published from `DualDeckMixer`'s shared clock cleanly transfers position ownership to Track B upon `TransitionCommitted` (Defect D-01).
  - All user-visible UI strings must go through `tr!` in `locales/en-US/` (per `CONTRIBUTING.md`).
- **Phase 1 & Phase 1.1 Dual-Deck Infrastructure (Fully Implemented & Verified):**
  - Located under `src/automix/` (`mod`, `buffer`, `clock`, `deck`, `decoder`, `mixer`, `transition`, `controller`, `diagnostics`, `tests`, `validation_tests`).
  - Added single zero-dependency crate `rtrb = "0.4.1"` (`MIT OR Apache-2.0`) for bounded wait-free SPSC PCM ring buffers (~3.5 s / `1.34 MB` per deck).
  - Decoupled decoding onto 2 bounded reusable worker threads (`"automix-dec-a"`, `"automix-dec-b"`).
  - **DSP Resampler (Defect D-07):** Redesigned with 48-zero Kaiser sinc ($\beta=9.5$, cutoff $0.955$, 256 polyphase slices) achieving $> 99.1\text{ dB}$ stopband attenuation, $> 100\text{ dB}$ imaging suppression, $< 0.03\text{ dB}$ passband ripple, $0\text{ frames}$ timing offset, and $-120.5\text{ dB}$ RMS error vs 128-zero double-precision reference.
  - **Real-Time Safety (Defect D-03):** Verified Level RTS-1. Strictly 0 heap allocations, 0 deallocations in steady state and mid-transition, with preallocated RT-side overflow queues protecting against consumer delay.
  - **Click-Free Cancellation (Defect D-04):** 15 ms linear ramp recovery on mid-transition skips (max step delta $< 0.0014$).
  - **Performance:** $1.3\ \mu\text{s}$ idle ($0.03\%$ CPU), $3.6\ \mu\text{s}$ active resample ($0.07\%$ CPU), and $10.6\ \mu\text{s}$ ($0.20\%$ CPU) under 16-thread heavy contention (budget: $5333\ \mu\text{s}$).
  - **Phase 2 Musical Feature Extraction & Hardware Compatibility (Fully Implemented & Verified):**
    - Located under `src/automix/analysis/` (`preprocess`, `stft`, `energy`, `onset`, `tempo`, `chroma`, `timeline`, `budget`, `worker`, `tests`, `simulated_tests`).
    - 100% native Rust CPU-based DSP pipeline. Zero GPU, CUDA, DirectML, or neural model dependencies.
    - Verified throughput: **$124\times–182\times$ real-time** across Profiles A–G on verified 30.0s stereo fixture.
    - Verified memory footprint: **$157–427\text{ KiB}$ per analyzed minute** (strictly $< 1\text{ MiB}$ limit).
  - **Phase 3 Native Rhythmic Intelligence & Beat Tracking (Fully Implemented & Verified):**
    - Located under `src/automix/analysis/rhythm/` (`periodicity`, `beat`, `tempo_map`, `meter`, `downbeat`, `phrase`, `confidence`, `tests`).
    - Multi-band novelty envelope, 50–220 BPM comb filterbank with log-normal human tactus prior, Dan Ellis DP beat tracker, missing beat interpolation, Bayesian meter estimation, and downbeat phase alignment.
    - Verified throughput: **$140.91\times–203.14\times$ real-time**; memory overhead: $+8.4\text{ KiB}$/min.
  - **Phase 4 Vocal Activity Detection & Musical Structure Intelligence (Fully Implemented & Verified):**
    - Located under `src/automix/analysis/vocals/` (11 files) and `src/automix/analysis/structure/` (6 files), plus anti-phase downmixing and Mid/Side decomposition in `preprocess.rs`.
    - Human singing NSDF sub-band harmonicity (80–800 Hz), pitch frequency extraction, natural vibrato detection ($4.0–7.5\text{ Hz}$), formant concentration, top-2 bin pure synth rejection, syllabic envelope modulation, Bayesian activity fusion (`VocalLikely`, `InstrumentalLikely`, `Ambiguous`, `Silence`), and continuous phrase modeling with $250\text{ ms}$ reverb tail.
    - Beat-synchronous self-similarity matrix ($K=64$ beats bandwidth), Foote novelty ($L=4$) fused with energy/vocal transitions, downbeat/beat snapping, acoustic boundary classification, and semantic section segmentation (`Intro`, `HighEnergy`, `Breakdown`, `Drop`, `VocalActive`, `InstrumentalBed`, `RepeatedSection`, `Outro`, `Silence`).
    - Verified throughput: **$46.85\times–79.41\times$ real-time**; memory footprint: **$226.98–600.32\text{ KiB}$/min**; Profile H disabled baseline: **$0.00\text{ ms}$ CPU and $0.00\text{ KiB}$ RAM**.
  - **Phase 5 Native Harmonic, Melodic & Energy Compatibility Intelligence (Fully Implemented & Verified):**
    - Located under `src/automix/analysis/harmony/` (14 files: `tuning.rs`, `chroma.rs`, `camelot.rs`, `key.rs`, `chords.rs`, `modulation.rs`, `melody.rs`, `dissonance.rs`, `bass.rs`, `energy.rs`, `compatibility.rs`, `confidence.rs`, `mod.rs`, `tests.rs`).
    - Parabolic sub-bin reference tuning estimation ($[-50.0, +50.0]\text{ cents}$), log-frequency HPCP chroma with harmonic weighting ($1/h$), complete 24-key Camelot/Open Key circular mapping, blended Krumhansl-Schmuckler and modern Temperley key profiling with natural minor adaptation ($r=0.961$ on natural minor), 10-chord template recognition with median smoothing and bass confirmation, sliding window key modulation detection, melodic pitch evidence and interval consonance scoring, Plomp-Levelt psychoacoustic dissonance over top $N \le 8$ peaks, dominant bass semitone clash penalization ($0.05$ score), macro/micro energy trajectory slopes, loudness delta & headroom compatibility, and pairwise multi-dimensional musical compatibility evaluation.
    - Verified throughput: **$38.71\times–81.15\times$ real-time**; memory footprint: **$273.01–723.70\text{ KiB}$/min**; Profile H disabled baseline: **$0.00\text{ ms}$ CPU and $0.00\text{ KiB}$ RAM**.
  - **Phase 6 Intelligent Transition Candidate Generation & Scoring (Fully Implemented & Verified):**
    - Located under `src/automix/planner/` (17 specialized modules: `styles.rs`, `types.rs`, `context.rs`, `windows.rs`, `duration.rs`, `alignment.rs`, `vocals.rs`, `harmony.rs`, `energy.rs`, `constraints.rs`, `confidence.rs`, `scoring.rs`, `candidates.rs`, `selection.rs`, `fallback.rs`, `diagnostics.rs`, `tests.rs`).
    - Synthesizes all Phase 2–5 musical features to plan sample-accurate transitions across 12 styles, with explainable score decomposition and 5-level safe fallback hierarchy.
  - **Phase 6.1 Real-World Listening Validation & Intelligent AutoMix Audit (Implemented & Awaiting User Evaluation):**
    - Wired live stream decoding feeder (`spawn_analysis_feeder`) to `AnalysisWorker` in `src/automix/controller.rs`.
    - Enabled dynamic transition re-planning upon timeline arrival (`try_replan_intelligent_schedule`).
    - Normalized base scoring weights to strictly sum to 1.000 ($0.24, 0.18, 0.18, 0.15, 0.10, 0.05, 0.05, 0.05$).
    - Reconciled vocal overlap bounds ($\le 2.0\text{ s}$ compatible, $\le 4.0\text{ s}$ max blend) and clarified `GaplessHandoff` as instantaneous cut ($\le 10\text{ ms}$ micro-ramp).
    - Established 3 listening modes (A, B, C), PowerShell launcher (`scripts/automix-listening-test.ps1`), live resource monitor (`scripts/monitor-automix-resources.ps1`), and 32-transition test matrix.
  - **Phase 6.2 Real-World Musical Intelligence Accuracy & Planner Refinement (Implemented & Automated Gates Verified; Awaiting User Re-Test):**
    - Repaired all 7 root-cause defects behind the 5 failed listening criteria on `4364001` (transition timing, vocal entry, vocal exit, beat alignment, harmonic compatibility): enabled live STFT vocal formants in `AnalysisWorker`, bounded `Ambiguous` phrase bridging ($\le 300\text{ ms}$) + sustained `first_main_entry` ($\ge 1.5\text{ s}$), replaced quadratic HFC + unnormalized log flux + truncated ACF lag horizon + steep Gaussian tactus prior, fixed signed circular beat phase & beat-snapped triggers (`out_start = a_beat - b_first_beat`), replaced `[0..240s]` full-start feeder with role-scoped `Incoming`/`Outgoing` 30–60 s windows + `source_offset_secs` + non-clamping `FeatureTimeline`, added 4×-decimated bass FFT (`~5.38 Hz/bin`) + window-scoped envelope-weighted local harmony (85% local / 15% global), removed artificial 3–8 s bias / 1.00 s floor, instituted same-feature-set `reevaluate_plan` + hysteresis (`+0.04`) + active protection, hardened early EOS in `DualDeckMixer`, separated `both_decks_pcm_frames` from true post-gain `both_decks_audible_frames`, and added `--automix-preview` offline real-music WAV/JSON/MD preview harness (`src/automix/preview.rs`).
    - Verified Release throughput: **`43.25×–80.20×` RT**, planner latency **`513.33 µs/plan`**, Release binary `48.00 MiB`, Profile H disabled `0.00 ms` / `0.00 KiB`.
  - **Phase 6.3 Multi-Agent Structural Intelligence, Proactive Analysis, Adaptive Musical Sequencing & Production Execution (Implemented & Automated Gates Verified; Awaiting User Listening Acceptance):**
    - Investigated and resolved all 8 live-log observations (`4.1–4.8`) from `automix_ModeC_IntelligentAutoMix_2026-11-28_20-48-44.log` (Gen 12 -> Gen 13) plus all 18 Round-1 adversarial findings (`REV-01`..`REV-18`) and Round-2 regressions (`NEW-01`..`NEW-04`, `NEW-06`).
    - Added bounded cancellable prefetch analysis (`StreamReader::new_bounded_cancellable`, `bounded_decoder_cancellable`), `AudioCmd::PrefetchReady` wiring (including post-commit Track 1->2->3+ prefetch), and `ProactiveScheduler` (`src/automix/scheduler.rs`) with dynamic plan-aware staging ahead of early exits, dynamic deadlines, L1 hold-off gating, and monotonic `analysis_epoch`.
    - Added Layer-A multi-resolution `CompactStructuralContext` (`<= 40 KiB`, peak `12.1 KiB`) + arbitrary-N `RepetitionAnalyzer` (`N = 1..12+`, ±1/±2 semitone modulation, climax/verse/future-content protection, incoming `IntroImportanceEstimate`) + coexisting Layer-B `primary_outro_timeline` & `primary_early_timeline` + 3 structural offset bug fixes.
    - Eliminated missing-data sentinels (`overall_evidence_coverage` fixed denom `8.0`, `window_energy -> Option`, `AlignmentMetrics::rhythm_available`, neutral `0.55` bass fallback), added silence-aware `evaluate_audible_overlap`, isolated per-transition pre/post-gain RT telemetry (`transition_id`, `cur/last_transition_*`, `deck_a/b_pre_gain_rms_milli_db`), click-free mid-transition early-EOS `FinishRamp`, and `active_source_ms` publication prior to `TransitionEvent::Committed`.
    - Implemented executable nonzero incoming entry (`DecodeWorker::submit_at` seek + bounded `<= 60s` discard, `stage_secondary`, `recue_secondary_to`, OS media position sync at `src/ui/playback.rs:738`), off-callback seek ring priming (`wait_ring_primed`, 0 seek underruns), and extended `--automix-preview` JSON/MD/WAV exports.
  - **Test Baseline:** **850 passed, 0 failed, 48 ignored** (`cargo test --locked`), **0 clippy warnings** (`cargo clippy --locked --all-targets -- -D warnings`), **Agent 11 Adversarial Verdict: `GO` (0 open P0/P1)**.
- **Existing Reusable Crates Already in `Cargo.lock`:** `rtrb 0.4.1`, `realfft 3.5.1`, `rustfft 6.4.1`, `crossbeam-channel 0.5.17`, `rodio 0.22.2`, `symphonia 0.5.5`, `rusty-opus 1.0.2`, `tokio 1.53.2`, `windows 0.62.2`.
- **Do-Not-Touch Auth/Security Files:** `src/vault.rs`, `src/login.rs`, `src/webmusic.rs` (`Session`), `src/ytmapi.rs`, `src/turnstile.rs`, `src/lastfm.rs`, `src/listenbrainz.rs`, `src/transfer/*`, `src/proxy.rs`.

---

## 3. Target Environment & Universal Hardware Policy

- **Development Platform (Not Minimum Baseline):** Windows 11 x64 (`26300`), Intel Core i9-14900HX (24C/32T, AVX2/AVX-VNNI/FMA), 16 GiB RAM, RTX 4070 Laptop GPU (8 GB, driver `621.14`). Used strictly for development, compilation, and high-contention stress testing.
- **Universal Hardware Compatibility Mandate:** YTM-RS Extended is a public open-source project. Ordinary playback and meaningful AutoMix must run on resource-constrained systems without requiring high-end CPUs, AVX2, or dedicated GPUs.
- **Hardware Validation Categories:**
  - *Category A (Resource-Constrained):* Older dual/quad-core CPUs, ~4 GB RAM, integrated graphics, baseline x86-64/ARM64 without AVX2. Runs Level 1 essential AutoMix with adaptive throttling ($3–5\times$ real-time throughput target, $8–16\text{ MiB}$ analysis budget).
  - *Category B (Mainstream):* 4–8 CPU cores, 8–16 GB RAM. Runs Level 2 intelligent AutoMix ($10\times$ real-time throughput target, $16–32\text{ MiB}$ analysis budget).
  - *Category C (High-Performance):* 8+ CPU cores, $\ge 16\text{ GB}$ RAM, optional GPU. Runs Level 3 advanced musical intelligence ($20\times$ real-time throughput target, $32–64\text{ MiB}$ analysis budget).
- **GPU Independence:** Phase 2 musical analysis is 100% CPU-based. No CUDA, DirectML, ONNX Runtime, or AI model dependencies in Phase 2.
- **Toolchain Path Workaround:** `%USERPROFILE%\.cargo\bin` shims are currently absent; prepend `%USERPROFILE%\.rustup\toolchains\stable-x86_64-pc-windows-msvc\bin` (`rustc 1.97.0`, LLVM `22.1.6`) in PowerShell sessions.
- **Release Build Quirk (`rustc 1.97.0` / LLVM `22.1.6`):** Unmodified `cargo build --release --locked` (`lto="fat"`, `codegen-units=1`) crashed with `0xc0000005` / stalled >12 min in `cgu.0`; `lto="thin"` with `codegen-units=1` also crashed with `0xc0000005`. Use `CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo build --release --locked` locally until toolchain is updated or verified. Do NOT edit `Cargo.toml`'s release profile without user approval.
- **CI Checks Required Before Every PR/Phase Completion:**
  ```powershell
  cargo test --locked
  cargo clippy --locked --all-targets -- -D warnings
  ```
  *(Do NOT run `cargo fmt --all` on upstream files—upstream does not use default rustfmt.)*
- **Dev Hooks for Automated Testing (`src/ui/dev.rs`):** `YTM_DATA_DIR`, `YTM_MUTE=1`, `YTM_MEM=<secs>`, `YTM_SCREENSHOT`, `YTM_SCRIPT`, `YTM_SKIP`, `YTM_DEVICE_LOST`.

---

## 4. Engineering Documentation Index (`docs/automix/`)

| Document | Purpose |
|---|---|
| `PROJECT_CONTEXT.md` | This agent/developer onboarding summary |
| `PRODUCT_REQUIREMENTS.md` | Product vision, functional & provisional non-functional requirements |
| `UPSTREAM_ARCHITECTURE_AUDIT.md` | Source-backed audit of app startup, UI, concurrency, queue, persistence, auth boundaries |
| `AUDIO_PIPELINE_AUDIT.md` | Source-backed audit of streaming, decoding, DSP, crossfade/gapless, and dual-deck feasibility |
| `ENVIRONMENT_SETUP.md` | Hardware/software audit, verified build matrix, and exact build/launch commands |
| `PERFORMANCE_BASELINE.md` | Measured Release startup/idle/UI baseline + repeatable playback benchmark procedure |
| `AUTOMIX_ARCHITECTURE.md` | Proposed 20-subsystem modular design (`src/automix/`) & 3-tier degradation policy |
| `TECHNOLOGY_EVALUATION.md` | Preliminary evaluation of DSP, time-stretch, resampling, ORT/DirectML/CPU AI, models, SQLite |
| `DEVELOPMENT_ROADMAP.md` | Detailed Phases 0–15 plan with prerequisites, acceptance criteria, tests, risks, rollbacks |
| `TESTING_STRATEGY.md` | Synthetic audio test pyramid, state-machine/concurrency tests, listening QA protocol |
| `RISK_REGISTER.md` | Verified baseline issues (R-01..R-04) and architectural/licensing/resource risks (R-05..R-18) |
| `PHASE_0_REPORT.md` | Complete structured Phase 0 execution report & Phase 1 readiness assessment |
| `DUAL_DECK_ENGINE.md` | Phase 1 implemented dual-deck architecture, thread/buffer ownership, clock & recovery semantics |
| `PHASE_1_BENCHMARKS.md` | Phase 1 Release synthetic & live GUI benchmarks (disabled vs enabled, configs 1-7) |
| `PHASE_1_MANUAL_TESTING.md` | Step-by-step manual testing guide for upstream and experimental dual-deck paths |
| `PHASE_1_REPORT.md` | Complete structured Phase 1 execution report & Phase 1.1 readiness assessment |
| `PHASE_1_1_REPORT.md` | Comprehensive Phase 1.1 validation, defect fixes (D-01..D-08), RT audit & Phase 2 gate readiness |
| `RESAMPLER_VALIDATION.md` | 48-zero Kaiser sinc DSP audit, spectral measurements, aliasing/imaging suppression & f64 reference comparison |
| `REALTIME_SAFETY_AUDIT.md` | Complete audio callback path audit, delayed consumer overflow protection & RTS-1 compliance |
| `PHASE_1_1_BENCHMARKS.md` | Release performance benchmarks (Configs A-D) across 4 CPU contention levels on Intel i9-14900HX |
| `HARDWARE_COMPATIBILITY.md` | Universal hardware capability tiers (A, B, C), zero-GPU architecture, and low-end support |
| `ADAPTIVE_PROCESSING_ARCHITECTURE.md` | Progressive Levels 0-2, deadline management, cooperative chunking, and hysteresis buffer protection |
| `LOW_END_PERFORMANCE_VALIDATION.md` | Release benchmarks across Profiles A-H, throughput measurements (264x-400x RT), and memory verification |
| `RHYTHMIC_INTELLIGENCE_ENGINE.md` | Phase 3 multi-band novelty, comb filterbank, Ellis DP beat tracking & meter estimation |
| `BEAT_TRACKING_VALIDATION.md` | Beat and downbeat accuracy validation, synthetic benchmarks & MIR metrics report |
| `PHASE_3_BENCHMARKS.md` | Phase 3 throughput benchmarks across Profiles A-H under 0-16 thread contention |
| `PHASE_3_MANUAL_TESTING.md` | Step-by-step listening and rhythm verification guide across musical genres |
| `PHASE_3_REPORT.md` | Complete structured Phase 3 execution report & Phase 4 readiness assessment |
| `VOCAL_INTELLIGENCE_ENGINE.md` | Phase 4 native VAD architecture, NSDF harmonicity, formants, vibrato, and Bayesian fusion |
| `VOCAL_PHRASE_MODELING.md` | Continuous vocal phrase segmentation, reverb tail modeling, entry/exit classification |
| `MUSICAL_STRUCTURE_ENGINE.md` | Bounded self-similarity, Foote novelty convolution, boundary snapping & semantic segmentation |
| `VOCAL_VALIDATION.md` | Ground-truth vocal and structural test suite verification, synth rejection & edge cases |
| `PHASE_4_BENCHMARKS.md` | Phase 4 Release throughput benchmarks across Profiles A-H under 0-16 thread contention |
| `PHASE_4_MANUAL_TESTING.md` | Listening test protocol for vocal detection, intro/outro boundary snapping, and section discovery |
| `PHASE_4_REPORT.md` | Complete structured Phase 4 execution report & Phase 5 readiness assessment |
| `HARMONIC_INTELLIGENCE_ENGINE.md` | Phase 5 harmonic engine architecture, tuning, chroma, Camelot mapping, compatibility scoring |
| `KEY_AND_CHORD_ESTIMATION.md` | Key profiling algorithms (KS + modern Temperley), chord recognition, temporal median smoothing |
| `MELODIC_COMPATIBILITY_ENGINE.md` | Melodic pitch evidence, Plomp-Levelt psychoacoustic dissonance, vocal phrase collision avoidance |
| `ENERGY_COMPATIBILITY_ENGINE.md` | Micro/macro energy trajectories, loudness headroom, spectral distribution congestion |
| `HARMONIC_VALIDATION.md` | Validation methods, synthetic tests, benchmark results |
| `PHASE_5_BENCHMARKS.md` | Full benchmark data for Profiles A-H, throughput, memory per minute |
| `PHASE_5_MANUAL_TESTING.md` | Procedures for manual verification with diverse audio styles, synthetic tones, keys, and chords |
| `FEATURE_SCHEMA.md` | FeatureTimeline schema hierarchy, bounded memory footprint, and availability flags |
| `PHASE_5_REPORT.md` | Complete structured Phase 5 execution report & Phase 6 readiness assessment |
| `INTELLIGENT_TRANSITION_PLANNER.md` | Phase 6 architectural design, capability matching, and fallback hierarchy |
| `TRANSITION_SCORING_MODEL.md` | Multi-objective scoring formulation, normalized base weights, and vocal regime rules |
| `PHASE_6_REPORT.md` | Complete structured Phase 6 execution report & baseline validation |
| `LIVE_LISTENING_TEST_GUIDE.md` | Phase 6.1 step-by-step user listening evaluation guide and launcher manual |
| `LISTENING_TEST_MATRIX.md` | Phase 6.1 32-transition musical test matrix across 8 genres and challenging pairs |
| `LISTENING_FEEDBACK_TEMPLATE.md` | Clean, 1-minute user feedback and defect reporting form |
| `LIVE_PLAYBACK_DIAGNOSTICS.md` | Live playback log signatures, telemetry metrics, and troubleshooting reference |
| `PHASE_6_1_REPORT.md` | Complete structured Phase 6.1 integration audit, defect fixes, and validation report |
| `PHASE_6_1_B_BLEND_FAILURE_AUDIT.md` | Phase 6.1-B root-cause audit of live audible blend failure, early EOS fix, and Mode B verification |
| `PHASE_6_1_C_TRANSITION_SELECTION_AUDIT.md` | Phase 6.1-C root-cause audit of scoring inversion, candidate duration cleanup, and plan replacement stability |
| `PHASE_6_2_REPORT.md` | Complete Phase 6.2 execution report, root-cause fixes, verification gates, and Phase 7 hold boundary |
| `MUSICAL_INTELLIGENCE_ACCURACY_AUDIT.md` | Source-backed root-cause audit of the 5 failed real-world listening criteria on `4364001` |
| `RHYTHM_ACCURACY_VALIDATION.md` | Phase 6.2 multi-band onset, 4× ACF horizon, super-Gaussian prior, signed beat phase & snapping validation |
| `VOCAL_ACCURACY_VALIDATION.md` | Phase 6.2 live production formants, bounded phrase gaps, `first_main_entry` & gain-weighted vocal scoring |
| `STRUCTURAL_ACCURACY_VALIDATION.md` | Phase 6.2 role-scoped outro/intro feeder, `source_offset_secs`, non-clamping timeline & silence trimming |
| `LOCAL_HARMONIC_VALIDATION.md` | Phase 6.2 4×-decimated bass FFT, window-scoped chords/melodies & envelope-weighted local harmony |
| `TRANSITION_TIMING_VALIDATION.md` | Phase 6.2 music-anchored triggers, early EOS safety & post-gain non-silent overlap telemetry |
| `TRANSITION_UTILITY_AND_REPLACEMENT_POLICY.md` | Phase 6.2 duration-independent utility, contextual gapless, same-feature-set re-evaluation & hysteresis |
| `REAL_MUSIC_VALIDATION_HARNESS.md` | Offline `--automix-preview` A/B/C WAV/JSON/MD preview CLI & external MIR corpus license/status review |
| `PHASE_6_2_BENCHMARKS.md` | BEFORE (`4364001`) vs AFTER (Phase 6.2) Release Profiles A–H, affinity simulation & 500-plan stress latency |
| `PHASE_6_2_MANUAL_RETEST.md` | Prioritized Phase 6.2 real-world listening re-test guide & 12-criterion user feedback template |
| `PHASE_6_3_LIVE_LOG_ROOT_CAUSE_AUDIT.md` | Forensic line-by-line audit of `automix_ModeC_..._20-48-44.log` (Gen 12->13, `4.1–4.8`) & defects `D-63-01..D-63-09` |
| `PHASE_6_3_EXECUTION_STATE.md` | Persistent Phase 6.3 wave/gate & defect-closure ledger |
| `PHASE_6_3_REQUIREMENTS_TRACEABILITY.md` | Complete traceability matrix mapping `4.1–4.8` & all Phase 6.3 specs to modules & tests |
| `PHASE_6_3_AGENT_HANDOFFS.md` | Multi-agent roster (real subagent IDs, exclusive file ownership, wave handoffs) |
| `PHASE_6_3_INDEPENDENT_QA_REPORT.md` | Independent Phase 6.3 QA matrix (`test_6_3_01..test_6_3_14` + stream tests) & scope boundaries |
| `PHASE_6_3_ADVERSARIAL_REVIEW.md` | Agent 11 3-round adversarial audit (`REV-01..REV-18`, `NEW-01..NEW-06`) & final `GO` verdict |
| `PHASE_6_3_INTEGRATION_GATES.md` | Wave 0–7 integration gates (`G0`–`G6`) & post-6.3 human acceptance gate |
| `PROACTIVE_ANALYSIS_AND_PREFETCH_SCHEDULING.md` | Bounded `StreamReader`, `PrefetchReady`, post-commit Track 3 handling & `ProactiveScheduler` |
| `ANALYSIS_DEADLINE_VALIDATION.md` | Dynamic staging triggers, deadlines, L1 hold-off & constraint enforcement validation |
| `AUDIBLE_OVERLAP_AND_ENERGY_CONTINUITY.md` | Sentinel elimination, `evaluate_audible_overlap` & isolated per-transition RT telemetry |
| `STRUCTURAL_FINGERPRINTS_AND_REPETITION_ENGINE.md` | Multi-resolution `CompactStructuralContext`, arbitrary-N repetition families, verse/climax protection & intro importance |
| `PHASE_6_3_BENCHMARKS.md` | BEFORE (`b06d6e4`) vs AFTER (Phase 6.3) Release Profiles A–H, OS affinity, 500-plan & 500-cycle benchmarks |
| `PHASE_6_3_MANUAL_LISTENING_GUIDE.md` | Simple non-DSP Phase 6.3 subjective listening checklist & offline preview commands |
| `PHASE_6_3_REPORT.md` | Complete consolidated Phase 6.3 engineering execution report & Phase 7 hold confirmation |
