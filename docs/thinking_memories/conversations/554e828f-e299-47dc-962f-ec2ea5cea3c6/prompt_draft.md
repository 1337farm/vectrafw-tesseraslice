# Teamwork Project Prompt — Draft

> Status: Launched
> Goal: Craft prompt → get user approval → delegate to teamwork_preview
> Requested team: Claude Sonnet 5.5 (High)

Utilize the Claude Sonnet 5.5 (High) model. Perform an exhaustive white-box and black-box gap audit of VectraFW (`#![no_std]` multi-core firmware) and TesseraSlice (out-of-core streaming slicer) against all architecture and hardware specification documents, extract architectural patterns and implement clean-room pure Rust optimizations across critical hot paths, and thoroughly exercise TesseraSlice by slicing, exporting, and simulating the standard 3D Benchy boat model within the 16 MB static memory carve-out.

Working directory: /root/code
Integrity mode: demo

## Requirements

### R1. Cross-Document Architecture & Silicon Gap Audit
- Conduct an exhaustive line-by-line audit comparing the codebase against the three specification documents in `/root/code/`:
  1. `Flashforge Adventurer 5M (AD5M Non-Pro) Audited Hardware Reference Report.txt`
  2. `System Architecture Specification_ Bare-Metal Multi-Core Rust Control Stack & Out-of-Core Streaming Slicer (Flashforge Adventurer 5M Target).txt`
  3. `Technical White Paper_ VectraFW & TesseraSlice Control Stack Architecture.txt`
- Identify any subtle unmodeled hardware traits, register bitfields, or missing protocol/slicing features, producing an audited gap analysis report.
- Extract domain logic and implement missing functionality in clean-room, `#![no_std]` pure Rust.

### R2. High-Performance Codebase Optimization & Efficiency
- Profile and optimize critical hot paths across the 7 crates without introducing heap allocations into real-time loops:
  - 4 kHz kinodynamic motion evaluation and Skyhook active damping step loop.
  - Streaming binary STL parser (`BinaryStlStreamParser`), Z-bin tallying, and radix scatter in `IngestVault`.
  - Continuous polygon offset bisector calculations and 3D TPMS Gyroid/Schwarz Diamond infill bead generation.
- Enforce strict memory ceilings: entire out-of-core slicing pipeline must remain within the 16 MB DDR3 swap arena (`0x4500_0000 .. 0x45FF_FFFF`) under large multi-megabyte models.

### R3. End-to-End 3D Benchy Slicing & Kinodynamic Simulation
- Exercise the complete streaming pipeline on the official standard 3D Benchy model (`tests/fixtures/3d_benchy.stl`, ~225,000 triangles, 11 MB):
  - Stream ingestion through the chunk-agnostic parser into rolling 16-layer ECS `SliceWorld` window recycling.
  - Full layer slicing with Arachne variable-width walls ($w \in [0.25, 0.65]\text{ mm}$), 3D TPMS minimal surface infill, continuous $3.5^\circ$ scarf seams, interlocking brick tabs ($\pm 0.04\text{ mm}$), and aero-thermal cooling passes.
  - Export valid Flashforge `.gx` container with $80 \times 60$ RGB565 thumbnail preview and indexed `.vir` packet stream.
  - Execute full closed-loop HIL kinodynamic simulation in `Ad5mVirtualTwin`, verifying post-acceleration structural vibration attenuation $> 20.0\text{ dB}$ under Skyhook active damping.

## Acceptance Criteria

### Gap Audit & Hardware Invariants
- [ ] Comprehensive Gap Audit Report documents 100% specification alignment or documents resolution of any discovered discrepancies.
- [ ] Strict negative hardware constraints remain verified: zero load cells on hotend carriage; under-bed 4-point piezoresistive bridge latch on `!PB4` ($200\text{ g} - 216\text{ g}$); physical microswitches on `!eboard:PA15` (X), `!eboard:PB11` (Y), and `PB15` (Z) with mandatory `Z -> X -> Y` homing sequence; zero StallGuard sensorless homing; 330W PSU ceiling.

### 3D Benchy Execution & Verification
- [ ] `vectra-cli` or a dedicated test successfully streams, slices, and processes the full 11 MB 3D Benchy STL (`tests/fixtures/3d_benchy.stl`) within the 16 MB static memory carve-out without OOM or stack overflow.
- [ ] Valid G-code, Flashforge `.gx` container (with binary preview thumbnail), and indexed `.vir` container are generated for the 3D Benchy.
- [ ] `Ad5mVirtualTwin` simulation executes 3D Benchy trajectory packets, demonstrating $> 20.0\text{ dB}$ resonant vibration attenuation under 4 kHz Skyhook active damping.

### Test Suite & Silicon Build Integrity
- [ ] `cargo test --workspace` passes 100% of tests with 0 errors and 0 compiler warnings.
- [ ] `cargo test -p vectra-core --test klipper_parity_test` passes all 8 parity assertions.
- [ ] `bash scripts/build-bare-metal.sh` compiles clean release binaries for Cortex-M4F Mainboard (`mainboard-firmware.bin`), Toolhead (`toolhead-firmware.bin`), and Host ARMv7-A with validated vector tables.
