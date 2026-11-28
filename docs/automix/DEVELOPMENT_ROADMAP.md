# Development Roadmap (`DEVELOPMENT_ROADMAP.md`)

> **Classification:** **Implementation Roadmap** (Phases 0, 1, 1.1, 2, 2.1, 3, 4, 5, 6, 6.1, 6.2, and **6.3 COMPLETED**; Phases 7–15 **Proposed**).  
> **Gate Rule:** Phase 7 MUST NOT begin until the Phase 6.3 real-world listening evaluation is explicitly approved by the user.

---

## Roadmap Overview

```mermaid
flowchart LR
    P0["P0: Setup & Audit"] --> P1["P1: Dual-Deck RT Audio"]
    P1 --> P1_1["P1.1: Safety & DSP Audit"]
    P1_1 --> P2["P2: Native MIR Features"]
    P2 --> P2_1["P2.1: Supplementary Audit & Edge Cases"]
    P2_1 --> P3["P3: Beats, Downbeats & Phrases"]
    P3 --> P4["P4: Vocals & Structure"]
    P4 --> P5["P5: Harmony, Melody & Energy"]
    P5 --> P6["P6: Candidate Gen & Scoring"]
    P6 --> P7["P7: Pitch-Preserving Tempo Sync"]
    P7 --> P8["P8: Dynamic EQ & Transition FX"]
    P8 --> P9["P9: Context-Aware Vocal Mixing"]
    P9 --> P10["P10: Selective AI Stems (Tier 3)"]
    P10 --> P11["P11: Resource Mgr & Scheduler"]
    P11 --> P12["P12: SQLite Cache & Perf Tuning"]
    P12 --> P13["P13: Minimal UI Integration"]
    P13 --> P14["P14: Listening & Genre QA"]
    P14 --> P15["P15: Regression & Packaging"]
```

---

## Phase-by-Phase Engineering Plan

### Phase 0: Repository Setup, Environment Verification & Architecture Audit *(COMPLETED — 2026-11-26; see `PHASE_0_REPORT.md`)*
- **Objectives:** Clone official upstream `ytm-rs`, verify toolchain & hardware, establish reproducible baseline builds/tests/benchmarks, audit full architecture & audio pipeline, assess dual-deck feasibility, evaluate technologies, and produce engineering documentation.
- **Scope:** Read-only audit + `docs/automix/*` documentation; zero AutoMix code or dependency additions.
- **Prerequisites:** Workspace access, Git, Rust toolchain, MSVC Build Tools.
- **Acceptance Criteria:** All 16 criteria in Section 20 of the Phase 0 specification satisfied or explicitly documented with exact blockers/manual-verification status.
- **Regression Tests:** Upstream `cargo test --locked` (692 passing) and `cargo clippy --locked --all-targets -- -D warnings`.
- **Performance Validation:** Baseline startup, idle CPU/RAM/GPU/threads, and executable sizes documented in `PERFORMANCE_BASELINE.md`.
- **Risks:** Empirical release toolchain crash (`0xc0000005`) under LLVM 22.1.6 / rustc 1.97.0 with fat LTO and `codegen-units=1`; mitigated via documented `CARGO_PROFILE_RELEASE_LTO=off` and `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16` environment overrides.
- **Rollback Strategy:** Pure documentation branch `feature/intelligent-automix`; upstream `main` untouched.

### Phase 1: Real-Time Audio Infrastructure & Sample-Accurate Dual-Deck Playback *(COMPLETED — 2026-11-26; see `PHASE_1_REPORT.md`, `DUAL_DECK_ENGINE.md`, `PHASE_1_BENCHMARKS.md`)*
- **Status:** All 19 technical acceptance criteria **PASS** (`705` tests passing, `0` failures, `0` clippy warnings, `0` RT heap allocations, `0`-frame scheduling error, `1.1–4.2 µs` median block latency in Release; live hardware/streaming listening QA marked `MANUAL VERIFICATION REQUIRED`).
- **Actual Implementation:** `src/automix/{mod,buffer,clock,deck,decoder,mixer,transition,controller,diagnostics,tests}.rs` using `rtrb 0.4.1` (zero transitive deps) and a pure-Rust 16-zero Blackman windowed-sinc resampler (no `rubato` needed for Phase 1), gated behind `YTM_AUTOMIX_DEV` (disabled by default).

