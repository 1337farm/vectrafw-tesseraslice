//! Toolhead Purge, Viscoelastic Melt Pressure & Anti-Ooze Cold-Snap Controller.
//!
//! Controls the Toolhead E-Board MCU peripheral actuators:
//! - Extruder Stepper: Step `PB3`, Dir `PB8`, Enable `!PB9`, TMC2209 Single-Wire UART `PB6`
//! - 50W Ceramic Hotend: PWM `PA8`, Hardware Safety Gate `PB7` ($280.0^\circ\text{C}$ Maximum)
//! - High-Flow Part Blower: Centrifugal Fan PWM `PB5`
//!
//! Subsystems:
//! 1. **Viscoelastic Melt-Chamber Pressure State Estimator**:
//!    Tracks compressed polymer volume $\Delta V_{\text{melt}}$ ($\text{mm}^3$) in the melt zone
//!    using a first-order relaxation ODE: $\frac{d V_{\text{melt}}}{dt} = Q_{\text{in}}(\dot{e}) - \frac{V_{\text{melt}}}{\tau_{\text{visc}}(T_{\text{nozzle}})}$.
//! 2. **Asymmetric S-Curve Retraction & De-Retraction Shaper (`plan_retraction_profile`)**:
//!    High-jerk fast suck-back ($v_{\text{retract}} = 45.0\text{ mm/s}$, $a = 5000\text{ mm/s}^2$)
//!    to break the nozzle meniscus cleanly, paired with a damped two-stage de-retraction prime
//!    ($v_{\text{prime}} = 22.0\text{ mm/s}$) that prevents air bubble ingestion.
//! 3. **Automated Nozzle Purge, Dwell Anti-Drool & Cold-Snap Shear Sequence (`execute_purge_and_snap_cycle`)**:
//!    Extrudes a measured purge volume ($15.0\text{ mm}^3$), triggers an instant decompression retract
//!    ($-1.5\text{ mm}$), blasts `PB5` part cooling fan at 100% duty (`255`) for $400\text{ ms}$ to freeze
//!    the purge neck, and signals readiness for carriage wipe shear.

/// Step pin for the extruder stepper on Toolhead E-Board (`PB3`).
pub const TOOLHEAD_STEP_PIN_PB3: u8 = 3;
/// Direction pin for the extruder stepper on Toolhead E-Board (`PB8`).
pub const TOOLHEAD_DIR_PIN_PB8: u8 = 8;
/// Active-low enable pin for the extruder driver on Toolhead E-Board (`!PB9`).
pub const TOOLHEAD_EN_PIN_PB9_ACTIVE_LOW: u8 = 9;
/// Dedicated single-wire TMC2209 UART pin on Toolhead E-Board (`PB6`).
pub const TOOLHEAD_UART_PIN_PB6: u8 = 6;
/// Ceramic heater PWM pin (`PA8`).
pub const TOOLHEAD_HOTEND_PWM_PA8: u8 = 8;
/// Hardware safety power gate pin (`PB7`).
pub const TOOLHEAD_HOTEND_GATE_PB7: u8 = 7;
/// High-flow part cooling centrifugal blower PWM pin (`PB5`).
pub const TOOLHEAD_PART_FAN_PB5: u8 = 5;

/// Standard 1.75 mm filament diameter in millimeters.
pub const FILAMENT_DIAMETER_MM: f32 = 1.75;
/// Standard 1.75 mm filament cross-sectional area in $\text{mm}^2$ ($\frac{\pi}{4} \times 1.75^2$).
pub const FILAMENT_AREA_MM2: f32 = 2.4052818;

/// Certified maximum continuous hotend temperature in Celsius ($280.0^\circ\text{C}$).
pub const HOTEND_MAX_SAFE_TEMP_C: f32 = 280.0;

