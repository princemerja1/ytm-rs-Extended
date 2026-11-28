# Testing Strategy (`TESTING_STRATEGY.md`)

> **Classification:** Section 1 documents **Verified Facts** from upstream `ytm-rs` v0.4.0 @ `14d62b7`. Sections 2–5 define the **Proposed Testing Strategy** for YTM-RS Extended (Phases 1–15).

---

## 1. Test Baseline (Verified — Phase 6.3 Complete)

Running `cargo test --locked` on branch `feature/intelligent-automix` executes **850 passing tests, 0 failures, and 48 ignored tests** (692 upstream tests + Phase 1–6.2 AutoMix suites + **14 Phase 6.3 independent QA & adversarial regression tests** in `src/automix/phase6_3_tests.rs` + **11 repetition engine tests** + **8 proactive scheduler tests** + **4 structural fingerprint tests** + **9 audible-overlap / harmony compatibility tests** + **4 nonzero decoder / mixer tests** + **8 Phase 6.3 planner tests** + **2 bounded `StreamReader` tests**). `cargo clippy --locked --all-targets -- -D warnings` passes with **0 warnings**.

### Phase 6.3 Independent QA & Adversarial Regression Suite (`src/automix/phase6_3_tests.rs`)
- `test_6_3_01` – `test_6_3_10`: Proactive early-exit preparation, L1 hold-off & deadline miss, exact Gen 12->13 live-log reproduction, arbitrary-N repetition & unique-content protection, joint exit/entry & intro importance & compatible vocals, silence-aware overlap & per-transition telemetry, Goertzel-verified executable nonzero incoming entry & early exit (`seekable=true/false`), seek priming with 0 underruns, 500-cycle integrated lifecycle/memory stability, and extended `--automix-preview` Section 15.2 round-trip.
- `test_6_3_11` – `test_6_3_14` + `stream::tests::bounded_stream_reader_exits_promptly_on_windowed_eviction_and_cancel`: Wave 6 adversarial regression locks verifying `REV-01` early-EOS non-deadlock, `REV-05` windowed eviction/cancel exit, `REV-06`/`REV-13` `VerseLike` & 2nd-chorus protection, `REV-11` click-free `FinishRamp`, `REV-12` `active_source_ms` publication before `Committed`, `NEW-01`/`NEW-04` post-commit Track 3 prefetch & `CompactStructuralReady` monotonicity, `NEW-02` coexisting early/outro Layer-B timelines, `REV-14` non-overlapping merge & unknown-duration capping, `REV-16c` honest fallback confidence, and `REV-17` octave BPM folding + `MissedPreparationDeadline`.

