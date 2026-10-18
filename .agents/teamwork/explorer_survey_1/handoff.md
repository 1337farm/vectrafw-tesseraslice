# Handoff Report: Bare-Metal Firmware and Hardware Subsystems Survey

## 1. Observation

### 1.1 Tool Execution and Test Verification
- **Workspace Build & Unit Tests**: Command `cargo test --workspace` executed synchronously across all 9 workspace crates.
  - Output summary:
    - `vectra_core`: 8 integration tests in `klipper_parity_test.rs` passed (100%).
    - `vectra_host`: 23 unit tests passed (100%), 1 integration test passed.
    - `vectra_mcu_main`: 15 unit tests passed (100%).
    - `vectra_mcu_tool`: 10 unit tests passed (100%).
    - `vectra_motion`: 13 unit tests passed (100%).
    - `vectra_safety`: 10 unit tests passed (100%).
    - `tessera_slicer`, `tessera_export`, `vectra_cli`: all tests passed.
    - Overall: 100% test pass rate with 0 test failures, 0 errors.
- **Compiler Warnings Check**: Command `cargo check --workspace --tests` finished with exit code `0` and **0 compiler warnings**.
- **Bare-Metal Cortex-M4F Build**: Command `bash scripts/build-bare-metal.sh` executed successfully:
  - Compiles `crates/vectra-mcu-main` and `crates/vectra-mcu-tool` for `thumbv7em-none-eabihf`.
  - Compiles release ELFs in `firmware/mainboard` and `firmware/toolhead`.
  - Validates vector tables:
    - Mainboard binary: 1608 bytes (0.33% of 472 KB flash), Initial SP `0x20024000`, Reset Vector `0x0800A167` (Thumb bit 1).
    - Toolhead binary: 1168 bytes (0.24% of 472 KB flash), Initial SP `0x20024000`, Reset Vector `0x0800A145` (Thumb bit 1).
- **Target `armv7a-none-eabihf` Toolchain Check**:
  - `rustc --print target-libdir --target thumbv7em-none-eabihf` -> `/usr/lib/rust-1.93/lib/rustlib/thumbv7em-none-eabihf/lib`
  - `rustc --print target-libdir --target armv7a-none-eabihf` -> `/usr/lib/rust-1.93/lib/rustlib/armv7a-none-eabihf/lib`
  - Command `RUSTC_BOOTSTRAP=1 cargo check --package vectra-host --target armv7a-none-eabihf -Zbuild-std=core,alloc` passed with exit code `0` and zero warnings.

### 1.2 Direct Codebase Observations by Component

#### A. Mainboard Motion MCU (`crates/vectra-mcu-main`, `firmware/mainboard`)
1. **Interrupt Vector Table**:
   - In `crates/vectra-mcu-main/src/boot.rs` (lines 179–191):
     ```rust
     table[VECTOR_PVD_IRQ_SLOT] = VectorEntry { handler: PVD_IRQHandler };
     table[VECTOR_EXTI4_IRQ_SLOT] = VectorEntry { handler: EXTI4_IRQHandler };
     table[VECTOR_TIM1_CC1_IRQ_SLOT] = VectorEntry { handler: TIM1_CC1_IRQHandler };
     table[VECTOR_UART5_IRQ_SLOT] = VectorEntry { handler: UART5_IRQHandler };
     ```
   - `EXTI15_10_IRQHandler` (NVIC IRQ 40, slot `16 + 40`) is completely omitted from `__VECTOR_TABLE`.
   - `interrupts.rs` defines `on_exti15_pb15_irq` (lines 82–86) and `on_exti14_pb14_irq` (lines 89–92), but they cannot be triggered by hardware because the NVIC ISR is not connected in the vector table.
2. **UART5 Protocol Executive**:
   - In `crates/vectra-mcu-main/src/protocol_executive.rs` (lines 112–139):
     Opcode `0xB1` (step frame) and `0xB3` (bed temp) are handled.
     Opcode `0xB2` (under-bed strain gauge tare and probe latch) is documented in doc-comments (line 7), but missing in the `match frame[0]` statement; receiving `0xB2` returns `Err("Unknown UART5 command opcode")`.
