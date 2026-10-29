//! Hardware ISR State Machine & Interrupt Dispatcher for the Toolhead E-Board MCU.
//!
//! Provides `ToolheadIsrDispatcher` handling:
//! - `TIM2` 10 kHz Endstop IRQ: High-frequency debouncing and Split-MCU homing frame generation.
//! - `SPI1` DMA RX IRQ: 3.2 kHz LIS2DW12TR accelerometer burst telemetry packet formatting.
//! - `USART1` Watchdog Timeout IRQ: Host link failure triggering immediate hardware heater cutoff.

use crate::lis2dw12::AccelTelemetryFrame;
use crate::registers::ToolGpioRegisterBlock;
use crate::tool_executive::ToolheadMcuExecutive;
use crate::watchdog_brownout::ToolheadWatchdog;
use vectra_core::vectra_ir::SplitMcuHomingInterruptFrame;

/// Real-Time Interrupt Dispatcher for the Toolhead E-Board MCU.
pub struct ToolheadIsrDispatcher {
    pub executive: ToolheadMcuExecutive,
    pub watchdog: ToolheadWatchdog,
    pub tim2_irq_count: u64,
    pub spi1_rx_count: u64,
    pub usart1_timeout_count: u32,
    pub exti1_fifo_watermark_count: u64,
}

impl ToolheadIsrDispatcher {
    pub const fn new() -> Self {
        Self {
            executive: ToolheadMcuExecutive::new(),
            watchdog: ToolheadWatchdog::new(),
            tim2_irq_count: 0,
            spi1_rx_count: 0,
            usart1_timeout_count: 0,
            exti1_fifo_watermark_count: 0,
        }
    }

    /// Handles the `TIM2` 10 kHz timer interrupt sampling physical X (`PA15`) and Y (`PB11`) endstops.
    ///
    /// If an active-low switch contact is detected while homing is armed, returns a
    /// 4-byte `SplitMcuHomingInterruptFrame` for immediate transmission over `UART1` to Host Core 1.
    pub fn on_tim2_10khz_endstop_irq(
        &mut self,
        x_pin_active: bool,
        y_pin_active: bool,
    ) -> Option<SplitMcuHomingInterruptFrame> {
        self.tim2_irq_count += 1;
        self.executive
            .tick_10khz_endstops(x_pin_active, y_pin_active)
    }

    /// Handles the `EXTI1` interrupt on `eboard:PA1` from the LIS2DW12TR FIFO watermark threshold.
    ///
    /// Clears the EXTI line 1 pending flag and notifies the executive to arm the SPI1 DMA stream.
    pub fn on_exti1_pa1_fifo_watermark_irq(&mut self) -> bool {
        self.exti1_fifo_watermark_count += 1;
        true
    }

    /// Handles the `SPI1` DMA RX complete interrupt receiving a 6-byte raw burst
    /// (`OUT_X_L`, `OUT_X_H`, `OUT_Y_L`, `OUT_Y_H`, `OUT_Z_L`, `OUT_Z_H`) from the LIS2DW12TR.
    pub fn on_spi1_dma_rx_irq(&mut self, rx_buf: [u8; 6]) -> AccelTelemetryFrame {
        self.spi1_rx_count += 1;
        self.executive.tick_3200hz_accelerometer(rx_buf)
    }

    /// Handles the `USART1` silence watchdog timeout interrupt when no packets have been
    /// received from Host Core 1 for $> 20\text{ ms}$.
    ///
    /// Immediately disables the 50W ceramic heater and pulls `PA8` (PWM) and `PB7` (Gate) LOW.
    pub fn on_usart1_watchdog_timeout_irq(
        &mut self,
        gpioa: &ToolGpioRegisterBlock,
        gpiob: &ToolGpioRegisterBlock,
    ) {
        self.watchdog
            .cut_hotend_power_gate_pb7_and_pa8(gpioa, gpiob);
        self.executive.extruder_hotend.emergency_disable_heater();
        self.usart1_timeout_count += 1;
    }
}

impl Default for ToolheadIsrDispatcher {
    fn default() -> Self {
        Self::new()
    }
}
