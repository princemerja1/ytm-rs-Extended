# Rhythmic Intelligence Engine Architecture

## 1. Architectural Philosophy

The YTM-RS Extended rhythmic intelligence engine is designed to provide sample-accurate beat tracking, tempo mapping, downbeat alignment, and phrase structure detection while adhering to strict open-source and low-end hardware constraints:

1. **Native CPU execution**: 100% written in safe Rust DSP without external native C/C++ libraries, Python runtimes, or ONNX neural network weights.
2. **Deterministic and inspectable**: Based on established Music Information Retrieval (MIR) foundations (Ellis dynamic programming, comb filterbank resonators, and Bayesian metric priors).
3. **Decoupled execution**: Runs strictly within the background `"automix-analysis"` worker thread; never executes on the real-time audio thread or GUI event loop.
4. **Adaptive resource bounds**: Consumes $< 1\text{ MiB}$ per analyzed minute across all hardware profiles, with dynamic downsampling and cooperative yielding.

---

## 2. Component Structure

The engine is encapsulated under `src/automix/analysis/rhythm/`:

```mermaid
graph TD
    A["Raw Audio Stream"] --> B["AudioPreprocessor (Downmix & Rational Resample)"]
    B --> C["StftProcessor (Spectrogram & Flux)"]
    C --> D["OnsetDetector (Broadband Novelty O[t])"]
    C --> E["EnergyTracker (RMS & Bass Ratio)"]
    D --> F["PeriodicityEstimator (Multi-Band Novelty & ACF)"]
    E --> F
    F --> G["Comb Filterbank Resonance (50 - 220 BPM)"]
    G --> H["BeatTracker (Dynamic Programming Forward / Backward)"]
    H --> I["Meter Estimator (3/4, 4/4, 5/4, 6/8, 7/8)"]
    I --> J["DownbeatDetector (Measure Phase & Bass / Chroma Alignment)"]
    J --> K["PhraseDetector (4 / 8 / 16-bar Structural Grouping)"]
    H --> L["TempoMap (Local Variations & Segments)"]
    F --> M["RhythmConfidence (Validation & Rejection)"]
    H --> N["RhythmAnalysis Composite Output"]
    J --> N
    K --> N
    L --> N
    M --> N
    N --> O["FeatureTimeline (Bounded Storage)"]
```

---

## 3. Subsystem Breakdown

### 3.1 Periodicity & Multi-Band Novelty (`periodicity.rs`)
- Synthesizes a composite novelty envelope incorporating broadband spectral flux, bass kick accentuation ($1.0 + 0.35 \cdot \text{BassRatio}$), and high-frequency transient flux.
- Computes normalized zero-mean autocorrelation across lags corresponding to 50 to 220 BPM.
- Evaluates candidate tempi using harmonic comb filterbanks with lag multipliers $1.0\times, 2.0\times, 3.0\times$, and $0.5\times$.
- Multiplies resonance energy by a Gaussian tactus prior centered at 124 BPM ($\sigma = 0.38$) in $\log_2$ space to reliably break half-time/double-time ties.

### 3.2 Adaptive Beat Tracking (`beat.rs`)
- Employs Dan Ellis's dynamic programming beat tracking formulation:
  $$D[t] = O[t] + \max_{\delta \in [0.5\tau, 2.0\tau]} \left\{ D[t - \delta] - \alpha \left(\ln \frac{\delta}{\tau}\right)^2 \right\}$$
- Transition penalty weight $\alpha = 120.0$ balances novelty peak alignment against tempo continuity.
- Non-zero initial phase discovery: does not assume beat 1 starts at $t = 0.0\text{s}$.
- Backward trace from the optimal terminal frame in the final $1.5\tau$ window.
- Identifies missing beats across breakdown gaps ($> 1.75\tau$) or low-onset regions ($< 0.20 \cdot O_{\max}$), marking them with `is_inferred: true` and lowered confidence.
- Computes `swing_ratio` by analyzing 8th-note subdivision energy (straight $\approx 1.0$, triplet/shuffle $\approx 1.5–2.0$).

### 3.3 Tempo Map & Segments (`tempo_map.rs`)
- Computes instantaneous BPM between adjacent beats: $\text{BPM}_i = 60.0 / (t_i - t_{i-1})$.
- Smooths local tempos and clusters consecutive beats within $3.5\%$ into discrete `TempoSegment`s.
- Sets `is_constant = true` if overall tempo variation is $< 4\%$.
- Provides instantaneous tempo lookup: `bpm_at(time_secs: f32) -> f32`.

### 3.4 Meter Estimation (`meter.rs`)
- Evaluates candidate measure lengths $M \in \{3, 4, 5, 6, 7\}$.
- Measures correlation of beat strengths at lag $M$.
- Assesses contrast between downbeats and weak beats across candidate strides.
- Applies Bayesian common-meter priors ($1.35\times$ for 4/4, $1.10\times$ for 3/4, $1.05\times$ for 6/8).

### 3.5 Downbeat Tracking (`downbeat.rs`)
- For candidate measure phase $\phi \in [0, M-1]$, aggregates downbeat evidence across all beats $i \equiv \phi \pmod M$:
  - Low-frequency kick energy (`bass_ratio`).
  - Harmonic transition novelty (cosine distance between chroma vectors before and after beat).
  - Novelty envelope strength.
- Best phase $\phi^*$ tags downbeats and sets 1-indexed `beat_in_bar` and 0-indexed `bar_index`.

### 3.6 Structural Phrase Candidates (`phrase.rs`)
- Groups bars into 4, 8, or 16-bar blocks based on track length and structural boundaries.
- Heuristically classifies phrases as `Intro` (first 12% of track), `Outro` (last 12% of track), `Main` (high RMS), or `Generic`.
- Provides explicit start and end timestamps for prospective transition alignment in Phase 6.

### 3.7 Confidence & Rejection (`confidence.rs`)
- Protects the engine from unmetered or non-musical inputs:
  - Silence rejection: RMS $< 1\times 10^{-3}$ ($-60\text{ dBFS}$).
  - Aperiodicity / noise rejection: Normalized autocorrelation peak $< 0.18$ or envelope crest factor $< 1.4$.
- Generates composite confidence score [0.0, 1.0] across tempo, beat grid, downbeat, and phrase components.