/// Fast suck-back retraction speed ($45.0\text{ mm/s}$).
pub const RETRACT_FAST_SPEED_MMS: f32 = 45.0;
/// High-jerk retraction acceleration ($5000.0\text{ mm/s}^2$).
pub const RETRACT_ACCEL_MMS2: f32 = 5000.0;

/// Stage-1 de-retraction prime speed ($22.0\text{ mm/s}$).
pub const PRIME_STAGE1_SPEED_MMS: f32 = 22.0;
/// Stage-2 damped anti-bubble creeping prime speed ($8.0\text{ mm/s}$).
pub const PRIME_STAGE2_SPEED_MMS: f32 = 8.0;

/// Default purge volume in cubic millimeters ($15.0\text{ mm}^3$).
pub const DEFAULT_PURGE_VOLUME_MM3: f32 = 15.0;
/// Instant decompression retraction displacement in millimeters ($-1.5\text{ mm}$).
pub const DECOMPRESSION_RETRACT_MM: f32 = 1.5;
/// Cold-snap part fan duty cycle (100% = 255).
pub const COLD_SNAP_FAN_DUTY: u8 = 255;
/// Duration of cold-snap part fan freezing blast in milliseconds ($400\text{ ms}$).
pub const COLD_SNAP_FREEZE_MS: u16 = 400;

/// Viscoelastic Melt-Chamber Pressure & Compression Estimator.
///
/// Models polymer melt elasticity and shear relaxation inside the heated nozzle cavity:
/// $\frac{d V_{\text{melt}}}{dt} = Q_{\text{in}}(\dot{e}) - \frac{V_{\text{melt}}}{\tau_{\text{visc}}(T_{\text{nozzle}})}$.
#[derive(Clone, Copy, Debug)]
pub struct MeltChamberStateEstimator {
    /// Elastic compressed filament volume inside melt chamber in $\text{mm}^3$.
    pub compressed_volume_mm3: f32,
    /// Current nozzle temperature in Celsius.
    pub nozzle_temp_c: f32,
    /// Effective viscoelastic relaxation time constant $\tau_{\text{visc}}$ in seconds.
    pub tau_visc_sec: f32,
}

impl MeltChamberStateEstimator {
    /// Creates a new uncompressed melt chamber estimator.
    pub const fn new() -> Self {
        Self {
            compressed_volume_mm3: 0.0,
            nozzle_temp_c: 200.0,
            tau_visc_sec: 0.10,
        }
    }

    /// Evaluates the temperature-dependent viscoelastic relaxation time constant $\tau_{\text{visc}}(T)$
    /// for standard polymer melt ($180^\circ\text{C} .. 300^\circ\text{C}$).
    ///
    /// At higher temperatures, polymer chain mobility increases and viscosity drops,
    /// reducing relaxation time from $\sim 0.20\text{ s}$ at $180^\circ\text{C}$ down to $\sim 0.035\text{ s}$ at $280^\circ\text{C}$.
    pub fn compute_tau_viscoelastic(temp_c: f32) -> f32 {
        let t = temp_c.clamp(180.0, 300.0);
        0.035 + 0.165 * ((300.0 - t) / 120.0)
    }

    /// Advances the melt-chamber relaxation ODE by time step `dt_sec`:
    /// $\frac{d V_{\text{melt}}}{dt} = Q_{\text{in}} - \frac{V_{\text{melt}}}{\tau_{\text{visc}}}$.
    ///
    /// Returns the updated compressed melt volume in $\text{mm}^3$.
    pub fn update_ode(&mut self, e_dot_mm_s: f32, temp_c: f32, dt_sec: f32) -> f32 {
        self.nozzle_temp_c = temp_c;
        self.tau_visc_sec = Self::compute_tau_viscoelastic(temp_c);

        let q_in = e_dot_mm_s * FILAMENT_AREA_MM2;
        let relaxation = self.compressed_volume_mm3 / self.tau_visc_sec.max(1e-3);
        let dv_dt = q_in - relaxation;

        self.compressed_volume_mm3 = (self.compressed_volume_mm3 + dv_dt * dt_sec).max(0.0);
        self.compressed_volume_mm3
    }

