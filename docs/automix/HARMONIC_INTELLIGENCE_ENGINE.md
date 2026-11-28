# Harmonic Intelligence Engine Architecture

## 1. Overview and Core Purpose

The Harmonic Intelligence Engine (`src/automix/analysis/harmony/`) is the central musical compatibility subsystem of YTM-RS Extended. It analyzes harmonic, melodic, tonal, and energy features from audio streams to enable harmonic mixing, key matching, dissonance avoidance, and energy management without requiring dedicated GPU accelerators or neural network models.

## 2. Mathematical Formulations & Algorithms

### 2.1 Acoustic Reference Tuning Estimation (`tuning.rs`)
Recorded music often deviates from standard $A_4 = 440\text{ Hz}$ concert pitch (e.g., historical recordings, intentional 432 Hz pitch shifting, analog tape drift).
1. Parabolic sub-bin peak interpolation extracts exact frequency:
   $$\Delta = \frac{0.5 \cdot (A[k-1] - A[k+1])}{A[k-1] - 2A[k] + A[k+1]}$$
   $$f_{\text{peak}} = (k + \Delta) \cdot \frac{f_s}{N_{\text{fft}}}$$
2. Cents deviation calculation relative to 12-TET A440:
   $$p = 69 + 12 \log_2\left(\frac{f}{440}\right)$$
   $$\text{dev} = 100 \cdot (p - \text{round}(p))$$
3. Circular mean and variance aggregate frame deviations into reference pitch $A_4 \in [420.0, 460.0]\text{ Hz}$ and cents offset $[-50.0, +50.0]$.

### 2.2 Log-Frequency Harmonic Pitch Class Profile (`chroma.rs`)
Extracts a 12-dimensional semitone energy distribution (C, C#, D, ..., B):
- Non-linear logarithmic frequency bin mapping with parabolic interpolation.
- Harmonic overtone weighting: energy distributed across harmonics with $1/h$ decay factor.
- Percussive contamination attenuation via spectral flatness weighting.
- Frequency splitting: Bass chroma ($20 - 250\text{ Hz}$) vs Treble chroma ($250 - 5000\text{ Hz}$).

### 2.3 Camelot Wheel & Open Key Mapping (`camelot.rs`)
Provides bidirectional mapping between musical keys and DJ mixing notations:
- **Camelot Code:** $1\text{A}..12\text{A}$ (minor) and $1\text{B}..12\text{B}$ (major).
- **Open Key Code:** $1\text{m}..12\text{m}$ (minor) and $1\text{d}..12\text{d}$ (major).
- Circular distance calculation across the 12-hour wheel:
  $$\text{dist} = \min(|c_1 - c_2|, 12 - |c_1 - c_2|)$$
- Compatibility heuristics:
  - Same key ($\text{dist} = 0$, same mode): $1.00$
  - Relative Major/Minor ($\text{dist} = 0$, mode switch): $0.95$
  - Dominant/Subdominant ($\text{dist} = 1$, same mode): $0.90$
  - Diagonal step ($\text{dist} = 1$, mode switch): $0.80$
  - Two-step energy boost ($\text{dist} = 2$, same mode): $0.70$
  - Distant clashing keys ($\text{dist} \ge 3$): $0.10 - 0.40$

---

## 3. Subsystem Interaction

The `HarmonicAnalyzer` coordinates per-frame extraction and overall timeline aggregation:
1. `FeatureTimeline` delivers precomputed spectral magnitudes and peak frequencies.
2. `TuningEstimator` computes global reference tuning.
3. `ChromaExtractor` extracts instantaneous and aggregate HPCP chroma.
4. `KeyEstimator` and `ChordRecognizer` evaluate tonal centers and local harmonic progressions.
5. `ModulationDetector` detects structural key changes across intro, outro, and sliding 16-bar windows.
6. `BassAnalyzer` and `MelodyTracker` track low-end and vocal-register melodic pitch contours.
7. `PairwiseCompatibilityEvaluator` ingests Track A and Track B timelines to score transition overlap compatibility.
