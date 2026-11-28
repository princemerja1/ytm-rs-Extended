# YTM-RS Extended — Listening Test Feedback Form
## Phase 6.1: Real-World AutoMix Listening Evaluation

Fill out one card below for each transition you evaluate. Copy and paste as many blank feedback cards as needed.

---

## Feedback Card Template

### 1. Track Information
- **Outgoing Track (A):** `[Song Title - Artist]`
- **Incoming Track (B):** `[Song Title - Artist]`
- **Playback Mode:**
  - [ ] **Mode A** (Original Playback / AutoMix Disabled)
  - [ ] **Mode B** (Fixed 5-Second Crossfade)
  - [ ] **Mode C** (Phase 6 Intelligent AutoMix)
- **Transition Wall-Clock Time:** `[e.g., 2026-11-28 17:45]`
- **Log File Name:** `[e.g., automix_ModeC_IntelligentAutoMix_2026-11-28_17-45-12.log]`

---

### 2. Musical Quality Ratings (1 to 5)

| Dimension | Rating (1 = Poor, 5 = Flawless) | Notes / Observations |
| :--- | :---: | :--- |
| **Overall Smoothness** | `[ 1 / 2 / 3 / 4 / 5 ]` | How natural and cohesive did the transition feel overall? |
| **Beat & Rhythm Alignment** | `[ 1 / 2 / 3 / 4 / 5 ]` | Were the beats locked in time, or did they trainwreck/flam? |
| **Vocal Clash Avoidance** | `[ 1 / 2 / 3 / 4 / 5 ]` | Did the vocals separate cleanly, or did singers talk over each other? |
| **Harmonic & Key Blending** | `[ 1 / 2 / 3 / 4 / 5 ]` | Did the melodies/keys complement each other, or sound dissonant? |
| **Transition Timing & Duration** | `[ 1 / 2 / 3 / 4 / 5 ]` | Did the transition start and finish at the right musical moments? |

---

### 3. Defect & Anomaly Checklist

Check any issues you audibly noticed:
- [ ] **Audible Click, Pop, or Crackle** (at start, commit, or end of transition)
- [ ] **Audio Glitch or Buffer Stutter** (micro-pause, dropout, or buffer underrun)
- [ ] **Unnatural Volume Change** (sudden dip in volume, or sudden loud surge during overlap)
- [ ] **Low-End / Bass Congestion** (muddy, boomy, or competing basslines)
- [ ] **Premature Song Cutoff** (Track A was cut off too early before finishing its phrase/decay)
- [ ] **Delayed or Incorrect Entry** (Track B started too late or at the wrong point)
- [ ] **Simultaneous Lead Vocal Clash** (both singers singing distinct lyrics at full volume)
- [ ] **Phase Trainwreck / Drift** (beats drifting apart over the course of the blend)
- [ ] **Dead Air / Unwanted Silence** (pause between tracks that should have blended)

---

### 4. Qualitative Observations & Defect Notes
```text
[Describe what you heard in plain terms. What worked well? What felt jarring? 
Example: "Track A's vocals were fading out nicely, but Track B entered with a loud kick drum on beat 3 instead of the downbeat, which felt off-balance."]
```

---

### 5. Diagnostics Snippet (Optional)
*(Paste the relevant log lines from `logs\listening-tests\automix_*.log` showing `[Intelligent Plan]` or `summary_line`)*
```text
[Paste log lines here]
```
