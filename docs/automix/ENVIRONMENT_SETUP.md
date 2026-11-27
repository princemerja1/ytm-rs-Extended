# Environment Setup & Build Verification (`ENVIRONMENT_SETUP.md`)

> **Classification:** **Verified Facts** measured on the target development workstation on 2026-11-26.  
> **Global System Modifications Performed in Phase 0:** **None.** No global PATH, registry, SDK, CUDA, Python, or AI runtime changes were made.

---

## 1. Detected Hardware Specifications (Verified)

| Component | Verified Value |
|---|---|
| **Machine** | ASUSTeK COMPUTER INC. `ROG Strix G16 G614JIR_G614JIR` |
| **Operating System** | Microsoft Windows 11 Home Single Language, Version `10.0.26300` (Build `26300`), 64-bit |
| **CPU** | Intel(R) Core(TM) i9-14900HX (`Intel64 Family 6 Model 183 Stepping 1`), **24 physical cores / 32 logical processors**, base 2200 MHz |
| **CPU Instruction Sets** (`rustc --print cfg -C target-cpu=native`) | `sse`, `sse2`, `sse3`, `ssse3`, `sse4.1`, `sse4.2`, `avx`, `avx2`, `avxvnni`, `fma`, `f16c`, `bmi1`, `bmi2`, `adx`, `aes`, `vaes`, `gfni`, `sha`, `pclmulqdq`, `vpclmulqdq`, `popcnt`, `lzcnt`, `movbe`, `xsave*` |
| **Installed RAM** | 16 GiB DDR5-5600 (`17,179,869,184` bytes Samsung `M425R2GA3PB0-CWMOL`; OS visible `16,383,980 KiB` ~ 15.62 GiB) |
| **Discrete GPU** | **NVIDIA GeForce RTX 4070 Laptop GPU**, Driver `32.0.16.2114` (`nvidia-smi` `621.14`), **8,188 MiB** VRAM |
| **Integrated GPU** | Intel(R) UHD Graphics, Driver `32.0.101.6790` |
| **Audio Devices** (`Win32_SoundDevice`) | Realtek High Definition Audio, NVIDIA High Definition Audio, NVIDIA Virtual Audio Device, Intel Smart Sound Technology (USB & Bluetooth Audio) |
| **Power / Battery** | Battery `R220358`, AC connected (`BatteryStatus = 2`, 100% charge during audit) |
| **Storage Free Space** | `C:\` 34.41 GiB free; `D:\` 152.42 GiB free; `E:\` (workspace drive) **207.68 GiB free** |

---

## 2. Software & Toolchain Audit (Verified)

| Tool / Component | Status | Verified Version / Path |
|---|---|---|
| **Git** | Installed | `git version 2.54.0.windows.1` |
| **Git LFS** | Installed | `git-lfs/3.7.1` (not required by upstream repo) |
| **PowerShell** | Installed | Windows PowerShell `5.1.26100.9818` |
| **Rustup / Cargo shims (`%USERPROFILE%\.cargo\bin`)** | **Missing proxy shims** | `%USERPROFILE%\.cargo\bin` directory does not exist (even though it is in User `PATH`). `%USERPROFILE%\.rustup\settings.toml` is present (`default_toolchain = "stable-x86_64-pc-windows-msvc"`). |
| **Rust Toolchain (direct path)** | Installed | `%USERPROFILE%\.rustup\toolchains\stable-x86_64-pc-windows-msvc\bin` (`rustc 1.97.0 (2d8144b78 2026-07-07)`, LLVM `22.1.6`, `cargo 1.97.0 (c980f4866 2026-06-30)`, `rustfmt`, `cargo-clippy`). Also present: `1.78.0-x86_64-pc-windows-msvc`. |
| **Visual Studio / MSVC Build Tools** | Installed | Visual Studio Community 2022 `17.14.37411.7` (`D:\Program Files\Microsoft Visual Studio\2022\Community`), MSVC Toolset `14.44.35207`, `cl.exe 19.44.35228`, `link.exe 14.44.35228.0` |
| **Windows SDK** | Installed | `10.0.22621.0` and `10.0.26100.0` (`C:\Program Files (x86)\Windows Kits\10\Lib`) |
| **NASM** | Installed | `C:\mingw64\bin\nasm.exe` (speeds up `openh264` assembly build, per `Cargo.toml` L32) |
| **CMake / Ninja** | Installed | `cmake 4.3.3`, `ninja 1.13.2` |
| **LLVM / Clang** | Not on PATH | Not required by upstream `ytm-rs` build |
| **NVIDIA CUDA Toolkit** | Installed | `nvcc` CUDA `11.8` (`V11.8.89`) — note: older than modern ORT CUDA 12.x EPs; prefer CPU + DirectML for Windows Phase 4/10 |
| **NVIDIA Management (`nvidia-smi`)** | Installed | Working, driver `621.14` |
| **Python** | Installed | `Python 3.11.5` (not used in production build) |
| **FFmpeg** | Installed | `ffmpeg N-125875-g5d4d3bdc61-20260731` (not required by production build; useful for offline test fixture generation) |

---

## 3. Upstream Build Requirements (Verified from `Cargo.toml`, `build.rs`, `.github/workflows/`)

- **Mandatory on Windows:** Rust stable toolchain (edition 2024) + MSVC C++ build tools (`cl.exe`, `link.exe`, Windows SDK). `Cargo.lock` is committed and pinned; CI runs with `--locked`.
- **Mandatory on Linux (for cross-platform parity):** `build-essential pkg-config libssl-dev libasound2-dev libgtk-3-dev libwebkit2gtk-4.1-dev libxdo-dev libayatana-appindicator3-dev libdbus-1-dev` (`.github/workflows/tests.yml` L43).
- **Mandatory on macOS:** Xcode Command Line Tools, `MACOSX_DEPLOYMENT_TARGET=11.0` (`.github/workflows/release.yml`).
- **No external runtime libraries required on Windows** beyond standard OS components (WASAPI, OpenGL/Vulkan, WebView2 for sign-in).

---

## 4. Session Build & Launch Commands (Windows PowerShell)

Because `%USERPROFILE%\.cargo\bin` shims are absent on this machine, prepend the installed stable toolchain `bin` directory for the active PowerShell session (no global change):

```powershell
$env:PATH = "$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-msvc\bin;$env:PATH"
```

### Verified Commands

```powershell
# Metadata & dependency verification
cargo metadata --locked --format-version 1 > $null
cargo check --locked

