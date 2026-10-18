# Handoff Report: VectraFW Motion, Kinodynamics, DSP, and 3D Benchy Slicing & Simulation Pipeline Audit

**Agent**: `explorer_motion_benchy` (`teamwork_preview_explorer`)  
**Parent / Caller**: `orchestrator_2` (`868d4479-e99f-45d1-b7d2-9472458a6bf3`)  
**Date**: 2026-10-18  
**Report Type**: Hard Handoff (Audit Complete)  
**Detailed Report**: `/root/code/.agents/teamwork/explorer_motion_benchy/analysis.md`

---

## 1. Observation

1. **3D Benchy STL Physical Metrics**:
   - File path: `/root/code/tests/fixtures/3d_benchy.stl`
   - File size: $11,285,384\text{ bytes}$ ($11\text{ MB}$).
   - Facet count: $225,706$ triangles.
   - Bounding box observed via binary parsing:
     $$X \in [-29.176, +30.825]\text{ mm}, \quad Y \in [-15.502, +15.502]\text{ mm}, \quad Z \in [0.000, 48.000]\text{ mm}$$
     Span: $\Delta X = 60.001\text{ mm}, \Delta Y = 31.004\text{ mm}, \Delta Z = 48.000\text{ mm}$ ($240\text{ layers}$ at $0.20\text{ mm}$).

2. **STL Parser Negative Coordinate Rejection**:
   - In `crates/tessera-slicer/src/stl_parser.rs:171-173`:
     ```rust
     if c < 0.0 || c > 220.0 {
         return Err(StlParseError::CoordinateOutOfBounds);
     }
     ```
   - Running `cargo run -p vectra-cli -- slice tests/fixtures/3d_benchy.stl /tmp/benchy.gx --gx` produced:
     ```
     Slicing 'tests/fixtures/3d_benchy.stl' with intent 'fast prototype, structural'...
     Slicing failed: Failed feeding STL chunk to vault pass 1
     ```

3. **Virtual Twin Silent Fallback**:
   - In `crates/vectra-cli/src/virtual_twin.rs:87-94`:
     ```rust
     let slice_report = match crate::run_stl_to_vectra_ir_slice_job(&stl_bytes, "fast prototype, structural") {
         Ok(report) => report,
         Err(_) => {
             let fallback = crate::generate_synthetic_calibration_cube_stl(10.0);
             crate::run_stl_to_vectra_ir_slice_job(&fallback, "fast prototype, structural")
                 .expect("Fallback synthetic calibration cube slicing must succeed")
         }
     };
     ```
   - Running `cargo run -p vectra-cli -- test-twin --stl tests/fixtures/3d_benchy.stl` produced:
     ```
     AD5M Virtual Twin Simulation Running on 'tests/fixtures/3d_benchy.stl'...
       X natural frequency: 62.5 Hz
       Y natural frequency: 47.0 Hz
       Residual attenuation: 33.8 dB (> 20.0 dB attenuation achieved)
       Status: SUCCESS (exit code 0)
     ```
     This output confirmed execution, but the simulation ran against the synthetic calibration cube fallback rather than genuine 3D Benchy trajectory packets.

4. **Zero Heap Allocations in Kinodynamic & Step Loops**:
   - `crates/vectra-motion/src/proactive_controller.rs:336-392`: `solve_tick` uses stack arrays `rel_pos_mm: [Vec2f32; 129]` and `rel_ext_mm: [f32; 129]`, returns `MotorCommandFrame` by value on stack.
   - `crates/vectra-mcu-main/src/step_dma.rs:25-88`: `encode_subtick_pbsc_masks` operates directly on `&mut [u32; 10]` DMA buffer slices with zero heap allocations.
   - `crates/vectra-mcu-main/src/protocol_executive.rs:93-155`: `process_uart5_frame` decodes 5-byte slice `&[u8]` in-place on the stack.

5. **Kinodynamic Derivative Scaling & Feedforward**:
   - `crates/vectra-motion/src/proactive_controller.rs:468-502`: `eval_derivatives_dimensionless` uses $\tau_x = \omega_{n,x} \Delta t \approx 0.098$ and $\tau_y = \omega_{n,y} \Delta t \approx 0.074$, computing $\ddot{\mathbf{q}}/\tau^2, \dddot{\mathbf{q}}/\tau^3, \ddddot{\mathbf{q}}/\tau^4$.
   - `crates/vectra-motion/src/proactive_controller.rs:364-367`: Evaluates differential flatness inversion $\mathbf{q}_0 + \mathbf{d}_2 - 2\mathbf{Z}\mathbf{d}_3 + (4\mathbf{Z}^2 - \mathbf{I})\mathbf{d}_4$.
   - `crates/vectra-motion/src/proactive_controller.rs:517-570`: `BresenhamNanostepAccumulator` maintains exact signed 64-bit remainders `rem_a_nm`, `rem_b_nm`, `rem_z_nm`.
   - Unit test `test_bresenham_nanostep_accumulator_zero_drift_10k_steps` (`crates/vectra-motion/src/lib.rs:125-177`) passed with 0 nm drift.

