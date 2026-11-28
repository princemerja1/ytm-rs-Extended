# YTM-RS Extended — Local Harmonic & Bass Accuracy Validation (`LOCAL_HARMONIC_VALIDATION.md`)
## Phase 6.2 High-Resolution Bass FFT, Window-Scoped Chords/Melodies & Envelope-Weighted Compatibility

---

## 1. Defects Identified and Repaired

### 1.1 Coarse Sub-Bass Frequency Resolution (`worker.rs`, `harmony/mod.rs`, `harmony/bass.rs`)
- **Prior Bug:** Dominant bass extraction reused the main 1024-pt STFT at 22.05 kHz (`21.53 Hz/bin`). At sub-bass frequencies ($32–150\text{ Hz}$), adjacent semitones are separated by only $2–8\text{ Hz}$—making it physically impossible to separate a C2 ($65.41\text{ Hz}$) from a C#2 ($69.30\text{ Hz}$) semitone clash!
- **Fix:**
  - `worker.rs`: Added a lightweight 4×-decimated (box-averaged low-pass) 1024-pt bass FFT (`5.38 Hz/bin` at 22.05 kHz, `3.91 Hz/bin` at 16 kHz) with log-magnitude parabolic sub-bin interpolation across $32–250\text{ Hz}$, achieving sub-Hz pitch accuracy down to C1 ($32.7\text{ Hz}$) at negligible CPU cost.
  - `harmony/mod.rs`: Added `analyze_with_bass` accepting high-resolution bass peaks, applied tuning-shift compensation, passed actual per-frame `bass_pc` into `ChordRecognizer::recognize`, and propagated `source_offset_secs` into all `chords`, `regional_keys`, `melodies`, and `bass_notes`.

### 1.2 Whole-Track Melody Slicing & Ignored Chords (`harmony/compatibility.rs`)
- **Prior Bug:**
  1. `PairwiseCompatibilityEvaluator` passed the entire track's `melodies` slice into melodic compatibility instead of restricting to `[window_a]` and `[window_b]`.
  2. `chord_compat` ignored `harmony.chords` completely and only evaluated static average chroma cosine.
  3. Global key carried 40% weight even when an outro modulated to a different key than the song's global key.
  4. Bass clash evaluation ignored occupancy, gain curve weighting, and pitch confidence.
- **Fix:**
  - Replaced whole-track melody slicing with zero-allocation binary-search slicing (`slice_melodies` via `partition_point`) strictly bounded to `[window_a]` and `[window_b]`.
  - Implemented `PairwiseCompatibilityEvaluator::evaluate_with_envelope`:
    - Samples time-aligned local overlap slices weighted by the active crossfade gain product `g_a(p) * g_b(p)` (weighting the overlap midpoint highest, where both decks are simultaneously audible).
    - Evaluates true chord-to-chord root/quality compatibility directly from `harmony.chords` alongside local HPCP chroma cosine and Plomp-Levelt dissonance.
    - Prefers `regional_keys` covering `[window_a]` / `[window_b]` over `global_key`.
    - Weights bass clash by low-end occupancy, pitch confidence, and crossfade gain overlap.
    - Reports explicit window `coverage` and `confidence` (never inflating uncovered windows).

### 1.3 Local-First Planner Weighting (`planner/harmony.rs`)
- **Prior Bug:** Planner blended global key compatibility too heavily (40%), allowing two tracks with compatible global keys to look safe even when their outro and intro clashed by a semitone.
- **Fix:** Wired `planner/harmony.rs` to `evaluate_with_envelope`, prioritizing local overlap harmonic compatibility (**85%**) over global key compatibility (**15%**).

---

## 2. Automated Verification Matrix (`PASS`)

| Test Case | What Is Verified | Status |
|---|---|---|
| `test_6_2_07_local_harmonic_chord_melody_and_bass_accuracy` | Full `AnalysisWorker::analyze_sync` on C Major (`C2=65.41 Hz` bass + C-E-G), C# Major (`C#2=69.30 Hz` bass + C#-F-G#), and G Major (`G2=98.00 Hz` bass + G-B-D) | High-res decimated bass FFT accurately resolves C2 vs C#2 semitone difference (pitch class 0 vs 1); C vs G scores strongly compatible while C vs C# triggers severe local harmonic & semitone bass clash penalty | **PASS** |
| `test_6_2_02_missing_feature_coverage_does_not_inflate_scores` | `PairwiseCompatibilityEvaluator::evaluate` on uncovered outro window `[180..186s]` | Reports `coverage < 0.10` and `confidence < 0.15` | **PASS** |
| `test_6_2_01_analysis_source_coverage_and_offset_timestamps` | Full `AnalysisWorker::analyze_sync` with `offset = 224.0s` | All `harmony.chords` and `harmony.bass_notes` preserve absolute timestamps $\ge 223.9\text{ s}$ | **PASS** |
| Phase 5 `harmony::tests` (7 tests) | Tuning cents, Camelot distance, natural minor key, chords, Plomp-Levelt dissonance, bass clash, silence/noise rejection | All 7 Phase 5 harmonic tests pass | **PASS** |

---

## 3. Limitations & Next-Phase Boundary

- Phase 6.2 fixes harmonic *detection and scoring* so the planner avoids blending clashing local chords/basslines (favoring shorter fades or `GaplessHandoff`). It does **not** add Phase 8 dynamic EQ / bass-swap crossovers or pitch shifting, which remain strictly out of scope for Phase 6.2.
- Perceptual harmonic compatibility on real songs remains **MANUAL VERIFICATION REQUIRED** in the Phase 6.2 listening re-test.
