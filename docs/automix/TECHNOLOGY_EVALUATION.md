# Preliminary Technology Evaluation (`TECHNOLOGY_EVALUATION.md`)

> **Classification:** **Preliminary Technical Evaluation** (Phase 0 research; NO new dependencies, toolkits, or model weights were installed in Phase 0).  
> **Licensing Constraint:** Upstream `ytm-rs` is **`GPL-3.0-only`** (`Cargo.toml` L5, `LICENSE`). All adopted crates and model weights must be compatible with GPL-3.0-only distribution (permissive MIT/Apache-2.0/BSD/Zlib/LGPL-2.1+/GPL-3.0-compatible code; model weights must allow redistribution or user-opt-in on-demand download with clear licensing).

---

## 1. Existing Upstream Audio & DSP Crates (Verified in `Cargo.lock`)

| Crate | Verified Version | License | Current Role in `ytm-rs` | AutoMix Assessment |
|---|---|---|---|---|
| `rodio` | `0.22.2` | MIT / Apache-2.0 | Output device sink (`MixerDeviceSink`), `Player`, `Mixer`, MP4/MP3 decoder wrapper | **Keep.** `Output.mixer` + `Bridge` already abstract local & AirPlay sinks cleanly. Implement `DualDeckMixer` as a `rodio::Source`. |
| `cpal` | `0.17.3` (via rodio) & `0.18.2` (capture) | Apache-2.0 | Cross-platform WASAPI/CoreAudio/ALSA audio I/O | **Keep.** No justification to replace. |
| `symphonia` | `0.5.5` | MPL-2.0 | WebM/MKV demuxing, AAC/MP4/MP3 decoding | **Keep.** Pure Rust, cross-platform, already handles every YouTube/podcast container. |
| `rusty-opus` | `1.0.2` | BSD-3-Clause / MIT | Pure-Rust Opus decoding (48 kHz) | **Keep.** Zero C/libopus dependency, already handles `pre_skip` + WebM `DiscardPadding`. |
| `realfft` / `rustfft` | `3.5.1` / `6.4.1` | MIT / Apache-2.0 | Already in `Cargo.lock` for `src/recognize/` Shazam fingerprinting! | **Reuse directly (zero new dependency!).** SIMD-accelerated (AVX2/FMA on x86_64, NEON on ARM64), pure Rust, ideal for Tier 1 STFT, onset detection, chromagrams, and spectral flux. |
| `audio::tempo` | Internal (`src/audio/tempo.rs`) | GPL-3.0-only | 20 ms WSOLA + windowed-sinc resampler | **Useful baseline, likely insufficient for polyphonic DJ beat-matching.** 20 ms WSOLA works for casual speed change, but polyphonic music with transients/vocals exhibits phasiness and rhythmic smear under WSOLA compared to phase-vocoder/transient-preserving stretchers (Signalsmith Stretch). |
| `audio::eq` / `stereo` / `limiter` | Internal (`src/audio/*.rs`) | GPL-3.0-only | Master 10-band EQ, BS2B stereo, 2 ms lookahead limiter | **Keep untouched in `Bridge` post-mixer.** Add lightweight per-deck transition EQ/filters inside `DualDeckMixer`. |

---

## 2. Candidate Evaluation Matrix

### 2.1 Resampling (`Rubato` vs `rodio` built-in vs custom)