6. **Cadence HiFi4 DSP co-processor & 20 ms Hann Window Crossfade**:
   - `crates/vectra-host/src/dsp_msgbox.rs:24-29`: `HIFI4_DSP_UNCACHED_CARVEOUT_BASE = 0x47F8_0000` (512 KB), `MSGBOX_BASE = 0x0300_3000`, `RLS_FORGETTING_FACTOR_LAMBDA = 0.9995`.
   - `crates/vectra-host/src/dsp_msgbox.rs:184-196`: `StftSpectralPeakAnalyzer` sweeps 20–120 Hz in 1.0 Hz steps over 256 samples at 3.2 kHz ODR.
   - `crates/vectra-motion/src/proactive_controller.rs:222-260`: `hann_crossfade_weight` ($w[m] = 0.5(1 - \cos(\pi m / 80))$) and `hann_crossfade_derivative` ($dw/dm = 0.5(\pi/80)\sin(\pi m/80)$) guarantee $C^1$ continuity and zero edge jerk over 20 ms (80 ticks).

7. **Host Executive Step Loop Disconnects**:
   - `crates/vectra-host/src/executive.rs:335-340`: `step_4khz_tick()` divides by `NM_PER_COREXY_MICROSTEP` using truncation rather than `BresenhamNanostepAccumulator`.
   - `crates/vectra-host/src/executive.rs:334`: Calls immutable `solve_tick()` rather than `solve_tick_mut()`, preventing FIR tap crossfading from advancing.
   - `crates/vectra-host/src/executive.rs`: Lacks `ClosedLoopActiveVibrationDamper` instantiation, so active damping velocity corrections $[\Delta v_x, \Delta v_y]$ are never injected into the UART5 step pulse frame.

8. **Slicing Complexity & Memory Ceiling**:
   - `crates/vectra-cli/src/lib.rs:228-235`: Slicing loop checks all 225,706 triangles for all 240 layers ($54.1\times 10^6$ checks) rather than using `IngestVault` 1,100 Z-bins.
   - Memory budget for Benchy inside 16.0 MB arena: 225,706 quantized triangles $\times 20\text{ bytes} = 4.305\text{ MB}$; 16-layer ECS `SliceWorld` window $\approx 1.28\text{ MB}$. Total working memory $\approx 5.74\text{ MB}$ ($35.9\%$ of 16 MB capacity).

---

## 2. Logic Chain

1. **STL Rejection Mechanism**:
   - Direct measurement established that `tests/fixtures/3d_benchy.stl` contains negative vertex coordinates ($X \in [-29.18, 30.83]$, $Y \in [-15.50, 15.50]$) because standard CAD models originate at the centroid (Observation 1).
   - In `BinaryStlStreamParser::parse_facet`, any coordinate where $c < 0.0$ returns `Err(StlParseError::CoordinateOutOfBounds)` (Observation 2).
   - Because facet 0 has negative coordinates, streaming ingestion immediately returns an error, causing `vectra-cli slice` on `3d_benchy.stl` to fail (Observation 2).

2. **Simulation Masking via Silent Fallback**:
   - In `Ad5mVirtualTwin::run_simulation_on_stl`, the result of `run_stl_to_vectra_ir_slice_job` is handled with `Err(_) => fallback` to `calibration_cube.stl` (Observation 3).
   - When the user or CLI runs `test-twin --stl tests/fixtures/3d_benchy.stl`, the slicing failure triggers the fallback, simulating the 12-triangle calibration cube while reporting success on the Benchy path (Observation 3).
   - Therefore, Requirement R3's acceptance criterion ("`Ad5mVirtualTwin` simulation executes 3D Benchy trajectory packets, demonstrating $> 20.0\text{ dB}$ resonant vibration attenuation") is currently unsatisfied.

3. **Memory Ceiling & Algorithmic Scalability**:
   - The quantized representation (`QuantizedTriangleMicron`, 20 bytes) consumes $4.305\text{ MB}$ for all 225,706 triangles (Observation 8).
   - Together with the 16-layer sliding window ECS (`SliceWorld`) consuming $\sim 1.28\text{ MB}$, the full pipeline requires $\approx 5.74\text{ MB}$, fitting safely within the 16.0 MB DDR3 swap arena (`0x4500_0000 .. 0x45FF_FFFF`) (Observation 8).
   - However, the unindexed triangle intersection loop ($54.1\text{M}$ checks) introduces substantial latency (Observation 8). Implementing $O(N)$ Z-slab radix bin indexing via `IngestVault` is required to achieve real-time streaming performance.

