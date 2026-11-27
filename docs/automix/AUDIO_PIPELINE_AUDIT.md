# Audio Pipeline Audit & Dual-Deck Feasibility Assessment (`AUDIO_PIPELINE_AUDIT.md`)

> **Classification:** Sections 1–5 are **Verified Facts** from `grapedjuice/ytm-rs` v0.4.0 @ `14d62b7`. Section 6 is a **Source-Backed Engineering Feasibility Assessment** for Intelligent AutoMix.

---

## 1. End-to-End Signal Path (Verified)

```text
[Network / Disk]
  YouTube InnerTube (WebMusic WEB_REMIX + QuickJS EJS | VisionOS | VisionOS HLS | yt-dlp | RSS Feed)
  or Offline .m4a (downloads::open -> Shared::from_bytes)
        │
        ▼ (4 Tokio download workers per stream, 64 KiB first + 256 KiB blocks, or HLS segments)
  stream::Shared { Mutex<Inner>, Condvar ready, blocks: Vec<Option<Bytes>> }
        │
        ▼ (StreamReader: Read + Seek; blocks on Condvar if block missing!)
  TrackDecoder (outputs interleaved f32 samples)
   ├─ TrackDecoder::Opus  -> symphonia MkvReader + rusty_opus::OpusDecoder (48 kHz, pre_skip + DiscardPadding trim)
   ├─ TrackDecoder::Hls   -> ID3/ADTS (or mpeg2ts-reader->ADTS) + symphonia AacDecoder (44.1/48 kHz)
   └─ TrackDecoder::Aac   -> Mp4Trim(elst) + rodio::Decoder (symphonia isomp4/aac/mp3, typically 44.1 kHz)
        │
        ▼ (runs inside cpal / AirPlay audio callback thread!)
  tempo::Tempo<TrackDecoder>  (shared Arc<Speed>: 1.0x passthrough | WSOLA pitch-keep | windowed-sinc resample)
        │
        ▼
  audio::Meter<Tempo<...>>    (GaplessGate, per-song norm_gain 5ms glide, linear crossfade Ramp, pause fade, RMS, 24-band Spectrum)
        │
        ▼
  rodio::Player (1 active + N fading Players; player.set_volume = slider_gain * sleep_vol)
        │
        ▼
  rodio::mixer::Mixer (mixes Players at device channel count & sample rate, fallback 2ch / 48 kHz)
        │
        ▼ (MixerSource handed across device/AirPlay switches via Output.slot Mutex on frame boundaries)
  audio::Bridge
   ├─ eq::Eq           (10-band cascaded biquad graphic EQ, least-squares fit, headroom pre-gain, 64-bit state)
   ├─ stereo::Stereo   (BS2B headphone crossfeed, mono sum, constant-power L/R balance, 20ms glide)
   └─ limiter::Limiter (2 ms lookahead peak limiter, -1 dBFS ceiling = 0.891, 100 ms release)
        │
        ▼
  Output Sink
   ├─ Local:  rodio::MixerDeviceSink (cpal WASAPI / CoreAudio / ALSA, ~50ms + 10ms + 2ms lookahead latency)
   └─ Remote: destination::Stream -> airplay::Session (resample 44.1 kHz stereo -> ALAC 352-frame RTP/AP2, 2000ms latency)
```

---

## 2. Stream Acquisition, Formats & Loudness Metadata (Verified)

### Resolution & Format Priority
- **Signed-in Premium (`Source::WebMusic`, `src/webmusic.rs` L379–L474):** `WEB_REMIX` `/player` + embedded `rquickjs` EJS solver (`src/jsc.rs`). Playback priority: `774` (~256k Opus) -> `141` (~256k AAC) -> `251` (~128–160k Opus) -> `140` (~128k AAC) -> `139` (~48k HE-AAC). Downloads force AAC (`141`/`140`/`139`) for `.m4a` tagging.
- **Anonymous Default (`Source::VisionOs`, `src/innertube.rs` L75–L95):** Unciphered URLs. Playback priority: `251` (Opus) -> `140` (AAC) -> `139`.
- **HLS Fallback (`Source::VisionOsHls`, `src/innertube.rs` L106–L124; `Source::SafariHls`, `src/hls.rs` L54–L67):** Packed-audio ID3+ADTS (`GROUP-ID="234"`, ~128k AAC-LC) or MPEG-TS (`mpeg2ts-reader` demuxing ADTS during download, `src/hls/transport.rs` L33–L85).
- **Last-Resort Fallback (`src/ytdlp.rs`):** Auto-downloaded `yt-dlp` (SHA-256 verified) + Node.js (`src/node.rs`) or QuickJS-ng; selects `"140/bestaudio[ext=m4a]"`.
- **Offline Downloads (`src/downloads.rs` L686–L691):** Reads complete `.m4a` into RAM via `std::fs::read` -> `Shared::from_bytes`.

