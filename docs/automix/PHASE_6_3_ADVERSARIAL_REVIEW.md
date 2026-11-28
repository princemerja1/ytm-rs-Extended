# YTM-RS Extended — Phase 6.3 Adversarial Architecture & Code Review (`PHASE_6_3_ADVERSARIAL_REVIEW.md`)

> **Reviewer:** **Agent 11 (Adversarial Architecture & Code Reviewer)** — independent read-only `research` subagent (`conversationId: 81e4afbb-093b-4612-9e2c-112f64765f95`)  
> **Review Rounds:** 3 (Initial Full Audit -> Wave 6 Re-Review -> Final Wave 6 Verification)  
> **Final Verdict:** **GO** — **0 unresolved P0 defects, 0 unresolved P1 defects**, disabled mode clean, RT callback safety verified, per-transition telemetry isolation verified, auth/privacy logging clean.

---

## 1. Round 1 Findings (`REV-01` – `REV-18`) & Final Disposition

| ID | Severity | Area | Summary of Adversarial Finding | Final Disposition | Verification Proof |
|---|---|---|---|---|---|
| **REV-01** | **P0** | `mixer.rs` | Early-EOS deadlock / permanent silence freeze when `0 < secondary.available_frames() < min_ready_frames` | **VERIFIED FIXED** | `mixer.rs:654` accepts `available_frames() > 0` when `primary.eos_signaled`; `677-683` clears exhausted primary & emits `DeckFinished` on Deck B cancel (`test_6_3_11`). |
| **REV-02** | **P0** | `controller.rs` | `SEEK_PENDING_SENTINEL` timeout coerced to `0 ms` without cancelling in-flight seek worker -> audio played at nonzero offset while UI/mixer reported `0 ms` | **VERIFIED FIXED** | `stage_secondary` & `recue_secondary_to` cancel timed-out seek worker and submit fresh `0:00` job on new ring (or fail staging cleanly). |
| **REV-03** | **P0** | `controller.rs` | `recue_secondary_to` sent `MixerCmd::LoadSecondary` (clearing `mixer.schedule = None`) even on failed re-cue without re-arming retained schedule | **VERIFIED FIXED** | Pre-validates non-seekable `> 60s` before mutating Deck B; restores `old_sched` or `compute_default_schedule` (clearing stale `armed_plan` per `NEW-06`) to both controller & mixer. |
| **REV-04** | **P0** | `controller.rs`, `audio.rs` | `PrefetchReady` silently dropped for Track 2 -> Track 3+ during `TransitionCommitted` tail (`after_gen == secondary.gen != primary.gen`) | **VERIFIED FIXED** (after `NEW-01` repair) | `on_prefetch_ready` accepts `is_committed() && after == secondary`, allocates isolated epoch & deadline against `secondary`; `TransitionCompleted` adopts proactive state (`test_6_3_13`). |
| **REV-05** | **P0** | `stream.rs` | `StreamReader::block_at` with `analysis_only=true` deadlocked forever on evicted blocks in windowed (`> 40 MiB`) streams, ignored cancel, and missed `done` wakeup | **VERIFIED FIXED** | `download_behind` calls `shared.ready.notify_all()`; `new_bounded_cancellable` checks `cancel`, rejects `!inner.in_window(idx)` with `UnexpectedEof`, and uses 50 ms `wait_timeout` (`bounded_stream_reader_exits_promptly_*`). |
| **REV-06** | **P1** | `repetition.rs`, `windows.rs` | `VerseLike` sections (different lyrics) & 2nd choruses treated as redundant early exits -> cut standard `V1-C1-V2-C2` songs in half | **VERIFIED FIXED** | `VerseLike` protected (`imp >= 0.80, red <= 0.12`); `WindowFinder` & `candidates.rs` exclude `VerseLike`/`Intro`/`BridgeOrUnique` and require `occ_index >= 3` (or `>= 2` only for `FadeOutRepetition`/`InstrumentalLoop`) + `start_secs >= 0.45 * effective_end` (`test_6_3_12`). |
| **REV-07** | **P1** | `controller.rs` | Missing Layer-B detailed refinement window around early redundant exits outside `[dur-45..dur]` | **VERIFIED FIXED** (after `NEW-02` repair) | Dispatches bounded 32 s `FeederRole::OutgoingEarlyWindow` into `primary_early_timeline` while preserving `primary_outro_timeline` (`test_6_3_13`). |
| **REV-08** | **P1** | `scheduler.rs`, `controller.rs` | Generation key mismatch (`after_gen=1` vs `secondary_gen=2`) & shared epoch counter rejected post-prefetch stage/metric updates | **VERIFIED FIXED** (after `NEW-01`/`NEW-04`) | Added `allocate_auxiliary_epoch()`, `bind_secondary_generation()`, and `adopt_proactive()` (`test_6_3_13`). |
| **REV-09** | **P1** | `controller.rs`, `ui/playback.rs` | Cross-track timeline poisoning via permissive `|| after_gen == ...` fallback + dropped `pro.cancel_flag` + pre-stage `clear_staged` guard | **VERIFIED FIXED** (P1 fixed; `NEW-03` fixed; optional `NEW-05` P2/P3 CPU hygiene noted) | Strict `Arc::ptr_eq` stream identity check; `secondary_analysis_cancel` retained & cancelled on cancel/stop/RT `Cancelled`; `clear_staged` sends `ClearNext` when enabled. |
| **REV-10** | **P1** | `controller.rs` | `stage_secondary` bypassed `should_hold_off_l1_arm` despite comment | **VERIFIED FIXED** | Enforces `should_hold_off_l1_arm` before arming initial low-confidence L1 plan while L2 is in flight. |
| **REV-11** | **P1** | `mixer.rs` | Mid-transition early EOS rewrote `sched.end_frame`, causing a +0.62 single-sample gain step click on Deck B | **VERIFIED FIXED** | Added smooth `FinishRamp` interpolating from current `(gain_a, gain_b)` to `(0.0, 1.0)` (`test_6_3_11`, max adjacent-sample delta `< 0.01`). |
| **REV-12** | **P1** | `mixer.rs` | `active_source_ms` published at end of `render_block()` AFTER `TransitionEvent::Committed` emitted -> OS media controls could read outgoing track's timestamp | **VERIFIED FIXED** | Publishes `secondary.source_position_ms()` with `Ordering::Release` strictly BEFORE emitting `Committed` (`test_6_3_11`). |
| **REV-13** | **P1** | `candidates.rs` | `outgoing_repetition_metrics` used `0.25 * win_dur.min(1.0)` allowing 0.25 s edge overlap to mark a 12 s unique window redundant | **VERIFIED FIXED** | Requires `ov >= 0.35 * win_dur.min(occ_dur.max(0.5))`. |
| **REV-14** | **P2** | `fingerprints.rs` | `merge_from` replaced at most one overlapping block; unknown duration inflated `coverage_ratio` to `1.0` | **VERIFIED FIXED** | Removes all lower-confidence overlapping blocks; caps unknown-duration `coverage_ratio <= 0.50` (`test_6_3_14`). |
| **REV-15** | **P2** | `controller.rs` | L1 overwrote promoted L2; `FeederRole::Outgoing` used unbounded `StreamReader::new` risking download-window hijacking | **VERIFIED FIXED** | Prevents L1 from downgrading existing L2; switches all background feeders to `bounded_decoder_cancellable`. |
| **REV-16** | **P2** | `scoring.rs`, `compatibility.rs`, `fallback.rs`, `controller.rs` | Confidence inflation on uncovered windows, 0.05 bass coverage threshold, optimistic fallback scores, false `BufferHealth::Starved` on primary EOS | **VERIFIED FIXED** | Confidence gated by window `feature_conf`; bass coverage raised to `0.35`; honest low-confidence `FallbackPlanner` (`test_6_3_14`); `!primary.is_eos()` + secondary occupancy check. |
| **REV-17** | **P2** | `candidates.rs`, `planner/mod.rs`, `constraints.rs` | Half/double-time `avg_bpm` corruption (`70 + 140 -> 105 BPM`); `MissedPreparationDeadline` unenforced | **VERIFIED FIXED** | `fold_bpm_octave(a, b)` octave folding + `ConstraintValidator` deadline check (`test_6_3_14`). |
| **REV-18** | **P3** | `decoder.rs`, `planner/harmony.rs`, `mixer.rs` | Panic error attribution to `decks[0]`; `0.60` vs `0.55` bass fallback; cancel ramp counted in cumulative overlap | **VERIFIED FIXED** | Per-worker `deck_idx`; aligned `0.55`; cumulative overlap gated on `pull_b && active_sched.is_some()`. |

