# YTM-RS Extended — Transition Timing Validation (`TRANSITION_TIMING_VALIDATION.md`)
## Phase 6.2 Music-Anchored Candidate Triggers, Intro/Outro Matching, Early EOS & Audible Telemetry

---

## 1. Defects Identified and Repaired

### 1.1 Rigid End-Anchored Timing (`candidates.rs`, `duration.rs`, `windows.rs`)
- **Prior Bug:** `candidates.rs` computed every candidate start strictly as `track_duration - overlap_duration`, completely ignoring `out_w.start_secs` (post-vocal tail, outro start, energy drop), trailing silence, `in_w.end_secs` (incoming pre-vocal intro length), and beat/downbeat anchor alignment (`out_start = a_beat - b_first_beat`). Meanwhile, `DurationSelector` enforced a universal `1.00 s` duration floor that prevented crisp sub-second fades or intentional `GaplessHandoff` on cold endings or vocal-immediate tracks.
- **Fix:**
  - `windows.rs`: `WindowFinder::effective_outgoing_end` trims trailing silence detected by either `EnergyBoundaries::silence_out_secs` or trailing `SegmentKind::Silence`, and anchors outgoing windows on `final_exit` / `OutroSection` / `EnergyDrop` and incoming windows on `first_main_entry` / `IntroStart`.
  - `duration.rs`: Removed the universal `1.00 s` floor; added sub-second `0.45 s` and `0.85 s` transitions plus `select_durations_with_intro` to synthesize an overlap matched to the incoming pre-vocal intro length.
  - `candidates.rs`: Rebuilt candidate synthesis around concrete musical anchors:
    1. Beat- and downbeat-snapped triggers (`out_start = a_beat - b_first_beat`, keeping `in_start = 0.0` to match `DualDeckMixer`'s sequential deck playback).
    2. Post-vocal tail anchor (`out_w.start_secs`) paired with incoming pre-vocal intro duration.
    3. Structural outro / energy-drop anchors and silence-trimmed tail anchors.
    4. Sub-second smooth fades (`0.45 s` / `0.85 s`) and intentional `GaplessHandoff` (`10 ms`) evaluated on merit.
    5. Evidence-gated `BeatAlignedBlend` / `DownbeatAlignedBlend` labeling (never labeling unaligned or low-confidence plans as beat-aligned).

### 1.2 Early EOS Safety Without Empty-Deck Rotation or Dead-Air Fades (`mixer.rs`)
- **Prior Bug:** When Deck A reached end-of-stream slightly before its scheduled transition frame, `DualDeckMixer` forced a transition without confirming `b_ready` or preserving remaining outgoing `got_a` PCM frames cleanly.
- **Fix:** Updated `DualDeckMixer` early-EOS handling:
  - If Deck B is **not ready** (`!b_ready`), cancels the armed schedule cleanly (`CancelReason::DeckBNotReady`) without rotating an empty deck.
  - If Deck B **is ready** before transition start, preserves all remaining `got_a` outgoing PCM frames and executes a clean $\approx 10\text{ ms}$ anti-click ramp into Deck B at unity gain (preventing dead-silence fades or sudden pops).
  - If Deck A exhausts mid-transition, finishes the handoff smoothly within $\le 20\text{ ms}$ and commits/completes ownership cleanly.
  - Protected active transitions (`Transitioning` / `Committed`) from late `ArmTransition` overwrites.

### 1.3 True Post-Gain Non-Silent Overlap Telemetry (`diagnostics.rs`, `mixer.rs`)
- **Prior Bug:** `both_decks_audible_frames` incremented whenever both decks supplied non-empty PCM buffers, even if one deck contained digital silence (`< -60 dBFS`) or zero gain.
- **Fix:** Separated atomic counters in `AutoMixDiagnostics`:
  - `scheduled_overlap_frames` vs `last_transition_overlap_frames` (actual executed frames).
  - `both_decks_pcm_frames` (both rings produced frames) vs `both_decks_audible_frames` (both decks simultaneously $> -60\text{ dBFS}$ **post-gain**!).
  - Added post-gain RMS per deck (`last_deck_a_rms`, `last_deck_b_rms`) to `summary_line()`.

---

## 2. Automated Verification Matrix (`PASS`)

| Test Case | What Is Verified | Status |
|---|---|---|
| `test_6_2_04_signed_beat_phase_and_beat_snapped_alignment` | `TransitionPlanner` snaps candidate start to outgoing beat minus incoming first beat (`beat_phase_error_secs <= 0.035s`) | **PASS** |
| `test_6_2_06_vocal_entry_exit_and_cutoff_avoidance` | Timing anchors after outgoing vocal exit and completes before incoming `first_main_entry` | **PASS** |
| `test_6_2_10_early_eos_safety_and_non_silent_telemetry` | Early EOS with Deck B unready cancels cleanly; early EOS with Deck B ready preserves `got_a` PCM + 10 ms anti-click ramp; silent Deck B yields `both_decks_pcm_frames > 0` while `both_decks_audible_frames == 0` | **PASS** |
| `test_6_2_11_dual_deck_execution_fidelity_and_goertzel` | Goertzel dual-tone verification (440 Hz Deck A + 880 Hz Deck B) proves both signals are genuinely mixed during overlap, `both_decks_audible_frames > 0`, and post-gain RMS tracks both decks | **PASS** |
| `test_6_2_12_integrated_lifecycle_stress_500_cycles` | 500 consecutive cycles covering normal commit, early EOS, seek/skip cancellation, and stale generation rejection with exact-once commit semantics | **PASS** |

---

## 3. Manual Validation Boundary

Perceptual transition timing naturalness on real songs across genres remains **MANUAL VERIFICATION REQUIRED** in `PHASE_6_2_MANUAL_RETEST.md`.
