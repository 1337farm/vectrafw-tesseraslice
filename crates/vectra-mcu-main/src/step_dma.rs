//! Dual-Channel Timer/DMA Step Pulse Engine (`TIM1` @ $40\text{ kHz}$) for the
//! Nations Tech `N32G455VEL7` Mainboard Motion MCU.
//!
//! Uses STM32F103-derived APB2 `GPIOx_PBSC` atomic bit set/reset registers (`0x10` offset):
//! - `TIM1_CH1` (`DMA1_CH2`) -> `GPIOA->PBSC` (`0x4001_0810`): Y-Step (`PA3`), Y-Dir (`PA2`), Z-Dir (`PA7`).
//! - `TIM1_CH2` (`DMA1_CH3`) -> `GPIOC->PBSC` (`0x4001_1010`): X-Step (`PC1`), X-Dir (`PC0`), Z-Step (`PC4`).
//! - `TIM1_CCR1` ($1.0\ \mu\text{s}$ / 144 clock cycles @ 144 MHz): Hardware compare clear writing
//!   upper-16-bit reset masks to `GPIOA->PBSC` and `GPIOC->PBSC`.

use core::ptr::{read_volatile, write_volatile};
use vectra_core::hardware_map::n32g455_mainboard::*;

/// Circular DMA buffers holding 32-bit `GPIOx_PBSC` masks across the 10 sub-ticks
/// ($25\ \mu\text{s}$ each) of a single $250\ \mu\text{s}$ ($4.0\text{ kHz}$) kinodynamic frame.
pub static mut DMA_A_BUF: [u32; SUBTICKS_PER_FRAME] = [0; SUBTICKS_PER_FRAME];
pub static mut DMA_C_BUF: [u32; SUBTICKS_PER_FRAME] = [0; SUBTICKS_PER_FRAME];

/// Upper-16-bit `PBSC` reset masks to pull step pins low after $1.0\ \mu\text{s}$ ($t_{\text{STEP}} \ge 1.0\ \mu\text{s}$).
pub const GPIOA_STEP_CLEAR_MASK: u32 = 1 << (Y_STEP_PIN as u32 + 16); // Reset PA3 (Y-Step)
pub const GPIOC_STEP_CLEAR_MASK: u32 =
    (1 << (X_STEP_PIN as u32 + 16)) | (1 << (Z_STEP_PIN as u32 + 16)); // Reset PC1 (X-Step), PC4 (Z-Step)

