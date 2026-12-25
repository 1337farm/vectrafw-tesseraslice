//! Independent Watchdog (`IWDG`) & Power Voltage Detector (`PVD`) Brownout Protection
//! for the Nations Tech `N32G455VEL7` Mainboard MCU.
//!
//! Provides:
//! - `IwdgSafetyManager`: $20\text{ ms}$ hardware watchdog preventing runaway firmware lockups.
//! - `PvdBrownoutDetector`: $2.9\text{V}$ rail brownout detector that instantly de-energizes the
//!   $250\text{ W}$ Heated Bed (`PB9`) and pulls stepper disable lines (`PA1`, `PA6`, `PB1`) HIGH
//!   in the event of a $24\text{V} / 3.3\text{V}$ power supply collapse.

use crate::registers::{GpioRegisterBlock, IwdgRegisterBlock, PwrRegisterBlock};
use vectra_core::hardware_map::n32g455_mainboard::*;

/// Independent Watchdog Safety Manager configured for a deterministic $20\text{ ms}$ timeout.
pub struct IwdgSafetyManager {
    pub initialized: bool,
    pub kick_count: u64,
}

impl IwdgSafetyManager {
    /// Enables counter reloading (`0x5555` written to `IWDG_KEY`).
    pub const KEY_UNLOCK: u32 = 0x5555;
    /// Reloads the watchdog counter with the reload value (`0xAAAA` written to `IWDG_KEY`).
    pub const KEY_RELOAD: u32 = 0xAAAA;
    /// Starts the independent watchdog counter (`0xCCCC` written to `IWDG_KEY`).
    pub const KEY_ENABLE: u32 = 0xCCCC;

    /// Prescaler divider `/64` (code `0x04` in `IWDG_PREDV`).
    /// With $40\text{ kHz}$ LSI, clock frequency is $40,000 / 64 = 625\text{ Hz}$ ($1.6\text{ ms}$ per tick).
    pub const PRESCALER_DIV64: u32 = 0x04;
    /// Reload value 12 ($12 \times 1.6\text{ ms} = 19.2\text{ ms} \approx 20\text{ ms}$).
    pub const RELOAD_20MS: u32 = 12;

    pub const fn new() -> Self {
        Self {
            initialized: false,
            kick_count: 0,
        }
    }

    /// Configures and starts the $20\text{ ms}$ hardware Independent Watchdog.
    pub fn init(&mut self, iwdg: &IwdgRegisterBlock) {
        // 1. Unlock write access to prescaler and reload registers
        iwdg.key.write(Self::KEY_UNLOCK);
        // 2. Set prescaler to /64
        iwdg.predv.write(Self::PRESCALER_DIV64);
        // 3. Set reload register for ~20 ms timeout
        iwdg.relv.write(Self::RELOAD_20MS);
        // 4. Reload counter
        iwdg.key.write(Self::KEY_RELOAD);
        // 5. Enable watchdog
        iwdg.key.write(Self::KEY_ENABLE);

        self.initialized = true;
    }

    /// Kicks / feeds the independent watchdog counter to prevent reset.
    #[inline(always)]
    pub fn kick(&mut self, iwdg: &IwdgRegisterBlock) {
        iwdg.key.write(Self::KEY_RELOAD);
        self.kick_count += 1;
    }
}

impl Default for IwdgSafetyManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Power Voltage Detector (`PVD`) Brownout Protection Controller.
pub struct PvdBrownoutDetector {
    pub initialized: bool,
    pub brownout_triggered: bool,
    pub emergency_shutdown_count: u32,
}

impl PvdBrownoutDetector {
    /// PVD Enable bit in `PWR_CTRL` (Bit 4).
    pub const PWR_CTRL_PVDE: u32 = 1 << 4;
    /// PVD Level Selection in `PWR_CTRL` (Bits 7:5): `0b111` corresponds to $2.9\text{V}$ threshold.
    pub const PWR_CTRL_PLS_2_9V: u32 = 0x07 << 5;
    /// PVD Output bit in `PWR_CTRLSTS` (Bit 2): 1 indicates $V_{\text{DD}}$ is below threshold.
    pub const PWR_CTRLSTS_PVDO: u32 = 1 << 2;

