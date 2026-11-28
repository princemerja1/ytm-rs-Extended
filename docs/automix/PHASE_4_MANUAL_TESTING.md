# Phase 4 Manual Testing Guide: Vocal Activity & Musical Structure

## 1. Overview & Verification Scope

This manual testing guide provides procedures for human operators and QA engineers to verify the Phase 4 Native Vocal Activity Detection, Lead Vocal Phrase Modeling, and Musical Structure Intelligence subsystems in YTM-RS Extended.

Verification covers:
1. Automated test suite execution across all modules.
2. Vocal activity discrimination and lead singer classification.
3. Spoken intro vs sustained verse entry detection.
4. Final vocal exit and candidate transition window discovery.
5. Structural segmentation and repeated chorus detection.
6. Preserved upstream audio playback when AutoMix is disabled.

---

## 2. Environment Setup & Prerequisites

Open a PowerShell session and initialize the Rust toolchain:

```powershell
$env:PATH = "$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-msvc\bin;$env:PATH"
cd E:\Projects\CodeLab\System_tools\ytm-rs
```

Verify Git status:
```powershell
git status
git branch -vv
```
Ensure you are on branch `feature/intelligent-automix`.

---

## 3. Step-by-Step Testing Procedures

### Step 1: Run Full Unit & Integration Test Suite
Execute all tests across the workspace:
```powershell
cargo test --locked
```
**Expected Outcome:**
- At least 759 passing tests.
- 0 failed tests.
- 47 ignored tests (live network and benchmark tests).

### Step 2: Execute Vocal Activity Unit Tests
Run the isolated vocal intelligence test suite:
```powershell
cargo test --locked automix::analysis::vocals
```
**Expected Outcome:**
- `test_synthetic_singing_voice_detection`: PASSED (coverage > 65%, lead candidate confirmed).
- `test_instrument_sine_and_saw_discrimination`: PASSED (pure sine rejected from vocal classification).
- `test_stereo_anti_phase_cancellation_protection`: PASSED (anti-phase stereo blended without cancellation).
- `test_silence_and_noise_rejection`: PASSED (silence and noise produce 0 vocal frames).
- `test_first_vocal_entry_and_exit_detection`: PASSED (spoken intro at 4.0s detected, exit at 16.0s detected).

### Step 3: Execute Musical Structure Unit Tests
Run the isolated musical structure test suite:
```powershell
cargo test --locked automix::analysis::structure
```
**Expected Outcome:**
- `test_empty_and_short_audio_graceful_handling`: PASSED.
- `test_beat_synchronous_snapping`: PASSED (snaps to downbeat at 8.0s with rhythmic support = 1.0).
- `test_intro_and_outro_segmentation`: PASSED (identifies intro and outro segments).
- `test_repeated_section_detection`: PASSED (identifies Chorus 2 as repeating Chorus 1).

### Step 4: Run Clippy Quality Gate
Verify zero Clippy warnings across the codebase:
```powershell
cargo clippy --locked --all-targets -- -D warnings
```
**Expected Outcome:**
- Compiles and checks cleanly with exit code 0. Zero warnings.

### Step 5: Execute 500-Job Stress Test & Process Affinity Test
Run the concurrency and affinity tests:
```powershell
cargo test --locked test_simulated_500_job_submission_cancellation_stress -- --nocapture
cargo test --locked test_process_affinity_restriction_simulation -- --nocapture
```
**Expected Outcome:**
- 500-job stress test completes within 15 seconds without deadlock or memory spikes.
- 2-core restriction (`0x3`) and 4-core restriction (`0xF`) complete Level 2 analysis without hanging.

### Step 6: Verify Upstream Compatibility (Profile H)
Ensure that when `AutoMix` is disabled (default), standard playback and audio rendering behave identically to upstream:
1. Verify that `DevConfig::is_enabled()` defaults to `false`.
2. Verify that no analysis threads or memory allocations occur during normal playback when AutoMix is disabled.
