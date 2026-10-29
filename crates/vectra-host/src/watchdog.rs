//! Allwinner T113-S3 Dual-Core AMP Hardware Watchdog Monitor (`watchdog.rs`).
//!
//! Provides `T113HardwareWatchdog` which configures the physical hardware watchdog
//! (`0x0205_00B0`) for a 500 ms timeout with restart key `0x0A57` and monitors
//! heartbeats from both Core 0 (Host UI / Slicer) and Core 1 (Real-Time Motion Executive).
//!
//! If either core stalls or misses its deadline, watchdog kicking is immediately suspended,
//! triggering a fail-safe system reset to eliminate thermal or kinematic runaway risks.

use crate::registers::T113WatchdogBlock;

/// Errors indicating watchdog fault or core heartbeat starvation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchdogFault {
    NotArmed,
    Core0Hung {
        elapsed_ms: u32,
    },
    Core1Hung {
        elapsed_ms: u32,
    },
    BothCoresHung {
        elapsed_c0_ms: u32,
        elapsed_c1_ms: u32,
    },
}

/// Dual-Core AMP Watchdog Supervisor for the Allwinner T113-S3.
pub struct T113HardwareWatchdog {
    pub armed: bool,
    pub core0_last_heartbeat_ms: u64,
    pub core1_last_heartbeat_ms: u64,
    pub max_heartbeat_gap_ms: u32,
    pub kick_count: u64,
    pub fault_count: u32,
}

impl T113HardwareWatchdog {
    /// Watchdog control restart key: `0x0A57`.
    pub const KEY_RESTART: u32 = T113WatchdogBlock::CTRL_RESTART; // (0x0A57 << 1) | 0x01
    /// 500 ms hardware interval (`0x00 << 4`) and enable bit (`1 << 0`).
    pub const MODE_500MS_ENABLE: u32 =
        T113WatchdogBlock::MODE_TIMEOUT_500MS | T113WatchdogBlock::MODE_ENABLE;
    /// Watchdog interrupt enable bit (`1 << 0`).
    pub const IRQ_ENABLE: u32 = T113WatchdogBlock::IRQ_ENABLE;

    /// Default allowable silence before withholding watchdog kick ($450\text{ ms}$ for a $500\text{ ms}$ watchdog).
    pub const DEFAULT_MAX_GAP_MS: u32 = 450;

    pub const fn new() -> Self {
        Self {
            armed: false,
            core0_last_heartbeat_ms: 0,
            core1_last_heartbeat_ms: 0,
            max_heartbeat_gap_ms: Self::DEFAULT_MAX_GAP_MS,
            kick_count: 0,
            fault_count: 0,
        }
    }

    /// Initializes and arms the hardware watchdog on the T113-S3.
    pub fn init(&mut self, wdog: &T113WatchdogBlock, current_time_ms: u64) {
        // 1. Enable watchdog interrupt
        wdog.irq_en.write(Self::IRQ_ENABLE);
        // 2. Program 500 ms timeout and enable watchdog counter
        wdog.mode.write(Self::MODE_500MS_ENABLE);
        // 3. Initial restart with key 0x0A57
        wdog.ctrl.write(Self::KEY_RESTART);

        self.core0_last_heartbeat_ms = current_time_ms;
        self.core1_last_heartbeat_ms = current_time_ms;
        self.armed = true;
        self.kick_count = 1;
    }

    /// Records a heartbeat from Core 0 (Host UI / REST Server / Slicer).
    #[inline(always)]
    pub fn heartbeat_core0(&mut self, now_ms: u64) {
        self.core0_last_heartbeat_ms = now_ms;
    }

    /// Records a heartbeat from Core 1 (Real-Time 4 kHz Kinodynamic Motion Executive).
    #[inline(always)]
    pub fn heartbeat_core1(&mut self, now_ms: u64) {
        self.core1_last_heartbeat_ms = now_ms;
    }

    /// Checks the health of both cores. If both have heartbeated within `max_heartbeat_gap_ms`,
    /// feeds the hardware watchdog with key `0x0A57`.
    ///
    /// If either core has timed out, refuses to kick the watchdog and returns a fault.
    pub fn check_and_kick(
        &mut self,
        wdog: &T113WatchdogBlock,
        now_ms: u64,
    ) -> Result<u64, WatchdogFault> {
        if !self.armed {
            return Err(WatchdogFault::NotArmed);
        }

        let elapsed_c0 = now_ms.saturating_sub(self.core0_last_heartbeat_ms) as u32;
        let elapsed_c1 = now_ms.saturating_sub(self.core1_last_heartbeat_ms) as u32;

        let c0_hung = elapsed_c0 > self.max_heartbeat_gap_ms;
        let c1_hung = elapsed_c1 > self.max_heartbeat_gap_ms;

        if c0_hung && c1_hung {
            self.fault_count += 1;
            return Err(WatchdogFault::BothCoresHung {
                elapsed_c0_ms: elapsed_c0,
                elapsed_c1_ms: elapsed_c1,
            });
        }
        if c0_hung {
            self.fault_count += 1;
            return Err(WatchdogFault::Core0Hung {
                elapsed_ms: elapsed_c0,
            });
        }
        if c1_hung {
            self.fault_count += 1;
            return Err(WatchdogFault::Core1Hung {
                elapsed_ms: elapsed_c1,
            });
        }

        // Both cores alive and healthy: refresh hardware watchdog
        wdog.ctrl.write(Self::KEY_RESTART);
        self.kick_count += 1;
        Ok(self.kick_count)
    }
}

impl Default for T113HardwareWatchdog {
    fn default() -> Self {
        Self::new()
    }
}
