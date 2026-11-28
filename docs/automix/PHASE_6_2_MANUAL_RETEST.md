# YTM-RS Extended — Phase 6.2 Real-World Listening Re-Test Guide (`PHASE_6_2_MANUAL_RETEST.md`)
## Focused User Re-Evaluation of the 5 Previously Failed Criteria + Full 12-Point Scorecard

> **Status:** **MANUAL VERIFICATION REQUIRED** — Phase 7 (Adaptive Pitch-Preserving Tempo Synchronization) remains **strictly suspended** until you complete this listening re-test and approve progression.

---

## 1. Quick Launch

### Option A: Live YouTube Music Listening (Recommended)
Run the interactive PowerShell launcher from the repository root:

```powershell
.\scripts\automix-listening-test.ps1
```

Select in sequence on the **same song pairs**:
1. **Option 1 — Mode A (`Original Playback`)**: AutoMix disabled (`YTM_AUTOMIX_DEV=0`), upstream gapless baseline.
2. **Option 2 — Mode B (`Fixed Crossfade`)**: Blind 5.0 s equal-power crossfade (`YTM_AUTOMIX_MODE=fixed`, `YTM_AUTOMIX_OVERLAP_MS=5000`).
3. **Option 3 — Mode C (`Intelligent AutoMix — Phase 6.2`)**: Native Phase 6.2 analysis, beat snapping, real vocal formants, local harmonic scoring, and context-aware duration/gapless selection (`YTM_AUTOMIX_MODE=intelligent`).

Optional live resource monitor in a second PowerShell window:
```powershell
.\scripts\monitor-automix-resources.ps1
```

### Option B: Fast Offline A/B/C WAV Preview (Local Audio Files)
To compare Mode A, Mode B, and Mode C side-by-side on any two local tracks (MP3/M4A/AAC/WAV) without waiting through full songs:

```powershell
.\target\release\ytm-rs.exe --automix-preview "C:\Music\SongA.m4a" "C:\Music\SongB.m4a" "C:\temp\automix_preview"
```

Open `C:\temp\automix_preview\analysis_report.md` and listen to `preview_mode_a_original.wav`, `preview_mode_b_fixed_5s.wav`, and `preview_mode_c_intelligent_6_2.wav`.

---

## 2. Priority Focus: Re-Testing the 5 Previously Failed Criteria

Pay closest attention to the **5 criteria that failed on `4364001`**:

| # | Previously Failed Criterion | What Changed in Phase 6.2 | What to Listen For in Mode C |
|---|---|---|---|
| **1** | **Transition timing** | Real outro window analysis (even on >4 min songs & promoted Deck B->A tracks), trailing silence trimming, incoming pre-vocal intro matching, and context-aware sub-second / gapless selection when tracks shouldn't blend. | Does the transition start at a natural musical moment instead of blindly cutting at `end - 5s` or fading over dead silence? |
| **2** | **Vocal entry** | Real STFT vocal formants enabled in production, bounded `Ambiguous` phrase gaps, `first_main_entry` ($\ge 1.5\text{ s}$ sustained) detection, and incoming vocal collision penalty. | Does the outgoing track clear out cleanly before the next singer's main verse begins? |
| **3** | **Vocal exit** | Real formants + bounded phrase boundaries + outgoing phrase cutoff penalty + post-vocal tail anchoring. | Does the outgoing singer finish their last phrase naturally instead of getting cut off mid-word or buried? |
| **4** | **Beat alignment** | Fixed $10^4\times$ HFC hi-hat bug, fixed 4× ACF lag horizon, flat-top tactus prior (preserving 90–95 BPM hip-hop), fixed signed circular beat phase math, and beat/downbeat-snapped triggers (`out_start = a_beat - b_first_beat`). | On similar-BPM songs (e.g., 120–128 BPM dance/pop or 90–95 BPM hip-hop), do kicks/snares land together cleanly without obvious flamming? *(Remember: Phase 7 tempo stretching is NOT enabled yet, so songs with noticeably different BPMs should use shorter fades or clean handoffs rather than long beat-drifting overlaps!)* |
| **5** | **Harmonic compatibility** | 4×-decimated high-res bass FFT (`5.38 Hz/bin`), window-scoped melody & chord comparison, envelope-weighted local harmony (85%) vs global key (15%), and allowance for short fades / gapless on clashing keys. | Do compatible pairs blend smoothly while clashing keys/basslines avoid long dissonant overlaps? |

---

## 3. Recommended Listening Pair Set (Minimum 6 Pairs)

1. **Matched-BPM Dance / EDM (e.g., 124–128 BPM, compatible keys)** — tests beat snapping, downbeat alignment, and longer musical blend.
2. **Pop Vocal -> Pop Vocal (outro singing into immediate verse)** — tests vocal exit preservation and vocal entry clash avoidance.
3. **Long Track (> 4:30) -> Next Track (plus a 3rd consecutive track)** — tests outgoing outro analysis on >4 min tracks AND Deck B -> Deck A promoted outro analysis.
4. **Hip-Hop / Mid-Tempo (~90–98 BPM) with dense hi-hats** — tests tempo accuracy without dotted-eighth aliasing.
5. **Clashing Keys or Large BPM Mismatch (e.g., 128 BPM -> 82 BPM or semitone key clash)** — tests whether Mode C wisely chooses a short fade or clean `GaplessHandoff` instead of forcing an ugly 5 s clash.
6. **Cold Ending / Silent Tail Track -> Acoustic or Vocal Track** — tests silence trimming and early-EOS protection.

---

## 4. Simple Phase 6.2 User Feedback Template

Copy and fill out after listening (no DSP jargon needed):

```markdown
### Phase 6.2 Listening Scorecard (Mode C vs Mode A / Mode B)

**Priority 5 (Previously Failed):**
1. Transition timing:        [PASS / FAIL] — Notes:
2. Vocal entry:              [PASS / FAIL] — Notes:
3. Vocal exit:               [PASS / FAIL] — Notes:
4. Beat alignment:           [PASS / FAIL] — Notes:
5. Harmonic compatibility:   [PASS / FAIL] — Notes:

**Remaining 7 (Previously Passed — Regression Check):**
6. Musical overlap:          [PASS / FAIL] — Notes:
7. Adaptive duration:        [PASS / FAIL] — Notes:
8. Intelligent fallback:     [PASS / FAIL] — Notes:
9. Audio stability:          [PASS / FAIL] — Notes:
10. Gain handling:           [PASS / FAIL] — Notes:
11. Playback sync / UI:      [PASS / FAIL] — Notes:
12. Overall musical quality: [PASS / FAIL] — Notes:

**Log file(s) attached (from `logs/listening-tests/`):**
**Specific song pairs that sounded great or bad (with rough timestamps):**
**Authorize Phase 7 (Tempo Sync)?** [YES / NO — needs more tuning]
```
