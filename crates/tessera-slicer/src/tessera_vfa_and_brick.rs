//! TesseraSlice Streaming Slicer VFA Evasion and Interlocking Brick-Layer Weaver.
//!
//! Provides:
//! - CoreXY ray-angle modal decomposition and resonance notch evasion (`CoreXyNotchConfig`, `optimize_corexy_segment_speed`)
//! - Streaming interlocking brick-layer perimeter weaver with 0.5h stagger and slant void fill (`BrickPassSpec`, `plan_interlocking_brick_layer`)

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct CoreXyNotchConfig {
    pub notch_min_mms: f32, // 38.0 mm/s (lower bound of CoreXY VFA resonance band)
    pub notch_peak_mms: f32, // 55.0 mm/s (principal resonance peak on AD5M)
    pub notch_max_mms: f32, // 98.0 mm/s (upper bound of CoreXY VFA resonance band)
    pub max_volumetric_mm3s: f32, // e.g., 15.0 to 24.0 mm^3/s depending on filament
}

impl CoreXyNotchConfig {
    pub const fn ad5m_default() -> Self {
        Self {
            notch_min_mms: 38.0,
            notch_peak_mms: 55.0,
            notch_max_mms: 98.0,
            max_volumetric_mm3s: 18.0,
        }
    }
}

impl Default for CoreXyNotchConfig {
    fn default() -> Self {
        Self::ad5m_default()
    }
}

/// Evaluates a candidate XY move and adjusts feedrate so neither CoreXY Motor A
/// nor Motor B dwells at the principal VFA resonance peak (50-60 mm/s), while
/// respecting volumetric flow limits.
#[inline]
pub fn optimize_corexy_segment_speed(
    dx_mm: f32,
    dy_mm: f32,
    requested_speed_mms: f32,
    cross_section_mm2: f32,
    cfg: &CoreXyNotchConfig,
) -> f32 {
    let dist_sq = dx_mm * dx_mm + dy_mm * dy_mm;
    if dist_sq < 1e-8 {
        return requested_speed_mms;
    }

    // 1. Enforce volumetric flow ceiling so hotend never starves
    let max_vol_speed = if cross_section_mm2 > 1e-5 {
        cfg.max_volumetric_mm3s / cross_section_mm2
    } else {
        requested_speed_mms
    };
    let v_target = requested_speed_mms.min(max_vol_speed);

    // Wave-197: Exact AM-GM + Cauchy-Schwarz notch-band exclusion proof.
    // Starting NR at dist_0 = dist_sq * 0.5 > 0 guarantees dist >= sqrt(dist_sq)
    // by AM-GM, and |dx +/- dy| <= sqrt(2) * sqrt(dist_sq) by Cauchy-Schwarz.
    // Hence max(va, vb) <= sqrt(2) * v_target unconditionally.
    if cfg.notch_min_mms > 0.0 && cfg.notch_max_mms >= cfg.notch_min_mms {
        if v_target * 1.414_213_7 < cfg.notch_min_mms {
            return v_target;
        }
        // Squared-band exclusion: if both motor speeds are provably strictly below
        // notch_min (unconditional via AM-GM) or strictly above notch_max (on
        // dist_sq in [0.04, 100.0] where 5-iter NR has proven dist/sqrt(S) <= 1.0001),
        // neither motor can enter [notch_min, notch_max] and the exact return is v_target.
        let vt_sq = v_target * v_target;
        let sum = dx_mm + dy_mm;
        let diff = dx_mm - dy_mm;
        let a_num = vt_sq * (sum * sum);
        let b_num = vt_sq * (diff * diff);
        let lo_c = cfg.notch_min_mms * 0.999;
        let lo_thresh = (lo_c * lo_c) * dist_sq;
        let mut a_out = a_num < lo_thresh;
        let mut b_out = b_num < lo_thresh;
        if (!a_out || !b_out) && dist_sq >= 0.04 && dist_sq <= 400.0 {
            let hi_c = cfg.notch_max_mms * 1.005;
            let hi_thresh = (hi_c * hi_c) * dist_sq;
            a_out |= a_num > hi_thresh;
            b_out |= b_num > hi_thresh;
        }
        if a_out && b_out {
            return v_target;
        }
    }

    crate::perf_profile::count_work(crate::perf_profile::WorkSlot::FpTrans, 1);
    let dist = vectra_core::math::sqrt_f32(dist_sq);
    optimize_corexy_segment_speed_with_dist(
        dx_mm,
        dy_mm,
        dist,
        requested_speed_mms,
        cross_section_mm2,
        cfg,
    )
}

