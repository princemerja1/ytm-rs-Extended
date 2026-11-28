# YTM-RS Extended — Live Playback Diagnostics Reference
## Phase 6.3: Proactive Preparation, Joint Exit/Entry Diagnostics & Isolated Per-Transition Overlap Telemetry

---

## 1. Overview & Architectural Safety

All diagnostics in YTM-RS Extended are designed with strict real-time safety constraints:
1. **Zero Allocations on Audio Thread:** The real-time audio callback thread (`"audio"`) writes only lock-free relaxed atomic counters.
2. **Off-Callback Formatting:** All string formatting, JSON generation, and file I/O execute exclusively on non-real-time control or background analysis worker threads.
3. **Structured & Human-Readable:** Log lines are formatted cleanly so that human listeners and downstream AI assistants can inspect transition mechanics without reverse-engineering internal pointers.

---

## 2. Key Log Signatures & Diagnostic Markers

Every AutoMix transition generates a clear sequence of log entries in `logs/listening-tests/automix_<Mode>_<Timestamp>.log`:

### 1. Track Staging & Feed Submission
```text
INFO ytm_rs::automix::controller: automix: primary timeline ready (gen 1) - lvl Level2
INFO ytm_rs::audio: audio: queued dual-deck generation 2 behind 1 (norm 0.892)
INFO ytm_rs::automix::controller: automix: secondary timeline ready (gen 2) - lvl Level2
```
- **`gen 1` / `gen 2`:** Generation identifiers for outgoing and incoming tracks.
- **`lvl Level2`:** Confirms Level 2 analysis (onsets, beat tracking, downbeats, vocal phrases, keys, harmony) is complete.

---

### 2. Intelligent Transition Arming (`[TRANSITION_ARMED]`)
When both tracks are analyzed and an optimal plan is selected, the controller emits the structured `[TRANSITION_ARMED]` event:
```text
INFO ytm_rs::automix::controller: automix: [TRANSITION_ARMED Mode C] 1->2: style=DownbeatAlignedBlend, dur=7.84s, start_frame=8421000, score=0.88 | reason: Initial intelligent plan armed
```
For Mode B (fixed crossfade baseline):
```text
INFO ytm_rs::automix::controller: automix: [TRANSITION_ARMED Mode B] Fixed crossfade: 1->2, overlap=5000ms, start_frame=8421000, envelope=EqualPower
```
If Level 2 analysis arrives and evaluates alternatives:
```text
INFO ytm_rs::automix::controller: automix: [PLAN_RETAINED] Retaining incumbent plan DownbeatAlignedBlend (score=0.88) - candidate GaplessHandoff (score=0.45) is lower
```
Key fields:
- **`style`:** Selected transition style (e.g., `DownbeatAlignedBlend`, `PhraseAlignedBlend`, `VocalAwareHandoff`, `EnergyAlignedFade`, `ShortSmoothFade`, `GaplessHandoff`).
- **`dur`:** Selected overlap duration in seconds (Phase 6.2 supports $0.01\text{ s}$ intentional `GaplessHandoff`, sub-second $0.45\text{ s}/0.85\text{ s}$ fades, and bar-matched blends up to $16.0\text{ s}$).
- **`start_frame`:** Absolute output clock frame where Deck B will begin fading in and Deck A fading out.
- **`score`:** Multi-objective composite score in $[0.0, 1.0]$.
- **`reason`:** Upgrade/replacement rationale (Phase 6.2 uses same-feature-set incumbent re-evaluation, safety override, unsuitable-incumbent `< 0.50` replacement, and `+0.04` hysteresis) plus top-5 feasible candidate comparison in planner diagnostics.

---

### 3. Transition Execution Lifecycle (`MixerEvent`)
As the output clock progresses, the real-time mixer advances through the transition state machine:
```text
DEBUG ytm_rs::automix::mixer: mixer: transition started (1 -> 2, start_frame=8421000, dur=345744 frames)
DEBUG ytm_rs::automix::mixer: mixer: transition committed to deck B (gen 2, frame=8593872)
INFO  ytm_rs::audio: audio: automix transition committed (generation 2, stream_ms 184000)
DEBUG ytm_rs::automix::mixer: mixer: transition completed (1 -> 2, frame=8766744)
INFO  ytm_rs::audio: audio: automix transition completed (generation 2)
```
- **Transition Started:** Deck B starts audio rendering; dual-deck mixing begins.
- **Transition Committed:** The midpoint is reached; UI queue and now-playing status ownership permanently transfer to Deck B.
- **Transition Completed:** Deck A gain reaches 0.0; Deck A resources are recycled; Deck B is promoted to Deck A.

