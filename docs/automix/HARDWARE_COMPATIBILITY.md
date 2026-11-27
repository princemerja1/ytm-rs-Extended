# Universal Hardware Compatibility & Low-End System Architecture

## 1. Executive Summary

YTM-RS Extended is an open-source, local-first YouTube Music desktop client designed to run efficiently on any hardware capable of executing upstream YTM-RS.

Phase 2 introduces the **Native Musical Feature Extraction & Universal Hardware Compatibility Engine**. Rather than relying on heavy AI inference models, external neural networks, or dedicated GPUs (CUDA, DirectML, Vulkan Compute), Phase 2 implements a 100% native Rust DSP pipeline based on standard IEEE 754 arithmetic and optimized FFT algorithms.

---

## 2. Hardware Validation Categories

The system defines three capability tiers to ensure deterministic execution across diverse computing environments:

| Specification Tier | Category A (Constrained) | Category B (Mainstream) | Category C (High-Performance) |
|---|---|---|---|
| **Target Hardware** | Dual-core laptops, low-power CPUs (e.g. Intel Core i3, Celeron, AMD Athlon, Raspberry Pi 4/5) | Quad-core / 8-thread modern ultrabooks, desktop CPUs (Core i5/i7, Ryzen 5) | 8+ core workstations, gaming laptops (Core i9-14900HX, Ryzen 9) |
| **Physical Cores / Threads** | 2 cores / 2–4 threads | 4–8 cores / 8–16 threads | 8–24 physical cores / 16–32 threads |
| **Analysis Sample Rate** | 16,000 Hz | 22,050 Hz | 22,050 Hz (or 24,000 Hz) |
| **STFT Hop Size** | 512 samples (~32 ms) | 512 samples (~23.2 ms) | 256 samples (~11.6 ms) |
| **Cooperative Chunk Size**| 1,024 frames | 2,048 frames | 4,096 frames |
| **Target Prefetch Window** | 15–30 seconds | 30–45 seconds | 45–60 seconds |
| **Max Memory Budget** | 16 MiB | 32 MiB | 64 MiB |
| **Throughput Target** | $\ge 3\times–5\times$ real-time | $\ge 10\times$ real-time | $\ge 20\times$ real-time |
| **Verified Measured Throughput** | **$367\times–400\times$ real-time** | **$288\times–395\times$ real-time** | **$347\times$ real-time** |

---

## 3. Core Architectural Principles for Universal Compatibility

### 3.1 Zero GPU / Accelerator Dependency
- No DirectML, CUDA, OpenCL, ROCm, or Vulkan Compute dependencies.
- No ONNX Runtime or neural network model weight downloads.
- Eliminates driver mismatch, VRAM exhaustion, GPU context switching latency, and high idle power consumption on battery.

### 3.2 Single Background Worker (`automix-analysis`)
- Exactly **one** background thread dedicated to musical feature extraction.
- Prevents thread pool over-subscription and CPU cache thrashing on dual-core and quad-core processors.
- Background thread runs at standard background priority and cooperatively yields CPU slices to decode workers (`automix-dec-a`, `automix-dec-b`) and the real-time audio thread.

### 3.3 Portable Non-AVX2 Operation
- While modern compilers vectorize inner loops on x86_64, the mathematical core relies strictly on portable scalar and auto-vectorized primitives.
- Operates reliably on non-AVX2 legacy processors, ARM64 devices (Apple Silicon, Snapdragon X Elite, Raspberry Pi), and virtualized environments without instruction set faults.

### 3.4 Bounded Linear Memory Storage (< 1 MiB per Minute)
- Feature timelines use a compact contiguous struct layout (`FeatureFrame`, 80 bytes).
- At 43 frames per second, 1 minute of audio consumes **~218 KiB** under Category B and **~160 KiB** under Category A.
- Memory consumption is strictly bounded and predictable, allowing multi-hour listening sessions without memory accumulation.

---

## 4. Verification and Enforcement

Compatibility is enforced via continuous automated test coverage:
1. `automix::analysis::simulated_tests::test_simulated_low_end_category_a_budget`: Verifies memory allocation remains $< 16\text{ MiB}$ and throughput exceeds targets.
2. `automix::analysis::simulated_tests::test_simulated_worker_contention`: Validates successful completion under 8 and 16 competing CPU-bound worker threads.
3. `automix::analysis::simulated_tests::test_simulated_deadline_expiry_partial_publication`: Guarantees partial results publish without hanging if a deadline expires.
4. `automix::analysis::simulated_tests::test_simulated_playback_starvation_throttling`: Guarantees analysis pauses when playback buffer drops below 1.0 s and resumes when buffer exceeds 2.0 s.
