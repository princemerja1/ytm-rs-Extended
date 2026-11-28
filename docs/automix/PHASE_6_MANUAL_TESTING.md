# Phase 6 Transition Planner Manual Testing & Diagnostics Guide

## 1. Inspection Diagnostics via `PlannerDiagnostics`

The `PlannerDiagnostics` module (`src/automix/planner/diagnostics.rs`) provides formatted reporting for inspecting transition candidates and chosen plans.

### Single-Line Summary Format:
```
[AutoMix Plan] ID=9 Style=DownbeatAlignedBlend Dur=3.75s (EqualPower) Clock=4465125 Score=0.97 (Conf=1.00) Regime=I->I Rationale=DownbeatAlignedBlend: dur=3.8s, score=0.97
```

### Detailed Inspection Report Format:
```
=== AUTO MIX TRANSITION PLAN DIAGNOSTICS ===
Plan ID: PlanId(9) | Status: Ready
Style: DownbeatAlignedBlend (Executable: true)
Vocal Regime: Instrumental -> Instrumental
Overlap Duration: 3.75 seconds (EqualPower envelope)
Outgoing Source: 101.25s -> 105.00s
Incoming Source: 0.00s -> 3.75s
Output Clock: frame 4465125 for 165375 frames
Alignment: Beat error: 0.000s, Downbeat error: 0.000s, Cumulative drift: 0.00 beats, BPM delta: 0.0
Scores: Rhythm=1.00, Phrase=1.00, Vocal=1.00, Harm=0.79, Bass=0.90, Energy=1.00, Natural=0.98
Composite Score: 0.97 (Confidence: 1.00)
Rationale: DownbeatAlignedBlend: dur=3.8s, vocal_regime=InstrumentalToInstrumental, score=0.97
============================================
```

---

## 2. Interactive CLI & Log Inspection

When running the application with `RUST_LOG=info` or `log_diagnostics = true` in `DevConfig`:

1. **Arming Notice**:
   When Deck B is staged and an intelligent plan is armed, the controller logs:
   ```
   [automix::controller] Armed intelligent transition plan: DownbeatAlignedBlend, overlap: 3.75s, score: 0.97
   ```
2. **Transition Trigger Notice**:
   When the output audio frame clock hits `start_frame`:
   ```
   [automix::mixer] TransitionStarted { out_generation: 1, in_generation: 2, at_frame: 4465125 }
   ```
3. **Commit & Complete Notices**:
   At the overlap midpoint (`commit_frame`):
   ```
   [automix::controller] TransitionCommitted { generation: 2, duration_ms: 3750 }
   ```
   At the transition end (`end_frame`):
   ```
   [automix::controller] TransitionCompleted { generation: 2 }
   ```

---

## 3. Scenario Reproduction Procedures

To verify specific transition behaviors:
1. **Beat-Matched Electronic**: Queue two 128 BPM electronic tracks. Verify that `DownbeatAlignedBlend` or `PhraseAlignedBlend` with 4-bar or 8-bar duration is chosen.
2. **Pop Vocal Collision**: Queue a track with vocals extending to the final second followed by a track with an immediate vocal entry. Verify that `ShortSmoothFade` or `VocalAwareHandoff` ($\le 2.0\text{s}$) is chosen to prevent simultaneous singing.
3. **Abrupt Cut / Track with Silence**: Queue a track that ends abruptly or with digital silence. Verify that the transition triggers before the silence starts.
