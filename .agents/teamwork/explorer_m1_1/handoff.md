# Milestone 1 Exploration Report: Interrupt Vector Tables (Mainboard & Toolhead)

## 1. Observation

Direct code inspection of the vector tables, register maps, and ISR dispatchers revealed the following exact current states:

### 1.1 Mainboard Motion MCU (`crates/vectra-mcu-main`)
- **`crates/vectra-mcu-main/src/boot.rs:27-32`**:
  ```rust
  /// N32G455 NVIC IRQ Slots used by Mainboard Motion Firmware.
  pub const VECTOR_PVD_IRQ_SLOT: usize = 16 + 1;       // PVD Brownout IRQ (IRQ 1)
  pub const VECTOR_EXTI4_IRQ_SLOT: usize = 16 + 10;    // PB4 Strain Gauge Touch IRQ (IRQ 10)
  pub const VECTOR_TIM1_CC1_IRQ_SLOT: usize = 16 + 27; // TIM1 CC1 Step Pulse Clear IRQ (IRQ 27)
  pub const VECTOR_UART5_IRQ_SLOT: usize = 16 + 53;    // UART5 Host Protocol IRQ (IRQ 53)
  ```
  `VECTOR_EXTI15_10_IRQ_SLOT` (`16 + 40`) is absent.
- **`crates/vectra-mcu-main/src/boot.rs:71-75`**:
  ```rust
  table[VECTOR_PVD_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x300) | 1;
  table[VECTOR_EXTI4_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x310) | 1;
  table[VECTOR_TIM1_CC1_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x320) | 1;
  table[VECTOR_UART5_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x330) | 1;
  ```
  `compute_vector_table_image` does not populate IRQ 40.
- **`crates/vectra-mcu-main/src/boot.rs:179-192` & `238-244`**:
  `__VECTOR_TABLE` does not bind `EXTI15_10_IRQHandler`.
  `EXTI4_IRQHandler` (line 239) does not clear `EXTI_PR` bit 4.
  `EXTI15_10_IRQHandler` does not exist.
- **`crates/vectra-mcu-main/src/interrupts.rs:81-93`**:
  `MainboardIsrDispatcher` already has the handler methods implemented:
  - `pub fn on_exti15_pb15_irq(&mut self, current_z_nm: i64) -> bool` (line 82)
  - `pub fn on_exti14_pb14_irq(&mut self, switch_open: bool) -> bool` (line 89)
- **`crates/vectra-mcu-main/src/registers.rs`**:
  Contains `GpioRegisterBlock`, `Tim1RegisterBlock`, `IwdgRegisterBlock`, `PwrRegisterBlock`, `Dma1RegisterBlock`, `Adc1RegisterBlock`, but lacks `ExtiRegisterBlock` (base `0x4001_0400`).

### 1.2 Toolhead MCU (`crates/vectra-mcu-tool`)
- **`crates/vectra-mcu-tool/src/boot.rs:25-29`**:
  ```rust
  /// Toolhead NVIC IRQ Slots used by E-Board Firmware.
  pub const VECTOR_SPI1_DMA_IRQ_SLOT: usize = 16 + 12; // DMA1 Channel 2 (SPI1 RX) (IRQ 12)
  pub const VECTOR_TIM2_IRQ_SLOT: usize = 16 + 28;     // TIM2 10 kHz Endstop IRQ (IRQ 28)
  pub const VECTOR_USART1_IRQ_SLOT: usize = 16 + 37;   // USART1 Link Watchdog IRQ (IRQ 37)
  ```
  `VECTOR_EXTI1_IRQ_SLOT` (`16 + 7`) is absent.
- **`crates/vectra-mcu-tool/src/boot.rs:70-74` & `189-199`**:
  `compute_vector_table_image` and `__VECTOR_TABLE` omit EXTI1.
