//! Z-Wave overhang continuity, half-layer brick compensation, and horizon validation.
//!
//! Foundation for `docs/development/TODO_MASTER_750.md` items [126]–[128]:
//! - [126] `is_zwave_overhang`: wave-based overhang classification that tracks
//!   Z-gradient continuity — the face normal must stay past the critical
//!   threshold on two consecutive layers (discrete continuity: both samples
//!   below threshold, so `dnz/dz` never crosses back above it in between).
//!   Threshold is reused from `overhang_support` (no duplicated constant).
//! - [127] `plan_half_layer_compensation`: pure gap math for the
//!   `HalfLayerBrickPass` executor that runs after all full layers complete:
//!   splits a remaining partial gap into whole `h` courses plus at most one
//!   `0.5h` course (unfinished-top-layer compensation).
//! - [128] `ZWaveSafetyViolation` + validators: cross-reference a brick-layer
//!   schedule (`BrickPassSpec`) and any XY travel point against the safety
//!   gatekeeper's `printed_z_horizon_mm` snapshot before emission. Grid shape
//!   (`220 x 220`, 1 mm cells, `min(219)` clamp) and the `0.05` mm collision
//!   margin mirror `vectra-safety/src/gatekeeper.rs` (`verify_segment`
//!   `0x101` bounds, `0x301` cone check); they are cited there, not
//!   re-derived here.
//!
//! All functions are pure (horizon is passed in as a snapshot) so the
//! pipeline's slice output is unchanged by this module.

extern crate alloc;

use crate::overhang_support::CRITICAL_OVERHANG_NZ_THRESHOLD;
use crate::tessera_vfa_and_brick::BrickPassSpec;

/// Width of the safety horizon heightfield in cells (1 mm cells over 220 mm).
/// Mirrors `DeterministicSafetyGatekeeper::printed_z_horizon_mm: [[f32; 220]; 220]`.
pub const HORIZON_CELLS: usize = 220;

/// Collision margin (mm) above the recorded horizon before a point counts as
/// intersecting printed structure. Mirrors the `+ 0.05` in the gatekeeper's
/// `0x301` nozzle-cone rejection (`gatekeeper.rs`).
pub const HORIZON_COLLISION_MARGIN_MM: f32 = 0.05;

/// Tolerance (mm) for comparing two brick-course elevations that the schedule
/// generator assigned from the same `base_z` value.
pub const BRICK_Z_EQUALITY_TOL_MM: f32 = 1e-6;

/// Safety violations detectable before a brick-layer pass is emitted
/// (TODO_MASTER_750 [128]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ZWaveSafetyViolation {
    /// One perimeter's elevation changes mid-pass within a single layer's
    /// schedule (the Z-monotonic brick schedule requires one elevation per
    /// perimeter per layer).
    ZMidPrintChange {
        perimeter_index: u8,
        first_z_mm: f32,
        second_z_mm: f32,
    },
    /// An XY travel point at `z_mm` would intersect already-printed structure
    /// (`horizon_z_mm` recorded in that 1 mm cell).
    XYPotentialCollision {
        x_mm: f32,
        y_mm: f32,
        z_mm: f32,
        horizon_z_mm: f32,
    },
    /// The candidate point itself is unusable: non-finite coordinate or
    /// outside the 220 mm build envelope (mirrors the gatekeeper `0x101`
    /// bounds, reported here as an inconsistency rather than a rejection).
    ZHeightInconsistency { reason: &'static str },
}

/// [126] Wave-based overhang classification with Z-gradient continuity.
///
/// Returns `true` only when the face normal stays past the critical downward
/// threshold on two consecutive layers (`nz_prev` and `nz_curr` both below
/// `CRITICAL_OVERHANG_NZ_THRESHOLD`). A single-layer dip that recovers above
/// the threshold is a surface ripple, not a tracked Z-wave; persistence
/// across one full layer step is the discrete form of Z-gradient continuity.
/// Non-finite inputs are never an overhang (FW-04: NaN fails every
/// comparison, so it must be rejected explicitly, not passed through).
#[inline]
pub fn is_zwave_overhang(nz_prev: f32, nz_curr: f32) -> bool {
    nz_prev.is_finite()
        && nz_curr.is_finite()
        && nz_prev < CRITICAL_OVERHANG_NZ_THRESHOLD
        && nz_curr < CRITICAL_OVERHANG_NZ_THRESHOLD
}

