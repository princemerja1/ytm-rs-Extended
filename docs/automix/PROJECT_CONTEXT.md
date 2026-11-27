# YTM-RS Extended — Project Context (`PROJECT_CONTEXT.md`)

> **Audience:** Future coding agents and human engineers starting Phase 2+. Read this file first before modifying any code.  
> **Last Updated:** 2026-11-26 (**Phase 1 Complete** — Awaiting User Approval for Phase 2).

---

## 1. Repository & Git State (Verified)

- **Workspace Path:** `E:\Projects\CodeLab\System_tools\ytm-rs`
- **Upstream Repository:** `https://github.com/grapedjuice/ytm-rs.git` (`origin`)
- **Upstream Default Branch:** `main` (unmodified)
- **Upstream Base Version & Commit SHA:** `v0.4.0` @ `14d62b7f7b85de2ada94d39695bd819c1de299b2` (`2026-11-26 01:19:28 +0100`, *"Play on: where the music plays, this computer or speakers on the network (#333)"*)
- **Active Local Development Branch:** `feature/intelligent-automix` (branched from `main` @ `14d62b7`)
- **License:** `GPL-3.0-only` (`Cargo.toml` L5, `LICENSE`). Preserve all upstream copyright/attribution and verify GPL-3.0 compatibility for every new dependency and model weight.
- **Intended Future Fork Workflow:** `origin` currently points to upstream `grapedjuice/ytm-rs.git` (no unauthorized remotes created). When the user creates a personal fork later, rename `origin` -> `upstream` (`git remote rename origin upstream`) and add the verified personal fork as `origin`. Never push without explicit user authorization.

---

## 2. Architecture Cheat Sheet (Verified Facts)

- **Single binary crate:** `ytm-rs` (Rust edition 2024, `eframe`/`egui` 0.37, vendored `vendor/{epaint,souvlaki,winit}`).
- **Audio Engine (`src/audio.rs`, `src/audio/{eq,limiter,spectrum,stereo,tempo}.rs`):**
  - Dedicated `"audio"` control thread polling `AudioCmd` every 10–100 ms while playing.
  - `Output` owns `rodio::mixer::Mixer` and hands its `MixerSource` via `Output.slot` into `Bridge` (`eq::Eq` -> `stereo::Stereo` -> `limiter::Limiter`) -> either local `MixerDeviceSink` (`cpal`) OR remote `destination::Stream` (AirPlay 1/2).
  - **CRITICAL FACT FOR PHASE 1:** Today, `TrackDecoder::next()` (`src/stream.rs`, `src/opus.rs`, `src/hls.rs`) runs synchronously inside the real-time cpal callback and blocks on `StreamReader::block_at()` (`Mutex` + `Condvar::wait` on network I/O). `AudioStatus.speed` is one shared `Arc<Speed>`, `eq::Eq` is post-mixer only, and crossfade (`AudioEvent::Ending` -> UI -> `Handoff` -> `Start`) has ~100 ms+ jitter.
  - **CRITICAL ARCHITECTURAL RULE:** Do **NOT** replace `rodio`, `cpal`, `symphonia`, `rusty-opus`, `Bridge`, or `destination`/`airplay`. Insert an isolated `DualDeckMixer` (`impl rodio::Source`) feeding `Output.mixer` upstream of `Bridge`, with off-callback decode threads + lock-free SPSC PCM ring buffers.
- **Stream & Prefetch (`src/stream.rs`, `src/backend.rs`):**
  - `stream::Shared` buffers tracks in `64 KiB` first + `256 KiB` blocks (or HLS segments) using 4 Tokio workers on the 2-thread `"net"` runtime. Tracks `<= 40 MiB` stay fully in RAM; `> 40 MiB` use a sliding window (`BEHIND=8`, `AHEAD=40`).
  - `Backend::prefetch` fetches only `HEAD_BLOCKS = 2` (320 KiB, ~10 s) after the playing track finishes downloading. AutoMix will need an expanded intro window (~30–45 s) once Track A finishes downloading.
- **UI & Queue (`src/ui/{mod,playback,queue,responses,actions}.rs`):**
  - `ui::App` owns `Queue`, `generation`, and `app.ron` settings persistence.
  - Use `GaplessAdvanced` (`src/ui/playback.rs` L684–L742) as the pattern for deferred queue commit on audio-clock transition (`TransitionCommitted`), keeping lyrics, media controls (`souvlaki`), Discord, and scrobbles synchronized.
  - All user-visible UI strings must go through `tr!` in `locales/en-US/` (per `CONTRIBUTING.md`).
- **Phase 1 Dual-Deck Infrastructure (Implemented, Behind `YTM_AUTOMIX_DEV`, Disabled by Default):**
  - Located under `src/automix/` (`mod`, `buffer`, `clock`, `deck`, `decoder`, `mixer`, `transition`, `controller`, `diagnostics`, `tests`).
  - Added single zero-dependency crate `rtrb = "0.4.1"` (`MIT OR Apache-2.0`) for bounded wait-free SPSC PCM ring buffers (~3.5 s / `1.34 MB` per deck).
  - Decoupled decoding onto 2 bounded reusable worker threads (`"automix-dec-a"`, `"automix-dec-b"`) with channel normalization and 16-zero Blackman windowed-sinc resampling (44.1 <-> 48 kHz, zero drift, zero latency offset).
  - `DualDeckMixer` (`impl rodio::Source`) feeds `Output.mixer` upstream of `Bridge` with `0` RT heap allocations, `0`-frame transition scheduling error, chunked sub-span `rtrb` reads (`1.1-4.2 µs` per 256-frame block in Release), deferred consumer drop, and deterministic underrun/stall recovery.
  - `Shared::set_prefetch_window_secs` expands next-track prefetch to a bounded 30-45 s window when `YTM_AUTOMIX_DEV` is enabled.
  - Test baseline: **705 passed, 0 failed, 44 ignored** (`cargo test --locked`), **0 clippy warnings** (`cargo clippy --locked --all-targets -- -D warnings`).
- **Existing Reusable Crates Already in `Cargo.lock`:** `rtrb 0.4.1`, `realfft 3.5.1`, `rustfft 6.4.1`, `crossbeam-channel 0.5.17`, `rodio 0.22.2`, `symphonia 0.5.5`, `rusty-opus 1.0.2`, `tokio 1.53.2`, `windows 0.62.2`.
- **Do-Not-Touch Auth/Security Files:** `src/vault.rs`, `src/login.rs`, `src/webmusic.rs` (`Session`), `src/ytmapi.rs`, `src/turnstile.rs`, `src/lastfm.rs`, `src/listenbrainz.rs`, `src/transfer/*`, `src/proxy.rs`.

---

## 3. Target Environment & Build Quirks (Verified)

- **Workstation:** Windows 11 x64 (`26300`), Intel Core i9-14900HX (24C/32T, AVX2/AVX-VNNI/FMA), 16 GiB RAM, RTX 4070 Laptop GPU (8 GB, driver `621.14`, CUDA 11.8 installed).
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
| `PHASE_1_REPORT.md` | Complete structured Phase 1 execution report & Phase 2 readiness assessment |