- **`crates/vectra-mcu-tool/src/boot.rs:242-246`**:
  ```rust
  #[no_mangle]
  pub unsafe extern "C" fn SPI1_DMA_IRQHandler() {
      // Receive 6 bytes accelerometer sample
      let _ = TOOLHEAD_DISPATCHER.on_spi1_dma_rx_irq([0u8; 6]);
  }
  ```
  `SPI1_DMA_IRQHandler` passes dummy zeroes `[0u8; 6]` instead of real sample data from a DMA receive buffer.
- **`crates/vectra-mcu-tool/src/interrupts.rs:15-32` & `47-53`**:
  `ToolheadIsrDispatcher` handles `TIM2`, `SPI1_DMA` (`on_spi1_dma_rx_irq(rx_buf: [u8; 6])`), and `USART1`, but lacks an EXTI1 LIS2DW12TR FIFO watermark handler.
- **`crates/vectra-mcu-tool/src/registers.rs`**:
  Contains `ToolGpioRegisterBlock`, `Spi1RegisterBlock`, `Usart1RegisterBlock`, `ToolIwdgRegisterBlock`, but lacks `ExtiRegisterBlock` and `ToolDma1RegisterBlock`.

---

## 2. Logic Chain

1. **Mainboard Motion MCU Interrupt Vector Table**:
   - In Cortex-M4 / STM32 / N32G455 silicon, external interrupts on lines 10 to 15 multiplex into NVIC IRQ 40 (`EXTI15_10_IRQn`).
   - The Flashforge AD5M hardware pinout routes:
     - `PB15`: Z physical limit switch (active at $Z=220.0\text{ mm}$ bottom travel).
     - `!PB14`: Inverted filament runout sensor (pulled low when filament is loaded, opens high on runout).
   - In `crates/vectra-mcu-main/src/boot.rs`, NVIC IRQ 40 corresponds to slot `16 + 40 = 56`, which fits in `VECTOR_TABLE_SIZE = 70`.
   - When the hardware raises `EXTI15_10_IRQHandler`, the pending register `EXTI_PR` (offset `0x14` from `0x4001_0400`) must be inspected:
     - Bit 15 set: Cleared by writing `1 << 15` to `EXTI_PR`; dispatch `MAINBOARD_DISPATCHER.on_exti15_pb15_irq(220_000_000)`.
     - Bit 14 set: Cleared by writing `1 << 14` to `EXTI_PR`; read `GPIOB->PID` bit 14 (`switch_open = (gpiob.pid.read() & (1 << 14)) != 0`); dispatch `MAINBOARD_DISPATCHER.on_exti14_pb14_irq(switch_open)`.
   - In `EXTI4_IRQHandler`, bit 4 (`1 << 4`) of `EXTI_PR` must also be written with 1 to clear pending bed touch probe IRQs.
   - For type safety and register hygiene, `ExtiRegisterBlock` must be defined with `VolatileRegister<u32>` matching the standard APB2 register layout.

2. **Toolhead MCU Interrupt Vector Table & DMA Buffer**:
   - In Cortex-M4 / STM32F401 / N32G455 silicon, external interrupt line 1 is mapped to NVIC IRQ 7 (`EXTI1_IRQn`), slot `16 + 7 = 23`.
   - `eboard:PA1` is physically wired to the `LIS2DW12TR` accelerometer `INT1` pin configured for FIFO watermark interrupts (`CTRL4_INT1_FTH = 0x02`).
   - In `crates/vectra-mcu-tool/src/boot.rs`, slot `16 + 7` must be registered in `VECTOR_EXTI1_IRQ_SLOT`, validated in `compute_vector_table_image`, and bound to `EXTI1_IRQHandler` in `__VECTOR_TABLE`.
   - `EXTI1_IRQHandler` must clear pending bit 1 (`exti.pr.write(1 << 1)`) and notify the dispatcher via `on_exti1_pa1_fifo_watermark_irq()`.
   - For `SPI1_DMA_IRQHandler`: A dedicated static buffer `pub static mut SPI1_DMA_RX_BUFFER: [u8; 6] = [0u8; 6];` represents the DMA destination buffer. The handler clears the DMA transfer complete interrupt flag (DMA1 Channel 2 TCIF, bit 5 of `intclr`) and reads `SPI1_DMA_RX_BUFFER` using `core::ptr::read_volatile(&SPI1_DMA_RX_BUFFER)` to pass real hardware/simulated DMA sample bytes to `TOOLHEAD_DISPATCHER.on_spi1_dma_rx_irq(sample)`.