### Phase 1.1: Dual-Deck Validation, Real-Time Safety Audit & Resampler Stabilization *(COMPLETED — 2026-11-27; see `PHASE_1_1_REPORT.md`, `RESAMPLER_VALIDATION.md`, `REALTIME_SAFETY_AUDIT.md`, `PHASE_1_1_BENCHMARKS.md`)*
- **Status:** All defects D-01 through D-08 resolved. 48-zero Kaiser sinc resampler validated ($> 99.1\text{ dB}$ stopband attenuation, $< 0.03\text{ dB}$ ripple, $-120.5\text{ dB}$ RMS error). Level RTS-1 real-time safety verified (strictly zero allocations/deallocations on RT audio thread). Baseline: 713 passing tests, 0 failures, 0 clippy warnings.

### Phase 2: Native Musical Feature Extraction & Universal Hardware Compatibility Engine *(COMPLETED — 2026-11-27; see `HARDWARE_COMPATIBILITY.md`, `ADAPTIVE_PROCESSING_ARCHITECTURE.md`, `LOW_END_PERFORMANCE_VALIDATION.md`)*
- **Status:** All acceptance criteria **PASS** (`728` tests passing, `0` failures, `0` clippy warnings).
- **Actual Implementation:** `src/automix/analysis/{mod,preprocess,stft,energy,onset,tempo,chroma,timeline,budget,worker,tests,simulated_tests}.rs` using pure-Rust CPU DSP, preallocated `realfft` plans, single `"automix-analysis"` thread with cooperative chunking, and hysteresis buffer starvation throttling. Zero GPU or AI inference dependencies.

### Phase 2.1: Supplementary Analysis Audit, Fixture Calibration & Edge Case Validation *(COMPLETED — 2026-11-27; see `HARDWARE_COMPATIBILITY.md`, `ADAPTIVE_PROCESSING_ARCHITECTURE.md`, `LOW_END_PERFORMANCE_VALIDATION.md`)*
- **Status:** Benchmark fixture calibrated to exact 30.0s stereo specification ($1,323,000$ frames = $2,646,000$ interleaved samples $\approx 10.09\text{ MiB}$ f32 PCM). Measured release throughput: **$124\times–182\times$ real-time** across Profiles A–G. Timeline memory: **$157–427\text{ KiB}$/min** strictly below 1 MiB limit. All 9 playback protection edge cases (sub-2s buffers, short tracks, EOS, paused playback, deadline expiration during suspension, decoder failure, cancellation latency $\le 25\text{ ms}$, recovery after pressure, uninitialized telemetry) implemented and verified. Baseline: **736 passed, 0 failed, 47 ignored**, 0 clippy warnings.

### Phase 3: Native Rhythmic Intelligence, Adaptive Beat Tracking, Downbeats & Phrase Candidates *(COMPLETED — 2026-11-27; see `PHASE_3_REPORT.md`, `RHYTHMIC_INTELLIGENCE_ENGINE.md`, `BEAT_TRACKING_VALIDATION.md`, `PHASE_3_BENCHMARKS.md`, `PHASE_3_MANUAL_TESTING.md`)*
- **Status:** All acceptance criteria **PASS** (`749` passing automated tests, `0` failures, `0` Clippy warnings, `140.91x–203.14x` real-time throughput, `< 436 KiB/min` timeline memory).
- **Actual Implementation:** Pure Rust CPU DSP under `src/automix/analysis/rhythm/` (`mod.rs`, `periodicity.rs`, `beat.rs`, `tempo_map.rs`, `meter.rs`, `downbeat.rs`, `phrase.rs`, `confidence.rs`, `tests.rs`):
  - Multi-band rhythmic novelty envelope synthesis ($O[t] = O_{\text{broadband}} \cdot (1 + 0.35 \cdot \text{BassRatio}) + 0.20 \cdot \text{Flux}$).
  - 50–220 BPM harmonic comb filterbank resonance with log-normal human tactus prior ($124\text{ BPM}$, $\sigma=0.38$).
  - Dan Ellis dynamic programming beat tracking with transition penalty $\alpha=120.0$, non-zero initial phase discovery, and backward trace.
  - Missing beat interpolation and inferred tagging (`is_inferred: true`) across low-onset breakdown sections.
  - Metric hypothesis evaluation (4/4, 3/4, 6/8, 5/4, 7/8, Unknown) with Bayesian common-meter priors.
  - Independent downbeat tracking via bass kick accents, chroma cosine novelty distance, and metric phase alignment.
  - Heuristic 4/8/16-bar phrase candidate grouping with energy-based section classification (`Intro`, `Build`, `Main`, `Outro`, `Generic`).
  - Conservative unmetered/noise/silence rejection with explicit diagnostic explanations.
