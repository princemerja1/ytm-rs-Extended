# YTM-RS Extended — Phase 6.3 Manual Listening & Validation Guide (`PHASE_6_3_MANUAL_LISTENING_GUIDE.md`)

> **Target Build:** `target\release\ytm-rs.exe` (Branch `feature/intelligent-automix`, Phase 6.3)  
> **Status:** Automated technical gates 100% PASS — **Subjective Real-World Listening Acceptance Pending** (**Phase 7 remains strictly suspended until approved**).

---

## 1. Quick Launch (Live Listening Test)

Run the listening-test launcher from PowerShell in `E:\Projects\CodeLab\System_tools\ytm-rs`:

```powershell
.\scripts\automix-listening-test.ps1
```

Select **Option 3 — Mode C (Intelligent AutoMix)** for Phase 6.3 evaluation (compare against **Option 1 — Mode A Original** and **Option 2 — Mode B Fixed 5s Crossfade**). All logs are written to `logs/listening-tests/automix_ModeC_IntelligentAutoMix_<timestamp>.log`.

### Offline Deterministic A/B/C Preview (Local Audio Files)
To inspect exact repetition families, intro importance, nonzero incoming entry, early outgoing exit, and pre/post-gain overlap telemetry on any two local tracks (`.wav`, `.mp3`, `.m4a`, `.flac`, `.ogg`):

```powershell
.\target\release\ytm-rs.exe --automix-preview "C:\path\to\track_a.m4a" "C:\path\to\track_b.m4a" ".\preview_out"
```

Open `preview_out\analysis_report.md` and listen to:
1. `preview_mode_a_original.wav` (Original gapless)
2. `preview_mode_b_fixed_5s.wav` (Blind 5 s crossfade)
3. `preview_mode_c_intelligent_6_2.wav` (Phase 6.3 intelligent joint exit/entry mix)

---

## 2. Simple Non-DSP Subjective Listening Checklist (10 Criteria)

Please listen to 6–10 consecutive tracks (including pop songs with repeated final choruses, songs with iconic intros, songs with dead silence at the start/end, and standard Verse-Chorus-Verse-Chorus songs) and rate each item **PASS / FAIL / NOTES**:

| # | Listening Criterion | What Good Sounds Like (Phase 6.3 Expected) | Pass / Fail | Notes |
|---|---|---|---|---|
| 1 | **No Dead-Air Gaps on Quiet Outros / Silent Intros** | Next song enters while previous song is still audible; silent lead-in on Track B is trimmed cleanly | [ ] | |
| 2 | **Early Exit on Repetitive Fade-Out / 3rd+ Chorus** | Long repetitive 3rd/4th/fade-out choruses blend out smoothly instead of dragging on | [ ] | |
| 3 | **No Premature Cutting of Standard Songs** | Standard `Verse 1 -> Chorus 1 -> Verse 2 -> Chorus 2` songs play all verses and bridges completely — never cut in half | [ ] | |
| 4 | **Distinctive Intros Preserved** | Iconic guitar riffs, piano motifs, vocal openings, or builds start from `0:00` (after any dead silence) without being skipped | [ ] | |
| 5 | **Clean Beat & Rhythm Handoff** | Transitions land naturally on beats/phrases without jarring double-kicks (note: tempo stretching is Phase 7, not active yet) | [ ] | |
| 6 | **Vocal Respect** | Two completely different lead vocal lines do not clash awkwardly; compatible hooks/outro repetitions feel natural | [ ] | |
| 7 | **Harmonic Pleasantness** | Blended overlaps avoid harsh key/bass clashes; clashing pairs use shorter clean handoffs | [ ] | |
| 8 | **Smooth Seeking (No Clicks or Dropouts)** | Seeking mid-song produces zero audible stutter/underruns (`ur=0` in log) | [ ] | |
| 9 | **Accurate Progress Bar, Lyrics & OS Media Controls** | When Track B enters (even at a trimmed nonzero offset like `0:02`), the progress bar, synced lyrics, and Windows media overlay immediately show Track B's exact position (not `0:00` or Track A's `3:15`) | [ ] | |
| 10 | **Back-to-Back Reliability (Track 1 -> 2 -> 3 -> 4+)** | Multiple consecutive transitions stay responsive with `[PREFETCH_READY]` and `[ANALYSIS_LEVEL2_READY]` finishing BEFORE transitions start | [ ] | |

---

## 3. Quick Log Verification (Optional)
Check the latest `logs/listening-tests/automix_ModeC_*.log` for these Phase 6.3 markers:
- `[NEXT_TRACK_DISCOVERED]` / `[PREFETCH_READY]` occurring well ahead of track end
- `[ANALYSIS_LEVEL2_READY] role=ProactiveIncoming` completing **before** `[SECONDARY_DECK_STAGED]`
- `[TRANSITION_ARMED Mode C]` showing explicit `SELECTED_OUTGOING_EXIT`, `SELECTED_INCOMING_ENTRY`, `PREDICTED_AUDIBLE_OVERLAP`, `FEATURE_CONFIDENCE` (and `"unknown"` instead of `0.0` when a feature is absent)
- `[TRANSITION_COMPLETED]` showing isolated per-transition `ACTUAL_OUTGOING_EXIT`, `ACTUAL_INCOMING_ENTRY`, `SIMULTANEOUS_PCM_DURATION`, `PRE_GAIN_NON_SILENT_DURATION`, `POST_GAIN_NON_SILENT_DURATION`
- `A(... ur=0) B(... ur=0)` remaining `0` across seeks and transitions
