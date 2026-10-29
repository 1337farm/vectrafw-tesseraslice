//! Thermal Runaway Protection Watchdog, Stability State Machine & Safety Self-Test.
//!
//! Provides bare-metal deterministic safety monitors for the Flashforge AD5M:
//! 1. Heating-Rate Watchdog: Verifies that when heater duty cycle exceeds 90%, temperature
//!    rises by at least $\dot{T}_{\text{min}}$ ($^\circ\text{C/s}$) over the evaluation window.
//! 2. Max-Error Hysteresis Latch: Trips if $|T_{\text{target}} - T_{\text{actual}}| > X^\circ\text{C}$
//!    persists continuously for $> T$ seconds while in the stable printing state.
//! 3. Stability State Machine: Tracks Idle -> HeatingUp -> Stabilizing -> Stable transitions.
//! 4. Hardware Pin Parameter Profiles: Hotend (`eboard:PA8` heater, `eboard:PB7` thermistor)
//!    and Heated Bed (`mainboard:PB9` heater).
//! 5. `SafetySelfTest`: Full hardware-in-the-loop diagnostic suite exercising gatekeeper,
//!    Luenberger observer, and thermal runaway watchdog with synthetic fault injections.

use crate::gatekeeper::{DeterministicSafetyGatekeeper, SafetyGateVerdict};
use crate::thermal_observer::LuenbergerThermalObserver;
use vectra_core::math::abs_f32;

/// Physical heater channel hardware mappings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeaterChannel {
    /// Hotend 50W ceramic cartridge: PWM on `eboard:PA8`, thermistor ADC on `eboard:PB7`.
    Hotend,
    /// Heated Bed 24V 200W PCB: PWM on `mainboard:PB9`.
    Bed,
}

/// Thermal Runaway Watchdog Configuration Parameters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThermalRunawayConfig {
    pub channel: HeaterChannel,
    /// Minimum required temperature rise rate ($^\circ\text{C/s}$) during high-duty heating.
    pub min_heating_rate_c_s: f32,
    /// Duration window (seconds) over which heating rate is evaluated.
    pub heating_rate_window_sec: f32,
    /// Duty cycle threshold above which heating rate is watched (typically $0.90 = 90\%$).
    pub duty_threshold: f32,
    /// Maximum allowed temperature deviation ($^\circ\text{C}$) in stable operating regime.
    pub max_error_deg_c: f32,
    /// Continuous duration (seconds) error must persist before latching a fault.
    pub max_error_time_sec: f32,
    /// Temperature window ($^\circ\text{C}$) around setpoint considered within stability band.
    pub stability_band_c: f32,
    /// Time (seconds) temperature must continuously dwell within stability band to reach `Stable`.
    pub stability_duration_sec: f32,
    /// Maximum physical ceiling ($^\circ\text{C}$) above which an instantaneous emergency trip occurs.
    pub temp_ceiling_c: f32,
    /// Setpoints below this temperature ($^\circ\text{C}$) put the channel into `Idle`.
    pub idle_temp_threshold_c: f32,
}

impl ThermalRunawayConfig {
    /// Audited default parameters for the AD5M 50W Hotend (`PA8`/`PB7`).
    pub const fn hotend_default() -> Self {
        Self {
            channel: HeaterChannel::Hotend,
            min_heating_rate_c_s: 0.40, // 50W cartridge heats at ~3-5 °C/s; 0.40 catches loose/decoupled heater
            heating_rate_window_sec: 15.0,
            duty_threshold: 0.90,
            max_error_deg_c: 15.0,
            max_error_time_sec: 10.0,
            stability_band_c: 2.0,
            stability_duration_sec: 5.0,
            temp_ceiling_c: 280.0,
            idle_temp_threshold_c: 40.0,
        }
    }

    /// Audited default parameters for the AD5M 200W Heated Bed (`PB9`).
    pub const fn bed_default() -> Self {
        Self {
            channel: HeaterChannel::Bed,
            min_heating_rate_c_s: 0.10, // Aluminum bed plate has high thermal mass (~0.3-0.5 °C/s)
            heating_rate_window_sec: 35.0,
            duty_threshold: 0.90,
            max_error_deg_c: 10.0,
            max_error_time_sec: 20.0,
            stability_band_c: 2.0,
            stability_duration_sec: 8.0,
            temp_ceiling_c: 120.0,
            idle_temp_threshold_c: 40.0,
        }
    }
}