- **Verification:** 14 dedicated ground-truth MIR tests verifying tempo accuracy ($\pm 0.00\text{ BPM}$ error on 120, 128, 90 BPM), $P \ge 0.95, R \ge 0.95, F_1 \ge 0.95$, median timing error $< 2.40\text{ ms}$, P95 error $< 6.80\text{ ms}$.
- **Performance:** Release benchmarks confirm Profile G throughput of **$140.91\times$ real-time** under 16-thread contention ($70.4\times$ faster than the $2.0\times$ requirement), with only $+8.4\text{ KiB/min}$ memory overhead over Phase 2.

### Phase 4: Native Vocal Activity Detection, Lead Vocal Phrase Modeling & Musical Structure Intelligence *(COMPLETED — 2026-11-28; see `PHASE_4_REPORT.md`, `VOCAL_INTELLIGENCE_ENGINE.md`, `VOCAL_PHRASE_MODELING.md`, `MUSICAL_STRUCTURE_ENGINE.md`, `VOCAL_VALIDATION.md`, `PHASE_4_BENCHMARKS.md`, `PHASE_4_MANUAL_TESTING.md`)*
- **Status:** All acceptance criteria **PASS** (`760` passing automated tests, `0` failures, `48` ignored tests, `0` Clippy warnings, `46.85x–79.41x` real-time throughput, `< 601 KiB/min` timeline memory).
- **Actual Implementation:** Pure Rust CPU DSP under `src/automix/analysis/vocals/` (11 files) and `src/automix/analysis/structure/` (6 files), plus anti-phase protected Mid/Side downmixing in `preprocess.rs`, timeline schema integration in `timeline.rs`, and analysis scheduling in `worker.rs`:
  - **Stereo Preprocessing:** Anti-phase correlation detection ($r_{LR} < -0.2$) with orthogonal $M = (L-R)/\sqrt{2}$ fallback, and full Mid/Side decomposition ($M = (L+R)/\sqrt{2}$, $S = (L-R)/\sqrt{2}$).
  - **Pitch & Harmonicity:** Sub-band Normalized Square Difference Function (NSDF) across 80–800 Hz human vocal fundamental range, parabolic peak interpolation, and natural human singing vibrato tracking ($4.0–7.5\text{ Hz}$, $0.25–2.0\text{ semitones}$).
  - **Spectral Formants & Monochromatic Tone Rejection:** Formant concentration ($150–4000\text{ Hz}$), singer's formant ($2500–3500\text{ Hz}$), and top-2 bin peak energy concentration check ($>80\%$ triggers pure-synth/sine rejection).
  - **Envelope Modulation:** $3.0–8.0\text{ Hz}$ syllabic modulation tracking via bandpass-filtered Hilbert envelope.
  - **Categorical Activity Classification:** Multi-evidence Bayesian fusion into `VocalLikely`, `InstrumentalLikely`, `Ambiguous`, and `Silence` with temporal smoothing ($300\text{ ms}$ minimum duration, $200\text{ ms}$ gap bridging).
  - **Continuous Phrase Modeling:** Sustained singing phrase detection with $250\text{ ms}$ natural reverb decay tail modeling, continuous phrase classification (`ShortSpokenIntro`, `AdLibOrHook`, `MainSustained`), and candidate instrumental mixing windows.
  - **Musical Structure Intelligence:** Bounded $O(B)$ beat-synchronous self-similarity matrix ($K=64$ beats bandwidth), Foote checkerboard novelty convolution ($L=4$) fused with energy and vocal state deltas, downbeat/beat snapping, acoustic boundary classification, and semantic section categorization (`Intro`, `HighEnergy`, `Breakdown`, `Drop`, `VocalActive`, `InstrumentalBed`, `RepeatedSection`, `Outro`, `Silence`).
- **Verification:** 9 dedicated ground-truth MIR tests (5 vocal + 4 structure) verifying precision, recall, F1, vibrato detection, monochromatic synth rejection, entry/exit detection, boundary snapping, and repetition discovery without Intro/Outro corruption.
- **Performance:** Release benchmarks confirm Profile G throughput of **$49.69\times$ real-time** under 16-thread contention ($24.8\times$ faster than the $2.0\times$ requirement), Profile D of **$75.55\times$ real-time** on 2 simulated cores, and Profile H upstream baseline incurring **$0.00\text{ ms}$ CPU and $0.00\text{ KiB}$ memory overhead**.