---

## 3. Concrete Code Changes Specification

### 3.1 Mainboard Motion MCU

#### Change 1.1: Define `ExtiRegisterBlock` in `crates/vectra-mcu-main/src/registers.rs`
**File**: `/root/code/crates/vectra-mcu-main/src/registers.rs`  
**Insertion point**: End of file (after line 389)
```rust
/// Nations Tech N32G455 / STM32 External Interrupt/Event Controller (`EXTI`) Register Block (`0x4001_0400`).
#[repr(C)]
pub struct ExtiRegisterBlock {
    /// Interrupt Mask Register (`0x00`)
    pub imr: VolatileRegister<u32>,
    /// Event Mask Register (`0x04`)
    pub emr: VolatileRegister<u32>,
    /// Rising Trigger Selection Register (`0x08`)
    pub rtsr: VolatileRegister<u32>,
    /// Falling Trigger Selection Register (`0x0C`)
    pub ftsr: VolatileRegister<u32>,
    /// Software Interrupt Event Register (`0x10`)
    pub swier: VolatileRegister<u32>,
    /// Pending Register (`0x14`): Read to check interrupt lines; write 1 to clear pending bit
    pub pr: VolatileRegister<u32>,
}

pub const EXTI_BASE: usize = 0x4001_0400;

impl ExtiRegisterBlock {
    #[inline(always)]
    pub unsafe fn from_base<'a>(base: usize) -> &'a Self {
        &*(base as *const Self)
    }

    #[inline(always)]
    pub unsafe fn exti<'a>() -> &'a Self {
        Self::from_base(EXTI_BASE)
    }
}

impl Default for ExtiRegisterBlock {
    fn default() -> Self {
        Self {
            imr: VolatileRegister::new(0),
            emr: VolatileRegister::new(0),
            rtsr: VolatileRegister::new(0),
            ftsr: VolatileRegister::new(0),
            swier: VolatileRegister::new(0),
            pr: VolatileRegister::new(0),
        }
    }
}
```

#### Change 1.2: Add EXTI15_10 Vector Slot and Handlers in `crates/vectra-mcu-main/src/boot.rs`
**File**: `/root/code/crates/vectra-mcu-main/src/boot.rs`  
- **Line 5**: Update module documentation:
  ```rust
  //!   and N32G455 peripheral IRQs used by `MainboardIsrDispatcher` (`TIM1_CC1`, `EXTI4`, `EXTI15_10`, `PVD`, `UART5`).
  ```
- **Line 31**: Add constant:
  ```rust
  pub const VECTOR_EXTI15_10_IRQ_SLOT: usize = 16 + 40; // EXTI[15:10] IRQ: PB14 Runout, PB15 Z-Endstop (IRQ 40)
  ```
- **Line 74**: In `compute_vector_table_image`:
  ```rust
      table[VECTOR_PVD_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x300) | 1;
      table[VECTOR_EXTI4_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x310) | 1;
      table[VECTOR_TIM1_CC1_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x320) | 1;
      table[VECTOR_EXTI15_10_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x330) | 1;
      table[VECTOR_UART5_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x340) | 1;
  ```
- **Line 116**: In `bare_metal` module imports:
  ```rust
  use crate::registers::{ExtiRegisterBlock, GpioRegisterBlock, Tim1RegisterBlock};
  ```
- **Line 188**: In `bare_metal::__VECTOR_TABLE`:
  ```rust
          table[VECTOR_TIM1_CC1_IRQ_SLOT] = VectorEntry {
              handler: TIM1_CC1_IRQHandler,
          };
          table[VECTOR_EXTI15_10_IRQ_SLOT] = VectorEntry {
              handler: EXTI15_10_IRQHandler,
          };
          table[VECTOR_UART5_IRQ_SLOT] = VectorEntry {
              handler: UART5_IRQHandler,
          };
  ```
