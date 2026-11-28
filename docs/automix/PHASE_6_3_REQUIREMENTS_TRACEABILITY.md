# YTM-RS Extended — Phase 6.3 Requirements Traceability Matrix (`PHASE_6_3_REQUIREMENTS_TRACEABILITY.md`)

> **Branch:** `feature/intelligent-automix`  
> **Starting Checkpoint:** `b06d6e4` (`789 passed, 0 failed, 48 ignored`, `0 Clippy warnings`)  
> **Scope Boundary:** Phase 6.3 ONLY — Phase 7–10 DSP (tempo sync / time stretching / pitch shifting / dynamic EQ / bass swap / filter sweeps / echo / vocal carving DSP / AI stem separation) strictly excluded.

---

## 1. Live-Log Forensic Observations (`4.1` – `4.8`) Traceability

| Spec ID | Live Log Observation (`automix_ModeC_..._20-48-44.log`, L755–848) | Verified Root Cause | Implementing Modules / Symbols | Verification Tests | Status |
|---|---|---|---|---|---|
| **4.1** | Gen 13 prefetched 104 s early (L757) but waited until `286.6s / 302.6s` (`d - 16s`) to stage/analyze | Hardcoded `d - 16s` trigger (`src/audio.rs:2175`); `StreamReader::new` lifted `inner.limit` (`src/stream.rs:827`); no `PrefetchReady` bridge from `Backend::prefetch` | `src/stream.rs` (`new_bounded`, `new_bounded_cancellable`, `bounded_decoder_cancellable`), `src/backend.rs` (`AudioCmd::PrefetchReady`), `src/audio.rs` (`should_stage_secondary`), `src/automix/controller.rs` (`on_prefetch_ready`), `src/automix/scheduler.rs` (`ProactiveScheduler`) | `stream::tests::bounded_reader_*`, `stream::tests::bounded_stream_reader_exits_promptly_*`, `scheduler::tests::*`, `test_6_3_01`, `test_6_3_03`, `test_6_3_13` | **PASS** |
| **4.2** | Outgoing analysis covered only `261.6..302.5s` (40.9 s tail) with no full-track structural view | Tail-only feeder (`controller.rs:881`); same-gen seek wiped `primary.timeline`; 45 s cap in `WindowFinder`; 3 structural offset bugs (`similarity.rs`, `boundaries.rs`, `segments.rs`) | `src/automix/analysis/structure/{fingerprints.rs,similarity.rs,boundaries.rs,segments.rs,repetition.rs}`, `src/automix/controller.rs` (`spawn_compact_structural_feeder`, `primary_outro_timeline`/`primary_early_timeline`, same-gen seek preservation) | `fingerprints::tests::*`, `repetition::tests::*`, `test_6_3_01`, `test_6_3_04`, `test_6_3_08`, `test_6_3_13` | **PASS** |
| **4.3** | Missing-data sentinels distorted `cov`, `energy`, `loudness`, `drift`, `bass` | `overall_evidence_coverage()` returned `1.00` on `in_tl = None`; `window_energy` returned `(-14.0, 0.5)`; sentinel `drift=0.50` gave `ShortSmoothFade` a `0.86` bonus; `bass_score` jumped `0.60 -> 0.75` on L1 | `src/automix/planner/{context.rs,energy.rs,scoring.rs,fallback.rs,harmony.rs}`, `src/automix/analysis/harmony/compatibility.rs` | `energy::tests::*`, `compatibility::tests::*`, `test_6_3_03`, `test_6_3_06`, `test_6_3_14` | **PASS** |
| **4.4** | Incoming Level 2 missed transition start by 1 s; Level 1 locked out L2 (`conf=0.19`, `0.11s` lead) | Late staging + immediate L1 arming without hold-off + `lead_time_secs.max(0.05)` vs `150ms` replan guard | `src/automix/scheduler.rs` (`should_hold_off_l1_arm`, `compute_analysis_deadline`), `src/automix/controller.rs` (`stage_secondary` + `try_replan_intelligent_schedule` L1 hold-off + `conf >= 0.30` gate), `src/automix/planner/candidates.rs` (`lead_time_secs.max(0.20)`) | `test_6_3_02`, `test_6_3_03`, `scheduler::tests::*` | **PASS** |
| **4.5** | `GaplessHandoff` (0.59) dropped to 0.46 on L1 and lost to `ShortSmoothFade` (0.48, `conf=0.19`) | Sentinel `window_energy` collapsed when L1 arrived, triggering `incumbent_unsuitable` without confidence gate | `src/automix/planner/energy.rs`, `src/automix/controller.rs` (`candidate.scores.confidence >= 0.30` + L1 hold-off) | `test_6_3_02`, `test_6_3_03` | **PASS** |
| **4.6** | `sched=3.692s`, `exec=3.692s`, `pcm=3.533s`, but `nonsilent=0.978s` (26.5%) + cumulative/per-transition ambiguity | Cumulative `both_decks_*` counters mixed with per-transition `last_transition_overlap_frames`; Deck A `-47..-63 dB` + Deck B opening silence at `in_start=0` | `src/automix/diagnostics.rs` (isolated `transition_id`, `cur_transition_*`, `last_transition_*`, `deck_a/b_pre_gain_rms_milli_db`), `src/automix/mixer.rs` (reset per transition), `src/automix/planner/energy.rs` (`evaluate_audible_overlap`) | `test_6_3_06`, `mixer::tests::*` | **PASS** |
| **4.7** | Seek underruns (`ur: 0 -> 2` on Gen 12 seek, `ur=41` on Gen 1 start) | Loading 0-frame unprimed ring while `DecodeWorker` slept `4ms` in `BACKPRESSURE_SLEEP` + Opus seek preroll | `src/automix/decoder.rs` (`wait_ring_primed`, `BACKPRESSURE_SLEEP = 1ms`), `src/automix/controller.rs` (`start_primary` off-callback priming before `LoadPrimary`) | `test_6_3_08`, `decoder::tests::*` | **PASS** |
| **4.8** | Early outgoing exit (`292.4s` vs `302.581s`) worked cleanly, but `in_start` was hardcoded to `0.0` & media controls reset to `0` | Hardcoded `in_start = 0.0` in planner/decoder/controller; `src/ui/playback.rs:738` passed `Duration::ZERO` | `src/automix/decoder.rs` (`submit_at`), `src/automix/controller.rs` (`stage_secondary` + `recue_secondary_to`), `src/automix/mixer.rs` (`LoadSecondary { start_source_ms }`, `active_source_ms` before `Committed`), `src/ui/playback.rs:738` (`m.start(self.audio.status.position())`) | `test_6_3_05`, `test_6_3_07`, `test_6_3_11` | **PASS** |