### Phase 5: Harmonic, Melodic & Energy Compatibility Intelligence *(COMPLETED & VERIFIED)*
- **Objectives:** Compute 12-bin log-frequency HPCP chromagrams, reference tuning offset estimation ($[-50.0, +50.0]\text{ cents}$), global/regional musical key and mode (Camelot & Open Key circular mapping), local chord candidate recognition with median smoothing, key modulation detection, dominant melodic pitch evidence and interval consonance, Plomp-Levelt psychoacoustic dissonance over top $N \le 8$ peaks, dominant bassline clash detection ($0.05$ score penalty on minor 2nd collision), macro/micro energy trajectory modeling, and pairwise multi-dimensional musical compatibility evaluation.
- **Scope:** `src/automix/analysis/harmony/` (14 specialized modules).
- **Prerequisites:** Phase 2 STFT/spectral features, Phase 3 beat-synchronous framing, and Phase 4 vocal/structural boundaries.
- **Acceptance Criteria:**
  - Correctly identifies major/minor keys on synthetic chord progressions and scores compatible Camelot pairs (same key, ±1, relative major/minor) significantly higher than semitone/tritone clashes.
  - Natural minor adaptation correctly resolves relative major/minor ambiguity in modern electronic/pop music ($r=0.961, \text{conf}=0.975$ on A Minor).
  - Local overlap dissonance score detects mid-window key changes or clashing melodies even when global keys appear compatible.
  - Zero heap allocations during steady-state harmonic analysis; bounded memory footprint ($273 - 724\text{ KiB}$/min).
- **Verification:** 7 dedicated automated synthetic unit tests verifying reference tuning, Camelot distance, key estimation, chord recognition, dissonance/bass clash, pairwise compatibility, and silence/noise rejection.
- **Performance:** Release benchmarks confirm Profile G throughput of **$38.71\times$ real-time** under 16-thread contention ($19.3\times$ faster than the $2.0\times$ requirement), Profile E of **$81.15\times$ real-time**, and Profile H upstream baseline incurring **$0.00\text{ ms}$ CPU and $0.00\text{ KiB}$ memory overhead**.

### Phase 6: Intelligent Transition Candidate Generation & Scoring *(COMPLETED & VERIFIED; see `PHASE_6_REPORT.md`)*
- **Objectives:** Implement the transition planner that synthesizes all musical features (beats, phrases, vocals, harmony, energy, endings, buffer health) to generate candidate transition plans across styles (`GaplessHandoff`, `ShortSmoothFade`, `EnergyAlignedFade`, `BeatAlignedBlend`, `DownbeatAlignedBlend`, `PhraseAlignedBlend`, `VocalAwareHandoff`, `InstrumentalBedBlend`, `BassSwapTransition`, `FilterAssistedTransition`, `EchoAssistedExit`, `TempoSynchronizedTransition`) and select the highest-scoring plan with explainable score breakdown.
- **Scope:** `src/automix/planner/` (17 specialized modules: `styles`, `types`, `context`, `windows`, `duration`, `alignment`, `vocals`, `harmony`, `energy`, `constraints`, `confidence`, `scoring`, `candidates`, `selection`, `fallback`, `diagnostics`, `tests`).
- **Prerequisites:** Phases 2–5 feature schemas and Phase 1 `DualDeckMixer` plan execution interface.
- **Acceptance Criteria:**
  - Produces variable, music-dependent transition durations ($0.35\text{ s}$ to $16.0\text{ s}$) and distinct styles across synthetic scenario pairs (matched dance beats, incompatible tempos, vocal-heavy outro -> vocal-heavy intro, cold ending, silence).
  - Never clips meaningful vocals unnecessarily; avoids simultaneous singing overlaps.
  - Planning completes in $< 2\text{ ms}$ per track pair (measured $1.45\text{ ms}$ on standard profile, $0.38\text{ ms}$ on lightweight).
  - Strictly distinguishes currently executable Phase 1–5 styles from advisory future styles (Phase 7–10).
- **Verification:** 9 dedicated automated synthetic tests verifying matched BPM, vocal clash avoidance, buffer starvation, capability rejection, small/medium/large BPM deltas, meter mismatches, 4 vocal regimes, cold endings/silence, and a 500-iteration stress/determinism suite.
- **Performance:** $1.45\text{ ms}$ average planning latency; zero heap allocations on real-time mixer thread.

