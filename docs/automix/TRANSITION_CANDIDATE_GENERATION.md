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

## 3. Musical Overlap Duration Selection & Anchor Synthesis (`DurationSelector` & `CandidateGenerator`, Phase 6.2)

Candidate generation is anchored to real musical events rather than blindly computing `track_duration - overlap_duration`:

1. **Silence-Trimmed Effective End (`WindowFinder::effective_outgoing_end`):** Trims trailing silence detected by `EnergyBoundaries::silence_out_secs` or trailing `SegmentKind::Silence` so transitions complete before dead air.
2. **Beat & Downbeat Trigger Snapping (`candidates.rs`):** Synthesizes triggers where `out_start = a_beat - b_first_beat` (keeping `in_start = 0.0` to match sequential `DualDeckMixer` playback), locking incoming kicks/downbeats onto outgoing beats when rhythm confidence is present. `BeatAlignedBlend` / `DownbeatAlignedBlend` labels are evidence-gated.
3. **Sub-Second & Intentional Gapless Durations (`duration.rs`):**
   - `0.01s` (`GaplessHandoff`): Evaluated on merit alongside blends for severe harmonic/vocal clashes or cold endings (as well as mandatory under `BufferHealth::Starved`).
   - `0.45s` / `0.85s` (`ShortSmoothFade`): Crisp sub-second fades when tight pre-vocal headroom or tempo/key mismatches make longer blends counterproductive.
   - **Pre-Vocal Intro Matched Duration (`select_durations_with_intro`):** Matches blend length directly to Deck B's instrumental intro before `first_main_entry` ($\ge 1.5\text{ s}$ sustained vocal).
   - `1.50s` / `3.00s`: Standard short blends.
4. **Tempo-Synchronized Musical Durations:**
   - **1 Bar**: $4 \times \text{beat\_period}$ (e.g. 2.0 s at 120 BPM)
   - **2 Bars**: $8 \times \text{beat\_period}$ (e.g. 4.0 s at 120 BPM)
   - **4 Bars**: $16 \times \text{beat\_period}$ (e.g. 8.0 s at 120 BPM)
   - **8 Bars**: $32 \times \text{beat\_period}$ (e.g. 16.0 s at 120 BPM)

All durations are clamped to the remaining available headroom before `effective_outgoing_end`.

---

## 4. Alignment Evaluation (`AlignmentEvaluator`, Phase 6.2)

For every candidate trigger point, the zero-allocation alignment evaluator calculates:
1. **Signed Circular Beat Phase Error ($\Delta t_{\text{beat}}$)**: Computes signed offset of the nearest beat to `out_start` and `in_start` via `signed_phase_offset_iter` and wraps their signed difference circularly onto `[-period/2, +period/2]` (eliminating the pre-6.2 sign-discard bug).
2. **Signed Circular Downbeat Error ($\Delta t_{\text{downbeat}}$)**: Same circular distance against downbeat grids.
3. **Octave-Aware Cumulative Phase Drift**: Accounts for double/half-time octave equivalence (e.g. 70 BPM vs 140 BPM = 0 drift) over native un-stretched tempos:
   $$\text{Drift (beats)} = \text{duration} \times \left| \frac{\text{BPM}_{B,\text{oct}} - \text{BPM}_A}{60} \right|$$
4. **Coverage-Weighted `rhythm_confidence`**: Uncovered windows report `0.0` confidence rather than fake `0.0 s` perfect alignment.
5. **Meter Compatibility**: Verifies whether both tracks share compatible meter structures ($4/4 \to 4/4$, $3/4 \to 3/4$). If meters mismatch, long bar-blends receive a strong penalty.

---

## 5. Search Budget Tiers

| Profile | Max Candidates | Target Latency | Application Scenario |
| :--- | :---: | :---: | :--- |
| **Lightweight** | 16 | $< 10\text{ ms}$ | Dual-core CPUs, low battery, constrained buffer |
| **Standard** | 64 | $< 30\text{ ms}$ | Default desktop / laptop playback mode |
| **Extended** | 128 | $< 100\text{ ms}$ | High-performance workstation, long prefetch headroom |

Candidates are generated iteratively and deduplicated. If candidate generation exceeds the search budget cap, generation terminates immediately, guaranteeing deterministic bounded runtime.