- **Line 239**: In `bare_metal::EXTI4_IRQHandler`:
  ```rust
      #[no_mangle]
      pub unsafe extern "C" fn EXTI4_IRQHandler() {
          let exti = ExtiRegisterBlock::exti();
          exti.pr.write(1 << 4);
          // Read latched step count and call dispatcher
          MAINBOARD_DISPATCHER.on_exti4_pb4_irq(0, 208);
      }
  ```
- **After Line 242**: Add `EXTI15_10_IRQHandler`:
  ```rust
      #[no_mangle]
      pub unsafe extern "C" fn EXTI15_10_IRQHandler() {
          let exti = ExtiRegisterBlock::exti();
          let gpiob = GpioRegisterBlock::gpiob();
          let pr = exti.pr.read();

          // EXTI Line 15: PB15 physical Z limit switch (bottom travel at Z=220mm)
          if (pr & (1 << 15)) != 0 {
              exti.pr.write(1 << 15);
              MAINBOARD_DISPATCHER.on_exti15_pb15_irq(220_000_000);
          }

          // EXTI Line 14: !PB14 filament runout sensor (active-low pull-up; open when runout)
          if (pr & (1 << 14)) != 0 {
              exti.pr.write(1 << 14);
              let switch_open = (gpiob.pid.read() & (1 << 14)) != 0;
              MAINBOARD_DISPATCHER.on_exti14_pb14_irq(switch_open);
          }
      }
  ```

#### Change 1.3: Update Tests in `crates/vectra-mcu-main/src/lib.rs`
**File**: `/root/code/crates/vectra-mcu-main/src/lib.rs`  
- **Line 518**: In `test_mainboard_boot_vector_table_validation`:
  ```rust
  assert_eq!(table[VECTOR_PVD_IRQ_SLOT] & 1, 1);
  assert_eq!(table[VECTOR_EXTI4_IRQ_SLOT] & 1, 1);
  assert_eq!(table[VECTOR_TIM1_CC1_IRQ_SLOT] & 1, 1);
  assert_eq!(table[VECTOR_EXTI15_10_IRQ_SLOT] & 1, 1);
  assert_eq!(table[VECTOR_UART5_IRQ_SLOT] & 1, 1);
  ```

---

### 3.2 Toolhead MCU

