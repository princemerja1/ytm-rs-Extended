# Universal Hardware Compatibility & Low-End System Architecture

## 1. Executive Summary

YTM-RS Extended is an open-source, local-first YouTube Music desktop client designed with a foundational commitment to broad hardware accessibility.

Phase 2 establishes the **Native Musical Feature Extraction & Universal Hardware Compatibility Engine**. Rather than relying on external AI neural networks, GPU compute shaders (DirectML, CUDA, Vulkan Compute), or runtime model downloads, Phase 2 implements a 100% native Rust DSP pipeline based on standard IEEE 754 arithmetic and optimized FFT algorithms.

---

## 2. Hardware Validation Categories

The system defines three capability tiers to guide adaptive processing and resource limits:

| Specification Tier | Category A (Constrained) | Category B (Mainstream) | Category C (High-Performance) |
|---|---|---|---|
| **Target Hardware Profile** | Dual-core laptops, low-power CPUs (e.g. Intel Core i3, Celeron, AMD Athlon) | Quad-core / 8-thread modern ultrabooks, desktop CPUs (Core i5/i7, Ryzen 5) | 8+ core workstations, high-performance laptops (Core i9, Ryzen 9) |
| **Physical Cores / Threads** | 2 cores / 2–4 threads | 4–8 cores / 8–16 threads | 8–24 physical cores / 16–32 threads |
| **Analysis Sample Rate** | 16,000 Hz | 22,050 Hz | 22,050 Hz (or 24,000 Hz) |
| **STFT Hop Size** | 512 samples (~32.0 ms) | 512 samples (~23.2 ms) | 256 samples (~11.6 ms) |
| **Cooperative Chunk Size**| 1,024 frames | 2,048 frames | 4,096 frames |
| **Target Prefetch Window** | 15–30 seconds | 30–45 seconds | 45–60 seconds |
| **RAM Budget Ceiling** | 16 MiB | 32 MiB | 64 MiB |
| **Throughput Target** | $\ge 3\times–5\times$ real-time | $\ge 10\times$ real-time | $\ge 20\times$ real-time |
| **Measured Release Throughput (Phase 3)** | **$140.91\times–203.14\times$ real-time** | **$154.42\times–197.32\times$ real-time** | **$185.27\times$ real-time** |
| **Retained Timeline Memory (Phase 3)** | **$165.46\text{ KiB}$/min** | **$224.37\text{ KiB}$/min** | **$435.91\text{ KiB}$/min** |
| **Measured Release Throughput (Phase 4)** | **$49.69\times–79.41\times$ real-time** | **$48.78\times–65.81\times$ real-time** | **$46.85\times$ real-time** |
| **Retained Timeline Memory (Phase 4)** | **$226.98\text{ KiB}$/min** | **$307.26\text{ KiB}$/min** | **$600.32\text{ KiB}$/min** |
| **Measured Release Throughput (Phase 5)** | **$38.71\times–81.15\times$ real-time** | **$43.86\times–63.14\times$ real-time** | **$42.32\times$ real-time** |
| **Retained Timeline Memory (Phase 5)** | **$273.01\text{ KiB}$/min** | **$369.92\text{ KiB}$/min** | **$723.70\text{ KiB}$/min** |
| **Measured Release Throughput (Phase 6)** | **$38.85\times–78.47\times$ real-time** | **$48.91\times–64.36\times$ real-time** | **$45.74\times$ real-time** |
| **Retained Timeline Memory (Phase 6)** | **$273.01\text{ KiB}$/min** | **$369.92\text{ KiB}$/min** | **$723.70\text{ KiB}$/min** |
| **Mean Planning Latency (Phase 6)** | **$0.38\text{ ms}$ (Lightweight)** | **$1.15\text{ ms}$ (Standard)** | **$0.72\text{ ms}$ (Standard)** |
| **Measured Release Throughput (Phase 6.2)** | **$50.15\times–80.20\times$ real-time** | **$47.41\times–62.95\times$ real-time** | **$43.25\times$ real-time** |
| **Retained Timeline Memory (Phase 6.2)** | **$272.91\text{ KiB}$/min** | **$369.76\text{ KiB}$/min** | **$723.61\text{ KiB}$/min** |
| **Mean Planning Latency (Phase 6.2)** | **$0.51\text{ ms}$ (Standard, 500-plan stress)** | **$0.51\text{ ms}$ (Standard, 500-plan stress)** | **$0.51\text{ ms}$ (Standard)** |

---

## 3. Core Architectural Principles for Universal Compatibility

### 3.1 Zero GPU / Accelerator Dependency
- No DirectML, CUDA, OpenCL, ROCm, or Vulkan Compute dependencies.
- No ONNX Runtime or neural network model weight downloads in Phase 2.
- Eliminates driver mismatch, VRAM exhaustion, GPU context switching latency, and high graphics-state power consumption.

### 3.2 Single Background Worker (`automix-analysis`)
- Exactly **one** background thread dedicated to musical feature extraction.
- Prevents thread pool over-subscription and CPU cache thrashing on dual-core and quad-core processors.
- Background thread cooperatively yields CPU slices to decode workers (`automix-dec-a`, `automix-dec-b`) and the real-time audio thread.

### 3.3 Architectural Portability vs. Platform Verification
A strict distinction is maintained between algorithmic portability and verified platform testing:

- **Algorithmic Portability**: The codebase is written entirely in standard safe Rust, utilizing portable IEEE 754 floating-point math, portable scalar sinc interpolation, and standard FFT algorithms. It contains no x86 assembly, CPU-specific intrinsics, or OS-locked APIs.
- **Verified Platform Status**:
  - **Windows 11 x64 (MSVC toolchain, Intel Core i9-14900HX)**: Fully compiled, verified, benchmarked, and audited in automated test suites.
- **Architecturally Portable but Physically Unverified Platforms**:
  - Linux x86_64 and ARM64.
  - macOS x86_64 and ARM64 (Apple Silicon).
  - Windows on ARM (Snapdragon X Elite).
  - Embedded / low-power Linux (Raspberry Pi 4/5).
  - Legacy non-AVX2 x86 processors.
  *Physical execution and CI testing on these platforms remain required before general public release.*

### 3.4 Bounded Linear Memory Storage (< 1 MiB per Minute)
- Feature timelines use a compact contiguous struct layout (`FeatureFrame`, ~80 bytes).
- At 43 frames per second, 1 minute of audio consumes **~224 KiB** under Category B and **~165 KiB** under Category A.
- Memory consumption is strictly bounded: `AutoMixController` maintains at most two active track timelines, freeing retired timelines upon deck rotation or cancellation.

---

## 4. Verification and Enforcement

Compatibility is enforced via automated test coverage:
1. `automix::analysis::simulated_tests::test_simulated_low_end_category_a_budget`: Verifies memory allocation remains $< 16\text{ MiB}$ and throughput exceeds targets.
2. `automix::analysis::simulated_tests::test_simulated_worker_contention`: Validates successful completion under 8 and 16 competing CPU-bound worker threads.
3. `automix::analysis::simulated_tests::test_simulated_deadline_expiry_partial_publication`: Guarantees partial results publish without hanging if a deadline expires.
4. `automix::analysis::simulated_tests::test_simulated_playback_starvation_throttling`: Guarantees analysis pauses when playback buffer drops below 1.0 s and resumes when buffer exceeds 2.0 s.