3. **Under-Bed Strain Gauge Telemetry (`H7`)**:
   - In `crates/vectra-mcu-main/src/bed_leveling.rs` (lines 102–116):
     `on_h7_telemetry_sample` checks instantaneous weight `>= 650g`. It lacks a sustained-force timer/accumulator to trigger an emergency pause when force is `> 300g` sustained for `> 250 ms`.

#### B. Toolhead MCU (`crates/vectra-mcu-tool`, `firmware/toolhead`)
1. **Interrupt Vector Table**:
   - In `crates/vectra-mcu-tool/src/boot.rs` (lines 189–198):
     Vectors are configured for `SPI1_DMA` (IRQ 12), `TIM2` (IRQ 28), and `USART1` (IRQ 37).
     `EXTI1_IRQHandler` (NVIC IRQ 7, `eboard:PA1`) is omitted. The LIS2DW12TR FIFO watermark interrupt cannot wake or trigger DMA bursts.
   - In `crates/vectra-mcu-tool/src/boot.rs` (lines 243–246):
     ```rust
     #[no_mangle]
     pub unsafe extern "C" fn SPI1_DMA_IRQHandler() {
         let _ = TOOLHEAD_DISPATCHER.on_spi1_dma_rx_irq([0u8; 6]);
     }
     ```
     `SPI1_DMA_IRQHandler` passes dummy zeroes `[0u8; 6]` instead of reading actual DMA buffer data.
2. **Accelerometer Telemetry Frame Structure**:
   - In `crates/vectra-mcu-tool/src/lis2dw12.rs` (lines 64–71):
     `AccelTelemetryFrame` is an 8-byte frame (`sync: 0xA5`, `seq: u8`, 3-axis `i16`, `crc8: u8`).
     `AccelTelemetryBatch` (16-sample / 96-byte payload, header [seq, count=16, timestamp], Castagnoli CRC-32C footer) does not exist.
   - Ping-pong double-buffering (`2 * 96 bytes`) for SPI1 DMA is missing.
   - COBS stream framing over UART1 (`/dev/ttyS1`) is not implemented in `tool_executive.rs`.

#### C. Host Bare-Metal Firmware (`crates/vectra-host`, `firmware/host`)
1. **Bare-Metal Host Binary Crate**:
   - `crates/vectra-host` exists as a library crate compiling cleanly for `armv7a-none-eabihf`. It contains `linker.ld` (126 MB cached WBWA, 2 MB uncached DMA arena `0x47E0_0000..0x4800_0000`), `boot.rs` (ARMv7-A assembly vectors, `ACTLR.SMP` bit 6, VFP/NEON enable), and `mmu.rs`.
   - `firmware/host` does **not exist**. There is no standalone binary crate producing the bare-metal host ELF/image with eGON boot header (`b"eGON.BT0"`).
2. **Homing Coordinator**:
   - In `crates/vectra-host/src/homing_coordinator.rs` (lines 46–50, 61–65):
     `SplitMcuHomingCoordinator` only tracks `x_homed` and `y_homed`.
     It does **not** implement the mandatory `Z -> X -> Y` homing sequence. It does not drop the bed to $Z=220.0\text{ mm}$ via limit switch `PB15` before commanding CoreXY moves.
3. **Active Shaper Telemetry & Crossfader**:
   - In `crates/vectra-host/src/interrupts.rs` (lines 147–150):
     `DispatchedIrq::ToolheadUart1` updates latency stats, but does not decode `AccelTelemetryBatch` frames from COBS.
   - In `crates/vectra-motion/src/proactive_controller.rs` (lines 220–226):
     Kernel crossfading is implemented as a simple linear ramp `let alpha = 1.0 / (self.crossfade_remaining_ticks as f32);`, not the 20 ms (80 ticks at 4 kHz) Hann window raised-cosine crossfader specified in R1.

#### D. Hardware Pinouts and Reference Parity
1. `crates/vectra-core/src/hardware_map.rs`:
   - Matches all 12 audited corrections:
     - X on `PC1`/`PC0`/`!PA1`/`PC2`
     - Y on `PA3`/`PA2`/`!PA6`/`PA4`
     - Z on `PC4`/`PA7`/`!PB1`/`PC5`
     - Z endstop on `PB15`
     - Under-bed strain gauge on `!PB4`
     - Extruder on `eboard:PB14`/`!eboard:PB15`/`!eboard:PB12`/`eboard:PB10`
     - Accelerometer SPI1 on `eboard:PA4..PA7` + INT1 on `eboard:PA1`
     - Endstops on `!eboard:PA15` (X) and `!eboard:PB11` (Y)
     - Negative constraints: `HAS_XUANTIE_C906_RISCV_CORE = false`, `HAS_NOZZLE_LOAD_CELL = false`, `CHAMBER_FAN_PIN_PC6_POPULATED = false`.
