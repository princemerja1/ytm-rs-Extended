# Upstream Architecture Audit (`UPSTREAM_ARCHITECTURE_AUDIT.md`)

> **Classification:** **Verified Facts** audited directly from `grapedjuice/ytm-rs` v0.4.0 @ commit `14d62b7f7b85de2ada94d39695bd819c1de299b2` (2026-11-26).  
> Every file path, symbol name, and line range below was verified against the checked-out repository.

---

## 1. Repository & Crate Structure

- **Crate layout:** Single binary crate (`ytm-rs` v0.4.0, Rust `edition = "2024"`, `license = "GPL-3.0-only"`; `Cargo.toml` L1–L7). A separate Cloudflare Worker relay lives in `server/` (not part of the Cargo workspace; not needed to build or run the desktop client; `README.md` L231–L234).
- **Vendored `[patch.crates-io]` overrides (`Cargo.toml` L150–L153):**
  - `vendor/epaint` — RTL text layout fix (`#141`).
  - `vendor/souvlaki` — immediate Linux MPRIS updates + Shuffle/LoopStatus support (`#144`).
  - `vendor/winit` — Windows move/resize repaint throttling (~30 fps) to prevent video stutter, X11 DPI/cursor/KWin window-position fixes (`#208`, `#326`).
- **Build script (`build.rs` L1–L66):**
  - Embeds all 30 theme preset JSON files (`assets/themes/presets/*.json`) and cover thumbnails (`assets/themes/covers/*.jpg`) into generated Rust tables in `OUT_DIR`.
  - On Windows (`CARGO_CFG_TARGET_OS == "windows"`): embeds `assets/icon/icon.ico` and an application manifest opting into Windows **SegmentHeap** (`<heapType>SegmentHeap</heapType>`, `build.rs` L20–L30) so freed bursts (images/JSON) return to the OS quickly.
  - On macOS: weakly links `CoreAudio` (`-Wl,-weak_framework,CoreAudio`, L8–L10).
- **Release profile (`Cargo.toml` L114–L126):**
  - `[profile.release]`: `opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `strip = true`, `panic = "unwind"` (explicitly chosen so panics inside request handlers/parsers fail a request rather than killing the app).
  - `[profile.dev.package."*"]`: `opt-level = 2` (keeps decoders and egui fast in debug builds).

---

## 2. Top-Level Modules (`src/main.rs` L4–L61)

The crate declares 56 top-level modules grouped functionally:

| Domain | Modules |
|---|---|
| **Audio & Playback** | `audio` (`audio/{eq,limiter,spectrum,stereo,tempo}.rs`), `stream`, `opus`, `hls` (`hls/transport.rs`), `destination`, `airplay` (`airplay/{ap2,pair}.rs`), `sponsorblock` |
| **Backend & YouTube API** | `backend`, `ytmapi`, `ytm`, `innertube`, `webmusic`, `jsc`, `ytdlp`, `node`, `proxy`, `model`, `downloads`, `cache` |
| **UI & Rendering** | `ui` (`mod`, `actions`, `playback`, `queue`, `shuffle`, `responses`, `shell`, `pages`, `nowplaying`, `mini`, `karaoke`, `widgets`, `lists`, `dialogs`, `titlebar`, `palette`, `find`, `row_drag`, `seek_wheel`, `bar_swipe`, `wheel`, `pace`, `arrive`, `resume`, `undo`, `notes`, `ratings`, `comments`, `collections`, `account`, `integrations`, `jam`, `lyric_prefs`, `hotkeys`, `presence`, `recognize`, `transfer`, `colorpick`, `vector`, `dev`), `theme`, `preset`, `shader`, `art`, `renderer`, `backdrop`, `bidi`, `i18n`, `locale`, `images`, `video`, `canvas` |
| **Desktop & OS Integrations** | `main`, `media` (`media/thumbbar.rs`), `tray`, `hotkeys`, `notify`, `awake`, `deeplink`, `fullscreen`, `appicon`, `update`, `remote` |
| **Auth, Lyrics & Third-Party** | `vault`, `login`, `turnstile`, `lyrics`, `translate`, `discord`, `lastfm`, `listenbrainz`, `scrobble_store`, `scrobble_tests`, `jam`, `link`, `transfer` (`mod`, `spotify`), `recognize` (`mod`, `capture`, `meter`, `shazam`, `signature`) |

---

## 3. Application Entry Point & Startup Sequence (`src/main.rs` L71–L350)

1. **Windows subsystem:** `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]` (`src/main.rs` L1).
2. **Linux allocator tuning (L79–L88):** Sets `M_ARENA_MAX=2` and `M_MMAP_THRESHOLD=128 KiB` via `libc::mallopt` on `linux-gnu` before thread spawn.
3. **Updater & helper child modes (L90–L116):** Handles `update::apply_main()`, `update::wait_for_predecessor()`, and webview child-process flags (`login::FLAG`, `login::SPOTIFY_FLAG`, `turnstile::FLAG`).
4. **Single-instance & deep-link IPC (L120–L127):** Runs before logging init so a second launch does not truncate `ytm-rs.log`. Uses a Windows named pipe (`\\.\pipe\ytm-rs-jam-{user}{profile}`, `src/deeplink.rs` L101–L108) or Linux Unix socket to forward `"show"` or `ytm-rs://jam/` codes to an already-running instance.
5. **Logging & crash reporting (`init_logging`, L368–L430):**
   - `env_logger` defaulting to `warn,ytm_rs=info` (override via `YTM_LOG`).
   - Release builds rotate `ytm-rs.log` -> `ytm-rs.prev.log` inside `data_dir()`.
   - Wraps `std::panic::set_hook` to log panics with thread name; on Windows installs `SetUnhandledExceptionFilter` (`log_native_crashes`, L402–L430) to record native DLL/offset faults.
