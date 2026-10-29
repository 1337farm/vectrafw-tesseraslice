//! TMC2209 Sensorless Homing StallGuard4 Auto-Tuner (`stallguard_tuner.rs`).
//!
//! # DEPRECATION & DEACTIVATION NOTICE
//! **STRICT ZERO-STALLGUARD NEGATIVE CONSTRAINT ENFORCED**:
//! Sensorless StallGuard homing is strictly prohibited and permanently deactivated on the
//! Flashforge Adventurer 5M (AD5M Non-Pro) target. The audited hardware relies 100% on dedicated
//! physical microswitches:
//! - X axis: `!eboard:PA15` (Toolhead)
//! - Y axis: `!eboard:PB11` (Toolhead)
//! - Z axis: `PB15` (Mainboard)
//!
//! Attempting sensorless StallGuard homing on AD5M causes gantry frame impacts, as pins PC4/PC5
//! map to Z-Step and Z-UART rather than StallGuard diagnostic signals.

use crate::tmc2209::{Tmc2209AxisChannel, Tmc2209WriteDatagram};
use vectra_core::math::sqrt_f32;

/// Strict negative hardware constraint: Sensorless StallGuard homing is permanently deactivated.
pub const SENSORLESS_HOMING_DEACTIVATED: bool = true;
pub const SENSORLESS_HOMING_ACTIVE: bool = false;
pub const STRICT_ZERO_STALLGUARD_HOMING: bool = true;

/// TMC2209 StallGuard & Velocity Threshold Register Addresses.
pub const REG_TCOOLTHRS: u8 = 0x14;
pub const REG_SGTHRS: u8 = 0x40;
pub const REG_SG_RESULT: u8 = 0x41;

/// Default internal Trinamic clock frequency in Hertz ($12.0\text{ MHz}$).
pub const TMC2209_INTERNAL_CLK_HZ: f32 = 12_000_000.0;
/// Default false-trigger safety margin (30% below lowest free-motion reading).
pub const DEFAULT_FALSE_TRIGGER_MARGIN: f32 = 0.30;

/// Statistical summary of a StallGuard `SG_RESULT` telemetry sweep.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StallGuardStats {
    pub sample_count: usize,
    pub min_sg: u16,
    pub max_sg: u16,
    pub mean_sg: f32,
    pub std_dev: f32,
}

/// Results of the automated StallGuard sensorless homing threshold optimization.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StallGuardTuneResult {
    pub axis: Tmc2209AxisChannel,
    pub stats: StallGuardStats,
    pub recommended_sgthrs: u8,
    pub recommended_tcoolthrs: u32,
    pub false_trigger_margin_counts: u16,
    pub false_trigger_margin_ratio: f32,
    pub sgthrs_datagram: Tmc2209WriteDatagram,
    pub tcoolthrs_datagram: Tmc2209WriteDatagram,
}

/// Diagnostic evaluation result of a synthetic or recorded homing trace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HomingTraceEvaluation {
    /// True if stall detection triggered.
    pub stall_detected: bool,
    /// Sample index where stall first triggered.
    pub stall_trigger_idx: Option<usize>,
    /// Minimum clearance above threshold observed during the free-motion segment.
    pub min_clearance_counts: i32,
    /// True if a false trigger occurred before the commanded impact zone.
    pub false_trigger: bool,
}

/// Automated Sensorless Homing Tuner.
pub struct StallGuardTuner;

impl StallGuardTuner {
    /// Computes sample statistics ($\mu, \sigma, \min, \max$) across `SG_RESULT` sweep samples.
    pub fn compute_stats(samples: &[u16]) -> Option<StallGuardStats> {
        if samples.is_empty() {
            return None;
        }

        let mut min_sg = u16::MAX;
        let mut max_sg = 0u16;
        let mut sum = 0.0f32;

        for &s in samples {
            if s < min_sg {
                min_sg = s;
            }
            if s > max_sg {
                max_sg = s;
            }
            sum += s as f32;
        }

        let count = samples.len();
        let mean = sum / (count as f32);

        let mut sum_sq_diff = 0.0f32;
        for &s in samples {
            let diff = (s as f32) - mean;
            sum_sq_diff += diff * diff;
        }
        let variance = sum_sq_diff / (count as f32);
        let std_dev = sqrt_f32(variance);

        Some(StallGuardStats {
            sample_count: count,
            min_sg,
            max_sg,
            mean_sg: mean,
            std_dev,
        })
    }

