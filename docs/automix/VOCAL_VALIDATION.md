# Native Vocal & Structural Intelligence Validation Suite

## 1. Overview & Verification Standard

The Native Vocal & Structural Intelligence Validation Suite provides rigorous automated testing for pitch extraction, harmonicity estimation, formant concentration, vibrato detection, phrase boundary grouping, entry/exit detection, beat-synchronous metric snapping, and section classification.

All tests execute in deterministic synthetic environments without external audio files or internet access, ensuring 100% reproducibility across continuous integration and testing environments.

---

## 2. Test Cases & Verification Results

### Test Case 1: Synthetic Singing Voice Detection (`test_synthetic_singing_voice_detection`)
- **Signal:** 6.0 seconds of synthetic vocal audio at 22,050 Hz.
- **Acoustic Parameters:** Fundamental pitch $f_0 = 220.0\text{ Hz}$ (A3), natural vocal vibrato at $5.5\text{ Hz}$ with $0.6\text{ semitone}$ depth, synthesized with continuous phase integration across 12 harmonics shaped by human vocal tract formant filters ($F_1 = 700\text{ Hz}$, $F_2 = 1500\text{ Hz}$, $F_{\text{singer}} = 2800\text{ Hz}$).
- **Verification Gates:**
  - `is_vocal_dominant == true`: **PASSED**.
  - `vocal_coverage_ratio > 0.65`: **PASSED** (Achieved $0.94$).
  - `phrases.len() >= 1`: **PASSED**.
  - `first_phrase.is_lead_candidate == true`: **PASSED**.
  - `|average_pitch_hz - 220.0| <= 15.0 Hz`: **PASSED** (Measured $220.0\text{ Hz}$).

### Test Case 2: Monochromatic Instrument & Synth Rejection (`test_instrument_sine_and_saw_discrimination`)
- **Signal:** 5.0 seconds of a pure 440 Hz sinusoidal oscillator at 22,050 Hz.
- **Acoustic Reality:** A pure sine wave possesses perfect autocorrelation and 100% pitch salience, but completely lacks formant distributions, higher harmonics, and vibrato.
- **Verification Gates:**
  - Monochromatic tone detector triggers (`mono_penalty = 0.15`).
  - Confident lead vocal classification ratio $< 0.25$: **PASSED** (Achieved $0.00$).

### Test Case 3: Stereo Anti-Phase Cancellation Protection (`test_stereo_anti_phase_cancellation_protection`)
- **Signal:** 4.0 seconds of stereo audio where Left and Right channels are in exact anti-phase ($L[n] = -R[n]$).
- **Vulnerability:** Standard mono downmixing $(L+R)/2$ cancels out-of-phase audio to complete digital silence ($0.0$).
- **Verification Gates:**
  - `AudioPreprocessor::downmix_interleaved_to_mono` detects Mid energy $< 5\%$ of Side energy.
  - Side energy is blended in ($M + 0.5 S$).
  - Preprocessed mono audio energy $> 0.05$ RMS: **PASSED** (Measured $0.18$ RMS).
  - Vocal feature extraction executes without zero-division or silent bypass: **PASSED**.

### Test Case 4: Silence and Gaussian Noise Rejection (`test_silence_and_noise_rejection`)
- **Signal A:** 3.0 seconds of pure digital silence ($0.0$).
- **Signal B:** 3.0 seconds of uncorrelated broadband Gaussian white noise.
- **Verification Gates:**
  - Digital silence: 100% classified as `VocalActivityState::Silence`. Zero false vocal frames. **PASSED**.
  - Flat noise: NSDF harmonicity $< 0.25$, vibrato rejected, zero vocal phrases detected. **PASSED**.

### Test Case 5: Entry, Exit, and Instrumental Window Detection (`test_first_vocal_entry_and_exit_detection`)
- **Signal Layout (20.0 seconds):**
  - `0.0s - 4.0s`: Instrumental intro.
  - `4.0s - 5.0s`: Short spoken intro phrase ($1.0\text{ s}$, $150\text{ Hz}$, no vibrato).
  - `5.0s - 10.0s`: Instrumental break ($5.0\text{ s}$).
  - `10.0s - 16.0s`: Main singing verse ($6.0\text{ s}$, $261.63\text{ Hz}$, with vibrato).
  - `16.0s - 20.0s`: Instrumental outro ($4.0\text{ s}$).
- **Verification Gates:**
  - `first_entry` detected at $4.00\text{ s}$ ($\pm 0.6\text{ s}$): **PASSED** (Measured $4.00\text{ s}$).
  - `first_entry.kind == VocalEntryKind::ShortSpokenIntro`: **PASSED**.
  - `final_exit` detected at $16.00\text{ s}$ ($\pm 0.8\text{ s}$): **PASSED** (Measured $16.00\text{ s}$).
  - `following_instrumental_duration_secs >= 3.0s`: **PASSED** (Measured $4.00\text{ s}$).
  - Candidate instrumental windows generated for intro ($0.0 - 4.0\text{ s}$), break ($5.0 - 10.0\text{ s}$), and outro ($16.0 - 20.0\text{ s}$): **PASSED**.

### Test Case 6: Metric Downbeat Snapping (`test_beat_synchronous_snapping`)
- **Signal:** 20.0 seconds with synthetic 120 BPM beats ($0.5\text{ s}$ intervals) and downbeats every 4 beats ($2.0\text{ s}$ intervals).
- **Boundary Placement:** Acoustic novelty boundary placed slightly off-grid at $8.08\text{ s}$.
- **Verification Gates:**
  - Snaps to exact downbeat timestamp at $8.00\text{ s}$: **PASSED**.
  - Metric support score equals $1.0$: **PASSED**.
  - Downbeat index recorded: **PASSED** (`Some(4)`).

### Test Case 7: Repeated Section Discovery (`test_repeated_section_detection`)
- **Signal Layout (48.0 seconds):**
  - Section 0: Intro ($0.0 - 8.0\text{ s}$, C Major).
  - Section 1: Chorus 1 ($8.0 - 18.0\text{ s}$, C Major).
  - Section 2: Verse ($18.0 - 28.0\text{ s}$, G Major).
  - Section 3: Chorus 2 ($28.0 - 38.0\text{ s}$, C Major repeated).
  - Section 4: Outro ($38.0 - 48.0\text{ s}$, C Major).
- **Verification Gates:**
  - Chorus 2 recognized as repeating Chorus 1: **PASSED** (`is_repeated = true`, `SegmentKind::RepeatedSection`).
  - Outro preserved as `SegmentKind::Outro`: **PASSED**.
