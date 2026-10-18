## 2026-10-18T03:27:46Z
You are worker_m1, the implementation worker for Milestone 1: Hardware Vectors & Homing Parity.
Working directory: /root/code/.agents/teamwork/worker_m1
Workspace root: /root/code
Identity: teamwork_preview_worker

MANDATORY INTEGRITY WARNING:
DO NOT CHEAT. All implementations must be genuine. DO NOT hardcode test results, create dummy/facade implementations, or circumvent the intended task. A teamwork_preview_auditor will independently verify your work. Integrity violations WILL be detected and your work WILL be rejected.

OBJECTIVE:
Implement the complete specification for Milestone 1 across five components:
1. Mainboard & Toolhead Vector Tables & Registers:
   - `crates/vectra-mcu-main/src/registers.rs`: Add `ExtiRegisterBlock` (at `0x4001_0400`).
   - `crates/vectra-mcu-main/src/boot.rs`: Add `VECTOR_EXTI15_10_IRQ_SLOT` (`16 + 40`), `EXTI15_10_IRQHandler` mapping to `PB15` (Z physical limit switch at $Z=220\text{ mm}$) and `!PB14` (filament runout), with atomic write-1-to-clear in `exti.pr`. Update `compute_vector_table_image` and `__VECTOR_TABLE`.
   - `crates/vectra-mcu-tool/src/registers.rs`: Add `ExtiRegisterBlock` and `ToolDma1RegisterBlock`.
   - `crates/vectra-mcu-tool/src/interrupts.rs`: Add `on_exti1_pa1_fifo_watermark_irq`.
   - `crates/vectra-mcu-tool/src/boot.rs`: Add `VECTOR_EXTI1_IRQ_SLOT` (`16 + 7`), `EXTI1_IRQHandler`, static `SPI1_DMA_RX_BUFFER: [u8; 6]`, and volatile read + TCIF2 clear in `SPI1_DMA_IRQHandler`. Update `compute_vector_table_image` and `__VECTOR_TABLE`.
2. Mainboard Opcode `0xB2` Dispatch:
   - `crates/vectra-mcu-main/src/protocol_executive.rs`: Dispatch opcode `0xB2` to `bed_leveling.begin_probe_point(grid_x, grid_y, &mut u7_tx_buf)`.
3. Mainboard Sustained Snag Force Window:
   - `crates/vectra-mcu-main/src/bed_leveling.rs`: In `on_h7_telemetry_sample`, monitor consecutive samples with $|F| > 300\text{ g}$. Trigger `FaultOverload` when sustained $> 250\text{ ms}$ ($\ge 26$ consecutive 100 Hz samples), alongside instantaneous $\ge 650\text{ g}$ check.
4. Mandatory `Z -> X -> Y` Homing Sequence:
   - `crates/vectra-host/src/homing_coordinator.rs`: Enforce strict 3-phase homing:
     - Phase 1: Seek Z limit switch on `PB15` at 25 mm/s, retract 5 mm, fine latch at 2.5 mm/s ($Z=220.0\text{ mm}$).
     - Phase 2: CoreXY X seek to `!eboard:PA15` ($X=110.0\text{ mm}$).
     - Phase 3: CoreXY Y seek to `!eboard:PB11` ($Y=110.0\text{ mm}$).
     - Invariant: CoreXY interrupts received before Z is latched are ignored.
5. Bed Mesh Surface Interpolation:
   - `crates/vectra-motion/src/bed_mesh.rs`: Implement `BedMeshGrid<const N: usize>` supporting $4 \times 4$ and $5 \times 5$ grids with bicubic Hermite spline interpolation $Z(u, v) = \mathbf{U} \mathbf{H} \mathbf{P} \mathbf{H}^T \mathbf{V}^T$ and configurable $Z_{fade} = 10.0\text{ mm}$.
   - `crates/vectra-motion/src/lib.rs`: Export `pub mod bed_mesh;` and add unit tests.

EXCLUSIVE FILE OWNERSHIP:
You own and may edit the following files:
- `crates/vectra-mcu-main/src/registers.rs`
- `crates/vectra-mcu-main/src/boot.rs`
- `crates/vectra-mcu-main/src/protocol_executive.rs`
- `crates/vectra-mcu-main/src/bed_leveling.rs`
- `crates/vectra-mcu-main/src/lib.rs`
- `crates/vectra-mcu-tool/src/registers.rs`
- `crates/vectra-mcu-tool/src/boot.rs`
- `crates/vectra-mcu-tool/src/interrupts.rs`
- `crates/vectra-mcu-tool/src/lib.rs`
- `crates/vectra-host/src/homing_coordinator.rs`
- `crates/vectra-host/src/lib.rs`
- `crates/vectra-motion/src/bed_mesh.rs`
- `crates/vectra-motion/src/lib.rs`
Do NOT edit any files outside this set (especially do NOT touch `tests/`, which is owned by `test_writer_e2e`).
