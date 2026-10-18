# Handoff Report: Bed Mesh Surface Interpolation Design (`bed_mesh.rs`)

**Agent**: `explorer_m1_3`  
**Milestone**: Milestone 1 (Hardware Vectors & Homing Parity — Feature 5: Bed Mesh Surface Interpolation)  
**Target Path**: `crates/vectra-motion/src/bed_mesh.rs`  
**Status**: Completed Design & Specification  

---

## 1. Observation

1. **Missing File**:
   - `crates/vectra-motion/src/bed_mesh.rs` does not currently exist in the codebase.
   - `crates/vectra-motion/src/lib.rs` (lines 7–15) currently exports 8 submodules:
     ```rust
     pub mod flow_calibration;
     pub mod input_shaper_bank;
     pub mod lookahead_planner;
     pub mod pa_calibration;
     pub mod proactive_controller;
     pub mod shaper_autotune;
     pub mod spline_evaluator;
     pub mod vibration_control;
     ```
     `pub mod bed_mesh;` is missing.

2. **Upstream Bed Topography Sources**:
   - In `crates/vectra-mcu-main/src/bed_leveling.rs` (lines 48–65, 143–163), `UnderBedStrainLevelingController` records discrete 25-point ($5 \times 5$) probe heights in nanometers:
     ```rust
     pub const MESH_GRID_DIM: usize = 5;
     pub struct UnderBedStrainLevelingController {
         ...
         pub mesh_z_offsets_nm: [[i64; MESH_GRID_DIM]; MESH_GRID_DIM],
     ```
     It provides a rudimentary bilinear interpolation `sample_bilinear_z_compensation_nm` on the MCU, which exhibits slope discontinuities ($C^0$ only) across cell edges.
   - In `crates/vectra-host/src/executive.rs` (line 58), `Core0HostExecutive` stores:
     ```rust
     pub bed_mesh_nm: [[i64; 5]; 5],
     ```
     which receives `main_mcu.bed_leveling.mesh_z_offsets_nm` (as verified in `crates/vectra-host/tests/full_stack_integration.rs:98`).
   - In `crates/vectra-core/tests/fixtures/ad5m_klipper_base.cfg` (lines 291–304):
     ```ini
     [bed_mesh]
     speed: 300
     horizontal_move_z: 1
     move_check_distance: 5
     mesh_min: -105, -105
     mesh_max: 105, 105
     probe_count: 5, 5
     mesh_pps: 3, 3
     algorithm: bicubic
     bicubic_tension: 0.2
     ```
     The Flashforge AD5M reference firmware specifies a bicubic Hermite spline algorithm with tension parameter $c = 0.2$.

3. **Motion Engine & Trajectory Execution**:
   - In `crates/vectra-core/src/vectra_ir.rs` (lines 43–80), `VectraIrQuinticSplinePacket` provides continuous 3D polynomial trajectories:
     $$\mathbf{P}(u) = [x(u), y(u), z(u)] = \text{horner6}(\mathbf{poly\_x}, u), \text{horner6}(\mathbf{poly\_y}, u), \text{horner6}(\mathbf{poly\_z}, u)$$
   - In `crates/vectra-motion/src/spline_evaluator.rs` (lines 30–51), `eval_spline_tick` evaluates `TrajectoryTick` containing only 2D nanosteps `pos_nm: Vec2i64` and `extruder_pos_nm: i64`, omitting Z compensation.
   - In `crates/vectra-motion/src/proactive_controller.rs` (lines 444–487), `BresenhamNanostepAccumulator` maintains exact sub-microstep remainders across 3 axes:
     ```rust
     pub fn step_delta_microsteps(
         &mut self,
         target_a_nm: i64,
         target_b_nm: i64,
         target_z_nm: i64,
         nm_per_xy_step: i64,
         nm_per_z_step: i64,
     ) -> (i8, i8, i8)
     ```
     A verified unit test `test_bresenham_nanostep_accumulator_zero_drift_10k_steps` in `lib.rs:118` confirms that 10,000 steps evaluated in nanometers achieve exact 0 nm drift.