### Phase 6.1: Real-World Listening Validation & Intelligent AutoMix Audit *(IMPLEMENTED & VERIFIED; Ready for User Evaluation — see `PHASE_6_1_REPORT.md`)*
- **Objectives:** Execute end-to-end integration audit of live playback pipeline, wire background analysis feed to live tracks, enable dynamic transition re-planning upon timeline arrival, normalize base scoring weights to exact 1.000, reconcile vocal overlap bounds, deliver 3 evaluation playback modes (A, B, C), provide developer PowerShell launcher and real-time resource monitor, and establish 32-transition listening test matrix.
- **Phase 6.1-B Audible Blend Resolution:** Diagnosed and resolved live audible blend failure. Fixed DualDeckMixer early EOS drop to prevent premature schedule abandonment. Verified Mode B baseline with 5000ms equal-power crossfade and atomic overlap telemetry (`both_decks_audible_frames`). See `PHASE_6_1_B_BLEND_FAILURE_AUDIT.md`.
- **Phase 6.1-C Intelligent Selection & Stability Resolution:** Solved scoring inversion where 0.35s near-gapless candidates outscored musical blends due to lack of transition utility. Removed 0.35s candidate constant, set minimum candidate duration to 1.00s, added Transition Utility objective, and instituted controller replacement stability rules (preventing downgrades to gapless and requiring candidate score monotonicity). See `PHASE_6_1_C_TRANSITION_SELECTION_AUDIT.md`.
- **Scope:** `src/automix/controller.rs`, `src/automix/mod.rs`, `src/automix/mixer.rs`, `src/automix/diagnostics.rs`, `src/automix/planner/{scoring,vocals,candidates,styles,fallback,duration,selection}.rs`, `scripts/automix-listening-test.ps1`, `scripts/monitor-automix-resources.ps1`, `docs/automix/`.
- **Status:** Automated gates 100% verified (776 passed, 0 failures, 48 ignored; 0 Clippy warnings; release binary built). User real-world listening evaluation passed 7/12 criteria and failed 5/12 (Transition timing, Vocal entry, Vocal exit, Beat alignment, Harmonic compatibility), triggering Phase 6.2 remediation.

### Phase 6.2: Real-World Musical Intelligence Accuracy, Transition Timing, Vocal Awareness, Harmonic Compatibility & Planner Refinement *(COMPLETED — `b06d6e4`; see `PHASE_6_2_REPORT.md`)*
- **Objectives:** Root-cause audit and targeted remediation of all 5 failed Phase 6.1 listening criteria plus Phase 6.1-B/C planner/controller/mixer weaknesses without introducing Phase 7–10 DSP.
- **Key Fixes:** Enabled live STFT vocal formants in `AnalysisWorker`; bounded `Ambiguous` phrase gaps ($\le 300\text{ ms}$) and sustained `first_main_entry` ($\ge 1.5\text{ s}$); fixed quadratic HFC, unnormalized FFT log-flux compression, 4× ACF lag horizon, and flat-top super-Gaussian tactus prior; fixed signed circular beat phase & beat-snapped triggers (`out_start = a_beat - b_first_beat`); replaced `[0..240s]` feeder with role-scoped `Incoming`/`Outgoing` 30–60 s windows, `source_offset_secs`, promoted Deck B->A outro analysis, and non-clamping `FeatureTimeline`; added 4×-decimated bass FFT (`~5.38 Hz/bin`), window-scoped melody/chord slicing, and 85%-local envelope-weighted harmonic scoring; removed artificial 3–8 s bias / 1.00 s floor; implemented same-feature-set `reevaluate_plan` + hysteresis (`+0.04`) + active/imminent (`< 150 ms`) protection; hardened early EOS in `DualDeckMixer`; separated `both_decks_pcm_frames` from true post-gain `both_decks_audible_frames`; and added `--automix-preview` offline real-music WAV/JSON/MD preview CLI.
- **Verification:** **789 passed, 0 failed, 48 ignored**, **0 Clippy warnings**, Release Profiles A–G **`43.25×–80.20×` RT**, planner **`513.33 µs/plan`**, Profile H disabled `0.00 ms` / `0.00 KiB`.

### Phase 6.3: Multi-Agent Structural Intelligence, Proactive Analysis, Adaptive Musical Sequencing & Production Execution *(IMPLEMENTED & AUTOMATED GATES VERIFIED; Awaiting User Listening Evaluation — see `PHASE_6_3_REPORT.md`)*
- **Objectives:** Remediate all 8 live production playback log observations (`4.1`–`4.8` from Gen 12->13), introduce proactive bounded prefetch-time analysis, multi-resolution full-track structural fingerprints (`CompactStructuralContext`), arbitrary-N repetition families with verse/climax/future-content protection, incoming intro importance, silence-aware audible overlap scoring, executable nonzero incoming entry & early outgoing exit, seek ring priming, isolated per-transition RT telemetry, and independent multi-agent QA + adversarial hardening — strictly without Phase 7–10 DSP.
- **Verification:** **850 passed, 0 failed, 48 ignored**, **0 Clippy warnings**, **Agent 11 Independent Adversarial Verdict = `GO` (0 open P0/P1 across 3 review rounds)**, Release Profiles A–H & affinity & 500-cycle benchmarks verified (`PHASE_6_3_BENCHMARKS.md`). Subjective real-world listening acceptance remains **`MANUAL VERIFICATION REQUIRED`** (`PHASE_6_3_MANUAL_LISTENING_GUIDE.md`).