2. `crates/vectra-core/tests/klipper_parity_test.rs`:
   - 8 automated tests asserting full equality with `tests/fixtures/ad5m_klipper_base.cfg` pass 100%.

---

## 2. Logic Chain

1. **Bare-metal MCU Vector Table Gaps**:
   - *Observation*: `crates/vectra-mcu-main/src/boot.rs` lacks slot `16 + 40` (`EXTI15_10_IRQHandler`), and `crates/vectra-mcu-tool/src/boot.rs` lacks slot `16 + 7` (`EXTI1_IRQHandler`).
   - *Deduction*: Hardware interrupt signals generated by `PB15` (Z endstop), `!PB14` (filament runout), and `eboard:PA1` (LIS2DW12TR FIFO watermark) will default to `Default_Handler` (an infinite loop or hang) instead of executing the respective ISR handlers.
   - *Impact*: Hardware homing on Z and interrupt-driven accelerometer DMA streaming cannot function without these vector slots.

2. **Mandatory Z -> X -> Y Homing Order & Gantry Safety**:
   - *Observation*: The Adventurer 5M has corner plastic bed alignment tabs that interfere with the nozzle carriage if CoreXY motors move while the bed is raised.
   - *Observation*: `crates/vectra-host/src/homing_coordinator.rs` starts immediately in `CoarseSearch25MmS` for X/Y and contains no Z-homing logic.
   - *Deduction*: If homing is initiated from the UI (`UiCommand::TriggerSplitMcuHomingXY`), CoreXY moves will execute without lowering the bed first, risking mechanical collision with the bed tabs.
   - *Remedy*: Homing coordinator must sequence `Z -> X -> Y`:
     - Phase 1: Command Mainboard MCU to seek Z limit switch on `PB15` at 25 mm/s, retract 5 mm, latch at 2.5 mm/s ($Z = 220.0\text{ mm}$).
     - Phase 2: Only after Z confirms latched at 220 mm, initiate X-axis coarse/fine homing to `!eboard:PA15`.
     - Phase 3: Initiate Y-axis coarse/fine homing to `!eboard:PB11`.

3. **High-Speed Accelerometer Pipeline Missing Batching & DMA Ring**:
   - *Observation*: `crates/vectra-mcu-tool/src/lis2dw12.rs` only defines single-sample `AccelTelemetryFrame` (8 bytes, CRC-8).
   - *Deduction*: At 3.2 kHz continuous sampling, transmitting individual 8-byte frames over UART1 produces 3,200 interrupts/second on both MCUs, creating excessive CPU overhead.
   - *Deduction*: Batching 16 samples (96 bytes payload + 6 bytes header + 4 bytes CRC-32C = 106 bytes) reduces packet rate to 200 Hz (every 5.0 ms), which easily fits into 230,400 baud wire capacity ($23,040\text{ bytes/s} \implies 106\text{ bytes} \times 200 = 21,200\text{ bytes/s}$, or $92.0\%$ bus saturation; at 460,800 baud it is $46.0\%$).
   - *Remedy*: Implement `AccelTelemetryBatch` with double-buffered ping-pong DMA in `vectra-mcu-tool` and decode via COBS in `vectra-host`.

4. **Standalone Bare-Metal Host Crate**:
   - *Observation*: `firmware/host` does not exist, yet `crates/vectra-host` contains full ARMv7-A bootstrap assembly and page tables.
   - *Deduction*: A standalone binary crate `firmware/host` is needed (analogous to `firmware/mainboard` and `firmware/toolhead`) so that `build-bare-metal.sh` can generate the host bare-metal ELF binary and extract the flat bootable image with the Allwinner eGON boot header (`b"eGON.BT0"`).

---

## 3. Caveats

