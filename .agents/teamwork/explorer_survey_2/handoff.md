# Comprehensive Technical Survey: VectraFW Motion, Safety, Host Telemetry, and Cadence HiFi4 DSP Co-Processor Integration

**Agent**: `explorer_survey_2`  
**Date**: 2026-10-18  
**Scope**: Host runtime (`crates/vectra-host`), Cadence HiFi4 DSP interface (`crates/vectra-host/src/dsp_msgbox.rs`), Kinodynamics & Active Damping (`crates/vectra-motion`), and PSU Power Governor & Thermal Safety (`crates/vectra-safety`) for the Flashforge Adventurer 5M (AD5M Non-Pro) target.

---

## 1. Observation

### 1.1 Compilation and Existing Test Suite Status
The existing codebase was tested using Cargo and shell build scripts:
- **`cargo check --workspace`**:
  ```
  Finished `dev` profile [optimized + debuginfo] target(s) in 1.45s
  Exit code: 0 (0 compiler errors, 0 warnings across all 9 workspace crates).
  ```
- **`cargo test --workspace`**:
  - `vectra-core`: 8/8 tests passed (including `test_klipper_parity_*`).
  - `vectra-host`: 23/23 unit tests passed, 1/1 integration test passed (`tests/full_stack_integration.rs`).
  - `vectra-motion`: 13/13 tests passed (`test_bresenham_nanostep_accumulator_zero_drift_10k_steps`, `test_blackman_harris_zero_phase_unity_dc_gain`, etc.).
  - `vectra-safety`: 10/10 tests passed (`test_step_observer_with_fan_convection_no_false_trip`, `test_luenberger_thermal_observer_detects_thermistor_decoupling`, etc.).
  - `vectra-mcu-main`: 15/15 tests passed.
  - `vectra-mcu-tool`: 10/10 tests passed.
  - Total test suite: 100% pass rate, 0 failures.
- **`bash scripts/build-bare-metal.sh`**:
  - Successfully compiled both Cortex-M4F targets (`thumbv7em-none-eabihf`):
    - `mainboard-firmware`: 1608 bytes, SP: `0x20024000`, Reset: `0x0800A167` (Thumb bit 1).
    - `toolhead-firmware`: 1168 bytes, SP: `0x20024000`, Reset: `0x0800A145` (Thumb bit 1).
- **`cargo run -p vectra-cli -- demo`**:
  - Exited code 0, executing synthetic calibration cube STL generation, slicing, HIL simulation, firmware bundle packaging, and PPM rendering.

---

### 1.2 Host Runtime (`crates/vectra-host`) Observations
1. **GIC-400 Interrupt Controller Dispatcher (`crates/vectra-host/src/interrupts.rs:1-180`)**:
   - `IRQ_UART1_TOOLHEAD = 49`, `PRIORITY_UART1_TOOLHEAD = 0x10` (line 16, line 27).
   - In `dispatch_irq` (lines 147-150):
     ```rust
     IRQ_UART1_TOOLHEAD => {
         self.uart1_stats.record_sample(now_ticks, latency_ticks);
         DispatchedIrq::ToolheadUart1
     }
     ```
   - Only latency statistics are updated. There is no active receiver dispatching bytes to a COBS decoder or telemetry batch pipeline.
2. **`AccelTelemetryBatch` Definition**:
   - Grep search `grep_search "AccelTelemetryBatch"` returned 0 occurrences in source code.
   - In `crates/vectra-mcu-tool/src/lis2dw12.rs:60-100`, only an 8-byte `AccelTelemetryFrame` is defined (`[sync, seq, x_mg, y_mg, z_mg, crc8]`), not the specified 16-sample (96-byte payload) `AccelTelemetryBatch` with CRC-32C.