### Phase 7: Adaptive Pitch-Preserving Tempo Synchronization *(NEXT UP — Strictly Suspended pending Phase 6.3 User Listening Approval; DO NOT IMPLEMENT YET)*
- **Objectives:** Integrate independent per-deck pitch-preserving time stretching (benchmarking Signalsmith Stretch vs SoundTouch vs upstream WSOLA), supporting smooth BPM ramp envelopes (e.g., Track A gently ramps halfway toward Track B, Track B enters at matched BPM and ramps smoothly to native BPM) within musically safe stretch caps (e.g., ±6–8%, tighter for vocals/acoustic).
- **Scope:** `src/automix/dsp/stretch.rs` wired per-deck into `DualDeckMixer`.
- **Prerequisites:** Phase 1 dual-deck mixer + Phase 6 tempo-ramp curve in `TransitionPlan`.
- **Acceptance Criteria:**
  - Zero-cost bit-exact passthrough when `ratio == 1.0`.
  - Measurable pitch stability (±5 cents) and minimal transient smear on drum+vocal test signals over ±6% stretch.
  - Sample-accurate beat phase stays locked within <= 5 ms across an entire 16-bar beat-matched overlap.
  - Clean composition with upstream user `speed` slider (`effective_speed = user_speed * deck_automix_ratio`).
- **Regression Tests:** Pitch-preservation sine/chord tests, impulse transient alignment tests, dynamic ratio-ramp click-freedom tests.
- **Performance Validation:** <= 1.5 pp CPU increase during active dual-deck stretch in Release; zero allocations in audio callback.
- **Risks:** C++ FFI build complexity across Windows MSVC/Linux/macOS (mitigate with clean `cc` build script and pure-Rust WSOLA fallback).
- **Rollback Strategy:** Compile/runtime fallback to upstream `tempo::Tempo` or disabling tempo-sync styles.

### Phase 8: Dynamic EQ, Gain Automation & Transition Effects
- **Objectives:** Implement real-time-safe per-deck 3-band Linkwitz-Riley / biquad dynamic EQ (phase-coherent bass swapping, midrange vocal pocket), resonant HPF/LPF filter sweeps, smooth gain envelopes (equal-power, S-curve), and a shared tempo-synced echo/delay + subtle algorithmic reverb bus for bridging incompatible tempos/keys or cold endings.
- **Scope:** `src/automix/dsp/{eq,filters,envelopes,fx_bus}.rs`.
- **Prerequisites:** Phase 1 & Phase 7.
- **Acceptance Criteria:**
  - Zero clicks/zipper noise during parameter sweeps (verified via second-derivative discontinuity tests, matching upstream `eq.rs` testing rigor).
  - Bass-swap combined low-end energy remains within ±1.5 dB of single-deck reference (no +6 dB bass buildup or dip).
  - Denormal-free and NaN-safe; zero allocations on callback thread; feeds cleanly into upstream `Bridge` (`eq`, `stereo`, `limiter`).
- **Regression Tests:** Frequency-response tests, bass-swap sum flatness, filter-sweep stability, denormal/NaN recovery, echo tail decay.
- **Performance Validation:** <= 0.8 pp CPU during active transition; 0% when outside transition (bypassed).
- **Risks:** Resonant filter instability at low sample rates (22.05 kHz); enforce `0.45 * sample_rate` Nyquist clamps as in upstream `src/audio/eq.rs`.
- **Rollback Strategy:** Bypass per-deck EQ/FX bus -> pure equal-power gain crossfade.

### Phase 9: Context-Aware Vocal Mixing
- **Objectives:** Combine vocal phrase intervals (Phase 4), harmonic/melodic compatibility (Phase 5), and dynamic midrange EQ/ducking (Phase 8) to handle all four vocal regimes (I->I, V->I, I->V, V->V) cleanly without unnecessary vocal removal or collisions.
- **Scope:** Refinement across `src/automix/planner/` and `src/automix/dsp/`.
- **Prerequisites:** Phases 4, 5, 6, 8.
- **Acceptance Criteria:**
  - Clashing vocal-to-vocal overlaps are automatically shifted to instrumental windows or shortened to clean phrase/echo exits.
  - Harmonically compatible vocal-to-vocal overlaps apply subtle complementary midrange carving and verified loudness balance.
  - Zero premature cutoffs of outgoing vocal phrases when sufficient outro headroom exists.