/// Encodes signed delta steps (`dx`, `dy`, `dz`, each in `-10..=10`) for one $250\ \mu\text{s}$ frame
/// into 10 sub-tick `GPIOA->PBSC` and `GPIOC->PBSC` bitmasks using Bresenham error accumulation.
pub fn encode_subtick_pbsc_masks(
    dx_steps: i8,
    dy_steps: i8,
    dz_steps: i8,
    gpioa_out: &mut [u32; SUBTICKS_PER_FRAME],
    gpioc_out: &mut [u32; SUBTICKS_PER_FRAME],
) {
    // Direction bits in PBSC: bits [15:0] set high (+dir), bits [31:16] reset low (-dir)
    let x_dir_mask: u32 = if dx_steps >= 0 {
        1 << (X_DIR_PIN as u32)
    } else {
        1 << (X_DIR_PIN as u32 + 16)
    };
    let y_dir_mask: u32 = if dy_steps >= 0 {
        1 << (Y_DIR_PIN as u32)
    } else {
        1 << (Y_DIR_PIN as u32 + 16)
    };
    let z_dir_mask: u32 = if dz_steps >= 0 {
        1 << (Z_DIR_PIN as u32)
    } else {
        1 << (Z_DIR_PIN as u32 + 16)
    };

    let abs_x = (dx_steps.unsigned_abs() as usize).min(SUBTICKS_PER_FRAME);
    let abs_y = (dy_steps.unsigned_abs() as usize).min(SUBTICKS_PER_FRAME);
    let abs_z = (dz_steps.unsigned_abs() as usize).min(SUBTICKS_PER_FRAME);

    let mut err_x = 0usize;
    let mut err_y = 0usize;
    let mut err_z = 0usize;

    for tick in 0..SUBTICKS_PER_FRAME {
        let mut mask_a = y_dir_mask | z_dir_mask;
        let mut mask_c = x_dir_mask;

        err_x += abs_x;
        if err_x >= SUBTICKS_PER_FRAME {
            err_x -= SUBTICKS_PER_FRAME;
            mask_c |= 1 << (X_STEP_PIN as u32); // Set PC1 high
        } else {
            mask_c |= 1 << (X_STEP_PIN as u32 + 16); // Ensure PC1 low
        }

        err_y += abs_y;
        if err_y >= SUBTICKS_PER_FRAME {
            err_y -= SUBTICKS_PER_FRAME;
            mask_a |= 1 << (Y_STEP_PIN as u32); // Set PA3 high
        } else {
            mask_a |= 1 << (Y_STEP_PIN as u32 + 16); // Ensure PA3 low
        }

        err_z += abs_z;
        if err_z >= SUBTICKS_PER_FRAME {
            err_z -= SUBTICKS_PER_FRAME;
            mask_c |= 1 << (Z_STEP_PIN as u32); // Set PC4 high
        } else {
            mask_c |= 1 << (Z_STEP_PIN as u32 + 16); // Ensure PC4 low
        }

        gpioa_out[tick] = mask_a;
        gpioc_out[tick] = mask_c;
    }
}

