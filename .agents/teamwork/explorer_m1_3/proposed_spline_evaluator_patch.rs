//! Proposed Extensions to `crates/vectra-motion/src/spline_evaluator.rs`
//! for 3D Trajectory Tick Evaluation with Bed Mesh Compensation.

use crate::bed_mesh::BedMeshGrid;
use crate::proactive_controller::{TrajectoryTick, Vec2i64, FULL_WINDOW};
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

/// 3D Cartesian Nanostep Trajectory Tick ($1\text{ nm}$ resolution)
/// including bicubic Hermite bed mesh topography compensation with $Z_{\text{fade}}$ attenuation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TrajectoryTick3D {
    /// CoreXY planar coordinate in nanometers.
    pub pos_nm: Vec2i64,
    /// Compensated Z coordinate in nanometers.
    pub z_nm: i64,
    /// Commanded cumulative extruder position in nanometers.
    pub extruder_pos_nm: i64,
}

impl TrajectoryTick3D {
    /// Extracts planar CoreXY `TrajectoryTick` for the kinodynamic solver.
    #[inline(always)]
    pub fn to_planar_tick(self) -> TrajectoryTick {
        TrajectoryTick {
            pos_nm: self.pos_nm,
            extruder_pos_nm: self.extruder_pos_nm,
        }
    }
}

/// Standalone helper evaluating `VectraIrQuinticSplinePacket` at tick index `tick_idx`
/// with both cubic flow polynomial integration and bicubic Hermite bed mesh Z compensation.
#[inline(always)]
pub fn eval_spline_tick_3d_with_bed_mesh<const N: usize>(
    pkt: &VectraIrQuinticSplinePacket,
    tick_idx: u32,
    start_e_mm: f32,
    mesh: &BedMeshGrid<N>,
) -> TrajectoryTick3D {
    let denom = pkt.duration_ticks.max(1) as f32;
    let u = (tick_idx as f32 / denom).clamp(0.0, 1.0);
    let pos_mm = pkt.eval_position(u);

    let a = &pkt.area_poly;
    let has_cubic = a[1].abs() > 1e-6 || a[2].abs() > 1e-6 || a[3].abs() > 1e-6;

    let ext_mm = if has_cubic {
        let u2 = u * u;
        let u3 = u2 * u;
        let u4 = u2 * u2;
        let int_u = a[0] * u + 0.5 * a[1] * u2 + (1.0 / 3.0) * a[2] * u3 + 0.25 * a[3] * u4;
        let int_1 = a[0] + 0.5 * a[1] + (1.0 / 3.0) * a[2] + 0.25 * a[3];

        if int_1.abs() > 1e-9 {
            let eta = (int_u / int_1).clamp(0.0, 1.0);
            start_e_mm + eta * (pkt.target_extruder_mm - start_e_mm)
        } else {
            start_e_mm + u * (pkt.target_extruder_mm - start_e_mm)
        }
    } else {
        start_e_mm + u * (pkt.target_extruder_mm - start_e_mm)
    };

    let compensated_z_nm = mesh.apply_to_z_nm(pos_mm[0], pos_mm[1], pos_mm[2]);

    TrajectoryTick3D {
        pos_nm: Vec2i64::new(
            (pos_mm[0] as f64 * 1_000_000.0) as i64,
            (pos_mm[1] as f64 * 1_000_000.0) as i64,
        ),
        z_nm: compensated_z_nm,
        extruder_pos_nm: (ext_mm as f64 * 1_000_000.0) as i64,
    }
}