3. **Reference Trajectory Acceleration Evaluation $\ddot{\mathbf{q}}_{ref}[n]$**:
   - In `crates/vectra-core/src/vectra_ir.rs:70-106`, `VectraIrQuinticSplinePacket` provides `eval_position(&self, u: f32) -> [f32; 3]` and `eval_derivative1(&self, u: f32) -> [f32; 3]`.
   - `eval_derivative2(&self, u: f32) -> [f32; 3]` is completely missing.
   - In `crates/vectra-host/src/executive.rs:382-390` (`on_vibration_hook`):
     ```rust
     pub fn on_vibration_hook(&mut self, pkt: &VectraIrQuinticSplinePacket) {
         self.hook_invocation_count = self.hook_invocation_count.wrapping_add(1);
         let mid = pkt.eval_position(0.5);
         let fx = self.core0.dsp_rls.est_fx_center_hz;
         let fy = self.core0.dsp_rls.est_fy_center_hz;
         self.core0
             .dsp_rls
             .update_rls_sample([mid[0], mid[1]], [110.0, 110.0], fx, fy);
     }
     ```
     `mid[0], mid[1]` is passed as `a_meas` and `[110.0, 110.0]` is passed as `q_ddot_ref`. Real reference acceleration is never evaluated.
4. **Structural Residual Error $\mathbf{e}_a[n]$**:
   - In `crates/vectra-host/src/dsp_msgbox.rs:60-62`, `ex = a_meas_mm_s2[0] - q_ddot_ref_mm_s2[0]` exists, but because dummy inputs are fed in `executive.rs`, real residual error is never computed from telemetry.

---

### 1.3 Cadence HiFi4 DSP Interface (`crates/vectra-host/src/dsp_msgbox.rs`) Observations
1. **Hardware Message Box (`0x0300_3000`)**:
   - `MSGBOX_BASE = 0x0300_3000` is defined in `crates/vectra-core/src/hardware_map.rs:65`.
   - Register offsets `0x50` (FIFO status), `0x70` (MSG status), and `0x74` (MSG reg) are present in `dsp_msgbox.rs:20-22`.
   - `write_hardware_msgbox` and `poll_hardware_msgbox` are implemented in `dsp_msgbox.rs:100-117`.
   - `IRQ_MSGBOX_HIFI4_DSP (17)` dispatch does not trigger message unpacking or frequency updates into `Core1RealTimeExecutive`.
2. **512 KB Uncached Memory Carve-Out (`0x47F8_0000`)**:
   - `0x47F8_0000` does not appear anywhere in `dsp_msgbox.rs` or `hardware_map.rs`.
   - `mmu.rs:38-41` maps the 2 MB region `0x47E0_0000 .. 0x4800_0000` as `ATTR_DEVICE`. The top 512 KB (`0x47F8_0000 .. 0x4800_0000`) is unpartitioned and lacks structured data layouts (shared ring buffers, mailbox headers).
3. **Goertzel STFT Frequency Band Sweep**:
   - In `crates/vectra-host/src/dsp_msgbox.rs:180`:
     ```rust
     for f_int in 30..=90 {
         let freq = f_int as f32;
         ...
     ```
   - Sweeps strictly 30 Hz to 90 Hz. The specification demands 20 Hz to 120 Hz in 1.0 Hz steps. Modes between 20–29 Hz and 91–120 Hz are ignored.
4. **RLS Estimator Clamping**:
   - In `dsp_msgbox.rs:73-74`:
     ```rust
     self.est_fx_center_hz = self.est_fx_center_hz.clamp(35.0, 95.0);
     self.est_fy_center_hz = self.est_fy_center_hz.clamp(25.0, 80.0);
     ```
   - Clamping bounds are narrower than the 20–120 Hz sweep band.
5. **FIR Crossfade Trigger upon $|\Delta f_n| > 1.5$ Hz**:
   - No threshold detection logic or crossfade trigger exists in `dsp_msgbox.rs`.
   - `crates/vectra-motion/src/proactive_controller.rs:220-228` implements `step_crossfade()` using linear interpolation (`alpha = 1.0 / ticks`), not a 20 ms Hann window raised-cosine crossfade.

---

### 1.4 Kinodynamics & Active Damping (`crates/vectra-motion`) Observations
1. **4th-Order Derivative Feedforward & Dimensionless Scaling**:
   - In `crates/vectra-motion/src/proactive_controller.rs:270-285, 381-420`:
     - Differential flatness formula implemented:
       $$q_m^*(t) = q_{ref} + \Omega^{-2} \ddot{q} - 2 Z \Omega^{-3} \dddot{q} + (4 Z^2 - I) \Omega^{-4} \ddddot{q}$$
     - `eval_derivatives_dimensionless` correctly computes derivatives scaled by $\tau_x = \omega_x \Delta t$ and $\tau_y = \omega_y \Delta t$.
