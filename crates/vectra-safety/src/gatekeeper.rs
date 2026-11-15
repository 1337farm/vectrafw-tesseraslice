//! Deterministic Safety Gatekeeper (`SafetyKernel`).
//!
//! Enforces unbypassable physical hardware invariants on all toolpaths and thermal commands:
//! - Gate 1: $220 \times 220 \times 220\text{ mm}$ workspace bounds, $280^\circ\text{C}$ hotend ceiling,
//!   $110^\circ\text{C}$ bed ceiling, cold-extrusion prevention, and volumetric flow / velocity clamping.
//! - Gate 2: 3D Nozzle & Shroud Clearance Cone Check ($1.85\text{ mm}$ vertical clearance, $52^\circ$ half-angle)
//!   rasterized along $u \in [0, 1]$ at $0.5\text{ mm}$ arc-length intervals against `printed_z_horizon_mm`.

use vectra_core::math::{abs_f64, ceil_f32, ceil_f64, sqrt_f32, sqrt_f64};
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;
use vectra_motion::melt_pool_physics::{
    NonNewtonianMeltSolver, NozzleGeometry, PolymerRheologyProfile,
};

/// Minimum safe extrusion melt temperature ($170.0^\circ\text{C}$).
pub const MIN_EXTRUSION_TEMP_C: f32 = 170.0;

/// Audited physical safety envelope for the Flashforge Adventurer 5M (AD5M Non-Pro).
#[derive(Clone, Debug)]
pub struct HardwareSafetyEnvelope {
    pub bed_bounds_mm: [f64; 3],
    pub max_velocity_mm_s: f64,
    pub max_accel_mm_s2: f64,
    pub max_hotend_temp_c: f64,
    pub max_bed_temp_c: f64,
    pub nozzle_cone_clearance_z_mm: f64,
    pub nozzle_cone_half_angle_deg: f64,
    pub extruder_rated_torque_nm: f64,
    pub extruder_gear_ratio: f64,
    pub extruder_drive_radius_mm: f64,
    pub extruder_efficiency: f64,
    pub filament_diameter_mm: f64,
    pub max_bed_downforce_grams: f64,
    pub min_extruder_sg_result: u16,
}

impl HardwareSafetyEnvelope {
    pub const fn ad5m_stock() -> Self {
        Self {
            bed_bounds_mm: [220.0, 220.0, 220.0],
            max_velocity_mm_s: 600.0,
            max_accel_mm_s2: 20_000.0,
            max_hotend_temp_c: 280.0,
            max_bed_temp_c: 110.0,
            nozzle_cone_clearance_z_mm: 1.85,
            nozzle_cone_half_angle_deg: 52.0,
            extruder_rated_torque_nm: 0.12,
            extruder_gear_ratio: 3.5,
            extruder_drive_radius_mm: 4.0,
            extruder_efficiency: 0.85,
            filament_diameter_mm: 1.75,
            max_bed_downforce_grams: 950.0,
            min_extruder_sg_result: 18,
        }
    }
}

/// Verdict returned by `DeterministicSafetyGatekeeper` prior to motion dispatch.
#[derive(Clone, Debug, PartialEq)]
pub enum SafetyGateVerdict {
    Approved,
    Clamped {
        speed_scale_factor: f64,
        reason: &'static str,
    },
    Rejected {
        fault_code: u16,
        reason: &'static str,
    },
}

/// Hard Real-Time Deterministic Safety Gatekeeper (`SafetyKernel`).
pub struct DeterministicSafetyGatekeeper {
    pub envelope: HardwareSafetyEnvelope,
    pub printed_z_horizon_mm: [[f32; 220]; 220],
}

impl DeterministicSafetyGatekeeper {
    pub const MIN_EXTRUSION_TEMP_C: f32 = MIN_EXTRUSION_TEMP_C;

    pub const fn new(envelope: HardwareSafetyEnvelope) -> Self {
        Self {
            envelope,
            printed_z_horizon_mm: [[0.0; 220]; 220],
        }
    }

