# Phase 1 Dual-Deck Real-Time Audio Engine (`DUAL_DECK_ENGINE.md`)

> **Classification:** **Verified Implementation Facts** (Phase 1 implemented on branch `feature/intelligent-automix` from `grapedjuice/ytm-rs` v0.4.0 @ `14d62b7`).  
> **Default State:** Disabled (`YTM_AUTOMIX_DEV` unset) -> zero workers, zero ring buffers, zero CPU/RAM delta, 100% original upstream playback path.

---

## 1. Verified Signal & Thread Ownership Architecture

```text
[Network / Offline Disk]
  stream::Shared (4 Tokio "net" workers; expanded 30-45 s bounded prefetch window when YTM_AUTOMIX_DEV enabled)
        │
        ▼ (non-RT: runs on bounded background DecodeWorker threads "automix-dec-a" / "automix-dec-b")
  TrackDecoder (rusty-opus 48 kHz | symphonia HLS ADTS | Mp4Trim + rodio::Decoder AAC/MP3)
        │
        ▼ (non-RT: FormatNormalizer — channel layout + 16-zero Blackman windowed-sinc resampler, 0-frame offset)
  PcmProducer -> rtrb::RingBuffer<f32> (bounded SPSC, default 3.5 s stereo f32 ~1.34 MB/deck)
        │
        ▼ (RT AUDIO CALLBACK: wait-free, lock-free, allocation-free, syscall-free!)
  DualDeckMixer (impl Iterator<Item = f32> + rodio::Source, added ONCE to Output.mixer)
   ├─ SharedClock (monotonic rendered_frames u64, exact sub-span splits at start/commit/end frames)
   ├─ RtDeck A (Primary) + RtDeck B (Secondary), independent norm glide & underrun recovery
   ├─ Chunked SPSC reads (1 rtrb call per contiguous sub-span, <= 256 frames)
   ├─ EqualPower / Linear / SmoothFadeIn / SmoothFadeOut gain envelopes (frame-locked across stereo pairs)
   ├─ Deferred-drop bounded channel -> retired PcmConsumers destroyed on non-RT "audio" thread
   └─ Lock-free RMS & preallocated 24-band Spectrum metering into AudioStatus
        │
        ▼ (UNCHANGED upstream Output.mixer -> Bridge -> Device / AirPlay)
  audio::Bridge (10-band eq::Eq -> stereo::Stereo -> 2 ms lookahead limiter::Limiter)
        │
        ▼
  Local cpal MixerDeviceSink (WASAPI / CoreAudio / ALSA)  OR  Remote AirPlay 1 & 2 (destination::Stream)
```

---

## 2. Module & Symbol Map (`src/automix/`)

