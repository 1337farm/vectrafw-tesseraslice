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

pub static GPIOA_STEP_CLEAR_MASK_STATIC: u32 = GPIOA_STEP_CLEAR_MASK;
pub static GPIOC_STEP_CLEAR_MASK_STATIC: u32 = GPIOC_STEP_CLEAR_MASK;

/// Circular DMA buffer frame holding 32-bit `GPIOx_PBSC` masks across the 10 sub-ticks
/// of a single $250\ \mu\text{s}$ kinodynamic frame, alongside signed step pulse tallies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DmaSubtickFrame {
    pub gpioa: [u32; SUBTICKS_PER_FRAME],
    pub gpioc: [u32; SUBTICKS_PER_FRAME],
    pub step_counts: [i8; 4],
}

impl DmaSubtickFrame {
    pub const fn empty() -> Self {
        Self {
            gpioa: [GPIOA_STEP_CLEAR_MASK; SUBTICKS_PER_FRAME],
            gpioc: [GPIOC_STEP_CLEAR_MASK; SUBTICKS_PER_FRAME],
            step_counts: [0; 4],
        }
    }

    #[inline(always)]
    pub fn steps(&self) -> [i8; 4] {
        self.step_counts
    }
}

/// Persistent Sub-Step Direct Digital Synthesis (DDS) Phase Accumulator.
///
/// Prevents periodic $4\text{ kHz}$ frame-boundary micro-stutter by persisting
/// fractional step phase ($Q16.16$) and sub-tick Bresenham error remainders across
/// consecutive $250\ \mu\text{s}$ kinodynamic frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PersistentStepDdsState {
    /// Persistent Q16.16 fractional step phase accumulators [0, 65536) for X/A, Y/B, Z, E
    pub phase_q16: [i32; 4],
    /// Persistent sub-tick Bresenham remainder accumulators across 250us frames
    pub subtick_err: [i32; 4],
    /// Last direction bits for hysteresis-free direction setup timing
    pub dir_mask: u8,
}

impl PersistentStepDdsState {
    pub const fn new() -> Self {
        Self {
            phase_q16: [0; 4],
            subtick_err: [0; 4],
            dir_mask: 0x0F,
        }
    }

