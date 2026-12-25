//! Perimeter-infill anchoring (`infill_anchoring.rs`).
//!
//! Infill is clipped to the innermost wall's boundary, so an infill line ends
//! exactly where the wall begins. Two beads that only touch at an edge weld to
//! nothing: under thermal contraction the shell can peel away from the lattice
//! and the part loses the stiffness the infill was there to provide.
//!
//! Extending each open infill line a fraction of an extrusion width *into* the
//! wall gives the two beads a shared volume to fuse. The overlap is deliberately
//! small -- a quarter of the wall width, about 0.1 mm on a 0.42 mm line --
//! because an infill line that reaches the outer wall prints through it and
//! shows up as a bulge on the surface.

use crate::ecs_world::ExtrusionBeadComponent;
pub use crate::solid_layers::{
    unsupported_run_violations, ContourParityClassifier, LayerParityClassifier,
};
use vectra_core::math::sqrt_f64;

/// Fraction of the wall width that an infill line overlaps into the wall.
pub const ANCHOR_OVERLAP_FRACTION: f64 = 0.38;

/// Roles that are clipped to the wall boundary and therefore need anchoring.
///
/// Perimeter loops are excluded on purpose: they are the wall, and extending
/// them would push them into each other. Closed loops are excluded too -- they
/// have no free end to extend.
pub fn is_anchorable(role: &str, is_closed_loop: bool) -> bool {
    !is_closed_loop && (role.starts_with("Infill::") || role.starts_with("Skin::"))
}

/// Extend both ends of every anchorable bead by up to `overlap_mm`.
///
/// The extension is clamped to half of the adjoining segment, so a very short
/// line cannot be folded back on itself, and a bead whose end segment is
/// degenerate is left alone. Returns the number of endpoints that moved.
pub fn anchor_infill_ends(beads: &mut [ExtrusionBeadComponent], overlap_mm: f64) -> usize {
    let mut empty = crate::ecs_world::UniformBeadStyleTable::default();
    anchor_infill_ends_styled(beads, overlap_mm, &mut empty)
}

pub(crate) fn anchor_infill_ends_styled(
    beads: &mut [ExtrusionBeadComponent],
    overlap_mm: f64,
    styles: &mut crate::ecs_world::UniformBeadStyleTable,
) -> usize {
    if overlap_mm <= 0.0 {
        return 0;
    }
    let mut moved = 0usize;

    for bead in beads.iter_mut() {
        if !is_anchorable(bead.role_tag, bead.is_closed_loop) || bead.vertices.len() < 2 {
            continue;
        }

        let n = bead.vertices.len();
        let [sx0, sy0] = bead.vertices.xy_styled(0, styles);
        let [sx1, sy1] = bead.vertices.xy_styled(1, styles);
        let [ex0, ey0] = bead.vertices.xy_styled(n - 2, styles);
        let [ex1, ey1] = bead.vertices.xy_styled(n - 1, styles);

        let start_len = sqrt_f64((sx1 - sx0) * (sx1 - sx0) + (sy1 - sy0) * (sy1 - sy0));
        if start_len > 1e-6 {
            let step = overlap_mm.min(start_len * 0.5);
            bead.vertices.set_xy_styled(
                0,
                sx0 - (sx1 - sx0) / start_len * step,
                sy0 - (sy1 - sy0) / start_len * step,
                styles,
            );
            moved += 1;
        }

        let end_len = sqrt_f64((ex1 - ex0) * (ex1 - ex0) + (ey1 - ey0) * (ey1 - ey0));
        if end_len > 1e-6 {
            let step = overlap_mm.min(end_len * 0.5);
            bead.vertices.set_xy_styled(
                n - 1,
                ex1 + (ex1 - ex0) / end_len * step,
                ey1 + (ey1 - ey0) / end_len * step,
                styles,
            );
            moved += 1;
        }
    }

    moved
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ecs_world::BeadVertex;
    use alloc::vec;

    fn bead(role: &'static str, points: &[(f64, f64)], closed: bool) -> ExtrusionBeadComponent {
        ExtrusionBeadComponent {
            vertices: points
                .iter()
                .map(|&(x, y)| BeadVertex {
                    x,
                    y,
                    z: 0.2,
                    width_mm: 0.42,
                    height_mm: 0.2,
                })
                .collect(),
            is_closed_loop: closed,
            role_tag: role,
        }
    }

    #[test]
    fn extends_both_ends_of_an_infill_line() {
        let mut beads = vec![bead("Infill::Grid", &[(10.0, 5.0), (20.0, 5.0)], false)];
        let moved = anchor_infill_ends(&mut beads, 0.1);
        assert_eq!(moved, 2);
        assert!((beads[0].vertices[0].x - 9.9).abs() < 1e-9);
        assert!((beads[0].vertices[1].x - 20.1).abs() < 1e-9);
        assert!((beads[0].vertices[0].y - 5.0).abs() < 1e-9);
    }

    #[test]
    fn extends_along_the_end_segments_of_a_long_skin_line() {
        // A skin line is one straight run here, but the extension follows the
        // segment it is attached to rather than the overall direction.
        let mut beads = vec![bead(
            "Skin::SolidTop",
            &[(0.0, 0.0), (5.0, 5.0), (10.0, 5.0)],
            false,
        )];
        anchor_infill_ends(&mut beads, 0.2);
        let first = &beads[0].vertices[0];
        let last = &beads[0].vertices[2];
        assert!(
            first.x < 0.0 && first.y < 0.0,
            "start extends back along 45 deg"
        );
        assert!((last.x - 10.2).abs() < 1e-9 && (last.y - 5.0).abs() < 1e-9);
    }

    #[test]
    fn leaves_perimeters_and_closed_loops_alone() {
        let mut beads = vec![
            bead("Perimeter::Outer", &[(0.0, 0.0), (10.0, 0.0)], false),
            bead("Infill::Grid", &[(0.0, 0.0), (10.0, 0.0)], true),
        ];
        assert_eq!(anchor_infill_ends(&mut beads, 0.2), 0);
        assert_eq!(beads[0].vertices[0].x, 0.0);
        assert_eq!(beads[1].vertices[0].x, 0.0);
    }

    #[test]
    fn a_short_line_cannot_be_folded_back_on_itself() {
        // 0.1 mm long line with a 0.2 mm overlap: each end moves 0.05 mm, so the
        // line stretches to 0.2 mm instead of inverting.
        let mut beads = vec![bead("Infill::Grid", &[(0.0, 0.0), (0.1, 0.0)], false)];
        anchor_infill_ends(&mut beads, 0.2);
        let (x0, x1) = (beads[0].vertices[0].x, beads[0].vertices[1].x);
        assert!(
            x1 > x0,
            "the line must keep its direction, got {} -> {}",
            x0,
            x1
        );
        assert!((x1 - x0 - 0.2).abs() < 1e-9);
    }

    #[test]
    fn a_degenerate_end_segment_is_left_alone() {
        let mut beads = vec![bead("Infill::Grid", &[(0.0, 0.0), (0.0, 0.0)], false)];
        assert_eq!(anchor_infill_ends(&mut beads, 0.2), 0);
    }

    #[test]
    fn zero_overlap_is_a_no_op() {
        let mut beads = vec![bead("Infill::Grid", &[(0.0, 0.0), (10.0, 0.0)], false)];
        assert_eq!(anchor_infill_ends(&mut beads, 0.0), 0);
        assert_eq!(beads[0].vertices[0].x, 0.0);
    }
}
