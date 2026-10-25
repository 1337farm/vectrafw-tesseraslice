# Prioritized Implementation Roadmap: VectraFW & TesseraSlice

This document provides the prioritized implementation roadmap and engineering TODO list for the **VectraFW** and **TesseraSlice** architecture on the Flashforge Adventurer 5M platform, derived from the mathematical foundations in [`RESEARCH_SPEC.md`](./RESEARCH_SPEC.md).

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
* **Specific Issues & Deliverables**:
  1. **Strict 16.00 MB DRAM Carve-Out Execution**:
     - The Allwinner T113-S3 has only 128 MB total SIP DDR3; TesseraSlice is allocated a strict 16.00 MB working set.
     - Ingest gigabyte-scale STL/3MF files using memory-mapped I/O and external radix sort on triangle $Z_{\min}$.
  2. **Monotonic Sweep-Plane Contour Assembly**:
     - Active Triangle Table (ATT) dynamic heap: maintain only triangles intersecting current interval $[Z_k, Z_k + \Delta Z]$.
     - Replace polygon rasterization clipping with exact fixed-point topological segment stitching to prevent zero-area or orphan floating artifacts (such as the Benchy chimney bug).

### Task 5: Cache-Aligned 64-byte `.vir` Binary Stream & $O(1)$ Power-Loss Recovery Journaling (Pillar 5)
* **Complexity**: High (Zero-copy serialization, MMU page-alignment, flash endurance lifecycle safety).
* **Target Crates**: `crates/vectra-core/src/vectra_ir.rs`, `crates/tessera-export/src/vir_container.rs`, `crates/vectra-safety/src/plr_journal.rs`.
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
* **Specific Issues & Deliverables**:
  1. **1D Finite-Difference Cross-Track Cooling Model**:
     - Discretize road temperature: $\rho c_p \frac{\partial T}{\partial t} = k \frac{\partial^2 T}{\partial z^2} - \frac{h_{conv} P}{A_c}(T - T_{amb}) - \frac{\epsilon \sigma P}{A_c}(T^4 - T_{amb}^4)$.
  2. **De Gennes Reptation Degree of Healing ($D_h$)**:
     - Integrate healing ratio at weld interfaces: $D_h(t) = \int_0^t \left( \frac{1}{\tau_{rep}(T(t'))} \right)^{1/4} dt'$.
     - Predict interlayer bond strength in real time and trigger dynamic fan throttle if $T < T_g$.

### Task 8: Full-Envelope Safety Observer & Model Predictive Thermal Runaway Guard
* **Complexity**: Medium-High (Multi-state observer, non-linear system identification).
* **Target Crates**: `crates/vectra-safety/src/thermal_runaway.rs`, `crates/vectra-safety/src/power_governor.rs`.
* **Specific Issues & Deliverables**:
  1. **Kalman Filter Observer for Heater Core vs Sensor Junction**:
     - Detect heater cartridge detachment or thermistor drift within $500\text{ ms}$ before thermal runaway occurs.
  2. **Total Power Governor**:
     - Arbitrate 350 W peak power supply envelope between heated bed, nozzle heater, and high-speed stepper drivers to prevent PSU voltage sag.

---

## Tier 4: Inspection, Telemetry & WebGL Viewer (Medium Complexity)

### Task 9: Native `.vir` Binary Spline Deserializer & Evaluator for WebGL Viewer
* **Complexity**: Medium (Binary parser, WebGL shader curve evaluation, continuous polynomial rendering).
* **Target Files**: `viewer/index.html`, `crates/tessera-export/src/vir_container.rs`.
* **Specific Issues & Deliverables**:
  1. Direct binary parsing of `.vir` container in JavaScript/Wasm.
  2. WebGL parametric spline curve tessellation via GPU vertex shaders, bypassing discrete polygon approximations.

### Task 10: Multiphysics Telemetry Heatmaps & Intra-Layer Flow Analytics
* **Complexity**: Medium (Shader visualizations, color-map LUTs, dynamic playback state machines).
* **Target Files**: `viewer/index.html`.
* **Specific Issues & Deliverables**:
  1. Render dynamic thermal dissipation, weld healing index ($D_h$), and backpressure $\Delta P(t)$ as selectable overlays.
  2. Layer-by-layer animated playback synchronized with feedforward fan PWM states.
