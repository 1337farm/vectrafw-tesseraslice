//! Real-Time Hardware ISR Dispatcher for the Nations Tech `N32G455VEL7` Mainboard MCU.
//!
//! Provides `MainboardIsrDispatcher` which handles:
//! - `TIM1_CC1` IRQ: $1.0\ \mu\text{s}$ delayed step pin clear pulling `PA3`, `PC1`, and `PC4` low.
//! - `EXTI4` (`!PB4`) IRQ: Under-bed strain gauge fast Z latch capturing bed touch events.
//! - `PVD` IRQ: Brownout detection immediately de-energizing the heated bed and disabling steppers.
//! - `UART5` RX IRQ: Host Core 1 motion and emergency command frame decoding.

use crate::protocol_executive::MainboardMcuExecutive;
use crate::registers::{GpioRegisterBlock, Tim1RegisterBlock};
use crate::step_dma::{GPIOA_STEP_CLEAR_MASK, GPIOC_STEP_CLEAR_MASK};
use crate::watchdog_brownout::PvdBrownoutDetector;

/// Mainboard Hardware ISR State Machine and Dispatcher.
pub struct MainboardIsrDispatcher {
    pub step_clear_count: u64,
    pub latched_z_nm: Option<i64>,
    pub latch_grams: u16,
    pub latch_count: u32,
    pub brownout_count: u32,
    pub brownout_detector: PvdBrownoutDetector,
    pub executive: MainboardMcuExecutive,
    pub z_endstop_tripped: bool,
    pub filament_runout_active: bool,
}

impl MainboardIsrDispatcher {
    pub const fn new() -> Self {
        Self {
            step_clear_count: 0,
            latched_z_nm: None,
            latch_grams: 0,
            latch_count: 0,
            brownout_count: 0,
            brownout_detector: PvdBrownoutDetector::new(),
            executive: MainboardMcuExecutive::new(),
            z_endstop_tripped: false,
            filament_runout_active: false,
        }
    }

    /// Handles the `TIM1_CC1` capture/compare interrupt ($1.0\ \mu\text{s}$ pulse elapsed).
    ///
    /// Pulls `PA3` (Y-Step), `PC1` (X-Step), and `PC4` (Z-Step) low via atomic `PBSC` writes.
    #[inline(always)]
    pub fn on_tim1_cc1_irq(
        &mut self,
        gpioa: &GpioRegisterBlock,
        gpioc: &GpioRegisterBlock,
    ) {
        gpioc.pbsc.write(GPIOC_STEP_CLEAR_MASK);
        gpioa.pbsc.write(GPIOA_STEP_CLEAR_MASK);
        self.step_clear_count += 1;
    }

    /// Handles `TIM1_CC1` with clearing the timer status register (`TIM1_STS` CC1IF bit).
    #[inline(always)]
    pub fn on_tim1_cc1_irq_with_status(
        &mut self,
        tim1: &Tim1RegisterBlock,
        gpioa: &GpioRegisterBlock,
        gpioc: &GpioRegisterBlock,
    ) {
        // Clear CC1IF (Bit 1) in TIM1_STS
        tim1.sts.modify(|s| s & !(1 << 1));
        self.on_tim1_cc1_irq(gpioa, gpioc);
    }

    /// Handles the active-low `EXTI4` interrupt on `!PB4` from the under-bed strain gauge sub-MCU.
    ///
    /// Immediately latches the current Z height in nanometers upon bed contact.
    pub fn on_exti4_pb4_irq(&mut self, current_z_nm: i64, grams: u16) -> bool {
        self.latched_z_nm = Some(current_z_nm);
        self.latch_grams = grams;
        self.latch_count += 1;
        self.executive
            .bed_leveling
            .on_pb4_active_low_interrupt(current_z_nm, grams)
    }

    /// Handles the physical Z limit switch `EXTI15` interrupt on `PB15` (at Z=220mm bottom travel).
    pub fn on_exti15_pb15_irq(&mut self, current_z_nm: i64) -> bool {
        self.z_endstop_tripped = true;
        self.latched_z_nm = Some(current_z_nm);
        true
    }

    /// Handles the filament runout switch `EXTI14` interrupt on `!PB14`.
    pub fn on_exti14_pb14_irq(&mut self, switch_open: bool) -> bool {
        self.filament_runout_active = switch_open;
        switch_open
    }

    /// Handles the Power Voltage Detector (`PVD`) brownout interrupt.
    ///
    /// Disables steppers (`PA1`, `PA6`, `PB1` high) and de-asserts heated bed (`PB9` low).
    pub fn on_pvd_brownout_irq(
        &mut self,
        gpioa: &GpioRegisterBlock,
        gpiob: &GpioRegisterBlock,
    ) {
        self.brownout_detector
            .execute_emergency_shutdown(gpioa, gpiob);
        self.executive.steppers_enabled = false;
        let _ = self.executive.thermal_fans.set_bed_target_temp(0.0);
        self.brownout_count += 1;
    }

    /// Handles incoming `UART5` serial frame from Host Core 1.
    pub fn on_uart5_rx_irq(&mut self, frame: &[u8]) -> Result<(), &'static str> {
        self.executive.process_uart5_frame(frame)
    }
}

impl Default for MainboardIsrDispatcher {
    fn default() -> Self {
        Self::new()
    }
}