    pub const fn new_ad5m_default() -> Self {
        Self::new(HardwareSafetyEnvelope::ad5m_stock())
    }

    /// Resets the 2D `printed_z_horizon_mm` heightfield at the start of a new print job.
    pub fn reset_horizon(&mut self) {
        self.printed_z_horizon_mm = [[0.0; 220]; 220];
    }

    /// Fast `f32` verification and 3D nozzle clearance cone rasterization (System Architecture Spec Section 6).
    pub fn verify_and_rasterize_segment(
        &mut self,
        p0: [f32; 3],
        p1: [f32; 3],
        volumetric_flow: f32,
        hotend_temp_c: f32,
        bed_temp_c: f32,
    ) -> SafetyGateVerdict {
        // SECURITY (FW-04): NaN fails every `<`/`>` comparison, so a NaN
        // coordinate/flow/temp would pass all range checks below and reach the
        // motion executive (NaN as i64 == 0 -> commanded to origin). Reject
        // any non-finite scalar up front.
        for v in p0.iter().chain(p1.iter()) {
            if !v.is_finite() {
                return SafetyGateVerdict::Rejected {
                    fault_code: 0x100,
                    reason: "Non-finite toolpath vertex rejected",
                };
            }
        }
        if !volumetric_flow.is_finite() || !hotend_temp_c.is_finite() || !bed_temp_c.is_finite() {
            return SafetyGateVerdict::Rejected {
                fault_code: 0x200,
                reason: "Non-finite thermal/flow parameter rejected",
            };
        }
        // 1. Workspace bounds check
        for axis in 0..3 {
            if p0[axis] < 0.0
                || p0[axis] > self.envelope.bed_bounds_mm[axis] as f32
                || p1[axis] < 0.0
                || p1[axis] > self.envelope.bed_bounds_mm[axis] as f32
            {
                return SafetyGateVerdict::Rejected {
                    fault_code: 0x101,
                    reason: "Toolpath vertex exceeds physical 220x220x220mm build volume",
                };
            }
        }

        // 2. Thermal ceiling checks
        if hotend_temp_c > self.envelope.max_hotend_temp_c as f32
            || bed_temp_c > self.envelope.max_bed_temp_c as f32
        {
            return SafetyGateVerdict::Rejected {
                fault_code: 0x201,
                reason: "Thermal ceiling limit exceeded",
            };
        }

        // 3. 3D Nozzle & Shroud Clearance Cone Check (1.85 mm height, 52 deg half-angle)
        let dx = p1[0] - p0[0];
        let dy = p1[1] - p0[1];
        let dz = p1[2] - p0[2];
        let len = sqrt_f32(dx * dx + dy * dy + dz * dz);
        let steps = (ceil_f32(len / 0.5) as usize).max(1);
        let tan_52 = 1.2799f32; // tan(52 deg)

        for i in 0..=steps {
            let u = i as f32 / steps as f32;
            let x = p0[0] + u * dx;
            let y = p0[1] + u * dy;
            let z = p0[2] + u * dz;

            let gx = (x as usize).min(219);
            let gy = (y as usize).min(219);

            for rx in (-2i32)..=2 {
                for ry in (-2i32)..=2 {
                    let nx = (gx as i32 + rx).clamp(0, 219) as usize;
                    let ny = (gy as i32 + ry).clamp(0, 219) as usize;
                    let r = sqrt_f32((rx * rx + ry * ry) as f32);
                    let allowed_z_rise =
                        (r / tan_52).min(self.envelope.nozzle_cone_clearance_z_mm as f32);
                    if self.printed_z_horizon_mm[nx][ny] > z + allowed_z_rise + 0.05 {
                        return SafetyGateVerdict::Rejected {
                            fault_code: 0x301,
                            reason: "3D Nozzle Cone Collision: Toolpath intersects existing printed structure",
                        };
                    }
                }
            }
        }

        // Commit extruded Z horizon after collision verification passes
        if volumetric_flow > 0.0 {
            let mut prev_gx = usize::MAX;
            let mut prev_gy = usize::MAX;

            for i in 0..=steps {
                let u = i as f32 / steps as f32;
                let x = p0[0] + u * dx;
                let y = p0[1] + u * dy;
                let z = p0[2] + u * dz;
                let gx = (x as usize).min(219);
                let gy = (y as usize).min(219);

                // Update watertight neighborhood (fill corner cell on diagonal steps)
                if prev_gx != usize::MAX
                    && prev_gx != gx
                    && prev_gy != gy
                    && z > self.printed_z_horizon_mm[gx][prev_gy]
                {
                    self.printed_z_horizon_mm[gx][prev_gy] = z;
                }

                if z > self.printed_z_horizon_mm[gx][gy] {
                    self.printed_z_horizon_mm[gx][gy] = z;
                }

                prev_gx = gx;
                prev_gy = gy;
            }
        }

        SafetyGateVerdict::Approved
    }

