# YTM-RS Extended — Phase 6.1 Audit & Real-World Listening Validation Report
## Integration Audit, Defect Remediation & Experimental Listening Test Infrastructure

---

## 1. Executive Summary

Phase 7 (pitch-preserving tempo synchronization) was temporarily suspended by explicit directive of the project owner in order to personally listen to and evaluate the complete Phase 1–6 AutoMix engine using real music before introducing additional DSP complexity.

This Phase 6.1 milestone executed a rigorous architectural audit of the live playback pipeline, identified and resolved critical playback integration blockers, corrected confirmed scoring model defects, established three distinct listening configurations (Modes A, B, and C), developed an interactive developer PowerShell launcher and live resource monitor, constructed a 32-transition manual test matrix, and compiled a verified release executable.

### Baseline & Final Verification Metrics

| Gate | Baseline (Prompt Start) | Final Phase 6.1 Verification | Status |
| :--- | :---: | :---: | :---: |
| **Workspace Test Suite** | 776 passed, 0 failed, 48 ignored | **776 passed, 0 failed, 48 ignored** | **PASS** |
| **AutoMix Module Tests** | 84 passed, 0 failed, 5 ignored | **84 passed, 0 failed, 5 ignored** | **PASS** |
| **Clippy Lints (`-D warnings`)** | 0 warnings | **0 warnings** | **PASS** |
| **Release Compilation** | Documented workaround required | **PASS (1m 14s)** — `target\release\ytm-rs.exe` (47.73 MiB) | **PASS** |
| **Live Analysis Feeder** | Disconnected (jobs never submitted) | **Fully Connected** (`spawn_analysis_feeder`) | **PASS** |
| **Dynamic Schedule Re-Planning** | Inactive (fixed schedule locked) | **Active** (`try_replan_intelligent_schedule`) | **PASS** |
| **Scoring Weights Sum** | 1.05 (unnormalized defect) | **1.000 (Strictly Normalized)** | **PASS** |
| **Zero Remote Push** | Zero remote commits pushed | **0 commits pushed** (Strictly Local) | **PASS** |

---

## 2. Live Playback Integration Audit Findings & Blockers Resolved

During the thorough playback pipeline audit from `src/audio.rs` -> `src/automix/controller.rs` -> `src/automix/analysis/worker.rs`, three critical integration blockers were uncovered and resolved:

### Finding 1: Analysis Jobs Were Never Submitted in Live Playback
- **Issue:** In the original Phase 6 implementation, `AnalysisWorker::submit()` was called exclusively in synthetic unit tests (`simulated_tests.rs` and `tests.rs`). During real playback in `src/audio.rs`, incoming and outgoing tracks were never submitted to `AnalysisWorker`.
- **Consequence:** `self.primary.timeline` and `self.secondary.timeline` remained permanently `None` during live listening sessions.
- **Resolution:** Implemented `spawn_analysis_feeder` in `src/automix/controller.rs`. When a track starts (`start_primary`) or is staged (`stage_secondary`), a dedicated background worker (`automix-feed-{gen}`) decodes stream audio via `crate::stream::decoder(shared, false)` and submits an `AnalysisJob` directly to `AnalysisWorker`.

### Finding 2: Controller Silently Fell Back to Unintelligent Crossfade
- **Issue:** In `AutoMixController::compute_intelligent_schedule`:
  ```rust
  if self.primary.timeline.is_none() && self.secondary.timeline.is_none() {
      return None;
  }
  ```
  Because timelines were `None`, `compute_intelligent_schedule` always returned `None`, silently causing `AutoMixController::stage_secondary` to fall back to `compute_default_schedule` (the fixed-duration developer crossfade).
- **Resolution:** Connecting the background analysis feeder ensures both timelines become available well ahead of transition deadlines.

### Finding 3: Lack of Dynamic Schedule Upgrades on Timeline Arrival
- **Issue:** Even if analysis completed in the background while Deck B was staged, `AutoMixController::poll()` previously stored the timeline in `self.secondary.timeline`, but **never re-computed the transition plan or updated `self.armed_schedule`**. The mixer was left executing the initial fallback schedule.
- **Resolution:** Implemented `try_replan_intelligent_schedule(&mut self)` in `AutoMixController`. When `worker.poll_progress()` delivers an `AnalysisProgress` containing a new `FeatureTimeline`, the controller checks if the output clock is still $\ge 100\text{ ms}$ before the transition start frame. If so, it computes the optimal multi-objective transition plan and immediately upgrades `self.armed_schedule`, sending `MixerCmd::ArmTransition(new_sched)` to the real-time mixer.

---

## 3. Confirmed Phase 6 Defects Repaired

