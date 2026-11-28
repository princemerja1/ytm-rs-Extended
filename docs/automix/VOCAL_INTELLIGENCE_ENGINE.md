# Native Vocal Intelligence Engine Architecture

## 1. Executive Summary & Design Principles

The Native Vocal Intelligence Engine implements lightweight, real-time, CPU-only acoustic voice detection, lead vocal phrase modeling, and singer's formant characterization. 

Unlike heavy deep-learning voice separation frameworks (e.g. Spleeter, Demucs, OpenUnmix) that require hundreds of megabytes of neural network weights, Python/ONNX runtimes, and GPU acceleration, YTM-RS Extended achieves robust vocal discrimination strictly through native Rust digital signal processing (DSP) running in single-threaded background tasks.

### Key Performance & Architectural Invariants:
1. **Zero External Runtime Dependencies:** Pure Rust mathematics, zero ONNX runtime, zero DirectML/CUDA, zero GPU memory allocations.
2. **Single Background Thread Budget:** Runs cooperatively inside the existing `"automix-analysis"` worker thread during Level 2 analysis without blocking audio playback or GUI rendering.
3. **Bounded Memory Overhead:** Compact per-frame vocal activity metadata consuming less than 15 KiB per analyzed minute of audio.
4. **Universal Hardware Compatibility:** Optimized for budget dual-core x86/ARM processors, functioning seamlessly on hardware profiles from Category A (16 kHz, 16 MiB) to Category C (22.05 kHz).

---

## 2. Multi-Feature Acoustic Evidence Fusion

Human vocal production exhibits distinct acoustic, spectral, harmonic, and spatial characteristics. The engine extracts seven independent acoustic features per STFT frame and fuses them through Bayesian multi-evidence combination:

```
+-------------------------------------------------------------------------------+
|                       Multi-Feature Vocal Acoustic Pipeline                   |
+-------------------------------------------------------------------------------+
                                        |
  +-----------------------+-------------+-------------+----------------------+
  |                       |                           |                      |
  v                       v                           v                      v
[NSDF Voicing &]     [Spectral Formant]        [Natural Vocal]       [Mid/Side Stereo]
[Pitch Salience]     [Concentration]           [Vibrato Tracker]     [Spatial Ratio]
(80 - 800 Hz)        (150 - 4000 Hz)           (4.0 - 7.5 Hz)        (M / (M + S))
  |                       |                           |                      |
  +-----------------------+-------------+-------------+----------------------+
                                        |
                                        v
                            [Evidence Fusion Engine]
                                        |
                        +---------------+---------------+
                        |                               |
                        v                               v
            [Categorical Classification]     [Temporal Hysteresis &]
            (VocalLikely / Instrumental)     [Bridge Gap Smoothing]
```

### 2.1 Pitch Salience & Voicedness via NSDF
The fundamental frequency of the human voice ranges between 80 Hz (deep male bass) and 800 Hz (high soprano). Voiced speech and singing are characterized by high acoustic periodicity.

The engine computes the Normalized Square Difference Function (NSDF):
$$r_t(\tau) = \sum_{j=0}^{N-\tau-1} x[j] x[j+\tau]$$
$$m_t(\tau) = \sum_{j=0}^{N-\tau-1} (x[j]^2 + x[j+\tau]^2)$$
$$\text{NSDF}(\tau) = \frac{2 r_t(\tau)}{m_t(\tau) + \epsilon}$$

The peak NSDF value in the vocal lag range provides the normalized harmonicity $H \in [0.0, 1.0]$. The optimal lag $\tau^*$ is converted to candidate fundamental frequency $f_0 = f_s / \tau^*$.

### 2.2 Formant Energy Concentration & Singer's Formant Resonance
Human vowel formation relies on acoustic vocal tract resonances (formants $F_1, F_2, F_3$):
- **First Formant ($F_1$):** 250 Hz – 900 Hz (vowel height).
- **Second Formant ($F_2$):** 1000 Hz – 2500 Hz (vowel backness).
- **Singer's Formant ($F_s$):** 2500 Hz – 3500 Hz (acoustic clustering of $F_3, F_4, F_5$ allowing a classical or modern vocalist to cut through loud orchestral and electronic instrumental backing).