    /// Full `f64` segment verification with cold-extrusion protection and kinodynamic/melt clamping
    /// (Technical White Paper Section 9, Module 6).
    #[allow(clippy::too_many_arguments)]
    pub fn verify_segment(
        &mut self,
        start_xyz_mm: [f64; 3],
        target_xyz_mm: [f64; 3],
        commanded_vel_mm_s: f64,
        commanded_accel_mm_s2: f64,
        volumetric_flow_mm3_s: f64,
        hotend_temp_c: f64,
        material_min_extrude_temp_c: f64,
        material_max_melt_rate_mm3_s: f64,
    ) -> SafetyGateVerdict {
        // 1. Workspace Bounds Checking
        for axis in 0..3 {
            let s = start_xyz_mm[axis];
            let t = target_xyz_mm[axis];
            if !s.is_finite()
                || !t.is_finite()
                || s < 0.0
                || s > self.envelope.bed_bounds_mm[axis]
                || t < 0.0
                || t > self.envelope.bed_bounds_mm[axis]
            {
                return SafetyGateVerdict::Rejected {
                    fault_code: 0x101,
                    reason: "Toolpath vertex exceeds physical 220x220x220mm build volume",
                };
            }
        }

        // 2. Thermal Limits Checking
        // SECURITY (FW-04): non-finite scalars must be rejected too (NaN
        // comparisons are false, so NaN would otherwise pass this ceiling).
        if !hotend_temp_c.is_finite()
            || !volumetric_flow_mm3_s.is_finite()
            || !commanded_vel_mm_s.is_finite()
            || !commanded_accel_mm_s2.is_finite()
            || !material_min_extrude_temp_c.is_finite()
            || !material_max_melt_rate_mm3_s.is_finite()
        {
            return SafetyGateVerdict::Rejected {
                fault_code: 0x200,
                reason: "Non-finite motion/thermal parameter rejected",
            };
        }
        if hotend_temp_c > self.envelope.max_hotend_temp_c {
            return SafetyGateVerdict::Rejected {
                fault_code: 0x201,
                reason: "Commanded hotend temperature exceeds 280C hardware ceiling",
            };
        }
        if volumetric_flow_mm3_s > 0.0 && hotend_temp_c < material_min_extrude_temp_c {
            return SafetyGateVerdict::Rejected {
                fault_code: 0x202,
                reason: "Cold extrusion prevented: nozzle below minimum melt threshold",
            };
        }

        // 3. 3D Bounding Capsule Rasterization along u in [0, 1] at 0.5 mm Arc-Length Steps
        let dx = target_xyz_mm[0] - start_xyz_mm[0];
        let dy = target_xyz_mm[1] - start_xyz_mm[1];
        let dz = target_xyz_mm[2] - start_xyz_mm[2];
        let seg_len_mm = sqrt_f64(dx * dx + dy * dy + dz * dz);
        let num_steps = (ceil_f64(seg_len_mm / 0.5) as usize).max(1);

        for step in 0..=num_steps {
            let u = step as f64 / num_steps as f64;
            let cx = start_xyz_mm[0] + u * dx;
            let cy = start_xyz_mm[1] + u * dy;
            let cz = start_xyz_mm[2] + u * dz;

            let gx = (cx as usize).min(219);
            let gy = (cy as usize).min(219);

            for rdx in -1i32..=1 {
                for rdy in -1i32..=1 {
                    let nx = (gx as i32 + rdx).clamp(0, 219) as usize;
                    let ny = (gy as i32 + rdy).clamp(0, 219) as usize;
                    let radial_dist = sqrt_f64((rdx * rdx + rdy * rdy) as f64);
                    // tan(52 deg) = 1.2799 => cot(52 deg) = 0.7813, capped at 1.85 mm vertical cone clearance
                    let allowed_z_rise =
                        (radial_dist * 0.7813).min(self.envelope.nozzle_cone_clearance_z_mm);
                    let existing_z = self.printed_z_horizon_mm[nx][ny] as f64;

                    if existing_z > cz + allowed_z_rise + 0.05 {
                        return SafetyGateVerdict::Rejected {
                            fault_code: 0x301,
                            reason: "3D Nozzle Cone Collision: trajectory capsule intersects printed structure",
                        };
                    }
                }
            }
        }

        if volumetric_flow_mm3_s > 0.0 {
            let mut prev_gx = usize::MAX;
            let mut prev_gy = usize::MAX;

            for step in 0..=num_steps {
                let u = step as f64 / num_steps as f64;
                let cx = start_xyz_mm[0] + u * dx;
                let cy = start_xyz_mm[1] + u * dy;
                let cz = start_xyz_mm[2] + u * dz;
                let gx = (cx as usize).min(219);
                let gy = (cy as usize).min(219);

                // Update watertight neighborhood (fill corner cell on diagonal steps)
                if prev_gx != usize::MAX
                    && prev_gx != gx
                    && prev_gy != gy
                    && (cz as f32) > self.printed_z_horizon_mm[gx][prev_gy]
                {
                    self.printed_z_horizon_mm[gx][prev_gy] = cz as f32;
                }

                if (cz as f32) > self.printed_z_horizon_mm[gx][gy] {
                    self.printed_z_horizon_mm[gx][gy] = cz as f32;
                }

                prev_gx = gx;
                prev_gy = gy;
            }
        }

        // 4. Kinodynamic & Melt Clamping
        let mut scale = 1.0_f64;
        let mut clamp_reason = "";

        if volumetric_flow_mm3_s > material_max_melt_rate_mm3_s
            && material_max_melt_rate_mm3_s > 0.0
        {
            scale = scale.min(material_max_melt_rate_mm3_s / volumetric_flow_mm3_s);
            clamp_reason = "Volumetric flow exceeded hotend melt capacity; feedrate scaled";
        }
        if commanded_vel_mm_s * scale > self.envelope.max_velocity_mm_s {
            scale = scale.min(self.envelope.max_velocity_mm_s / commanded_vel_mm_s);
            clamp_reason = "Velocity exceeded stepper ceiling; feedrate scaled";
        }
        if commanded_accel_mm_s2 * scale * scale > self.envelope.max_accel_mm_s2 {
            let accel_scale = sqrt_f64(self.envelope.max_accel_mm_s2 / commanded_accel_mm_s2);
            if accel_scale < scale {
                scale = accel_scale;
                clamp_reason = "Acceleration exceeded 20,000 mm/s^2 ceiling; feedrate scaled";
            }
        }

        if scale < 0.999 {
            SafetyGateVerdict::Clamped {
                speed_scale_factor: scale,
                reason: clamp_reason,
            }
        } else {
            SafetyGateVerdict::Approved
        }
    }

