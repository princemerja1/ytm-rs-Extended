# YTM-RS Extended — Rhythm Accuracy Validation (`RHYTHM_ACCURACY_VALIDATION.md`)
## Phase 6.2 Rhythmic Extraction, Onset Detection, Tempo & Beat Alignment Validation

---

## 1. Defects Identified and Repaired

### 1.1 Quadratic High-Frequency Content (HFC) Dominance (`stft.rs`, `onset.rs`)
- **Prior Bug:** `StftProcessor` computed `hfc = sum((k + 1) * mag^2)`, which grew quadratically with magnitude and bin index ($10^3–10^4\times$ larger than linear `spectral_flux`). As a result, `OnsetDetector` tracked 16th-note hi-hats, cymbals, and vocal sibilants while ignoring kick drums and snares.
- **Fix:**
  - `stft.rs`: Replaced quadratic HFC with linear normalized HFC `((k + 1) / bins) * mag`. Added scale-aware log-magnitude spectral flux (`log_gamma = 50.0 / n_fft`, accounting for unnormalized `realfft` magnitudes) split into `low_band_flux` ($30–250\text{ Hz}$), `mid_band_flux` ($250–2500\text{ Hz}$), and full-band `log_spectral_flux`.
  - `onset.rs`: Combined bands inversely proportional to bin count (`0.55 * low_band_flux + 0.035 * mid_band_flux + 0.005 * log_spectral_flux + 0.08 * ln(1 + hfc_diff)`), restoring strong kick/snare contrast over dense 16th-note hi-hats while preserving backwards-compatible fallback for synthetic `SpectralFeatures`. Added `set_time_offset(offset_secs)` for absolute source timestamps.

### 1.2 Autocorrelation Lag Truncation & Tactus Prior Distortion (`periodicity.rs`)
- **Prior Bug:**
  1. `acf` computed lags only up to `max_lag = ceil(60 / min_bpm / hop)` (~52 frames / 1.2 s), silently dropping `2x`, `3x`, and `4x` bar harmonics for every tempo below 100 BPM (and `4x` for every tempo below 200 BPM).
  2. The steep Gaussian tactus prior (`sigma = 0.38` around 124 BPM) penalized 90–95 BPM hip-hop by ~25% against 123 BPM (`4/3` dotted-eighth) aliases.
  3. Re-adding uncompressed `frame.spectral_flux * 0.20` re-injected raw hi-hat variance.
- **Fix:**
  - Extended `acf_max_lag = (max_lag * 4).min(n / 2)` so all comb harmonics `[1.0, 2.0, 3.0, 4.0, 0.5]` with weights `[1.0, 0.55, 0.20, 0.35, 0.30]` evaluate across the full 50–220 BPM range.
  - Replaced steep Gaussian prior with a flat-top super-Gaussian tactus prior `0.25 + 0.75 * exp(-0.5 * (log2(bpm / 120.0) / 0.52)^4)`: keeps the 85–160 BPM musical plateau level (protecting 90–95 BPM hip-hop) while imposing ~75% suppression on 55–68 BPM half-time collapses.
  - Removed raw linear `spectral_flux * 0.20` injection.

### 1.3 Sub-Hop Beat Refinement, Beatless Intro Flagging & Honest Phrases (`beat.rs`, `phrase.rs`, `rhythm/mod.rs`)
- Added ±1-frame parabolic peak refinement to `BeatTracker` to reduce quantization jitter below half a hop ($\approx 11.6\text{ ms}$ at 22.05 kHz / hop 512).
- Tagged beats tracked through weak-onset regions (beatless pad intros, breakdowns, silence) as `is_inferred: true` with reduced confidence.
- Added `PhraseDetector::detect_with_evidence` using RMS delta and chroma cosine shift across bar boundaries with evidence-based confidence (replacing hardcoded 8-bar slicing and static `0.70` confidence).
- Propagated `timeline.source_offset_secs()` into all beat, downbeat, and phrase timestamps.

### 1.4 Signed Circular Beat/Downbeat Phase Math & Beat-Snapped Triggers (`alignment.rs`, `candidates.rs`)
- **Prior Bug:** `AlignmentEvaluator` computed `(|e_a| - |e_b|).abs()`, discarding sign (`+0.20s` vs `-0.20s` reported `0.00s` error instead of `0.10s` wrapped error!), defaulted missing beats to `0.0s`, and never snapped trigger points to `out_start = a_beat - b_first_beat`.
- **Fix:** Implemented zero-allocation `signed_phase_offset_iter` with circular wrap `((signed_a - signed_b + half_p).rem_euclid(period) - half_p).abs()`, octave-aware BPM delta (treating 70 vs 140 BPM as 0 drift), coverage-weighted `rhythm_confidence`, and explicit beat/downbeat-snapped trigger synthesis in `candidates.rs`.

---

## 2. Automated Verification Matrix (`PASS` on Synthetic Production Pipeline)

| Test Case | Pipeline Exercised | Target / Assertion | Status |
|---|---|---|---|
| `test_6_2_03_realistic_rhythm_multi_genre_accuracy` (EDM 128 BPM + loud 16th hats) | Full `AnalysisWorker::analyze_sync` (44.1 kHz stereo -> resample -> STFT -> Onset -> Rhythm) | Within ±2.5 BPM (or octave), `is_rhythmic == true` | **PASS** |
| `test_6_2_03` (Pop 116 BPM + loud 16th hats) | Full `AnalysisWorker::analyze_sync` | Within ±2.5 BPM (or octave), `is_rhythmic == true` | **PASS** |
| `test_6_2_03` (Hip-Hop 92 BPM + loud 16th hats) | Full `AnalysisWorker::analyze_sync` | Within ±2.5 BPM (not 123 BPM alias), `is_rhythmic == true` | **PASS** |
| `test_6_2_03` (Beatless 4 s pad intro -> 124 BPM) | Full `AnalysisWorker::analyze_sync` | Within ±2.5 BPM; $\le 1$ non-inferred beat in beatless intro | **PASS** |
| `test_6_2_04_signed_beat_phase_and_beat_snapped_alignment` | `AlignmentEvaluator` + `TransitionPlanner` | `+0.20s` vs `-0.20s` reports `~0.10s` error (not `0.0s`); 70 vs 140 BPM octave drift $\approx 0$; planner snaps beat-aligned trigger to $\le 35\text{ ms}$ | **PASS** |
| `test_6_2_01_analysis_source_coverage_and_offset_timestamps` | Full `AnalysisWorker::analyze_sync` with `offset=224.0s` | All beat/downbeat timestamps $\ge 223.9\text{ s}$ | **PASS** |
| Phase 3 `rhythm::tests` (14 tests: 120, 128, 90, 175 BPM, 3/4 waltz, swing, missing beats, silence/noise) | `RhythmAnalyzer` | Exact tempo, meter discrimination, $F_1 \ge 0.95$, conservative rejection | **PASS** |

---

## 3. Scope & Real-World Accuracy Disclaimer

- Synthetic multi-instrument validation proves the production DSP pipeline no longer collapses under broadband 16th-note hi-hats, resolves signed circular beat phase accurately, and preserves absolute outro timestamps.
- External annotated MIR dataset evaluation (e.g., Ballroom / GTZAN / SMC / Harmonix) is **NOT EXECUTED** (datasets are not bundled due to licensing/redistribution constraints; see `REAL_MUSIC_VALIDATION_HARNESS.md`).
- Perceptual beat alignment on real streaming songs remains **MANUAL VERIFICATION REQUIRED** via `PHASE_6_2_MANUAL_RETEST.md`.
