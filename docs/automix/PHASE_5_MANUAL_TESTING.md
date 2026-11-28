# Phase 5 Manual Testing & Verification Runbook

## 1. Objectives

This runbook guides engineers through manual validation of Phase 5 harmonic, melodic, and energy intelligence across varied audio inputs, musical keys, and stress conditions.

---

## 2. Test Procedures

### Test 5.1: Reference Tuning & Microtonal Offsets
1. Generate test sine waves at $440\text{ Hz}$ and $432\text{ Hz}$.
2. Run extraction through `HarmonicAnalyzer`.
3. Verify that $440\text{ Hz}$ reports reference pitch $440.0\text{ Hz} \pm 0.5\text{ Hz}$ and cents deviation $0.0 \pm 1.0\text{ cent}$.
4. Verify that $432\text{ Hz}$ reports reference pitch $432.0\text{ Hz} \pm 0.5\text{ Hz}$ and cents deviation $-31.7 \pm 1.0\text{ cent}$.

### Test 5.2: Harmonic Compatibility Across the Camelot Wheel
1. Feed two tracks in the same key (e.g., C Major $\rightarrow$ C Major, `8B` $\rightarrow$ `8B`).
   - Expected `harmonic_compatibility`: $\ge 0.98$.
2. Feed two tracks in adjacent keys (e.g., C Major $\rightarrow$ G Major, `8B` $\rightarrow$ `9B`).
   - Expected `harmonic_compatibility`: $\ge 0.88$.
3. Feed two tracks in relative keys (e.g., C Major $\rightarrow$ A Minor, `8B` $\rightarrow$ `8A`).
   - Expected `harmonic_compatibility`: $\ge 0.92$.
4. Feed two tracks in clashing keys (e.g., C Major $\rightarrow$ F# Major, `8B` $\rightarrow$ `2B`, tritone).
   - Expected `harmonic_compatibility`: $\le 0.35$.

### Test 5.3: Bass Collision & Dissonance Rejection
1. Overlap Track A and Track B where both tracks have simultaneous sustained bass tones at $55\text{ Hz}$ (A1) and $58.27\text{ Hz}$ (Bb1).
2. Verify that `bass_compatibility` is penalized ($\le 0.10$) and `clash_probability` is high ($\ge 0.85$).
3. Verify that the diagnostic report flags `"Severe low-frequency clash detected"`.

### Test 5.4: Silence and Noise Rejection
1. Ingest 10 seconds of pure digital silence (`0.0f32`).
2. Verify that `global_key` returns `MusicalKey::Unknown`, confidence returns $0.0$, and no panics or division by zero occur.