| File | Key Types / Functions | Ownership / Thread | Responsibility |
|---|---|---|---|
| `src/automix/mod.rs` | `DeckId`, `AudioFormat`, `EnvelopeKind`, `TransitionSchedule`, `CancelReason`, `TransitionEvent`, `DevConfig` | Shared value types | Configuration (`YTM_AUTOMIX_DEV`), envelope math (`Linear`, `EqualPower`, `SmoothFadeIn`, `SmoothFadeOut`), exact frame-schedule math |
| `src/automix/buffer.rs` | `pcm_ring`, `PcmProducer`, `PcmConsumer`, `BufferMeta`, `BufferStats` | Producer: DecodeWorker; Consumer: RT callback | Bounded, frame-aligned wait-free SPSC ring buffer over `rtrb 0.4.1` with atomic occupancy/watermarks, EOS, cancel, error, and underrun counters |
| `src/automix/clock.rs` | `SharedClock`, `SharedClockTelemetry` | `SharedClock`: RT callback; Telemetry: lock-free atomics | Separates `rendered_frames` (output clock), per-deck `consumed_frames` (source position, never incremented on underruns), and `output_latency_ms` (WASAPI/AirPlay delay) |
| `src/automix/deck.rs` | `RtDeck`, `PerDeckDspHook`, `DeckControl` | `RtDeck`: RT callback; `DeckControl`: `"audio"` thread | Independent Deck A/B playback state, 5 ms norm glide, 5 ms underrun recovery ramp, Phase 7/8 DSP extension point, safe `Shared` cancellation |
| `src/automix/decoder.rs` | `FormatNormalizer<S>`, `DecodeWorker`, `DecodeJob`, `BoxedAudioSource` | Background threads `"automix-dec-a"`, `"automix-dec-b"` | Off-callback decoding, mono<->stereo/multi-ch normalization, 16-zero Blackman windowed-sinc resampling (`f64` exact rational phase, zero cumulative drift, 0-frame latency offset, full EOS flush), panic isolation via `catch_unwind`, 4 ms backpressure sleep |
| `src/automix/mixer.rs` | `DualDeckMixer`, `MixerCmd`, `MixerEvent`, `MixerChannels`, `UpstreamLink`, `MIXER_BLOCK_FRAMES` (256) | Real-time cpal / AirPlay audio callback | Sample-accurate dual-deck mixing, sub-span chunked SPSC reads, pause fade, volume smoothing, deterministic underrun handling, deck rotation, deferred-drop retirement |
| `src/automix/transition.rs` | `TransitionState`, `StateEvent`, `StepOutcome`, `TransitionStateMachine` | `"audio"` control thread | Enforces legal 10-state transition table (`Disabled`..`Fallback`), rejects stale generations, enforces **exactly-once** `TransitionCommitted` per generation |
| `src/automix/controller.rs` | `AutoMixController`, `ControllerNotice` | `"audio"` control thread (instantiated ONLY when `DevConfig::from_env().is_some()`) | Owns the 2 bounded `DecodeWorker`s, `TransitionStateMachine`, `DeckControl` A/B, deferred consumer reclamation, and diagnostics logging |
| `src/automix/diagnostics.rs` | `AutoMixDiagnostics`, `DiagnosticsSnapshot`, `DeckDiagAtomics`, `DiagState`, `DiagDeckState` | Atomics updated at block boundaries; formatted off-callback | Full non-blocking telemetry snapshot (`summary_line()`) |
| `src/automix/tests.rs` | Groups A–H (13 automated tests) + `bench_phase1_synthetic_suite` | `#[cfg(test)]` | Deterministic synthetic fixtures, custom `#[global_allocator]` RT zero-allocation proof, stress & benchmark harness |

---

## 3. Upstream Touchpoints (Minimal & Surgical)

| Upstream File | Change Summary | Bypassed When Disabled? |
|---|---|---|
| `Cargo.toml` & `Cargo.lock` | Added single zero-dependency crate `rtrb = "0.4.1"` (`MIT OR Apache-2.0`) | Unused at runtime |
| `src/main.rs` | Added `mod automix;` (1 line) | Yes |
| `src/stream.rs` | Added `Shared::set_prefetch_window_secs(&self, target_secs: u32)` (bounded 30–45 s intro prefetch respecting HLS segments & `AHEAD` window cap) | Never called when disabled (`HEAD_BLOCKS = 2` preserved) |
| `src/backend.rs` | Opt-in `set_prefetch_window_secs` in `prefetch()` and `AudioCmd::StageDualDeck` (raw decoder off-callback) in `stage_next()` | Yes (`DevConfig::from_env()` / `is_enabled()`) |
| `src/audio.rs` | Added `channels`/`rate` on `Output`, `AudioCmd::StageDualDeck`, `AudioEvent::Transition*`, `pub(crate)` on 5 telemetry atomics, and `Option<AutoMixController>` in `audio::run` | **100% `None` when disabled** (0 workers, 0 buffers, original `Player` path) |
| `src/ui/playback.rs` & `src/ui/responses.rs` | Allowed `stage_next`/`sync_staged` when `DevConfig::is_enabled()`; wired `AudioEvent::TransitionCommitted` to existing `on_gapless_advanced` queue/lyrics/media/scrobble handoff | Yes |

---

## 4. Clock Semantics, Deck Rotation & Failure Recovery