/// Operational state of the thermal channel state machine.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ThermalWatchdogState {
    /// Heater is off or setpoint is below ambient activation threshold.
    Idle,
    /// Actively heating towards target setpoint; heating-rate watchdog is active.
    HeatingUp,
    /// Temperature is within the stability band of setpoint; waiting for stability duration timer.
    Stabilizing,
    /// Temperature has successfully stabilized at setpoint; max-error hysteresis latch is active.
    Stable,
    /// Latched safety fault; heater power must be forced to 0% immediately.
    Fault(ThermalRunawayFault),
}

/// Specific thermal runaway fault codes and telemetry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ThermalRunawayFault {
    /// High heater duty (>90%) but temperature failed to rise at expected rate.
    HeatingRateTooLow {
        elapsed_sec: f32,
        temp_rise_c: f32,
        required_rise_c: f32,
    },
    /// Temperature diverged from setpoint by more than allowed margin for too long.
    MaxErrorExceeded {
        target_c: f32,
        actual_c: f32,
        elapsed_sec: f32,
    },
    /// Temperature exceeded absolute maximum hardware ceiling.
    OverTemperatureCeiling { actual_c: f32, ceiling_c: f32 },
    /// Thermistor reading disconnected, shorted, or NaN.
    SensorDefect { reason: &'static str },
}

/// Real-time Deterministic Thermal Runaway Watchdog.
#[derive(Clone, Copy, Debug)]
pub struct ThermalRunawayWatchdog {
    pub config: ThermalRunawayConfig,
    pub state: ThermalWatchdogState,
    pub high_duty_timer_sec: f32,
    pub temp_at_window_start: f32,
    pub max_error_timer_sec: f32,
    pub stability_timer_sec: f32,
    pub last_actual_temp_c: f32,
}

impl ThermalRunawayWatchdog {
    /// Creates a new watchdog with the specified channel configuration.
    pub const fn new(config: ThermalRunawayConfig) -> Self {
        Self {
            config,
            state: ThermalWatchdogState::Idle,
            high_duty_timer_sec: 0.0,
            temp_at_window_start: 25.0,
            max_error_timer_sec: 0.0,
            stability_timer_sec: 0.0,
            last_actual_temp_c: 25.0,
        }
    }

    /// Resets the watchdog to initial Idle state, clearing any latched fault.
    pub fn reset(&mut self) {
        self.state = ThermalWatchdogState::Idle;
        self.high_duty_timer_sec = 0.0;
        self.temp_at_window_start = 25.0;
        self.max_error_timer_sec = 0.0;
        self.stability_timer_sec = 0.0;
    }

    /// Returns `true` if a safety trip has occurred and is currently latched.
    pub fn is_faulted(&self) -> bool {
        matches!(self.state, ThermalWatchdogState::Fault(_))
    }

    /// Returns the active latched fault if one exists.
    pub fn fault(&self) -> Option<ThermalRunawayFault> {
        match self.state {
            ThermalWatchdogState::Fault(f) => Some(f),
            _ => None,
        }
    }

