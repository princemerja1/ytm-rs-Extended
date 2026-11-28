# Transition Scoring Model & Multi-Objective Objective Function

## 1. Multi-Objective Optimization Formulation

The transition scoring model evaluates each generated candidate across multiple distinct musical and physical dimensions. The goal is to maximize musical naturalness, energy continuity, and harmonic consonance while strictly preventing acoustic artifacts, vocal collisions, and rhythm trainwrecks.

The composite score $S \in [0.0, 1.0]$ is computed as:

$$S = \sum_{i=1}^{8} w_i \cdot s_i$$

Subject to the strict normalization condition:

$$\sum_{i=1}^{8} w_i = 1.000$$

---

## 2. Core Scoring Dimensions & Normalized Base Weights

| Dimension | Weight ($w_i$) | Scorer Module | Evaluates |
| :--- | :---: | :--- | :--- |
| **Rhythm & Beat Alignment** | $0.24$ | `alignment.rs` | Beat phase error ($\le 30\text{ ms}$), downbeat snapping, tempo delta ($\Delta\text{BPM}$), cumulative phase drift. |
| **Phrase & Structural Coincidence** | $0.18$ | `windows.rs` | Snapping to 4-bar/8-bar boundaries, major section boundaries, outro starts, drop points. |
| **Vocal Clash Avoidance** | $0.18$ | `vocals.rs` | Vocal regime evaluation ($I \to I, V \to I, I \to V, V \to V$), protection of outgoing decay tails, preventing simultaneous singing. |
| **Harmonic & Key Consonance** | $0.15$ | `harmony.rs` | Local overlap harmony (85%: envelope-weighted local chroma, Plomp-Levelt dissonance, true chord-to-chord scoring, window-scoped melody) + global/regional Camelot key (15%). |
| **Low-End Bass Clash Penalty** | $0.10$ | `harmony.rs` | High-res decimated bass FFT (`~5.38 Hz/bin`) semitone/tritone clash detection weighted by occupancy, pitch confidence, and crossfade gain overlap. |
| **Energy Trajectory** | $0.05$ | `energy.rs` | Dynamic energy continuity, transition during natural energy dips, breakdowns, or outro fades. |
| **Loudness Balance Headroom** | $0.05$ | `energy.rs` | Loudness delta ($\Delta\text{LUFS}$) headroom matching, preventing abrupt volume drops or surges. |
| **Musical Naturalness / Utility** | $0.05$ | `scoring.rs` | Phase 6.2 duration-independent musical utility, content-preservation truncation penalty, and clash damper (artificial 3–8 s bonus removed; intentional `GaplessHandoff` and sub-second fades evaluated on merit). |
| **Total** | **$1.00$** | — | Strictly normalized: $\sum_{i=1}^8 w_i = 1.000$. |

---

## 3. Context-Adaptive Dynamic Weighting

The transition scorer adapts weights dynamically based on available evidence and regime:

```mermaid
flowchart TD
    BaseWeights["Base Weights (Sum = 1.000)<br/>Rhythm: 0.24, Phrase: 0.18, Vocal: 0.18, Harm: 0.15, Bass: 0.10, Energy: 0.05, Loud: 0.05, Nat: 0.05"]
    Regime{"Context Checks"}
    BaseWeights --> Regime
    
    Regime -->|Standard Rhythm Evidence| StandardWeights["Rhythm-Present Weights (Sum = 1.000)<br/>Rhythm: 0.24, Phrase: 0.18, Vocal: 0.18, Harm: 0.15, Bass: 0.10, Energy: 0.05, Loud: 0.05, Nat: 0.05"]
    Regime -->|Beatless / Ambient Music| NoRhythmWeights["Beatless Adaptive Weights (Sum = 1.000)<br/>Rhythm: 0.04, Phrase: 0.14, Vocal: 0.28, Harm: 0.20, Bass: 0.10, Energy: 0.10, Loud: 0.08, Nat: 0.06"]
    Regime -->|Buffer Starved| GaplessOverride["Emergency Instantaneous Handoff<br/>Zero Musical Weighting (Anti-Click Micro-Ramp &le; 10ms)"]
    
    StandardWeights & NoRhythmWeights & GaplessOverride --> Normalized["Normalized Dynamic Weights (Sum = 1.0)"]
```

---

## 4. Vocal Regime Scoring Penalties & Compatible Overlaps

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
   - **Compatible Overlap Policy**: The planner does not universally prohibit overlapping vocals. Short overlaps ($\le 2.0\text{ s}$) representing background harmonies, ad-libs, or fading vocal decay tails are permitted with moderate score ($0.65$).
   - Moderate overlap ($2.0\text{ s} - 4.0\text{ s}$) is penalized ($0.40$).
   - Overlaps exceeding $4.0\text{ s}$ of simultaneous singing are heavily penalized ($0.15$) and strictly bounded by the candidate selector ($\le 4.0\text{ s}$).

5. **`Ambiguous` (Phase 6.2 Coverage / Uncertainty Regime)**:
   - Emitted when either Deck A or Deck B lacks feature coverage over the candidate window (`!covers_time`) or vocal evidence is uncertain.
   - Prevents uncovered windows from inflating scores as clean `InstrumentalToInstrumental = 1.00`; caps score conservatively ($\le 0.60$) with near-zero vocal confidence.
   - All regimes in Phase 6.2 are computed via gain-weighted time-aligned evaluation along the active `EnvelopeKind` curve, incorporating explicit outgoing phrase cutoff penalties and incoming `first_main_entry` ($\ge 1.5\text{ s}$) collision penalties.

---

## 5. Feasibility Gating & Hard Constraints (`ConstraintValidator`)

Before a candidate is eligible for selection, it must pass mandatory physical and capability gates:

$$\text{Eligible} = \bigwedge_{j} C_j = \text{True}$$

1. **Positive Future Timestamps**: All start, end, and duration values must be strictly non-negative, finite (`!is_nan()`), and $t_{\text{start}}$ must not be in the past relative to current outgoing source playback position ($t_{\text{start}} \ge t_{\text{curr}}$).
2. **Duration Headroom**: Proposed duration must not exceed remaining track audio.
3. **Buffer Health Requirement**: If buffer is `Starved`, **only** `TransitionStyle::GaplessHandoff` is permitted (instantaneous handoff with $\le 10\text{ ms}$ anti-click micro-ramp). Under healthy buffers, intentional `GaplessHandoff` ($\ge 5\text{ ms}$) and sub-second `ShortSmoothFade` ($\ge 0.20\text{ s}$) are both permitted and evaluated on musical merit.
4. **Capability Match**: The candidate's `required_capabilities` must be fully supported by the host executor (`ExecutionCapabilities::phase1_5_baseline()`).
5. **Generation Match**: The plan must strictly match `outgoing_generation` and `incoming_generation`.
6. **Gapless Handoff Specification**: `GaplessHandoff` is an instantaneous track handoff / zero-duration cut with a minimal $10\text{ ms}$ anti-click micro-ramp, NOT a crossfade.
