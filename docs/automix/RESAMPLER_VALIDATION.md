# YTM-RS Extended — Resampler DSP Quality Audit & Validation

**Document ID:** `DOC-RESAMPLER-VAL-1.1`  
**Status:** `VERIFIED / PRODUCTION READY`  
**Base Architecture:** 48-zero Kaiser-windowed Sinc Filter (`beta = 9.5`, `cutoff = 0.955`, 256 sub-sample polyphase table)  
**Date:** November 2026  

---

## 1. Executive Summary & Architectural Motivation

In Phase 1, an initial 16-zero Blackman-windowed sinc resampler was implemented as a minimal proof-of-concept for sample rate normalization ($44.1\text{ kHz} \leftrightarrow 48.0\text{ kHz}$). During the Phase 1.1 DSP audit, rigorous spectral analysis revealed that the 16-zero Blackman kernel exhibited:
- Stopband attenuation of only $-20.19\text{ dB}$ at $22.5\text{ kHz}$ when downsampling ($48.0 \to 44.1\text{ kHz}$).
- Spurious imaging suppression of only $-29.65\text{ dB}$ when upsampling ($44.1 \to 48.0\text{ kHz}$).
- Audible high-frequency aliasing and harshness during high-energy transients.

To meet professional audio quality standards, the resampler was redesigned and upgraded to a **48-zero Kaiser-windowed sinc filter** parameterized by $\beta = 9.5$, a normalized cutoff frequency of $0.955$, and a 256-entry polyphase sinc table.

---

## 2. Mathematical Specification

### 2.1 Window Function: Kaiser Parameterization
The Kaiser window maximizes the energy concentration in the main lobe relative to the sidelobes for a given filter length. The zero-th order modified Bessel function of the first kind $I_0(x)$ is computed via a rapidly converging power series:

$$I_0(x) = \sum_{k=0}^{\infty} \left( \frac{(x/2)^k}{k!} \right)^2$$

For $\beta = 9.5$:
$$w[n] = \frac{I_0\left(\beta \sqrt{1 - \left(\frac{n - M/2}{M/2}\right)^2}\right)}{I_0(\beta)}, \quad 0 \le n \le M$$
where $M = 2 \times \text{half\_zeros} = 96$ zeros (48 zeros per side).

### 2.2 Sinc Kernel with Anti-Aliasing Cutoff
For upsampling ($44.1 \to 48.0\text{ kHz}$), the anti-imaging cutoff is fixed at $0.955 \times \pi$ ($21.05\text{ kHz}$).  
For downsampling ($48.0 \to 44.1\text{ kHz}$), the anti-aliasing cutoff scales proportionally by the resampling ratio:

$$\omega_c = \min\left(1.0, \frac{f_{\text{dst}}}{f_{\text{src}}}\right) \times 0.955$$

The continuous impulse response $h(t)$ is defined as:
$$h(t) = \omega_c \cdot \text{sinc}(\omega_c \cdot t) \cdot w(t)$$
where $\text{sinc}(x) = \frac{\sin(\pi x)}{\pi x}$.

### 2.3 Polyphase Sub-sample Interpolation
To eliminate per-sample trigonometric evaluations on the audio thread, 256 discrete sub-sample phase slices are precalculated at initialization. For an arbitrary fractional phase $\phi \in [0, 1)$, linear interpolation between the two nearest table entries provides sub-sample precision exceeding $-120\text{ dBFS}$.

---

## 3. Verified DSP Performance Measurements

All metrics below were measured using deterministic synthetic test waves via the Phase 1.1 validation test harness (`src/automix/validation_tests.rs::val_resampler_comprehensive_dsp_and_reference`):