    /// Advances the thermal runaway watchdog state machine by `dt_sec` seconds.
    ///
    /// - `target_temp_c`: Commanded heater temperature setpoint ($^\circ\text{C}$).
    /// - `actual_temp_c`: Measured temperature from the physical thermistor ($^\circ\text{C}$).
    /// - `heater_duty`: Active PWM duty cycle output ($0.0 .. 1.0$).
    /// - `dt_sec`: Sample period in seconds.
    pub fn update(
        &mut self,
        target_temp_c: f32,
        actual_temp_c: f32,
        heater_duty: f32,
        dt_sec: f32,
    ) -> Result<ThermalWatchdogState, ThermalRunawayFault> {
        self.last_actual_temp_c = actual_temp_c;

        // If already faulted, remain faulted
        if let ThermalWatchdogState::Fault(f) = self.state {
            return Err(f);
        }

        // 1. Sensor integrity check
        if actual_temp_c.is_nan() || actual_temp_c < -10.0 {
            let fault = ThermalRunawayFault::SensorDefect {
                reason: "Thermistor open-circuit or disconnected",
            };
            self.state = ThermalWatchdogState::Fault(fault);
            return Err(fault);
        }

        // 2. Hardware ceiling check
        if actual_temp_c > self.config.temp_ceiling_c {
            let fault = ThermalRunawayFault::OverTemperatureCeiling {
                actual_c: actual_temp_c,
                ceiling_c: self.config.temp_ceiling_c,
            };
            self.state = ThermalWatchdogState::Fault(fault);
            return Err(fault);
        }

        // 3. Idle / Off check
        if target_temp_c < self.config.idle_temp_threshold_c {
            self.state = ThermalWatchdogState::Idle;
            self.high_duty_timer_sec = 0.0;
            self.temp_at_window_start = actual_temp_c;
            self.max_error_timer_sec = 0.0;
            self.stability_timer_sec = 0.0;
            return Ok(self.state);
        }

        // 4. State transitions and watchdog checks
        let temp_err = abs_f32(actual_temp_c - target_temp_c);

        match self.state {
            ThermalWatchdogState::Idle => {
                // Transition to HeatingUp on setpoint activation
                self.state = ThermalWatchdogState::HeatingUp;
                self.high_duty_timer_sec = 0.0;
                self.temp_at_window_start = actual_temp_c;
                self.max_error_timer_sec = 0.0;
                self.stability_timer_sec = 0.0;
            }

            ThermalWatchdogState::HeatingUp => {
                // Check if within stability band
                if temp_err <= self.config.stability_band_c {
                    self.state = ThermalWatchdogState::Stabilizing;
                    self.stability_timer_sec = 0.0;
                    self.high_duty_timer_sec = 0.0;
                } else {
                    // Monitor heating rate when heater duty is high
                    if heater_duty >= self.config.duty_threshold {
                        self.high_duty_timer_sec += dt_sec;

                        if self.high_duty_timer_sec >= self.config.heating_rate_window_sec {
                            let rise = actual_temp_c - self.temp_at_window_start;
                            let required_rise = self.config.min_heating_rate_c_s
                                * self.config.heating_rate_window_sec;

                            if rise < required_rise {
                                let fault = ThermalRunawayFault::HeatingRateTooLow {
                                    elapsed_sec: self.high_duty_timer_sec,
                                    temp_rise_c: rise,
                                    required_rise_c: required_rise,
                                };
                                self.state = ThermalWatchdogState::Fault(fault);
                                return Err(fault);
                            } else {
                                // Rate satisfied: start next observation window
                                self.temp_at_window_start = actual_temp_c;
                                self.high_duty_timer_sec = 0.0;
                            }
                        }
                    } else {
                        // Reset heating-rate baseline when heater duty drops below threshold
                        self.temp_at_window_start = actual_temp_c;
                        self.high_duty_timer_sec = 0.0;
                    }
                }
            }

            ThermalWatchdogState::Stabilizing => {
                if temp_err <= self.config.stability_band_c {
                    self.stability_timer_sec += dt_sec;
                    if self.stability_timer_sec >= self.config.stability_duration_sec {
                        self.state = ThermalWatchdogState::Stable;
                        self.max_error_timer_sec = 0.0;
                    }
                } else {
                    // Fell out of stability band before time elapsed: return to HeatingUp
                    self.state = ThermalWatchdogState::HeatingUp;
                    self.stability_timer_sec = 0.0;
                    self.temp_at_window_start = actual_temp_c;
                    self.high_duty_timer_sec = 0.0;
                }
            }

            ThermalWatchdogState::Stable => {
                // Monitor for continuous excessive error in stable printing state
                if temp_err > self.config.max_error_deg_c {
                    self.max_error_timer_sec += dt_sec;

                    if self.max_error_timer_sec >= self.config.max_error_time_sec {
                        let fault = ThermalRunawayFault::MaxErrorExceeded {
                            target_c: target_temp_c,
                            actual_c: actual_temp_c,
                            elapsed_sec: self.max_error_timer_sec,
                        };
                        self.state = ThermalWatchdogState::Fault(fault);
                        return Err(fault);
                    }
                } else {
                    // Error is within tolerance: reset divergence timer
                    self.max_error_timer_sec = 0.0;
                }
            }

            ThermalWatchdogState::Fault(f) => return Err(f),
        }

        Ok(self.state)
    }
}