/// Initializes the N32G455VEL7 `TIM1` + `DMA1_CH2` / `DMA1_CH3` 40 kHz dual-port step engine.
///
/// # Safety
/// Performs direct volatile register writes to N32G455 physical peripheral addresses.
/// Must only be invoked on actual N32G455 hardware.
pub unsafe fn init_step_dma_engine() {
    // 1. Enable APB2 Clocks for GPIOA (Bit 2), GPIOC (Bit 4), TIM1 (Bit 11) and AHB Clock for DMA1 (Bit 0)
    let rcc_apb2enr = (RCC_BASE + RCC_APB2PCLKEN_OFFSET) as *mut u32;
    let rcc_ahbenr = (RCC_BASE + RCC_AHBPCLKEN_OFFSET) as *mut u32;
    write_volatile(
        rcc_apb2enr,
        read_volatile(rcc_apb2enr) | (1 << 2) | (1 << 4) | (1 << 11),
    );
    write_volatile(rcc_ahbenr, read_volatile(rcc_ahbenr) | (1 << 0));

    // 2. Configure Pin Directions via STM32F1/N32G455 4-bit Port Configuration Registers (GPIOx_PL_CFG)
    // GPIOA Pin 2 (Y-Dir), Pin 3 (Y-Step), Pin 7 (Z-Dir) as 50 MHz Push-Pull Output (0b0011 = 0x3)
    let gpioa_crl = GPIOA_BASE as *mut u32;
    let crl_a = read_volatile(gpioa_crl);
    write_volatile(
        gpioa_crl,
        (crl_a & !((0xFF << 8) | (0xF << 28))) | (0x33 << 8) | (0x3 << 28),
    );

    // GPIOC Pin 0 (X-Dir), Pin 1 (X-Step), Pin 4 (Z-Step) as 50 MHz Push-Pull Output (0b0011 = 0x3)
    let gpioc_crl = GPIOC_BASE as *mut u32;
    let crl_c = read_volatile(gpioc_crl);
    write_volatile(gpioc_crl, (crl_c & !0x000F_00FF) | 0x0003_0033);

    // 3. Configure TIM1 for 40 kHz Sub-Tick DMA Engine (144 MHz / 3600 = 40 kHz, 25 us)
    write_volatile((TIM1_BASE + 0x28) as *mut u32, 0); // TIM1_PSC = 0
    write_volatile((TIM1_BASE + 0x2C) as *mut u32, TIM1_ARR_40KHZ); // TIM1_ARR = 3599
    write_volatile((TIM1_BASE + 0x34) as *mut u32, TIM1_CCR1_1US_CLEAR); // TIM1_CCR1 = 144 (1.0 us)

    // Enable DMA requests on CC1 (Bit 9) and CC2 (Bit 10) in TIM1_DIER
    let tim1_dier = (TIM1_BASE + 0x0C) as *mut u32;
    write_volatile(tim1_dier, read_volatile(tim1_dier) | (1 << 9) | (1 << 10));

    // 4. Configure DMA1 Channel 2 (TIM1_CH1 -> GPIOA->PBSC 0x4001_0810)
    write_volatile(
        (DMA1_BASE + 0x0024) as *mut u32,
        (GPIOA_BASE + GPIO_PBSC_OFFSET) as u32,
    );
    write_volatile(
        (DMA1_BASE + 0x0028) as *mut u32,
        (&raw const DMA_A_BUF) as *const u32 as usize as u32,
    );
    write_volatile((DMA1_BASE + 0x0020) as *mut u32, SUBTICKS_PER_FRAME as u32);
    // CCR: DIR=1 (Mem2Periph), CIRC=1, MINC=1, PSIZE=32-bit, MSIZE=32-bit, PL=High, EN=1
    write_volatile(
        (DMA1_BASE + 0x001C) as *mut u32,
        (1 << 4) | (1 << 5) | (1 << 7) | (0b10 << 8) | (0b10 << 10) | (0b10 << 12) | 1,
    );

    // 5. Configure DMA1 Channel 3 (TIM1_CH2 -> GPIOC->PBSC 0x4001_1010)
    write_volatile(
        (DMA1_BASE + 0x0038) as *mut u32,
        (GPIOC_BASE + GPIO_PBSC_OFFSET) as u32,
    );
    write_volatile(
        (DMA1_BASE + 0x003C) as *mut u32,
        (&raw const DMA_C_BUF) as *const u32 as usize as u32,
    );
    write_volatile((DMA1_BASE + 0x0034) as *mut u32, SUBTICKS_PER_FRAME as u32);
    write_volatile(
        (DMA1_BASE + 0x0030) as *mut u32,
        (1 << 4) | (1 << 5) | (1 << 7) | (0b10 << 8) | (0b10 << 10) | (0b10 << 12) | 1,
    );

    // 6. Start TIM1 Counter (CEN = Bit 0)
    let tim1_cr1 = (TIM1_BASE + 0x00) as *mut u32;
    write_volatile(tim1_cr1, read_volatile(tim1_cr1) | 1);
}

/// Hardware-delayed $1.0\ \mu\text{s}$ compare clear handler pulling `PA3`, `PC1`, and `PC4` step pins low.
///
/// # Safety
/// Performs direct volatile writes to `GPIOA->PBSC` and `GPIOC->PBSC`.
#[inline(always)]
pub unsafe fn clear_step_pins_hardware_delayed() {
    write_volatile(
        (GPIOC_BASE + GPIO_PBSC_OFFSET) as *mut u32,
        GPIOC_STEP_CLEAR_MASK,
    );
    write_volatile(
        (GPIOA_BASE + GPIO_PBSC_OFFSET) as *mut u32,
        GPIOA_STEP_CLEAR_MASK,
    );
}

/// Immediately flushes the `DMA_A_BUF` and `DMA_C_BUF` queues and halts step output upon
/// receiving a Split-MCU Homing Interrupt command from Host Core 1 over `UART5`.
pub fn flush_dma_buffers_for_homing_halt(
    dma_a: &mut [u32; SUBTICKS_PER_FRAME],
    dma_c: &mut [u32; SUBTICKS_PER_FRAME],
) {
    dma_a.fill(GPIOA_STEP_CLEAR_MASK);
    dma_c.fill(GPIOC_STEP_CLEAR_MASK);
}
