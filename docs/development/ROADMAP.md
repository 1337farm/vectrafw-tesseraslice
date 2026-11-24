# Prioritized Implementation Roadmap: VectraFW & TesseraSlice

This document provides the prioritized implementation roadmap and engineering TODO list for the **VectraFW** and **TesseraSlice** architecture on the Flashforge Adventurer 5M platform, derived from the mathematical foundations in [`RESEARCH_SPEC.md`](../architecture/RESEARCH_SPEC.md).

Items are strictly ranked by technical complexity, mathematical difficulty, risk of real-time failure ($4\text{ kHz} / 250\ \mu\text{s}$ hard deadlines), and architectural depth.

---

```mermaid
flowchart TD
    subgraph Hardest["Tier 1: Real-Time Hard Multiphysics & Control"]
        T1_1["1. Spatially-Varying CoreXY Modal Map & Glitch-Free FIR Morphing"]
        T1_2["2. Non-Newtonian Polymer Rheology & Flatness Flow Compensation"]
        T1_3["3. Closed-Form C^4 Quintic Splines & 4 kHz Kinodynamic Arc-Length"]
    end
    subgraph MediumHard["Tier 2: Embedded Systems & Memory Architecture"]
        T2_1["4. Out-of-Core 16MB DRAM Slicer Topology & Sweep-Plane Execution"]
        T2_2["5. Cache-Aligned 64-byte .vir Binary Stream & O(1) PLR Journaling"]
        T2_3["6. Tri-Core Hardware Partitioning (A7 DMA, M4F Step Engine, E-Board)"]
    end
    subgraph Medium["Tier 3: Simulation & Safety Governors"]
        T3_1["7. Transient 1D/2D Thermal Non-Equilibrium & Reptation Healing"]
        T3_2["8. Multi-Parameter Safety Observer & Watchdog Brownout Recovery"]
    end
    subgraph Frontend["Tier 4: Inspection, Telemetry & Web Viewer"]
        T4_1["9. Native .vir Spline Hardware Stream Deserializer in WebGL"]
        T4_2["10. High-Fidelity Multiphysics Visualizer & Telemetry Heatmaps"]
    end

    T1_1 --> T1_2 --> T1_3 --> T2_1 --> T2_2 --> T2_3 --> T3_1 --> T3_2 --> T4_1 --> T4_2
```

---

## Tier 1: Real-Time Hard Multiphysics & Control (Highest Difficulty)

### Task 1: Spatially-Varying CoreXY Structural Modal Map & Glitch-Free FIR Shaper Cross-Fading (Pillar 3)
* **Complexity**: Extreme (Continuously varying 2D mass-spring-damper PDE, real-time matrix inversion, non-stationary DSP filtering).
* **Target Crates**: `crates/vectra-motion`, `crates/vectra-mcu-tool`.
* **Status**: Complete (`CoreXySpatialModalTensor`, 161-tap centered ZVD Cubic Lagrange FIR synthesis with invariant 20.0 ms group delay, energy-preserving delay-line morphing, and 4 kHz `ToolheadSkyhookKalmanFilter` + TMC2209 `IRUN` modulation).
* **Specific Issues & Deliverables**:
  1. **Continuous 2D Spatial Stiffness Tensor $K(x,y)$**:
     - Compute dynamic belt lengths $L_1(x,y) = x+y+L_{c1}$ and $L_2(x,y) = (W-x)+y+L_{c2}$.
     - Map natural resonant frequencies $\omega_{n,x}(x, y)$ and $\omega_{n,y}(x, y)$ dynamically across the $220 \times 220$ mm bed without table lookup quantization.
  2. **Energy-Preserving Glitch-Free FIR Cross-Fader**:
     - Standard input shapers produce step impulses or phase discontinuities when filter coefficients morph mid-motion.
     - Implement internal delay-line state transformation $\mathbf{x}[n]$ ensuring zero phase jumps and zero velocity spikes at $4\text{ kHz}$ ($250\ \mu\text{s}$).
  3. **4 kHz Skyhook Active Damping Loop**:
     - Ingest real-time SPI acceleration from the toolhead LIS2DW12 sensor.
     - Fuse state estimates via Kalman filter and inject damping compensation forces directly into motor current command registers before TMC2209 DMA pulse train generation.

