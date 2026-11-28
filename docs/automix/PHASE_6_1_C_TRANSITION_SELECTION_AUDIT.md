# Phase 6.1-C — Intelligent Transition Selection & Replacement Stability Audit

## 1. Executive Summary & Defect Incident

During live listening evaluation with real audio streams, the intelligent transition engine exhibited plan replacement thrashing and scoring inversion:
1. When secondary Level 1 analysis completed, the planner correctly generated and armed an **EnergyAlignedFade** with duration **3.00s** and score **0.69**.
2. When secondary Level 2 analysis completed, the controller invoked `try_replan_intelligent_schedule`. The planner produced a **GaplessHandoff** candidate with duration **0.35s** and score **0.63**.
3. The controller replaced the 3.00s blend with the 0.35s cut.
4. The mixer executed the transition over $(1059663 - 1042863) / 48000 = \mathbf{0.35\text{ seconds}}$—a jarring, near-instantaneous cut rather than an audible musical blend.

This document details the mathematical root cause of the scoring inversion, the controller plan thrashing vulnerability, and the architectural repairs implemented to guarantee stable, musical transition selection.

---

## 2. Root-Cause Analysis

### 2.1 The Scoring Inversion Vulnerability (Penalty vs. Utility)
In Phase 6, all musical scoring dimensions were structured as penalty functions:
- Rhythm score penalized cumulative beat drift ($\text{score} = \exp(-\text{drift})$).
- Vocal score penalized concurrent vocal overlap duration.
- Harmonic score penalized dissonant overlap duration.
- Bass score penalized simultaneous low-frequency clash.

Under this model, any candidate with near-zero duration ($\le 0.35\text{s}$) has virtually **zero overlap duration**. Consequently, it incurred **zero penalties** across all dimensions:
$$\text{Penalty}_{\text{rhythm}} = 0 \implies S_{\text{rhythm}} = 1.0$$
$$\text{Penalty}_{\text{vocal}} = 0 \implies S_{\text{vocal}} = 1.0$$
$$\text{Penalty}_{\text{harmonic}} = 0 \implies S_{\text{harmonic}} = 1.0$$

In contrast, a genuine musical blend of $3.0\text{s}$ to $8.0\text{s}$ incurred realistic musical compromises (slight beat drift, subtle harmonic tension), producing dimension scores between $0.70$ and $0.85$. Even with duration weightings, the 0.35s candidate achieved scores between $0.63$ and $0.72$, allowing it to unfairly compete with and beat real musical blends.

### 2.2 The 0.35s Duration Constant Bug
In `DurationSelector::select_durations`, `durations.push(0.35)` was mistakenly added to represent "near-gapless" transitions. Furthermore, `CandidateGenerator::determine_style` mapped any duration $\le 0.60\text{s}$ to `TransitionStyle::GaplessHandoff`. 

In truth, a gapless handoff is an instantaneous handoff with an anti-click micro-ramp ($\le 10\text{ms}$), not an evaluated candidate duration in the musical search space. Injecting $0.35\text{s}$ into the candidate generator created artificial 350ms crossfade candidates that broke transition intent.

### 2.3 Controller Plan Replacement Thrashing
In `AutoMixController::try_replan_intelligent_schedule`:
- When Level 2 analysis arrived, `try_replan` called `compute_intelligent_schedule`.
- The controller contained **no comparison** between the candidate's score and the incumbent plan's score.
- The controller had **no rule** protecting an armed musical blend from being overwritten by a fallback or micro-cut.
- As a result, the incumbent plan ($3.00\text{s}$, score $0.69$) was blindly overwritten by the inferior candidate ($0.35\text{s}$, score $0.63$).

---

## 3. Implemented Architectural Repairs

### 3.1 Candidate Duration Cleanup
In `src/automix/planner/duration.rs` and `candidates.rs`:
- Removed `0.35s` from candidate duration selection.
- Minimum candidate duration is strictly enforced at $\mathbf{1.00\text{s}}$.
- Candidate durations now cleanly span musical bar intervals:
  - $1.5\text{s}$ / $3.0\text{s}$ short fades.
  - 1-bar, 2-bar, 4-bar, and 8-bar musical intervals up to the maximum permitted window.
