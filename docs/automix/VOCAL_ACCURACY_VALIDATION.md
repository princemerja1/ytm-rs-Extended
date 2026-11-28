# YTM-RS Extended — Vocal Accuracy Validation (`VOCAL_ACCURACY_VALIDATION.md`)
## Phase 6.2 Production Formants, Phrase Boundary Integrity, Entry/Exit & Gain-Weighted Collision Scoring

---

## 1. Defects Identified and Repaired

### 1.1 Disabled Production Formant Analysis (`worker.rs`, `vocals/mod.rs`, `vocals/formants.rs`)
- **Prior Bug:** `AnalysisWorker` passed `&[]` for `stft_magnitude_frames` when invoking `VocalAnalyzer::analyze`. Because the slice was empty, every frame of every real song bypassed `FormantAnalyzer` and received a hardcoded `formant_ratio = 0.50`, crippling distinction between human singing and instrumental synth/guitar/pad textures.
- **Fix:**
  - `worker.rs`: Instantiated `FormantAnalyzer::new(target_rate, n_fft)` and evaluated real per-frame `FormantFeatures` from the live STFT magnitude spectrum inside the cooperative loop, passing them into `VocalAnalyzer::analyze_with_formants`.
  - `vocals/formants.rs`: Enhanced `FormantAnalyzer::evaluate` with F1 ($300–900\text{ Hz}$) and F2/F3 ($900–3500\text{ Hz}$) balance, vocal-band spectral flatness noise penalty, and monochromatic top-2 bin pure-tone rejection.
  - `vocals/mod.rs`: Added on-the-fly STFT fallback if `stft_magnitude_frames` is empty during direct calls. Switched stereo Mid/Side center prominence to first-difference high-pass filtered ($> 250\text{ Hz}$) stereo signals so centered kick drums and sub-bass do not masquerade as centered lead vocals.

### 1.2 Unbounded `Ambiguous` Phrase Merging (`vocals/phrases.rs`)
- **Prior Bug:** `PhraseModeler` extended vocal phrases with `while state == VocalLikely || state == Ambiguous`. On real music where an instrumental synth pad or electric guitar produced sustained `Ambiguous` frames between a brief intro ad-lib and the first verse (or after the final chorus), this merged distinct vocal phrases across seconds of instrumental bed—making `first_vocal_entry` and `last_vocal_exit` wildly inaccurate.
- **Fix:** Bounded `Ambiguous` bridging inside `phrases.rs` to $\le 300\text{ ms}$ (natural breath/consonant dips inside one sung phrase) and trimmed trailing `Ambiguous` frames before computing phrase `end_secs` and `decay_end_secs`.

### 1.3 Sustained Main Vocal Entry vs. Short Spoken/Ad-Lib Intro (`vocals/entry_exit.rs`, `vocals/mod.rs`)
- **Prior Bug:** Incoming transition planning treated any vocal detection near track start (including short `< 1.5s` spoken tags, breath intros, or ad-libs) identically to the main verse entry.
- **Fix:** Added `first_main_entry: Option<VocalEntryCandidate>` on `VocalAnalysis` and `find_first_main_entry`, strictly requiring `duration_secs >= 1.5s` (skipping short spoken/ad-lib tags to locate the true sustained lead vocal entry). Added `detect_in_range(phrases, analyzed_start, analyzed_end)` so absolute source offsets on outro segments are preserved.

### 1.4 Gain-Weighted Time-Aligned Vocal Collision Scoring (`planner/vocals.rs`)
- **Prior Bug:** Vocal scoring used coarse boolean overlap checks without envelope weighting, missed coverage checks (treating unanalyzed windows as clean `InstrumentalToInstrumental = 1.00`), and did not separately penalize cutting off an outgoing phrase or colliding with incoming `first_main_entry`.
- **Fix:** Implemented `VocalCompatibilityScorer::evaluate_detailed`:
  - Checks `covers_time` on both timelines; uncovered windows return `VocalRegime::Ambiguous` with low confidence (`< 0.20`) and neutral-conservative score ($\le 0.58$).
  - Integrates time-aligned gain-weighted vocal overlap along the actual `EnvelopeKind` curve.
  - Explicitly applies outgoing phrase cutoff penalty (cutting mid-phrase while Deck A gain is still strong) and incoming `first_main_entry` collision penalty (Deck A still prominent when Deck B's main vocal enters).
  - Modulates simultaneous vocal-over-vocal overlap with local harmonic consonance while strongly penalizing sustained lyric clashes.

---

## 2. Automated Verification Matrix (`PASS` on Production Pipeline)

| Test Case | What Is Verified | Status |
|---|---|---|
| `test_6_2_05_real_pipeline_vocal_formants_and_entry_exit` | Full `AnalysisWorker::analyze_sync` on stereo track with sustained F1/F2/F3 + 5.5 Hz vibrato singing `[2..6s]` -> synth pad -> sustained singing `[10..15s]`, plus pure monochromatic synth pad track | Real formants detect singing; bounded `Ambiguous` bridge keeps phrases distinct; `first_main_entry` skips short `< 1.5s` intro tag; pure synth pad rejected (`vocal_density < 0.25`) | **PASS** |
| `test_6_2_06_vocal_entry_exit_and_cutoff_avoidance` | `TransitionPlanner` on (a) vocal outro ending at `174s` -> instrumental intro, (b) instrumental outro -> incoming `first_main_entry` at `4.5s`, (c) vocal outro -> immediate vocal intro | Planner waits for outgoing vocal exit, finishes blend before incoming main vocal entry (or shortens), and avoids long simultaneous vocal-over-vocal clash | **PASS** |
| `test_6_2_02_missing_feature_coverage_does_not_inflate_scores` | `VocalCompatibilityScorer::evaluate_detailed` on uncovered window `[180..186s]` when only `[0..20s]` was analyzed | Returns `VocalRegime::Ambiguous`, `score <= 0.60`, `confidence < 0.20` | **PASS** |
| Phase 4 `vocals::tests` (5 tests) | NSDF harmonicity, vibrato, pure-tone rejection, entry/exit, silence/noise rejection | All 5 existing vocal tests pass with new formant & bounded-bridge rules | **PASS** |

---

## 3. Known Limitations & Real-World Validation Boundary

- Native CPU DSP vocal detection relies on harmonicity, formant energy ratios, vibrato, syllabic modulation, and high-passed Mid/Side prominence—without neural vocal stem separation (Phase 10 remains strictly unauthorized). Highly reverberant, distorted, heavily autotuned, or wide-panned backing vocals may still produce `Ambiguous` frames, which the planner handles conservatively.
- Real-song subjective vocal entry and vocal exit quality remain **MANUAL VERIFICATION REQUIRED** in the Phase 6.2 listening re-test.