    /// Accumulates exact Q16.16 fractional steps per sub-tick without ever resetting
    /// phase at the $250\ \mu\text{s}$ frame boundary, generating micro-stutter-free step pulses.
    pub fn encode_frame_from_q16_velocity(
        &mut self,
        steps_per_frame_q16: [i32; 4],
    ) -> DmaSubtickFrame {
        for a in 0..4 {
            if steps_per_frame_q16[a] > 0 {
                self.dir_mask |= 1 << a;
            } else if steps_per_frame_q16[a] < 0 {
                self.dir_mask &= !(1 << a);
            }
        }

        let x_dir_high = (self.dir_mask & (1 << 0)) != 0;
        let y_dir_high = (self.dir_mask & (1 << 1)) != 0;
        let z_dir_high = (self.dir_mask & (1 << 2)) != 0;
        let e_dir_high = (self.dir_mask & (1 << 3)) != 0;

        let x_dir_mask: u32 = if x_dir_high {
            1 << (X_DIR_PIN as u32)
        } else {
            1 << (X_DIR_PIN as u32 + 16)
        };
        let y_dir_mask: u32 = if y_dir_high {
            1 << (Y_DIR_PIN as u32)
        } else {
            1 << (Y_DIR_PIN as u32 + 16)
        };
        let z_dir_mask: u32 = if z_dir_high {
            1 << (Z_DIR_PIN as u32)
        } else {
            1 << (Z_DIR_PIN as u32 + 16)
        };

        let mut abs_v = [0i32; 4];
        let mut step_inc = [0i32; 4];
        let mut rem_inc = [0i32; 4];

        for a in 0..4 {
            let v = steps_per_frame_q16[a].abs();
            abs_v[a] = v;
            step_inc[a] = v / (SUBTICKS_PER_FRAME as i32);
            rem_inc[a] = v % (SUBTICKS_PER_FRAME as i32);
        }

        let mut frame = DmaSubtickFrame::empty();

        for tick in 0..SUBTICKS_PER_FRAME {
            let mut mask_a = y_dir_mask | z_dir_mask;
            let mut mask_c = x_dir_mask;

            // Axis 0: X
            self.subtick_err[0] += rem_inc[0];
            let mut inc_0 = step_inc[0];
            if self.subtick_err[0] >= SUBTICKS_PER_FRAME as i32 {
                self.subtick_err[0] -= SUBTICKS_PER_FRAME as i32;
                inc_0 += 1;
            }
            self.phase_q16[0] += inc_0;
            if self.phase_q16[0] >= 65536 {
                self.phase_q16[0] -= 65536;
                mask_c |= 1 << (X_STEP_PIN as u32);
                frame.step_counts[0] += if x_dir_high { 1 } else { -1 };
            } else {
                mask_c |= 1 << (X_STEP_PIN as u32 + 16);
            }

            // Axis 1: Y
            self.subtick_err[1] += rem_inc[1];
            let mut inc_1 = step_inc[1];
            if self.subtick_err[1] >= SUBTICKS_PER_FRAME as i32 {
                self.subtick_err[1] -= SUBTICKS_PER_FRAME as i32;
                inc_1 += 1;
            }
            self.phase_q16[1] += inc_1;
            if self.phase_q16[1] >= 65536 {
                self.phase_q16[1] -= 65536;
                mask_a |= 1 << (Y_STEP_PIN as u32);
                frame.step_counts[1] += if y_dir_high { 1 } else { -1 };
            } else {
                mask_a |= 1 << (Y_STEP_PIN as u32 + 16);
            }

            // Axis 2: Z
            self.subtick_err[2] += rem_inc[2];
            let mut inc_2 = step_inc[2];
            if self.subtick_err[2] >= SUBTICKS_PER_FRAME as i32 {
                self.subtick_err[2] -= SUBTICKS_PER_FRAME as i32;
                inc_2 += 1;
            }
            self.phase_q16[2] += inc_2;
            if self.phase_q16[2] >= 65536 {
                self.phase_q16[2] -= 65536;
                mask_c |= 1 << (Z_STEP_PIN as u32);
                frame.step_counts[2] += if z_dir_high { 1 } else { -1 };
            } else {
                mask_c |= 1 << (Z_STEP_PIN as u32 + 16);
            }

            // Axis 3: E
            self.subtick_err[3] += rem_inc[3];
            let mut inc_3 = step_inc[3];
            if self.subtick_err[3] >= SUBTICKS_PER_FRAME as i32 {
                self.subtick_err[3] -= SUBTICKS_PER_FRAME as i32;
                inc_3 += 1;
            }
            self.phase_q16[3] += inc_3;
            if self.phase_q16[3] >= 65536 {
                self.phase_q16[3] -= 65536;
                frame.step_counts[3] += if e_dir_high { 1 } else { -1 };
            }

            frame.gpioa[tick] = mask_a;
            frame.gpioc[tick] = mask_c;
        }

        frame
    }