6. **Pre-window subsystems (L129–L183):** `settle_window_system()` (Linux XWayland fallback), `trim_heap_periodically()` (Linux), `update::clean_portable()`, `stream::init_dev_hooks()`, `proxy::init(&data_dir())`, and `renderer::init(&data_dir())` (`Renderer::OpenGl` default, opt-in `Renderer::Wgpu` Vulkan/Metal with `MemoryHints::MemoryUsage` and `SurfaceConfig::LOW_LATENCY`, `src/renderer.rs` L11–L94).
7. **`eframe::run_native` setup closure (L187–L349):**
   - Initializes `i18n`, `theme`, global `CTX: OnceLock<egui::Context>`, and `wake` callback (`ctx.request_repaint()`).
   - Loads initial `volume`, `log_volume`, `output_device`, and `local_network` from `eframe::Storage` (`app.ron`).
   - Spawns `audio::spawn(...)` (`(audio_tx, audio_rx)`), creates `Backend::new(...)` (`(resp_tx, resp_rx)`), registers `egui_extras` + `images::HttpImages`, creates `media::Media::new(...)` (`(media_tx, media_rx)` + `media::Direct`), creates `shader::Background`, and instantiates `ui::App::new(...)`.
   - Automatic renderer recovery (L318–L348): falls back between OpenGL and Wgpu (`--renderer-retry`) if startup fails before the closure runs.

---

## 4. State Ownership & Inter-Thread Communication

### Canonical State Ownership
- **UI Thread (`ui::App`, `src/ui/mod.rs` L404–L879):** Owns the authoritative playback queue (`Queue`), monotonic track `generation: u64` / `gen_counter: u64`, `staged: Option<StagedNext>`, `buffering`, `handoff`, `playing_as`, all persisted settings, and channel receivers `ch: Channels` (`resp_rx`, `audio_rx`, `media_rx`, L394–L398).
- **Backend (`backend::Backend`, `src/backend.rs` L923–L958):** Cloneable handle owning `Arc<tokio::runtime::Runtime>`, `Arc<ytmapi::Api>`, `AudioHandle`, `Arc<jsc::Solver>`, and three single-track stream slots (`current`, `prefetched`, `staged`: `Arc<Mutex<Option<...>>>`).
- **Audio Engine Thread (`src/audio.rs` L1340–L2105):** Owns `Output`, active `rodio::Player`, `fading: Vec<Fading>`, `queued: Option<Queued>`, and publishes lock-free playback telemetry via `Arc<AudioStatus>` (`src/audio.rs` L104–L172).

