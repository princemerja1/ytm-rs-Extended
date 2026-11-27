# Adaptive Processing & Progressive Analysis Architecture

## 1. Overview

The YTM-RS Extended Phase 2 analysis engine is designed to adapt to host hardware resources and dynamic playback conditions. Rather than performing an all-or-nothing heavy analysis pass that risks delaying playback transitions or causing audio glitches, the engine utilizes:

1. **Progressive Analysis Stages (Levels 0–2)**
2. **Explicit Feature Availability Tracking**
3. **Cooperative Chunked Processing**
4. **Deadline-Aware Execution**
5. **Hysteresis-Based Playback Protection Throttling**

---

## 2. Progressive Analysis Pipeline

The feature extraction pipeline operates in three distinct stages:

```
[Level 0: Queued / Unanalyzed]
         │
         ▼
[Preprocessing: Downmix to mono + Resample (16/22.05 kHz)]
         │
         ▼
[Level 1: Fast Immediate Features]
 ├── STFT Forward Transform (realfft)
 ├── Multi-Band Energy Tracking (Low: 20-250 Hz, Mid: 250-4000 Hz, High: 4000+ Hz)
 ├── Time-Domain RMS & Peak Loudness Contour (dBFS)
 ├── Spectral Metrics (Flux, Centroid, Flatness, High-Frequency Content)
 └── Silence & Fade Detection (Lead-in, lead-out, breakdown boundaries)
         │  (Published immediately; transition planner can proceed if deadline tight)
         ▼
[Level 2: Rhythmic & Harmonic Characterization]
 ├── Onset Detection Function & Transient Peak Picking
 ├── Multi-Harmonic Autocorrelation & Comb Filterbank Tempo Estimation
 └── 12-Semitone Pitch Class Profile (Chroma) Extraction & Harmonic Summary
         │
         ▼
[Complete Analysis Publication]
```

### 2.1 Explicit Feature Availability

Missing features are never populated with fake default numbers (e.g., BPM = 0.0 or loudness = 0.0). Feature availability is explicitly exposed via `FeatureAvailability`:

```rust
pub struct FeatureAvailability {
    pub energy: bool,
    pub spectral: bool,
    pub boundaries: bool,
    pub onsets: bool,
    pub tempo: bool,
    pub chroma: bool,
}
```

Consumers check availability bitflags before accessing feature frames, ensuring complete architectural clarity between calculated metrics and unavailable data.

---

## 3. Playback Buffer Starvation Protection (Hysteresis)

The analysis worker communicates with the `PlaybackProtectionMonitor` to safeguard uninterrupted playback. When audio playback ring buffers experience starvation (e.g., slow network download or background system spike), background analysis automatically yields CPU cycles to the decoding thread and audio output.

### 3.1 Hysteresis Thresholds

- **Low Watermark ($1,000\text{ ms}$)**: If the active deck's playback buffer occupancy drops below $1,000\text{ ms}$, background analysis immediately suspends execution.
- **High Watermark ($2,000\text{ ms}$)**: Analysis remains paused until buffer occupancy rises back to or above $2,000\text{ ms}$.

This two-tier threshold prevents rapid start-stop oscillation (chattering) and guarantees that real-time audio playback always takes strict priority over background musical analysis.

---

## 4. Deadline Management

Each `AnalysisJob` carries an `AnalysisDeadline`:

```rust
pub struct AnalysisDeadline {
    start: Instant,
    max_duration: Duration,
}
```

If a deadline expires before Level 2 completes:
1. The analysis worker stops processing future frames.
2. The Level 1 timeline is finalized and published with `is_final: true`.
3. Level 2 availability flags remain `false`.
4. Downstream transition planning can execute a safe fallback transition (e.g., standard equal-power crossfade at detected boundaries) without delaying track transitions.