---

## 2. Core Functional & Architectural Requirements Traceability

| Requirement Area | Implementation | Verified Status |
|---|---|---|
| Bounded prefetch-time analysis without lifting `inner.limit` or cancelling on drop | `StreamReader::new_bounded` / `new_bounded_cancellable`, `bounded_decoder_cancellable` (`src/stream.rs`) | **PASS** |
| Dynamic plan-aware staging ahead of early redundant exits | `ProactiveScheduler::compute_stage_trigger_secs`, `AutoMixController::should_stage_secondary`, `src/audio.rs` | **PASS** |
| Monotonic `analysis_epoch` + post-commit `PrefetchReady` (Track 1->2->3+) | `ProactiveScheduler::{next_epoch, allocate_auxiliary_epoch, adopt_proactive, bind_secondary_generation}` + `controller.rs` | **PASS** |
| Multi-resolution `CompactStructuralContext` (< 40 KiB, bounded `<= 320` fps) | `src/automix/analysis/structure/fingerprints.rs` (measured peak `12.1 KiB` in `test_6_3_09`) | **PASS** |
| Arbitrary-N repetition families (1, 2, 3, 5, 10, >10), variable durations, ±1/±2 semitone modulation, climax & verse & future-content protection | `src/automix/analysis/structure/repetition.rs` (`RepetitionAnalyzer`) + `planner/windows.rs` | **PASS** |
| Incoming intro importance estimation & conservative nonzero entry points | `RepetitionAnalyzer::estimate_intro_importance`, `WindowFinder::find_incoming_entry_points` | **PASS** |
| Joint outgoing-exit × incoming-entry optimization with compatible vocal overlap on redundant repetitions | `src/automix/planner/{windows,candidates,scoring,vocals,energy,constraints,mod}.rs` | **PASS** |
| Silence-aware audible overlap prediction & per-transition pre/post-gain telemetry | `evaluate_audible_overlap` (`planner/energy.rs`) + `AutoMixDiagnostics` + `DualDeckMixer` | **PASS** |
| Executable nonzero incoming entry (`seekable` + bounded `<= 60s` non-seekable discard) & early exit | `DecodeWorker::submit_at`, `stage_secondary`, `recue_secondary_to`, `DualDeckMixer` (verified with Goertzel FFT in `test_6_3_07`) | **PASS** |
| Extended `--automix-preview` JSON/MD/WAV exports (all Section 15.2 fields) | `src/automix/preview.rs` (verified in `test_6_3_10` & `test_6_2_13`) | **PASS** |
| Real-time safety (0 RT allocs/locks/I/O/logging, deferred consumer drops, click-free cancel/finish ramps) | `DualDeckMixer` (`CancelRamp`, `FinishRamp`, `drop_overflow`, `event_overflow`) | **PASS** |
| Disabled mode zero overhead (`YTM_AUTOMIX_DEV=0` / unset) | Profile H = `0.00 ms` / `0.00 KiB`; zero AutoMix threads or `PrefetchReady` commands | **PASS** |
| External MIR datasets (GTZAN/Ballroom/MUSDB18/SALAMI/Isophonics) | Not bundled in repo (licensing/copyright); offline CLI accepts user local audio | **NOT EXECUTED / BLOCKED** |
| Physical Category A/B low-end hardware runs | Tested via OS CPU affinity (`0x3` / `0xF`) + 16-thread contention simulation on i9-14900HX | **MANUAL VERIFICATION REQUIRED** |
| Subjective real-world listening acceptance | Automated technical gates pass; subjective evaluation owned by user | **MANUAL VERIFICATION REQUIRED** |
| Phase 7–10 DSP suspension | Zero tempo stretching, pitch shifting, dynamic EQ, bass swaps, filter sweeps, echo, vocal carving DSP, or AI stems | **PASS (STRICTLY HELD)** |
