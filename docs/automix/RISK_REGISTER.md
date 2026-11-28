# Risk Register (`RISK_REGISTER.md`)

> **Classification:** Tracks verified Phase 0 baseline issues and anticipated engineering/product risks for Phases 1–15. Severity = Impact × Likelihood (`High`, `Medium`, `Low`).

---

## 1. Verified Phase 0 Environment & Upstream Risks

| ID | Risk / Issue | Classification | Severity | Evidence | Mitigation |
|---|---|---|---|---|---|
| **R-01** | **Release LTO (`fat` & `thin`) + `codegen-units=1` Compiler Access Violation / Stall** | **Verified Fact** | **High** | Unmodified `cargo build --release --locked` (`lto = "fat"`, `codegen-units = 1` in `Cargo.toml` L115–L117) crashed with `rustc 1.97.0` (LLVM `22.1.6`) exit `0xc0000005` (`STATUS_ACCESS_VIOLATION`) on Run 1 (free RAM 3.7 GB) and stalled >12 min in `cgu.0` on Run 2 (free RAM 5.9 GB). Diagnostic `CARGO_PROFILE_RELEASE_LTO=thin` (still `codegen-units = 1`) **also** crashed with `0xc0000005` (`STATUS_ACCESS_VIOLATION`). The exact root cause of the compiler access violation has **not** been conclusively established; insufficient memory is a possible contributing factor, not a confirmed root cause. | Use the verified local release workaround without modifying `Cargo.toml`: `CARGO_PROFILE_RELEASE_LTO=off` + `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16` (`cargo build --release --locked` succeeds in ~156 s). Keep upstream `Cargo.toml` release profile unchanged unless explicitly authorized; re-test after restoring `rustup` and upgrading `rustc`. |
| **R-02** | **Broken `rustup` / `~/.cargo/bin` Proxy Installation on Dev Machine** | **Verified Fact** | **Medium** | `%USERPROFILE%\.cargo\bin` does not exist on this workstation even though `%USERPROFILE%\.rustup\toolchains\stable-x86_64-pc-windows-msvc\bin` (`rustc 1.97.0`, `cargo 1.97.0`, `clippy`, `rustfmt`) is intact and `%USERPROFILE%\.cargo\bin` is in User `PATH`. | Phase 0 runs builds cleanly by prepending the toolchain `bin` directory per-session without touching global config. User should consider running official `rustup-init.exe` to restore `rustup.exe` and proxy shims in `%USERPROFILE%\.cargo\bin`. |
| **R-03** | **Upstream `cargo fmt --check` Non-Conformance** | **Verified Fact** | **Low** | Unmodified upstream (`14d62b7`) produces 4,668 diff hunks under default `cargo fmt --all -- --check` (no `rustfmt.toml`, CI does not check fmt). | Do not run `cargo fmt --all` on upstream files (would create massive rebase conflicts). Format only newly authored `src/automix/` files cleanly. |
| **R-04** | **Upstream `openh264-sys2` MSVC Linker Warning (`LNK4255`)** | **Verified Fact** | **Low** | Debug link emitted `libopenh264_sys2-...rlib(dct.o) : warning LNK4255: library contain multiple objects of the same name`. | Upstream dependency behavior; harmless to playback; track only if upstream upgrades `openh264`. |

---

## 2. Audio Engine & Real-Time Architecture Risks

| ID | Risk | Severity | Technical Cause (Verified in Audit) | Mitigation |
|---|---|---|---|---|
| **R-05** | **Audio Callback Blocking on Network I/O** | **Mitigated in Phase 1 (Dual-Deck Path)** | Upstream `TrackDecoder::next` calls `StreamReader::block_at` (`src/stream.rs` L754–L778) on the cpal callback thread. | **Implemented in Phase 1 (`src/automix/`):** Decoupled Deck A & B onto bounded `DecodeWorker` threads feeding wait-free `rtrb` SPSC ring buffers (`0` RT allocs, `0` RT locks/waits; verified in `group_d_*`). Legacy upstream path remains untouched when `YTM_AUTOMIX_DEV` is off. |
| **R-06** | **Insufficient Next-Track Prefetch Window for Analysis** | **Mitigated in Phase 1** | Upstream `Backend::prefetch` downloads only `HEAD_BLOCKS = 2` (320 KiB, ~10 s). | **Implemented in Phase 1:** `Shared::set_prefetch_window_secs` (`src/stream.rs`) expands prefetch to a bounded 30–45 s window (respecting HLS & `AHEAD` cap) when `YTM_AUTOMIX_DEV` is enabled, while preserving exact `HEAD_BLOCKS = 2` when disabled. |
| **R-07** | **Windowed Buffering Eviction on Long Tracks (> 40 MiB)** | **Medium** | `WINDOWED_FROM = 40 MiB` (`src/stream.rs` L43) evicts blocks outside `[w - 8, w + 40]` of active readers. | Phase 1 caps prefetch strictly under `AHEAD - 2` (`38` blocks) and bypasses `shared.feed` podcasts; Phase 2 outro analysis will read within the live sliding window. |
| **R-08** | **Sample-Rate Mismatch Between Consecutive Decks (44.1 kHz AAC vs 48 kHz Opus)** | **Mitigated in Phase 1** | Verified in `rodio 0.22.2/src/conversions/sample_rate.rs` L40–L42 that rodio uses simple linear interpolation / sample dropping. | **Implemented in Phase 1:** Background `FormatNormalizer` (`src/automix/decoder.rs`) performs band-limited 16-zero Blackman windowed-sinc resampling with exact `f64` phase, 0-frame latency offset, and EOS flush off the audio callback (`group_f_*`). |
| **R-09** | **Queue / Lyrics / Scrobble / Media-Control Desync During Overlap** | **Mitigated in Phase 1** | Crossfade advances early on `Ending`; gapless advances accurately on `GaplessAdvanced`. | **Implemented in Phase 1:** `DualDeckMixer` emits exact-frame `TransitionCommitted` guarded by `last_committed_gen` (duplicate commit rejected) + CAS on `wanted_gen`, routing into `on_gapless_advanced` (`src/ui/playback.rs`). Live streaming QA remains `MANUAL VERIFICATION REQUIRED`. |
| **R-10** | **AirPlay 2 s Latency & Pause/Flush Semantics** | **Low** | AirPlay (`src/airplay.rs` L36) buffers ~2 s downstream of `Bridge`. | Keep `DualDeckMixer` upstream of `Bridge` so AirPlay receives the mixed stream identically to local devices, preserving `Output::flush()`, `latency_ms`, and speaker volume routing. |