| Criterion | `rubato` (Rust) | `rodio` `UniformSourceIterator` / upstream windowed-sinc |
|---|---|---|
| **Rust / Windows / Cross-platform** | Pure Rust, excellent Windows/Linux/macOS support | Already in repo (`rodio` + `src/audio/tempo.rs`) |
| **License** | MIT | MIT/Apache-2.0 / GPL-3.0 |
| **Dist Size / Runtime Deps** | Small (~100 KB), zero native deps | Zero incremental |
| **CPU / Memory** | Fast SIMD FFT or sinc resampling; low RAM (< 1 MB) | `rodio`'s linear resampler aliases at arbitrary ratios; `tempo.rs`'s 8-zero Blackman sinc is clean for variable speed |
| **Audio Quality & AutoMix Fit** | **High quality** for offline analysis downsampling (e.g., 48/44.1 kHz -> 22.05 kHz or 16 kHz for MIR/AI) and fixed-rate deck normalization (44.1 kHz -> 48 kHz without aliasing) | Fine for non-pitch-preserved speed, **not** ideal for 44.1->48 kHz dual-deck mixing if `rodio` uses linear interpolation |
| **Preliminary Recommendation** | **Strong candidate** (Phase 1/2) for clean deck-rate matching (44.1 -> 48 kHz) and analysis resampling. Verify whether `rodio 0.22.2` uses linear or sinc before adding. | Reuse `tempo.rs` windowed-sinc if lightweight fixed-ratio resampling suffices. |

### 2.2 Pitch-Preserving Time Stretching

| Criterion | Upstream WSOLA (`src/audio/tempo.rs`) | **Signalsmith Stretch** (C++11 header-only + small Rust FFI or Rust port) | **SoundTouch** (C++ + FFI) | **Rubber Band** (C++ + FFI) |
|---|---|---|---|---|
| **Algorithm** | Time-domain WSOLA (20 ms Hann) | Spectral phase vocoder with phase-locking & transient handling | Time-domain WSOLA/TDHS | Phase vocoder (R2/R3 Finer engine) |
| **Audio Quality (Polyphonic Music)** | Fair for speech/casual playback; audible chorusing & transient smear on drums/mixes | **Excellent** for ±1–10% DJ tempo matching; clean stereo phase coherence, low transient smear | Good for small shifts (±3–5%), noticeably softer transients than phase vocoder on electronic/drums | Industry-leading (R3), heavier CPU |
| **Rust & Windows MSVC Compat** | Native Rust | C++11 header-only (single `.h` + `cc` crate); compiles cleanly with MSVC (`cl.exe` already required by `openh264`/`rquickjs`) | C++ (`cc` crate); compiles cleanly with MSVC | C++ (`cc` crate) + FFT backend; heavier build |
| **Cross-platform** | 100% | 100% (Windows/macOS/Linux, x64/ARM64) | 100% | 100% |
| **License** | GPL-3.0-only | **MIT** (GPL-3.0 compatible) | **LGPL-2.1** (GPL-3.0 compatible) | **GPL-2.0+** (GPL-3.0 compatible) |
| **Dist Size / Runtime Deps** | 0 KB | Very small (< 150 KB static), zero runtime DLLs | Small (~150 KB static), zero runtime DLLs | Medium (~300–500 KB static) |
| **CPU & Memory** | Very low (~0.5% 1 core) | Low (~1–2% 1 core stereo @ 48 kHz, < 2 MB RAM); supports real-time smooth ratio modulation | Very low (~0.5–1% 1 core) | Moderate (R3 uses ~3–6% 1 core) |
| **Maintenance** | In-tree | Actively maintained (Signalsmith Audio), widely used in commercial/OSS audio DSP | Mature, slow maintenance | Actively maintained |
| **Preliminary Recommendation** | Use in Phase 1–6 prototyping only | **Top candidate (Phase 7)** — best quality-to-complexity ratio, MIT license, static header-only C++11, real-time safe after init. | Viable lightweight fallback if C++11 phase vocoder latency/CPU is undesirable. | Backup benchmark reference; larger build footprint. |

### 2.3 Real-Time Lock-Free Audio Ring Buffer (Phase 1 Prerequisite)
- **`rtrb` or `ringbuf` (MIT/Apache-2.0, pure Rust, ~20 KB):** Single-producer single-consumer wait-free ring buffers to decouple decoding threads from the cpal real-time audio callback. Zero runtime dependencies, cross-platform, widely proven in Rust audio engines.