1. **Hardware In-the-Loop Testing**: While unit tests and compilation succeed 100%, physical hardware testing on actual AD5M silicon was not performed in this session (environment is Linux emulation). Physical timing jitter on UART1 at 230,400 vs 460,800 baud must be validated via the Virtual Twin simulation.
2. **Flash Memory Size Constraints**: Mainboard and Toolhead binary images are currently very compact (~1.6 KB and ~1.1 KB), well under the 472 KB flash partition limits. Expanding features (e.g. DMA ping-pong buffers and batching) will slightly increase code size, but remains < 5% of flash capacity.
3. **Sub-MCU U7 Baud Rate**: Sub-MCU U7 communicates with the Mainboard MCU over an internal serial bus. Wire frames (`H1`, `H7`) are well-specified in `vectra_ir.rs`, but require strict opcode dispatch in `protocol_executive.rs`.

---

## 4. Conclusion

The VectraFW bare-metal and hardware foundation is in an exceptionally strong baseline state:
- **100% of existing workspace tests pass** (80+ unit/integration tests).
- **Zero compiler warnings** on stable and bootstrap toolchains.
- **Bare-metal ARM Cortex-M4F build pipeline succeeds** with validated vector tables and memory bounds.
- **Klipper hardware parity tests achieve 100% compliance** across all pins, UART channels, and negative constraints.

However, full execution of the specification requires targeted additions in 5 core areas:
1. **`firmware/host` crate creation**: Standalone `#![no_std]` binary for `armv7a-none-eabihf` with eGON header and integration into `scripts/build-bare-metal.sh`.
2. **`LIS2DW12TR` batching & DMA**: `AccelTelemetryBatch` (16 samples / 96 bytes + CRC-32C + COBS) in `vectra-mcu-tool` and host residual acceleration evaluation.
3. **Vector table IRQ completion**: Add `EXTI15_10` (`PB14`/`PB15`) to Mainboard `boot.rs`, and `EXTI1` (`eboard:PA1`) to Toolhead `boot.rs`.
4. **Homing sequence enforcement**: Sequence mandatory `Z -> X -> Y` in `homing_coordinator.rs` with `PB15` latching before CoreXY motion.
5. **Mainboard protocol & telemetry enhancements**: Implement opcode `0xB2` dispatch in `protocol_executive.rs` and sustained-force window in `bed_leveling.rs`.

---

## 5. Verification Method

### 5.1 Independent Verification Commands
```bash
# 1. Verify workspace test suite passes with 0 failures
cargo test --workspace

# 2. Verify klipper reference parity assertions
cargo test -p vectra-core --test klipper_parity_test

# 3. Verify zero compiler warnings across all targets and tests
cargo check --workspace --tests

# 4. Verify bare-metal Cortex-M4F build and vector table validation
bash scripts/build-bare-metal.sh

# 5. Verify ARMv7-A Cortex-A7 bare-metal compilation
RUSTC_BOOTSTRAP=1 cargo check --package vectra-host --target armv7a-none-eabihf -Zbuild-std=core,alloc
```

### 5.2 Exact Files and Line Numbers Requiring Modification

