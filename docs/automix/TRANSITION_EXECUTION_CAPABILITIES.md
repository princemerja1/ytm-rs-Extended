# Transition Execution Capabilities & Style Taxonomy

## 1. Capability Taxonomy & Architectural Separation

YTM-RS Extended maintains a strict, explicit separation between **currently executable transition styles** (supported by the Phase 1–5 baseline audio engine) and **advisory future transition styles** (designed for future implementation phases).

Under no circumstances may an advisory transition style be armed on the real-time audio executor prior to the completion of its corresponding DSP engine.

```mermaid
flowchart TD
    subgraph Phase1_5 ["Currently Executable (Phase 1–5 Engine)"]
        S1["GaplessHandoff"]
        S2["ShortSmoothFade"]
        S3["EnergyAlignedFade"]
        S4["BeatAlignedBlend"]
        S5["DownbeatAlignedBlend"]
        S6["PhraseAlignedBlend"]
        S7["VocalAwareHandoff"]
        S8["InstrumentalBedBlend"]
    end

    subgraph Phase7_10 ["Advisory Future Styles (Unimplemented DSP)"]
        F1["TempoSynchronizedTransition (Phase 7: Time-Stretch DSP)"]
        F2["BassSwapTransition (Phase 8: Dynamic EQ / Crossover)"]
        F3["FilterAssistedTransition (Phase 8: High/Low Pass Filters)"]
        F4["EchoAssistedExit (Phase 8: Delay / Reverb Tails)"]
        F5["StemSeparatedVocalTransition (Phase 10: Deep Separation)"]
    end

    ExecutionGate{"ExecutionCapabilities Gate"}
    Phase1_5 -->|Passes baseline check| ExecutionGate
    ExecutionGate -->|ARMED| Mixer["DualDeckMixer (RT Audio Thread)"]
    Phase7_10 -->|Blocked by gate| Advisory["Logged as Advisory Diagnostics Only"]
```

---

## 2. Style Taxonomy Table

| Transition Style | Description | Required Capabilities | Currently Executable? | Target Phase |
| :--- | :--- | :--- | :---: | :---: |
| **`GaplessHandoff`** | Instant cut / micro-ramp ($\approx 10\text{ ms}$) for buffer starvation, cold endings, or severe clashes (evaluated on merit in Phase 6.2) | `GAIN_CROSSFADE` | **YES** | Phase 1 |
| **`ShortSmoothFade`** | Quick smoothed crossfade ($0.20 - 2.5\text{ s}$, including Phase 6.2 sub-second $0.45\text{ s}/0.85\text{ s}$ fades) | `GAIN_CROSSFADE`, `VARIABLE_DURATION` | **YES** | Phase 1 |
| **`EnergyAlignedFade`** | Fade anchored to an energy drop in outgoing track | `GAIN_CROSSFADE`, `VARIABLE_DURATION` | **YES** | Phase 1 |
| **`BeatAlignedBlend`** | Evidence-gated blend snapped to beat grid markers (`out_start = a_beat - b_first_beat`) | `GAIN_CROSSFADE`, `BEAT_ALIGNMENT` | **YES** | Phase 3 / 6.2 |
| **`DownbeatAlignedBlend`**| Evidence-gated blend snapped to measure/downbeat markers | `GAIN_CROSSFADE`, `BEAT_ALIGNMENT` | **YES** | Phase 3 / 6.2 |
| **`PhraseAlignedBlend`** | Blend aligned to 4-bar or 8-bar musical phrase starts | `GAIN_CROSSFADE`, `BEAT_ALIGNMENT` | **YES** | Phase 3 |
| **`VocalAwareHandoff`** | Transition timed immediately after outgoing vocal decay | `GAIN_CROSSFADE`, `VOCAL_AWARENESS` | **YES** | Phase 4 |
| **`InstrumentalBedBlend`**| Long blend across non-vocal sections | `GAIN_CROSSFADE`, `BEAT_ALIGNMENT`, `VOCAL_AWARENESS` | **YES** | Phase 4 |
| **`TempoSynchronized`** | Time-stretch pitch-preserved tempo correction | `TEMPO_STRETCH` | **NO (Advisory)** | Phase 7 |
| **`BassSwapTransition`**| High/Low-pass crossover swap to prevent sub-bass clash | `BASS_SWAP_EQ` | **NO (Advisory)** | Phase 8 |
| **`FilterAssisted`** | Resonant low-pass / high-pass filter sweep transition | `FILTER_SWEEP` | **NO (Advisory)** | Phase 8 |
| **`EchoAssistedExit`** | Delay / echo freeze tail applied to outgoing track | `ECHO_TAIL` | **NO (Advisory)** | Phase 8 |

---

## 3. Capability Bitflags (`ExecutionCapabilities`)

```rust
pub struct ExecutionCapabilities(u32);

impl ExecutionCapabilities {
    pub const GAIN_CROSSFADE: u32    = 1 << 0; // Phase 1
    pub const VARIABLE_DURATION: u32 = 1 << 1; // Phase 1
    pub const BEAT_ALIGNMENT: u32    = 1 << 2; // Phase 3
    pub const VOCAL_AWARENESS: u32   = 1 << 3; // Phase 4
    pub const TEMPO_STRETCH: u32     = 1 << 4; // Phase 7
    pub const BASS_SWAP_EQ: u32      = 1 << 5; // Phase 8
    pub const FILTER_SWEEP: u32      = 1 << 6; // Phase 8
    pub const ECHO_TAIL: u32         = 1 << 7; // Phase 8

    pub const fn phase1_5_baseline() -> Self {
        Self(Self::GAIN_CROSSFADE | Self::VARIABLE_DURATION | Self::BEAT_ALIGNMENT | Self::VOCAL_AWARENESS)
    }
}
```

### Verification Rule:
A plan is executable if and only if:
```rust
plan.style.is_currently_executable()
    && plan.required_capabilities.is_subset_of(&ExecutionCapabilities::phase1_5_baseline())
```
Any candidate requiring `TEMPO_STRETCH`, `BASS_SWAP_EQ`, `FILTER_SWEEP`, or `ECHO_TAIL` fails the capability check and is rejected from active arming on the Phase 1–5 mixer.