    /// Carries `self.subtick_err` across consecutive $250\ \mu\text{s}$ frames so constant
    /// velocity across frames produces strictly uniform step spacing across frame boundaries.
    pub fn encode_subtick_pbsc_masks_persistent(
        &mut self,
        dx_steps: i8,
        dy_steps: i8,
        dz_steps: i8,
        de_steps: i8,
    ) -> DmaSubtickFrame {
        if dx_steps > 0 {
            self.dir_mask |= 1 << 0;
        } else if dx_steps < 0 {
            self.dir_mask &= !(1 << 0);
        }
        if dy_steps > 0 {
            self.dir_mask |= 1 << 1;
        } else if dy_steps < 0 {
            self.dir_mask &= !(1 << 1);
        }
        if dz_steps > 0 {
            self.dir_mask |= 1 << 2;
        } else if dz_steps < 0 {
            self.dir_mask &= !(1 << 2);
        }
        if de_steps > 0 {
            self.dir_mask |= 1 << 3;
        } else if de_steps < 0 {
            self.dir_mask &= !(1 << 3);
        }

        let x_dir_high = (self.dir_mask & (1 << 0)) != 0;
        let y_dir_high = (self.dir_mask & (1 << 1)) != 0;
        let z_dir_high = (self.dir_mask & (1 << 2)) != 0;
        let e_dir_high = (self.dir_mask & (1 << 3)) != 0;

        let x_dir_mask: u32 = if x_dir_high {
            1 << (X_DIR_PIN as u32)
        } else {
            1 << (X_DIR_PIN as u32 + 16)
        };
        let y_dir_mask: u32 = if y_dir_high {
            1 << (Y_DIR_PIN as u32)
        } else {
            1 << (Y_DIR_PIN as u32 + 16)
        };
        let z_dir_mask: u32 = if z_dir_high {
            1 << (Z_DIR_PIN as u32)
        } else {
            1 << (Z_DIR_PIN as u32 + 16)
        };

        let abs_x = (dx_steps.unsigned_abs() as i32).min(SUBTICKS_PER_FRAME as i32);
        let abs_y = (dy_steps.unsigned_abs() as i32).min(SUBTICKS_PER_FRAME as i32);
        let abs_z = (dz_steps.unsigned_abs() as i32).min(SUBTICKS_PER_FRAME as i32);
        let abs_e = (de_steps.unsigned_abs() as i32).min(SUBTICKS_PER_FRAME as i32);

        let mut frame = DmaSubtickFrame::empty();

        for tick in 0..SUBTICKS_PER_FRAME {
            let mut mask_a = y_dir_mask | z_dir_mask;
            let mut mask_c = x_dir_mask;

            self.subtick_err[0] += abs_x;
            if self.subtick_err[0] >= SUBTICKS_PER_FRAME as i32 {
                self.subtick_err[0] -= SUBTICKS_PER_FRAME as i32;
                mask_c |= 1 << (X_STEP_PIN as u32);
                frame.step_counts[0] += if x_dir_high { 1 } else { -1 };
            } else {
                mask_c |= 1 << (X_STEP_PIN as u32 + 16);
            }

            self.subtick_err[1] += abs_y;
            if self.subtick_err[1] >= SUBTICKS_PER_FRAME as i32 {
                self.subtick_err[1] -= SUBTICKS_PER_FRAME as i32;
                mask_a |= 1 << (Y_STEP_PIN as u32);
                frame.step_counts[1] += if y_dir_high { 1 } else { -1 };
            } else {
                mask_a |= 1 << (Y_STEP_PIN as u32 + 16);
            }

            self.subtick_err[2] += abs_z;
            if self.subtick_err[2] >= SUBTICKS_PER_FRAME as i32 {
                self.subtick_err[2] -= SUBTICKS_PER_FRAME as i32;
                mask_c |= 1 << (Z_STEP_PIN as u32);
                frame.step_counts[2] += if z_dir_high { 1 } else { -1 };
            } else {
                mask_c |= 1 << (Z_STEP_PIN as u32 + 16);
            }

            self.subtick_err[3] += abs_e;
            if self.subtick_err[3] >= SUBTICKS_PER_FRAME as i32 {
                self.subtick_err[3] -= SUBTICKS_PER_FRAME as i32;
                frame.step_counts[3] += if e_dir_high { 1 } else { -1 };
            }

            frame.gpioa[tick] = mask_a;
            frame.gpioc[tick] = mask_c;
        }

        frame
    }
}

