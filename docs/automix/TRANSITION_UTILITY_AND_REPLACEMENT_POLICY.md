# YTM-RS Extended — Transition Utility & Progressive Replacement Policy (`TRANSITION_UTILITY_AND_REPLACEMENT_POLICY.md`)
## Phase 6.2 Audit & Correction of Phase 6.1-B/C Planner and Controller Policies

---

## 1. Phase 6.1-C Weaknesses Identified

Phase 6.1-C fixed an acute scoring inversion where `0.35 s` cuts beat every musical blend, but it did so with three overly blunt rules that degraded real-world musicality on incompatible or cold-ending pairs:

1. **Artificial 3–8 s Naturalness / Utility Bias:** `scoring.rs` awarded an artificial utility bonus to overlaps in the `3–8 s` band regardless of musical compatibility, forcing long blends even when tracks clashed harmonically or rhythmically.
2. **Universal `1.00 s` Minimum Duration Floor:** `duration.rs` and `constraints.rs` banned sub-second fades (`0.45 s` / `0.85 s`) and excluded intentional `GaplessHandoff` from normal candidate evaluation, leaving no clean exit for abrupt cold endings, incompatible tempo/key clashes, or immediate vocal-on-beat-1 entries.
3. **Rigid Replacement Monotonicity & Uncalibrated L1-vs-L2 Comparison:** `controller.rs` compared a newly computed Level 2 candidate's raw score directly against an old Level 1 incumbent's raw score (computed before vocal/harmonic clash evidence existed!) and unconditionally forbade replacing an overlapping incumbent with `GaplessHandoff`. If Level 1 armed a 5 s blend before Level 2 discovered a semitone bass clash + vocal collision, the controller refused to replace the bad blend!

---

## 2. Phase 6.2 Corrected Policy

### 2.1 Duration-Independent Utility & Content-Preservation Scoring (`scoring.rs`, `candidates.rs`, `constraints.rs`)
- **Removed artificial 3–8 s bonus** and **removed the universal 1.00 s floor**.
- Implemented `TransitionScorer::score_detailed`:
  - Separates **musical compatibility** (rhythm, phrase, vocal, local harmony, weighted bass, energy, loudness), **duration-independent musical utility**, **content-preservation truncation penalty** (penalizing cutting significant outgoing audio before effective end), **real evidence confidence**, and a **clash damper** that lowers utility when severe vocal or harmonic clashes occur during overlap.
  - Compatible tracks (aligned beats, clean vocal separation, consonant local harmony) naturally earn higher composite scores for musical blends (2–8+ bars).
  - Severely incompatible, clashing, or cold-ending pairs naturally prefer short sub-second fades (`0.45 s` / `0.85 s`) or intentional `GaplessHandoff` (`10 ms`) evaluated on equal footing.
- `ConstraintValidator` permits intentional `GaplessHandoff` ($\ge 5\text{ ms}$) and sub-second fades ($\ge 0.20\text{ s}$), while restricting `BufferHealth::Starved` strictly to `TransitionStyle::GaplessHandoff`.

### 2.2 Same-Feature-Set Progressive Replacement & Hysteresis (`planner/mod.rs`, `controller.rs`)
Added `TransitionPlanner::reevaluate_plan(&incumbent, &ctx)` and rewrote `try_replan_intelligent_schedule` with five explicit, deterministic rules:

1. **Active / Imminent Transition Protection:** Never replace a plan once the engine is in `Transitioning` or `Committed`, or within `< 150 ms` of the armed `start_frame` (and `DualDeckMixer` rejects late `ArmTransition` commands while actively transitioning).
2. **Same-Feature-Set Incumbent Re-Evaluation:** Whenever new analysis arrives (e.g., Level 2 vocal/harmonic data or newly completed outgoing outro analysis), the incumbent plan is first **re-evaluated under the same updated `TransitionContext`** using `reevaluate_plan`. Comparing `candidate.overall_score` against `reevaluated_incumbent.overall_score` eliminates L1-vs-L2 score Apples-to-Oranges distortion.
3. **Safety Override:** If `BufferHealth::Starved` or the incumbent fails `ConstraintValidator` under updated timing/coverage, replacement executes immediately.
4. **Unsuitable Incumbent Replacement (`< 0.50`):** If the re-evaluated incumbent drops below `0.50` (for example, Level 2 reveals a severe vocal collision or semitone bass clash on an L1-armed 5 s blend), replacement is permitted even if the better candidate is a shorter fade (`0.45 s` / `0.85 s`) or intentional `GaplessHandoff`!
5. **Anti-Thrash Hysteresis (`+0.04`):** When the re-evaluated incumbent remains suitable ($\ge 0.50$), the new candidate must exceed `reevaluated_incumbent.overall_score + 0.04` to replace it, preventing oscillation between near-equivalent plans.

---

## 3. Automated Verification Matrix (`PASS`)

| Test Case | Policy Verified | Status |
|---|---|---|
| `test_6_2_08_duration_independent_utility_and_contextual_gapless` | Compatible pair selects musical blend; severely clashing / cold-ending pair selects sub-second fade or intentional `GaplessHandoff` without artificial 3–8 s bias | **PASS** |
| `test_6_2_09_progressive_replacement_reeval_hysteresis_and_active_protection` | (1) Re-evaluating L1 overlapping incumbent under L2 semitone clash downgrades `harmonic_score` & allows replacement; (2) `< +0.04` delta retains incumbent (hysteresis); (3) Active/imminent `< 150 ms` plan is protected | **PASS** |
| `test_planner_buffer_starvation_fallback` | `BufferHealth::Starved` strictly selects `GaplessHandoff` | **PASS** |
| `test_planner_500_job_stress_and_determinism` | 500 cycles bit-for-bit deterministic in `513.33 µs/plan` (Release) | **PASS** |