    /// Returns estimated melt chamber gauge pressure in MegaPascals (MPa),
    /// assuming effective bulk modulus $B_{\text{eff}} \approx 1200\text{ MPa}$ and melt cavity $V_0 \approx 65\text{ mm}^3$.
    pub fn estimated_pressure_mpa(&self) -> f32 {
        const B_EFF_MPA: f32 = 1200.0;
        const MELT_CAVITY_V0_MM3: f32 = 65.0;
        (self.compressed_volume_mm3 / MELT_CAVITY_V0_MM3) * B_EFF_MPA
    }
}

impl Default for MeltChamberStateEstimator {
    fn default() -> Self {
        Self::new()
    }
}

/// Asymmetric S-Curve Retraction & De-Retraction Motion Profile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RetractionProfile {
    /// Commanded retract stroke distance in millimeters.
    pub retract_distance_mm: f32,
    /// Fast suck-back speed in $\text{mm/s}$ ($45.0\text{ mm/s}$).
    pub retract_speed_mms: f32,
    /// Retract acceleration in $\text{mm/s}^2$ ($5000.0\text{ mm/s}^2$).
    pub retract_accel_mms2: f32,
    /// Total duration of the retraction stroke in seconds.
    pub retract_duration_sec: f32,

    /// Stage-1 fast recovery prime distance in millimeters (75% of stroke).
    pub prime_stage1_dist_mm: f32,
    /// Stage-1 prime velocity in $\text{mm/s}$ ($22.0\text{ mm/s}$).
    pub prime_stage1_speed_mms: f32,
    /// Stage-1 prime duration in seconds.
    pub prime_stage1_duration_sec: f32,

    /// Stage-2 damped anti-bubble creep distance in millimeters (25% of stroke).
    pub prime_stage2_dist_mm: f32,
    /// Stage-2 creeping velocity in $\text{mm/s}$ ($8.0\text{ mm/s}$).
    pub prime_stage2_speed_mms: f32,
    /// Stage-2 creep duration in seconds.
    pub prime_stage2_duration_sec: f32,

    /// Total de-retraction (prime) duration in seconds.
    pub total_prime_duration_sec: f32,
}

/// Plans an asymmetric retraction & de-retraction profile for the specified distance.
pub fn plan_retraction_profile(retract_dist_mm: f32) -> RetractionProfile {
    let dist = retract_dist_mm.max(0.1);

    // 1. Fast suck-back retraction: v = 45 mm/s, a = 5000 mm/s^2
    let t_accel = RETRACT_FAST_SPEED_MMS / RETRACT_ACCEL_MMS2; // 0.009 s
    let d_accel = 0.5 * RETRACT_ACCEL_MMS2 * t_accel * t_accel; // 0.2025 mm

    let retract_duration = if dist >= 2.0 * d_accel {
        // Trapezoidal profile
        let d_cruise = dist - 2.0 * d_accel;
        let t_cruise = d_cruise / RETRACT_FAST_SPEED_MMS;
        2.0 * t_accel + t_cruise
    } else {
        // Triangular profile (peak speed not reached)
        // d = a * t_half^2 => t_half = sqrt(d / a)
        let t_half = vectra_core::math::sqrt_f32(dist / RETRACT_ACCEL_MMS2);
        2.0 * t_half
    };

    // 2. Damped two-stage de-retraction (prime):
    // Stage 1: 75% of stroke at 22 mm/s
    let prime_s1_dist = dist * 0.75;
    let prime_s1_dur = prime_s1_dist / PRIME_STAGE1_SPEED_MMS;

    // Stage 2: 25% of stroke at 8 mm/s to gently re-seat the melt meniscus
    let prime_s2_dist = dist * 0.25;
    let prime_s2_dur = prime_s2_dist / PRIME_STAGE2_SPEED_MMS;

    RetractionProfile {
        retract_distance_mm: dist,
        retract_speed_mms: RETRACT_FAST_SPEED_MMS,
        retract_accel_mms2: RETRACT_ACCEL_MMS2,
        retract_duration_sec: retract_duration,
        prime_stage1_dist_mm: prime_s1_dist,
        prime_stage1_speed_mms: PRIME_STAGE1_SPEED_MMS,
        prime_stage1_duration_sec: prime_s1_dur,
        prime_stage2_dist_mm: prime_s2_dist,
        prime_stage2_speed_mms: PRIME_STAGE2_SPEED_MMS,
        prime_stage2_duration_sec: prime_s2_dur,
        total_prime_duration_sec: prime_s1_dur + prime_s2_dur,
    }
}