### 2.4 Local AI Inference Runtime (Tier 2 & Tier 3)

| Criterion | **`ort` (ONNX Runtime Rust bindings)** | **`tract-onnx` / `burn` / `candle` (Pure Rust)** |
|---|---|---|
| **Rust & Windows Compat** | Mature Rust crate (`ort` v2.x); dynamic or static linking; supports `load-dynamic` so standard builds stay slim | Pure Rust, zero external DLLs; `tract` is CPU-only |
| **Execution Providers** | **CPU** (AVX2/AVX-VNNI/OpenMP), **DirectML** (Windows DX12 — works on RTX 4070 + Intel UHD + AMD without CUDA toolkit!), **CUDA** (optional NVIDIA), **CoreML** (macOS) | CPU (`tract`), wgpu/CUDA (`burn`/`candle` — varying ONNX op coverage for STFT/complex/Demucs ops) |
| **License** | `ort` crate: MIT/Apache-2.0; ONNX Runtime: MIT | MIT / Apache-2.0 |
| **Distribution Size** | **Significant if bundled:** `onnxruntime.dll` (CPU ~15–20 MB; DirectML ~25–35 MB; CUDA EP + cuDNN is **hundreds of MB** — NOT suitable to bundle in base app!). Dynamic opt-in download (like upstream's `node.rs`/`ytdlp.rs` pattern) keeps base binary lean! | Small (~3–8 MB compiled in) for `tract` |
| **Runtime Dependencies** | CPU: none beyond `onnxruntime.dll`. DirectML: `DirectML.dll` (ships on Windows 11!). CUDA: requires matching CUDA/cuDNN runtime DLLs (fragile across user systems; this machine has CUDA 11.8 while modern ORT CUDA EP targets CUDA 12.x!). | None |
| **GPU/Gaming Coexistence** | DirectML/CUDA sessions can be created lazily and dropped when gaming/rendering is detected. | CPU-only (zero GPU contention) |
| **Preliminary Recommendation** | **Primary candidate for Tier 2 & Tier 3** using **CPU EP as universal default** + **optional DirectML EP on Windows** (and CoreML on macOS), loaded dynamically/on-demand rather than bundling CUDA DLLs. | **Strong alternative for Tier 2** (`tract-onnx`) if Tier 2 models are tiny (< 5 MB) and use standard Conv/GRU/Linear ops, avoiding any DLL shipping for Tier 2! |

> **Important Environment Finding (Verified):** The development laptop has CUDA Toolkit **11.8** (`nvcc` V11.8.89) and RTX 4070 driver **621.14**. Modern ONNX Runtime CUDA EPs target CUDA 12.x, whereas **DirectML** works natively on Windows 11 across NVIDIA, AMD, and Intel GPUs with **zero CUDA toolkit version coupling**. DirectML + CPU EP is therefore much more robust for Windows distribution than CUDA EP, with CUDA remaining an optional advanced developer benchmark target.

### 2.5 Candidate AI Models (Tier 2 & Tier 3)

| Task | Candidate Models / Architectures | Est. Model Size | CPU Feasibility (Transition Window) | GPU Need | Model License Verification Status |
|---|---|---|---|---|---|
| **Tier 2: Vocal Activity Detection (VAD / Singing Voice)** | Compact CNN / CRNN / Mel-ResNet trained on singing voice datasets (or distilled vocal head from open music taggers) | ~1–8 MB (FP32/INT8) | **Excellent** (< 50–150 ms for 30 s window on AVX2 CPU) | None required | **UNVERIFIED — must audit exact training dataset & weight license (Apache-2.0/MIT/CC-BY) in Phase 4 before adoption.** |
| **Tier 2: Beat & Downbeat Tracking** | BeatNet / BeatThis! (CP-JKU) / TCN-based lightweight beat+downbeat ONNX | ~2–15 MB | **Good** (~100–400 ms for 30–45 s window on CPU) | None required | **UNVERIFIED — verify exact upstream weight license (e.g., MIT vs CC-BY-NC) in Phase 3; NC licenses are incompatible with general distribution.** |
| **Tier 2: Musical Structure / Boundary Estimation** | Tier 1 self-similarity/novelty + optional lightweight All-In-One / SpecTNT distilled head | ~5–20 MB | **Good** on intro/outro windows | None required | **UNVERIFIED — check license & full-track context requirement in Phase 4.** |
| **Tier 3: Selective Stem Separation** | **MDX-Net** (vocal/instrumental 2-stem ONNX, e.g., UVR-MDX-NET / Kim Vocal) vs **HTDemucs** (4-stem: vocals, drums, bass, other) vs **SCNet / Band-Split RoFormer** (lightweight variants) | MDX-Net 2-stem: ~25–65 MB (FP16/INT8 ~15–35 MB); HTDemucs: ~80–160 MB | MDX-Net on a **15–20 s window**: ~0.5–2 s on i9-14900HX CPU, < 0.2 s on RTX 4070 DirectML. HTDemucs is heavier (~2–5 s CPU for 20 s window, ~0.3–0.6 s GPU). | Optional (DirectML/CUDA speeds up 5–10x) | **CRITICAL:** HTDemucs code/weights are MIT (Meta Research), verify exact checkpoint license; many community UVR/MDX checkpoints have unclear or CC-BY-NC licenses — **must verify provenance & GPL-3.0-compatible weight redistribution/opt-in download terms in Phase 10.** |

### 2.6 Persistent Storage (Analysis Cache)

| Criterion | **`rusqlite` (SQLite, `bundled`)** | Flat files (JSON/bincode in `data_dir()`) |
|---|---|---|
| **Rust / Windows / Cross-platform** | Mature, compiles SQLite C amalgamation statically via `cc`; zero external runtime DLLs | Pure Rust (`serde_json` already in repo) |
| **License** | MIT (`rusqlite`) + Public Domain (SQLite) | MIT / Apache-2.0 |
| **Dist Size** | ~400–600 KB binary overhead | Minimal |
| **Querying, LRU Eviction, Schema Versioning, Crash Safety** | **ACID WAL mode**, atomic LRU eviction by `last_used_at` + byte budget, indexed lookup by `(video_id, schema_version)`, zero directory bloat | Manual atomic temp-file writes, O(N) directory scan for LRU eviction, fragile under concurrent writes |
| **Preliminary Recommendation** | **Recommended (Phase 12)** for `automix_cache.db` (strictly off the audio thread). | Acceptable only for early Phase 2–5 developer prototypes if deferring SQLite to Phase 12. |

---

## 3. Summary of Technology Recommendations (Provisional)

1. **Zero new deps needed for Tier 1 spectral analysis:** Reuse existing `realfft 3.5.1` / `rustfft 6.4.1`, `symphonia 0.5.5`, `rusty-opus 1.0.2`, and `rodio 0.22.2`.
2. **Phase 1 audio plumbing:** Add a pure-Rust lock-free SPSC ring buffer (`rtrb` or `ringbuf`) and evaluate `rubato` if high-precision 44.1->48 kHz conversion is needed.
3. **Phase 7 time stretching:** Prototype and A/B test **Signalsmith Stretch** (MIT, C++11 header-only) against upstream WSOLA and SoundTouch.
4. **Phases 3–4 & 10 local AI:** Target **ONNX Runtime (`ort`)** with **CPU EP default + Windows DirectML EP optional** (dynamic/on-demand runtime & weights download to keep base binary small and avoid CUDA toolkit coupling), with `tract-onnx` evaluated as a zero-DLL option for tiny Tier 2 models.
5. **Phase 12 cache:** **`rusqlite` (`bundled`)** with WAL mode and bounded LRU storage.
6. **Hard Gate:** Every ML model weight and native library must pass a documented license & provenance audit before being merged.