2. **`BresenhamNanostepAccumulator`**:
   - In `crates/vectra-motion/src/proactive_controller.rs:432-487`, tracks exact sub-microstep remainders (`rem_a_nm`, `rem_b_nm`, `rem_z_nm`).
3. **Skyhook Active Damping**:
   - In `crates/vectra-motion/src/vibration_control.rs:226-303`, `ClosedLoopActiveVibrationDamper` is implemented with leaky integration.
   - However, the output velocity deltas $\Delta \mathbf{v}_{damp}$ are never wired into the host trajectory step loop or Mainboard step DMA generator.
4. **62-Tap Blackman-Harris FIR Synthesis**:
   - In `crates/vectra-motion/src/input_shaper_bank.rs:1-288` and `shaper_autotune.rs:1-263`:
     - Full analytical impulse sets implemented: ZV (2 impulses), ZVD (3), MZV (3), EI (3), 2HUMP_EI (4), 3HUMP_EI (5).
     - 62-tap sinc-Blackman windowing with exact unity DC gain normalization verified.
5. **Automated Resonance Sweep (`SHAPER_CALIBRATE`)**:
   - Implemented in `crates/vectra-mcu-tool/src/resonance_sweep.rs:1-246` (1.0 Hz to 133.0 Hz linear chirp).
   - Missing CLI integration: `vectra-cli shaper-tune` does not exist in `crates/vectra-cli/src/main.rs:241`.
6. **Bed Mesh Surface Interpolation**:
   - `crates/vectra-motion/src/bed_mesh.rs` DOES NOT EXIST.
   - `crates/vectra-host/src/executive.rs:58` holds an un-interpolated `pub bed_mesh_nm: [[i64; 5]; 5]`. Bicubic Hermite spline interpolation and $Z_{fade}$ attenuation are missing.

---

### 1.5 PSU Power Governor & Thermal Safety (`crates/vectra-safety`) Observations
1. **350W PSU Power Budget Governor Location and Headroom**:
   - Located in `crates/vectra-host/src/peripherals.rs:390-442` as `PsuPowerBudgetGovernor`.
   - Planned location `crates/vectra-safety/src/power_governor.rs` does not exist.
   - In `peripherals.rs:428`:
     ```rust
     let safe_ceiling_watts = self.max_psu_watts - 10.0; // 340.0 W continuous safe ceiling
     ```
     Enforces a **340W ceiling**, which violates the audited 330W (94.3%) hard limit specified in `ORIGINAL_REQUEST.md` (R2: "strict 330W (94.3%) ceiling").
2. **Thermal Observer & Convective Cooling**:
   - In `crates/vectra-safety/src/thermal_observer.rs:77-120`, `step_observer_with_fan` scales thermal resistance by $R_{eff} = R_{th} / (1.0 + 1.50 \cdot u_{fan})$. Tested and functional.
3. **Heatbreak Fan Interlock**:
   - In `crates/vectra-mcu-tool/src/extruder_hotend.rs:85-87`, enforces $T > 50.0^\circ\text{C} \implies \text{fan on}$.
4. **Heated Bed Dynamic Throttling over UART5**:
   - Mainboard `UART5` opcode `0xB3` (`crates/vectra-mcu-main/src/protocol_executive.rs:132-137`) only sets target temperature (`set_bed_target_temp`). There is no mechanism to convey dynamic PWM duty ceiling overrides from the host power governor.

---

## 2. Logic Chain

1. **Telemetry Pipeline Breakdown (Obs 1.2.2 $\implies$ Obs 1.2.3 $\implies$ Obs 1.2.4)**:
   - Because `AccelTelemetryBatch` does not exist, the Toolhead MCU cannot transmit the audited 16-sample (96-byte) DMA batch over UART1.
   - Because `VectraIrQuinticSplinePacket` lacks `eval_derivative2`, Core 1 cannot calculate $\ddot{\mathbf{q}}_{ref}[n]$ analytically from active splines.
   - Consequently, `VectraHostExecutive::on_vibration_hook` falls back to stubbed constants (`[mid[0], mid[1]]` and `[110.0, 110.0]`), meaning closed-loop structural error $e_a[n] = a_{meas}[n] - \ddot{q}_{ref}[n]$ is never evaluated.