### 1. Base Scoring Weights Normalization
- **Defect:** In `src/automix/planner/scoring.rs` and `docs/automix/TRANSITION_SCORING_MODEL.md`, the base weights summed to $1.05$ ($0.25 + 0.20 + 0.20 + 0.15 + 0.10 + 0.05 + 0.05 + 0.05 = 1.05$), violating the fundamental $\sum w_i = 1.0$ optimization constraint.
- **Correction:** Normalized all 8 base dimensions to sum to exactly $1.000$:
  - Rhythm & Beat Alignment: $w_1 = 0.24$
  - Phrase & Structural Coincidence: $w_2 = 0.18$
  - Vocal Clash Avoidance: $w_3 = 0.18$
  - Harmonic & Key Consonance: $w_4 = 0.15$
  - Low-End Bass Clash Penalty: $w_5 = 0.10$
  - Energy Trajectory: $w_6 = 0.05$
  - Loudness Balance Headroom: $w_7 = 0.05$
  - Musical Naturalness Heuristic: $w_8 = 0.05$
  - **Total:** $\sum_{i=1}^8 w_i = 1.000$.

### 2. Vocal Overlap Limit Reconciliation & Compatible Overlap Policy
- **Defect:** Contradictory limits ($2.0\text{ s}$ vs $4.0\text{ s}$) were inconsistently described between documentation and candidate generation. Furthermore, compatible overlaps (such as fading vocal decays or backing harmonies) were penalized too harshly.
- **Correction:** Clarified and unified the vocal overlap policy in `src/automix/planner/vocals.rs` and `docs/automix/TRANSITION_SCORING_MODEL.md`:
  - Overlap $\le 2.0\text{ s}$: Treated as compatible short overlap (e.g. ad-libs, harmony, or vocal decay tail) with moderate score ($0.65$).
  - Overlap $2.0\text{ s} - 4.0\text{ s}$: Moderately penalized ($0.40$).
  - Overlap $> 4.0\text{ s}$: Heavily penalized ($0.15$) and strictly bounded by candidate selector ($\le 4.0\text{ s}$).

### 3. Gapless Handoff Specification
- **Defect:** `GaplessHandoff` was erroneously described as a short crossfade ($0.35\text{ s}$).
- **Correction:** Clarified in `styles.rs` and `fallback.rs` that `GaplessHandoff` is an instantaneous track handoff / zero-duration cut with a minimal $10\text{ ms}$ anti-click micro-ramp, NOT a crossfade.

### 4. Source/Output Timestamp Past-Mapping Guard
- **Defect:** If an outgoing window started at a timestamp that had already passed relative to current playback position ($t_{\text{start}} < t_{\text{curr}}$), candidate generation could calculate an impossible lead time.
- **Correction:** Added explicit future-timestamp enforcement in `src/automix/planner/candidates.rs`: candidates with $t_{\text{start}} < t_{\text{curr}}$ are rejected.

---

## 4. The Three Listening Configurations

To provide an empirical baseline for the evaluator, three operating modes are supported via environment variables:

| Mode | Configuration | Operational Behavior |
| :--- | :--- | :--- |
| **Mode A: Original Playback** | `YTM_AUTOMIX_DEV=0` | AutoMix completely disabled. Standard upstream single-deck gapless playback. Zero AutoMix threads or ring buffers. |
| **Mode B: Fixed Crossfade** | `YTM_AUTOMIX_DEV=1`<br/>`YTM_AUTOMIX_MODE=fixed`<br/>`YTM_AUTOMIX_OVERLAP_MS=5000` | Fixed 5-second linear/equal-power crossfade. Musical analysis and intelligent planning are bypassed. |
| **Mode C: Intelligent AutoMix** | `YTM_AUTOMIX_DEV=1`<br/>`YTM_AUTOMIX_MODE=intelligent` | Full Phase 6 AutoMix. Live background analysis, beat tracking, vocal separation, harmonic consonance scoring, and adaptive duration selection. |

---

## 5. Developer Testing & Monitoring Tooling

Two production-grade PowerShell tools were authored in `scripts/`:

1. **`scripts/automix-listening-test.ps1`:**
   - Interactive menu to select Mode A, Mode B, Mode C, or view logs.
   - Verifies release binary existence.
   - Uses isolated test data directory (`target\test-data-dir`).
   - Preserves user test login session (`app.ron`) without exposing secrets.
   - Generates timestamped diagnostic logs in `logs\listening-tests\`.
   - Cleans up session environment variables on exit.
2. **`scripts/monitor-automix-resources.ps1`:**
   - Real-time process monitoring for `ytm-rs.exe`.
   - Tracks Total CPU %, Single-Core-Equivalent CPU %, Working Set RAM, Private Commit, Thread Count, Engine State, and Audio Underruns.
   - Optional CSV export (`-CsvOutput <path>`).

---

## 6. Manual Listening Evaluation Status

> [!IMPORTANT]
> **Automated Gates:** 100% Passed (776 unit/integration tests, 0 Clippy warnings, release build verified).  
> **Manual Listening Validation:** **PENDING USER EVALUATION.**  
> Per Phase 6.1 instructions, Phase 6.1 cannot be marked complete until the user has personally launched the application, evaluated song transitions using the 32-track matrix, and confirmed musical satisfaction.