/// Operational phases of the automated nozzle purge and cold-snap shear cycle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PurgeSnapPhase {
    /// Idle, no active purge cycle.
    Idle,
    /// Extruding fresh polymer melt into sacrificial purge bin.
    ExtrudingPurge { remaining_volume_mm3: f32 },
    /// Instant decompression suck-back to break melt pool pressure.
    DecompressingRetract { remaining_mm: f32 },
    /// Blasting PB5 part fan at 100% duty to freeze the filament neck.
    ColdSnapFreezing { remaining_ms: u16 },
    /// Cold-snap frozen: neck solid, ready for carriage wipe shear.
    ReadyForShear,
    /// Purge and snap sequence fully completed.
    Completed,
}

/// Toolhead E-Board Purge, Anti-Ooze & Cold-Snap Shear Controller.
pub struct ToolheadPurgeOozeController {
    /// Viscoelastic melt-chamber pressure state estimator.
    pub estimator: MeltChamberStateEstimator,
    /// Current execution phase of the purge cycle.
    pub phase: PurgeSnapPhase,
    /// Commanded PWM duty cycle for part cooling blower `PB5` (`0..=255`).
    pub fan_pb5_pwm: u8,
    /// Cumulative extruder displacement executed in purge cycle (in mm).
    pub total_extruded_mm: f32,
    /// Total retraction executed in purge cycle (in mm).
    pub total_retracted_mm: f32,
    /// Flag indicating the neck is frozen and carriage can perform shear wipe.
    pub ready_for_shear: bool,
}

impl ToolheadPurgeOozeController {
    /// Creates a new purge and anti-ooze controller in the `Idle` state.
    pub const fn new() -> Self {
        Self {
            estimator: MeltChamberStateEstimator::new(),
            phase: PurgeSnapPhase::Idle,
            fan_pb5_pwm: 0,
            total_extruded_mm: 0.0,
            total_retracted_mm: 0.0,
            ready_for_shear: false,
        }
    }

    /// Initiates a new automated purge, decompression, and cold-snap sequence.
    ///
    /// # Arguments
    /// - `purge_vol_mm3`: Volume to extrude into the bucket (default: $15.0\text{ mm}^3$).
    pub fn start_purge_and_snap(&mut self, purge_vol_mm3: f32) {
        let vol = if purge_vol_mm3 <= 0.0 {
            DEFAULT_PURGE_VOLUME_MM3
        } else {
            purge_vol_mm3
        };
        self.phase = PurgeSnapPhase::ExtrudingPurge {
            remaining_volume_mm3: vol,
        };
        self.fan_pb5_pwm = 0;
        self.ready_for_shear = false;
        self.total_extruded_mm = 0.0;
        self.total_retracted_mm = 0.0;
    }