impl Default for PersistentStepDdsState {
    fn default() -> Self {
        Self::new()
    }
}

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
    write_volatile((TIM1_BASE + 0x34) as *mut u32, 3455); // TIM1_CCR1 = 3455 (SET event)
    write_volatile((TIM1_BASE + 0x38) as *mut u32, 3455); // TIM1_CCR2 = 3455 (SET event)
    write_volatile((TIM1_BASE + 0x40) as *mut u32, 3599); // TIM1_CCR4 = 3599 (CLEAR event)

    // Enable DMA requests on CC1 (Bit 9) and CC2 (Bit 10) in TIM1_DIER
    let tim1_dier = (TIM1_BASE + 0x0C) as *mut u32;
    write_volatile(
        tim1_dier,
        read_volatile(tim1_dier) | (1 << 8) | (1 << 9) | (1 << 10) | (1 << 12),
    );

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

    // 6. Configure DMA1 Channel 5 (TIM1_UP -> GPIOC->PBSC 0x4001_1010 CLEAR mask)
    write_volatile(
        (DMA1_BASE + 0x005C) as *mut u32,
        (GPIOC_BASE + GPIO_PBSC_OFFSET) as u32,
    );
    write_volatile(
        (DMA1_BASE + 0x0060) as *mut u32,
        (&raw const GPIOC_STEP_CLEAR_MASK_STATIC) as *const u32 as usize as u32,
    );
    write_volatile((DMA1_BASE + 0x0058) as *mut u32, 1);
    // CCR: DIR=1, CIRC=1, MINC=0, PSIZE=32-bit, MSIZE=32-bit, PL=High, EN=1
    write_volatile(
        (DMA1_BASE + 0x0054) as *mut u32,
        (1 << 4) | (1 << 5) | (0b10 << 8) | (0b10 << 10) | (0b10 << 12) | 1,
    );

    // 7. Configure DMA1 Channel 4 (TIM1_CH4 -> GPIOA->PBSC 0x4001_0810 CLEAR mask)
    write_volatile(
        (DMA1_BASE + 0x0048) as *mut u32,
        (GPIOA_BASE + GPIO_PBSC_OFFSET) as u32,
    );
    write_volatile(
        (DMA1_BASE + 0x004C) as *mut u32,
        (&raw const GPIOA_STEP_CLEAR_MASK_STATIC) as *const u32 as usize as u32,
    );
    write_volatile((DMA1_BASE + 0x0044) as *mut u32, 1);
    write_volatile(
        (DMA1_BASE + 0x0040) as *mut u32,
        (1 << 4) | (1 << 5) | (0b10 << 8) | (0b10 << 10) | (0b10 << 12) | 1,
    );

    // 8. Start TIM1 Counter (CEN = Bit 0)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_persistent_dds_eliminates_4khz_frame_boundary_jitter() {
        let mut dds = PersistentStepDdsState::new();

        // 2.35 steps per 250us frame (4 kHz frame rate)
        // In Q16.16: 2.35 * 65536 = 154009.6 => 154010
        let steps_q16_x = 154010;
        let mut step_subtick_indices = [0usize; 300];
        let mut step_count = 0;
        let total_frames = 100;

        for frame_idx in 0..total_frames {
            let frame = dds.encode_frame_from_q16_velocity([steps_q16_x, 0, 0, 0]);

            for tick in 0..SUBTICKS_PER_FRAME {
                let global_subtick = frame_idx * SUBTICKS_PER_FRAME + tick;
                // PC1 is X Step pin
                let stepped = (frame.gpioc[tick] & (1 << (X_STEP_PIN as u32))) != 0;
                if stepped {
                    assert!(step_count < step_subtick_indices.len());
                    step_subtick_indices[step_count] = global_subtick;
                    step_count += 1;
                }
            }
        }

        // Expected steps: 100 * 2.35 = 235 steps
        assert_eq!(
            step_count, 235,
            "Total steps emitted must exactly equal 235"
        );

        // Verify inter-step intervals across all 1000 subticks:
        // Nominal interval is 10 subticks / 2.35 steps = 4.255 subticks.
        // Discrete intervals must strictly be 4 or 5 subticks, with zero boundary jitter!
        let mut interval_counts = [0usize; 10];
        for i in 1..step_count {
            let dt = step_subtick_indices[i] - step_subtick_indices[i - 1];
            assert!(
                dt == 4 || dt == 5,
                "Subtick interval {} at step {} exceeds allowed jitter-free bounds [4, 5]",
                dt,
                i
            );
            if dt < interval_counts.len() {
                interval_counts[dt] += 1;
            }
        }

        assert!(interval_counts[4] > 160 && interval_counts[4] < 190);
        assert!(interval_counts[5] > 50 && interval_counts[5] < 75);
    }

    #[test]
    fn test_persistent_subtick_bresenham_carryover() {
        let mut dds = PersistentStepDdsState::new();

        let f1 = dds.encode_subtick_pbsc_masks_persistent(3, 0, 0, 0);
        assert_eq!(f1.step_counts[0], 3);

        let f2 = dds.encode_subtick_pbsc_masks_persistent(3, 0, 0, 0);
        assert_eq!(f2.step_counts[0], 3);
    }
}
