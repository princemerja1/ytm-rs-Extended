# YTM-RS Extended — Real-World Listening Validation & Audit Guide
## Phase 6.2: End-to-End Listening Re-Evaluation of Intelligent AutoMix

> **Phase 6.2 Note:** For the prioritized re-test checklist covering the 5 criteria that failed on checkpoint `4364001` (transition timing, vocal entry, vocal exit, beat alignment, harmonic compatibility), also see `docs/automix/PHASE_6_2_MANUAL_RETEST.md` and the offline A/B/C WAV preview CLI (`--automix-preview`, documented in `docs/automix/REAL_MUSIC_VALIDATION_HARNESS.md`).

---

## 1. Purpose & Guiding Principles

Phase 7 (pitch-preserving tempo synchronization) is suspended until you, the project owner and music evaluator, have personally listened to and evaluated the complete Phase 1–6 AutoMix engine using real songs from your personal library or streaming catalog.

The primary objective is to evaluate:
1. **Audible Musical Quality:** Does the transition sound like an intelligent, music-aware DJ blend, or a jarring clash?
2. **Playback Reliability:** Does playback remain rock-solid without dropouts, underruns, seeking glitches, or crashes?
3. **Genuine Intelligence Verification:** Verify that the engine is actually computing musical downbeat, vocal, and harmonic plans rather than silently executing a fixed crossfade.

> [!IMPORTANT]
> **No Copyrighted Audio in Git:** Never commit, upload, or push audio files to the Git repository. All listening tests are performed live using your local YouTube Music streaming account or local library tracks.

---

## 2. Quick Start: The Developer Launcher

We have prepared a dedicated, interactive PowerShell launcher:

```powershell
.\scripts\automix-listening-test.ps1
```

### Launcher Menu:
```text
===================================================================
  YTM-RS Extended - Phase 6.1 Real-World Listening Validation Menu
===================================================================
 1. Original Playback (Mode A)        - Upstream gapless, AutoMix disabled
 2. Fixed Crossfade (Mode B)          - Conventional 5-second fixed crossfade
 3. Intelligent AutoMix (Mode C)      - Phase 6 native analysis & musical scoring
 4. Open Listening-Test Logs Folder   - View transition logs & diagnostic reports
 5. Exit
===================================================================
```

### What the Launcher Does:
1. **Verifies Release Binary:** Checks that `target\release\ytm-rs.exe` exists (with optional `-BuildRelease` switch).
2. **Session Preservation:** Automatically preserves your existing test sign-in (`app.ron`) by staging it into an isolated test data directory (`target\test-data-dir`). You do not need to sign in repeatedly.
3. **Data Isolation:** Isolates test logs and database state from your daily production settings.
4. **Environment Cleanup:** Automatically sets and cleans up mode-specific environment variables upon exit.
5. **Timestamped Logging:** Generates comprehensive diagnostics in `logs\listening-tests\automix_<Mode>_<Timestamp>.log`.

---

## 3. The Three Evaluation Modes

To scientifically evaluate AutoMix, you should listen to the same song pairs across all three modes:

### Mode A: Original Upstream Playback
- **Setting:** `YTM_AUTOMIX_DEV=0`
- **Behavior:** Standard single-deck gapless playback identical to upstream `grapedjuice/ytm-rs`. Zero AutoMix workers, zero ring buffers, zero extra CPU.
- **Reference Baseline:** Listen to how the original track ends and the next track starts.

### Mode B: Fixed 5-Second Crossfade
- **Setting:** `YTM_AUTOMIX_DEV=1`, `YTM_AUTOMIX_MODE=fixed`, `YTM_AUTOMIX_OVERLAP_MS=5000`
- **Behavior:** Conventional fixed-duration linear/equal-power crossfade.
- **Purpose:** Demonstrates what happens when two songs crossfade blindly without musical intelligence (often reveals severe beat trainwrecks, vocal collisions, or key dissonance).

### Mode C: Phase 6 Intelligent AutoMix
- **Setting:** `YTM_AUTOMIX_DEV=1`, `YTM_AUTOMIX_MODE=intelligent`
- **Behavior:** Live feature extraction, beat tracking, vocal activity detection, harmonic consonance scoring, and adaptive transition selection.
- **Purpose:** Validates whether the intelligent planner successfully finds musical downbeats, avoids vocal clashes, picks optimal blend durations, or falls back gracefully.

---

## 4. Live Resource Monitoring

While listening, you can run the companion resource monitor in a separate PowerShell terminal:

```powershell
.\scripts\monitor-automix-resources.ps1
```

Optionally export continuous metrics to a CSV file:
```powershell
.\scripts\monitor-automix-resources.ps1 -CsvOutput "logs\listening-tests\resource_profile.csv"
```

The monitor reports every 2 seconds:
- **Total CPU %** and **Single-Core-Equivalent CPU %**
- **RAM Working Set (MB)** and **Private Memory Commit (MB)**
- **Thread Count**
- **Dual-Deck Engine State** (`Idle`, `SingleDeck`, `Armed`, `Transitioning`, `Committed`)
- **Audio Underrun Counter** (verifies strict zero-underrun real-time audio safety)

---

## 5. Critical Listening Checklist

When listening to a transition in Mode C, focus your attention on these 7 musical dimensions:

1. **Downbeat & Bar Alignment:**
   - Did the incoming kick/snare lock onto the measure start of the outgoing track?
   - Or did the beats land awkwardly off-time ("flamming" or phase trainwreck)?
2. **Vocal Separation & Clash Prevention:**
   - Did the transition wait until the outgoing singer finished their phrase?
   - Did two sets of lead lyrics clash simultaneously? (Short ad-lib or backing vocal overlap $\le 2\text{ s}$ is acceptable; sustained clashing lyrics is a defect).
3. **Harmonic & Key Compatibility:**
   - Do the basslines and chord pads blend musically, or is there painful dissonance?
4. **Low-End Energy & Bass Clutter:**
   - Does the low end feel congested, muddy, or booming when both kicks are playing?
5. **Transition Duration Naturalness:**
   - Did the duration feel musically natural (e.g., 4 bars or 2 bars), or unnaturally rushed or dragging?
6. **Dynamic Volume Continuity:**
   - Did you notice any abrupt volume drop or surge during the blend?
7. **Acoustic Cleanliness:**
   - Were there any audible clicks, pops, buffer stutter, or sudden silences?

---

## 6. How to Submit Defect Reports

If a transition sounds unmusical, jarring, or encounters a glitch:
1. Note the track names and approximate timestamp.
2. Open the launcher (Option 4) to find the latest log in `logs\listening-tests\`.
3. Open `docs/automix/LISTENING_FEEDBACK_TEMPLATE.md`, fill out the quick 1-minute form, and provide it along with the relevant log snippet.
