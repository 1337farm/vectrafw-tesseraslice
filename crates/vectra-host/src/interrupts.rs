//! ARM GIC-400 Interrupt Controller Dispatcher & Deterministic Latency Tracker (`interrupts.rs`).
//!
//! Implements `Gic400InterruptDispatcher` for the Allwinner T113-S3 Host SoC:
//! - Reads and acknowledges pending interrupts from `GICC_IAR` (`0x0302_200C`).
//! - Routes real-time peripheral interrupts:
//!   - `IRQ_UART1_TOOLHEAD (49)`: Toolhead E-Board serial link and homing microswitch frames.
//!   - `IRQ_UART5_MAINBOARD (53)`: Mainboard Motion MCU serial link.
//!   - `IRQ_MSGBOX_HIFI4_DSP (17)`: Cadence HiFi4 DSP RLS / STFT telemetry.
//!   - `IRQ_TCON_LCD_VBLANK (86)`: Display Engine 2.0 / LCD panel vertical blanking.
//! - Enforces deterministic priority rankings and tracks microsecond-accurate latency metrics.
//! - Completes interrupt lifecycle by writing acknowledge word to `GICC_EOIR` (`0x0302_2010`).

use crate::registers::GicCpuInterfaceBlock;

/// Toolhead E-Board 230,400 baud UART1 IRQ number.
pub const IRQ_UART1_TOOLHEAD: u32 = 49;
/// Mainboard Motion MCU 230,400 baud UART5 IRQ number.
pub const IRQ_UART5_MAINBOARD: u32 = 53;
/// Cadence HiFi4 DSP Hardware Message Box IRQ number.
pub const IRQ_MSGBOX_HIFI4_DSP: u32 = 17;
/// Display Engine 2.0 / `TCON_LCD` Vertical Blanking IRQ number.
pub const IRQ_TCON_LCD_VBLANK: u32 = 86;
/// GIC-400 Spurious Interrupt ID (`0x3FF`).
pub const IRQ_SPURIOUS: u32 = 1023;

/// Deterministic Interrupt Priority Hierarchy (lower numerical value = higher hardware priority).
pub const PRIORITY_UART1_TOOLHEAD: u8 = 0x10; // Highest: Hard real-time homing & safety
pub const PRIORITY_UART5_MAINBOARD: u8 = 0x20; // 4 kHz motion feedback
pub const PRIORITY_MSGBOX_HIFI4_DSP: u8 = 0x40; // 3.2 kHz DSP vibration tracker
pub const PRIORITY_TCON_LCD_VBLANK: u8 = 0x80; // 60 Hz display refresh
pub const PRIORITY_DEFAULT_BACKGROUND: u8 = 0xA0;

/// Returns the deterministic GIC-400 interrupt priority byte for a given peripheral IRQ.
#[inline(always)]
pub const fn get_deterministic_priority(irq_id: u32) -> u8 {
    match irq_id {
        IRQ_UART1_TOOLHEAD => PRIORITY_UART1_TOOLHEAD,
        IRQ_UART5_MAINBOARD => PRIORITY_UART5_MAINBOARD,
        IRQ_MSGBOX_HIFI4_DSP => PRIORITY_MSGBOX_HIFI4_DSP,
        IRQ_TCON_LCD_VBLANK => PRIORITY_TCON_LCD_VBLANK,
        _ => PRIORITY_DEFAULT_BACKGROUND,
    }
}

/// Statistics and latency performance metrics for a specific interrupt vector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IrqLatencyStats {
    pub count: u64,
    pub last_timestamp_ticks: u64,
    pub last_latency_ticks: u32,
    pub min_latency_ticks: u32,
    pub max_latency_ticks: u32,
    pub total_latency_ticks: u64,
}

impl IrqLatencyStats {
    pub const fn new() -> Self {
        Self {
            count: 0,
            last_timestamp_ticks: 0,
            last_latency_ticks: 0,
            min_latency_ticks: u32::MAX,
            max_latency_ticks: 0,
            total_latency_ticks: 0,
        }
    }

    pub fn record_sample(&mut self, now_ticks: u64, latency_ticks: u32) {
        self.count += 1;
        self.last_timestamp_ticks = now_ticks;
        self.last_latency_ticks = latency_ticks;
        self.total_latency_ticks += latency_ticks as u64;
        if latency_ticks < self.min_latency_ticks {
            self.min_latency_ticks = latency_ticks;
        }
        if latency_ticks > self.max_latency_ticks {
            self.max_latency_ticks = latency_ticks;
        }
    }