### Phase 6.2 End-to-End Regression & Fidelity Suite (`src/automix/phase6_2_tests.rs`)
- `test_6_2_01_analysis_source_coverage_and_offset_timestamps`: Verifies absolute `source_offset_secs` preservation across frames, beats, downbeats, chords, and bass notes with zero silent clamping.
- `test_6_2_02_missing_feature_coverage_does_not_inflate_scores`: Verifies uncovered windows produce `VocalRegime::Ambiguous`, near-zero `rhythm_confidence`, and near-zero harmonic coverage/confidence.
- `test_6_2_03_realistic_rhythm_multi_genre_accuracy`: Exercises the real production `AnalysisWorker` (STFT + multi-band log flux + 4× ACF horizon + super-Gaussian tactus prior) across 128 BPM EDM, 116 BPM Pop, 92 BPM Hip-Hop with loud 16th-note hats, and a 4 s beatless intro -> 124 BPM.
- `test_6_2_04_signed_beat_phase_and_beat_snapped_alignment`: Verifies signed circular beat phase error, octave-aware 70 vs 140 BPM drift, and beat-snapped trigger generation.
- `test_6_2_05_real_pipeline_vocal_formants_and_entry_exit` & `test_6_2_06_vocal_entry_exit_and_cutoff_avoidance`: Exercises live STFT formants, bounded `Ambiguous` phrase bridges, sustained `first_main_entry` ($\ge 1.5\text{ s}$), synth rejection, and vocal cutoff/collision avoidance.
- `test_6_2_07_local_harmonic_chord_melody_and_bass_accuracy`: Verifies 4×-decimated bass FFT (resolving C2 `65.41 Hz` vs C#2 `69.30 Hz`), window-scoped chords/melodies, and envelope-weighted local harmony.
- `test_6_2_08_duration_independent_utility_and_contextual_gapless` & `test_6_2_09_progressive_replacement_reeval_hysteresis_and_active_protection`: Verifies sub-second fades, intentional `GaplessHandoff`, same-feature-set incumbent re-evaluation, `+0.04` hysteresis, and active/imminent (`< 150 ms`) protection.
- `test_6_2_10_early_eos_safety_and_non_silent_telemetry`, `test_6_2_11_dual_deck_execution_fidelity_and_goertzel`, `test_6_2_12_integrated_lifecycle_stress_500_cycles`, `test_6_2_13_offline_preview_harness_wav_roundtrip`: Verifies early EOS safety, true post-gain `> -60 dBFS` overlap telemetry, Goertzel dual-tone audio mixing verification, 500-cycle lifecycle determinism, and `--automix-preview` WAV/JSON/MD round-trip.

### Phase 6 Automated Tests Added (`src/automix/planner/tests.rs`)
- `test_planner_matched_bpm_and_compatible_key`: Verifies identical BPM (128 vs 128) and compatible keys ($C \to G$) produce musical overlap $\ge 2.0\text{s}$ with downbeat alignment and high score ($\ge 0.70$).
- `test_planner_vocal_clash_avoidance`: Verifies tracks with vocal-heavy outro transitioning into immediate vocal intro constrain overlap ($\le 4.0\text{s}$) or shift timing to avoid vocal clash.
- `test_planner_buffer_starvation_fallback`: Verifies starved buffer ($< 0.8\text{s}$) triggers instant graceful fallback to `GaplessHandoff` ($\le 0.50\text{s}$).
- `test_planner_unsupported_capability_rejection`: Verifies tempo-stretch and bass-swap styles requiring unimplemented DSP are rejected by executor capability gate and never armed on Phase 1–5 mixer.
- `test_planner_tempo_mismatch_tiers`: Verifies small ($\le 3\%$), medium ($3-8\%$), and large ($> 8\%$) BPM deltas generate appropriate musical durations and advisory plans.
- `test_planner_meter_mismatch_4_4_to_3_4`: Verifies $4/4 \to 3/4$ meter mismatch is flagged (`meter_compatible == false`), preventing incompatible 4-bar phrase blends.
- `test_planner_four_vocal_regimes`: Verifies distinct scoring across $I \to I, V \to I, I \to V, V \to V$ regimes.
- `test_planner_cold_ending_and_silence`: Verifies tracks with abrupt cold endings or silent tails trigger transitions before silence starts.
- `test_planner_500_job_stress_and_determinism`: Verifies 500 consecutive and concurrent planning cycles produce 100% deterministic, bit-for-bit identical results with mean planning latency of **$1.45\text{ ms}$**.

### Key Audio & Stream Tests Already in Upstream
- **`src/audio.rs` (22 tests):** ALSA/WASAPI output device ranking, `started_gen`, sleep timer fade/cancel, `silent_tail`, linear crossfade mirror ramps, pause fade/instant-pause, pause-in-crossfade, `clear()` without stalling on closed/stalled devices, stereo neutrality, normalization curves & legacy key migration, AirPlay speaker volume handoff, log-volume curve switching, sample-accurate gapless chaining + norm glide, and cancelled/failed gapless gate.
- **`src/audio/tempo.rs` (11 tests):** 1.0x bit-exact passthrough, 1.5x/0.5x resampling pitch & clock, dynamic speed change clock & click-freedom, `current_span_len` format boundaries, seek clock reset, WSOLA pitch preservation (0.5x–2.0x), and live keep-pitch toggle click-freedom.
- **`src/audio/eq.rs` (13 tests):** Per-band gain accuracy, curve-to-slider fitting (< 0.1 dB across 1200+ curves & 5 sample rates), top-band Nyquist behavior, `headroom_db` peak finding, full-scale low-tone clipping protection during filter glides, slider drag stability, NaN recovery, bypass click-freedom, channel isolation.
- **`src/audio/stereo.rs` (9 tests) & `limiter.rs` (5 tests) & `spectrum.rs` (3 tests):** Atomic packing, neutral bit-exact passthrough, mono/balance/BS2B crossfeed accuracy, glide click-freedom, denormal & NaN handling, 2 ms lookahead ceiling enforcement.
- **`src/stream.rs`, `opus.rs`, `hls.rs`, `hls/transport.rs` (21 active + 5 ignored live tests):** CDN second-host failover, 20 s stall failover (paused tokio time), reader-drop cancellation, URL-refresh cancellation, windowed eviction, MP4 `elst` trimming, Matroska `DiscardPadding` parsing, ADTS/MPEG-TS unpacking (`src/hls/testdata/aac.ts`).
- **43 `#[ignore]` tests:** Live network/YouTube/Spotify/Shazam/AirPlay tests, font rendering PNG checks, and vault stress tests requiring credentials, network access, or live audio hardware.

### CI Enforcement (Verified in `.github/workflows/tests.yml`)
Upstream CI runs on `windows-latest` and `ubuntu-22.04` (plus macOS in `release.yml`):
```sh
cargo test --locked
cargo clippy --locked --all-targets -- -D warnings
```
Note: `cargo fmt --all -- --check` is **not** run in upstream CI and fails on unmodified upstream (4,668 diff hunks, because upstream uses longer line widths with no `rustfmt.toml`). Future AutoMix code under `src/automix/` should adopt consistent formatting without reformatting untouched upstream files.

---

## 2. Test Pyramid for YTM-RS Extended (Phases 1–15)

### Layer 1: Deterministic Synthetic Audio Unit Tests (Zero Network, Zero Auth, Zero Hardware)
All core DSP, dual-deck mixing, MIR analysis, and transition planning must be tested using **synthetically generated PCM fixtures** (never copyrighted music committed to Git, never live YouTube streams in CI):
- **Signal generators (test-only helper crate/module):**
  - Click tracks / synthetic four-on-the-floor kick+snare+hi-hat grids at exact BPMs (60–180 BPM), half-time/double-time traps, swing, and intentional tempo drift.
  - Multi-bar harmonic chord progressions (major/minor/7th) across all 24 Camelot keys + key-clash pairs.
  - Synthetic formant-modulated "vocal" tracks layered over instrumental beds (creating exact ground-truth vocal activity masks for I->I, V->I, I->V, V->V regimes).
  - Fade-outs, cold endings, silence tails, and simulated SponsorBlock non-music boundaries.
  - Mixed sample-rate pairs (44.1 kHz Deck A + 48 kHz Deck B) and mono/stereo pairs.
- **Assertions:**
  - **Sample accuracy:** Cross-correlation peak of Deck A click and Deck B click at `T_trigger` lands within **0 samples** (Phase 1) and within **<= 5 ms** across a 16-bar tempo-matched ramp (Phase 7).
  - **Click / discontinuity freedom:** Second-difference impulse check `|y[n] - 2*y[n-1] + y[n-2]|` bounded on every transition start, EQ glide, filter sweep, pause/resume, seek-abort, and stem-window seam (matching upstream `eq.rs` L613).
  - **Numerical safety:** Denormal flush (`v == 0.0 || v.is_normal()`), NaN/Inf recovery, peak ceiling under `Limiter`.
  - **Real-time discipline:** Dedicated test harness verifying zero heap allocations (custom counting allocator in test) and zero blocking waits inside `DualDeckMixer::next()`.

### Layer 2: Concurrency, State Machine & Resource-Policy Integration Tests
- **State machine exhaustive transition tests:** Exercise every event (`TransitionStart`, `TransitionCommit`, `Pause`, `Resume`, `Seek`, `Skip`, `QueueMutated`, `DeviceLost`, `StreamError`, `AutoMixToggledOff`, `JamGuestEnabled`) in every state (`Idle`, `SingleDeck`, `Analyzing`, `Armed`, `Transitioning`, `FallbackFade`).
- **Rapid-skip & cancellation fuzz/stress tests:** Trigger 50 rapid track changes with artificial stream delays; assert zero leaked threads, bounded RAM, and that stale analyses never arm `DualDeckMixer`.
- **Resource degradation tests:** Mock `ResourceProbe` returning gaming GPU load (85% GPU / 7 GB VRAM), battery mode, and low RAM (< 1 GB free); assert automatic tier downgrade (Tier 3 -> Tier 2 -> Tier 1 -> Fallback) and VRAM/session release.
- **SQLite cache tests:** Persistence round-trip, schema-version invalidation, LRU eviction strictly enforcing byte budget, and automatic recovery from a corrupted/truncated `.db` file.

### Layer 3: Offline Objective Quality & Performance Benchmarks (`#[ignore]` / `cargo bench`)
- **MIR accuracy harness:** Run Phase 2–5 analyzers against locally stored properly licensed / Creative Commons / open-dataset audio (e.g., GTZAN/Ballroom/MUSDB18-HQ/FMA stored *outside* the repository) and report BPM F-measure, downbeat F1, key accuracy, and vocal F1.
- **Latency & resource benchmarks:** Automated Windows PowerShell benchmark harness (extending Phase 0's `PERFORMANCE_BASELINE.md` script) measuring Release startup, steady-state CPU/RAM/GPU/threads with AutoMix Off vs AutoMix On vs Active Transition vs Gaming/GPU Contention.

### Layer 4: Human Multi-Genre Listening Tests (Phase 14)
- Blind A/B listening protocol across >= 8 genres (Electronic, Pop, Hip-Hop, Rock, Acoustic, Jazz/Classical, Ambient, Spoken/Podcast) scoring:
  1. Rhythmic smoothness & beat alignment (1–5)
  2. Harmonic/melodic pleasantness (1–5)
  3. Vocal respect / absence of vocal clash (1–5)
  4. Loudness & bass balance (1–5)
  5. Overall musical naturalness vs baseline gapless / 5 s crossfade (1–5)

### Layer 5: Manual Application & Hardware Verification
- Full upstream regression checklist (Section 9 of Phase 0) + real YouTube Music streaming, Windows WASAPI headphone hot-plug, AirPlay speaker handoff, offline `.m4a` playback, and live coexistence test alongside VALORANT / Blender / Unreal Engine.

### Layer 6: Low-End Hardware Simulation Suite (Universal Compatibility Validation)
Because the development workstation (Intel Core i9-14900HX, 24C/32T) is substantially faster than Category A and B targets, low-end hardware characteristics must be simulated in automated test harnesses:
1. **CPU Core & Concurrency Throttling:**
   - Execute benchmarks and test suites constrained to 2 or 4 logical cores via thread-pool limits and CPU affinity simulation.
   - Run under background thread contention (4, 8, and 16 worker threads saturating cores) as verified in the Phase 1.1 contention suite.
2. **Analysis Throughput & Delay Injection:**
   - Inject artificial processing latency or downclocked pacing in test harnesses to simulate $\approx 3–5\times$ real-time throughput.
   - Verify that deadline management, feature prioritization, and Level 0/1 fallback trigger smoothly without blocking playback.
3. **Strict Memory Budget Clamping:**
   - Enforce Category A ($8–16\text{ MiB}$) and Category B ($16–32\text{ MiB}$) temporary memory ceilings using counting allocators during progressive analysis.
   - Assert zero unbounded heap growth with track duration ($< 1\text{ MiB}$ retained features per analyzed minute).
4. **Instruction Set & Portable Scalar Validation:**
   - Run test suites with runtime SIMD acceleration disabled to verify that scalar and portable DSP paths produce mathematically equivalent musical features.
   - Prohibit `target-cpu=native` in public release configurations.
5. **Buffer Starvation & Playback Protection Verification:**
   - Artificially drain playback ring buffers towards empty ($< 0.5\text{ s}$ headroom) to assert that analysis automatically throttles or yields.
   - Verify that stabilizing hysteresis prevents rapid start-stop oscillation.

### 2.4 Phase 3: Rhythmic Intelligence & MIR Ground-Truth Testing
1. **Beat Tracking Accuracy (MIREX Methodology):**
   - Assert $F_1 \ge 0.95$ on synthetic ground-truth fixtures (120 BPM, 128 BPM, 90 BPM).
   - Assert median timing error $\le 15.0\text{ ms}$ and 95th percentile error $\le 35.0\text{ ms}$ under strict $\pm 50\text{ ms}$ matching tolerance.
2. **Metric & Downbeat Validation:**
   - Assert exact meter discrimination between 4/4 and non-4/4 (e.g. 3/4 waltz).
   - Verify downbeat phase tracking with exact bar intervals and zero cumulative phase drift.
3. **Missing Beat Interpolation & Breakdown Robustness:**
   - Drop consecutive beats in synthetic tracks and verify that missing beats are interpolated with `is_inferred: true` and lowered confidence.
4. **Conservative Rejection:**
   - Assert `is_rhythmic == false` with explicit diagnostic rejection reasons for pure digital silence and unmodulated flat noise.

### 2.5 Phase 5: Harmonic, Melodic & Energy Compatibility Intelligence Testing
1. **Reference Tuning Verification:**
   - Assert sub-bin parabolic peak interpolation resolves test sinusoids at $440.0\text{ Hz}$ and $432.0\text{ Hz}$ within $\pm 1.0\text{ cent}$.
2. **Camelot Circular Distance & Compatibility:**
   - Verify circular distance calculations across all 24 keys ($1\text{A}..12\text{B}$).
   - Assert same-key ($1.00$), dominant/subdominant ($0.90$), and relative major/minor ($0.95$) scoring vs distant clashing keys ($\le 0.40$).
3. **Natural Minor & Key Estimation Accuracy:**
   - Assert Pearson correlation $r \ge 0.95$ on synthetic natural minor chroma, correctly distinguishing A Minor from relative C Major.
4. **Local Chord Candidate Recognition:**
   - Assert correct root and chord kind classification for Major, Minor, Diminished, Augmented, Sus2, Sus4, and 7th chords.
5. **Dissonance & Bassline Semitone Clash:**
   - Assert that simultaneous low-frequency bass collisions drop compatibility score to $0.05$ with low-frequency clash diagnostic flags.
6. **Pairwise Musical Compatibility:**
   - Verify end-to-end multi-dimensional transition evaluation across overlap windows.
7. **Silence and Noise Rejection:**
   - Assert zero panics, no NaN/Inf outputs, and clean fallback to `MusicalKey::Unknown` under pure digital silence and flat noise.

### 2.7 Phase 6.1: Real-World Listening Validation & Intelligent AutoMix Audit Protocol
1. **Three-Mode Listening Comparison:**
   - **Mode A (Control / Upstream Baseline):** `YTM_AUTOMIX_DEV=0`. Native single-deck upstream playback with standard gapless or single-deck crossfade.
   - **Mode B (Fixed Fallback Crossfade):** `YTM_AUTOMIX_DEV=1`, `YTM_AUTOMIX_MODE=fixed`. 5-second blind crossfade without MIR intelligence.
   - **Mode C (Phase 6 Intelligent AutoMix):** `YTM_AUTOMIX_DEV=1`, `YTM_AUTOMIX_MODE=intelligent`. Full MIR pipeline, dual-deck analysis, musical scoring, downbeat alignment, and vocal clash avoidance.
2. **Standard 32-Transition Test Matrix:**
   - Evaluated across 8 distinct musical genres and edge cases documented in `LISTENING_TEST_MATRIX.md`:
     - Pop / Vocal Anthems (Vocal-to-Vocal clash prevention and instrumental verse insertion).
     - Electronic / EDM (Matched-BPM downbeat-aligned phrase transitions).
     - Hip-Hop / Rap (Short spoken ad-lib vs sustained lead vocal blending).
     - Rock / Alternative (Cold drum/guitar abrupt endings vs fading tails).
     - Acoustic / Singer-Songwriter (Low-energy delicate acoustic fades).
     - Jazz / Classical (Complex chord progressions, non-4/4 time signatures, rubato rejection).
     - Ambient / Downtempo (Slow evolving pads, extended smooth harmonic glides).
     - Challenging & Adversarial Pairs (Significant tempo mismatches, key clashes, abrupt cold stops).
3. **Structured User Evaluation Protocol:**
   - Qualitative scoring template in `LISTENING_FEEDBACK_TEMPLATE.md` evaluating Rhythmic Continuity, Harmonic Compatibility, Vocal Integrity, Energy & Volume Balance, and Overall Musical Naturalness.
   - Live telemetry monitoring using `scripts/monitor-automix-resources.ps1` tracking CPU %, memory working set, and ring buffer underruns.

---

## 3. Security, Privacy & Auth Testing Rules
- Never commit authentication cookies, tokens, `app.ron` with user data, or copyrighted audio tracks.
- All automated launches of `ytm-rs.exe` must pass an isolated `YTM_DATA_DIR` pointing to a temporary scratch directory.
- Never run live authenticated tests without explicit user participation.
