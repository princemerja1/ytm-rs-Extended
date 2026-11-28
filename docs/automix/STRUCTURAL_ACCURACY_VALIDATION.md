# YTM-RS Extended — Structural Accuracy & Analysis Coverage Validation (`STRUCTURAL_ACCURACY_VALIDATION.md`)
## Phase 6.2 Source Coverage, Outro Window Analysis, Silence Trimming & Honest Structural Confidence

---

## 1. Defects Identified and Repaired

### 1.1 Long-Track Outro Blindness & `[0..240s]` Full-Track Decode (`controller.rs`)
- **Prior Bug:** `spawn_analysis_feeder` decoded up to 240 seconds from the start of every track (`~92 MiB` temporary PCM), silently missing the true outro of every song longer than 4 minutes. Even worse, when Deck B was promoted to Deck A upon `TransitionCompleted`, Deck A only retained its incoming-intro timeline and never analyzed its own outro for the subsequent transition.
- **Fix:**
  - Replaced `spawn_analysis_feeder` with a role-aware bounded feeder (`FeederRole::Incoming` vs `FeederRole::Outgoing`):
    - **`FeederRole::Incoming`:** Decodes only the opening `30–60 s` (`source_offset_secs = 0.0`), keeping temporary PCM bounded (`~10–21 MiB` raw stereo before mono downmix).
    - **`FeederRole::Outgoing`:** Targets the ending `30–60 s` of the track using `try_seek` when supported by the container/decoder, or a bounded rolling `VecDeque` window (capped at `420 s` scan horizon) when seeking is unavailable, recording the exact `source_offset_secs` of the first retained sample.
  - On `TransitionCompleted`, when Deck B promotes to Deck A, the controller automatically schedules an `FeederRole::Outgoing` outro analysis job for the newly promoted track if its current timeline does not cover the track's tail.

### 1.2 Explicit Source Coverage & Elimination of Silent Timestamp Clamping (`timeline.rs`)
- **Prior Bug:** `FeatureTimeline` assumed every analysis started at `0.0 s`, and `frame_at_time(t)` / `frame_slice(start, end)` silently clamped out-of-range timestamps to the nearest boundary frame. Querying an outro at `250 s` on a `[0..30s]` timeline silently returned frame data from `t = 30 s` as if it were the outro!
- **Fix:**
  - Added `source_offset_secs: f32`, `source_duration_secs: Option<f32>`, `set_coverage(...)`, `analyzed_start_secs()`, `analyzed_end_secs()`, `covers_time(t)`, and `coverage_ratio(start, end)` to `FeatureTimeline`.
  - `frame_at_time(t)` now returns `None` whenever `t` falls outside `[analyzed_start_secs - hop, analyzed_end_secs + hop]`, and `frame_slice` returns an empty slice when non-overlapping.
  - All downstream feature generators (frames, onsets, beats, downbeats, phrases, vocal phrases, structural segments, chords, regional keys, melodies, bass notes) emit absolute source-track timestamps incorporating `source_offset_secs`.

### 1.3 Honest Structural Confidence & Silence/Cold-Ending Trimming (`structure/segments.rs`, `planner/windows.rs`)
- **Prior Bug:** `segments.rs` assumed `[0..duration]` starting at `0.0 s` and assigned a hardcoded `confidence = 0.85` to every segment regardless of evidence strength. In addition, `WindowFinder` ignored trailing `SegmentKind::Silence` when `EnergyBoundaries` was absent, allowing transitions to anchor over dead silence.
- **Fix:**
  - `segments.rs`: Anchored segment boundaries to `[analyzed_start_secs, analyzed_end_secs]` and computed evidence-based confidence from frame count, local energy/novelty contrast, and beat-grid support instead of hardcoded `0.85`.
  - `windows.rs`: Added `WindowFinder::effective_outgoing_end` trimming trailing silence detected by either `EnergyBoundaries::silence_out_secs` or trailing `SegmentKind::Silence` segments so transitions complete before dead air.

---

## 2. Automated Verification Matrix (`PASS`)

| Test Case | What Is Verified | Status |
|---|---|---|
| `test_6_2_01_analysis_source_coverage_and_offset_timestamps` | Full `AnalysisWorker::analyze_sync` on a 16 s outro slice with `source_offset_secs = 224.0`, `source_duration_secs = Some(240.0)` | `analyzed_start_secs == 224.0`, `analyzed_end_secs ≈ 240.0`, `frame_at_time(10.0).is_none()`, `frame_at_time(230.0).is_some()`, all beats/downbeats/chords/bass notes carry timestamps $\ge 223.9\text{ s}$ | **PASS** |
| `test_6_2_02_missing_feature_coverage_does_not_inflate_scores` | Querying `[180..186s]` on `[0..20s]` timeline across vocal, alignment, and harmonic scorers | Zero silent clamping; vocal returns `Ambiguous` (`conf < 0.20`), alignment returns `rhythm_confidence < 0.10`, harmony returns `coverage < 0.10` | **PASS** |
| `test_planner_cold_ending_and_silence` | Track with trailing `SegmentKind::Silence` `[95..100s]` | `effective_outgoing_end` trims silence; transition ends $\le 95.5\text{ s}$ | **PASS** |
| Phase 4 `structure::tests` (4 tests) | Self-similarity, Foote novelty, boundary snapping, repetition without intro/outro corruption | All structural tests pass with offset-aware boundaries and evidence-based confidence | **PASS** |

---

## 3. Limitations

- Non-seekable live streams exceeding 420 s cap the rolling outro buffer scan to avoid excessive background decoding overhead; if the stream cannot seek and exceeds 420 s, the controller relies on available Level 1/2 evidence and honest low-coverage confidence without fabricating outro features.
- Structural section semantics (`Outro`, `Intro`, `Breakdown`) remain heuristic native DSP estimates without neural structure models; subjective phrasing quality on real tracks requires manual Phase 6.2 re-testing.