| Component | Target File | Line Numbers | Description of Required Change |
|---|---|---|---|
| **Mainboard Vector Table** | `crates/vectra-mcu-main/src/boot.rs` | 27–32, 70–75, 179–192 | Add `VECTOR_EXTI15_10_IRQ_SLOT` (`16 + 40`) and map `EXTI15_10_IRQHandler` to handle `PB15` (Z endstop) and `!PB14` (runout). |
| **Mainboard Protocol Exec** | `crates/vectra-mcu-main/src/protocol_executive.rs` | 112–140 | Add handling for opcode `0xB2` to trigger `bed_leveling.begin_probe_point()` (`H1`) and probe latching. |
| **Mainboard Snag Telemetry** | `crates/vectra-mcu-main/src/bed_leveling.rs` | 100–116 | Add sustained force tracking: trigger emergency fault if force `> 300g` for `> 250 ms`. |
| **Toolhead Vector Table** | `crates/vectra-mcu-tool/src/boot.rs` | 25–29, 70–73, 189–198, 243–247 | Add `VECTOR_EXTI1_IRQ_SLOT` (`16 + 7`) and map `EXTI1_IRQHandler` (`eboard:PA1`) for FIFO watermark; fix `SPI1_DMA_IRQHandler` to process real buffer. |
| **Toolhead Telemetry Batch** | `crates/vectra-mcu-tool/src/lis2dw12.rs` | 60–124 | Implement `AccelTelemetryBatch` (16 samples = 96 bytes payload + CRC-32C + timestamp + seq) and DMA ping-pong buffers. |
| **Toolhead COBS Stream** | `crates/vectra-mcu-tool/src/tool_executive.rs` | 46–55 | Buffer 16 accelerometer samples, compute CRC-32C, encode via COBS, and transmit over `UART1`. |
| **Host Homing Sequence** | `crates/vectra-host/src/homing_coordinator.rs` | 32–44, 61–98 | Implement mandatory `Z -> X -> Y` state machine: drive Z to `PB15` at 220mm before unlocking CoreXY search. |
| **Host UART1 Telemetry** | `crates/vectra-host/src/interrupts.rs` & `src/executive.rs` | 147–150 (interrupts), 80–145 (executive) | Dispatch incoming COBS `AccelTelemetryBatch`, compute residual $\mathbf{e}_a[n] = \mathbf{a}_{\text{meas}}[n] - \ddot{\mathbf{q}}_{\text{ref}}[n]$, feed Skyhook damper. |
| **Host Bare-Metal Binary** | `firmware/host/` | New crate | Create `Cargo.toml`, `.cargo/config.toml`, `src/main.rs` targeting `armv7a-none-eabihf` with eGON boot header (`b"eGON.BT0"`). |
| **Bare-Metal Build Script** | `scripts/build-bare-metal.sh` | 20–60, 93–115 | Add `firmware/host` build step, objcopy raw binary, and validate eGON magic/checksum. |

---

## 6. Feature List with Suggested Milestone Assignment

| Milestone | Component / Feature | Description | Priority |
|---|---|---|---|
| **M1: Core Hardware & Vectors** | Mainboard & Toolhead Vector Tables | Add `EXTI15_10` to Mainboard MCU and `EXTI1` to Toolhead MCU in `boot.rs`. | P0 |
| **M1: Core Hardware & Vectors** | Mainboard Opcode `0xB2` Dispatch | Wire under-bed tare and probe latching into `protocol_executive.rs`. | P0 |
| **M1: Core Hardware & Vectors** | Mainboard Snag Telemetry Window | Add sustained force monitoring (`> 300g` for `> 250 ms`) to `bed_leveling.rs`. | P1 |
| **M2: Live Sensor Pipeline** | `AccelTelemetryBatch` & DMA Ping-Pong | 16-sample (96-byte) batching + CRC-32C in `lis2dw12.rs` with double-buffered SPI1 DMA. | P0 |
| **M2: Live Sensor Pipeline** | COBS UART1 Streaming | Encode batches via COBS over `UART1` (230,400 / 460,800 baud). | P0 |
| **M2: Live Sensor Pipeline** | Host Residual Error & Skyhook Hookup | Host Core 1 decodes batch, evaluates $\mathbf{e}_a[n]$, and injects corrective $\Delta v$ into TIM1 step generator. | P0 |
| **M3: Kinodynamics & Homing** | Mandatory Z -> X -> Y Homing Sequence | Update `SplitMcuHomingCoordinator` to lower bed to `PB15` ($Z=220\text{ mm}$) before CoreXY homing. | P0 |
| **M3: Kinodynamics & Homing** | Glitch-Free Hann Window FIR Crossfader | Replace linear FIR crossfade with exact 20 ms (80-tick) Hann raised-cosine window crossfade. | P1 |
| **M4: Host Bare-Metal Packaging** | `firmware/host` Standalone Binary | Implement standalone `#![no_std]` crate compiling for `armv7a-none-eabihf` with eGON header. | P0 |
| **M4: Host Bare-Metal Packaging** | `build-bare-metal.sh` Host Integration | Extend build script to build and validate host image alongside Cortex-M4F binaries. | P1 |
| **M5: Virtual Twin Verification** | Virtual Twin HIL Simulation | Implement `crates/vectra-cli/src/virtual_twin.rs` with `test-twin` and `shaper-tune` CLI commands asserting $> 20\text{ dB}$ resonance reduction. | P0 |