### Primary Channels & Message Contracts
All core channels are unbounded `crossbeam_channel` pairs (`src/main.rs` L247, L251, L268; `src/audio.rs` L1341):
- **UI -> Backend (`backend::Req`, `src/backend.rs` L31–L148):** `Play`, `Prefetch`, `StageNext`, `GaplessStarted`, `PlayCollection`, `Radio`, `ServerQueue`, `Segments`, `Lyrics`, `VideoStream`, `MusicVideo`, `Art`, etc.
- **Backend -> UI (`backend::Resp`, `src/backend.rs` L406–L506):** `PlayError`, `PlayingAs`, `StagedSong`, `PlayQueue`, `Radio`, `Segments`, `Lyrics`, `VideoStream`, etc.
- **UI/Backend -> Audio (`audio::AudioCmd`, `src/audio.rs` L26–L69):** `Start`, `QueueNext`, `ClearNext`, `GaplessStarted` (internal), `Replace`, `Pause`, `Resume`, `Stop`, `Handoff`, `Seek`, `SeekLive`, `Warm`, `Volume`, `DeviceLost`, `SetDestination`, `SleepAt`, `Refresh`, `Connected`.
- **Audio -> UI (`audio::AudioEvent`, `src/audio.rs` L83–L95):** `Finished`, `Ending`, `PrepareNext`, `GaplessAdvanced`, `Interrupted`, `Error`.
- **Direct Lock-Free Setters (`AudioHandle`, `src/audio.rs` L495–L595):** `set_eq`, `set_stereo`, `set_speed`, `set_keep_pitch`, `set_skip_silence`, `set_spectrum` write directly to atomics in `AudioStatus`; `set_volume`, `set_normalize`, `set_log_volume`, `set_crossfade`, `set_gapless`, `set_pause_fade` combine atomic stores with `AudioCmd::{Volume, Refresh, ClearNext}`.

---

## 5. UI Event Loop & Repaint Strategy

`impl eframe::App for App` (`src/ui/mod.rs` L1672–L2375) uses eframe 0.37's split callbacks:
- **`raw_input_hook` (L2183–L2200):** Handles zoom, dev scripts, seek wheel, smooth scrolling, and passive pointer-move throttling (`frame_pace`, L2387–L2405).
- **`logic` (L1683–L1862):** Executes even when minimized/hidden to tray. Enforces driver-safe frame pacing (`pace::frame`, `src/ui/pace.rs` L31–L68), drains all non-blocking channels in `App::pump` (`src/ui/responses.rs` L19–L172), checks `sync_sleep`, `sync_staged`, `skip_segments` (SponsorBlock), `hotkeys::poll`, `media.sync*`, `awake.set`, and processes deferred `Action`s (`src/ui/actions.rs` L73).
- **`ui` (L1864–L2181):** Early-returns when `self.window_hidden` (L1882–L1884), saving GPU/layout CPU when in tray.
- **Adaptive Repaint Scheduling (L1846–L1861):**
  - Idle: no timer repaints (event-driven only via `wake`).
  - Playing & visible: 16 ms (~60 fps) when visualizer bars active, 33 ms (~30 fps) on Now Playing, 66 ms (~15 fps) with animated page background, 250 ms otherwise.
  - Playing & hidden/minimized: 250 ms.

---

## 6. Concurrency Architecture (Runtimes & Threads)

- **Tokio Runtime (`"net"`, `src/backend.rs` L967–L971):** Multi-threaded runtime with **2 worker threads** (`.worker_threads(2)`) plus Tokio's blocking pool (`spawn_blocking` for decoder opening, `downloads` disk I/O, `art::process`, `ytdlp::run`, `node::extract`). Runs per-request tasks (each wrapped in a supervisor task for panic isolation, L1108–L1150), stream download `JoinSet`s (`WORKERS = 4`), cookie rotation (`keep_signed_in`, every 10 min), and batch downloads (`DOWNLOADS_AT_ONCE = 2`).
- **Auxiliary single-threaded Tokio runtimes (`new_current_thread`):** `renderer::available()` (`src/renderer.rs` L91), `remote.rs` (L125), `update.rs`, `video.rs` (L582/L882/L965).
- **Dedicated `std::thread`s:**
  - `"audio"` (`src/audio.rs` L1347): audio engine control loop (`recv_timeout` 10–100 ms while playing, up to 3600 s idle).
  - Real-time audio callback thread: cpal device callback (local) or `"airplay"` thread (`src/airplay.rs` L713).
  - Coalescing seek builder (`src/audio.rs` L1802) and background long-AAC seek indexer (`src/audio.rs` L1418).
  - `"speaker-connect"` (`src/audio.rs` L1049), `"airplay-mdns"` (`src/airplay.rs` L89), `"airplay-timing"` (L539), `"airplay-events"` (`src/airplay/ap2.rs` L381), `"airplay-clock"` (L495).
  - `"jsc"` (`src/jsc.rs` L139): lazy QuickJS challenge solver thread (exits after 20 s idle).
  - `"deeplink"` (`src/deeplink.rs` L240/L355), `"heap-trim"` (Linux only, `src/main.rs` L478), plus worker threads for `awake`, `discord`, `notify`, `video`, `cache`, `HomeCache::store`, and file pickers.