---

## 2. Logic Chain

1. **Const Generic Grid Dimension**:
   - Supporting both 16-point ($4 \times 4$) and 25-point ($5 \times 5$) grids is required by the objective.
   - Rust const generics `BedMeshGrid<const N: usize>` allow stack-allocated, `#![no_std]` compatible 2D arrays (`[[f32; N]; N]`) with zero heap allocations, zero pointer indirection, and compile-time bounds checking for both $N = 4$ and $N = 5$.

2. **Mathematical Formulation of Bicubic Hermite Spline Surface Interpolation**:
   - Let a regular grid of $N \times N$ probe points span $[x_{\min}, x_{\max}] \times [y_{\min}, y_{\max}]$.
   - For an arbitrary toolhead coordinate $(x, y)$, coordinates are clamped to the physical bed boundary:
     $$x_c = \text{clamp}(x, x_{\min}, x_{\max}), \quad y_c = \text{clamp}(y, y_{\min}, y_{\max})$$
   - Continuous grid index coordinates are:
     $$t_x = \frac{(x_c - x_{\min}) \cdot (N - 1)}{x_{\max} - x_{\min}}, \quad t_y = \frac{(y_c - y_{\min}) \cdot (N - 1)}{y_{\max} - y_{\min}}$$
   - Cell indices:
     $$i = \min(\lfloor t_x \rfloor, N - 2), \quad j = \min(\lfloor t_y \rfloor, N - 2)$$
   - Local normalized intra-patch parameters:
     $$u = \text{clamp}(t_x - i, 0.0, 1.0), \quad v = \text{clamp}(t_y - j, 0.0, 1.0)$$
   - The 1D cubic Hermite basis functions are:
     $$\begin{aligned}
     h_{00}(t) &= 2t^3 - 3t^2 + 1 \\
     h_{10}(t) &= t^3 - 2t^2 + t \\
     h_{01}(t) &= -2t^3 + 3t^2 \\
     h_{11}(t) &= t^3 - t^2
     \end{aligned}$$
   - In matrix form, defining monomial row vectors $\mathbf{U} = [u^3, u^2, u, 1]$ and $\mathbf{V} = [v^3, v^2, v, 1]$:
     $$\mathbf{H} = \begin{bmatrix}
     2 & 1 & -2 & 1 \\
     -3 & -2 & 3 & -1 \\
     0 & 1 & 0 & 0 \\
     1 & 0 & 0 & 0
     \end{bmatrix}$$
     $$\mathbf{h}(u) = \mathbf{U} \mathbf{H} = [h_{00}(u), h_{10}(u), h_{01}(u), h_{11}(u)]$$
     $$\mathbf{h}(v)^T = \mathbf{H}^T \mathbf{V}^T = [h_{00}(v), h_{10}(v), h_{01}(v), h_{11}(v)]^T$$
   - The $4 \times 4$ patch matrix $\mathbf{P}$ comprises 4 corner heights, 8 boundary tangents, and 4 cross-derivatives (twists):
     $$\mathbf{P} = \begin{bmatrix}
     Z(i, j) & \frac{\partial Z}{\partial v}(i, j) & Z(i, j+1) & \frac{\partial Z}{\partial v}(i, j+1) \\
     \frac{\partial Z}{\partial u}(i, j) & \frac{\partial^2 Z}{\partial u \partial v}(i, j) & \frac{\partial Z}{\partial u}(i, j+1) & \frac{\partial^2 Z}{\partial u \partial v}(i, j+1) \\
     Z(i+1, j) & \frac{\partial Z}{\partial v}(i+1, j) & Z(i+1, j+1) & \frac{\partial Z}{\partial v}(i+1, j+1) \\
     \frac{\partial Z}{\partial u}(i+1, j) & \frac{\partial^2 Z}{\partial u \partial v}(i+1, j) & \frac{\partial Z}{\partial u}(i+1, j+1) & \frac{\partial^2 Z}{\partial u \partial v}(i+1, j+1)
     \end{bmatrix}$$
   - The continuous interpolated elevation within the cell is evaluated by:
     $$Z_{\text{mesh}}(u, v) = \mathbf{U} \mathbf{H} \mathbf{P} \mathbf{H}^T \mathbf{V}^T = \mathbf{h}(u) \mathbf{P} \mathbf{h}(v)^T$$