/// Result of an individual self-test check.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelfTestItem {
    pub name: &'static str,
    pub passed: bool,
    pub fault_code: u32,
    pub detail: &'static str,
}

/// Total count of safety self-test diagnostic routines.
pub const TOTAL_SELF_TEST_ITEMS: usize = 5;

/// Comprehensive Safety Kernel Self-Test Report.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelfTestReport {
    pub overall_passed: bool,
    pub passed_count: usize,
    pub total_count: usize,
    pub items: [SelfTestItem; TOTAL_SELF_TEST_ITEMS],
}

/// Comprehensive Hardware Safety Kernel Self-Test Suite.
///
/// Exercises the Deterministic Safety Gatekeeper, Luenberger Thermal Observer,
/// and Thermal Runaway Watchdog against nominal and injected fault vectors.
pub struct SafetySelfTest;

impl SafetySelfTest {
    /// Executes the full diagnostic test suite and returns a structured report.
    pub fn run() -> SelfTestReport {
        let mut items = [SelfTestItem {
            name: "",
            passed: false,
            fault_code: 0,
            detail: "",
        }; TOTAL_SELF_TEST_ITEMS];

        let mut passed_count = 0usize;

        // -------------------------------------------------------------
        // Test 1: Gatekeeper Kinematic Boundaries & Out-Of-Bounds Fault
        // -------------------------------------------------------------
        let mut gatekeeper = DeterministicSafetyGatekeeper::new_ad5m_default();
        let approved = gatekeeper.verify_and_rasterize_segment(
            [10.0, 10.0, 0.2],
            [100.0, 100.0, 0.2],
            8.0,
            210.0,
            60.0,
        );
        let out_of_bounds = gatekeeper.verify_and_rasterize_segment(
            [10.0, 10.0, 0.2],
            [235.0, 100.0, 0.2], // 235 mm exceeds 220 mm bed limit
            8.0,
            210.0,
            60.0,
        );

        let t1_passed = approved == SafetyGateVerdict::Approved
            && matches!(
                out_of_bounds,
                SafetyGateVerdict::Rejected {
                    fault_code: 0x101,
                    ..
                }
            );

        items[0] = SelfTestItem {
            name: "Gatekeeper: Kinematic Bed Limits (Fault 0x101)",
            passed: t1_passed,
            fault_code: 0x101,
            detail: if t1_passed {
                "Nominal motion approved; out-of-bounds trajectory correctly intercepted"
            } else {
                "Kinematic envelope boundary trip failed"
            },
        };
        if t1_passed {
            passed_count += 1;
        }

        // -------------------------------------------------------------
        // Test 2: Gatekeeper 3D Nozzle Clearance Cone Collision Fault
        // -------------------------------------------------------------
        let mut gatekeeper2 = DeterministicSafetyGatekeeper::new_ad5m_default();
        // Deposit high pillar at (110, 110) up to Z = 6.0 mm
        let _ = gatekeeper2.verify_and_rasterize_segment(
            [110.0, 110.0, 6.0],
            [112.0, 110.0, 6.0],
            8.0,
            220.0,
            60.0,
        );
        // Attempt a non-planar dive down to Z = 2.0 mm adjacent to pillar
        let dive_verdict = gatekeeper2.verify_and_rasterize_segment(
            [109.0, 110.0, 2.0],
            [111.0, 110.0, 2.0],
            4.0,
            220.0,
            60.0,
        );

        let t2_passed = matches!(
            dive_verdict,
            SafetyGateVerdict::Rejected {
                fault_code: 0x301,
                ..
            }
        );

        items[1] = SelfTestItem {
            name: "Gatekeeper: 3D Clearance Cone Collision (Fault 0x301)",
            passed: t2_passed,
            fault_code: 0x301,
            detail: if t2_passed {
                "3D conical shroud envelope correctly rejected toolpath collision"
            } else {
                "Nozzle clearance cone collision not detected"
            },
        };
        if t2_passed {
            passed_count += 1;
        }

        // -------------------------------------------------------------
        // Test 3: Luenberger Thermal State Observer Decoupling Fault Injection
        // -------------------------------------------------------------
        let mut observer = LuenbergerThermalObserver::ad5m_50w_ceramic_default();
        observer.estimated_temp_c = 150.0;
        let mut nominal_ok = true;
        // 1. Step observer under nominal matching temperature
        for _ in 0..10 {
            if observer
                .step_observer_with_fan(0.40, 0, 150.0, 0.10)
                .is_err()
            {
                nominal_ok = false;
                break;
            }
        }
        // 2. Inject thermistor decoupling fault (sensor drops to 25.0 C while heater is active)
        let mut decoupling_tripped = false;
        for _ in 0..20 {
            if let Err(fault) = observer.step_observer_with_fan(0.40, 0, 25.0, 0.10) {
                if fault.fault_code == 0x203 {
                    decoupling_tripped = true;
                    break;
                }
            }
        }
        let t3_passed = nominal_ok && decoupling_tripped;

        items[2] = SelfTestItem {
            name: "Thermal Observer: Decoupling Runaway Detection (Fault 0x203)",
            passed: t3_passed,
            fault_code: 0x203,
            detail: if t3_passed {
                "Luenberger observer correctly latched emergency trip on sensor decoupling (>12C for >1.5s)"
            } else {
                "Luenberger observer failed to detect sensor decoupling fault"
            },
        };
        if t3_passed {
            passed_count += 1;
        }

        // -------------------------------------------------------------
        // Test 4: Thermal Runaway Heating-Rate Watchdog Fault Injection
        // -------------------------------------------------------------
        let mut watchdog_heat = ThermalRunawayWatchdog::new(ThermalRunawayConfig::hotend_default());
        let mut trip_occurred = false;

        // Command 220C at 100% duty, but inject zero temperature rise (heater disconnected)
        for _ in 0..160 {
            let res = watchdog_heat.update(220.0, 25.0, 1.0, 0.10);
            if let Err(ThermalRunawayFault::HeatingRateTooLow { .. }) = res {
                trip_occurred = true;
                break;
            }
        }

        let t4_passed = trip_occurred && watchdog_heat.is_faulted();

        items[3] = SelfTestItem {
            name: "Thermal Watchdog: Heating-Rate Trip (Heater Open-Circuit)",
            passed: t4_passed,
            fault_code: 0x201,
            detail: if t4_passed {
                "Heating-rate watchdog latched trip after high-duty timeout without rise"
            } else {
                "Watchdog failed to detect open-circuit heater failure"
            },
        };
        if t4_passed {
            passed_count += 1;
        }

        // -------------------------------------------------------------
        // Test 5: Thermal Runaway Max-Error Hysteresis Latch Fault Injection
        // -------------------------------------------------------------
        let mut watchdog_err = ThermalRunawayWatchdog::new(ThermalRunawayConfig::hotend_default());
        // Bring to stable state
        let _ = watchdog_err.update(200.0, 25.0, 0.5, 0.10);
        let _ = watchdog_err.update(200.0, 200.0, 0.4, 0.10);
        // Step 6 seconds within stability band to reach Stable
        for _ in 0..60 {
            let _ = watchdog_err.update(200.0, 200.0, 0.4, 0.10);
        }
        let in_stable = watchdog_err.state == ThermalWatchdogState::Stable;

        // Inject sudden severe temperature drop to 160C (>15C error) for 11 seconds
        let mut err_tripped = false;
        if in_stable {
            for _ in 0..110 {
                let res = watchdog_err.update(200.0, 160.0, 1.0, 0.10);
                if let Err(ThermalRunawayFault::MaxErrorExceeded { .. }) = res {
                    err_tripped = true;
                    break;
                }
            }
        }

        let t5_passed = in_stable && err_tripped && watchdog_err.is_faulted();

        items[4] = SelfTestItem {
            name: "Thermal Watchdog: Max-Error Hysteresis Latch (Fault 0x202)",
            passed: t5_passed,
            fault_code: 0x202,
            detail: if t5_passed {
                "Max-error hysteresis latch successfully captured sustained thermal drop"
            } else {
                "Max-error hysteresis latch failed to trigger"
            },
        };
        if t5_passed {
            passed_count += 1;
        }

        let overall_passed = passed_count == TOTAL_SELF_TEST_ITEMS;

        SelfTestReport {
            overall_passed,
            passed_count,
            total_count: TOTAL_SELF_TEST_ITEMS,
            items,
        }
    }
}