---

## 2. Round 2 Regressions Caught & Verified Fixed in Round 3

| ID | Severity | Description | Resolution & Final Status |
|---|---|---|---|
| **NEW-01** | **P0** | Wave-6 `REV-04` fix collided on `scheduler.metrics.generation == secondary.generation` during `Committed`, reusing Track 2's epoch for Track 3, clamping Track 3's deadline to 1.5 s against Track 1, and routing Track 3's L1/L2 into `secondary.timeline` | **VERIFIED FIXED** — `NextTrackDiscovered` always bumps epoch; post-commit `on_prefetch_ready` uses fresh `allocate_auxiliary_epoch()` + Track 2 deadline; `TransitionCompleted` resets `secondary_analysis_epoch = 0` & calls `scheduler.adopt_proactive(...)` (`test_6_3_13`). |
| **NEW-02** | **P1** | `PrimaryEarlyWindow` L2 overwrote `primary.timeline`, discarding `[dur-45..dur]` outro L2 | **VERIFIED FIXED** — Separate `primary_outro_timeline` & `primary_early_timeline` with automatic horizon selection in `poll()` (`test_6_3_13`). |
| **NEW-03** | **P2** | `MixerEvent::Cancelled` did not cancel `secondary_analysis_cancel` | **VERIFIED FIXED** (`controller.rs:1700-1704`). |
| **NEW-04** | **P2** | Late `CompactStructuralReady` regressed `scheduler.stage` backwards from `TransitionArmed` | **VERIFIED FIXED** (`scheduler.rs:390-403`, verified in `test_6_3_13`). |
| **NEW-05** | **P2/P3** | Pre-stage `QueueClear`/`Repeat::One` when `self.staged.is_none()` leaves proactive job running until replaced (zero poisoning risk thanks to `Arc::ptr_eq`) | **DEFERRED (Non-blocking P3 CPU hygiene)** — tracked cleanly for future UI polish. |
| **NEW-06** | **P3** | Stale `armed_plan` retained when `recue_secondary_to` fell back to `compute_default_schedule` | **VERIFIED FIXED** (`controller.rs:992-994`). |

---

## 3. Verified Clean Invariants (All 3 Rounds)
- **Disabled Mode (`YTM_AUTOMIX_DEV=0` / unset):** Zero AutoMix threads, rings, `PrefetchReady` commands, or `bounded_decoder` calls.
- **RT Callback Discipline (`DualDeckMixer::render_block`/`next`):** Lock-free, allocation-free, I/O-free, log-free; retired consumers deferred via `drop_tx` + preallocated `drop_overflow`.
- **Auth / Privacy / Security:** Zero stream URLs, cookies, SAPISID tokens, or credentials logged or exposed.