#### Change 2.1: Define `ExtiRegisterBlock` and `ToolDma1RegisterBlock` in `crates/vectra-mcu-tool/src/registers.rs`
**File**: `/root/code/crates/vectra-mcu-tool/src/registers.rs`  
**Insertion point**: End of file (after line 181)
```rust
/// Toolhead E-Board External Interrupt/Event Controller (`EXTI`) Register Block (`0x4001_0400`).
#[repr(C)]
pub struct ExtiRegisterBlock {
    pub imr: VolatileRegister<u32>,
    pub emr: VolatileRegister<u32>,
    pub rtsr: VolatileRegister<u32>,
    pub ftsr: VolatileRegister<u32>,
    pub swier: VolatileRegister<u32>,
    pub pr: VolatileRegister<u32>,
}

pub const TOOL_EXTI_BASE: usize = 0x4001_0400;

impl ExtiRegisterBlock {
    #[inline(always)]
    pub unsafe fn from_base<'a>(base: usize) -> &'a Self {
        &*(base as *const Self)
    }

    #[inline(always)]
    pub unsafe fn exti<'a>() -> &'a Self {
        Self::from_base(TOOL_EXTI_BASE)
    }
}

impl Default for ExtiRegisterBlock {
    fn default() -> Self {
        Self {
            imr: VolatileRegister::new(0),
            emr: VolatileRegister::new(0),
            rtsr: VolatileRegister::new(0),
            ftsr: VolatileRegister::new(0),
            swier: VolatileRegister::new(0),
            pr: VolatileRegister::new(0),
        }
    }
}

/// Toolhead E-Board DMA1 Channel Register Block (20 bytes per channel).
#[repr(C)]
pub struct Dma1ChannelBlock {
    pub chcfg: VolatileRegister<u32>,
    pub txnum: VolatileRegister<u32>,
    pub paddr: VolatileRegister<u32>,
    pub maddr: VolatileRegister<u32>,
    pub reserved: VolatileRegister<u32>,
}

impl Default for Dma1ChannelBlock {
    fn default() -> Self {
        Self {
            chcfg: VolatileRegister::new(0),
            txnum: VolatileRegister::new(0),
            paddr: VolatileRegister::new(0),
            maddr: VolatileRegister::new(0),
            reserved: VolatileRegister::new(0),
        }
    }
}

/// Toolhead E-Board DMA1 Register Block (`0x4002_0000`).
#[repr(C)]
pub struct ToolDma1RegisterBlock {
    pub intsts: VolatileRegister<u32>,
    pub intclr: VolatileRegister<u32>,
    pub channels: [Dma1ChannelBlock; 7],
}

pub const TOOL_DMA1_BASE: usize = 0x4002_0000;

impl ToolDma1RegisterBlock {
    #[inline(always)]
    pub unsafe fn from_base<'a>(base: usize) -> &'a Self {
        &*(base as *const Self)
    }

    #[inline(always)]
    pub unsafe fn dma1<'a>() -> &'a Self {
        Self::from_base(TOOL_DMA1_BASE)
    }
}

impl Default for ToolDma1RegisterBlock {
    fn default() -> Self {
        Self {
            intsts: VolatileRegister::new(0),
            intclr: VolatileRegister::new(0),
            channels: [
                Dma1ChannelBlock::default(),
                Dma1ChannelBlock::default(),
                Dma1ChannelBlock::default(),
                Dma1ChannelBlock::default(),
                Dma1ChannelBlock::default(),
                Dma1ChannelBlock::default(),
                Dma1ChannelBlock::default(),
            ],
        }
    }
}
```

#### Change 2.2: Add `on_exti1_pa1_fifo_watermark_irq` in `crates/vectra-mcu-tool/src/interrupts.rs`
**File**: `/root/code/crates/vectra-mcu-tool/src/interrupts.rs`  
- **Line 21**: Add field to `ToolheadIsrDispatcher`:
  ```rust
  pub exti1_fifo_watermark_count: u64,
  ```
- **Line 31**: Initialize in `ToolheadIsrDispatcher::new()`:
  ```rust
  exti1_fifo_watermark_count: 0,
  ```
- **After Line 53**: Add method:
  ```rust
  /// Handles the `EXTI1` interrupt on `eboard:PA1` from the LIS2DW12TR FIFO watermark threshold.
  ///
  /// Clears the EXTI line 1 pending flag and notifies the executive to arm the SPI1 DMA stream.
  pub fn on_exti1_pa1_fifo_watermark_irq(&mut self) -> bool {
      self.exti1_fifo_watermark_count += 1;
      true
  }
  ```

#### Change 2.3: Add `VECTOR_EXTI1_IRQ_SLOT`, `EXTI1_IRQHandler`, and Real DMA Buffer in `crates/vectra-mcu-tool/src/boot.rs`
**File**: `/root/code/crates/vectra-mcu-tool/src/boot.rs`  
- **Line 5**: Update module documentation:
  ```rust
  //!   and peripheral IRQs used by `ToolheadIsrDispatcher` (`EXTI1`, `TIM2`, `SPI1_DMA`, `USART1`).
  ```
- **Line 28**: Add slot constant:
  ```rust
  pub const VECTOR_EXTI1_IRQ_SLOT: usize = 16 + 7;     // EXTI1 (eboard:PA1 LIS2DW12TR FIFO watermark) (IRQ 7)
  pub const VECTOR_SPI1_DMA_IRQ_SLOT: usize = 16 + 12; // DMA1 Channel 2 (SPI1 RX) (IRQ 12)
  pub const VECTOR_TIM2_IRQ_SLOT: usize = 16 + 28;     // TIM2 10 kHz Endstop IRQ (IRQ 28)
  pub const VECTOR_USART1_IRQ_SLOT: usize = 16 + 37;   // USART1 Link Watchdog IRQ (IRQ 37)
  ```