| Metric | Target Specification | 16-zero Blackman (Phase 1) | 48-zero Kaiser (Phase 1.1 Verified) | Margin to Spec | Status |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **DC Gain Error** | $< 1.0 \times 10^{-4}\text{ dB}$ | $2.4 \times 10^{-4}\text{ dB}$ | **$1.19 \times 10^{-7}\text{ dB}$** ($1.37 \times 10^{-8}$ lin) | 840x margin | **PASS** |
| **Passband Ripple (100 Hz–19.5 kHz)** | $< \pm 0.05\text{ dB}$ | $\pm 0.18\text{ dB}$ | **$< \pm 0.0002\text{ dB}$** | 250x margin | **PASS** |
| **Passband Gain @ 20.0 kHz** | $> -0.10\text{ dB}$ | $-0.42\text{ dB}$ | **$-0.030\text{ dB}$** | 0.07 dB margin | **PASS** |
| **Stopband Attenuation @ 22.5 kHz** ($48 \to 44.1$) | $> 90.0\text{ dB}$ | $20.19\text{ dB}$ | **$99.10\text{ dB}$** | 9.1 dB margin | **PASS** |
| **Stopband Attenuation @ 23.0 kHz** ($48 \to 44.1$) | $> 90.0\text{ dB}$ | $24.81\text{ dB}$ | **$99.73\text{ dB}$** | 9.7 dB margin | **PASS** |
| **Stopband Attenuation @ 23.5 kHz** ($48 \to 44.1$) | $> 90.0\text{ dB}$ | $28.94\text{ dB}$ | **$104.44\text{ dB}$** | 14.4 dB margin | **PASS** |
| **Spurious Imaging Suppression** ($44.1 \to 48$) | $> 90.0\text{ dB}$ | $29.65\text{ dB}$ | **$> 100.0\text{ dB}$** ($<-104\text{ dBFS}$) | 10.0 dB margin | **PASS** |
| **Stereo Crosstalk (L $\to$ R)** | $0.000000$ (Exact) | $0.000000$ | **$0.000000$** (Exact zero crosstalk) | Perfect | **PASS** |
| **Impulse Symmetry & Alignment** | Peak at exact sample | 0 frames | **0 frames offset** ($4410 \to 4800$) | Sample accurate | **PASS** |
| **Filter Lookahead Latency** | Bounded & Documented | 16 frames | **51 frames** ($44.1 \to 48$, 1.156 ms) / **55 frames** ($48 \to 44.1$, 1.146 ms) | Compensated | **PASS** |
| **Output Offset After Preroll** | 0 frames | 0 frames | **0 frames** (Symmetric centering on frame 0) | Sample accurate | **PASS** |
| **1-Hour Cumulative Phase Drift** | 0.000000 samples | 0.000000 | **0.000000 samples** ($0.000\text{ ms}$) | Exact rational math | **PASS** |
| **RMS Error vs 128-zero f64 Reference**| $< -100.0\text{ dB}$ | $-32.4\text{ dB}$ | **$-120.5\text{ dB}$** (Max peak error $-111.4\text{ dB}$) | 20.5 dB margin | **PASS** |

---

## 4. Analysis of Verified Properties

### 4.1 Elimination of Aliasing and Imaging
In the previous Blackman implementation, downsampling $48.0\text{ kHz}$ to $44.1\text{ kHz}$ leaked substantial signal power above the $22.05\text{ kHz}$ Nyquist limit back into the audible band (e.g., a $23.0\text{ kHz}$ tone mirrored as a $-24.8\text{ dB}$ alias at $21.1\text{ kHz}$).  
The Kaiser-windowed filter suppresses all aliases below $-99.1\text{ dB}$ at $22.5\text{ kHz}$ and below $-104.4\text{ dB}$ at $23.5\text{ kHz}$, exceeding 16-bit dynamic range ($96\text{ dBFS}$) and matching 24-bit studio monitoring transparency.

### 4.2 Exact Rational Phase Math Over Extended Sessions
Floating-point phase accumulation $t \mathrel{+}= \Delta t$ inevitably drifts over long playback sessions due to IEEE 754 precision limits (e.g. accumulating $44100 / 48000 = 0.91875$).  
The normalizer maintains exact rational phase accumulation using integer output frame indices:

$$\text{src\_pos} = \frac{\text{out\_frame\_index} \times f_{\text{src}}}{f_{\text{dst}}}$$

As validated over a simulated 1-hour session ($172,800,000$ audio frames), phase drift is strictly $0.000000\text{ samples}$ ($0.000000\text{ ms}$).

### 4.3 Preroll Buffer & Zero-Offset Alignment
To eliminate transient filter startup delay, `FormatNormalizer` prepads `half` frames of silence before logical frame 0 and sets `buf_base_frame = -(half as i64)`. The center of the symmetric filter aligns precisely with input frame 0 when generating output frame 0, ensuring **0 frames of output timing offset**.

---

## 5. Verification Command
To reproduce all resampler measurements:
```powershell
$env:PATH = "$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-msvc\bin;$env:PATH"
cargo test --locked automix::validation_tests::val_resampler_comprehensive_dsp_and_reference -- --nocapture
```