    /// Upper-16-bit reset mask + lower-16-bit set mask for disabling X and Y steppers on `GPIOA->PBSC`:
    /// PA1 (X-Enable, active low -> set high to disable) | PA6 (Y-Enable, active low -> set high to disable).
    pub const GPIOA_DISABLE_STEPPERS_MASK: u32 =
        (1 << (X_EN_PIN_ACTIVE_LOW as u32)) | (1 << (Y_EN_PIN_ACTIVE_LOW as u32));

    /// PB1 (Z-Enable, active low -> set high to disable) | PB9 (Bed Heater -> reset low to cut power).
    pub const GPIOB_DISABLE_Z_CUT_BED_MASK: u32 =
        (1 << (Z_EN_PIN_ACTIVE_LOW as u32)) | (1 << (BED_HEATER_PWM_PIN_PB9 as u32 + 16));

    pub const fn new() -> Self {
        Self {
            initialized: false,
            brownout_triggered: false,
            emergency_shutdown_count: 0,
        }
    }

    /// Configures the Power Voltage Detector for a $2.9\text{V}$ threshold and enables it.
    pub fn init(&mut self, pwr: &mut PwrRegisterBlock) {
        pwr.ctrl
            .modify(|v| (v & !0xE0) | Self::PWR_CTRL_PVDE | Self::PWR_CTRL_PLS_2_9V);
        self.initialized = true;
    }

    /// Queries whether the power rail is currently below the $2.9\text{V}$ threshold.
    #[inline(always)]
    pub fn is_brownout_detected(&self, pwr: &PwrRegisterBlock) -> bool {
        (pwr.ctrlsts.read() & Self::PWR_CTRLSTS_PVDO) != 0
    }

    /// Immediately cuts the Heated Bed (`PB9` driven low) and disables all steppers
    /// (`PA1`, `PA6`, `PB1` pulled high) via atomic `PBSC` register writes.
    #[inline(always)]
    pub fn execute_emergency_shutdown(
        &mut self,
        gpioa: &GpioRegisterBlock,
        gpiob: &GpioRegisterBlock,
    ) {
        // Atomic write to GPIOA: Disables X (PA1 high) and Y (PA6 high)
        gpioa.pbsc.write(Self::GPIOA_DISABLE_STEPPERS_MASK);
        // Atomic write to GPIOB: Disables Z (PB1 high) and instantly cuts Bed Heater (PB9 low)
        gpiob.pbsc.write(Self::GPIOB_DISABLE_Z_CUT_BED_MASK);

        self.brownout_triggered = true;
        self.emergency_shutdown_count += 1;
    }
}

impl Default for PvdBrownoutDetector {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{IwdgSafetyManager, PvdBrownoutDetector};
    use crate::registers::{GpioRegisterBlock, IwdgRegisterBlock, PwrRegisterBlock};

    #[test]
    fn contract_iwdg_init_sequence_under_20ms() {
        let mut mgr = IwdgSafetyManager::new();
        let iwdg = IwdgRegisterBlock::default();
        mgr.init(&iwdg);
        assert!(mgr.initialized);
        assert_eq!(iwdg.predv.read(), IwdgSafetyManager::PRESCALER_DIV64);
        assert_eq!(iwdg.relv.read(), IwdgSafetyManager::RELOAD_20MS);
        assert_eq!(iwdg.key.read(), IwdgSafetyManager::KEY_ENABLE);
        // 12 ticks * 1600 us = 19,200 us < 20,000 us
        assert!(IwdgSafetyManager::RELOAD_20MS * 1600 < 20_000);
    }

    #[test]
    fn contract_pvd_emergency_shutdown_writes_atomic_pbsc() {
        let mut pvd = PvdBrownoutDetector::new();
        let mut pwr = PwrRegisterBlock::default();
        pvd.init(&mut pwr);
        assert!(pvd.initialized);
        let gpioa = GpioRegisterBlock::default();
        let gpiob = GpioRegisterBlock::default();
        pvd.execute_emergency_shutdown(&gpioa, &gpiob);
        assert_eq!(gpioa.pbsc.read(), PvdBrownoutDetector::GPIOA_DISABLE_STEPPERS_MASK);
        assert_eq!(gpiob.pbsc.read(), PvdBrownoutDetector::GPIOB_DISABLE_Z_CUT_BED_MASK);
    }
}
