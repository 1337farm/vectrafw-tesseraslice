#![forbid(unsafe_code)]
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
use crate::registers::T113UartRegisterBlock;
use vectra_core::hardware_map::t113_s3::*;
use vectra_core::mmio::{MmioReg, ReadWrite};

/// 16550 UART Register Offsets (Allwinner T113-S3 `UART1` / `UART5`).
pub const UART_RBR_THR_DLL_OFFSET: usize = 0x00;
pub const UART_IER_DLH_OFFSET: usize = 0x04;
pub const UART_FCR_IIR_OFFSET: usize = 0x08;
pub const UART_LCR_OFFSET: usize = 0x0C;

/// Re-parents `APB2_CLK_REG` (`0x0200_1524`) to `PLL_PERIPH0(1X)` ($600\text{ MHz}$), $N=1, M=4 \implies 150\text{ MHz}$.
///
/// Consumes exclusive `&mut` ownership of the singleton `APB2_CLK_REG` token from `Peripherals::take()`.
pub fn configure_apb2_clock_230400(apb2_clk: &mut MmioReg<u32, APB2_CLK_REG, ReadWrite>) {
    // Source: PLL_PERIPH0(1X) (0x01 << 24), N=1 (0x00 << 8), M=4 (0x03 << 0)
    apb2_clk.write(APB2_CLK_PLL_PERIPH0_150MHZ);
    memory_barrier_dsb();
}

/// Configures a T113-S3 16550 UART peripheral (`UART1` or `UART5`) for 8N1
/// at $230,400\text{ baud}$ using the corrected $150\text{ MHz}$ APB2 divisor (`DLL = 41`).
pub fn init_uart_230400(uart: &mut T113UartRegisterBlock) {
    // 1. Assert DLAB (Bit 7) in LCR to unlock Divisor Latch Registers
    uart.lcr.write(0x80);
    uart.rbr_thr_dll.write((UART_DLL_CORRECTED_230400 & 0xFF) as u32);
    uart.ier_dlh.write((UART_DLL_CORRECTED_230400 >> 8) as u32);

    // 2. Clear DLAB and select 8 data bits, 1 stop bit, no parity (8N1 = 0x03)
    uart.lcr.write(0x03);

    // 3. Enable and reset 64-byte hardware Tx/Rx FIFOs + DMA Mode 1 (0x07 | 0x08)
    uart.iir_fcr.write(0x0F);
    memory_barrier_dsb();
}

/// Analytical verifier returning `(actual_baud_hz, relative_error_percent)` for any `(apb2_hz, dll)`.
#[inline(always)]
pub const fn compute_uart_baud_accuracy(apb2_hz: u32, dll: u16, target_baud: u32) -> (f32, f32) {
    let actual = (apb2_hz as f32) / (16.0 * (dll as f32));
    let err_pct = ((actual - (target_baud as f32)) / (target_baud as f32)) * 100.0;
    (actual, err_pct)
}

#[cfg(test)]
mod tests {
    use super::init_uart_230400;
    use crate::registers::T113UartRegisterBlock;

    #[test]
    fn contract_init_uart_230400_programs_divisor_8n1_and_fifo() {
        let mut uart = T113UartRegisterBlock::default();
        init_uart_230400(&mut uart);
        assert_eq!(uart.rbr_thr_dll.read(), 41);
        assert_eq!(uart.ier_dlh.read(), 0);
        assert_eq!(uart.lcr.read(), 0x03);
        assert_eq!(uart.iir_fcr.read(), 0x0F);
    }
}