    /// Advances the purge, decompression, and cold-snap sequence by time step `dt_sec`.
    ///
    /// Sequence Progression:
    /// 1. `ExtrudingPurge`: Extrudes at $10.0\text{ mm}^3/\text{s}$ until commanded volume is met.
    /// 2. `DecompressingRetract`: Rapidly retracts $1.5\text{ mm}$ at $45.0\text{ mm/s}$ to release pressure.
    /// 3. `ColdSnapFreezing`: Turns `PB5` part fan to `255` (100%) for $400\text{ ms}$ to freeze the neck.
    /// 4. `ReadyForShear`: Asserts `ready_for_shear = true` for silicone blade / brass brush wipe.
    pub fn execute_purge_and_snap_cycle(&mut self, dt_sec: f32) -> PurgeSnapPhase {
        match self.phase {
            PurgeSnapPhase::Idle | PurgeSnapPhase::Completed => self.phase,

            PurgeSnapPhase::ExtrudingPurge {
                remaining_volume_mm3,
            } => {
                // Purge extrusion volumetric flow rate: 10.0 mm^3/s
                const PURGE_FLOW_RATE_MM3_S: f32 = 10.0;
                let vol_this_tick = PURGE_FLOW_RATE_MM3_S * dt_sec;
                let e_disp_mm = vol_this_tick / FILAMENT_AREA_MM2;
                self.total_extruded_mm += e_disp_mm;

                // Update viscoelastic melt estimator
                let e_dot = e_disp_mm / dt_sec.max(1e-3);
                self.estimator.update_ode(e_dot, 250.0, dt_sec);

                if remaining_volume_mm3 <= vol_this_tick {
                    // Purge extrusion complete -> transition to instant decompression retract
                    self.phase = PurgeSnapPhase::DecompressingRetract {
                        remaining_mm: DECOMPRESSION_RETRACT_MM,
                    };
                } else {
                    self.phase = PurgeSnapPhase::ExtrudingPurge {
                        remaining_volume_mm3: remaining_volume_mm3 - vol_this_tick,
                    };
                }
                self.phase
            }

            PurgeSnapPhase::DecompressingRetract { remaining_mm } => {
                // Rapid decompression suck-back at 45 mm/s
                let d_retract = (RETRACT_FAST_SPEED_MMS * dt_sec).min(remaining_mm);
                self.total_retracted_mm += d_retract;

                // Retraction releases chamber pressure
                self.estimator
                    .update_ode(-RETRACT_FAST_SPEED_MMS, 250.0, dt_sec);

                if remaining_mm <= d_retract {
                    // Decompression complete -> activate PB5 cold-snap cooling blast
                    self.fan_pb5_pwm = COLD_SNAP_FAN_DUTY; // 255 (100% duty)
                    self.phase = PurgeSnapPhase::ColdSnapFreezing {
                        remaining_ms: COLD_SNAP_FREEZE_MS,
                    };
                } else {
                    self.phase = PurgeSnapPhase::DecompressingRetract {
                        remaining_mm: remaining_mm - d_retract,
                    };
                }
                self.phase
            }

            PurgeSnapPhase::ColdSnapFreezing { remaining_ms } => {
                self.fan_pb5_pwm = COLD_SNAP_FAN_DUTY;
                let elapsed_ms = (dt_sec * 1000.0) as u16;

                if remaining_ms <= elapsed_ms {
                    // Cold-snap neck freezing complete! Ready for shear wipe.
                    self.ready_for_shear = true;
                    self.phase = PurgeSnapPhase::ReadyForShear;
                } else {
                    self.phase = PurgeSnapPhase::ColdSnapFreezing {
                        remaining_ms: remaining_ms - elapsed_ms,
                    };
                }
                self.phase
            }

            PurgeSnapPhase::ReadyForShear => {
                self.ready_for_shear = true;
                self.phase
            }
        }
    }

    /// Acknowledges completion of the wipe shear motion and returns controller to `Completed` state.
    pub fn acknowledge_shear_completed(&mut self) {
        self.phase = PurgeSnapPhase::Completed;
        self.ready_for_shear = false;
        self.fan_pb5_pwm = 0;
    }
}

impl Default for ToolheadPurgeOozeController {
    fn default() -> Self {
        Self::new()
    }
}