- **Line 72**: In `compute_vector_table_image`:
  ```rust
      table[VECTOR_EXTI1_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x2F0) | 1;
      table[VECTOR_SPI1_DMA_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x300) | 1;
      table[VECTOR_TIM2_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x310) | 1;
      table[VECTOR_USART1_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x320) | 1;
  ```
- **Line 126**: In `bare_metal` module imports:
  ```rust
  use crate::registers::{ExtiRegisterBlock, ToolDma1RegisterBlock, ToolGpioRegisterBlock};
  ```
- **Line 139**: Add static DMA buffer:
  ```rust
  /// Hardware SPI1 DMA RX burst buffer for 6-byte raw accelerometer sample (`OUT_X_L`..`OUT_Z_H`).
  pub static mut SPI1_DMA_RX_BUFFER: [u8; 6] = [0u8; 6];
  ```
- **Line 189**: In `bare_metal::__VECTOR_TABLE`:
  ```rust
          table[VECTOR_EXTI1_IRQ_SLOT] = VectorEntry {
              handler: EXTI1_IRQHandler,
          };
          table[VECTOR_SPI1_DMA_IRQ_SLOT] = VectorEntry {
              handler: SPI1_DMA_IRQHandler,
          };
          table[VECTOR_TIM2_IRQ_SLOT] = VectorEntry {
              handler: TIM2_IRQHandler,
          };
          table[VECTOR_USART1_IRQ_SLOT] = VectorEntry {
              handler: USART1_IRQHandler,
          };
  ```
- **Line 243**: Implement `EXTI1_IRQHandler` and fix `SPI1_DMA_IRQHandler`:
  ```rust
      #[no_mangle]
      pub unsafe extern "C" fn EXTI1_IRQHandler() {
          let exti = ExtiRegisterBlock::exti();
          // Clear EXTI line 1 pending bit by writing 1 to PR bit 1
          exti.pr.write(1 << 1);
          TOOLHEAD_DISPATCHER.on_exti1_pa1_fifo_watermark_irq();
      }

      #[no_mangle]
      pub unsafe extern "C" fn SPI1_DMA_IRQHandler() {
          // Clear DMA1 Channel 2 Transfer Complete flag (bit 5 in intclr)
          let dma = ToolDma1RegisterBlock::dma1();
          dma.intclr.write(1 << 5);

          // Receive real 6-byte raw sample from DMA buffer instead of dummy zeroes
          let sample = core::ptr::read_volatile(&SPI1_DMA_RX_BUFFER);
          let _ = TOOLHEAD_DISPATCHER.on_spi1_dma_rx_irq(sample);
      }
  ```

#### Change 2.4: Update Tests in `crates/vectra-mcu-tool/src/lib.rs`
**File**: `/root/code/crates/vectra-mcu-tool/src/lib.rs`  
- **Line 160**: In `test_toolhead_isr_dispatcher`:
  ```rust
  // 4. EXTI1 PA1 FIFO Watermark IRQ
  assert!(dispatcher.on_exti1_pa1_fifo_watermark_irq());
  assert_eq!(dispatcher.exti1_fifo_watermark_count, 1);
  ```
- **Line 418**: In `test_toolhead_boot_vector_table_validation`:
  ```rust
  assert_eq!(table[VECTOR_EXTI1_IRQ_SLOT] & 1, 1);
  assert_eq!(table[VECTOR_SPI1_DMA_IRQ_SLOT] & 1, 1);
  assert_eq!(table[VECTOR_TIM2_IRQ_SLOT] & 1, 1);
  assert_eq!(table[VECTOR_USART1_IRQ_SLOT] & 1, 1);
  ```

---

## 4. Risk Assessment & Register Safety Checks

1. **Write-1-to-Clear Register Semantics (`EXTI_PR`)**:
   - `EXTI_PR` is hardware rc_w1 (read / clear on write 1). Writing 0 has no effect.
   - Performing atomic isolated writes (`exti.pr.write(1 << pin)`) guarantees that pending interrupts on adjacent lines (e.g. line 10, 11, 12, or 13) are never cleared inadvertently. This avoids the classic read-modify-write race condition common in buggy firmware drivers.