### Shared Clock Invariants
- **`SharedClock::rendered_frames`**: Monotonic output frame counter at `Output.rate`. Advances only when unpaused and at least one deck is loaded; freezes completely once pause fade reaches 0.0 so pause/resume never shifts a scheduled transition frame.
- **`RtDeck::consumed_frames`**: Incremented strictly by `got_a` / `got_b` actual non-underrun frames pulled from `rtrb`. Never falsely incremented during buffer underruns.
- **`output_latency_ms`**: Tracked separately (`AudioStatus::latency_ms` — ~62 ms WASAPI, ~2002 ms AirPlay) so `audible_position = source_pos.saturating_sub(output_latency)`.

### Transition Lifecycle & Deck Rotation
1. Audio loop requests `PrepareNext` at `config.stage_before()` (default `overlap + 12 s`, capped at `duration / 2`).
2. `Backend::stage_next` warms head blocks and sends `AudioCmd::StageDualDeck` with raw `TrackDecoder`.
3. `AutoMixController::stage_secondary` submits `DecodeJob` to the inactive `DecodeWorker` (`1 - primary_worker`), sends `MixerCmd::LoadSecondary`, computes exact `(start_frame, commit_frame, end_frame)` on `SharedClock`, and sends `MixerCmd::ArmTransition`.
4. At exact `cur_frame == start_frame`: `DualDeckMixer` verifies Deck B has `>= 20 ms` buffered (or clean short EOS), begins overlap, and emits `TransitionStarted`.
5. At exact `cur_frame == commit_frame` (midpoint): `DualDeckMixer` emits `TransitionCommitted` **once** -> `audio::run` CAS-updates `wanted_gen` -> UI runs `on_gapless_advanced` (advancing `queue.index`, lyrics, SMTC/MPRIS, Discord, scrobbles, `top_up`, `prefetch_next`).
6. At exact `cur_frame == end_frame`: `DualDeckMixer` swaps `primary <-> secondary`, sends retired Deck A `PcmConsumer` to `drop_tx` (reclaimed off-callback), flips `primary_worker = 1 - primary_worker`, cancels old Deck A `Shared` stream, and emits `TransitionCompleted`.

### Underrun & Error Matrix
- **Deck B unavailable/errored at `start_frame`:** Cancels transition (`DeckBNotReady` / `DeckBError`), Deck A plays uninterrupted to normal EOS.
- **Deck B underruns mid-overlap:** Counts `underrun_count` + `missing_frames`, preserves Deck A gain smoothly (`deck_gain.max(1.0 - rec_b)`), aborts transition back to Deck A after 40 ms consecutive underrun if uncommitted.
- **Deck A underruns:** Holds `consumed_frames`, applies 5 ms anti-click fade to silence, counts underrun/missing frames, and smoothly fades back up when frames arrive.
- **Decoder panic:** Isolated inside `DecodeWorker` via `std::panic::catch_unwind`; sets `BufferMeta::set_error` without ever panicking the RT audio callback.

---

## 5. Temporary Phase 1 Compatibility Limitations & Rollback

### Explicit Phase 1 Bypasses (Retaining Upstream Path Safely)
1. **Non-1.0× playback speed (`speed != 1.0`):** Explicitly bypasses dual-deck path to upstream `tempo::Tempo` (independent per-deck pitch-preserving time stretching is Phase 7).
2. **Manual Crossfade (`Settings › Playback › Crossfade > 0`):** Explicitly bypasses dual-deck path so upstream manual crossfade works identically.
3. **Podcast RSS feeds (`shared.feed == true`):** Explicitly bypasses dual-deck path (ad-inserted variable lengths).
4. **Listen Together (Jam Guest mode):** UI suppresses staging when `jam.guest()` is true.

### Rollback Procedure
- **Runtime rollback (zero code change):** Unset `YTM_AUTOMIX_DEV` (default). Zero workers/buffers are spawned; application executes 100% original upstream playback path.
- **Git rollback:** Branch `main` remains untouched at upstream `14d62b7`. Reverting Phase 1 requires only dropping `src/automix/`, reverting the single `rtrb` dependency in `Cargo.toml`/`Cargo.lock`, and reverting the minimal adapter hunks in `src/{main,stream,backend,audio,ui/playback,ui/responses}.rs`.
