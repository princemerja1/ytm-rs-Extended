# Transition Candidate Generation Pipeline

## 1. Candidate Synthesis Methodology

Candidate generation transforms continuous acoustic and musical analysis data into a discrete, bounded set of candidate transition plans evaluated by the scoring engine.

```mermaid
flowchart LR
    Windows["WindowFinder<br/>(Outgoing & Incoming Anchor Windows)"] --> Pairs["Cartesian Window Pairing"]
    Durations["DurationSelector<br/>(1, 2, 4, 8 Bars & Natural Fades)"] --> Grid["Grid Intersection"]
    Pairs --> Grid
    Grid --> Styles["Style Mapping<br/>(12 Transition Styles)"]
    Styles --> Evaluator["Alignment & Capability Check"]
    Evaluator --> BudgetCap{"Budget Cap<br/>(16, 64, or 128 candidates)"}
    BudgetCap --> Output["Candidate List"]
```

---

## 2. Window Discovery (`WindowFinder`)

`WindowFinder` inspects the outgoing track's remaining timeline and the incoming track's entry timeline to identify structurally natural transition regions:

### Outgoing Windows:
1. **`OutroSection`**: Discovered by structural segmentation (`SegmentKind::Outro`). Spans the natural outro region of the track.
2. **`PostVocalTail`**: Identified immediately following the decay endpoint of the final vocal phrase (`last_phrase.decay_end_secs`). Provides a clean instrumental window for incoming track introduction without lyric interference.
3. **`EnergyDrop`**: Discovered when the macro energy curve drops significantly prior to track end, or near breakdown sections.
4. **`NaturalOutroFallback`**: If no structural segments are identified, a default 15-second window leading to track completion is generated.

### Incoming Windows:
1. **`IntroStart`**: Identified by structural segmentation (`SegmentKind::Intro`), representing the intended musical introduction of the incoming track.
2. **`PreVocalIntro`**: Discovered between track start (0.0s) and the first sustained vocal entry (`first_vocal_entry`). Ensures the incoming track is blended during its instrumental intro before vocals begin.
3. **`TrackStartFallback`**: Default window spanning the first 15–30 seconds of the incoming track.

---

## 3. Musical Overlap Duration Selection (`DurationSelector`)

The overlap duration is derived musically from the tracks' tempo, meter, and structure:

1. **Short Fixed Durations**:
   - `0.35s`: Near-gapless handoff for emergency fallback, buffer starvation, or abrupt energy shifts.
   - `1.50s`: Quick smooth fade for high tempo deltas or tight pre-vocal headroom.
   - `3.00s`: Standard short blend for general pop/rock transitions.
2. **Tempo-Synchronized Musical Durations**:
   - **1 Bar**: $4 \times \text{beat\_period}$ (e.g. 2.0s at 120 BPM)
   - **2 Bars**: $8 \times \text{beat\_period}$ (e.g. 4.0s at 120 BPM)
   - **4 Bars**: $16 \times \text{beat\_period}$ (e.g. 8.0s at 120 BPM)
   - **8 Bars**: $32 \times \text{beat\_period}$ (e.g. 16.0s at 120 BPM)

All durations are clamped to the remaining available headroom in the outgoing track and the incoming intro duration.

---

## 4. Alignment Evaluation (`AlignmentEvaluator`)

For every candidate trigger point, the alignment evaluator calculates:
1. **Beat Phase Error ($\Delta t_{\text{beat}}$)**: Time difference in seconds to the nearest beat marker in Deck A.
2. **Downbeat Error ($\Delta t_{\text{downbeat}}$)**: Time difference in seconds to the nearest downbeat (measure boundary).
3. **Cumulative Phase Drift**: Over the proposed overlap duration, calculates the expected drift in beats at native un-stretched tempos:
   $$\text{Drift (beats)} = \text{duration} \times \left| \frac{\text{BPM}_B - \text{BPM}_A}{60} \right|$$
4. **Meter Compatibility**: Verifies whether both tracks share compatible meter structures ($4/4 \to 4/4$, $3/4 \to 3/4$). If meters mismatch, long bar-blends receive a strong penalty.

---

## 5. Search Budget Tiers

| Profile | Max Candidates | Target Latency | Application Scenario |
| :--- | :---: | :---: | :--- |
| **Lightweight** | 16 | $< 10\text{ ms}$ | Dual-core CPUs, low battery, constrained buffer |
| **Standard** | 64 | $< 30\text{ ms}$ | Default desktop / laptop playback mode |
| **Extended** | 128 | $< 100\text{ ms}$ | High-performance workstation, long prefetch headroom |

Candidates are generated iteratively and deduplicated. If candidate generation exceeds the search budget cap, generation terminates immediately, guaranteeing deterministic bounded runtime.