### Task 2: Non-Newtonian Polymer Melt Rheology & Differential Flatness Flow Control (Pillar 2)
* **Complexity**: Very High (Nonlinear fluid dynamics, temperature-dependent viscosity shear thinning, time-delay differential equations).
* **Target Crates**: `crates/vectra-motion/src/melt_pool_physics.rs`, `crates/vectra-motion/src/proactive_controller.rs`.
* **Status**: Complete (`RheologyProfile` with WLF/Arrhenius TTS shifts, Weissenberg-Rabinowitsch wall shear, Bagley entrance correction, Tanner Barus die swell, `FixedPointRheologyLut` Q16.16 $O(1)$ evaluator, and 3rd-order differential flatness backpressure inversion).
* **Specific Issues & Deliverables**:
  1. **Carreau-Yasuda & Arrhenius/WLF Constitutive Equation**:
     - Formulate $\eta(\dot{\gamma}, T) = a_T \eta_0 \left(1 + (\lambda a_T \dot{\gamma})^a\right)^{\frac{n-1}{a}}$.
     - Eliminate transcendental floating-point evaluation overhead using SIMD / fixed-point approximations suitable for ARM Cortex-A7 and Cortex-M4F hardware.
  2. **Barus Die Swell & Elastic Recovery Compensation**:
     - Compute extrudate swelling ratio $B = \frac{D_e}{D_0} = \left[ 1 + \frac{1}{2} \left( \frac{\tau_w}{G} \right)^2 \right]^{1/6}$.
     - Dynamically adjust extrusion width and bead profile to avoid over-extrusion at corners and start points.
  3. **Differential Flatness Backpressure Inversion $\Delta P(t)$**:
     - Replace reactive linear advance ($k \cdot v$) with proactive flat-output derivation of pressure gradient and elastic compliance $C_{fluid}$:
       $$Q_{in}(t) = Q_{out}(t) + C_{fluid} \frac{d\Delta P}{dt} + \tau_{melt} \frac{d Q_{out}}{dt}$$
     - Drive extruder motor steps strictly ahead of toolhead acceleration curves.