---

### 4. Periodic Engine Telemetry (`summary_line`)
When `YTM_AUTOMIX_DIAG=1`, the controller emits periodic 2-second status summaries:
```text
INFO ytm_rs::automix::controller: automix: state=Transitioning frame=8512000 A(gen=1 Playing 174200ms occ=148000 ur=0) B(gen=2 FadingIn 3200ms occ=152000 ur=0) tr(start=8421000 commit=8593872 end=8766744 ok=1/1 cancel=0 stale=0) workers=2 shut=false
```
Decoded metrics:
- **`state`:** Engine state (`Idle`, `SingleDeck`, `Ready`, `Armed`, `Transitioning`, `Committed`).
- **`frame`:** Current total output frames rendered since audio device was opened.
- **`A(...)` / `B(...)`:**
  - `gen`: Track generation ID.
  - `state`: Deck state (`Playing`, `FadingIn`, `FadingOut`, `Prepared`, `Empty`).
  - `source_pos_ms`: Current playback position within the audio file.
  - `occ`: Buffer occupancy in frames (~148,000 frames $\approx 3.35\text{ s}$ buffer headroom).
  - `ur`: Underrun count (**must remain 0**).
- **`tr(...)`:**
  - `start / commit / end`: Transition frame anchor points.
  - `sched_ov / last_ov`: Scheduled overlap frames vs actual executed transition overlap frames.
  - `pcm_both / aud_both`: Frames where both decks produced PCM (`both_decks_pcm_frames`) vs **true post-gain non-silent overlap frames** (`both_decks_audible_frames`, requiring both post-gain decks $> -60\text{ dBFS}$).
  - `rms_a / rms_b`: Last post-gain per-deck RMS levels during active mixing.
  - `ok=C/S`: Ratio of completed transitions to started transitions.
  - `cancel`: Cancelled transitions (e.g., due to user seek, track skip, or unready Deck B on early EOS).
  - `stale`: Stale events cleanly rejected by generation guards.

---

## 3. Score Decomposition Breakdown

When evaluating candidate plans, the multi-objective scorer evaluates 8 normalized dimensions ($\sum w_i = 1.000$):

$$\text{Composite Score} = (0.24 \cdot s_{\text{rhythm}} + 0.18 \cdot s_{\text{phrase}} + 0.18 \cdot s_{\text{vocal}} + 0.15 \cdot s_{\text{harm}} + 0.10 \cdot s_{\text{bass}} + 0.05 \cdot s_{\text{energy}} + 0.05 \cdot s_{\text{loudness}} + 0.05 \cdot s_{\text{naturalness}}) \cdot (0.70 + 0.30 \cdot c)$$

| Component | Target Behavior | Typical Value | Defect Symptom if Degraded |
| :--- | :--- | :---: | :--- |
| **`rhythm_score`** | Beat phase alignment ($\le 30\text{ ms}$ error) | $0.80 - 1.00$ | Audible flamenco drumming or double kicks |
| **`phrase_score`** | Measure and 4-bar / 8-bar phrase snapping | $0.75 - 1.00$ | Transition entering mid-phrase or off-measure |
| **`vocal_score`** | Separation of lyrics and vocal phrases | $0.65 - 1.00$ | Two singers singing distinct lyrics simultaneously |
| **`harmonic_score`** | Camelot circular wheel key compatibility | $0.70 - 1.00$ | Melodic dissonance or clashing musical keys |
| **`bass_score`** | Avoidance of semitone/tritone bass fundamental clashes | $0.80 - 1.00$ | Muddy, boomy, or phasing sub-bass |
| **`energy_score`** | Energy trajectory matching during natural drops | $0.75 - 1.00$ | Transitioning during high-energy peak instead of drop |
| **`loudness_score`** | Headroom matching ($\le 3\text{ dB LUFS}$ difference) | $0.85 - 1.00$ | Sudden drop or spike in perceived loudness |
| **`naturalness_score`**| Standard DJ musical durations (4-bar, 2-bar) | $0.80 - 0.98$ | Oddly short or unnaturally dragged-out blend |