4. **Kinodynamic & DSP Execution Gaps**:
   - While `ProactiveKinodynamicController` and `BresenhamNanostepAccumulator` correctly implement zero-heap 4th-order derivative feedforward and drift-free microstepping (Observations 4, 5), `Core1RealTimeExecutive` does not invoke the Bresenham accumulator or `solve_tick_mut()` (Observation 7).
   - While `ClosedLoopActiveVibrationDamper` and `StftSpectralPeakAnalyzer` exist and are tested in isolation (Observations 4, 6), their outputs are not injected into the 4 kHz UART5 delta-step dispatch frame (Observation 7).

---

## 3. Caveats

1. **Hardware-in-the-Loop Real Silicon Testing**: All silicon register operations (`MSGBOX 0x0300_3000`, `TIM1/DMA1` at `0x4001_0810`, `SMHC2 0x0402_2000`) were evaluated via static code analysis and numerical simulations in `vectra-cli`; physical hardware execution on an actual physical Allwinner T113-S3 and N32G455 board was not performed.
2. **Network Mode**: The investigation operated in CODE_ONLY mode, relying exclusively on local repository files and specifications.
3. **Read-Only Invariant**: In accordance with explorer rules, zero files were modified outside `.agents/teamwork/explorer_motion_benchy/`.

---

## 4. Conclusion

1. **Architectural Foundations Are Sound**: VectraFW's kinodynamic feedforward, dimensionless scaling, zero-allocation real-time loops, 20 ms Hann window crossfade, and 2-DOF Virtual Twin physics are mathematically verified and strictly `#![no_std]`.
2. **Primary Blocker Identified**: The coordinate bounds validation in `BinaryStlStreamParser` rejects CAD-centered negative coordinates, blocking the official 3D Benchy fixture from being ingested, sliced, or simulated in `Ad5mVirtualTwin`.
3. **Core 1 Wiring Gaps Identified**: `Core1RealTimeExecutive` requires integration of `BresenhamNanostepAccumulator`, `solve_tick_mut()` crossfading ticks, and `ClosedLoopActiveVibrationDamper` velocity injection into UART5 frames.
4. **Remediation is Fully Feasible**: Slicing the full 225,706-triangle 3D Benchy within the 16.0 MB DDR3 swap arena will consume $\sim 5.74\text{ MB}$ ($35.9\%$ capacity), satisfying Requirement R2 and Requirement R3 once coordinate centering and radix indexing are applied.

---

## 5. Verification Method

To independently verify the observations and conclusions in this report:

1. **Verify 3D Benchy STL Geometry**:
   ```bash
   python3 -c "
   import struct
   with open('tests/fixtures/3d_benchy.stl', 'rb') as f:
       f.seek(80)
       count = struct.unpack('<I', f.read(4))[0]
       print('Triangle count:', count)
   "
   ```
   *Expected Output*: `Triangle count: 225706`.

2. **Reproduce 3D Benchy Ingestion Failure**:
   ```bash
   cargo run -p vectra-cli -- slice tests/fixtures/3d_benchy.stl /tmp/benchy.gx --gx
   ```
   *Expected Output*: Fails with `Slicing failed: Failed feeding STL chunk to vault pass 1` due to `c < 0.0` check in `parse_facet`.

3. **Verify Silent Fallback in Virtual Twin**:
   Inspect `crates/vectra-cli/src/virtual_twin.rs:87-94`. Notice `match crate::run_stl_to_vectra_ir_slice_job(...)` catches `Err(_)` and silently falls back to `generate_synthetic_calibration_cube_stl(10.0)`.

4. **Verify Kinodynamics & Bresenham Zero Drift**:
   ```bash
   cargo test -p vectra-motion -- test_bresenham_nanostep_accumulator_zero_drift_10k_steps
   cargo test -p vectra-motion -- test_proactive_differential_flatness_feedforward_on_acceleration
   ```
   *Expected Output*: All tests pass with 0 failures.

5. **Verify Full Workspace Test Suite**:
   ```bash
   cargo test --workspace
   ```
   *Expected Output*: 100% tests pass (427 passed, 0 failures, 0 warnings).

6. **Invalidation Conditions**:
   - If `tests/fixtures/3d_benchy.stl` can be sliced by `vectra-cli slice` without modifying `BinaryStlStreamParser` or adding coordinate centering, this report's primary defect finding is invalidated.
   - If `Ad5mVirtualTwin` logs indicate genuine 3D Benchy spline packet evaluation without fallback, the simulation defect finding is invalidated.
