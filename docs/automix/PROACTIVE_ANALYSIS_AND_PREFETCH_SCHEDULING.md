# Proactive Analysis, Bounded Prefetch Reading & Plan-Aware Scheduling (`PROACTIVE_ANALYSIS_AND_PREFETCH_SCHEDULING.md`)

> **Phase:** 6.3  
> **Primary Modules:** `src/stream.rs`, `src/backend.rs`, `src/audio.rs`, `src/automix/scheduler.rs`, `src/automix/controller.rs`

---

## 1. Root Problem Solved (Live Log 4.1 & 4.4)
In Phase 6.2 (`automix_ModeC_IntelligentAutoMix_2026-11-28_20-48-44.log`, L755–848):
- `Backend::prefetch` resolved and buffered the upcoming track (Gen 13) **104 seconds before Gen 12 ended**, yet AutoMix waited until `audio.rs:2175` reached `d - 16s` (`286.6s / 302.6s`) to stage and analyze Deck B.
- Opening `StreamReader::new` on a prefetched `Shared` unconditionally lifted `inner.limit = inner.blocks.len()`, defeating `set_prefetch_window_secs` and triggering unbounded background downloads.
- Consequently, incoming Level 2 analysis missed transition start by ~1 s, and early musical exits (e.g., 35–60 s before physical EOS) were impossible to prepare in time.

---

## 2. Bounded Analysis Reader (`src/stream.rs`)
Added `StreamReader::new_bounded`, `StreamReader::new_bounded_cancellable`, and `bounded_decoder_cancellable`:
- **Preserves Prefetch Limit:** Never modifies `inner.limit`, `inner.readers`, `inner.want`, or `inner.wants`.
- **Never Cancels Active Streams:** Dropping an `analysis_only` reader is a no-op (never sets `inner.cancelled = true`).
- **Windowed-Stream & Cancel Safety (REV-05):** Immediately returns `UnexpectedEof` if `idx >= inner.limit` or `inner.windowed && !inner.in_window(idx)`; checks cooperative `cancel: AtomicBool` with 50 ms `wait_timeout`; and `download_behind` now calls `shared.ready.notify_all()` on completion.
- **Universal Background Feeder Adoption (REV-15):** All background AutoMix feeders (`ProactiveIncoming`, `Incoming`, `Outgoing`, `OutgoingEarlyWindow`, `CompactStructural`) use `bounded_decoder_cancellable` so background analysis never hijacks Deck A download priority.

---

## 3. Proactive Preparation Flow (`Backend` -> `audio::run` -> `AutoMixController`)
```mermaid
flowchart LR
    P["Backend::prefetch resolves track"] -->|"AudioCmd::PrefetchReady"| A["audio::run"]
    A -->|"ctrl.on_prefetch_ready"| C["AutoMixController"]
    C -->|"bounded_decoder_cancellable"| F["ProactiveIncoming Feeder <=40s"]
    F -->|"AnalysisJob(epoch, deadline)"| W["AnalysisWorker (L1 + L2)"]
    W -->|"FeatureTimeline + IntroImportance"| C
    C -->|"should_stage_secondary(pos, dur)"| S["Dynamic Stage Trigger ahead of earliest_feasible_exit"]
    S -->|"StageNext -> stage_secondary"| B["Deck B inherits L2 via strict Arc::ptr_eq"]
```

### Back-to-Back Post-Commit Safety (`Track 1 -> Track 2 -> Track 3+`, REV-04 & NEW-01)
When `TransitionCommitted` fires at the midpoint of Track 1 -> Track 2, `audio::run` and UI immediately advance `current` / `wanted_gen` to Track 2 and call `Backend::prefetch` for Track 3 while `DualDeckMixer` is still completing the overlap tail (`primary.gen == 1`, `secondary.gen == 2`, `is_committed() == true`):
- `on_prefetch_ready` accepts `after_generation == self.primary.generation || (self.is_committed() && after_generation == self.secondary.generation)`.
- During the `Committed` tail, Track 3 receives a strictly fresh epoch via `allocate_auxiliary_epoch()` (never colliding with Track 2's `secondary_analysis_epoch`) and computes its analysis deadline against **Track 2** (`self.secondary`), not Track 1's ~1–2 s remaining tail.
- At `TransitionCompleted`, `secondary_analysis_epoch` resets to `0`, Track 3's proactive state survives deck rotation, and `ProactiveScheduler::adopt_proactive(...)` installs Track 3's epoch and readiness cleanly.

---

## 4. `ProactiveScheduler` (`src/automix/scheduler.rs`)
- **Explicit Lifecycle Stages:** `Idle -> NextTrackDiscovered -> PrefetchAvailable -> CompactStructuralReady -> DetailedWindowReady -> DecoderSeekRequested -> PcmReady -> TransitionArmed` (plus `DeadlineMissed`), with monotonicity guards preventing late `CompactStructuralReady` from regressing `TransitionArmed`.
- **Dynamic Stage Trigger:** `compute_stage_trigger_secs(&PrepBudgetInputs)` computes `target_exit - (analysis + seek + pcm_buffer + safety_margin)` clamped safely to `[current_pos, dur - min_lead]`, pulling staging ahead of eligible early redundant-chorus exits while preserving standard EOS staging when no early exit exists.
- **Dynamic Deadlines:** `compute_analysis_deadline(outgoing_pos, target_exit)` replaces the legacy static timeout with `(target_exit - outgoing_pos - 2.0s).clamp(1.5s, 30.0s)`.
- **L1 Hold-Off Gate:** `should_hold_off_l1_arm(incoming_l2_pending, candidate_confidence, time_remaining)` returns `true` when incoming L2 is in flight, `confidence < 0.35`, and `time_remaining > 3.0s`, preventing low-confidence Level 1 plans from locking out imminent Level 2 in both `stage_secondary` and `try_replan_intelligent_schedule`.
- **Strict Invalidation:** `invalidate_on_seek` bumps the epoch and clears outgoing-dependent exit deadlines while preserving valid incoming readiness; `invalidate_on_queue_change` bumps the epoch and resets to `Idle`.
