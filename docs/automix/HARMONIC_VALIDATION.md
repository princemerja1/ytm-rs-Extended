# Harmonic Validation and Verification Methodology

## 1. Synthetic Validation Suite

The harmonic engine is verified by 7 dedicated automated synthetic unit tests in `src/automix/analysis/harmony/tests.rs`:

1. `test_tuning_deviation_estimation`: Validates parabolic peak interpolation on synthetic 440 Hz and 432 Hz tones, confirming cents deviation within $\pm 1.0\text{ cent}$.
2. `test_camelot_mapping_and_distances`: Validates full 24-key Camelot wheel mapping, clockwise/counter-clockwise circular distance, and adjacent key scoring.
3. `test_global_key_estimation_major_and_minor`: Validates synthetic C Major and A Minor chroma vectors, achieving $r > 0.95$ on natural minor.
4. `test_chord_candidate_recognition`: Validates root and chord quality detection on C Major and A Minor triads.
5. `test_dissonance_and_bass_clash`: Validates that semitone bass clashes drop bass compatibility to $0.05$.
6. `test_pairwise_musical_compatibility`: Validates end-to-end multi-dimensional transition scoring between C Major and G Major timelines.
7. `test_silence_and_noise_rejection`: Validates that digital silence and flat white noise produce `MusicalKey::Unknown` without panics or NaN values.

---

## 2. Concurrency, Memory & Hardware Stress Gates

- **767 passing tests, 0 failures, 48 ignored** across the entire workspace.
- **Zero Clippy warnings** under `cargo clippy --locked --all-targets -- -D warnings`.
- **500-Job Cancellation Stress:** Verified that rapid job submission and cancellation in `AnalysisWorker` runs cleanly without leaks or deadlock.
- **Bounded Memory Footprint:** Verified that `FeatureTimeline` memory per analyzed minute stays between $273\text{ KiB}$ and $724\text{ KiB}$ across all hardware profiles.
