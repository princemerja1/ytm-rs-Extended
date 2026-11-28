# YTM-RS Extended — Musical Intelligence Accuracy Audit (`MUSICAL_INTELLIGENCE_ACCURACY_AUDIT.md`)
## Phase 6.2 Root-Cause Audit of Live Phase 2–6 Musical Failures

> **Baseline Audited:** Checkpoint `4364001` (`feature/intelligent-automix`) following User Listening Evaluation (`7/12` passed, `5/12` failed — **58.33% FAILED**).
> **Scope:** Source-backed root-cause inspection across `src/automix/analysis/`, `src/automix/planner/`, `src/automix/controller.rs`, `src/automix/mixer.rs`, and `src/automix/diagnostics.rs`.

---

## 1. Executive Summary of Failed Listening Criteria

During real-world listening validation of `4364001`, playback reliability, gain handling, audio stability, and overlap execution passed, but **five core musical intelligence criteria failed**:

1. **Transition timing**
2. **Vocal entry**
3. **Vocal exit**
4. **Beat alignment**
5. **Harmonic compatibility**

A direct source audit confirmed that the failures were caused by concrete, reproducible engineering defects in the production analysis, planner, and live controller wiring—many of which had been masked by unit tests that bypassed `AnalysisWorker`, `StftProcessor`, or `OnsetDetector`, or tested only synthetic mocks with zero source offset.

---

## 2. Root-Cause Findings Matrix

| # | Listening Failure | Component & File | Verified Defect in `4364001` | Phase 6.2 Remediation |
|---|---|---|---|---|
| **RC-1** | Vocal entry & Vocal exit | `src/automix/analysis/worker.rs:284` | `VocalAnalyzer::analyze` was called with `&[]` for `stft_magnitude_frames`, disabling `FormantAnalyzer` in production and hardcoding `formant_ratio = 0.50` on every frame of every real song. | Compute per-frame `FormantAnalyzer::evaluate(mags)` inside `AnalysisWorker` and pass real `FormantFeatures` via `VocalAnalyzer::analyze_with_formants` (plus on-the-fly STFT fallback if called directly). |
| **RC-2** | Vocal entry & Vocal exit | `src/automix/analysis/vocals/phrases.rs:49` & `entry_exit.rs` | Phrase merging loop extended phrases across unbounded consecutive `Ambiguous` frames (merging separate vocal sections over sustained synth pads), and `first_vocal_entry` treated short `< 1.5s` spoken/ad-lib intros identically to main sustained vocal entry. | Bounded `Ambiguous` bridge to $\le 300\text{ ms}$ (breath/consonant gaps only), trimmed trailing `Ambiguous` frames, and added `first_main_entry` requiring sustained duration $\ge 1.5\text{ s}$. |
| **RC-3** | Beat alignment | `src/automix/analysis/stft.rs:232`, `onset.rs:98`, `periodicity.rs:85` | (a) Unnormalized quadratic `HFC = sum((k+1) * mag^2)` swamped linear spectral flux by $10^3–10^4\times$, making onset detection hi-hat/cymbal dominated. (b) Unnormalized `ln(1 + 10*mag)` over-compressed kicks down toward noise floor. (c) `acf` max lag stopped at `60/min_bpm` (52 frames / 1.2 s), silently dropping 2×/3×/4× comb harmonics below 100 BPM. (d) Steep Gaussian tactus prior penalized 90–95 BPM hip-hop by ~25% vs 123 BPM dotted-eighth aliases. | Replaced HFC with normalized linear `(k+1)/N * mag`; added scale-aware `log_gamma = 50 / n_fft` multi-band flux weighted by band bin count; extended ACF lag horizon to `4 * max_lag` so 2×/3×/4× bar harmonics evaluate across 50–220 BPM; replaced steep Gaussian prior with a flat-top super-Gaussian plateau (`85–160 BPM`). |
| **RC-4** | Beat alignment | `src/automix/planner/alignment.rs:54` & `candidates.rs:66` | (a) Phase error used `(|e_a| - |e_b|).abs()`, discarding sign (`+0.20s` vs `-0.20s` falsely reported `0.00s` error!). (b) Missing beats defaulted to `0.0s` (perfect alignment). (c) Candidate triggers were never snapped to `out_start = a_beat - b_first_beat`. (d) `tempo_delta` lacked octave equivalence (70 vs 140 BPM penalized as 70 BPM mismatch). | Implemented signed circular phase offset (`signed_phase_offset_iter`), coverage-weighted `rhythm_confidence`, octave-aware BPM delta, and beat/downbeat-snapped candidate trigger generation (`out_start = a_beat - b_first_beat`). |
| **RC-5** | Transition timing & Outro blindness | `src/automix/controller.rs:731`, `timeline.rs:320`, `candidates.rs:66` | (a) `spawn_analysis_feeder` decoded `[0..240s]` (~92 MiB RAM!), completely missing outros of tracks $> 4\text{ min}$ and never analyzing the outro of Deck B after promotion to Deck A. (b) `frame_at_time` silently clamped out-of-range timestamps to the last analyzed frame. (c) `candidates.rs` anchored all transitions rigidly at `track_duration - overlap_duration`, ignoring `out_w.start_secs`, trailing silence, and `in_w.end_secs` (incoming pre-vocal intro). | Replaced feeder with role-aware bounded feeder (`Incoming`: opening 30–60 s; `Outgoing`: ending 30–60 s via `try_seek` or bounded rolling window with exact `source_offset_secs`). Triggered outgoing outro analysis on `TransitionCompleted`. Added `source_offset_secs` / `covers_time` to `FeatureTimeline` (no silent clamping). Rebuilt `candidates.rs` around musical anchors, trimmed trailing silence, and incoming pre-vocal intro matching. |
| **RC-6** | Harmonic compatibility | `src/automix/analysis/harmony/compatibility.rs:135`, `harmony/mod.rs`, `worker.rs:196`, `planner/harmony.rs` | (a) Melodic compatibility compared whole-track melody slices instead of `[window_a]` / `[window_b]`. (b) `chord_compat` ignored `harmony.chords` and only checked chroma cosine. (c) Global key held 40% weight over local overlap harmony. (d) Single 1024-pt STFT at 22.05 kHz (`21.5 Hz/bin`) could not resolve bass semitones below 200 Hz. | Sliced melodies strictly to `[window_a]` / `[window_b]` via binary search; implemented `evaluate_with_envelope` with gain-weighted time-aligned local chroma/dissonance/chord-to-chord evaluation; prioritized local overlap (85%) over global key (15%) with regional key preference; added 4×-decimated 1024-pt bass FFT (`~5.38 Hz/bin` + parabolic interpolation) for sub-Hz bass resolution down to 32 Hz. |
| **RC-7** | Utility bias, replacement rigidity & early EOS | `src/automix/planner/{scoring,duration,constraints,candidates}.rs`, `controller.rs`, `mixer.rs`, `diagnostics.rs` | (a) Artificial 3–8 s utility bonus + universal 1.00 s duration floor prevented sub-second fades and intentional `GaplessHandoff` on clashing/cold-ending pairs. (b) Raw L1-vs-L2 score comparison and rigid "never downgrade to gapless" rule trapped poor early plans. (c) Early EOS in `mixer.rs` did not guard `b_ready` or preserve remaining `got_a` PCM frames cleanly. (d) `both_decks_audible_frames` counted raw PCM presence rather than true post-gain non-silent (`> -60 dBFS`) overlap. | Removed artificial 3–8 s bias and 1.00 s floor; restored sub-second fades (`0.45s`/`0.85s`) and intentional `GaplessHandoff` (`10ms`) evaluated on merit; replaced raw score comparison with same-feature-set `reevaluate_plan` + safety override + unsuitable-incumbent (`< 0.50`) replacement + `+0.04` hysteresis + active/imminent (`< 150ms`) protection; fixed early EOS in `mixer.rs`; separated `both_decks_pcm_frames` from true post-gain `both_decks_audible_frames`. |