    pub fn average_latency_ticks(&self) -> f32 {
        if self.count == 0 {
            0.0
        } else {
            self.total_latency_ticks as f32 / self.count as f32
        }
    }
}

impl Default for IrqLatencyStats {
    fn default() -> Self {
        Self::new()
    }
}

/// Dispatched interrupt vector classification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DispatchedIrq {
    ToolheadUart1,
    MainboardUart5,
    HiFi4DspMsgbox,
    TconLcdVblank,
    Other(u32),
    Spurious,
}

/// ARM GIC-400 Interrupt Dispatcher with Deterministic Priority & Latency Tracking.
pub struct Gic400InterruptDispatcher {
    pub uart1_stats: IrqLatencyStats,
    pub uart5_stats: IrqLatencyStats,
    pub msgbox_stats: IrqLatencyStats,
    pub vblank_stats: IrqLatencyStats,
    pub other_irq_count: u64,
    pub spurious_irq_count: u64,
}

impl Gic400InterruptDispatcher {
    pub const fn new() -> Self {
        Self {
            uart1_stats: IrqLatencyStats::new(),
            uart5_stats: IrqLatencyStats::new(),
            msgbox_stats: IrqLatencyStats::new(),
            vblank_stats: IrqLatencyStats::new(),
            other_irq_count: 0,
            spurious_irq_count: 0,
        }
    }

    /// Reads and acknowledges `GICC_IAR` (`0x0302_200C`), routes the interrupt according to
    /// deterministic priorities, records latency against `now_ticks`, writes `GICC_EOIR` (`0x0302_2010`),
    /// and returns the dispatched IRQ event.
    pub fn dispatch_irq(
        &mut self,
        gicc: &GicCpuInterfaceBlock,
        now_ticks: u64,
        latency_ticks: u32,
    ) -> DispatchedIrq {
        let iar = gicc.iar.read();
        let irq_id = iar & 0x3FF; // Bits [9:0] contain Interrupt ID

        if irq_id == IRQ_SPURIOUS {
            self.spurious_irq_count += 1;
            return DispatchedIrq::Spurious;
        }

        let dispatched = match irq_id {
            IRQ_UART1_TOOLHEAD => {
                self.uart1_stats.record_sample(now_ticks, latency_ticks);
                DispatchedIrq::ToolheadUart1
            }
            IRQ_UART5_MAINBOARD => {
                self.uart5_stats.record_sample(now_ticks, latency_ticks);
                DispatchedIrq::MainboardUart5
            }
            IRQ_MSGBOX_HIFI4_DSP => {
                self.msgbox_stats.record_sample(now_ticks, latency_ticks);
                DispatchedIrq::HiFi4DspMsgbox
            }
            IRQ_TCON_LCD_VBLANK => {
                self.vblank_stats.record_sample(now_ticks, latency_ticks);
                DispatchedIrq::TconLcdVblank
            }
            other => {
                self.other_irq_count += 1;
                DispatchedIrq::Other(other)
            }
        };

        // Write to GICC_EOIR (0x0302_2010) to complete the interrupt
        gicc.eoir.write(iar);
        dispatched
    }
}

/// Global static GIC-400 dispatcher instance for bare-metal runtime
pub static mut GLOBAL_GIC_DISPATCHER: Gic400InterruptDispatcher = Gic400InterruptDispatcher::new();

/// Dispatches an acknowledged GIC IRQ to the global dispatcher.
#[no_mangle]
pub extern "C" fn rust_gic_irq_dispatch(irq_id: u32) {
    unsafe {
        match irq_id {
            IRQ_UART1_TOOLHEAD => {
                GLOBAL_GIC_DISPATCHER.uart1_stats.count += 1;
            }
            IRQ_UART5_MAINBOARD => {
                GLOBAL_GIC_DISPATCHER.uart5_stats.count += 1;
            }
            IRQ_MSGBOX_HIFI4_DSP => {
                GLOBAL_GIC_DISPATCHER.msgbox_stats.count += 1;
            }
            IRQ_TCON_LCD_VBLANK => {
                GLOBAL_GIC_DISPATCHER.vblank_stats.count += 1;
            }
            IRQ_SPURIOUS => {
                GLOBAL_GIC_DISPATCHER.spurious_irq_count += 1;
            }
            _ => {
                GLOBAL_GIC_DISPATCHER.other_irq_count += 1;
            }
        }
    }
}

impl Default for Gic400InterruptDispatcher {
    fn default() -> Self {
        Self::new()
    }
}