- **Shared state note:** Upstream uses `Arc<Mutex<T>>`, `Arc<Atomic*>`, `OnceLock`, and `crossbeam_channel`; no `RwLock` is used in the core architecture.

---

## 7. Queue, Shuffle, Repeat & Track Transitions

- **`Queue` (`src/ui/queue.rs` L43–L61):** Holds `tracks: Vec<Track>`, `index: Option<usize>`, `repeat: Repeat` (`Off`/`All`/`One`), `unshuffled: Option<Vec<String>>` (shuffle state), `elsewhere: HashSet<String>`, `fill: Option<QueueFill>` (lazy playlist paging), `hide_explicit`, and `mixed: HashSet<String>` (smart-shuffle injections).
- **Shuffle (`src/ui/shuffle.rs` L15–L204):** Dithered artist/album spreading using `BinaryHeap`s + xorshift64 so adjacent tracks avoid repeating artists when possible.
- **Three Transition Modes Today:**
  1. **Normal End:** Audio emits `AudioEvent::Finished { generation }` -> UI `pump()` calls `next()` / `play_current()` -> `AudioCmd::Stop` + `Req::Play` -> `AudioCmd::Start`.
  2. **Manual Crossfade (`1..=12 s`):** Audio emits `AudioEvent::Ending { generation }` when `pos + crossfade * speed >= d` (`src/audio.rs` L2034–L2049) -> UI **immediately advances `queue.index`** (`src/ui/responses.rs` L55–L64), sends `AudioCmd::Handoff` (moving old `Player` to `fading`), then `Req::Play` -> `AudioCmd::Start` (fading in new `Player`).
  3. **Gapless (`gapless = true && crossfade == 0`):** Audio emits `AudioEvent::PrepareNext` at `GAPLESS_STAGE_BEFORE = 10 s * speed` (`src/audio.rs` L677, L2051–L2065) -> UI allocates next `generation`, sets `staged_gen`, sends `Req::StageNext` -> backend opens decoder + `Tempo` + `warm_head(1s)` -> `AudioCmd::QueueNext` appends gated `Meter` directly to `player` -> sample #0 fires `GaplessStarted` -> `AudioEvent::GaplessAdvanced` -> UI advances `queue.index` *after* audio has already transitioned (`src/ui/playback.rs` L684–L742).

---

## 8. Configuration Persistence & Credential Boundaries

- **Data Directory (`data_dir()`, `src/main.rs` L528–L536):** `YTM_DATA_DIR` env var -> portable `<exe_dir>/data` -> OS `ProjectDirs::from("", "", "ytm-rs").data_dir()`.
- **Main Settings Store:** `data_dir()/app.ron` (`eframe::Storage` RON key-value map; loaded in `App::new`, saved in `App::save`, `src/ui/mod.rs` L904–L1250, L2208–L2355). Persists `volume`, `log_volume`, `repeat`, `autoplay`, `smart_shuffle`, `normalize`, `gapless`, `crossfade`, `crossfade_secs`, `crossfade_skips`, `pause_fade`, `skip_silence`, `eq`, `eq_gains`, `eq_no_clip`, `crossfeed`, `mono`, `balance`, `tempo` (`tempo_on`), `keep_pitch`, `output_device`, `local_network`, `high_quality`, `backup_stream`, `play_songs`, `sponsorblock`, `session` (queue snapshot), and `resume_points`. Note: `speed` and `sleep` intentionally reset on relaunch.
- **Do-Not-Touch Auth/Credential Modules:** `src/vault.rs`, `src/login.rs`, `src/webmusic.rs` (`Session`), `src/ytmapi.rs`, `src/backend.rs` (session/cookie methods), `src/ui/account.rs`, `src/lastfm.rs`, `src/listenbrainz.rs`, `src/scrobble_store.rs`, `src/transfer/*`, `src/proxy.rs`, `src/turnstile.rs`, `src/ytdlp.rs`. AutoMix must never read, log, or modify credentials or auth flows.
