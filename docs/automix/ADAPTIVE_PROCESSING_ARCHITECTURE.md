# Adaptive Processing & Progressive Analysis Architecture

## 1. Overview

The YTM-RS Extended Phase 2 analysis engine is designed to adapt dynamically to host hardware resources and playback buffer conditions. Rather than performing an all-or-nothing heavy analysis pass that risks delaying playback transitions or competing with real-time audio threads, the engine utilizes:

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
[Level 2: Rhythmic, Vocal, Structural & Harmonic Characterization (Phase 6.2)]
 ├── Multi-Band Log-Compressed Onset Detection (Normalized HFC + Bin-Balanced Low/Mid/Full Flux)
 ├── Multi-Band Novelty & 50-220 BPM 4×-Horizon Comb Filterbank (Flat-Top Super-Gaussian Prior @ 120 BPM)
 ├── Dan Ellis DP Beat Tracking (±1-Frame Parabolic Refinement + Beatless Intro Inferred Tagging)
 ├── Metric Hypothesis Testing (4/4, 3/4, 6/8, 5/4, 7/8, Unknown)
 ├── Downbeat Phase Alignment (Bass Kick, Chroma Distance & Measure Boundaries)
 ├── Sub-band NSDF Harmonicity (80-800 Hz), Live Per-Frame Formants, Vibrato (4.0-7.5 Hz) & HPF Mid/Side
 ├── Bayesian Vocal Activity Detection, Bounded <=300ms Phrase Bridge & Sustained Main Entry (>=1.5s)
 ├── Beat-Synchronous Self-Similarity, Foote Novelty Snapping & Evidence-Weighted Section Segmentation
 ├── Reference Pitch Tuning Estimation (Parabolic Peak Interpolation, Cents Offset)
 ├── 12-Semitone HPCP Chroma with Harmonic Weighting (1/h) & Tuning Compensation
 ├── 4×-Decimated 1024-pt Bass FFT (~5.38 Hz/bin + Parabolic Sub-Bin) for Sub-Hz Bass Pitch & Clash Detection
 ├── 24-Key Global & Regional Key Estimation (Blended KS + Modern Temperley Profiles)
 ├── Camelot Wheel & Open Key Bidirectional Circular Mapping
 ├── 10-Chord Template Recognition with Temporal Median Smoothing & Per-Frame Bass Confirmation
 ├── Window-Scoped Melodic Pitch Evidence & Interval Consonance Scoring
 ├── Plomp-Levelt Psychoacoustic Roughness & Envelope-Weighted Local Overlap Harmony (85% Local / 15% Global)
 └── Macro/Micro Energy Trajectories, Loudness Delta & Frequency Congestion Evaluation
         │  (All timestamps preserve absolute `source_offset_secs`; `frame_at_time` never clamps out-of-range)
         ▼
[Complete Analysis Publication (Role-Scoped: Incoming 30-60s Intro | Outgoing 30-60s Outro)]
         │
         ▼
[Phase 6.2: Adaptive Intelligent Transition Planner & Progressive Controller]
 ├── Music-Anchored Candidate Generation (Beat/Downbeat Snap, Pre-Vocal Intro, Sub-Second & Intentional Gapless)
 ├── Duration-Independent Multi-Objective Scoring (Rhythm, Phrase, Gain-Weighted Vocals, Local Harmony, Weighted Bass)
 ├── Physical Constraint & Capability Gate (Phase 1-5 Baseline Verification)
 └── Same-Feature-Set Re-Evaluation + Hysteresis (+0.04) + Active/Imminent (<150ms) Protection
```

### 2.1 Explicit Feature Availability & Source Coverage (Phase 6.2)

Missing features and uncovered time ranges are never populated with fake default numbers or silently clamped frames. Feature availability is explicitly exposed via `FeatureAvailability` and `FeatureTimeline::covers_time(t)` / `coverage_ratio(start, end)`:

```rust
pub struct FeatureAvailability {
    pub energy: bool,
    pub spectral: bool,
    pub boundaries: bool,
    pub onsets: bool,
    pub tempo: bool,
    pub chroma: bool,
    pub rhythm: bool,
    pub vocals: bool,
    pub structure: bool,
    pub harmony: bool,
}
```

Consumers check availability bitflags before accessing feature frames, ensuring complete architectural clarity between calculated metrics and unavailable data.

---

## 3. Playback Buffer Starvation Protection (Hysteresis)

The analysis worker communicates with the `PlaybackProtectionMonitor` to prioritize audio rendering over background analysis. When playback ring buffers experience starvation (e.g., slow network download or background system spike), background analysis automatically yields CPU cycles to the decoding thread and audio output.

### 3.1 Adaptive Watermark Scaling
Watermarks adapt dynamically to the configured buffer capacity:
- **Standard Buffers ($\ge 2,000\text{ ms}$)**: Low watermark = $1,000\text{ ms}$; High watermark = $2,000\text{ ms}$.
- **Constrained Buffers ($< 2,000\text{ ms}$)**: Scaled proportionally:
  $$\text{Low Watermark} = \max\left(150\text{ ms}, \frac{\text{Capacity}}{3}\right), \quad \text{High Watermark} = \max\left(\text{Low} + 100\text{ ms}, \frac{2 \times \text{Capacity}}{3}\right)$$

This proportional scaling ensures that systems configured with small ring buffers (e.g. 1000–1500 ms) never experience permanent suspension lockups.

---

## 4. Comprehensive Edge Case Handling

The adaptive architecture has been validated against 9 critical edge conditions:

1. **Buffer Capacities Below Two Seconds**: Validated via `test_playback_protection_capacity_below_two_seconds`. Watermarks scale down proportionally to maintain hysteresis without deadlocking.
2. **Short Tracks ($< 1.0\text{ s}$)**: Validated via `test_short_track_analysis`. Audio buffers shorter than the STFT window size ($N_{\text{fft}} = 1024$) are zero-padded to produce valid feature frames without panic or zero-frame timelines.
3. **End-of-Stream Conditions**: Validated via `test_playback_protection_end_of_stream`. When the playing deck reaches EOS and its buffer drains to zero, `force_unthrottle()` ensures the worker does not starve analysis of the upcoming track.
4. **Paused Playback**: Validated via `test_playback_protection_paused_playback`. When playback is paused, buffer occupancy is static; background analysis proceeds normally without false throttling.
5. **Deadline Expiration During Suspension**: Validated via `test_deadline_expiration_during_suspension`. The worker checks `deadline.is_expired()` inside its 5 ms suspension sleep loop, immediately breaking out to publish Level 1 partial results rather than hanging.
6. **Decoder Failure During Suspension**: Validated via `test_decoder_failure_during_suspension`. If a decoder fails while analysis is suspended, setting the cancellation token immediately causes the worker to exit cleanly.
7. **Cancellation Latency**: Validated via `test_cancellation_during_suspension_bounded_latency`. Worker abort latency from cancellation flag to thread exit is bounded within $\le 25\text{ ms}$.
8. **Recovery After Resource Pressure**: Validated via `test_simulated_playback_starvation_throttling`. Once buffer occupancy climbs back above the high watermark, `should_throttle()` clears and analysis resumes to Level 2 completion.
9. **Inactive or Unavailable Deck Telemetry**: Validated via `test_unavailable_deck_telemetry_fallback`. If deck generation is 0 or metadata is uninitialized, the controller applies safe non-blocking defaults (`force_unthrottle()`) to prevent analysis starvation.
