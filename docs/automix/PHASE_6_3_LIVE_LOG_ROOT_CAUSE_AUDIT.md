# YTM-RS Extended — Phase 6.3 Live Playback Log Root-Cause Audit (`PHASE_6_3_LIVE_LOG_ROOT_CAUSE_AUDIT.md`)

> **Auditor:** Agent 01 — Repository Auditor & Root-Cause Investigator (verified by Lead Orchestrator)
> **Starting Checkpoint:** `b06d6e4` (`feature/intelligent-automix`)
> **Primary Log Audited:** `logs/listening-tests/automix_ModeC_IntelligentAutoMix_2026-11-28_20-48-44.log` (Mode C, 48 kHz stereo, `overlap=4000ms`, `diag=true`)
> **Focus Incident:** Generation 12 (`302.581s`) -> Generation 13 (`155.621s`), log lines 755–848

---

## 1. Chronological Production Trace (Gen 12 → Gen 13)

| Timestamp (UTC) | Log Line | Event Observed | Source Symbol & Root Mechanism |
|---|---:|---|---|
| `15:30:14` | L757 | Gen 13 (`OulN7vTDq1I`, 2.63 MB Opus) prefetched **104 s before staging** | `Backend::prefetch` (`src/backend.rs:1699`) stored `(video_id, shared)` in `self.prefetched` without notifying `AutoMixController` or starting incoming analysis. |
| `15:30:14–15` | L758–759 | Gen 12 primary L1 & L2 timelines ready | `TransitionCompleted` (`controller.rs:722`) analyzed final 60 s (`~242.6..302.5s`) and overwrote Gen 12's intro timeline (`0..60s`). |
| `15:31:33` | L799–800 | Gen 12 playback jumps `80.051s` -> `261.631s`; `[PRIMARY_DECK_READY]` emitted again | User manual seek (`audio.rs:1898` -> `build_seek` -> `AudioCmd::Replace` -> `ctrl.start_primary` at `controller.rs:205`). `start_primary` wiped `self.primary.timeline` (`controller.rs:220`) and spawned new `FeederRole::Outgoing` clamped to `(302.581 - 60.0).max(261.631) = 261.631s`. |
| `15:31:35` | L803 | Gen 12 `ur` jumps `0 -> 2` (`10.67 ms`) | `start_primary` sent `MixerCmd::LoadPrimary` with an **unprimed 0-frame ring** while `DecodeWorker` waited up to `4 ms` in `BACKPRESSURE_SLEEP` (`decoder.rs:439`) + `80 ms` Opus seek preroll (`opus.rs:25`). |
| `15:31:58` | L815 | `[SECONDARY_DECK_STAGED] gen=13 behind gen=12` at `out_pos=286.6s/302.6s` (16.0 s remaining) | `audio::run` (`src/audio.rs:2175`) waits until `pos + stage_before(16s) >= d` before emitting `PrepareNext`. Only then does `stage_secondary` spawn `FeederRole::Incoming` (`controller.rs:322`). |
| `15:31:58` | L817–823 | Arms `GaplessHandoff` (`dur=0.01s`, `score=0.59`, `frame=36636622`) | `in_tl = None`: empty `[302.57..302.58s]` / `[0.0..0.01s]` slices hit `window_energy` sentinel `(-14.0, 0.5)` -> fake `Energy=1.00, Loudness=1.00`, and `overall_evidence_coverage()` returned `1.00` (ignoring `None` incoming timeline). |
| `15:32:00` | L826–834 | Gen 13 `Level1` arrives -> replaces `GaplessHandoff` (`reeval=0.46`) with `ShortSmoothFade` (`dur=3.69s`, `out=[288.71..292.40s]`, `in=[0.00..3.69s]`, `score=0.48`, `conf=0.19`) | `in_tl = Some(L1)` broke `GaplessHandoff`'s fake `1.00` energy match (`0.59 -> 0.46`). `incumbent_unsuitable` (`0.46 < 0.50 && 0.48 > 0.46 + 0.02`, `controller.rs:428`) bypassed `+0.04` hysteresis and armed a `conf=0.19` L1 plan whose `start_frame` was only **0.11 s ahead of `out_pos=288.6s`**. |
| `15:32:01` | L835 | `[TRANSITION_STARTED] 12->13 at frame=35971134` | Transition began immediately on L1-only plan. |
| `15:32:01` | L837 | `secondary timeline ready (gen 13) - lvl Level2` | Arrived **after** `TRANSITION_STARTED`; rejected by `controller.rs:393` (`Transitioning`). |
| `15:32:01–04` | L836–846 | `sched=177231`, `exec=177231` (`3.692s`), `Δpcm=169,587` (`3.533s`), `Δnonsilent=46,949` (`0.978s`, 26.5%) | Deck A was `-47.8 dB -> -63.5 dB` and Deck B (`in_start=0.0s`) had >750 ms of opening silence (`-96.0 dB` at `753ms`). |

---

## 2. Section 4 Investigation Verdicts (Verified Facts vs Hypotheses)