### Task 3: Analytical $C^4$-Continuous Quintic Splines & 4 kHz Kinodynamic Arc-Length Parameterization (Pillar 1)
* **Complexity**: Very High (Higher-order differential geometry, quintic root finding under hard $250\ \mu\text{s}$ cycle budget).
* **Target Crates**: `crates/vectra-motion/src/spline_evaluator.rs`, `crates/vectra-motion/src/lookahead_planner.rs`.
* **Status**: Complete (`solve_pentadiagonal_c4_bspline_segments` $O(N)$ Thomas solver, `horner_quintic_jet_3d`, 5th-order Taylor-Horner & 3-point Gauss-Legendre Newton-Raphson arc-length inversion, and closed-form curvature/jerk ceilings).
* **Specific Issues & Deliverables**:
  1. **$C^4$-Continuous Quintic Monomial Segments**:
     - Represent trajectories as $\mathbf{P}(u) = \sum_{k=0}^5 \mathbf{a}_k u^k$ for $u \in [0, 1]$.
     - Enforce zero jerk derivative ($C^4$ continuity) across knot boundaries to eliminate mechanical resonance excitation.
  2. **Analytical Closed-Form Curvature & Kinodynamic Ceilings**:
     - Compute continuous curvature $\kappa(u) = \frac{\|\mathbf{P}'(u) \times \mathbf{P}''(u)\|}{\|\mathbf{P}'(u)\|^3}$.
     - Determine centripetal acceleration and jerk ceilings: $v_{\max}(u) = \min\left(v_{axial}, \sqrt{\frac{a_{n,\max}}{\kappa(u)}}, \sqrt[3]{\frac{j_{n,\max}}{\kappa^2(u)}}\right)$.
  3. **Real-Time Arc-Length Inversion $u(s)$ without Transcendental Bottlenecks**:
     - Implement 5th-order Gauss-Legendre quadrature with 2-iteration Newton-Raphson refinement:
       $$u_{i+1} = u_i - \frac{S(u_i) - s}{\|\mathbf{P}'(u_i)\|}$$
     - Must guarantee deterministic convergence within $\le 45\ \mu\text{s}$ per tick on the Cortex-M4F.

---

## Tier 2: Embedded Systems & Memory Architecture (High Complexity)

### Task 4: Out-of-Core Sweep-Plane Topological Slicer within Strict 16.00 MB RAM Budget (Pillar 5)
* **Complexity**: High (Radix-sorted streaming geometry, topological edge reconstruction without full in-memory mesh loading).
* **Target Crates**: `crates/tessera-slicer`, `crates/vectra-cli`.
* **Status**: Complete (`ActiveSweepPlaneHorizon`, topological fixed-point stitching, $C^4$ quintic spline synthesis, Tanner Barus die-swell compensation, $\le 16.00\text{ MB}$ budget, Benchy slice verified).
* **Specific Issues & Deliverables**:
  1. **Strict 16.00 MB DRAM Carve-Out Execution**:
     - The Allwinner T113-S3 has only 128 MB total SIP DDR3; TesseraSlice is allocated a strict 16.00 MB working set.
     - Implemented `ActiveSweepPlaneHorizon` with dynamic active-triangle table (ATT) sliding window, $z_{\min}$ sorting, and proactive triangle eviction.
     - Sliced 225,706-triangle 3D Benchy (316 layers) with maximum working set of 9.04 MB ($\le 16.00\text{ MB}$ hard limit).
  2. **Monotonic Sweep-Plane Contour Assembly & Topological Fixed-Point Stitching**:
     - Implemented `stitch_segments_topological_fixed_point` with $20\,\mu\text{m}$ primary grid and $100\,\mu\text{m}$ fallback grid in `BTreeMap`.
     - Heals micro-gaps up to $0.25\text{ mm}$ while enforcing strict loop closure thresholds ($\le 0.50\text{ mm}$ in slicer contour stitcher, $\le 0.80\text{ mm}$ in G-code loop closure) to completely prevent false-closure jump extrusions across islands.
     - Prunes degenerate zero-area contours ($< 10^{-4}\text{ mm}^2$) and collinear spikes ($< 3$ vertices).
  3. **Analytical $C^4$-Continuous Quintic Spline Generation**:
     - Monomial quintic curve fit enforcing $C^4$ analytical continuity across internal knots.
     - Integrated Tanner's viscoelastic Barus die-swell ratio $B = \left[1 + \frac{1}{2}(s_R)^2\right]^{1/6} \in [1.00, 1.35]$ and dynamic E-advance flow compensation ($1.0 / B$).

### Task 5: Cache-Aligned 64-byte `.vir` Binary Stream & $O(1)$ Power-Loss Recovery Journaling (Pillar 5)
* **Complexity**: High (Zero-copy serialization, MMU page-alignment, flash endurance lifecycle safety).
* **Target Crates**: `crates/vectra-core/src/vectra_ir.rs`, `crates/tessera-export/src/vir_container.rs`, `crates/vectra-safety/src/plr_journal.rs`.
* **Status**: Complete (`VirSegmentPacket128`, `VirCompactPacket64`, `VirLayerIndexEntry64`, `VirFileHeader64` with `#[repr(C, align(64))]`, and $O(1)$ `PlrJournalRecord::compute_vir_stream_byte_offset` recovery).
* **Specific Issues & Deliverables**:
  1. **64-byte Cache-Aligned Spline Packet (`VectraIrQuinticSplinePacket`)**:
     - Match Cortex-A7 L1/L2 cache line size (64 bytes).
     - Store packed 16-bit fixed-point monomial polynomial coefficients, pressure feedforward tags, and thermal dynamic bounds.
  2. **$O(1)$ Time-Complexity Power-Loss Recovery (PLR)**:
     - On brownout interrupt (PVD / voltage comparator trip within $1.2\text{ ms}$ capacitor hold-up):
       Directly write 32-byte non-volatile state (active spline ID, arc parameter $u$, heater duty cycles) to ferroelectric RAM / high-speed SPI Flash without file table traversal.

### Task 6: Tri-Processor IPC & Hardware Partitioning (A7 $\leftrightarrow$ M4F $\leftrightarrow$ Toolhead)
* **Complexity**: High (Lock-free circular DMA rings, COBS framing, CRC32 hardware offload, 4 kHz tick synchronization).
* **Target Crates**: `crates/vectra-core/src/cobs_wire.rs`, `firmware/mainboard`, `firmware/toolhead`, `firmware/host`.
* **Status**: Complete (4 kHz TIM1 DMA double-buffered STEP/DIR engine on N32G455VEL7, 3.0 Mbaud COBS wire framing with Castagnoli CRC-32C, and bare-metal ELF cross-compilation verified).
* **Specific Issues & Deliverables**:
  1. **Deterministic DMA Step Generation**:
     - Mainboard N32G455VEL7 Timer DMA double-buffering at 4 kHz for TMC2209 STEP/DIR generation.
  2. **Zero-Drop COBS Frame Bus**:
     - Inter-board UART at 3.0 Mbaud with hardware-accelerated CRC-32 verification and sub-microsecond jitter tolerances.

---

## Tier 3: Simulation & Safety Governors (Medium-High Complexity)

### Task 7: Transient 1D/2D Thermal Non-Equilibrium & Reptation Healing Simulation (Pillar 4)
* **Complexity**: Medium-High (Transient heat transfer PDEs, phase change enthalpy, de Gennes polymer reptation dynamics).
* **Target Crates**: `crates/tessera-slicer/src/aero_thermal.rs`, `crates/vectra-safety/src/thermal_observer.rs`.
* **Status**: Complete (`ThermalVoxelState`, `churchill_bernstein_h_conv`, Strang-Marchuk `step_thermal_voxel_semi_implicit`, De Gennes reptation healing $D_h(t)$, and `solve_dynamic_fan_pwm`).
* **Specific Issues & Deliverables**:
  1. **1D Finite-Difference Cross-Track Cooling Model**:
     - Discretize road temperature: $\rho c_p \frac{\partial T}{\partial t} = k \frac{\partial^2 T}{\partial z^2} - \frac{h_{conv} P}{A_c}(T - T_{amb}) - \frac{\epsilon \sigma P}{A_c}(T^4 - T_{amb}^4)$.
  2. **De Gennes Reptation Degree of Healing ($D_h$)**:
     - Integrate healing ratio at weld interfaces: $D_h(t) = \int_0^t \left( \frac{1}{\tau_{rep}(T(t'))} \right)^{1/4} dt'$.
     - Predict interlayer bond strength in real time and trigger dynamic fan throttle if $T < T_g$.

### Task 8: Full-Envelope Safety Observer & Model Predictive Thermal Runaway Guard
* **Complexity**: Medium-High (Multi-state observer, non-linear system identification).
* **Target Crates**: `crates/vectra-safety/src/thermal_runaway.rs`, `crates/vectra-safety/src/power_governor.rs`, `crates/vectra-safety/src/thermal_observer.rs`.
* **Status**: Complete (`KalmanHeaterCoreObserver` 2-state discrete-time Kalman filter with decoupling detection $\le 500\text{ ms}$, fault code `0x204`, and `PowerGovernor` peak envelope arbitration).
* **Specific Issues & Deliverables**:
  1. **Kalman Filter Observer for Heater Core vs Sensor Junction (`KalmanHeaterCoreObserver`)**:
     - 2-state discrete-time Kalman filter modeling ceramic core temperature $T_{\text{core}}$ ($C_{\text{core}} = 3.2\text{ J/K}$) and sensor junction $T_{\text{sensor}}$ ($C_{\text{sensor}} = 5.6\text{ J/K}$) under $50\text{ W}$ ceramic cartridge heat input.
     - Physics-based thermal dynamics: advective polymer loss $\dot{Q}_{\text{adv}}$, fan-speed dependent thermal resistance $R_{\text{eff}}(u_{\text{fan}})$, state transition matrix $F$, process noise $Q$, measurement noise $R$, and covariance prediction/update.
     - Innovation residual and dynamic divergence tracking detects heater cartridge detachment or thermistor decoupling within $\le 500\text{ ms}$ (tripping at $400\text{ ms}$ with fault code `0x204`) before thermal runaway occurs.
  2. **Total Power Governor (`PowerGovernor`)**:
     - Arbitrate 350 W peak power supply envelope between heated bed, nozzle heater, and high-speed stepper drivers to prevent PSU voltage sag.

---

## Tier 4: Inspection, Telemetry & WebGL Viewer (Medium Complexity)

### Task 9: Native `.vir` Binary Spline Deserializer & Evaluator for WebGL Viewer
* **Complexity**: Medium (Binary parser, WebGL shader curve evaluation, continuous polynomial rendering).
* **Target Files**: `viewer/main.js`, `crates/tessera-export/src/vir_container.rs`.
* **Status**: Complete (`parseVirContainer` requires VIRC codec 1 / VPB1 packets, with strict validation, random access, Horner quintic evaluation, dynamic sub-segmentation, and RGB565 thumbnail synthesis).
* **Specific Issues & Deliverables**:
  1. **Direct binary parsing of `.vir` container in JavaScript**:
     - Deserializes the indexed `VIRC` archive as a 24B header, 32B layer-index entries, one 16B VPB1 header per nonempty layer, 108 payload bytes per packet, and an 8B footer. Empty layers have index entries but no packet block. Raw codec 0, VPR1 codec 2, unknown codecs, and legacy hex/chord streams are rejected.
     - Extracts per-packet monomial quintic polynomial coefficients ($c_0..c_5$ for X, Y, Z), area polynomials, timing ticks, and feedforward flags.
  2. **Parametric spline curve evaluation via Horner's method**:
     - Evaluates $\mathbf{P}(u) = c_0 + u(c_1 + u(c_2 + u(c_3 + u(c_4 + u \cdot c_5))))$ dynamically.
     - Performs adaptive curve sub-segmentation ($M=8$ sub-segments for true non-linear curved splines; $M=1$ for linear / zero higher-order polynomials; $M=4$ high-packet threshold for smooth browser performance).
     - Live 80x60 RGB565 thumbnail synthesis onto `#gx-thumb-canvas` and job metadata card population.

### Task 10: Multiphysics Telemetry Heatmaps & Intra-Layer Flow Analytics
* **Complexity**: Medium (Shader visualizations, color-map LUTs, dynamic playback state machines).
* **Target Files**: `viewer/index.html`.
* **Status**: Complete (8 balanced heatmap visualization modes including Churchill-Bernstein forced convection, De Gennes reptation healing, and Carreau-Yasuda-Bagley backpressure & die swell).
* **Specific Issues & Deliverables**:
  1. **Multiphysics Heatmap Overlays**:
     - Added dedicated UI controls and color gradients for `Weld Healing (Dh)` and `Backpressure / Swell`.
     - **Churchill-Bernstein Forced Convection**: Evaluates local air flow $v_{\text{air}} = 0.25 + 4.25(\text{PWM}/255)\ \text{m/s}$, Reynolds $\text{Re}_D$, Nusselt $\text{Nu}_D$, convective coefficient $h_{\text{conv}}$, and weld interface contact temperature $T_{\text{interface}}$.
     - **De Gennes Reptation Weld Healing**: Integrates degree of polymer interface healing $D_h(t) \in [0, 1]$ based on reptation relaxation time $\tau_{\text{rep}}(T)$, providing quantitative interlayer adhesion bond assessment.
     - **Carreau-Yasuda Melt Backpressure & Barus Die Swell**: Computes apparent shear rate $\dot{\gamma}_a$, non-Newtonian viscosity $\eta$, nozzle pressure drop $\Delta P \in [0, 30]\ \text{MPa}$, and Tanner's viscoelastic Barus die swell ratio $B \in [1.00, 1.35]$.
  2. **Layer-by-layer animated playback & Resilience Fallbacks**:
     - Full interactive scrubber, playback loop, and synchronized telemetry legend bars.
     - Offline / fetch-failure procedural calibration model generator ensuring 3D WebGL canvas remains fully operational under any network condition.

---

## Tier 5: Phase 3 — Sub-Second Slicing, Zero Micro-Stutter & Firmware Belt/Pole VFA Cancellation

### Task 11: 10×–20× Faster Slicing Engine & Curvature-Adaptive $C^4$ Spline Coalescing
* **Complexity**: High (Computational geometry optimization, spatial indexing, pentadiagonal B-spline coalescing).
* **Target Crates**: `crates/tessera-slicer/src/mesh_slicer.rs`, `crates/tessera-slicer/src/gyroid_infill.rs`, `crates/tessera-slicer/src/overhang_support.rs`, `crates/tessera-slicer/src/variable_width.rs`, `crates/tessera-slicer/src/ecs_world.rs`, `crates/tessera-slicer/src/pipeline.rs`.
* **Status**: Complete (`coalesce_bead_knots_adaptive`, $O(S)$ scanline + spatial-hash Gyroid stitcher, $O(N_{\text{tri}})$ indexed overhang/layer schedules, $O(V)$ spatial-grid medial axis, $O(V+E)$ Kahn sort; 3D Benchy CPU slice time reduced to $3.41\text{ s}$ and `.vir` container compressed from $141\text{ MB}$ to $28\text{ MB}$).
* **Specific Issues & Deliverables**:
  1. **Curvature-Adaptive Ramer-Douglas-Peucker (RDP) + Multi-Span $C^4$ Quintic Spline Coalescing**:
     - Coalesce dense triangle-intersection micro-chords ($\Delta s \approx 10\text{--}50\,\mu\text{m}$) into macro-spans ($1.0\text{--}3.5\text{ mm}$) bounded by a strict chordal/Hermite deviation tolerance ($\varepsilon_{\text{chord}} \le 4\,\mu\text{m}$) prior to quintic spline encoding.
     - Reduces `.vir` packet count and container size by **5×** on full 3D Benchy (from 944,551 packets / 141 MB down to 219,072 packets / 28 MB) and **6×–10×** on curved perimeters while eliminating sub-tick packet starvation.
  2. **$O(S)$ Fixed-Point Spatial Hash Chaining & Scanline Interval Clipping in `gyroid_infill.rs`**:
     - Replace the per-segment `point_in_polygon` ray-casts and $O(S^2)$ triple-nested segment chaining loop (`gyroid_infill.rs`) with row-wise sorted X-interval scanline tables and $O(S)$ quantized fixed-point spatial hash stitching.
  3. **Single-Pass Overhang & Curvature Indexing (`overhang_support.rs`, `adaptive_layers.rs`)**:
     - Pre-index overhang seed triangles and Z-band normal variance once during Pass 1 rather than scanning all $N_{\text{tri}}$ triangles on every layer ($O(N_{\text{tri}} + L \cdot N_{\text{pillars}})$ instead of $O(L \cdot N_{\text{tri}})$).
  4. **$O(V)$ Spatial-Grid Medial Axis (`variable_width.rs`) & $O(V + E)$ Flat-Array Kahn's Topological Sort (`ecs_world.rs`)**:
     - Accelerate opposite-wall medial-axis distance queries via a uniform 2D spatial grid and replace `BTreeMap` + `Vec::remove(0)` in `SliceWorld::topological_sort_entities` with flat CSR-style adjacency slices.

### Task 12: Zero Micro-Stutter Motion Pipeline & Persistent Sub-Step DDS Phase Accumulation
* **Complexity**: High (Hard real-time fractional phase accumulation, cross-packet arc-length continuity, DMA sub-tick timing).
* **Target Crates**: `crates/vectra-motion/src/spline_evaluator.rs`, `crates/vectra-mcu-main/src/step_dma.rs`.
* **Status**: Complete (`PersistentStepDdsState` Q16.16 phase accumulation across $250\,\mu\text{s}$ DMA frames and `CrossPacketSplineEvaluator` fractional tick carryover).
* **Specific Issues & Deliverables**:
  1. **Persistent Fractional Step DDS Accumulator (`PersistentStepDdsState`)**:
     - Eliminate the $4\text{ kHz}$ periodic Bresenham error reset (`err_x = 0`, `err_y = 0` every $250\,\mu\text{s}$ frame) in `encode_subtick_pbsc_masks` (`crates/vectra-mcu-main/src/step_dma.rs`).
     - Maintain continuous `Q16.16` fractional step phase and DDS accumulator state across $250\,\mu\text{s}$ frame boundaries so step pulse intervals never exhibit $4\text{ kHz}$ beat jitter.
  2. **Cross-Packet Fractional Tick & Arc-Length Continuity (`CrossPacketSplineEvaluator`)**:
     - Carry fractional tick time $\Delta t_{\text{rem}} \in [0, 250\,\mu\text{s})$ across `VectraIrQuinticSplinePacket` transitions so sub-millimeter spline spans never suffer integer-tick duration rounding jitter.

### Task 13: Firmware & Slicer Active Cancellation of Belt Tooth-Engagement & Motor Pole-Cogging VFA (`vfa.md` Reference)
* **Complexity**: Very High (Four-stage cross-domain VFA pipeline: SpreadCycle chopper coordinate-descent autotuning, 3.2 kHz `ADXL345` IQ lock-in demodulation, 144 MHz timer `ARR` step-interval phase modulation, 1-bit Sigma-Delta `MSLUT` encoding, Luenberger melt observer, and slicer-level CoreXY ray-angle notch repulsion & Z-monotonic brick weaving).
* **Target Crates**: `crates/vectra-mcu-main/src/tmc2209.rs`, `crates/vectra-mcu-tool/src/adxl345_lockin.rs`, `crates/vectra-mcu-tool/src/luenberger_observer.rs`, `crates/vectra-motion/src/vfa_compensator.rs`, `crates/tessera-slicer/src/tessera_vfa_and_brick.rs`.
* **Status**: Complete (Full 4-stage `vfa.md` reference architecture implemented, tested, and verified on bare-metal targets).
* **Specific Issues & Deliverables**:
  1. **Stage 1 — TMC2209 SpreadCycle Chopper Analytical & Coordinate-Descent Autotuner (`tmc2209.rs`)**:
     - Implements `ChopConfParams`, `read_mscnt_phase` (`0x6A`), `analytical_ad5m_chopper_seed` (`41.67 kHz > 30 kHz` ultrasonic threshold, `TBL=1, TOFF=3, vsense=true, mres=4, intpol=false`), and Trinamic AN-001 3-stage `coordinate_descent_chopper_tune`.
  2. **Stage 2 — 3.2 kHz Toolhead `ADXL345` Synchronous IQ Lock-In Demodulator & `HotendLuenbergerObserver` (`adxl345_lockin.rs`, `luenberger_observer.rs`)**:
     - Implements 3200 Hz `ADXL345` software SPI config (`eboard:PA4` CS, `eboard:PA5` SCLK, configurable `MOSI`/`MISO`), `AccelEllipsoidCal`, zero-heap 120-byte `SpatialLockInDemodulator` across $[2.0, 1.0, 0.8, 0.4, 0.2]\text{ mm}$, and 2-state `HotendLuenbergerObserver` ($[T_{\text{block}}, \hat{T}_{\text{melt}}]^T$) on the 50 W `eboard:PA8`/`PA0` nozzle assembly.
  3. **Stage 3 — Real-Time Step-Interval (`ARR`) Phase Modulator & 1-Bit Sigma-Delta `MSLUT` Encoder (`vfa_compensator.rs`)**:
     - Implements `VfaAxisCompensator` (`sync_from_mscnt`, smooth `fast_atan(v / v_dir)` directional asymmetry, inductive lead $\arctan(\omega_e L_0 / R)$, speed smoothstep decay over $[135, 175]\text{ mm/s}$, and 144 MHz `TIM1`/`TIM8` `modulate_timer_arr` at $6.9\text{ ns}$ resolution) for stock UART TMC2209 drivers, plus 1-bit Sigma-Delta `encode_custom_mslut` (`< 0.50 LSB` error) for SPI driver upgrades (`TMC2130`/`2240`/`5160`), `CubicKinematicSplineFrame24`, and `compute_corexy_belt_stiffness_tensor`.
  4. **Stage 4 — Slicer CoreXY Ray-Angle Resonance Notch Repulsion & Interlocking Brick Weaver (`tessera_vfa_and_brick.rs`)**:
     - Implements `optimize_corexy_segment_speed` (repelling per-motor speeds $|v_A|, |v_B|$ out of the $[38.0, 98.0]\text{ mm/s}$ resonance band) and `plan_interlocking_brick_layer` (collision-free Z-monotonic even-then-odd schedule with slant void-fill flow boost $\kappa_{\text{brick}}(\alpha) = 1.05 + 0.06\sin|\alpha|$).

### Task 14: Dual-Outlet Thermofluidics, Auto-Brim Thermal Length Solver & Elephant Foot Compensation (`air.md` Reference)
* **Complexity**: Medium-High (Thermofluidic vs. CAM decoupling, second-moment height-to-area auto-brim solver, EFC-coupled outer/inner brim generation).
* **Target Crates**: `crates/tessera-slicer/src/adhesion.rs`, `crates/tessera-slicer/src/lib.rs`.
* **Status**: Complete (`FilamentThermalMaterial`, `BrimTopologyMode`, `AutoBrimSolver`, `ElephantFootCompensator`, `DualDuctConvectionController`, and `calibrate_flow_ratio_yolo` implemented and tested).
* **Specific Issues & Deliverables**:
  1. **Dual-Outlet Part Cooling Hardware (`eboard:PB5`) vs. Slicer Adhesion Decoupling (`DualDuctConvectionController`)**:
     - Models the AD5M's bifurcated dual-outlet cooling duct driven by a single logical PWM signal on `eboard:PB5` (`M106 P0 S<0..255>`), strictly enforcing `M107` (`PWM = 0`) on `layer_idx == 0` so the first layer and brim remain above $T_g$ to bond with the PEI sheet.
  2. **Auto-Brim Calculation & Brim Width vs. Line Count Solver (`AutoBrimSolver`, `FilamentThermalMaterial`)**:
     - Evaluates base diagonal thermal length $L_{\text{thermal}}$, material reference thermal length ($\text{PC} = 40$, $\text{ABS/PA-CF} = 100$, $\text{PLA/PETG} = 150$, $\text{TPU} = 1000$), material adhesion coefficient ($\text{default} = 1.0$, $\text{PETG/PCTG} = 2.0$, $\text{TPU} = 0.5$), and height-to-area mechanical leverage, enforcing the $\min(18.0\text{ mm}, 1.5 \times L_{\text{thermal}})$ cap and $< 5.0\text{ mm}$ truncation rule.
  3. **Elephant Foot Compensation (EFC) & `brim_use_efc_outline` Coupling (`ElephantFootCompensator`, `BrimTopologyMode`)**:
     - Implements linear EFC decay $\text{EFC}(l) = D_{\text{input}} \cdot (1 - l / L_{\text{input}})$, `brim_use_efc_outline` (attaching outer and inner brims directly to the EFC-shrunk first-layer outline with configurable `brim_object_gap_mm`), and YOLO / Archimedean Chords flow ratio calibration $F_{\text{new}} = F_{\text{old}} \cdot \frac{100 + m}{100}$.

