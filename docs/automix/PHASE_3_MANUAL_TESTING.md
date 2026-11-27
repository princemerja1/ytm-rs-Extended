# Phase 3 Manual Testing & Verification Protocol

## 1. Objectives

This protocol provides manual verification procedures to validate that Phase 3 rhythmic intelligence operates cleanly without affecting upstream playback, audio thread real-time safety, or GUI responsiveness.

---

## 2. Test Procedures

### Test Case 1: AutoMix Disabled Upstream Baseline
1. Launch YTM-RS with `automix` disabled (default configuration in `src/automix/mod.rs`).
2. Play any standard track from YouTube Music.
3. Verify that CPU usage remains identical to upstream `ytm-rs` ($< 1\%$ CPU).
4. Verify that no analysis threads or memory buffers are spawned.
5. **Expected Result**: Profile H confirmed; 0% CPU and 0 MiB memory overhead.

### Test Case 2: Clean 4/4 Beat Grid Alignment
1. In a test harness, run `RhythmAnalyzer` on a 120.0 BPM 4/4 audio track.
2. Inspect the returned `RhythmAnalysis`:
   - `primary_bpm` must be within $120.0 \pm 1.0\text{ BPM}$.
   - `meter.kind` must be `MeterKind::FourFour`.
   - `downbeats` must occur at exact 2.0-second intervals.
   - `beats` must contain sequential `beat_in_bar` values $1, 2, 3, 4$.
3. **Expected Result**: Perfect metric grid alignment without phase drift.

### Test Case 3: 3/4 Waltz Meter Identification
1. Run `RhythmAnalyzer` on a 130.0 BPM 3/4 audio track.
2. Inspect `meter`:
   - `meter.kind` must be `MeterKind::ThreeFour`.
   - `meter.numerator` must be 3.
   - Downbeat events must occur every 3 beats.
3. **Expected Result**: Correct non-4/4 meter discrimination.

### Test Case 4: Missing Beat Breakdown Interpolation
1. Run `RhythmAnalyzer` on an audio track where beats 16 through 20 are dropped.
2. Inspect `beats`:
   - Beats corresponding to the silent gap must be tagged with `is_inferred: true`.
   - `confidence` on inferred beats must be discounted ($\le 0.60$).
   - Grid continuity must be maintained across the gap.
3. **Expected Result**: No lost beats; inferred beats keep consistent grid timing.

### Test Case 5: Non-Rhythmic Audio Rejection
1. Run `RhythmAnalyzer` on a 10-second file containing pure silence or white noise.
2. Inspect `confidence`:
   - `confidence.is_rhythmic` must be `false`.
   - `confidence.composite()` must return `0.0`.
   - `confidence.rejection_reason` must describe silence or aperiodic signal.
3. **Expected Result**: Engine conservatively rejects non-musical input without crashing or outputting garbage tempi.