    /// Scales down volumetric extrusion rate by lengthening spline duration
    /// when nozzle temperature drops below `MIN_EXTRUSION_TEMP_C + 15.0` ($185^\circ\text{C}$),
    /// preventing extruder motor skipping and nozzle clogging under high polymer melt viscosity.
    pub fn clamp_viscosity_aware_feedrate(
        &self,
        pkt: &mut VectraIrQuinticSplinePacket,
        actual_nozzle_temp_c: f32,
    ) {
        let threshold = MIN_EXTRUSION_TEMP_C + 15.0;
        if actual_nozzle_temp_c < threshold {
            let delta = (actual_nozzle_temp_c - MIN_EXTRUSION_TEMP_C).max(0.0);
            let scale = (delta / 15.0).clamp(0.1, 1.0);
            if scale < 0.999 {
                let scaled_ticks = ceil_f32(pkt.duration_ticks as f32 / scale) as u32;
                pkt.duration_ticks = scaled_ticks.max(pkt.duration_ticks);
                pkt.seal();
            }
        }
    }

    /// Evaluates the dynamic maximum allowable capillary backpressure $\Delta P_{\text{allowable}}(v)$ (in Pa)
    /// based on the AD5M extruder motor torque-speed curve:
    /// $$T_{\text{avail}}(v) = T_{\text{holding}} \cdot \max\left(0.30, 1.0 - 0.70 \cdot \frac{v}{v_{\text{max}}}\right)$$
    /// $$F_{\text{push,max}}(v) = \frac{T_{\text{avail}}(v) \cdot G \cdot \eta}{R_{\text{gear}}}$$
    /// $$\Delta P_{\text{allowable}}(v) = \frac{F_{\text{push,max}}(v)}{A_{\text{filament}}}$$
    pub fn max_allowable_backpressure_at_speed_pa(&self, toolhead_speed_mm_s: f64) -> f64 {
        let v = abs_f64(toolhead_speed_mm_s);
        let v_max = self.envelope.max_velocity_mm_s.max(1.0);
        let torque_scale = (1.0 - 0.70 * (v / v_max).min(1.0)).max(0.30);
        let torque = self.envelope.extruder_rated_torque_nm * torque_scale;
        let r_m = self.envelope.extruder_drive_radius_mm * 1e-3;
        let force =
            (torque * self.envelope.extruder_gear_ratio * self.envelope.extruder_efficiency) / r_m;
        let r_fil_m = (self.envelope.filament_diameter_mm * 0.5) * 1e-3;
        let a_fil_m2 = core::f64::consts::PI * r_fil_m * r_fil_m;
        force / a_fil_m2
    }