### Loudness Metadata (`src/innertube.rs` L29–L35; `src/audio.rs` L778–L844)
- Extracts `format["loudnessDb"]` or `(trackAbsoluteLoudnessLkfs ?? perceptualLoudnessDb) - (loudnessTargetLkfs ?? -14.0)`.
- Populated for `WebMusic`, `VisionOs`, `VisionOsHls`, and persisted in `downloads.json` (`Entry::loudness_db`). `None` for `YtDlp`, `SafariHls`, and RSS `Feed`.
- Applied per-source in `Meter` (`Normalize::Normal` = -14 LUFS, `Normalize::Quiet` = -19 LUFS, capped at `MAX_BOOST_DB = 6.0 dB`, 5 ms exponential glide `NORM_GLIDE_TAU_MS`, `src/audio.rs` L301, L412–L420, L823–L839).

### Boundary Trimming & Non-Music Skips
- **Container edge accuracy:** Opus trims `pre_skip` and WebM `DiscardPadding` (`0x75A2`, `src/opus.rs` L124, L175–L180); MP4 trims `elst` priming/padding via `Mp4Trim` (`src/stream.rs` L853–L985).
- **Trailing silence skip (`silent_tail`, `src/audio.rs` L1122–L1136, L2066–L2087):** Polled every 100 ms; skips remaining track if `pos * 2 >= length` and `Meter` RMS < `0.001` (-60 dBFS) for `3 s`.
- **SponsorBlock (`src/sponsorblock.rs`; `src/ui/playback.rs` L817–L861):** Enforced reactively on the **UI thread** (seek or advance on non-music segments). Future AutoMix must query SponsorBlock segments during transition planning so transitions target effective musical outro/intro bounds rather than skipped talking segments.

---

## 3. Buffering, Prefetching & Memory Bounds (Verified)

- **Block layout (`src/stream.rs` L21–L60):** Block 0 = `64 KiB` (`FIRST`), subsequent blocks = `256 KiB` (`BLOCK`), fetched by `WORKERS = 4` Tokio tasks with 20 s per-chunk stall timeout (`STALL`), secondary CDN host failover (`second_host`), up to `MAX_REFRESHES = 2` on HTTP 403, and `RETRIES = 6` quadratic backoff.
- **Windowing (`src/stream.rs` L43–L45, L109–L111):** Files `<= 40 MiB` (`WINDOWED_FROM`) stay fully in RAM as `Vec<Option<Bytes>>` (typical song: 3–10 MiB). Files `> 40 MiB` (or `> 160` HLS segments) keep a sliding window of `BEHIND = 8` + `AHEAD = 40` = 48 blocks (~12 MiB) per active `StreamReader`.
- **Next-Track Prefetch (`Backend::prefetch`, `src/backend.rs` L1699–L1740):** Triggered as soon as the current track starts playing. Waits concurrently for `playing.finished().await` before pulling bytes so the active track gets full bandwidth, then downloads `HEAD_BLOCKS = 2` (**320 KiB**, ~10 s at 256 kbps, or 2 HLS segments) into `backend.prefetched`.
- **Gapless Staging (`Backend::stage_next`, `src/backend.rs` L2033–L2116):** Triggered `GAPLESS_STAGE_BEFORE = 10 s` (speed-scaled) before track end. Opens decoder (lifting `HEAD_BLOCKS` cap to full download), pre-decodes first `Tempo` block, waits up to 1 s in `warm_head`, and sends `AudioCmd::QueueNext`.
- **AutoMix Implication:** Current prefetch fetches only the first ~10 s (320 KiB) of Track B, and gapless staging starts only 10 s before Track A ends. AutoMix needs Track B's first ~20–45 s (intro analysis window) AND Track A's tail ~30–60 s (already in `Shared` for `< 40 MiB` tracks once download completes!) ready **well before** the transition window—typically 20–30 s before Track A's end.

---

## 4. Existing DSP Modules & Real-Time Behavior (Verified)