---

## 3. Why Automated Tests Missed These Defects Before Phase 6.2

1. **Bypassed Production Pipeline:** `rhythm/tests.rs` constructed synthetic envelopes directly instead of feeding PCM through `StftProcessor` -> `OnsetDetector` -> `RhythmAnalyzer`, hiding both the quadratic HFC scaling bug and the unnormalized FFT log-compression bug.
2. **Direct-Call Test Bias:** `vocals/tests.rs` passed `&mag_specs` directly into `VocalAnalyzer::analyze`, hiding the fact that `AnalysisWorker` passed `&[]` in production.
3. **Zero-Offset Short Fixtures:** Previous tests analyzed short 10–30 s signals starting at `t = 0.0`, never exposing `[0..240s]` truncation, silent `frame_at_time` clamping, or missing `source_offset_secs` propagation.
4. **Sign-Symmetric Mock Grids:** Previous planner tests used zero-phase synthetic beat grids, hiding the `(|e_a| - |e_b|).abs()` signed phase bug.

All four testing blind spots are now closed by `src/automix/phase6_2_tests.rs` (`test_6_2_01` through `test_6_2_13`), which execute the exact production `AnalysisWorker::analyze_sync` -> `TransitionPlanner` -> `DualDeckMixer` path.

---

## 4. Verification Status Boundary

- **Automated Verification (`PASS`):** All 789 unit/integration/regression tests (including all 13 Phase 6.2 end-to-end tests) pass with 0 failures and 0 Clippy warnings.
- **Subjective Real-World Listening (`MANUAL VERIFICATION REQUIRED`):** Real-music perceptual validation across the 5 previously failed criteria requires the project owner's Phase 6.2 listening re-test (`docs/automix/PHASE_6_2_MANUAL_RETEST.md`). Phase 7 remains strictly suspended until manual sign-off.
