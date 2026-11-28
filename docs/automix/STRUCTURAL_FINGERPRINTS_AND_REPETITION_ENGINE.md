# Multi-Resolution Structural Fingerprints & Arbitrary-N Repetition Engine (`STRUCTURAL_FINGERPRINTS_AND_REPETITION_ENGINE.md`)

> **Phase:** 6.3  
> **Primary Modules:** `src/automix/analysis/structure/{fingerprints.rs,repetition.rs,similarity.rs,boundaries.rs,segments.rs,mod.rs}`, `src/automix/controller.rs`

---

## 1. Multi-Resolution Structural Architecture

Phase 6.3 decouples broad full-track structural awareness from high-resolution transition-window analysis so AutoMix can understand the entire song form within strict memory and CPU bounds:

| Layer | Resolution | Coverage | Memory Footprint | Role |
|---|---|---|---|---|
| **Layer A — Compact Structural Fingerprints** | `CompactFingerprint` (2.0 s blocks, 16 kHz streaming in 16 s chunks, no retained PCM) | Full track (up to 420 s, merged across seeks & promotions) | **`<= 40 KiB`** (`MAX_STRUCTURAL_FINGERPRINTS = 320`, measured peak **`12.1 KiB`**) | Full-track section discovery, arbitrary-N repetition clustering, climax/verse/future-content protection |
| **Layer B — Detailed Transition Windows** | `DetailedWindow` (22.05/16 kHz STFT, beats, downbeats, vocal formants, 4× bass FFT, local chords/melody) | Outgoing outro (`[dur-45..dur]`), Early-exit refinement (`[exit-8..exit+24]`), Incoming opening (`[0..40s]`) | `< 725 KiB/min` (`FeatureTimeline` strictly `< 1 MiB`) | Beat-exact alignment, local harmonic/bass scoring, vocal clash avoidance, audible overlap prediction |

### Three Offset-Window Bugs Fixed (Agent 03, `D-63-04`)
1. `similarity.rs:93`: `beat_frames` previously passed `beat.time_secs` directly as a frame index offset instead of subtracting `timeline.source_offset_secs()`.
2. `boundaries.rs:207`: Snapping and boundary timestamps ignored `source_offset_secs` on partial windows.
3. `segments.rs:142`: Segment construction assumed `[0..duration]` instead of `[analyzed_start_secs..analyzed_end_secs]`.

All three are fixed and locked with `test_offset_window_structure_pipeline_regression`. Additionally, `CompactStructuralContext::merge_from` strictly preserves the non-overlapping invariant across multi-resolution merges (`REV-14`), and unknown `source_duration_secs` caps `coverage_ratio <= 0.50` so incomplete spans never impersonate full coverage.

### Coexisting Layer-B Outgoing Windows (`REV-07` & `NEW-02`)
When Layer A identifies an eligible early redundant exit before the `[dur-45..dur]` outro window, `AutoMixController::merge_primary_structural_context` dispatches a bounded 32 s `FeederRole::OutgoingEarlyWindow` into `primary_early_timeline` while preserving `primary_outro_timeline` separately. If playback passes `early_end - 2.0s` without exiting early, `poll()` automatically switches back to `primary_outro_timeline` so full outro L2 coverage is never lost.

---

## 2. Arbitrary-N Repetition Family Engine (`src/automix/analysis/structure/repetition.rs`)

### Key Design Properties
- **Zero Hardcoded Chorus Counts:** Handles `N = 1, 2, 3, 5, 10, 12+` occurrences smoothly via bounded $O(N \cdot W)$ multi-descriptor section clustering (`RepetitionAnalyzer::analyze`).
- **Multi-Descriptor Anti-False-Positive Similarity:** Compares circularly transposed 12-bin chroma, bass pitch-class & bass ratio, RMS/loudness contour, onset density, spectral centroid/flatness, vocal probability, and section duration ratio — rejecting both "same chords, different arrangement" and "same energy, different harmony".
- **Key Modulation Detection:** Evaluates `shift in [-2, -1, 0, +1, +2]` semitones so a `+1` or `-2` semitone climactic final chorus clusters into the same family AND receives `is_key_modulated = true` + `arrangement_lift` protection (`musical_importance >= 0.78`, `redundancy_likelihood <= 0.30`).
- **Verse & Climax Protection (`REV-06`):**
  - `RepetitionSectionKind::VerseLike` occurrences are ALWAYS protected (`musical_importance = 0.80..0.92`, `redundancy_likelihood = 0.12`) because verses carry distinct lyrics even over identical backing tracks.
  - `WindowFinder::find_redundant_outgoing_exits` excludes `VerseLike`, `Intro`, and `BridgeOrUnique`, requires `start_secs >= 0.45 * effective_end`, and requires `occurrence_index >= 3` (or `>= 2` only for `FadeOutRepetition` / `InstrumentalLoop`), preventing premature truncation of standard `Intro -> V1 -> C1 -> V2 -> C2 -> Outro` songs.
- **Future Unique-Content Protection:** `apply_future_content_protection` inspects all subsequent occurrences, unsegmented active fingerprints, and unanalyzed future coverage (`covers_range(occ.end_secs, total_dur) < 0.70`), raising `future_unique_content_risk` and suppressing `redundancy_likelihood` whenever a bridge, guitar solo, unique verse, climactic final chorus, or unanalyzed tail follows.

---

## 3. Incoming Intro Importance & Conservative Entry Selection (`estimate_intro_importance`)
Evaluates the opening `0..45 s` of the incoming track across:
- `leading_silence_secs` & `first_meaningful_onset_secs`
- `motif_distinctiveness`, `harmonic_development`, `structural_buildup`, and `low_info_redundancy`
- Produces `IntroImportanceEstimate` (`importance_score`, `confidence`, ordered `recommended_entry_candidates`):
  - **Leading silence (`>= 0.25 s`)**: Always offers `AfterLeadingSilence` trim candidate.
  - **Distinctive / melodic / harmonic / vocal / low-confidence intros (`importance_score >= 0.55` or `confidence < 0.35`)**: Strictly preserves the intro (`TrackStart` / `AfterLeadingSilence` only; `TransitionScorer` applies `-0.18..-0.35` penalty if skipped).
  - **Long flat low-information instrumental loop intros (`importance_score < 0.45`, high `low_info_redundancy`, high confidence)**: Conservatively proposes `IntroPhraseBoundary` / `PreVocalDownbeat` / `FirstDownbeatGroove` candidates for joint evaluation.
