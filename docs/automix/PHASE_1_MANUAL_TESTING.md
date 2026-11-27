# Phase 1 Manual Testing Guide (`PHASE_1_MANUAL_TESTING.md`)

> **Purpose:** Step-by-step instructions for manually validating both the unmodified upstream playback path and the experimental Phase 1 dual-deck playback path on Windows 11 x64 without touching your personal `ytm-rs` settings or account data.

---

## 1. Prerequisites & Build Commands (PowerShell)

```powershell
# Prepend installed Rust stable toolchain for this PowerShell session
$env:PATH = "$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-msvc\bin;$env:PATH"

cd E:\Projects\CodeLab\System_tools\ytm-rs

# Build Release executable (using verified rustc 1.97.0 non-LTO workaround; Cargo.toml unchanged)
$env:CARGO_PROFILE_RELEASE_LTO = "off"
$env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "16"
cargo build --release --locked
```

---

## 2. Launching the Original Upstream Path (Experimental Mode Disabled)

Use an isolated `YTM_DATA_DIR` so your real profile and credentials remain untouched:

```powershell
Remove-Item Env:YTM_AUTOMIX_DEV -ErrorAction SilentlyContinue
Remove-Item Env:YTM_AUTOMIX_DIAG -ErrorAction SilentlyContinue
$env:YTM_DATA_DIR = "$env:TEMP\ytm-rs-p1-upstream"
.\target\release\ytm-rs.exe
```

**Verify:**
1. Open `$env:TEMP\ytm-rs-p1-upstream\ytm-rs.log` — confirm NO `experimental Phase 1 dual-deck enabled` log line appears.
2. Play a track (anonymous Home/Search works without Google sign-in; sign in only if testing Premium 256 kbps Opus or your library).
3. Verify normal playback, pause/resume, seek, volume, EQ, manual crossfade, gapless, speed, and device switching behave identically to upstream `v0.4.0`.

---

## 3. Launching the Experimental Dual-Deck Path (`YTM_AUTOMIX_DEV`)

Supported development environment variables:
- `YTM_AUTOMIX_DEV=1` — enables dual-deck mode with default **4.0 s** overlap.
- `YTM_AUTOMIX_DEV=5` — enables dual-deck mode with custom overlap in seconds (clamped `0.25..=16.0 s`).
- `YTM_AUTOMIX_ENVELOPE=equal-power` (default) | `linear` | `smooth-in` | `smooth-out`.
- `YTM_AUTOMIX_BUFFER_MS=3500` — per-deck bounded SPSC buffer capacity (`500..=8000 ms`).
- `YTM_AUTOMIX_PREFETCH_SECS=40` — bounded compressed-audio prefetch window (`15..=60 s`).
- `YTM_AUTOMIX_DIAG=1` — logs off-callback diagnostics snapshots every 2 seconds to `ytm-rs.log`.

```powershell
$env:YTM_DATA_DIR = "$env:TEMP\ytm-rs-p1-dualdeck"
$env:YTM_AUTOMIX_DEV = "5"
$env:YTM_AUTOMIX_ENVELOPE = "equal-power"
$env:YTM_AUTOMIX_DIAG = "1"
.\target\release\ytm-rs.exe
```

*(Ensure **Settings › Playback › Crossfade** is OFF and playback speed is **1.0×**, as Phase 1 explicitly bypasses dual-deck mode when manual crossfade or non-1.0× speed is active.)*

---

## 4. Verification Scenarios Checklist

| # | Scenario | Exact Steps | Expected Result |
|---|---|---|---|
| 1 | **Startup & Diagnostics** | Launch with `YTM_AUTOMIX_DEV=5` and `YTM_AUTOMIX_DIAG=1`. Inspect `$env:TEMP\ytm-rs-p1-dualdeck\ytm-rs.log`. | Log shows `audio: experimental Phase 1 dual-deck enabled (48000 Hz, 2 ch, overlap 5000 ms, EqualPower)` and periodic `automix: state=... workers=2 shut=false` lines. |
| 2 | **Prepare Two Tracks & Trigger Transition** | Queue at least 2 songs (preferably one Opus + one AAC, or any two songs from Home/Search). Seek Track 1 to ~20 s before its end. | ~17 s before end, Deck B stages in background (`state=Armed`); 5 s before end, Deck B overlaps smoothly with Deck A (`EqualPower`); at midpoint (2.5 s into overlap), queue/title/lyrics/media controls advance cleanly to Track 2 **once**; Deck A finishes and releases cleanly (`state=SingleDeck`). |
| 3 | **Pause & Resume (Before & During Overlap)** | Press Space / Pause mid-song, wait 3 s, press Space. Repeat **mid-overlap** (while both tracks are audible). | Smooth 200 ms fade out/in (or 5 ms if pause fade off); both tracks pause and resume together with no jump or duplicate transition commit. |
| 4 | **Seek (Before & During Overlap)** | Drag the progress bar forward/backward mid-song, then seek backward while Track 2 is armed or overlapping. | Armed/active Deck B cancels cleanly without clicks (`TransitionCancelled`); Track 1 seeks cleanly off-callback and re-stages Track 2 near the end. |
| 5 | **Rapid Track Skipping** | Press Next 10+ times rapidly across a playlist. | Clean audio cutovers, zero crashes/freezes, `workers=2` stays constant in diagnostics log (no thread leak). |
| 6 | **Queue Mutation While Armed** | Seek to ~15 s before end (Deck B armed), then drag-reorder the next track or click "Play next" on a different song. | Old Deck B cancels immediately (`QueueMutated`), and the new next track plays cleanly. |
| 7 | **Audio Output Device Switching** | While playing (or overlapping), unplug headphones or switch device in Settings › Playback › Play on. | Output reopens seamlessly through `Output.mixer` -> `Bridge`; Master EQ, Stereo, and Limiter remain active without recreating decks. |
| 8 | **Playback Baseline During Real Streaming** | While playing a playlist in Release build (first upstream, then `YTM_AUTOMIX_DEV=5`), run the 60 s PowerShell sampler from `docs/automix/PERFORMANCE_BASELINE.md`. | Record actual streaming CPU %, RAM WS/Private, Threads, GPU %, and audible smoothness. |
| 9 | **Disabling Experimental Mode** | Close app, `Remove-Item Env:YTM_AUTOMIX_DEV`, relaunch. | Zero `automix` workers created; 100% original upstream playback behavior restored. |