| Module | Location in Chain | Algorithm | Real-Time Safety |
|---|---|---|---|
| `audio::tempo::Tempo` (`src/audio/tempo.rs`) | Per-track (pre-mixer) | 1.0x passthrough; `keep_pitch=true`: 20 ms Hann WSOLA with ±15 ms coarse/fine NCC search (L56–L61, L281–L354); `keep_pitch=false`: 8-zero Blackman windowed-sinc resampler (L98–L147). Pre-allocated buffers (`BLOCK = 1024`, `DRAIN = 8192`). | No allocations during `next()`; **however**, shares one global `Arc<Speed>` across all tracks, and calls `inner.next()` (`TrackDecoder` -> `StreamReader`) synchronously on the audio callback thread. |
| `audio::Meter` (`src/audio.rs` L318–L487) | Per-track (pre-mixer) | `GaplessGate`, per-track `norm_gain` (5 ms glide), linear `Ramp::In`/`Ramp::Out`, 200 ms / 5 ms pause fade, 2048-sample RMS, optional 24-band biquad `Spectrum`. | Mostly lock-free atomics; minor allocations/channel send: lazy `Spectrum` init (L451) and unbounded `tx.send(GaplessStarted)` (L389). |
| `audio::eq::Eq` (`src/audio/eq.rs`) | Master (post-mixer, inside `Bridge`) | 10-band octave-spaced (31.25 Hz–16 kHz) RBJ peaking biquads in `f64` TDF-II with Välimäki–Liski least-squares slider fitting (`fit`, L106–L149), peak headroom pre-gain (`headroom_db`, L183–L203), 1500 blocks/s glide, denormal flush (`< 1e-20`). | Zero allocations on callback; **post-mixer only** (cannot EQ Deck A and Deck B independently). |
| `audio::stereo::Stereo` (`src/audio/stereo.rs`) | Master (post-mixer, inside `Bridge`) | BS2B crossfeed (`Light`/`Medium`/`Strong`), mono fold-down, constant-power L/R balance, 20 ms glide, denormal flush, NaN guard. | Zero allocations on callback; single `AtomicU32` parameter pack. |
| `audio::limiter::Limiter` (`src/audio/limiter.rs`) | Master (last in `Bridge`) | 2 ms lookahead (`LOOKAHEAD_MS = 2`), monotonic `VecDeque` peak tracker, -1 dBFS (`0.891`) ceiling, 100 ms release. | Note: `VecDeque::new()` in `Limiter::new` (L55) is not pre-reserved with capacity `lookahead + 1`, so `push_back` may perform a tiny one-time growth in the first 2 ms; steady-state is allocation-free. |

### Critical Real-Time Blocking Risks Discovered (Verified)
1. **Network wait on audio callback thread (`src/stream.rs` L754–L778):** `TrackDecoder::next` calls `StreamReader::read` -> `block_at`, which locks `Shared::inner` (`std::sync::Mutex`) and **blocks on `Condvar::wait`** if a block is not yet downloaded. Under dual-deck playback, a stall on Deck B would freeze the cpal callback and cause an audible dropout on Deck A.
2. **In-place `try_seek` blocking (`src/audio.rs` L1785–L1791):** `player.try_seek(pos)` executes inside the audio callback; on incomplete Opus/HLS or windowed streams, seeking to an unbuffered block triggers `StreamReader::block_at` on the callback thread.
3. **Decoder heap allocations:** Symphonia (`MkvReader`, `AacDecoder`, `rodio::Decoder`) and `OpusSource`'s `Arc<Mutex<Tail>>` (`src/opus.rs` L70, L176) run directly on the audio callback thread.

---

## 5. Existing Crossfade & Gapless Analysis (Verified)

- **Crossfade (`src/audio.rs` L275–L289, L653–L695, L1499–L1518, L1700–L1719, L2034–L2049):**
  - Triggered by the `"audio"` thread polling `song_pos(&song_ms)` every **100 ms** (`recv_timeout`, L1459).
  - Emits `AudioEvent::Ending` when `pos + crossfade_ms * speed >= length` (requires `length > 2 * crossfade`).
  - UI handles `Ending` on its next frame, advances the queue, sends `AudioCmd::Handoff` (moves current `Player` into `fading: Vec<Fading>` with `waiting = Some(...)`, holding at full volume for up to `HANDOFF_WAIT = 3 s` while Track B loads), then dispatches `Req::Play`.
  - When `AudioCmd::Start` arrives, `Fading::start` writes `fade_in = len` into Track A's `fade_out` atomic and constructs Track B's `Meter` with `Ramp::In { at: 0, len }`.
  - **Key limitation:** Timing jitter is **tens to hundreds of milliseconds** (100 ms audio poll + UI frame latency + backend `spawn_blocking` open + rodio mixer queue boundary). Ramps are purely linear, fixed-duration, un-beatmatched, and share one global `Speed` and one post-mixer `Eq`.
