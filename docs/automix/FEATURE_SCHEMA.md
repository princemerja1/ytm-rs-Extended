# AutoMix Feature Timeline Schema Reference

## 1. Schema Hierarchy

The `FeatureTimeline` (`src/automix/analysis/timeline.rs`) stores all time-stamped acoustic, rhythmic, vocal, structural, and harmonic analysis data.

```
FeatureTimeline
├── sample_rate: u32
├── hop_size: u32
├── duration_secs: f32
├── availability: FeatureAvailability
│   ├── acoustic: bool
│   ├── rhythm: bool
│   ├── vocals: bool
│   ├── structure: bool
│   └── harmony: bool
├── frames: Vec<FeatureFrame>
│   ├── timestamp_secs: f32
│   ├── frame_index: u32
│   ├── rms_energy: f32
│   ├── loudness_db: f32
│   ├── spectral_flux: f32
│   ├── chroma: ChromaVector ([f32; 12])
│   ├── spectral_peaks: Vec<(f32, f32)> (freq, mag, max 8)
│   ├── vocal: VocalFrameFeatures
│   └── beat: BeatFrameInfo
├── tempo_map: Option<TempoMap>
├── vocal: Option<VocalAnalysis>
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
