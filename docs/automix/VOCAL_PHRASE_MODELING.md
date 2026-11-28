# Lead Vocal Phrase Modeling & Transition Window Selection

## 1. Overview & Objectives

In automated DJ mixing and radio broadcasting, overlapping vocals from two different songs is considered an unacceptable acoustic defect ("vocal clashing"). 

The Lead Vocal Phrase Modeling subsystem groups continuous acoustic vocal frames into semantic musical phrases, models post-vocal acoustic decay and reverb tails, identifies the first meaningful vocal entry and final vocal exit of each track, and selects candidate instrumental-only transition windows suitable for harmonic mixing and beatmatching.

---

## 2. Vocal Phrase Candidate Architecture

A continuous vocal phrase is modeled as an atomic acoustic structure:

```rust
pub struct VocalPhraseCandidate {
    pub start_time_secs: f32,
    pub end_time_secs: f32,
    pub decay_end_secs: f32,
    pub duration_secs: f32,
    pub confidence: f32,
    pub average_pitch_hz: f32,
    pub is_lead_candidate: bool,
}
```

### 2.1 Phrase Detection Algorithm
1. **Grouping Contiguous Activity:** Sequences of `VocalLikely` frames (bridged with `Ambiguous` frames) are grouped.
2. **Minimum Phrase Duration Threshold:** Any phrase shorter than $350\text{ ms}$ is discarded as an isolated consonant, breath sound, or brief artifact.
3. **Reverb & Delay Tail Margin:** Studio vocals frequently feature stereo reverb and tempo-synchronized delay sends. When active singing ceases, decaying acoustic energy persists. The engine models a conservative $250\text{ ms}$ decay tail:
   $$\text{decay\_end\_secs} = \text{end\_time\_secs} + 0.25$$
   During this decay window, incoming vocals from Deck B must remain suppressed or attenuated.
4. **Lead Vocal Prominence Evaluation:**
   A phrase is classified as a prominent lead vocal (`is_lead_candidate = true`) when:
   - Pitch continuity is sustained across at least $33\%$ of the phrase duration.
   - Mid/Side center prominence exceeds the $50\%$ frame threshold.
   - Natural vibrato or sustained fundamental pitch is confirmed.

---

## 3. Entry and Exit Point Inference

AutoMix transition planning requires precise knowledge of when lead vocals begin in the incoming track and when they end in the outgoing track:

### 3.1 First Meaningful Vocal Entry (`first_entry`)
Early track vocals can take three distinct forms:
1. **`ShortSpokenIntro`:** Brief spoken introduction, sample, or DJ shout (< 1.5 seconds) occurring within the first 10 seconds, followed by an instrumental break of at least 3.0 seconds before the main singing begins.
2. **`AdLibOrHook`:** Short vocal motif or repetitive hook (< 1.5 seconds) followed immediately by continued vocal phrases.
3. **`MainSustained`:** Primary lead vocal verse or chorus with sustained melodic singing (> 1.5 seconds).

The transition planner utilizes this distinction to determine whether an incoming track can be faded in during a spoken introduction or whether the crossfade must be completed strictly before the first vocal sound.

### 3.2 Final Vocal Exit (`final_exit`)
The final vocal phrase before track conclusion determines the boundary where the outgoing track becomes purely instrumental:
$$\text{following\_instrumental\_duration} = \max(0.0, \text{track\_duration} - \text{decay\_end\_secs})$$

If the following instrumental duration exceeds $4.0\text{ seconds}$, this window represents an optimal mixing zone where the incoming track's intro can be layered without vocal clash.

---

## 4. Instrumental Transition Windows

The detector scans the complete timeline and outputs candidate instrumental-only mixing windows:
- **Intro Window:** The interval from track start ($0.0\text{ s}$) to the first vocal entry timestamp.
- **Outro Window:** The interval from the final vocal exit decay timestamp to track end.
- **Mid-Track Instrumental Breaks:** Any non-vocal gap between consecutive vocal phrases with a duration $\ge 4.0\text{ seconds}$.

Each window reports its exact time span, duration, and confidence score, serving as the foundation for the Phase 6 Transition Planner.