| Section | Finding Classification | Verified Root Cause |
|---|---|---|
| **4.1 Late secondary preparation** | **VERIFIED FACT** | `audio.rs:2175` gates `PrepareNext` strictly on `pos + 16s >= d`, and `Backend::prefetch` (`backend.rs:1699`) never notifies `AutoMixController` despite having `Arc<Shared>` ready 104 s early. Additionally, `StreamReader::new` (`stream.rs:827`) lifts `inner.limit` to full-file download unless a bounded reader is added. |
| **4.2 Incomplete outgoing coverage (`261.6..302.5s`)** | **VERIFIED FACT** | Tail-only feeder (`controller.rs:838, 880`) + seek wipe (`controller.rs:220`) + `WindowFinder` 45 s cap (`windows.rs:92`) + 3 structural offset bugs (`similarity.rs:93`, `boundaries.rs:207`, `segments.rs:142`). No compact full-track structural fingerprint exists. |
| **4.3 Low-confidence decisions & sentinels** | **VERIFIED FACT** | `bpm=0.0`, `vocal_entry=-1.0`, `key=?`, `phase_err=0.250s`, `drift=0.50b` are missing-data sentinels, NOT verified measurements. Sentinels actively distort scoring (`drift=0.50` triggers `ShortSmoothFade` bonus at `scoring.rs:204`; `overall_evidence_coverage()` ignores `None` at `context.rs:93`; `bass_score` jumps `0.60->0.75` on L1 at `compatibility.rs:370`). |
| **4.4 Analysis deadline failure** | **VERIFIED FACT** | Triggered by late 16 s staging + 60 s Cat C incoming decode exceeding 40 s prefetch + immediate L1 replanning (`controller.rs:668`) with `lead_time_secs.max(0.05)` (`candidates.rs:378`) arming 110 ms before transition start, locking out L2 1 s later. Hardcoded 45 s deadline (`controller.rs:954`) ignores actual time remaining. |
| **4.5 `GaplessHandoff` (0.59) → `ShortSmoothFade` (0.48 vs reeval 0.46)** | **VERIFIED FACT** | Both scores were corrupted by missing-data sentinels (`window_energy` `(-14.0, 0.5)` on empty 10 ms slices + `overall_evidence_coverage` inflation on `None` + `incumbent_unsuitable` `<0.50` rule firing on `conf=0.19` L1-only evidence). |
| **4.6 Scheduled vs audible overlap & counters** | **VERIFIED FACT** | `sched` & `exec` are per-transition (`3.692s`); `pcm` & `nonsilent` are **cumulative session counters** (never reset!). Confirmed exact deltas at 48 kHz: `Δpcm = 169,587` (`3.533s`), `Δnonsilent = 46,949` (`0.978s` post-deck-gain/norm, pre-master-volume `> 1e-3` peak). No pre-gain non-silent counter or per-transition isolation exists. |
| **4.7 Seek-related underruns (`ur: 0 -> 2`)** | **VERIFIED FACT** | Confirmed manual seek (`80.051s -> 261.631s`). `start_primary` loads an unprimed 0-frame ring into `DualDeckMixer` while `DecodeWorker` finishes `4 ms` sleep + `80 ms` Opus seek preroll -> 2 blocks (`10.67 ms`) of `got_a == 0`. Generation ownership remained valid (`gen 12`), but same-gen seek wiped `primary.timeline` and lacked monotonic `analysis_epoch` protection against out-of-order jobs. |
| **4.8 Existing early-exit capability (`292.40s` vs `302.581s`)** | **VERIFIED FACT** | `DualDeckMixer` already executes early outgoing exits cleanly (`10.18s` early in Gen 12->13, `15.16s` early in Gen 2->3) purely from `TransitionSchedule` without waiting for EOS. However, it resulted from a window-end candidate rather than repetition-aware shortening, and nonzero `in_start` is hardcoded to `0.0` end-to-end (even though `RtDeck::source_position_ms()` already supports `start_source_ms > 0`). |

---

## 3. Architectural Corrections Authorized for Waves 1–4

1. **Bounded Prefetch-Preserving Analysis Reader (`stream.rs`)** + **Proactive Prefetch-Time Preparation (`backend.rs`, `audio.rs`, `scheduler.rs`, `controller.rs`)**: Start compact structural & incoming analysis as soon as `Backend::prefetch` succeeds without lifting `Shared`'s prefetch block limit, and compute plan-aware decoder staging deadlines driven by earliest feasible musical exit.
2. **Two-Layer Multi-Resolution Structural Fingerprints & Arbitrary-N Repetition Intelligence (`analysis/structure/`)**: Compact beat/bar-synchronous structural fingerprints across available track coverage + fixed offset bugs + arbitrary-N repetition families, redundancy likelihood, unique-content risk, and intro importance.
3. **Typed Missing-Data & Confidence-Gated Joint Sequencing (`planner/`)**: Eliminate sentinel distortion (`Option` / availability-gated alignment, energy, harmony, vocals, coverage); jointly optimize `(outgoing_exit, incoming_entry, overlap_start, overlap_duration, envelope)`; hold off premature low-confidence L1 replacements while L2 is in flight with sufficient lead time.
4. **Silence-Aware Audible Overlap & Per-Transition Telemetry (`planner/energy.rs`, `diagnostics.rs`, `mixer.rs`)**: Track per-transition `transition_id`, `scheduled_frames`, `executed_frames`, `simultaneous_pcm_frames`, `pre_gain_non_silent_frames`, `post_gain_non_silent_frames`, pre/post-gain RMS, mixed RMS, and underruns alongside cumulative totals.
5. **Executable Nonzero Incoming Entry & Seek Priming (`decoder.rs`, `mixer.rs`, `controller.rs`, `audio.rs`, `ui/playback.rs`)**: Wire `start_source_ms` through `DecodeJob` (accurate seek for Opus/HLS + bounded frame-discard fallback for non-seekable AAC), wake `DecodeWorker` immediately on cancel, prime primary ring off-callback before `LoadPrimary` to eliminate seek `ur=2`, preserve same-gen timelines across seeks, add monotonic `analysis_epoch`, and sync OS media controls (`playback.rs:738`) with actual `position()`.