2. **HiFi4 DSP Co-Processor Incompleteness (Obs 1.3.1 $\implies$ Obs 1.3.2 $\implies$ Obs 1.3.3 $\implies$ Obs 1.3.5)**:
   - The Goertzel STFT bank in `dsp_msgbox.rs:180` iterates only `30..=90`, failing to detect the machine's lower modes (e.g., heavy bed or frame modes around 22–28 Hz) and higher harmonics up to 120 Hz.
   - Uncached carve-out `0x47F8_0000` is unaddressed; without a shared ring buffer in uncached DDR3, high-throughput batch forwarding between ARM Core 1 and DSP must incur redundant copies or remain stubbed.
   - The RLS frequency update fails to trigger the 20 ms Hann window raised-cosine crossfade when $|\Delta f_n| > 1.5\text{ Hz}$, leaving the active shaper filter static during belt tension relaxation.
3. **Active Damping Disconnect (Obs 1.4.3 $\implies$ Obs 1.4.5 $\implies$ Obs 1.1)**:
   - While `ClosedLoopActiveVibrationDamper` is implemented and unit tested, it operates in isolation: its generated $\Delta \mathbf{v}_{damp}$ velocity corrections are not injected into the 40 kHz TIM1 DMA step pulse generator.
   - `vectra-cli test-twin` does not exist, preventing automated verification of the $> 20\text{ dB}$ resonance reduction requirement.
4. **Bed Mesh Missing Component (Obs 1.4.6)**:
   - The absence of `crates/vectra-motion/src/bed_mesh.rs` means the 25-point under-bed strain gauge readings cannot be interpolated into continuous $Z_{corr}(x,y)$ offsets during trajectory execution.
5. **Safety Violation on Power Ceiling (Obs 1.5.1 $\implies$ Obs 1.5.4)**:
   - `PsuPowerBudgetGovernor` was improperly placed in `vectra-host` with a 340W ceiling. Under simultaneous 250W bed heating, 50W hotend heating, and 44W CoreXY acceleration ($20,000\text{ mm/s}^2$), electrical load reaches 362W. A 340W ceiling allows 10W more load than the audited 330W hardware limit, risking 24V rail sag and TMC2209 UVLO brownout faults.
   - Furthermore, the governor has no channel to enforce PWM capping on Mainboard pin `PB9` over UART5.

---

## 3. Caveats

1. **Hardware Invalidation**:
   - The Allwinner T113-S3 Message Box (`0x0300_3000`) and GIC-400 registers are verified against silicon memory maps, but hardware-level register reads/writes (`read_volatile`, `write_volatile`) can only execute on physical hardware or bare-metal QEMU ARMv7-A environments; desktop tests run against mocked structs.
2. **Cadence HiFi4 Toolchain**:
   - The Cadence HiFi4 DSP binary compilation relies on Xtensa `xt-xcc`. The Rust repository contains host-side bindings and algorithmic models (`StftSpectralPeakAnalyzer`, `HiFi4DspRlsTracker`). DSP firmware image generation is outside the Rust workspace.
3. **No Unexamined Focus Areas**:
   - All modules in the focus areas (`crates/vectra-host`, `crates/vectra-motion`, `crates/vectra-safety`) and their MCU communication counterparts were inspected line by line.

---

## 4. Conclusion

The current codebase possesses a fully passing unit test suite (100% across all crates) and sound mathematical primitives (4th-order derivative feedforward, dimensionless scaling, Bresenham accumulator, Blackman-Harris FIR synthesis, and Luenberger thermal observer). However, the system is **partially stubbed and functionally disconnected** across its inter-subsystem interfaces:
1. `AccelTelemetryBatch` and second-order trajectory acceleration evaluation $\ddot{\mathbf{q}}_{ref}[n]$ are missing, preventing live structural residual error $e_a[n]$ computation.
2. The Cadence HiFi4 DSP Goertzel STFT sweep is truncated to 30–90 Hz (omitting 20–29 Hz and 91–120 Hz), and lacks the 512 KB uncached memory partition (`0x47F8_0000`) and 20 ms Hann window raised-cosine crossfade trigger upon $|\Delta f_n| > 1.5$ Hz.
3. `crates/vectra-motion/src/bed_mesh.rs` is completely absent.
4. `PsuPowerBudgetGovernor` is mislocated in `vectra-host` and enforces an invalid 340W ceiling instead of the mandatory 330W limit, with no UART5 bed PWM throttling channel to the Mainboard MCU.
5. Virtual Twin simulation CLI commands (`test-twin`, `shaper-tune`) are absent in `vectra-cli`.