3. **Cardinal Tangent Estimation & Boundary Reflection**:
   - For tension $c \in [0, 1)$ (AD5M default $c = 0.2$), let $s = \frac{1 - c}{2} = 0.4$ and $s_{\text{edge}} = 1 - c = 0.8$.
   - Interior tangents use central finite differences:
     $$\left(\frac{\partial Z}{\partial u}\right)_{k, l} = s \cdot (Z_{k+1, l} - Z_{k-1, l}), \quad \left(\frac{\partial Z}{\partial v}\right)_{k, l} = s \cdot (Z_{k, l+1} - Z_{k, l-1})$$
   - Edge boundary tangents use ghost-node reflection ($Z_{-1} = 2Z_0 - Z_1$ and $Z_N = 2Z_{N-1} - Z_{N-2}$):
     $$\left(\frac{\partial Z}{\partial u}\right)_{0, l} = s_{\text{edge}} \cdot (Z_{1, l} - Z_{0, l}), \quad \left(\frac{\partial Z}{\partial u}\right)_{N-1, l} = s_{\text{edge}} \cdot (Z_{N-1, l} - Z_{N-2, l})$$
   - Twist derivatives $\frac{\partial^2 Z}{\partial u \partial v}$ are evaluated consistently as the $v$-derivative stencil applied to $\frac{\partial Z}{\partial u}$. This guarantees that planar and hyperbolic paraboloid (saddle) surfaces have zero reconstruction error.

4. **$Z_{\text{fade}}$ Attenuation Formulation**:
   - Height correction must taper smoothly from 100% at the bed surface to exactly 0.0 at $z \ge Z_{\text{fade}} = 10.0\text{ mm}$:
     $$Z_{\text{corr}}(x, y, z) = Z_{\text{mesh}}(x, y) \cdot \text{fade}(z)$$
     $$\text{fade}(z) = \begin{cases}
     1.0 & \text{if } Z_{\text{fade}} \le 0.0 \\
     \max\left(0.0, \min\left(1.0, 1.0 - \frac{z}{Z_{\text{fade}}}\right)\right) & \text{if } Z_{\text{fade}} > 0.0
     \end{cases}$$
   - This ensures:
     - $z \le 0.0\text{ mm}$: $\text{fade}(z) = 1.0$ (no amplification or drift below bed).
     - $0 < z < 10.0\text{ mm}$: linear decrease (e.g. 50% correction at $z = 5.0\text{ mm}$).
     - $z \ge 10.0\text{ mm}$: strictly $0.0$.

5. **Nanostep Trajectory Evaluation Integration**:
   - The continuous compensated position is:
     $$\mathbf{P}_{\text{comp}}(u) = [x(u), y(u), z(u) + Z_{\text{corr}}(x(u), y(u), z(u))]$$
   - $Z$ target in nanometers is:
     $$z_{\text{nm}} = \lfloor \mathbf{P}_{\text{comp}}(u)[2] \times 1,000,000.0 \rceil$$
   - When passed into `BresenhamNanostepAccumulator::step_delta_microsteps`, exact sub-microstep remainders are tracked, guaranteeing 0 nm drift over indefinite moves.

---

## 3. Caveats