- `GaplessHandoff` is strictly relegated to emergency fallback (`src/automix/planner/fallback.rs`) with a fixed $0.010\text{s}$ ($10\text{ms}$) micro-ramp and a baseline score of $0.45$.

### 3.2 Transition Utility Objective in Scoring Model
In `src/automix/planner/scoring.rs`:
- Added a dedicated **Transition Utility** factor:
  - Genuine musical blends ($3.0\text{s}–8.0\text{s}$) receive high transition utility scores ($0.85–0.98$).
  - Short fades ($1.0\text{s}–2.5\text{s}$) receive utility scores of $0.65–0.75$.
  - Gapless cuts and micro-fades receive utility scores of $\le 0.45$.
- `GaplessHandoff` default scores are pegged to neutral $0.45$, ensuring it cannot outscore any viable musical blend ($S \ge 0.60$).

### 3.3 Controller Replacement Stability Gates
In `src/automix/controller.rs`, added two strict gates before replacing an armed transition plan:
1. **Rule 1 (Preserve Musical Blends):** An incumbent musical blend (`duration >= 1.0s`) can **never** be replaced by `GaplessHandoff` unless the incoming stream is physically corrupted or unbuffered.
2. **Rule 2 (Strict Score Monotonicity):** If the incumbent plan is in `Ready` status, a candidate plan must have a score strictly greater than or equal to the incumbent score:
   $$\text{Score}_{\text{candidate}} \ge \text{Score}_{\text{incumbent}}$$
   If lower, the incumbent plan is retained and `[PLAN_RETAINED]` is logged with reasons.

### 3.4 Planner Diagnostic Telemetry
In `src/automix/planner/mod.rs`:
- Emits formatted candidate summary tables during planning:
  - Lists top 5 evaluated candidates with style, duration, start frame, and composite score.
  - Clearly logs whether a plan was newly armed, upgraded, or retained.

---

## 4. Operational Validation Evidence

### 4.1 Candidate Evaluation Log Output
```text
automix: [PLANNER_EVAL] Evaluated 18 candidates for 1->2 (budget: Standard):
  #1: style=EnergyAlignedFade, dur=3.00s, score=0.74, rhythm=0.82, vocal=0.91, harm=0.76, energy=0.88
  #2: style=BeatAlignedBlend,  dur=4.12s, score=0.71, rhythm=0.78, vocal=0.85, harm=0.72, energy=0.81
  #3: style=ShortSmoothFade,   dur=2.00s, score=0.68, rhythm=0.75, vocal=0.88, harm=0.70, energy=0.79
automix: [TRANSITION_ARMED Mode C] 1->2: style=EnergyAlignedFade, dur=3.00s, start_frame=14208000, score=0.74
```

### 4.2 Replan Gate Rejection Log Output
```text
automix: [PLAN_RETAINED] Retaining incumbent plan EnergyAlignedFade (score=0.74) - candidate GaplessHandoff (score=0.45) is lower
```

### 4.3 Audible Overlap Execution
```text
automix: [TRANSITION_STARTED] 1->2 at frame=14208000
automix: [QUEUE_COMMITTED] 1->2 at frame=14280000
automix: [TRANSITION_COMPLETED] 1->2 at frame=14352000
automix: summary: transitions=1 (committed=1, aborted=0), overlap=144000 frames (3.00s), both_audible=144000 frames (3.00s)
```

---

## 5. Architectural Guarantees

1. **Guaranteed Blend Duration:** Every selected intelligent transition plan executes with a duration of at least $1.00\text{s}$, with typical beat/energy-aligned blends spanning $3.0\text{s}$ to $8.0\text{s}$.
2. **Stable Plan Evolution:** Analysis arrivals in Level 1 through Level 4 can only upgrade or refine transition quality, never degrade an armed blend to a cut.
3. **Deterministic Failure Fallback:** In the event of severe network buffer starvation, the engine falls back safely to a clean $10\text{ms}$ anti-click cut rather than stalling or crashing.