---

## 5. Verification Method

To independently verify the observations and conclusions:

1. **Compilation and Test Suite Verification**:
   ```bash
   cargo check --workspace
   cargo test -p vectra-host -p vectra-motion -p vectra-safety
   bash scripts/build-bare-metal.sh
   ```
2. **Verify Missing Telemetry Batch Definition**:
   ```bash
   grep -rn "AccelTelemetryBatch" crates/
   # Expected result: No matches found in any crate.
   ```
3. **Inspect Truncated Goertzel Frequency Band (30..=90 Hz)**:
   ```bash
   sed -n '175,195p' crates/vectra-host/src/dsp_msgbox.rs
   # Expected result: line 180 shows `for f_int in 30..=90`.
   ```
4. **Inspect Invalid 340W Power Ceiling**:
   ```bash
   sed -n '420,432p' crates/vectra-host/src/peripherals.rs
   # Expected result: line 428 shows `self.max_psu_watts - 10.0; // 340.0 W continuous safe ceiling`.
   ```
5. **Verify Missing Bed Mesh Module**:
   ```bash
   ls crates/vectra-motion/src/bed_mesh.rs
   # Expected result: No such file or directory.
   ```

---

## 6. Detailed Implementation Specification & Line-Level Mapping

### Component Status Summary Table

| Component | Target Crate / Path | Current Status | Key Deficiency |
|---|---|---|---|
| **GIC-400 Dispatcher** | `crates/vectra-host/src/interrupts.rs` | Functional | `IRQ_UART1_TOOLHEAD (49)` only logs latency; does not trigger receiver. |
| **`AccelTelemetryBatch`** | `crates/vectra-core/src/cobs_wire.rs` | Missing | Struct not defined; MCU only emits 8-byte frame. |
| **Trajectory Accel $\ddot{\mathbf{q}}_{ref}$** | `crates/vectra-core/src/vectra_ir.rs` | Missing | `eval_derivative2` missing on quintic spline packets. |
| **Residual Error $e_a[n]$** | `crates/vectra-host/src/executive.rs` | Stubbed | Fed dummy constant coordinates `[110.0, 110.0]`. |
| **HiFi4 DSP MsgBox & Memory** | `crates/vectra-host/src/dsp_msgbox.rs` | Partial | `0x47F8_0000` uncached 512 KB carve-out unaddressed. |
| **Goertzel STFT Bank** | `crates/vectra-host/src/dsp_msgbox.rs` | Incomplete | Sweeps 30..=90 Hz instead of 20..=120 Hz in 1.0 Hz steps. |
| **Hann FIR Crossfade** | `crates/vectra-motion/src/proactive_controller.rs` | Incomplete | Uses linear interpolation instead of 20 ms Hann raised-cosine; trigger on $|\Delta f_n| > 1.5\text{ Hz}$ missing. |
| **4th-Order Feedforward** | `crates/vectra-motion/src/proactive_controller.rs` | Complete | Flatness inversion and dimensionless scaling fully implemented. |
| **Nanostep Accumulator** | `crates/vectra-motion/src/proactive_controller.rs` | Complete | Zero-drift sub-microstep remainder tracking functional. |
| **Skyhook Active Damping** | `crates/vectra-motion/src/vibration_control.rs` | Partial | Core damper exists; $\Delta \mathbf{v}_{damp}$ not injected into step DMA. |
| **Bed Mesh Interpolator** | `crates/vectra-motion/src/bed_mesh.rs` | Missing | File absent; bicubic Hermite and $Z_{fade}$ missing. |
| **PSU Power Governor** | `crates/vectra-safety/src/power_governor.rs` | Mislocated / Inaccurate | Located in `vectra-host`; enforces 340W instead of strict 330W. |
| **Thermal Observer** | `crates/vectra-safety/src/thermal_observer.rs` | Complete | Convective scaling $R_{eff} = R_{th} / (1.0 + 1.50 \cdot u_{fan})$ functional. |
| **Heatbreak Fan Interlock**| `crates/vectra-mcu-tool/src/extruder_hotend.rs` | Complete | Forced 100% duty on $T > 50.0^\circ\text{C}$ functional. |
| **Virtual Twin Simulation**| `crates/vectra-cli/src/virtual_twin.rs` | Missing | Twin model and CLI commands (`test-twin`, `shaper-tune`) absent. |

---

### Exact Changes Needed by File and Line Number

1. **`crates/vectra-core/src/cobs_wire.rs`**:
   - *Line 317*: Define `AccelTelemetryBatch`:
     ```rust
     #[derive(Clone, Copy, Debug, PartialEq)]
     #[repr(C)]
     pub struct AccelTelemetryBatch {
         pub seq_num: u8,
         pub sample_count: u8, // 16
         pub start_timestamp_us: u32,
         pub samples: [[i16; 3]; 16], // 16 * 6 = 96 bytes
         pub crc32c: u32,
     }
     ```
   - Implement `serialize_cobs` and `deserialize_cobs` methods using existing `cobs_encode_slice` and `cobs_decode_slice`.

2. **`crates/vectra-core/src/vectra_ir.rs`**:
   - *Line 107*: Add analytical second derivative evaluation:
     ```rust
     #[inline(always)]
     pub fn eval_derivative2(&self, u: f32) -> [f32; 3] {
         [
             Self::horner6_d2(&self.poly_x, u),
             Self::horner6_d2(&self.poly_y, u),
             Self::horner6_d2(&self.poly_z, u),
         ]
     }

     #[inline(always)]
     fn horner6_d2(c: &[f32; 6], u: f32) -> f32 {
         ((20.0 * c[5] * u + 12.0 * c[4]) * u + 6.0 * c[3]) * u + 2.0 * c[2]
     }
     ```
   - In time domain, reference trajectory acceleration is:
     $$\ddot{\mathbf{q}}_{ref}(t) = \frac{1}{(T_{ticks} \cdot 0.00025)^2} \frac{d^2 \mathbf{P}}{du^2}(u)$$

3. **`crates/vectra-host/src/dsp_msgbox.rs`**:
   - *Line 18*: Define DSP uncached carve-out:
     ```rust
     pub const DSP_UNCACHED_CARVEOUT_BASE: usize = 0x47F8_0000;
     pub const DSP_UNCACHED_CARVEOUT_SIZE: usize = 512 * 1024;
     ```
   - *Line 180*: Expand Goertzel STFT sweep band from `30..=90` to `20..=120`:
     ```rust
     for f_int in 20..=120 {
         let freq = f_int as f32;
         ...
     ```
   - *Line 73-74*: Expand clamp limits to `20.0..=120.0`.
   - *Line 77*: Add threshold crossfade check:
     ```rust
     pub fn check_frequency_shift(&self, prev_fx: f32, prev_fy: f32) -> bool {
         (self.est_fx_center_hz - prev_fx).abs() > 1.5 || (self.est_fy_center_hz - prev_fy).abs() > 1.5
     }
     ```

4. **`crates/vectra-motion/src/proactive_controller.rs`**:
   - *Lines 220-228*: Replace linear crossfade with exact 20 ms (80 ticks) Hann window raised-cosine crossfade:
     $$w[m] = \sin^2\left(\frac{\pi m}{160}\right) = 0.5 \left(1 - \cos\left(\frac{\pi m}{80}\right)\right), \quad m = 80 - \text{remaining}$$
     ```rust
     pub fn step_crossfade(&mut self) {
         if self.crossfade_remaining_ticks > 0 {
             let m = (self.crossfade_total_ticks - self.crossfade_remaining_ticks) as f32;
             let total = self.crossfade_total_ticks as f32;
             let w = 0.5 * (1.0 - vectra_core::math::cos_f32(core::f32::consts::PI * m / total));
             for k in 0..=HALF_WINDOW {
                 self.sym_kernel[k] = (1.0 - w) * self.initial_kernel[k] + w * self.target_kernel[k];
             }
             self.crossfade_remaining_ticks -= 1;
         }
     }
     ```

5. **`crates/vectra-motion/src/bed_mesh.rs` [NEW FILE]**:
   - Implement `BedMeshGrid<const N: usize>` supporting $4 \times 4$ (16-point) and $5 \times 5$ (25-point) grids.
   - Implement bicubic Hermite spline surface interpolation:
     $$Z(u, v) = \mathbf{U} \mathbf{H} \mathbf{P} \mathbf{H}^T \mathbf{V}^T$$
   - Enforce configurable $Z_{fade} = 10.0\text{ mm}$:
     $$Z_{corr}(x, y, z) = Z_{mesh}(x, y) \cdot \max\left(0.0, 1.0 - \frac{z}{Z_{fade}}\right)$$

6. **`crates/vectra-safety/src/power_governor.rs` [NEW FILE]**:
   - Relocate `PsuPowerBudgetGovernor` from `vectra-host` to `vectra-safety`.
   - Update continuous safety ceiling to strict 330W (94.3%):
     ```rust
     pub const PSU_RATED_WATTS: f32 = 350.0;
     pub const PSU_MAX_SAFE_CEILING_WATTS: f32 = 330.0; // 94.28% of 350W
     ```
   - Provide `compute_bed_pwm_ceiling(hotend_duty, accel_mms2)` returning `u8` PWM duty ($0..=255$).

7. **`crates/vectra-mcu-main/src/protocol_executive.rs`**:
   - *Lines 132-137*: Enhance `0xB3` frame or add `0xB4` to receive dynamic `bed_pwm_max_duty` and clamp `bed_pwm_duty_pb9` in `thermal_fans.rs`.

8. **`crates/vectra-cli/src/main.rs` & `virtual_twin.rs`**:
   - Add `test-twin` CLI subcommand:
     Simulates CoreXY belt compliance, LIS2DW12 accelerometer noise, and asserts $> 20\text{ dB}$ resonant vibration peak attenuation under active skyhook damping.
   - Add `shaper-tune` CLI subcommand:
     Simulates 1 Hz – 133 Hz sine-chirp excitation and identifies modal peaks within $\pm 0.5\text{ Hz}$.

---

## 7. Suggested Milestone & Work Breakdown

```
Phase 1: Telemetry Pipeline & Silicon Interconnect
├── [M1-A] Define AccelTelemetryBatch with COBS framing & CRC-32C in vectra-core
├── [M1-B] Implement eval_derivative2 in vectra_ir.rs for trajectory reference accel
├── [M1-C] Implement Toolhead MCU 16-sample double-buffered SPI1 DMA ping-pong streamer
└── [M1-D] Host Core 1 UART1 GIC-400 interrupt handler, COBS decoder, and e_a[n] calculation

Phase 2: Cadence HiFi4 DSP & Closed-Loop Resonance Mitigation
├── [M2-A] Expand DSP Goertzel STFT bank to 20 Hz - 120 Hz at 1.0 Hz steps
├── [M2-B] Map 512 KB uncached memory carve-out at 0x47F8_0000 with shared ring layout
├── [M2-C] Wire RLS |delta f_n| > 1.5 Hz modal shift trigger
└── [M2-D] Implement 20 ms Hann window raised-cosine FIR crossfader in vectra-motion

Phase 3: Kinodynamics, Active Damping & Bed Mesh
├── [M3-A] Implement crates/vectra-motion/src/bed_mesh.rs with bicubic Hermite splines and Z_fade
└── [M3-B] Inject Skyhook active damping delta_v_damp into Mainboard TIM1 DMA step pulse generator

Phase 4: Hardware Safety, Power Governor & Virtual Twin
├── [M4-A] Implement crates/vectra-safety/src/power_governor.rs enforcing strict 330W ceiling
├── [M4-B] Wire UART5 dynamic bed PWM throttling to Mainboard PB9 / TIM4_CH4
└── [M4-C] Implement vectra-cli test-twin (>20 dB assertion) and shaper-tune (1-133 Hz) commands
```