---

## 3. Musical Quality, DSP & AI Risks

| ID | Risk | Severity | Description | Mitigation |
|---|---|---|---|---|
| **R-11** | **Time-Stretching Artifacts on Vocals / Transients** | **High** | Upstream 20 ms WSOLA (`src/audio/tempo.rs`) smears transients and choruses polyphonic music. | Benchmark and adopt phase-locked spectral time-stretching (Signalsmith Stretch, MIT) in Phase 7; cap stretch ratio conservatively (<= ±6–8%, tighter on vocal/acoustic content) and fall back to Echo/Filter/Phrase transitions outside safe BPM delta. |
| **R-12** | **Beat / Downbeat Octave Errors & Non-4/4 Tracks** | **Mitigated in Phase 3** | Half/double-time errors (e.g., 75 vs 150 BPM) or live rubato/classical tracks produce trainwreck beat-matches. | **Implemented in Phase 3 (`src/automix/analysis/rhythm/`):** Multi-band novelty envelope synthesis, comb filterbank resonance with log-normal human tactus prior ($124\text{ BPM}$, $\sigma=0.38$), Ellis DP beat tracker with missing beat interpolation, Bayesian meter estimation, and downbeat phase alignment. Verified in `automix::analysis::rhythm::tests` ($F_1 \ge 0.965 - 1.000$, median error $< 2.40\text{ ms}$). |
| **R-13** | **Vocal Clashes or Premature Vocal Cutoffs** | **Mitigated in Phase 4** | Overlapping two lead vocals or fading out mid-chorus ruins musicality. | **Implemented in Phase 4 (`src/automix/analysis/vocals/` and `src/automix/analysis/structure/`):** Native sub-band NSDF harmonicity, formant concentration, vibrato detection, syllabic modulation, continuous phrase modeling with $250\text{ ms}$ reverb tail, and structural boundary snapping. Exposes candidate instrumental mixing windows and entry/exit classifications (`ShortSpokenIntro`, `AdLibOrHook`, `MainSustained`) to feed Phase 6 transition planning and Phase 9 vocal regime scoring. |
| **R-14** | **ML Model Weight Licensing & GPL-3.0-only Compatibility** | **High** | Many popular open-source audio AI checkpoints (e.g., community UVR/MDX models, some MIR models) carry CC-BY-NC or unclear licenses incompatible with GPL-3.0 commercial/general redistribution. | Hard governance gate before Phases 3, 4, and 10: verify exact source code AND checkpoint weight license; prefer permissively licensed weights (MIT/Apache-2.0/CC-BY-4.0) and optional on-demand user download (like upstream `node.rs`/`ytdlp.rs`) with SHA-256 verification. |
| **R-15** | **CUDA Toolkit Coupling & Binary Bloat** | **Medium** | Dev machine has CUDA 11.8 while modern ONNX Runtime CUDA EP targets CUDA 12.x, and CUDA+cuDNN DLLs add hundreds of MB. | Standardize on **CPU EP (universal default)** + **DirectML EP on Windows** (ships with Windows 11, vendor-neutral across RTX 4070 / Intel / AMD, zero CUDA toolkit dependency), loaded dynamically/on-demand. |
| **R-16** | **Gaming / Unreal / Blender Contention & Laptop Battery Drain** | **High** | Background AI or high-priority worker threads could cause frame-time spikes in VALORANT or OOM VRAM alongside Unreal Engine / Blender on an 8 GB RTX 4070 / 16 GB RAM laptop. | Phase 11 `ResourceManager`: monitor GPU utilization, VRAM pressure, CPU load, RAM headroom, and AC/battery status; run analysis workers at `BELOW_NORMAL` priority; immediately disable Tier 3 & unload GPU sessions under gaming/rendering/battery load. |

---

## 4. Upstream Maintenance & Rebasing Risks

| ID | Risk | Severity | Description | Mitigation |
|---|---|---|---|---|
| **R-17** | **Upstream Merge Conflicts with Active `ytm-rs` Development** | **Medium** | Upstream `ytm-rs` is actively developed (602 commits, frequent releases/PRs across `src/audio.rs`, `src/backend.rs`, `src/ui/`). | Isolate 95%+ of new code inside `src/automix/` and `docs/automix/`; keep edits to upstream files minimal, modular, and behind clean adapter boundaries. Never touch auth/vault/scrobble/theme code unnecessarily. |
| **R-18** | **YouTube InnerTube / Stream Format Changes** | **Medium** | Upstream relies on InnerTube/EJS/yt-dlp which periodically adapt to YouTube changes. | Consume upstream's `stream::Shared` / `TrackDecoder` abstraction rather than coupling AutoMix to any YouTube API or format resolver internals. |