/// [127] Half-layer brick compensation for a remaining partial gap.
///
/// Splits `gap_mm` (unfinished top-layer or partial `0.5` fulfillment
/// remainder) into `full_courses` whole-`h` courses plus at most one `0.5h`
/// course: `remainder = gap - full*h`; the half course is poured iff
/// `remainder >= 0.5h` (up to `1e-9` float slack). `compensated_height_mm`
/// is exactly what the executor must extrude (`full*h + half*0.5h <= gap`).
/// Degenerate inputs (non-finite/non-positive `layer_height_mm`, negative or
/// non-finite `gap_mm`) yield zero courses — mirroring the SLC-04 guard in
/// `OverhangSupportPass::run_pass`, which spawns nothing on such inputs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HalfLayerBrickCompensation {
    pub full_courses: u32,
    pub half_course: bool,
    pub compensated_height_mm: f64,
}

pub fn plan_half_layer_compensation(
    layer_height_mm: f64,
    gap_mm: f64,
) -> HalfLayerBrickCompensation {
    if !layer_height_mm.is_finite()
        || !gap_mm.is_finite()
        || layer_height_mm <= 0.0
        || gap_mm < 0.0
    {
        return HalfLayerBrickCompensation {
            full_courses: 0,
            half_course: false,
            compensated_height_mm: 0.0,
        };
    }
    // `f64::floor` does not exist in this crate's `no_std`-style float
    // environment (hand-rolled `vectra-core::math` only provides `floor_f32`);
    // for non-negative finite `q`, `as u32` truncates toward zero, i.e. it is
    // already the floor up to one ULP of float error in `q` itself, which the
    // single-step corrections below absorb. The `u32::MAX` arm saturates
    // instead of overflowing on absurd inputs (no panic path).
    let q = gap_mm / layer_height_mm;
    let full_courses: u32 = if q >= u32::MAX as f64 {
        u32::MAX
    } else {
        let t = q as u32;
        if (t as f64 + 1.0) * layer_height_mm <= gap_mm {
            t + 1
        } else if t > 0 && (t as f64) * layer_height_mm > gap_mm {
            t - 1
        } else {
            t
        }
    };
    let remainder = gap_mm - full_courses as f64 * layer_height_mm;
    let half_course = remainder >= 0.5 * layer_height_mm - 1e-9;
    let compensated_height_mm =
        full_courses as f64 * layer_height_mm + if half_course { 0.5 * layer_height_mm } else { 0.0 };
    HalfLayerBrickCompensation {
        full_courses,
        half_course,
        compensated_height_mm,
    }
}

/// [128] Validates that no perimeter changes elevation mid-pass within one
/// layer's brick schedule: every `BrickPassSpec` sharing a `perimeter_index`
/// must carry the same `z_elevation_mm` (within `BRICK_Z_EQUALITY_TOL_MM`).
/// The generator (`plan_interlocking_brick_layer`) assigns one `base_z` per
/// pass group, so a compliant schedule always passes; a mid-print Z change
/// (e.g. a merged schedule from two layers) is reported with both elevations.
pub fn validate_brick_schedule_no_midprint_z_change(
    schedule: &[BrickPassSpec],
) -> Result<(), ZWaveSafetyViolation> {
    let mut first_z: [Option<f32>; 256] = [None; 256];
    for spec in schedule {
        let idx = spec.perimeter_index as usize;
        if let Some(seen) = first_z[idx] {
            if (spec.z_elevation_mm - seen).abs() > BRICK_Z_EQUALITY_TOL_MM {
                return Err(ZWaveSafetyViolation::ZMidPrintChange {
                    perimeter_index: spec.perimeter_index,
                    first_z_mm: seen,
                    second_z_mm: spec.z_elevation_mm,
                });
            }
        } else {
            first_z[idx] = Some(spec.z_elevation_mm);
        }
    }
    Ok(())
}

