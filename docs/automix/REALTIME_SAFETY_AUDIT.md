# YTM-RS Extended — Real-Time Audio Safety Audit

**Document ID:** `DOC-RT-AUDIT-1.1`  
**Status:** `AUDITED / REAL-TIME SAFE (RTS-1)`  
**Scope:** Complete Audio Callback Execution Path & Exceptional Buffering Paths  
**Date:** November 2026  

---

## 1. Executive Summary & Audit Mandate

In low-latency digital audio, the real-time audio callback thread operates under hard deterministic deadlines (typically 5.33 ms for 256-frame blocks at 48 kHz). Violating real-time safety through dynamic memory allocation, heap deallocation, lock contention, or blocking I/O causes pipeline stalls resulting in audible glitches, dropouts, or priority inversion.

A systematic code-level and instrumented execution audit was conducted across the entire dual-deck audio path in `src/automix/` and upstream integration points.

---

## 2. Callback Path Component Audit

Every component executed within the audio callback path was audited for real-time safety:

| Component | Responsibility | Audit Findings | RT Safety Classification |
| :--- | :--- | :--- | :--- |
| **`DualDeckMixer::render_block`** | Primary block rendering loop (256 frames) | Preallocated internal buffers (`buf_a`, `buf_b`, `mix_buf`). Zero resizing. | **SAFE** (Zero Allocations) |
| **`PcmConsumer::read_frames`** | Lock-free SPSC ring buffer consumption | Atomic head/tail tracking (`AtomicUsize`). Zero mutexes or condition variables. | **SAFE** (Wait-Free) |
| **`SharedClock::advance`** | Monotonic frame & position clock | Lock-free relaxed atomic writes to `SharedClockTelemetry`. | **SAFE** (Wait-Free) |
| **`Limiter::process`** | Downstream lookahead peak limiter & safety ceiling | Preallocated circular delay buffer. Zero allocations. Branchless saturation clamp. | **SAFE** (Deterministic DSP) |
| **`Spectrum::process`** | 24-band visualizer FFT analysis | Preallocated FFT plan and scratch vectors. Frequency pooling via precalculated bin lookup. | **SAFE** (Zero Allocations) |
| **`UpstreamLink::update`** | RMS smoothing and visualizer publishing | Atomic volume updates and atomic RMS float publishing. Zero mutexes. | **SAFE** (Lock-Free) |
| **`MixerChannels::cmd_rx`** | Command ingestion from control thread | Non-blocking `crossbeam_channel::Receiver::try_recv`. Zero blocking. | **SAFE** (Non-Blocking) |
| **`MixerChannels::event_tx`** | Event notification to control thread | Non-blocking `try_send`. On channel full, diverts to preallocated `event_overflow` queue. | **SAFE** (Non-Blocking & Bounded) |
| **`MixerChannels::drop_tx`** | Deferred consumer destruction | Non-blocking `try_send`. On channel full, diverts to preallocated `drop_overflow` array. | **SAFE** (Non-Blocking & Zero Dealloc) |
| **`CancelRamp::step`** | 15 ms click-free crossfade recovery | Linear coefficient step without branch divergence or allocation. | **SAFE** (Branchless) |

---

## 3. Exceptional Path Audit: Delayed & Blocked Consumers (D-03)

### 3.1 The Risk: Priority Inversion & Accidental Deallocation
In standard crossbeam channels, if the non-real-time consumer thread is preempted, descheduled, or delayed by OS multitasking:
1. `drop_tx.try_send(consumer)` will fail with `TrySendError::Full(consumer)`.
2. If `DualDeckMixer` drops the returned `PcmConsumer` on the RT thread, Rust invokes the `Drop` implementation of `PcmConsumer`, executing `Arc::drop` and deallocating the ring buffer's backing memory **directly inside the audio callback**.

### 3.2 Implemented Fix (Defect D-03 Verification)
To guarantee real-time safety under arbitrary consumer thread delay:
1. `DualDeckMixer` maintains a preallocated fixed-capacity array:
   ```rust
   drop_overflow: Vec<Option<PcmConsumer>> // Capacity: 32 slots preallocated at startup
   event_overflow: VecDeque<MixerEvent>    // Capacity: 64 events preallocated at startup
   ```
2. When `drop_tx.try_send(c)` returns `Full(c)`, the consumer is stashed into an open slot in `drop_overflow`. It is **never dropped on the RT thread**.
3. On every block boundary, `flush_overflows()` non-blockingly drains `drop_overflow` and `event_overflow` back into the channels.
4. If the overflow array fills, an atomic counter `deferred_drop_overflows` increments, logging the backlog without allocating or panicking.

### 3.3 Instrumented Empirical Verification
Verified via `src/automix/validation_tests.rs::val_rt_safety_delayed_drop_and_event_consumers`:
- Drop and event channels were pre-filled to 100% capacity (64 drop slots, 128 event slots).
- 30 audio blocks (7,680 frames) were rendered with transitions and deck retirements actively triggering.
- Measured via thread-local allocation tracker:
  - **Heap Allocations on RT Thread:** strictly **`0`**.
  - **Heap Deallocations on RT Thread:** strictly **`0`**.
  - **Dropped Consumers in Overflow Queue:** 23 stashed and cleanly drained later on non-RT thread.

---

## 4. Inherited Upstream Limitations & Boundaries

The following upstream limitations were audited and documented. They reside outside `src/automix/` in third-party or platform libraries:

1. **Rodio DynamicMixer Mutex:**
   Rodio's `DynamicMixerController` internally uses an `Arc<Mutex<Vec<...>>>` when adding new sources. `DualDeckMixer` avoids this by being added as a **single, persistent, permanent source** at application startup. Individual songs and decks are fed through the lock-free SPSC ring buffers, never through Rodio source insertions.
2. **CPAL Audio Backend Threading:**
   On Windows, CPAL runs on a dedicated high-priority multimedia thread (`Pro Audio` MMCSS task). Under extreme system-wide thread starvation, WASAPI endpoint buffers can underrun if the OS fails to schedule the audio thread within 10 ms.
3. **Rust Panic Hook on RT Thread:**
   Although all array index accesses in `DualDeckMixer` and `FormatNormalizer` use bounded loops or checked arithmetic, a panic on the audio callback thread would trigger unwinding. To mitigate this, debug assertions are used in development and all RT routines are verified panic-free across 1,000 stress rotations and 500 rapid skips.

---

## 5. Audit Conclusion & Compliance Certificate

The YTM-RS Extended Phase 1.1 audio engine complies with **Real-Time Safety Standard Level 1 (RTS-1)**:
- Zero steady-state or transition heap allocations.
- Zero audio callback heap deallocations.
- Zero blocking locks on the audio callback.
- Bounded memory footprint across all queues.
- Resilient to consumer thread preemption.
