//! Allwinner T113-S3 Clock Control Unit (CCU) & 230,400 Baud UART Error Correction (`ccu_uart.rs`).
//!
//! Eliminates the +8.51% baud rate timing error caused by sourcing `APB2` from the default
//! $24\text{ MHz}$ HOSC ($\text{DLL} = 6 \implies 250,000\text{ baud}$):
//! - Re-parents `APB2_CLK_REG` (`0x0200_1524`) to `PLL_PERIPH0(1X)` ($600\text{ MHz}$) with
//!   pre-divider $N = 1$ and divider $M = 4$, yielding $f_{\text{APB2}} = 150\text{ MHz}$.
//! - Programs 16550 UART Divisor Latch `DLL = 41` ($\text{DLH} = 0$) on `/dev/ttyS1` (`0x0250_0400`,
//!   Toolhead E-Board) and `/dev/ttyS5` (`0x0250_1400`, Mainboard Motion MCU), achieving
//!   $228,658.53\text{ baud}$ ($-0.756\%$ error, well inside the $\pm 2.5\%$ receiver margin).

use crate::boot::memory_barrier_dsb;
use core::ptr::write_volatile;
use vectra_core::hardware_map::t113_s3::*;

/// 16550 UART Register Offsets (Allwinner T113-S3 `UART1` / `UART5`).
pub const UART_RBR_THR_DLL_OFFSET: usize = 0x00;
pub const UART_IER_DLH_OFFSET: usize = 0x04;
pub const UART_FCR_IIR_OFFSET: usize = 0x08;
pub const UART_LCR_OFFSET: usize = 0x0C;

/// Re-parents `APB2_CLK_REG` (`0x0200_1524`) to `PLL_PERIPH0(1X)` ($600\text{ MHz}$), $N=1, M=4 \implies 150\text{ MHz}$.
///
/// # Safety
/// Writes directly to the Allwinner T113-S3 CCU `APB2_CLK_REG` physical address.
pub unsafe fn configure_apb2_clock_230400() {
    let apb2_clk_reg = APB2_CLK_REG as *mut u32;
    // Source: PLL_PERIPH0(1X) (0x01 << 24), N=1 (0x00 << 8), M=4 (0x03 << 0)
    write_volatile(apb2_clk_reg, APB2_CLK_PLL_PERIPH0_150MHZ);
    memory_barrier_dsb();
}

/// Configures a T113-S3 16550 UART peripheral (`UART1_BASE` or `UART5_BASE`) for 8N1
/// at $230,400\text{ baud}$ using the corrected $150\text{ MHz}$ APB2 divisor (`DLL = 41`).
///
/// # Safety
/// Writes directly to the specified UART base register block.
pub unsafe fn init_uart_230400(uart_base: usize) {
    let dll = (uart_base + UART_RBR_THR_DLL_OFFSET) as *mut u32;
    let dlh = (uart_base + UART_IER_DLH_OFFSET) as *mut u32;
    let fcr = (uart_base + UART_FCR_IIR_OFFSET) as *mut u32;
    let lcr = (uart_base + UART_LCR_OFFSET) as *mut u32;

    // 1. Assert DLAB (Bit 7) in LCR to unlock Divisor Latch Registers
    write_volatile(lcr, 0x80);
    write_volatile(dll, (UART_DLL_CORRECTED_230400 & 0xFF) as u32);
    write_volatile(dlh, (UART_DLL_CORRECTED_230400 >> 8) as u32);

    // 2. Clear DLAB and select 8 data bits, 1 stop bit, no parity (8N1 = 0x03)
    write_volatile(lcr, 0x03);

    // 3. Enable and reset 64-byte hardware Tx/Rx FIFOs + DMA Mode 1 (0x07 | 0x08)
    write_volatile(fcr, 0x0F);
    memory_barrier_dsb();
}

/// Analytical verifier returning `(actual_baud_hz, relative_error_percent)` for any `(apb2_hz, dll)`.
#[inline(always)]
pub const fn compute_uart_baud_accuracy(apb2_hz: u32, dll: u16, target_baud: u32) -> (f32, f32) {
    let actual = (apb2_hz as f32) / (16.0 * (dll as f32));
    let err_pct = ((actual - (target_baud as f32)) / (target_baud as f32)) * 100.0;
    (actual, err_pct)
}