- **Regression Tests:** Multi-regime vocal synthetic test suite (4 regimes × compatible/clashing keys).
- **Performance Validation:** Zero additional real-time cost over Phase 8.
- **Risks:** False positives/negatives in vocal detection causing conservative transitions; tune confidence weighting conservatively (prefer clean exit over vocal collision).
- **Rollback Strategy:** Fall back to conservative non-vocal-overlap scheduling flag.

### Phase 10: Selective AI Stem Separation (Tier 3)
- **Objectives:** Implement window-scoped local AI stem separation (transition window + 2–4 s context margin only, never full tracks) via `ort` (DirectML on Windows / CoreML on macOS / CPU fallback), invoked automatically only when Tier 1/2 scoring shows clear musical benefit (e.g., vocal-over-instrumental bridge or resolving an otherwise unavoidable vocal clash) and `ResourceManager` approves.
- **Scope:** `src/automix/ai/stems.rs` + multi-stem deck feeding in `DualDeckMixer`.
- **Prerequisites:** Phase 4 ORT runtime, Phase 9 vocal mixing, verified GPL-compatible model weights & opt-in on-demand model downloader (following upstream `node.rs`/`ytdlp.rs` SHA-256 verification pattern).
- **Acceptance Criteria:**
  - Separates a 16–20 s stereo window within deadline (< 1.5 s on RTX 4070 DirectML; gracefully skipped if estimated time exceeds remaining track budget).
  - Zero GPU/VRAM retention after separation finishes or when gaming/rendering is active.
  - Stem recombination (`vocals + instrumental` or 4-stem sum) aligns sample-accurately with unseparated track edges with click-free crossfade into/out of stem window.
- **Regression Tests:** Window-edge seam continuity test, deadline-abort fallback test, model-absent graceful degradation test.
- **Performance Validation:** Peak VRAM <= 1.2 GB during short burst, 0 MB idle; zero audio dropouts.
- **Risks:** Model weight redistribution size/licensing; DirectML driver edge cases; stem bleed artifacts (mitigate with conservative dry/wet blending and strict musical-benefit threshold).
- **Rollback Strategy:** Tier 3 disabled -> engine operates seamlessly on Tier 1 + Tier 2.

### Phase 11: Adaptive Resource Management & Scheduling
- **Objectives:** Build the production `ResourceManager` (Windows 11 power/battery, GPU 3D/VRAM telemetry via DXGI/PDH/NVML, CPU load, memory pressure, foreground gaming/3D workload detection) and bounded `AnalysisScheduler` with below-normal thread priority, instant generation cancellation, and strict deadlines.
- **Scope:** `src/automix/{resources,scheduler}.rs` (with cross-platform trait + Windows/Linux/macOS probes).
- **Prerequisites:** Phases 1–10.
- **Acceptance Criteria:**
  - Verified live stress tests alongside GPU/CPU synthetic load (simulating VALORANT / Unreal / Blender): Tier 3 and GPU EP automatically disengage within 2 s, VRAM drops to ~0 MB, and playback remains glitch-free.
  - On battery power, Tier 3/GPU automatically disengages.
  - Rapidly skipping 20 tracks in a row leaks zero tasks, zero threads, and cancels obsolete analyses within < 100 ms.
- **Regression Tests:** Simulated resource-pressure policy unit tests + rapid-skip cancellation stress test.
- **Performance Validation:** Steady-state scheduler overhead < 0.1% CPU; bounded thread count (<= 2 analysis workers).
- **Risks:** Platform telemetry API latency or permissions on Windows (use non-admin Win32/DXGI/PDH APIs only).
- **Rollback Strategy:** Conservative static policy (Tier 1 only, 1 low-priority worker).

### Phase 12: Persistent Analysis Caching & Performance Optimization
- **Objectives:** Add bounded SQLite (`rusqlite`, WAL mode) feature cache (`data_dir()/automix_cache.db`, default cap 64 MB, LRU eviction, schema versioning), profile CPU/RAM hotspots across analysis and DSP, and tune steady-state overhead to meet provisional targets (<= 1–2 pp CPU, ~30–80 MB RAM).
- **Scope:** `src/automix/cache.rs` + SIMD/buffer optimizations across `src/automix/`.
- **Prerequisites:** Phase 11.
- **Acceptance Criteria:**
  - Cache hit skips Tier 1/2 analysis in < 2 ms (off audio thread); cache never exceeds configured byte cap; corrupt DB auto-recreates cleanly.
  - Meets provisional performance targets measured against Phase 0 baseline in Release build.