2. **DMA Memory Consistency & Volatile Semantics**:
   - The DMA controller writes directly into `SPI1_DMA_RX_BUFFER` without CPU core involvement.
   - Using `core::ptr::read_volatile(&SPI1_DMA_RX_BUFFER)` instructs LLVM not to assume the buffer contents are static or invariant, preventing invalid constant-propagation optimizations (such as folding to zeroes).

3. **Active-Low Inversion for Filament Runout (`!PB14`)**:
   - Verified against `crates/vectra-core/src/hardware_map.rs:154`:
     `pub const FILAMENT_RUNOUT_PIN_PB14_ACTIVE_LOW: u8 = 14;`
   - In `EXTI15_10_IRQHandler`, `let switch_open = (gpiob.pid.read() & (1 << 14)) != 0;` correctly treats a high pin as "switch open / filament absent", matching `MainboardIsrDispatcher::on_exti14_pb14_irq(switch_open: bool)`.

4. **Flash Vector Table Alignment & Bound Safety**:
   - Slots 23 (`EXTI1`) and 56 (`EXTI15_10`) are within the 70-entry table ($70 \times 4 = 280\text{ bytes}$).
   - Both entries reside within `.vector_table`, located at Flash `0x0800_A000` via `link.x`.
   - All addresses generated by `compute_vector_table_image` maintain bit 0 set (Thumb mode execution requirement).

---

## 5. Verification Method

### 5.1 Automated Unit & Integration Tests
Run cargo test on the modified MCU crates:
```bash
cargo test --package vectra-mcu-main --package vectra-mcu-tool
```
Expected output:
- `test_mainboard_boot_vector_table_validation`: passes with `table[VECTOR_EXTI15_10_IRQ_SLOT] & 1 == 1`.
- `test_toolhead_boot_vector_table_validation`: passes with `table[VECTOR_EXTI1_IRQ_SLOT] & 1 == 1`.
- `test_toolhead_isr_dispatcher`: passes with `exti1_fifo_watermark_count == 1`.

Run full workspace test suite:
```bash
cargo test --workspace
```
Expected output: 100% tests passing, 0 failures, 0 warnings.

### 5.2 Bare-Metal ARM Cortex-M4 Cross-Compilation
Run the bare-metal build script:
```bash
bash scripts/build-bare-metal.sh
```
Expected output:
```
=== Vectra Bare-Metal Firmware Build (ARM Cortex-M4F) ===
Target architecture: thumbv7em-none-eabihf
--- Building Mainboard Library (N32G455VEL7) ---
--- Building Toolhead Library (E-Board MCU) ---
--- Building Mainboard Release Firmware ELF ---
--- Building Toolhead Release Firmware ELF ---
--- Extracting Raw Flash Binary Images using llvm-objcopy ---
--- Validating Flash Vector Tables (First 8 Bytes) ---
[Mainboard Firmware (N32G455)]
  Binary size:       <= 472 KB
  Initial SP:        0x20024000 (target: 0x20024000)
  Reset Vector:      Thumb bit 1, inside 0x0800A000..0x08080000
  [VERIFIED OK] Vector table & memory bounds valid.
[Toolhead Firmware (E-Board)]
  Binary size:       <= 472 KB
  Initial SP:        0x20024000 (target: 0x20024000)
  Reset Vector:      Thumb bit 1, inside 0x0800A000..0x08080000
  [VERIFIED OK] Vector table & memory bounds valid.
=== Bare-Metal Build & Image Generation Complete ===
```

### 5.3 Invalidation Conditions
- Any compile error or linker error when compiling `thumbv7em-none-eabihf`.
- Any shift in `VECTOR_TABLE_SIZE` exceeding 70 entries or overlapping with existing peripheral slots.
- Vector table entry missing the Thumb bit (`& 1 == 0`).
- Failure of `cargo test --workspace`.