The engine partitions the magnitude spectrum $X[k]$:
$$\text{Ratio}_{\text{formant}} = \frac{\sum_{k=f_{\text{150Hz}}}^{f_{\text{4000Hz}}} |X[k]|^2}{\sum_k |X[k]|^2}$$
$$\text{Ratio}_{\text{singer}} = \frac{\sum_{k=f_{\text{250Hz}}}^{f_{\text{3500Hz}}} |X[k]|^2}{\sum_{k=f_{\text{150Hz}}}^{f_{\text{4000Hz}}} |X[k]|^2}$$

### 2.3 Pure Monochromatic Tone & Synthesizer Rejection
Pure synthesizer waveforms (sine waves, simple organ tones) exhibit high periodicity and pitch salience, which can trick naive pitch detectors into false vocal detections.

The engine measures energy concentration across the top two spectral peaks:
$$\text{Concentration}_{\text{mono}} = \frac{|X[k_1]|^2 + |X[k_2]|^2}{\sum_k |X[k]|^2}$$

When $\text{Concentration}_{\text{mono}} > 0.80$, the signal is recognized as a single monochromatic oscillator lacking vocal formant distribution and is penalized by an 85% attenuation factor.

### 2.4 Natural Vocal Vibrato Detection
Trained and natural singing contains involuntary or intentional low-frequency pitch modulation (vibrato):
- **Rate:** 4.0 Hz to 7.5 Hz (cycles per second).
- **Depth:** 0.25 to 2.0 semitones peak-to-peak.

The `PitchTracker` maintains a circular history buffer of the last 32 voiced frames (~740 ms) and computes the autocorrelation of detrended semitone pitch trajectories. When periodic modulation within 4.0–7.5 Hz with valid depth is detected, a 15% confidence boost is awarded to lead vocal classification.

### 2.5 Syllabic Envelope Modulation
Human lyrical delivery naturally modulates broadband acoustic amplitude at the syllabic speaking rate (3.0 Hz – 8.0 Hz). The `ModulationTracker` applies bandpass filtering to frame RMS envelopes to capture speech cadence.

### 2.6 Mid-Side Spatial Panning Discriminator
In commercial music mixing, lead vocals are overwhelmingly panned dead center in the stereo image, whereas guitars, synthesizers, drum overheads, and stereo reverbs are panned wide.

The engine decomposes stereo audio into Mid and Side signals:
$$M[n] = \frac{L[n] + R[n]}{2}, \quad S[n] = \frac{L[n] - R[n]}{2}$$
$$\text{Ratio}_{\text{MS}} = \frac{\sum M[n]^2}{\sum M[n]^2 + \sum S[n]^2 + \epsilon}$$

Frames where $\text{Ratio}_{\text{MS}} > 0.55$ receive center-prominence support, strongly biasing detection towards lead vocals and away from wide stereo instruments.

---

## 3. Discrete Activity States & Temporal Hysteresis

Raw per-frame composite scores are mapped to discrete activity states:
- `VocalLikely`: Composite vocal evidence score $\ge 0.52$.
- `Ambiguous`: Composite vocal evidence score in $[0.32, 0.52)$.
- `InstrumentalLikely`: Composite vocal evidence score $< 0.32$.
- `Silence`: Frame RMS $< 10^{-3}$ ($-60\text{ dBFS}$).
- `Unavailable`: Analysis not yet computed or disabled.

### Temporal Hysteresis Rules:
1. **Bridge Gap Smoothing:** Non-vocal gaps between consecutive vocal frames shorter than $200\text{ ms}$ (e.g. unvoiced plosive consonants like /p/, /t/, /k/) are bridged as `Ambiguous`/`VocalLikely` to prevent phrase fragmentation.
2. **Spike Rejection:** Isolated vocal spikes shorter than $250\text{ ms}$ surrounded by instrumental audio are suppressed to `Ambiguous` to reject percussive transients or vinyl crackle.
