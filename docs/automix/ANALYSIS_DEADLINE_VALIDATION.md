# Analysis Deadline & Proactive Timing Validation (`ANALYSIS_DEADLINE_VALIDATION.md`)

> **Phase:** 6.3  
> **Primary Modules:** `src/automix/scheduler.rs`, `src/automix/controller.rs`, `src/automix/phase6_3_tests.rs`

---

## 1. Deadline Problem Diagnosed in Production Logs (Section 4.1, 4.4, 4.5)
In `logs/listening-tests/automix_ModeC_IntelligentAutoMix_2026-11-28_20-48-44.log` (Gen 12 -> Gen 13):
- Gen 13 was prefetched 104 s ahead of Gen 12's end (`t = 198s / 302.6s`), yet incoming analysis did not begin until `t = 286.6s` (`d - 16s`).
- Incoming Level 1 arrived first; without an L1 hold-off gate or verified-confidence check, `try_replan_intelligent_schedule` armed `ShortSmoothFade` (`conf = 0.19`) just `0.11s` before `start_frame`.
- Incoming Level 2 completed **1.0 second later** — strictly past the `150 ms` replan margin (`PLAN_RETAINED`), locking out beat-aligned, vocal-aware, and harmonic-aware planning.

---

## 2. Validated Phase 6.3 Deadline Architecture

| Mechanism | Specification | Verified Implementation |
|---|---|---|
| **Proactive Prefetch-Time Analysis** | Start bounded incoming L1+L2 immediately on `Backend::prefetch` (`AudioCmd::PrefetchReady`) without lifting `Shared`'s block limit | `src/backend.rs`, `src/audio.rs`, `src/automix/controller.rs::on_prefetch_ready`, `src/stream.rs::bounded_decoder_cancellable` |
| **Post-Commit Track 3 Prefetch** | Accept `PrefetchReady` during `TransitionCommitted` tail (`1 -> 2`) using fresh epoch & Track 2's deadline (never Track 1's 1.5 s tail) | `controller.rs::on_prefetch_ready` (`is_post_commit`) + `ProactiveScheduler::adopt_proactive` |
| **Dynamic Plan-Aware Staging** | Replace hardcoded `d - 16s` with `target_exit - (analysis + seek + pcm_buffer + margin)` | `ProactiveScheduler::compute_stage_trigger_secs`, `controller.rs::should_stage_secondary` |
| **Dynamic Time-to-Transition Deadline** | `(target_exit - outgoing_pos - 2.0s).clamp(1.5s, 30.0s)` instead of static 45 s timeout | `ProactiveScheduler::compute_analysis_deadline` |
| **L1 Hold-Off Gate** | Hold off arming low-confidence L1 (`conf < 0.35`) when L2 is pending and `time_remaining > 3.0s` | `ProactiveScheduler::should_hold_off_l1_arm` enforced in BOTH `stage_secondary` (`REV-10`) & `try_replan_intelligent_schedule` |
| **Minimum Lead Margin (`D-63-09`)** | `lead_time_secs.max(0.20)` so L1 cannot immediately arm inside the 150 ms replan lockout window | `src/automix/planner/candidates.rs` |
| **Constraint Deadline Enforcement** | Reject candidates with `output_start_frame < current_output_frame` or `outgoing_end_secs <= cur_out_secs + 0.05` | `src/automix/planner/constraints.rs` (`MissedPreparationDeadline`, `REV-17b`) |
| **Seek & Queue Invalidation** | Bump monotonic `analysis_epoch` on seek/queue change; drop stale completions deterministically | `ProactiveScheduler::{invalidate_on_seek, invalidate_on_queue_change}` |

---

## 3. Automated Validation Evidence

| Test | Scenario Verified | Result |
|---|---|---|
| `scheduler::tests::early_exit_pulls_stage_trigger_well_before_physical_eos` | 210 s track with 155 s early exit -> stage trigger pulled to 143.0 s (`-67 s` before EOS) | **PASS** |
| `scheduler::tests::l1_hold_off_blocks_low_conf_only_when_l2_pending_and_time_remains` | Verifies exact `conf < 0.35 && rem > 3.0s && l2_pending` gate boundaries | **PASS** |
| `phase6_3_tests::test_6_3_01_proactive_preparation_before_early_redundant_chorus` | End-to-end early redundant chorus pulls staging & completes bounded prefetch analysis ahead of exit | **PASS** |
| `phase6_3_tests::test_6_3_02_late_prep_deadline_miss_and_l1_holdoff` | Reproduces late prep, verifies L1 hold-off, `DeadlineMissed` logging, and epoch invalidation on queue change | **PASS** |
| `phase6_3_tests::test_6_3_03_gen_12_to_13_logged_scenario_reproduction` | Reproduces exact Gen 12 -> Gen 13 log conditions (`cov=1.0->0.5` collapse, L1 lockout, silent overlap) and confirms elimination | **PASS** |
| `phase6_3_tests::test_6_3_13_scheduler_generation_binding_and_post_commit_prefetch` | Live `AutoMixController` + `DualDeckMixer` driving Track 1 -> Track 2 `Committed`, firing Track 3 `on_prefetch_ready`, verifying non-colliding epoch, rotation preservation, and `CompactStructuralReady` monotonicity | **PASS** |
| `phase6_3_tests::test_6_3_14_fingerprints_octave_bpm_and_deadline_constraint` | Verifies `ConstraintValidator` rejects past-deadline plans with `MissedPreparationDeadline` | **PASS** |
