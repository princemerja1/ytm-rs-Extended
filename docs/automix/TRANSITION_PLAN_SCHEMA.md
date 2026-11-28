# Transition Plan Data Model & Schema Specification

## 1. Schema Overview

The `TransitionPlan` struct (`src/automix/planner/types.rs`) is the complete, canonical data structure representing an evaluated transition candidate in YTM-RS Extended. It contains all physical timing, alignment metrics, score breakdowns, execution capabilities, and advisory directives.

---

## 2. Complete Struct Definitions

```rust
pub struct TransitionPlan {
    pub plan_id: PlanId,
    pub outgoing_generation: u64,
    pub incoming_generation: u64,
    pub outgoing_start_secs: f32,
    pub outgoing_end_secs: f32,
    pub incoming_start_secs: f32,
    pub incoming_end_secs: f32,
    pub output_start_frame: u64,
    pub output_duration_frames: u64,
    pub duration_secs: f32,
    pub style: TransitionStyle,
    pub vocal_regime: VocalRegime,
    pub alignment: AlignmentMetrics,
    pub advisory_tempo_plan: Option<AdvisoryTempoPlan>,
    pub envelope: EnvelopeKind,
    pub scores: TransitionScoreDecomposition,
    pub required_capabilities: ExecutionCapabilities,
    pub status: PlanStatus,
    pub rationale: String,
}
```

### Auxiliary Types:

#### `PlanStatus`
- `Draft`: Candidate during generation and evaluation.
- `Ready`: Satisfies all hard constraints, ready to arm.
- `Armed`: Loaded into the mixer's active transition schedule.
- `Executing`: Actively blending audio on the output clock.
- `Completed`: Ownership committed and transition finished.
- `Cancelled`: Aborted due to user seek, pause, or skip.
- `Fallback`: Synthesized by graceful fallback planner.

#### `AlignmentMetrics`
```rust
pub struct AlignmentMetrics {
    pub beat_phase_error_secs: f32,   // Phase 6.2: signed circular beat phase error
    pub downbeat_error_secs: f32,     // Phase 6.2: signed circular downbeat phase error
    pub cumulative_drift_beats: f32,  // Phase 6.2: octave-aware native-tempo drift
    pub tempo_ratio: f32,
    pub bpm_delta: f32,               // Phase 6.2: octave-normalized BPM delta
    pub meter_compatible: bool,
    pub rhythm_confidence: f32,       // Phase 6.2: coverage-weighted rhythm confidence [0.0, 1.0]
}
```

#### `VocalRegime`
- `InstrumentalToInstrumental`, `VocalToInstrumental`, `InstrumentalToVocal`, `VocalToVocal`, and **`Ambiguous`** (Phase 6.2: emitted on uncovered windows or uncertain vocal evidence).

#### `TransitionScoreDecomposition`
```rust
pub struct TransitionScoreDecomposition {
    pub rhythm_score: f32,
    pub phrase_score: f32,
    pub vocal_score: f32,
    pub harmonic_score: f32,
    pub bass_score: f32,
    pub energy_score: f32,
    pub loudness_score: f32,
    pub naturalness_score: f32,
    pub confidence: f32,
    pub feasibility_score: f32,
    pub overall_score: f32,
}
```

#### `AdvisoryTempoPlan` (Phase 7 Directives)
```rust
pub struct AdvisoryTempoPlan {
    pub target_bpm: f32,
    pub stretch_ratio: f32,
    pub stretch_deck: DeckId,
    pub ramp_in_bars: f32,
    pub ramp_out_bars: f32,
    pub artifact_risk: f32,
    pub rationale: String,
}
```

---

## 3. Structural Invariants & Conversion

1. **Output Clock Invariant**:
   $$\text{output\_duration\_frames} = \text{round}(\text{duration\_secs} \times \text{sample\_rate})$$
2. **Timeline Anchor Invariant**:
   $$\text{outgoing\_end\_secs} - \text{outgoing\_start\_secs} = \text{duration\_secs}$$
3. **Execution Conversion**:
   When `is_currently_executable()` is true, a `TransitionPlan` converts directly into a `TransitionSchedule`:
   ```rust
   let schedule = plan.to_schedule();
   // Sets:
   // - start_frame = plan.output_start_frame
   // - commit_frame = start_frame + output_duration_frames / 2
   // - end_frame = start_frame + output_duration_frames
   // - envelope = plan.envelope
   ```