    /// Validates dynamic backpressure against the AD5M extruder motor torque curve,
    /// returning a clamped verdict if backpressure would cause motor step-slipping.
    pub fn validate_backpressure_torque(
        &self,
        backpressure_pa: f64,
        toolhead_speed_mm_s: f64,
    ) -> SafetyGateVerdict {
        let max_p = self.max_allowable_backpressure_at_speed_pa(toolhead_speed_mm_s);
        if backpressure_pa > max_p && backpressure_pa > 0.0 {
            let scale = (max_p / backpressure_pa).clamp(0.10, 0.999);
            SafetyGateVerdict::Clamped {
                speed_scale_factor: scale,
                reason: "Capillary backpressure exceeded extruder torque limit; feedrate scaled to prevent step-slipping",
            }
        } else {
            SafetyGateVerdict::Approved
        }
    }

    /// Extended segment verification including Non-Newtonian polymer melt rheology and
    /// motor backpressure torque limits.
    #[allow(clippy::too_many_arguments)]
    pub fn verify_segment_with_rheology(
        &mut self,
        start_xyz_mm: [f64; 3],
        target_xyz_mm: [f64; 3],
        commanded_vel_mm_s: f64,
        commanded_accel_mm_s2: f64,
        volumetric_flow_mm3_s: f64,
        hotend_temp_c: f64,
        profile: &PolymerRheologyProfile,
        nozzle: &NozzleGeometry,
    ) -> SafetyGateVerdict {
        let base_verdict = self.verify_segment(
            start_xyz_mm,
            target_xyz_mm,
            commanded_vel_mm_s,
            commanded_accel_mm_s2,
            volumetric_flow_mm3_s,
            hotend_temp_c,
            profile.min_extrusion_temp_c as f64,
            35.0,
        );

        if let SafetyGateVerdict::Rejected { .. } = base_verdict {
            return base_verdict;
        }

        let backpressure_pa = NonNewtonianMeltSolver::backpressure_pa(
            volumetric_flow_mm3_s as f32,
            hotend_temp_c as f32,
            profile,
            nozzle,
        ) as f64;

        let torque_verdict = self.validate_backpressure_torque(backpressure_pa, commanded_vel_mm_s);
        match torque_verdict {
            SafetyGateVerdict::Clamped {
                speed_scale_factor,
                reason,
            } => {
                let current_scale = match base_verdict {
                    SafetyGateVerdict::Clamped {
                        speed_scale_factor: s,
                        ..
                    } => s,
                    _ => 1.0,
                };
                SafetyGateVerdict::Clamped {
                    speed_scale_factor: current_scale.min(speed_scale_factor),
                    reason,
                }
            }
            _ => base_verdict,
        }
    }