---

## 4. Troubleshooting & Anomaly Diagnosis

| Observed Symptom | Diagnostic Log Marker | Root Cause | Verification / Solution |
| :--- | :--- | :--- | :--- |
| **Fixed 5s crossfade executed instead of intelligent blend** | `automix: [Intelligent Plan]` line missing from log | `YTM_AUTOMIX_MODE=fixed` active, or analysis was not ready before transition start | Check launcher mode selection (select Option 3). Verify track had $\ge 12\text{ s}$ prefetch lead. |
| **Transition cancelled unexpectedly** | `TransitionCancelled { reason: Seek }` or `QueueMutated` | User clicked progress bar to seek or modified the upcoming playlist | Expected behavior: seeking or queue editing aborts staged Deck B and recovers cleanly. |
| **Buffer underrun (`ur > 0`)** | `ur=1` in `summary_line` | Network stall or severe CPU contention | Run `monitor-automix-resources.ps1` to check single-core CPU utilization; check network connection. |
| **Transition duration was only 0.01s** | `style=GaplessHandoff, dur=0.01s` | Buffer starved or abrupt song ending detected | Expected safety behavior: emergency instantaneous cut with $10\text{ ms}$ anti-click micro-ramp. |

---

## 5. Phase 6.3 Structured Log Signatures & Isolated Per-Transition Telemetry

Phase 6.3 eliminates cumulative-vs-per-transition ambiguity and numeric missing-data sentinels (`0.0`, `-1.0`) across all developer diagnostics:

- **Proactive Preparation Markers:**
  - `[NEXT_TRACK_DISCOVERED]` / `[PREFETCH_READY] after_gen=... epoch=... (bounded reader, limit preserved)`
  - `[ANALYSIS_SUBMITTED] role=ProactiveIncoming|Outgoing|OutgoingEarlyWindow|Incoming epoch=... deadline=...s`
  - `[ANALYSIS_LEVEL1_READY]` / `[ANALYSIS_LEVEL2_READY]` / `[ANALYSIS_DEADLINE_MISSED]`
  - `[STRUCTURAL_COVERAGE] gen=... cov=...% families=... fps=...`
  - `[INTRO_IMPORTANCE] video_id=... importance=... conf=... lead_silence=...s cands=...`
- **Nonzero Incoming Cueing Markers:**
  - `[SECONDARY_SEEK_REQUESTED] gen=... requested_ms=...`
  - `[SECONDARY_SEEK_ACTUAL] gen=... requested_ms=... actual_ms=...` (or `[SECONDARY_SEEK_TIMEOUT]` followed by clean 0:00 replacement)
  - `[SECONDARY_PCM_READY] gen=... cued_in_ms=... frames=... dur=...s`
- **Joint Plan Decision Marker (`[TRANSITION_ARMED Mode C]`):**
  - Logs `SELECTED_OUTGOING_EXIT`, `SELECTED_INCOMING_ENTRY` + entry kind, `PLANNED_SKIPPED_OUTRO`, `PLANNED_SKIPPED_INTRO`, `PREDICTED_AUDIBLE_OVERLAP`, `FEATURE_CONFIDENCE`, `cov`, `rhythm=[avail=true|false, bpm:unknown|...]` (explicit `"unknown"` / `"none"` when absent), `vocals`, `harm`, `rep=[fam, red, uniq_risk, intro_imp]`, and `PLAN_REPLACEMENT_REASON`.
- **Isolated Per-Transition Completion Summary (`[TRANSITION_COMPLETED]` & `summary_line`):**
  - Each transition carries a monotonic `id` (`transition_id`) with isolated counters reset per transition: `ACTUAL_OUTGOING_EXIT`, `ACTUAL_INCOMING_ENTRY`, `ACTUAL_OVERLAP`, `SIMULTANEOUS_PCM_DURATION`, `PRE_GAIN_NON_SILENT_DURATION`, `POST_GAIN_NON_SILENT_DURATION`, and `pre_rms_a / pre_rms_b` alongside post-gain `rms_a / rms_b`.
