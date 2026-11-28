# Audible Overlap Prediction, Missing-Data Integrity & Per-Transition Telemetry (`AUDIBLE_OVERLAP_AND_ENERGY_CONTINUITY.md`)

> **Phase:** 6.3  
> **Primary Modules:** `src/automix/planner/{energy.rs,context.rs,scoring.rs,fallback.rs,harmony.rs}`, `src/automix/analysis/harmony/compatibility.rs`, `src/automix/diagnostics.rs`, `src/automix/mixer.rs`

---

## 1. Root Causes Resolved (Live Log 4.3, 4.5, 4.6)
1. **Missing-Data Sentinels Distorted Competition:**
   - `TransitionContext::overall_evidence_coverage()` returned `1.00` when `incoming_timeline` was `None`, then dropped to `0.50` when Level 1 arrived -> **Fixed** to a fixed denominator of `8.0` (`4` outgoing + `4` incoming flags) so coverage is monotonically non-decreasing (`0.00 -> 0.50 -> 0.625 -> 1.00`).
   - `window_energy` returned fake `(-14.0 dB, 0.5)` on empty slices, giving `GaplessHandoff` an artificial `1.00` energy/loudness score that collapsed to `0.46` on L1 -> **Fixed** to explicit `Option<WindowEnergyStats>` returning neutral `(0.55, 0.55)` with `evidence_available = false` when uncovered.
   - Sentinel `cumulative_drift_beats = 0.50` awarded `ShortSmoothFade` a fake `0.86` drift bonus when rhythm was absent -> **Fixed** by adding explicit `AlignmentMetrics::rhythm_available: bool` and requiring `rhythm_available == true` before any drift bonus applies.
   - `evaluate_local_bass_compatibility` jumped `0.60 -> 0.75` on Level 1 (empty `bass_notes`) -> **Fixed** to return neutral `(0.55, 0.0)` when `bass_notes` is empty or window coverage `< 0.35` (`REV-16b`), aligned with `planner/harmony.rs` (`0.55`).
   - `TransitionScorer` confidence gated on actual window `feature_conf` (`REV-16a`) and `FallbackPlanner` reports honest `confidence = 0.15` / `VocalRegime::Ambiguous` when timelines are absent (`REV-16c`).

2. **Silence-Aware Audible Overlap Prediction (`evaluate_audible_overlap`):**
   - Evaluates envelope-weighted pre-gain and post-gain loudness trajectories across the exact candidate `[out_start..out_end]` × `[in_start..in_end]` overlap window.
   - Computes `PredictedOverlapMetrics`:
     - `predicted_post_gain_overlap_secs` & `predicted_audible_overlap_ratio`
     - `audible_outgoing_secs`, `audible_incoming_secs`, `outgoing_silent_secs`, `incoming_silent_secs`
     - `quiet_dip_penalty` (penalizes candidates whose post-gain overlap drops into a dead-air hole like Gen 12 -> Gen 13's `-47.8..-63.5 dB` tail + `> 750 ms` opening silence!)
     - `energy_score` & `loudness_score` with explicit `evidence_available` flag.

3. **Unambiguous Per-Transition vs Cumulative Telemetry (`diagnostics.rs` & `mixer.rs`):**
   - Added monotonic `transition_id` and per-transition isolated atomics (`cur_transition_*` and `last_transition_*`):
     - `out_pcm_frames`, `in_pcm_frames`, `both_pcm_frames`
     - `pre_gain_nonsilent_frames` (both decks raw PCM `> -60 dBFS` before crossfade envelope)
     - `post_gain_nonsilent_frames` (both decks post-gain PCM `> -60 dBFS` after crossfade envelope)
     - `deck_a_pre_gain_rms_milli_db` & `deck_b_pre_gain_rms_milli_db`
     - `last_actual_out_exit_ms` & `last_actual_in_entry_ms`
   - Per-transition counters reset cleanly on `ArmTransition`, `Started`, `CancelSecondary`, `LoadPrimary`, `StopAll`, and `rotate_decks`; cancelled ramps are excluded from overlap counters (`REV-18c`); early EOS updates `scheduled_overlap_frames` honestly.

---

## 2. Verification Summary
- `energy::tests::*` & `compatibility::tests::*` (26/26 PASS): verify sentinel-free missing-data behavior, audible dip detection, and bass coverage thresholds.
- `test_6_3_03` & `test_6_3_06`: verify Gen 12 -> Gen 13 silent-tail + opening-silence transition is replaced with an audible trimmed-entry blend AND confirm exact separation of `SIMULTANEOUS_PCM_DURATION`, `PRE_GAIN_NON_SILENT_DURATION`, and `POST_GAIN_NON_SILENT_DURATION` across multiple consecutive transitions with zero cumulative leakage.