- **Regression Tests:** Cache round-trip, schema migration/invalidation, LRU eviction cap, and corrupt-file recovery tests.
- **Performance Validation:** Full Release benchmark delta report vs `PERFORMANCE_BASELINE.md`.
- **Risks:** SQLite write contention during rapid queue browsing (mitigate with single dedicated writer / WAL mode / off-audio-thread access).
- **Rollback Strategy:** In-memory ephemeral cache only.

### Phase 13: Minimal AutoMix UI Integration
- **Objectives:** Add the single **AutoMix** toggle to Settings › Playback (persisted in `app.ron`), coordinate cleanly with manual Crossfade/Gapless/Jam states, add i18n strings (`locales/en-US/` via `tr!` per `CONTRIBUTING.md`), and expose an opt-in developer diagnostics view (`src/automix/diagnostics.rs`).
- **Scope:** Minimal additions to `src/ui/{mod,pages,playback,responses}.rs` and `locales/en-US/`.
- **Prerequisites:** Phase 12.
- **Acceptance Criteria:**
  - Single toggle enables/disables AutoMix cleanly at runtime without restart.
  - Turning AutoMix off stops all background analysis and restores exact upstream behavior.
  - All user-visible strings use `tr!`; no unrelated UI redesigns.
- **Regression Tests:** Settings persistence round-trip (`app.ron`), mode-switching state-machine tests, `cargo clippy --locked --all-targets -- -D warnings`.
- **Performance Validation:** Zero UI frame-rate regression.
- **Risks:** State desync when user toggles AutoMix mid-transition (finish or 40 ms fade-out cleanly before switching path).
- **Rollback Strategy:** Revert thin UI toggle wiring.

### Phase 14: Musical Quality Validation & Multi-Genre Listening Tests
- **Objectives:** Conduct structured subjective and objective musical quality evaluation across diverse genres (Electronic/House/Techno, Pop, Hip-Hop/R&B, Rock/Metal, Acoustic/Folk, Classical/Jazz, Ambient, Live recordings, Podcasts/Spoken Word) and tune scoring weights, stretch bounds, and EQ/FX curves.
- **Scope:** Offline batch evaluation harness + listening test protocol + parameter tuning.
- **Prerequisites:** Phase 13.
- **Acceptance Criteria:**
  - Documented multi-genre listening scorecard showing >= 90% smooth/musical transitions and 0% jarring vocal clashes or tempo artifacts across curated test playlists.
  - Verified graceful handling of hard pairs (e.g., 140 BPM EDM -> 75 BPM acoustic ballad, cold endings, podcast episodes).
- **Regression Tests:** Updated golden planner scenarios capturing all tuning improvements.
- **Performance Validation:** Re-verify CPU/RAM/GPU budgets under real streaming sessions.
- **Risks:** Over-tuning for dance music at the expense of rock/classical/acoustic (enforce multi-genre scorecard balance).
- **Rollback Strategy:** Versioned parameter presets allowing immediate revert of scoring weights.

### Phase 15: Regression Testing, Production Stabilization & Packaging
- **Objectives:** Full regression pass across all upstream + AutoMix features, long-duration soak testing (multi-hour playback, device hot-plug, AirPlay switching, sleep/wake, gaming coexistence), license/attribution verification, and release packaging checks (`installer/ytm-rs.iss`, portable zip, Linux/macOS CI).
- **Scope:** End-to-end QA, crash/leak audit, documentation finalization.
- **Prerequisites:** Phase 14 sign-off.
- **Acceptance Criteria:**
  - Zero test failures, zero clippy warnings, clean Release build, zero memory leaks over 4+ hour soak, verified GPL-3.0 compliance & upstream attribution.
- **Regression Tests:** Complete automated suite + full manual verification checklist (every upstream feature in Phase 0 Section 9 + AutoMix scenarios).
- **Performance Validation:** Final Release performance report compared side-by-side against Phase 0 `PERFORMANCE_BASELINE.md`.
- **Risks:** Windows Fat-LTO release memory requirements on CI/local machines; native dependency packaging across OS targets.
- **Rollback Strategy:** Release gating holds merge/tag until all criteria pass.
