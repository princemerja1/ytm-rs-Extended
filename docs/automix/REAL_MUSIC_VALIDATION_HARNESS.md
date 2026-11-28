# YTM-RS Extended — Real-Music Offline Validation & Preview Harness (`REAL_MUSIC_VALIDATION_HARNESS.md`)
## Phase 6.2 Offline Deterministic Audio Preview CLI & External MIR Dataset Governance

---

## 1. Purpose

To bridge the gap between synthetic unit tests and live YouTube Music streaming, Phase 6.2 introduces an **offline real-music validation and preview harness** (`src/automix/preview.rs`, wired via `--automix-preview` in `src/main.rs`). It runs the **exact production pipeline** (`AnalysisWorker::analyze_sync` -> `TransitionPlanner` -> `DualDeckMixer`) on any two local user-supplied audio files (WAV, MP3, AAC, M4A via `symphonia` / `rodio`) and exports objective reports alongside listenable A/B/C transition WAV renders—without requiring YouTube login, network streaming, or committing copyrighted audio to Git.

---

## 2. Exact Usage

```powershell
.\target\release\ytm-rs.exe --automix-preview "C:\path\to\track_a.m4a" "C:\path\to\track_b.m4a" "C:\temp\automix_preview_out"
```

### Exported Outputs (Written Outside Repository)
1. **`analysis_report.json`** — Machine-readable summary of both tracks' analyzed windows (`source_offset_secs`, `analyzed_start_secs`, `analyzed_end_secs`), primary BPM, beat/downbeat counts, vocal density, `first_main_entry`, `final_exit`, global/outro/intro keys, selected Mode C `TransitionPlan` (`style`, `duration_secs`, `outgoing_start_secs`, `scores`, `alignment`), top feasible candidate comparison, and mixer post-gain telemetry (`both_decks_pcm_frames`, `both_decks_audible_frames`, `last_deck_a_rms`, `last_deck_b_rms`).
2. **`analysis_report.md`** — Human-readable Markdown summary for quick inspection and comparison.
3. **`preview_mode_a_original.wav`** — Mode A baseline render (gapless handoff, AutoMix disabled).
4. **`preview_mode_b_fixed_5s.wav`** — Mode B fixed 5.0 s equal-power crossfade render.
5. **`preview_mode_c_intelligent_6_2.wav`** — Mode C Phase 6.2 intelligent AutoMix render using the exact selected `TransitionPlan` executed through `DualDeckMixer`.

> [!IMPORTANT]
> Never output preview WAVs or source music files inside the Git repository directory, and never commit copyrighted audio to Git. Always point the output directory to a temporary folder outside the repo (e.g., `C:\temp\automix_preview_out`).

---

## 3. Automated Verification of the Harness

- **`test_6_2_13_offline_preview_harness_wav_roundtrip` (`PASS`):** Synthesizes two realistic 44.1 kHz stereo WAV files in `std::env::temp_dir()`, invokes `preview::run_offline_preview`, and asserts that `analysis_report.json`, `analysis_report.md`, and all three WAV renders (`preview_mode_a_original.wav`, `preview_mode_b_fixed_5s.wav`, `preview_mode_c_intelligent_6_2.wav`) are generated with valid RIFF/WAVE headers, non-zero audio energy, finite samples, and complete JSON telemetry, then cleans up temporary files.

---

## 4. External Annotated MIR Dataset Governance & Execution Status

Standard public MIR benchmark corpora were reviewed for GPL-3.0-only distribution compatibility and local execution status:

| Dataset | MIR Domain | License / Redistribution Status | Execution Status in Phase 6.2 |
|---|---|---|---|
| **Ballroom / Hainsworth / SMC** | Beat & downbeat tracking | Research/academic distribution only; copyrighted audio excerpts cannot be redistributed in a public GPL-3.0 repository | **NOT EXECUTED / BLOCKED** (not bundled locally; external download required by user) |
| **GTZAN (Fault-Filtered)** | Tempo / genre | Copyrighted commercial clips (academic fair-use only; not redistributable) | **NOT EXECUTED / BLOCKED** |
| **Isophonics / McGill Billboard** | Key & chord recognition | Annotations public (CC0 / academic), underlying commercial audio not included | **NOT EXECUTED / BLOCKED** |
| **MUSDB18-HQ / Jamendo Singing** | Vocal activity detection | MUSDB18-HQ: non-commercial academic license; Jamendo: Creative Commons (varied BY/NC/SA per track) | **NOT EXECUTED / BLOCKED** (not present on local workstation) |
| **Harmonix Set** | Structural segmentation & downbeats | Annotations CC-BY-4.0; underlying commercial audio not included | **NOT EXECUTED / BLOCKED** |
| **User Local Music Library** | End-to-end Mode A/B/C listening & offline preview | Personal user-owned files or authenticated YouTube Music stream (never committed to Git) | **MANUAL VERIFICATION REQUIRED** (ready via `--automix-preview` and `scripts/automix-listening-test.ps1`) |

**Honesty Boundary:** Because no external annotated real-music MIR corpus is bundled in this workspace, Phase 6.2 makes **zero fabricated claims** of MIREX F1/accuracy scores on real-music benchmarks. Real-music accuracy must be validated by the user via the offline `--automix-preview` CLI and the live Phase 6.2 listening re-test (`docs/automix/PHASE_6_2_MANUAL_RETEST.md`).
