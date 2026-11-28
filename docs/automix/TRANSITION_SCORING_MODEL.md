# Transition Scoring Model & Multi-Objective Objective Function

## 1. Multi-Objective Optimization Formulation

The transition scoring model evaluates each generated candidate across multiple distinct musical and physical dimensions. The goal is to maximize musical naturalness, energy continuity, and harmonic consonance while strictly preventing acoustic artifacts, vocal collisions, and rhythm trainwrecks.

The composite score $S \in [0.0, 1.0]$ is computed as:

$$S = \sum_{i=1}^{8} w_i \cdot s_i$$

Subject to the normalization condition:

$$\sum_{i=1}^{8} w_i = 1.0$$

---

## 2. Core Scoring Dimensions & Base Weights

| Dimension | Weight ($w_i$) | Scorer Module | Evaluates |
| :--- | :---: | :--- | :--- |
| **Rhythm & Beat Alignment** | $0.25$ | `alignment.rs` | Beat phase error ($\le 30\text{ ms}$), downbeat snapping, tempo delta ($\Delta\text{BPM}$), phase drift. |
| **Phrase & Structural Coincidence** | $0.20$ | `windows.rs` | Snapping to 4-bar/8-bar boundaries, major section boundaries, outro starts, drop points. |
| **Vocal Clash Avoidance** | $0.20$ | `vocals.rs` | Vocal regime evaluation ($I \to I, V \to I, I \to V, V \to V$), protection of outgoing decay tails, preventing simultaneous singing. |
| **Harmonic & Key Consonance** | $0.15$ | `harmony.rs` | Camelot circular wheel distance, relative major/minor compatibility, chord progression consonance. |
| **Low-End Bass Clash Penalty** | $0.10$ | `harmony.rs` | Detection of competing sub-bass fundamentals (semitone / tritone clash) during simultaneous low-frequency overlap. |
| **Energy Trajectory & Loudness** | $0.05$ | `energy.rs` | Dynamic continuity, transition during natural energy dips, loudness delta ($\Delta\text{LUFS}$) headroom matching. |
| **Musical Naturalness Heuristic** | $0.05$ | `scoring.rs` | Preference for standard DJ overlap durations (4-bar, 2-bar) over non-musical fractional durations. |

---

## 3. Context-Adaptive Dynamic Weighting

The transition scorer adapts weights dynamically based on available evidence and regime:

```mermaid
flowchart TD
    BaseWeights["Base Weights<br/>(Rhythm: 0.25, Phrase: 0.20, Vocal: 0.20, Harm: 0.15, Bass: 0.10, Energy: 0.05, Nat: 0.05)"]
    Regime{"Context Checks"}
    BaseWeights --> Regime
    
    Regime -->|Both Vocals Present| BoostVocal["Boost Vocal Weight to 0.35<br/>Reduce Harmonic / Phrase Weights"]
    Regime -->|Pure Instrumental Tracks| DropVocal["Drop Vocal Weight to 0.05<br/>Boost Harmonic to 0.25, Phrase to 0.25"]
    Regime -->|Large Tempo Delta > 12 BPM| BoostRhythm["Boost Rhythm & Naturalness<br/>Penalize Long Blends"]
    Regime -->|Buffer Starved| GaplessOverride["Force Gapless / Short Fade<br/>Zero Musical Weighting"]
    
    BoostVocal & DropVocal & BoostRhythm & GaplessOverride --> Normalized["Normalized Dynamic Weights (Sum = 1.0)"]
```

---

## 4. Vocal Regime Scoring Penalties

Vocal clash is one of the most prominent cognitive distractions for human listeners. The scoring model categorizes proposed overlaps into four regimes:

1. **`InstrumentalToInstrumental` ($I \to I$)**:
   - Baseline vocal score: $1.00$.
   - Allows long 4-bar or 8-bar musical blends with zero vocal penalty.
2. **`VocalToInstrumental` ($V \to I$)**:
   - Outgoing track has vocals, incoming track is instrumental.
   - If overlap triggers *after* outgoing vocal phrase decay ends: score $= 0.95$.
   - If overlap overlaps active singing: score penalized down to $0.40$.
3. **`InstrumentalToVocal` ($I \to V$)**:
   - Outgoing is instrumental, incoming introduces vocals.
   - If overlap completes *before* incoming vocal entry: score $= 0.95$.
   - If overlap continues into incoming singing: score drops to $0.50$.
4. **`VocalToVocal` ($V \to V$)**:
   - Both tracks contain active vocals during the proposed window.
   - Overlapping simultaneous singing is heavily penalized: score $= 0.10 - 0.25$.
   - Planner actively prefers short crossfades ($\le 2.0\text{s}$) or post-vocal handoffs to avoid clash.

---

## 5. Feasibility Gating & Hard Constraints (`ConstraintValidator`)

Before a candidate is eligible for selection, it must pass mandatory physical and capability gates:

$$\text{Eligible} = \bigwedge_{j} C_j = \text{True}$$

1. **Positive Timestamps**: All start, end, and duration values must be strictly non-negative and finite (`!is_nan()`).
2. **Duration Headroom**: Proposed duration must not exceed remaining track audio.
3. **Buffer Health Requirement**: If buffer is `Starved`, duration must be $\le 0.50\text{s}$.
4. **Capability Match**: The candidate's `required_capabilities` must be supported by the host executor (`ExecutionCapabilities::phase1_5_baseline()`).
5. **Generation Match**: The plan must strictly match `outgoing_generation` and `incoming_generation`.