/// [128] Cross-references one XY travel point at `z_mm` against the printed-Z
/// horizon snapshot: out-of-envelope or non-finite input is a
/// `ZHeightInconsistency`; a horizon cell recording structure more than
/// `HORIZON_COLLISION_MARGIN_MM` above the point is an `XYPotentialCollision`.
/// Cell lookup (`x as usize`, clamped with `min(219)`) mirrors the
/// gatekeeper's 1 mm rasterization.
pub fn validate_point_against_horizon(
    x_mm: f32,
    y_mm: f32,
    z_mm: f32,
    horizon: &[[f32; HORIZON_CELLS]; HORIZON_CELLS],
) -> Result<(), ZWaveSafetyViolation> {
    if !x_mm.is_finite() || !y_mm.is_finite() || !z_mm.is_finite() {
        return Err(ZWaveSafetyViolation::ZHeightInconsistency {
            reason: "non-finite travel point",
        });
    }
    if x_mm < 0.0
        || y_mm < 0.0
        || z_mm < 0.0
        || x_mm > HORIZON_CELLS as f32
        || y_mm > HORIZON_CELLS as f32
        || z_mm > HORIZON_CELLS as f32
    {
        return Err(ZWaveSafetyViolation::ZHeightInconsistency {
            reason: "travel point outside 220mm envelope",
        });
    }
    let gx = (x_mm as usize).min(HORIZON_CELLS - 1);
    let gy = (y_mm as usize).min(HORIZON_CELLS - 1);
    let horizon_z_mm = horizon[gx][gy];
    if horizon_z_mm > z_mm + HORIZON_COLLISION_MARGIN_MM {
        return Err(ZWaveSafetyViolation::XYPotentialCollision {
            x_mm,
            y_mm,
            z_mm,
            horizon_z_mm,
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tessera_vfa_and_brick::plan_interlocking_brick_layer;

    #[test]
    fn zwave_fires_only_on_two_consecutive_sub_threshold_layers() {
        assert!(is_zwave_overhang(-0.9, -0.8));
        assert!(!is_zwave_overhang(-0.9, -0.5));
        assert!(!is_zwave_overhang(-0.5, -0.9));
        assert!(!is_zwave_overhang(-0.5, -0.5));
    }

    #[test]
    fn zwave_rejects_edge_and_non_finite_inputs() {
        assert!(!is_zwave_overhang(
            CRITICAL_OVERHANG_NZ_THRESHOLD,
            CRITICAL_OVERHANG_NZ_THRESHOLD - 0.1
        ));
        assert!(!is_zwave_overhang(f32::NAN, -0.9));
        assert!(!is_zwave_overhang(-0.9, f32::INFINITY));
    }

    #[test]
    fn half_layer_exact_multiples_need_no_half_course() {
        let c = plan_half_layer_compensation(0.2, 0.4);
        assert_eq!(c.full_courses, 2);
        assert!(!c.half_course);
        assert!((c.compensated_height_mm - 0.4).abs() < 1e-9);
    }

    #[test]
    fn half_layer_partial_gap_pours_one_half_course() {
        let c = plan_half_layer_compensation(0.2, 0.5);
        assert_eq!(c.full_courses, 2);
        assert!(c.half_course);
        assert!((c.compensated_height_mm - 0.5).abs() < 1e-9);
    }

    #[test]
    fn half_layer_unfinished_top_below_one_layer() {
        let c = plan_half_layer_compensation(0.2, 0.1);
        assert_eq!(c.full_courses, 0);
        assert!(c.half_course);
        assert!((c.compensated_height_mm - 0.1).abs() < 1e-9);
    }

    #[test]
    fn half_layer_degenerate_inputs_compensate_nothing() {
        for (h, gap) in [
            (0.0, 0.4),
            (-0.2, 0.4),
            (f64::NAN, 0.4),
            (0.2, -0.1),
            (0.2, f64::NAN),
        ] {
            let c = plan_half_layer_compensation(h, gap);
            assert_eq!(c.full_courses, 0);
            assert!(!c.half_course);
            assert_eq!(c.compensated_height_mm, 0.0);
        }
    }

    #[test]
    fn generated_brick_schedule_has_no_midprint_z_change() {
        let mut sched = [BrickPassSpec::default(); 8];
        let n = plan_interlocking_brick_layer(3, 10, 0.2, 0.1, 4, &mut sched);
        assert!(n > 0);
        assert!(validate_brick_schedule_no_midprint_z_change(&sched[..n]).is_ok());
        assert!(validate_brick_schedule_no_midprint_z_change(&[]).is_ok());
    }

    #[test]
    fn merged_two_layer_schedule_flags_z_mid_print_change() {
        let mut layer_a = [BrickPassSpec::default(); 4];
        let mut layer_b = [BrickPassSpec::default(); 4];
        let n1 = plan_interlocking_brick_layer(3, 10, 0.2, 0.0, 2, &mut layer_a);
        let n2 = plan_interlocking_brick_layer(4, 10, 0.2, 0.0, 2, &mut layer_b);
        assert!(n1 > 0 && n2 > 0);
        let mut merged = [BrickPassSpec::default(); 8];
        merged[..n1].copy_from_slice(&layer_a[..n1]);
        merged[n1..n1 + n2].copy_from_slice(&layer_b[..n2]);
        match validate_brick_schedule_no_midprint_z_change(&merged[..n1 + n2]) {
            Err(ZWaveSafetyViolation::ZMidPrintChange {
                perimeter_index,
                first_z_mm,
                second_z_mm,
            }) => {
                assert!((first_z_mm - second_z_mm).abs() > BRICK_Z_EQUALITY_TOL_MM);
                assert!(perimeter_index < 8);
            }
            other => panic!("expected ZMidPrintChange, got {other:?}"),
        }
    }

    #[test]
    fn horizon_validator_accepts_clear_air_and_boundary() {
        let horizon = [[0.0f32; HORIZON_CELLS]; HORIZON_CELLS];
        assert!(validate_point_against_horizon(10.0, 10.0, 0.2, &horizon).is_ok());
        let mut at_margin = [[0.0f32; HORIZON_CELLS]; HORIZON_CELLS];
        at_margin[10][10] = 0.2 + HORIZON_COLLISION_MARGIN_MM;
        assert!(validate_point_against_horizon(10.4, 10.7, 0.2, &at_margin).is_ok());
    }

    #[test]
    fn horizon_validator_flags_collision_with_recorded_z() {
        let mut horizon = [[0.0f32; HORIZON_CELLS]; HORIZON_CELLS];
        horizon[10][10] = 5.0;
        match validate_point_against_horizon(10.2, 10.9, 0.2, &horizon) {
            Err(ZWaveSafetyViolation::XYPotentialCollision {
                horizon_z_mm, ..
            }) => assert_eq!(horizon_z_mm, 5.0),
            other => panic!("expected XYPotentialCollision, got {other:?}"),
        }
    }

    #[test]
    fn horizon_validator_flags_inconsistent_points() {
        let horizon = [[0.0f32; HORIZON_CELLS]; HORIZON_CELLS];
        assert!(matches!(
            validate_point_against_horizon(f32::NAN, 10.0, 0.2, &horizon),
            Err(ZWaveSafetyViolation::ZHeightInconsistency { .. })
        ));
        assert!(matches!(
            validate_point_against_horizon(300.0, 10.0, 0.2, &horizon),
            Err(ZWaveSafetyViolation::ZHeightInconsistency { .. })
        ));
        assert!(matches!(
            validate_point_against_horizon(10.0, 10.0, -1.0, &horizon),
            Err(ZWaveSafetyViolation::ZHeightInconsistency { .. })
        ));
    }
}