    /// Lengthens spline duration ticks when backpressure approaches or exceeds the motor torque limit,
    /// directly protecting against extruder skipping at high print speeds.
    pub fn clamp_backpressure_aware_feedrate(
        &self,
        pkt: &mut VectraIrQuinticSplinePacket,
        backpressure_pa: f32,
        toolhead_speed_mm_s: f32,
    ) {
        let max_p = self.max_allowable_backpressure_at_speed_pa(toolhead_speed_mm_s as f64) as f32;
        if backpressure_pa > max_p && max_p > 0.0 {
            let scale = (max_p / backpressure_pa).clamp(0.20, 0.999);
            let scaled_ticks = ceil_f32(pkt.duration_ticks as f32 / scale) as u32;
            pkt.duration_ticks = scaled_ticks.max(pkt.duration_ticks);
            pkt.seal();
        }
    }
}

#[cfg(test)]
mod nan_security_tests {
    use super::*;

    /// FW-04: NaN must be rejected by both verify paths — NaN comparisons are
    /// false, so without an explicit is_finite check a NaN vertex/temp/flow
    /// passes every range check and reaches the motion executive.
    #[test]
    fn nan_inputs_are_rejected_fast_path() {
        let mut gk = DeterministicSafetyGatekeeper::new_ad5m_default();
        let nan = f32::NAN;
        let v = gk.verify_and_rasterize_segment(
            [nan, 10.0, 10.0],
            [10.0, 10.0, 10.0],
            5.0,
            215.0,
            60.0,
        );
        assert!(
            matches!(
                v,
                SafetyGateVerdict::Rejected {
                    fault_code: 0x100,
                    ..
                }
            ),
            "{v:?}"
        );
        let v = gk.verify_and_rasterize_segment(
            [10.0, 10.0, 10.0],
            [20.0, 10.0, 10.0],
            nan,
            215.0,
            60.0,
        );
        assert!(
            matches!(
                v,
                SafetyGateVerdict::Rejected {
                    fault_code: 0x200,
                    ..
                }
            ),
            "{v:?}"
        );
        let v = gk.verify_and_rasterize_segment(
            [10.0, 10.0, 10.0],
            [20.0, 10.0, 10.0],
            5.0,
            f32::INFINITY,
            60.0,
        );
        assert!(
            matches!(
                v,
                SafetyGateVerdict::Rejected {
                    fault_code: 0x200,
                    ..
                }
            ),
            "{v:?}"
        );
    }

    #[test]
    fn nan_inputs_are_rejected_f64_path() {
        let mut gk = DeterministicSafetyGatekeeper::new_ad5m_default();
        let v = gk.verify_segment(
            [10.0, 10.0, 10.0],
            [20.0, 10.0, 10.0],
            f64::NAN,
            100.0,
            5.0,
            215.0,
            180.0,
            40.0,
        );
        assert!(
            matches!(
                v,
                SafetyGateVerdict::Rejected {
                    fault_code: 0x200,
                    ..
                }
            ),
            "{v:?}"
        );
    }
}