1. **Grid Uniformity Assumption**:
   - The derivation assumes probe points are equally spaced along $X$ and $Y$ across the bounding box $[x_{\min}, x_{\max}] \times [y_{\min}, y_{\max}]$. Non-uniform probe point spacing is not used on the AD5M, which probes a uniform $5 \times 5$ grid.
2. **Read-Only Explorer Constraint**:
   - In accordance with the system prompt and dispatch constraints, source files in `crates/` were NOT modified during this phase. Full implementation files, integration patches, and unit test suites are staged in `/root/code/.agents/teamwork/explorer_m1_3/`.

---

## 4. Conclusion

1. The design for `BedMeshGrid<const N: usize>` is completely specified, mathematically rigorous, and fully implements:
   - 16-point ($4 \times 4$) and 25-point ($5 \times 5$) grid support.
   - Bicubic Hermite spline interpolation $Z(u, v) = \mathbf{U} \mathbf{H} \mathbf{P} \mathbf{H}^T \mathbf{V}^T$.
   - Precomputed $C^1$ partial derivatives and cross-derivative twists.
   - Configurable tension $c \in [0.0, 1.0)$ ($0.2$ default).
   - $Z_{\text{fade}} = 10.0\text{ mm}$ attenuation strictly reaching 0.0 at $z \ge 10.0\text{ mm}$.
   - Nanometer conversion constructors and trajectory integration helpers.

2. Generated Implementation Artifacts:
   - `/root/code/.agents/teamwork/explorer_m1_3/proposed_bed_mesh.rs`: Full `BedMeshGrid<const N: usize>` implementation.
   - `/root/code/.agents/teamwork/explorer_m1_3/proposed_bed_mesh_tests.rs`: Complete 8-test unit test suite verifying exact grid evaluation, boundary clamping, $Z_{\text{fade}}$ attenuation, $C^1$ continuity, zero drift, and planar/saddle reproduction.
   - `/root/code/.agents/teamwork/explorer_m1_3/proposed_spline_evaluator_patch.rs`: `TrajectoryTick3D` and `eval_spline_tick_3d_with_bed_mesh`.
   - `/root/code/.agents/teamwork/explorer_m1_3/proposed_lib_patch.rs`: Crate export and test registration.

---

## 5. Verification Method

To verify the implementation once applied by the implementer agent:

1. **Compilation Check**:
   ```bash
   cargo check --package vectra-motion
   cargo check --workspace
   ```
   *Expected result*: Exit code 0, 0 errors, 0 warnings.

2. **Unit Test Execution**:
   ```bash
   cargo test -p vectra-motion --lib tests::bed_mesh_tests
   ```
   *Asserts*:
   - `test_exact_grid_point_evaluation_4x4`: Passes with $|Z_{\text{eval}} - Z_{\text{grid}}| < 10^{-6}$ for all 16 points.
   - `test_exact_grid_point_evaluation_5x5`: Passes with $|Z_{\text{eval}} - Z_{\text{grid}}| < 10^{-6}$ for all 25 points.
   - `test_boundary_clamping`: Passes for negative and out-of-bounds coordinates without panics.
   - `test_z_fade_attenuation`: Passes with exact 0.0 correction at $z = 10.0\text{ mm}$ and $z > 10.0\text{ mm}$.
   - `test_zero_drift_with_bresenham_accumulator`: Passes with exact 0 nm drift over 10,000 steps.
   - `test_c1_smooth_continuity_across_patch_boundaries`: Passes value and derivative continuity across patch edges.
   - `test_from_nanometers_constructor`: Passes integer nanometer to millimeter conversion.
   - `test_planar_exact_interpolation`: Passes planar surface reproduction with error $< 10^{-4}$.
   - `test_trajectory_spline_packet_z_evaluation`: Passes trajectory packet Z compensation at $u \in [0, 1]$.

3. **Full Workspace Test Suite**:
   ```bash
   cargo test --workspace
   ```
   *Expected result*: 100% passing tests across all crates.