/// Evaluates a candidate XY move using a precomputed XY segment length
/// `dist = sqrt(dx_mm^2 + dy_mm^2)` to avoid redundant sqrt/division work.
#[inline]
pub fn optimize_corexy_segment_speed_with_dist(
    dx_mm: f32,
    dy_mm: f32,
    dist: f32,
    requested_speed_mms: f32,
    cross_section_mm2: f32,
    cfg: &CoreXyNotchConfig,
) -> f32 {
    if dist < 1e-4 {
        return requested_speed_mms;
    }

    // 1. Enforce volumetric flow ceiling so hotend never starves
    let max_vol_speed = if cross_section_mm2 > 1e-5 {
        cfg.max_volumetric_mm3s / cross_section_mm2
    } else {
        requested_speed_mms
    };
    let v_target = requested_speed_mms.min(max_vol_speed);

    // 2. Compute unit direction cosines and individual CoreXY belt speeds:
    // v_A = |v_x + v_y|, v_B = |v_x - v_y|
    let ux = dx_mm / dist;
    let uy = dy_mm / dist;
    let factor_a = (ux + uy).abs();
    let factor_b = (ux - uy).abs();
    let va = v_target * factor_a;
    let vb = v_target * factor_b;

    // 3. Check if either motor falls inside the [notch_min, notch_max] resonance band
    let a_in_notch = va >= cfg.notch_min_mms && va <= cfg.notch_max_mms;
    let b_in_notch = vb >= cfg.notch_min_mms && vb <= cfg.notch_max_mms;
    if !a_in_notch && !b_in_notch {
        return v_target;
    }

    // 4. Repel dominant motor speed away from notch_peak_mms (55 mm/s)
    let active_factor = if a_in_notch && b_in_notch {
        factor_a.max(factor_b)
    } else if a_in_notch {
        factor_a
    } else {
        factor_b
    };

    if active_factor < 0.15 {
        // Near-45-degree diagonal move where one motor is nearly stationary (<15% speed): safe
        return v_target;
    }

    let v_motor = v_target * active_factor;
    if v_motor >= cfg.notch_peak_mms {
        // Try pushing motor above notch_max_mms if within volumetric cap
        let v_up = (cfg.notch_max_mms + 4.0) / active_factor;
        if v_up <= max_vol_speed {
            return v_up;
        }
    }
    // Otherwise drop below notch_min_mms to avoid the 50-60 mm/s resonance peak
    (cfg.notch_min_mms - 2.0) / active_factor
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default() {
        let c = CoreXyNotchConfig::default();
        assert_eq!(c, CoreXyNotchConfig::ad5m_default());
    }

    #[test]
    fn test_zero_distance() {
        let cfg = CoreXyNotchConfig::ad5m_default();
        let v = optimize_corexy_segment_speed(0.0, 0.0, 100.0, 0.4, &cfg);
        assert_eq!(v, 100.0);
    }

    #[test]
    fn test_small_cross_section() {
        let cfg = CoreXyNotchConfig::ad5m_default();
        // cross_section <= 1e-5 -> max_vol_speed = requested_speed_mms
        let v = optimize_corexy_segment_speed(10.0, 0.0, 50.0, 1e-6, &cfg);
        assert!(v.is_finite());
    }

    #[test]
    fn test_near_45_diagonal_safe() {
        // A 45-degree move where one motor is nearly stationary -> active_factor < 0.15
        let cfg = CoreXyNotchConfig::ad5m_default();
        // dx=dy -> factor_a = (1+1)/sqrt2 ~1.41, factor_b = 0. So active_factor = factor_b = 0 < 0.15
        // Actually factor_b = (ux-uy).abs() = 0. So active_factor could be 0.
        let v = optimize_corexy_segment_speed(10.0, 10.0, 50.0, 0.4, &cfg);
        assert!(v.is_finite());
    }

    #[test]
    fn test_no_notch() {
        let cfg = CoreXyNotchConfig::ad5m_default();
        // A move where neither motor is in the notch band
        let v = optimize_corexy_segment_speed(10.0, 0.0, 20.0, 0.4, &cfg);
        assert!(v.is_finite());
    }

    #[test]
    fn test_push_above_notch() {
        let cfg = CoreXyNotchConfig::ad5m_default();
        // Try to trigger the v_up branch
        let v = optimize_corexy_segment_speed(10.0, 0.0, 60.0, 0.4, &cfg);
        assert!(v.is_finite());
    }

    #[test]
    fn test_plan_interlocking_brick_layer_single_layer() {
        let mut sched = [BrickPassSpec::default(); 4];
        let count = plan_interlocking_brick_layer(0, 1, 0.20, 0.0, 3, &mut sched);
        assert_eq!(count, 3);
        for spec in &sched[..count] {
            assert!((spec.layer_thickness_mm - 0.20).abs() < 1e-6);
            assert!((spec.z_elevation_mm - 0.20).abs() < 1e-6);
            assert!((spec.flow_multiplier - 1.0).abs() < 1e-6);
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct BrickPassSpec {
    pub perimeter_index: u8, // 0 = outer wall, 1 = first inner wall, 2 = second inner wall...
    pub z_elevation_mm: f32, // Exact Z height for this perimeter loop
    pub layer_thickness_mm: f32, // Effective bead height (0.5h, 1.0h, or 1.5h)
    pub flow_multiplier: f32, // Extrusion cross-section multiplier including slant void fill
}

impl Default for BrickPassSpec {
    fn default() -> Self {
        Self {
            perimeter_index: 0,
            z_elevation_mm: 0.0,
            layer_thickness_mm: 0.0,
            flow_multiplier: 1.0,
        }
    }
}

/// Generates collision-free Z-monotonic brick-layer pass specifications for layer `layer_idx`
/// out of `total_layers`, given nominal layer height `h_mm` and wall overhang slant `slant_rad`.
///
/// NOTE (wall_solid_bond): the production wall loop consumes only
/// `flow_multiplier` from this schedule. The z/h stagger is applied by
/// `BrickStackPerimeterPass` as a lower-seam straddle (odd courses land on
/// the course below and never exceed their layer plane, fault 0x301); the
/// absolute elevations below are the schedule's standalone spec, kept
/// covered by its own unit tests.
pub fn plan_interlocking_brick_layer<const MAX_PERIMS: usize>(
    layer_idx: u32,
    total_layers: u32,
    h_mm: f32,
    slant_rad: f32,
    num_perimeters: usize,
    out_schedule: &mut [BrickPassSpec; MAX_PERIMS],
) -> usize {
    let n = num_perimeters.min(MAX_PERIMS);
    let base_z = ((layer_idx + 1) as f32) * h_mm;
    // Slant-angle interstitial void compensation: +5% base + up to 6% on sloped walls
    let slant_sin = slant_rad.abs().min(1.0);
    let brick_flow_boost = 1.05_f32 + 0.06_f32 * slant_sin;
    let mut count = 0;

    // Pass Group 1: Even perimeters (0 = outer wall, 2, 4...) printed FIRST at lower Z = base_z
    for p in (0..n).step_by(2) {
        out_schedule[count] = BrickPassSpec {
            perimeter_index: p as u8,
            z_elevation_mm: base_z,
            layer_thickness_mm: h_mm,
            flow_multiplier: 1.0_f32, // Keep outer wall (p=0) at exact 1.0x flow for surface finish
        };
        count += 1;
    }

    // Pass Group 2: Odd perimeters (1, 3...) printed SECOND at elevated Z = base_z + 0.5*h
    // - On total_layers <= 1: single-layer print, keep unshifted base_z and nominal thickness
    // - On layer 0 (first layer): extrude at z = 1.5*h with 1.5*h thickness
    // - On final layer (top cap): extrude at z = total_layers * h with 0.5*h thickness to level top surface
    for p in (1..n).step_by(2) {
        let (z_odd, h_odd, flow_mult) = if total_layers <= 1 {
            (base_z, h_mm, 1.0_f32)
        } else if layer_idx == 0 {
            (1.5_f32 * h_mm, 1.5_f32 * h_mm, brick_flow_boost)
        } else if layer_idx + 1 == total_layers {
            (base_z, 0.5_f32 * h_mm, 1.02_f32)
        } else {
            (base_z + 0.5_f32 * h_mm, h_mm, brick_flow_boost)
        };
        out_schedule[count] = BrickPassSpec {
            perimeter_index: p as u8,
            z_elevation_mm: z_odd,
            layer_thickness_mm: h_odd,
            flow_multiplier: flow_mult,
        };
        count += 1;
    }

    count
}
