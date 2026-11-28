# AutoMix Feature Timeline Schema Reference

## 1. Schema Hierarchy

The `FeatureTimeline` (`src/automix/analysis/timeline.rs`) stores all time-stamped acoustic, rhythmic, vocal, structural, and harmonic analysis data.

```
FeatureTimeline
├── sample_rate: u32
├── hop_size: u32
├── duration_secs: f32
├── source_offset_secs: f32 (Phase 6.2: absolute start offset in full track; e.g. outro slice)
├── source_duration_secs: Option<f32> (Phase 6.2: full source track duration)
├── availability: FeatureAvailability
│   ├── acoustic: bool
│   ├── rhythm: bool
│   ├── vocals: bool
│   ├── structure: bool
│   └── harmony: bool
├── frames: Vec<FeatureFrame>
│   ├── timestamp_secs: f32 (absolute source-track time)
│   ├── frame_index: u32
│   ├── rms_energy: f32
│   ├── loudness_db: f32
│   ├── spectral_flux: f32
│   ├── chroma: ChromaVector ([f32; 12])
│   ├── spectral_peaks: Vec<(f32, f32)> (freq, mag, max 8, parabolic sub-bin interpolated)
│   ├── vocal: VocalFrameFeatures
│   └── beat: BeatFrameInfo
├── tempo_map: Option<TempoMap>
├── vocal: Option<VocalAnalysis> (includes `first_main_entry: Option<VocalEntryCandidate>` >= 1.5s)
├── structure: Option<StructureAnalysis>
└── harmony: Option<HarmonicAnalysis>
    ├── tuning: TuningEstimate
    ├── global_key: MusicalKey
    ├── global_key_confidence: f32
    ├── key_candidates: Vec<KeyCandidate> (top 6)
    ├── chords: Vec<ChordCandidate>
    ├── modulations: Vec<KeyModulation>
    ├── energy_trajectory: EnergyTrajectory
    ├── intro_key: MusicalKey
    ├── outro_key: MusicalKey
    └── overall_confidence: f32
```

## 2. Memory Footprint Optimization

All collections in `FeatureTimeline` are bounded and shrunk using `shrink_to_fit()`:
- `spectral_peaks`: Capped at top $N \le 8$ peaks ($O(1)$ per frame).
- `key_candidates`: Capped at top 6 candidates.
- `chords`: Bounded and median-filtered.
- `memory_footprint_bytes()` provides deterministic byte accounting for real-time memory monitoring.

---

## 3. Phase 6 Transition Plan Schema (`TransitionPlan`)

The `TransitionPlan` struct (`src/automix/planner/types.rs`) synthesizes timeline features into an actionable transition decision:

```
TransitionPlan
├── plan_id: PlanId(u64)
├── outgoing_generation: u64
├── incoming_generation: u64
├── outgoing_start_secs: f32
├── outgoing_end_secs: f32
├── incoming_start_secs: f32
├── incoming_end_secs: f32
├── output_start_frame: u64
├── output_duration_frames: u64
├── duration_secs: f32
├── style: TransitionStyle (12 enum variants)
├── vocal_regime: VocalRegime (I->I, V->I, I->V, V->V, Ambiguous)
├── alignment: AlignmentMetrics
│   ├── beat_phase_error_secs: f32 (signed circular phase distance)
│   ├── downbeat_error_secs: f32 (signed circular downbeat distance)
│   ├── cumulative_drift_beats: f32 (octave-aware native-tempo drift)
│   ├── tempo_ratio: f32
│   ├── bpm_delta: f32 (octave-normalized)
│   ├── meter_compatible: bool
│   └── rhythm_confidence: f32 (Phase 6.2: coverage-weighted rhythmic confidence)
├── advisory_tempo_plan: Option<AdvisoryTempoPlan> (Phase 7 directives)
│   ├── target_bpm: f32
│   ├── stretch_ratio: f32
│   ├── stretch_deck: DeckId
│   ├── ramp_in_bars: f32
│   ├── ramp_out_bars: f32
│   ├── artifact_risk: f32
│   └── rationale: String
├── envelope: EnvelopeKind (Linear, EqualPower, SmoothFadeIn)
├── scores: TransitionScoreDecomposition
│   ├── rhythm_score: f32
│   ├── phrase_score: f32
│   ├── vocal_score: f32
│   ├── harmonic_score: f32
│   ├── bass_score: f32
│   ├── energy_score: f32
│   ├── loudness_score: f32
│   ├── naturalness_score: f32
│   ├── confidence: f32
│   ├── feasibility_score: f32
│   └── overall_score: f32
├── required_capabilities: ExecutionCapabilities (bitflags)
├── status: PlanStatus (Draft, Ready, Armed, Executing, Completed, Cancelled, Fallback)
└── rationale: String
```