# Debug build (deps compiled at opt-level=2 per Cargo.toml)
cargo build --locked

# Automated test suite (692 passed, 0 failed, 43 ignored)
cargo test --locked

# Upstream CI linter (0 warnings)
cargo clippy --locked --all-targets -- -D warnings

# Release build (WORKAROUND for rustc 1.97.0 / LLVM 22.1.6 LTO+CGU=1 crash/hang; see Section 5)
$env:CARGO_PROFILE_RELEASE_LTO = "off"
$env:CARGO_PROFILE_RELEASE_CODEGEN_UNITS = "16"
cargo build --release --locked

# Launch release binary safely in an isolated data directory
$env:YTM_DATA_DIR = "$env:TEMP\ytm-rs-dev-data"
.\target\release\ytm-rs.exe
```

*(Optional recommendation for user: run official `rustup-init.exe` to restore `rustup.exe` and proxy shims in `%USERPROFILE%\.cargo\bin` and enable `rustup update` for newer `rustc` point releases.)*

---

## 5. Phase 0 Baseline Build Results (Verified)

| Step | Command | Result | Duration | Notes / Evidence |
|---|---|---|---|---|
| 1 | `cargo metadata --locked` | **PASS** | 53.3 s | Resolved full dependency graph from `Cargo.lock` |
| 2 | `cargo fetch --locked` | **PASS** | 0.5 s | All crates cached |
| 3 | `cargo check --locked` | **PASS** | 98.8 s | 0 warnings, 0 errors |
| 4 | `cargo build --locked` | **PASS** | 192.9 s | `target\debug\ytm-rs.exe` = **74,113,536 bytes (70.68 MiB)**; 1 upstream linker warning (`libopenh264_sys2`: `LNK4255`) |
| 5a | `cargo build --release --locked` (unmodified `lto="fat"`, `codegen-units=1`) | **FAIL (Compiler Bug / Crash & Hang)** | 194.4 s (Run 1); >720 s aborted (Run 2) | **Run 1:** `rustc 1.97.0` (LLVM 22.1.6) crashed with `0xc0000005` (`STATUS_ACCESS_VIOLATION`) when compiling `ytm-rs` crate (free RAM at start: 3.7 GB). **Run 2:** With 5.9 GB free RAM, `rustc` stalled >12 min in `cgu.0` at constant 2,813 MB WS (`cgu.0.rcgu.o` 0 bytes). |
| 5b | `CARGO_PROFILE_RELEASE_LTO=thin cargo build --release --locked` (`codegen-units=1`) | **FAIL (Compiler Crash)** | 222.2 s | Also crashed in `rustc 1.97.0` with `0xc0000005` (`STATUS_ACCESS_VIOLATION`), isolating the fault to `rustc 1.97.0` / LLVM 22.1.6 LTO with `codegen-units=1` on Windows x64. |
| 5c | `CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 cargo build --release --locked` | **PASS** | 155.8 s | `target\release\ytm-rs.exe` = **49,392,640 bytes (47.10 MiB)** (`opt-level=3`, `strip=true`); 0 warnings, 0 errors. `Cargo.toml` and `Cargo.lock` untouched. |
| 6 | `cargo test --locked` | **PASS** | 52.3 s (5.92 s exec) | **692 passed, 0 failed, 43 ignored** (all 43 ignored are upstream live-network/auth/font-PNG/hardware tests) |
| 7 | `cargo clippy --locked --all-targets -- -D warnings` | **PASS** | 19.5 s | 0 warnings, 0 errors |
| 8 | `cargo fmt --all -- --check` | **FAIL (Upstream Baseline)** | 2.4 s | Upstream (`14d62b7`) does not enforce default rustfmt (4,668 diff hunks; no `rustfmt.toml`; omitted from CI) |
