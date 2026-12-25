//! Toolhead Hardware Watchdog & Emergency Heater Safety System.
//!
//! Provides `ToolheadWatchdog` which configures a $20\text{ ms}$ hardware watchdog
//! (`IWDG`) and implements the emergency heater kill routine (`cut_hotend_power_gate_pb7_and_pa8`)
//! ensuring zero thermal runaway if the toolhead MCU or `UART1` link hangs.

use crate::registers::{ToolGpioRegisterBlock, ToolIwdgRegisterBlock};
use vectra_core::hardware_map::toolhead_eboard::*;

/// $20\text{ ms}$ Toolhead Hardware Watchdog & Zero-Runaway Fail-Safe Controller.
pub struct ToolheadWatchdog {
    pub initialized: bool,
    pub kick_count: u64,
    pub hotend_killed: bool,
    pub ticks_since_last_uart1_rx: u32,
    pub max_link_silence_ticks: u32,
    pub kill_count: u32,
}

impl ToolheadWatchdog {
    pub const KEY_UNLOCK: u32 = 0x5555;
    pub const KEY_RELOAD: u32 = 0xAAAA;
    pub const KEY_ENABLE: u32 = 0xCCCC;

    /// Prescaler divider `/64` (code `0x04` in `IWDG_PREDV`).
    pub const PRESCALER_DIV64: u32 = 0x04;
    /// Reload value 12 (~20 ms with 40 kHz LSI).
    pub const RELOAD_20MS: u32 = 12;

    /// Maximum permissible silence on `UART1` before hardware heater cutoff:
    /// 200 ticks at $10\text{ kHz} = 20.0\text{ ms}$.
    pub const DEFAULT_LINK_TIMEOUT_TICKS: u32 = 200;

    /// Upper-16-bit PBSC reset mask for Hotend PWM (`PA8`): bit `8 + 16 = 24`.
    pub const GPIOA_HOTEND_PWM_CLEAR_MASK: u32 = 1 << (HOTEND_PWM_PIN_PA8 as u32 + 16);
    /// Upper-16-bit PBSC reset mask for Hotend Power Gate (`PB7`): bit `7 + 16 = 23`.
    pub const GPIOB_HOTEND_GATE_CLEAR_MASK: u32 = 1 << (HOTEND_POWER_GATE_PIN_PB7 as u32 + 16);

    pub const fn new() -> Self {
        Self {
            initialized: false,
            kick_count: 0,
            hotend_killed: false,
            ticks_since_last_uart1_rx: 0,
            max_link_silence_ticks: Self::DEFAULT_LINK_TIMEOUT_TICKS,
            kill_count: 0,
        }
    }

    /// Initializes and starts the $20\text{ ms}$ hardware Independent Watchdog.
    pub fn init(&mut self, iwdg: &ToolIwdgRegisterBlock) {
        iwdg.key.write(Self::KEY_UNLOCK);
        iwdg.predv.write(Self::PRESCALER_DIV64);
        iwdg.relv.write(Self::RELOAD_20MS);
        iwdg.key.write(Self::KEY_RELOAD);
        iwdg.key.write(Self::KEY_ENABLE);
        self.initialized = true;
    }

    /// Feeds / kicks the hardware watchdog register.
    #[inline(always)]
    pub fn kick(&mut self, iwdg: &ToolIwdgRegisterBlock) {
        iwdg.key.write(Self::KEY_RELOAD);
        self.kick_count += 1;
    }

    /// Records reception of a valid packet from Host Core 1 over `UART1`, resetting link silence timer.
    #[inline(always)]
    pub fn on_uart1_rx(&mut self) {
        self.ticks_since_last_uart1_rx = 0;
    }

    /// Evaluates the 10 kHz link watchdog tick. If communication from Host Core 1 has stalled
    /// for $> 20\text{ ms}$, immediately executes emergency heater kill.
    pub fn tick_10khz_link_watchdog(
        &mut self,
        gpioa: &ToolGpioRegisterBlock,
        gpiob: &ToolGpioRegisterBlock,
    ) -> bool {
        self.ticks_since_last_uart1_rx = self.ticks_since_last_uart1_rx.saturating_add(1);
        if self.ticks_since_last_uart1_rx >= self.max_link_silence_ticks {
            self.cut_hotend_power_gate_pb7_and_pa8(gpioa, gpiob);
            return true;
        }
        false
    }

    /// Emergency heater kill: Instantly pulls the Hotend PWM (`PA8`) and Power Gate (`PB7`)
    /// LOW via atomic `PBSC` register writes, guaranteeing zero thermal runaway.
    #[inline(always)]
    pub fn cut_hotend_power_gate_pb7_and_pa8(
        &mut self,
        gpioa: &ToolGpioRegisterBlock,
        gpiob: &ToolGpioRegisterBlock,
    ) {
        // Atomic pull-down of PA8 (PWM) and PB7 (Gate)
        gpioa.pbsc.write(Self::GPIOA_HOTEND_PWM_CLEAR_MASK);
        gpiob.pbsc.write(Self::GPIOB_HOTEND_GATE_CLEAR_MASK);

        self.hotend_killed = true;
        self.kill_count += 1;
    }
}

impl Default for ToolheadWatchdog {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::ToolheadWatchdog;
    use crate::registers::ToolGpioRegisterBlock;

    #[test]
    fn contract_toolhead_link_watchdog_kills_at_200_and_saturates() {
        let mut wd = ToolheadWatchdog::new();
        let gpioa = ToolGpioRegisterBlock::default();
        let gpiob = ToolGpioRegisterBlock::default();
        for _ in 0..199 {
            assert!(!wd.tick_10khz_link_watchdog(&gpioa, &gpiob));
        }
        assert!(!wd.hotend_killed);
        assert!(wd.tick_10khz_link_watchdog(&gpioa, &gpiob));
        assert!(wd.hotend_killed);
        assert_eq!(gpioa.pbsc.read(), ToolheadWatchdog::GPIOA_HOTEND_PWM_CLEAR_MASK);
        assert_eq!(gpiob.pbsc.read(), ToolheadWatchdog::GPIOB_HOTEND_GATE_CLEAR_MASK);

        // Saturating arithmetic: u32::MAX must never wrap back to 0.
        wd.ticks_since_last_uart1_rx = u32::MAX;
        assert!(wd.tick_10khz_link_watchdog(&gpioa, &gpiob));
        assert_eq!(wd.ticks_since_last_uart1_rx, u32::MAX);
    }
}