    /// Calculates the optimal `SGTHRS` and `TCOOLTHRS` registers from free-motion samples.
    ///
    /// # Physics
    /// In TMC2209 StallGuard4, a stall occurs when `SG_RESULT <= 2 * SGTHRS`.
    /// To ensure no false triggers during free travel with a safety margin $\alpha$:
    /// $$SGTHRS = \left\lfloor \frac{SG_{\min}}{2} \times (1.0 - \alpha) \right\rfloor$$
    ///
    /// For velocity threshold `TCOOLTHRS`:
    /// $T_{\text{step}} = \frac{f_{\text{clk}}}{v_{\text{home}} \times \text{microsteps\_per\_mm}}$.
    /// StallGuard is enabled whenever $T_{\text{step}} < TCOOLTHRS$ (actual speed > cutoff speed).
    /// To permit homing acceleration and deceleration ramps, $TCOOLTHRS$ is set to $1.43 \times T_{\text{step}}$ (70% speed).
    pub fn tune_axis(
        axis: Tmc2209AxisChannel,
        free_motion_samples: &[u16],
        homing_velocity_mms: f32,
        steps_per_mm: f32,
        margin_ratio: f32,
    ) -> Result<StallGuardTuneResult, &'static str> {
        let stats =
            Self::compute_stats(free_motion_samples).ok_or("Empty StallGuard sample slice")?;

        if stats.min_sg == 0 {
            return Err("Motor stalled during free motion baseline sweep");
        }

        let margin = if margin_ratio <= 0.0 || margin_ratio >= 0.9 {
            DEFAULT_FALSE_TRIGGER_MARGIN
        } else {
            margin_ratio
        };

        // Effective stall threshold is 2 * SGTHRS.
        // We set 2 * SGTHRS to be (1 - margin) * min_sg:
        let raw_sgthrs = ((stats.min_sg as f32 * 0.5) * (1.0 - margin)) as i32;
        let recommended_sgthrs = raw_sgthrs.clamp(1, 254) as u8;

        let stall_trigger_level = (recommended_sgthrs as u16) * 2;
        let margin_counts = stats.min_sg.saturating_sub(stall_trigger_level);
        let actual_margin_ratio = (margin_counts as f32) / (stats.min_sg as f32);

        // Calculate TCOOLTHRS from homing velocity
        let v = homing_velocity_mms.max(5.0);
        let microstep_rate_hz = v * steps_per_mm;
        let tstep_nominal = (TMC2209_INTERNAL_CLK_HZ / microstep_rate_hz.max(1.0)) as u32;
        // Set cutoff at ~70% speed (tstep * 1.43) clamped to 20-bit range (0..=0xFFFFF)
        let recommended_tcoolthrs = ((tstep_nominal as f32 * 1.43) as u32).min(0x000F_FFFF);

        // Generate authenticated TMC2209 single-wire write datagrams
        let sgthrs_datagram =
            Tmc2209WriteDatagram::new_write(REG_SGTHRS, recommended_sgthrs as u32);
        let tcoolthrs_datagram =
            Tmc2209WriteDatagram::new_write(REG_TCOOLTHRS, recommended_tcoolthrs);

        Ok(StallGuardTuneResult {
            axis,
            stats,
            recommended_sgthrs,
            recommended_tcoolthrs,
            false_trigger_margin_counts: margin_counts,
            false_trigger_margin_ratio: actual_margin_ratio,
            sgthrs_datagram,
            tcoolthrs_datagram,
        })
    }

    /// Evaluates a full homing trace (e.g. Free-motion segment followed by impact segment)
    /// against candidate `SGTHRS`.
    ///
    /// # Arguments
    /// - `trace`: Array of consecutive `SG_RESULT` readings.
    /// - `sgthrs`: Candidate `SGTHRS` threshold register value.
    /// - `expected_impact_start_idx`: Index where physical impact is expected to begin.
    pub fn evaluate_trace(
        trace: &[u16],
        sgthrs: u8,
        expected_impact_start_idx: usize,
    ) -> HomingTraceEvaluation {
        let trigger_level = (sgthrs as u16) * 2;
        let mut stall_detected = false;
        let mut stall_trigger_idx = None;
        let mut min_clearance = i32::MAX;
        let mut false_trigger = false;

        for (idx, &sg) in trace.iter().enumerate() {
            let clearance = (sg as i32) - (trigger_level as i32);
            if idx < expected_impact_start_idx && clearance < min_clearance {
                min_clearance = clearance;
            }

            if sg <= trigger_level {
                if !stall_detected {
                    stall_detected = true;
                    stall_trigger_idx = Some(idx);
                    if idx < expected_impact_start_idx {
                        false_trigger = true;
                    }
                }
            }
        }

        HomingTraceEvaluation {
            stall_detected,
            stall_trigger_idx,
            min_clearance_counts: if min_clearance == i32::MAX {
                0
            } else {
                min_clearance
            },
            false_trigger,
        }
    }
}