- **Gapless (`src/audio.rs` L305–L311, L383–L397, L1539–L1609):**
  - Appends Track B's `Meter` directly behind Track A inside the **same** `rodio::Player`, gated by `GaplessGate` checked on sample #0.
  - Sample-accurate for zero-overlap concatenation, and demonstrates an excellent pattern for deferred queue advancement (`AudioEvent::GaplessAdvanced` updating UI queue state *after* audio transitions). Cannot overlap two tracks because `Player` is strictly sequential.

---

## 6. Dual-Deck Playback Feasibility Assessment

### Capability Matrix

| AutoMix Requirement | Existing Upstream Engine Support | Gap & Architectural Solution |
|---|---|---|
| Two simultaneous decoded streams | **Partial** (`output.mixer` already sums `player` + `fading` `Player`s) | Existing `Player`s run decoders on the audio callback thread and cannot synchronize start sample offsets. **Solution:** Off-callback decode workers feeding bounded SPSC PCM ring buffers into a dedicated `DualDeckMixer` source. |
| Independent deck playback positions | **Partial** (`Tempo` tracks per-source `Arc<AtomicU64>` in ms) | Need sample-accurate (`u64` frame) position tracking per deck plus master-clock-anchored transition scheduling. |
| Independent gain envelopes | **Partial** (`Meter` supports only linear `Ramp::In`/`Out`) | Replace with per-deck piecewise/automation envelope evaluator (equal-power, S-curve, hold, duck) indexed by transition sample counter. |
| Independent per-deck EQ | **No** (`eq::Eq` sits post-mixer in `Bridge`) | Add lightweight per-deck transition EQ (3-band Linkwitz-Riley / biquad bass-swap + sweep HPF/LPF) inside `DualDeckMixer` *before* summing; keep user's 10-band `eq::Eq`, `Stereo`, and `Limiter` untouched in `Bridge` post-mixer. |
| Independent pitch-preserving tempo | **No** (`AudioStatus.speed` is one shared `Arc<Speed>`) | Give each deck its own tempo-ratio controller (multiplying user global speed × per-deck AutoMix tempo ramp) and evaluate higher-fidelity time-stretching (Signalsmith Stretch / SoundTouch vs upstream WSOLA) for music mixing. |
| Sample-accurate synchronization | **No** (100 ms poll + async UI/backend roundtrip + mixer queue jitter) | **Feasible** inside a single `DualDeckMixer: rodio::Source` pulling Deck A and Deck B on the same sample clock: Deck B begins reading at exact frame `T_start` of Deck A with 0-sample jitter. |
| Shared output clock & AirPlay coexistence | **Yes** (`Output.mixer` -> `Bridge` -> local `MixerDeviceSink` or remote `destination::Stream`) | Plugging `DualDeckMixer` into `output.mixer` (or wrapping it in `Bridge`) automatically preserves hot device switching, WASAPI/CoreAudio/ALSA, AirPlay 1/2, user EQ, Stereo, Limiter, and latency reporting! |
| Precomputed transition plans & overlapping playback | **No** (no analysis or plan data structures) | Stage Track B's decoded PCM + `TransitionPlan` into `DualDeckMixer` before `T_start`; engine executes autonomously on the audio thread without waiting on UI frames. |
| Real-time safe audio mixing | **No** (blocking `Condvar` + `Mutex` + allocations on callback) | Decouple decoding from the cpal callback via bounded lock-free SPSC ring buffers (`ringbuf` / `rtrb` in Phase 1). If a deck underruns, output silence/graceful abort rather than blocking the callback. |
| Correct queue state during overlap | **Partial** (crossfade advances early on `Ending`; gapless advances accurately on `GaplessAdvanced`) | Generalize the `GaplessAdvanced` pattern: emit `TransitionStarted` (overlap begins; UI may show subtle mixing state) and `TransitionCommitted` (crossover midpoint / Track B ownership; UI advances `queue.index`, lyrics, scrobble, media controls, and cancels/cleans up Deck A once faded out). |

### Verdict: **HIGHLY FEASIBLE with an Isolated Dual-Deck Mixer Layer**
- **Recommendation:** Do **NOT** replace `rodio`, `cpal`, `Symphonia`, `rusty-opus`, `Bridge` (user EQ/Stereo/Limiter), or `destination.rs`/`airplay.rs`.
- **Smallest Maintainable Change:** Insert a self-contained `DualDeckMixer` (`impl rodio::Source`) feeding `output.mixer` (used when AutoMix is active, or unifying playback cleanly behind an adapter while keeping legacy behavior 100% intact behind feature/toggle boundaries). Offload decoding for both decks to dedicated bounded decode threads writing into lock-free ring buffers so the real-time audio callback performs **only** deterministic, allocation-free, lock-free DSP and mixing.
