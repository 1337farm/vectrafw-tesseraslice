//! Layer-midpoint audit: does any *model* extrusion land in a void or outside the hull?
//!
//! This is the measurement behind BROKEN-005 ("random extrusion lines stick out of the
//! model"). It slices the raw mesh at each layer's Z, builds the cross-section contours
//! independently of the pipeline's wall classification, and tests every bead segment
//! midpoint against even-odd parity: odd depth = solid, even depth = void, and "outside
//! every depth-0 contour" = outside the part.
//!
//! Off-part roles (support, bridge, adhesion skirt/brim/raft, fins, aero, purge) are
//! generated around the part or across voids by design. The flag comes from the same
//! predicate as `pipeline.rs`'s generating-pass veto and the 3D audit's `is_model_role`
//! (`tessera_slicer::stray_veto::role_prints_off_part_by_design`), so those beads are
//! reported separately and never counted as defects. `Bridge::` spans voids by design:
//! a bridging strand crosses air between two solid anchors, so its midpoint can sit in a
//! hole.
//!
//! Used by `examples/audit_layer.rs` (CLI, `all` walks every layer) and by the regression
//! test at the bottom of this file.

use std::collections::BTreeMap;

use tessera_slicer::mesh_slicer::{
    stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon,
};
use tessera_slicer::polygon_clipper::{min_dist_sq_to_polygon_boundary, point_in_polygon_vertices};

/// True when a role prints off-part by design or spans a void (support, bridge,
/// adhesion skirt/brim/raft, fins, aero, purge). One predicate for every gate: this
/// delegates to `stray_veto::role_prints_off_part_by_design`, which the generating-pass
/// veto and the 3D audit use too.
pub fn is_off_part_role(role: &str) -> bool {
    tessera_slicer::stray_veto::role_prints_off_part_by_design(role)
}

/// Aggregate result of auditing one or more layers.
#[derive(Debug, Default, Clone)]
pub struct LayerAuditSummary {
    pub layers_audited: usize,
    /// Midpoint in a void (even contour depth), by role tag.
    pub in_void: BTreeMap<&'static str, usize>,
    /// Midpoint inside no depth-0 contour, by role tag.
    pub outside_hull: BTreeMap<&'static str, usize>,
    /// Up to 20 human-readable first offenders (`layer …: role midpoint (x,y) depth=…`).
    pub examples: Vec<String>,
}

impl LayerAuditSummary {
    /// Totals restricted to model roles — the only ones that count as defects.
    pub fn model_totals(&self) -> (usize, usize) {
        let sum = |m: &BTreeMap<&'static str, usize>| -> usize {
            m.iter()
                .filter(|(role, _)| !is_off_part_role(role))
                .map(|(_, n)| *n)
                .sum()
        };
        (sum(&self.in_void), sum(&self.outside_hull))
    }

    /// Merges another layer's result into this summary.
    pub fn absorb(&mut self, other: LayerAuditSummary) {
        self.layers_audited += other.layers_audited;
        for (role, n) in other.in_void {
            *self.in_void.entry(role).or_default() += n;
        }
        for (role, n) in other.outside_hull {
            *self.outside_hull.entry(role).or_default() += n;
        }
        for e in other.examples {
            if self.examples.len() < 20 {
                self.examples.push(e);
            }
        }
    }
}

/// Audits `stl_bytes` at one layer (`Some(n)`) or every layer (`None`).
///
/// Sets `VECTRA_FULL_LAYER_BEADS` so the slice report carries every layer's beads
/// instead of the bounded 16-layer sample.
pub fn audit_stl(
    stl_bytes: &[u8],
    intent: &str,
    only_layer: Option<u32>,
) -> Result<LayerAuditSummary, &'static str> {
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let report = crate::run_stl_to_vectra_ir_slice_job(stl_bytes, intent)?;
    let (mut triangles, _) = crate::ingest_and_autocenter_mesh(stl_bytes)?;
    triangles.sort_unstable_by_key(|t| t.z_min_um());

    let mut horizon = ActiveSweepPlaneHorizon::new();
    let mut summary = LayerAuditSummary::default();

    for layer in &report.layer_beads {
        if let Some(want) = only_layer {
            if layer.layer_index != want {
                continue;
            }
        }
        let contours = stitch_segments_topological_fixed_point(
            &horizon.advance_and_slice(&triangles, layer.z_mm),
        );
        let mut audited = audit_one_layer(layer, &contours);
        audited.layers_audited = 1;
        summary.absorb(audited);
    }

    if summary.layers_audited == 0 {
        return Err("requested layer not present in the slice report");
    }
    Ok(summary)
}

/// Per-layer check. `contours` are the independently sliced cross-sections.
pub fn audit_one_layer(
    layer: &tessera_export::LayerBeads,
    contours: &[tessera_slicer::mesh_slicer::PolygonContour2D],
) -> LayerAuditSummary {
    // Depth-0 contours are the outermost outline of every island. A midpoint is
    // "outside the hull" only if it is inside NO depth-0 contour; testing against
    // the single largest contour gives false positives on multi-island models.
    let outer_contours: Vec<_> = (0..contours.len())
        .filter(|&i| {
            contours
                .iter()
                .enumerate()
                .filter(|(j, other)| {
                    *j != i
                        && contours[i]
                            .vertices
                            .iter()
                            .all(|v| point_in_polygon_vertices(v[0], v[1], &other.vertices))
                })
                .count()
                == 0
        })
        .map(|i| &contours[i])
        .collect();

    let mut summary = LayerAuditSummary::default();

    for bead in &layer.beads {
        let n = bead.vertices.len();
        if n < 2 {
            continue;
        }
        let seg_count = if bead.is_closed_loop { n } else { n - 1 };
        for i in 0..seg_count {
            let a = bead.vertices.xy(i);
            let b = bead.vertices.xy(if i + 1 == n { 0 } else { i + 1 });
            let (mx, my) = (0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]));

            // Parity is undefined on a contour boundary: ignore those midpoints.
            let boundary_dist_sq = contours
                .iter()
                .map(|c| min_dist_sq_to_polygon_boundary(mx, my, &c.vertices))
                .fold(f64::MAX, f64::min);
            if boundary_dist_sq < 0.05 * 0.05 {
                continue;
            }

            let depth = contours
                .iter()
                .filter(|c| point_in_polygon_vertices(mx, my, &c.vertices))
                .count();
            let in_void = depth % 2 == 0;
            let outside_hull = !outer_contours
                .iter()
                .any(|c| point_in_polygon_vertices(mx, my, &c.vertices));

            if in_void {
                *summary.in_void.entry(bead.role_tag).or_default() += 1;
            }
            if outside_hull {
                *summary.outside_hull.entry(bead.role_tag).or_default() += 1;
            }
            if (in_void || outside_hull) && summary.examples.len() < 20 {
                push_layer_audit_example(
                    &mut summary.examples,
                    layer.layer_index,
                    layer.z_mm,
                    bead.role_tag,
                    mx,
                    my,
                    depth,
                );
            }
        }
    }

    summary
}

fn push_layer_audit_example(
    examples: &mut Vec<String>,
    layer_index: u32,
    z_mm: f64,
    role_tag: &str,
    mx: f64,
    my: f64,
    depth: usize,
) {
    examples.push(format!(
        "layer {} z={:.3}: {} midpoint ({:.2},{:.2}) depth={}",
        layer_index, z_mm, role_tag, mx, my, depth
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn fixture(rel: &str) -> Vec<u8> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures")
            .join(rel);
        std::fs::read(&path).unwrap_or_else(|e| panic!("fixture {path:?}: {e}"))
    }

    /// BROKEN-005 gate: no model-role extrusion midpoint may sit in a void or outside
    /// the hull. The cube is used because it slices in a second; the audit itself is
    /// model-independent (it rebuilds the cross-sections from the mesh).
    #[test]
    fn cube_has_no_model_midpoints_in_void_or_outside_hull() {
        let summary = audit_stl(
            &fixture("calibration_cube.stl"),
            "fast prototype, structural",
            None,
        )
        .expect("slice + audit");
        assert!(
            summary.layers_audited > 10,
            "expected every layer, got {}",
            summary.layers_audited
        );
        let (in_void, outside) = summary.model_totals();
        assert_eq!(
            (in_void, outside),
            (0, 0),
            "model-role midpoints in void={in_void} outside hull={outside}; first offenders: {:?}",
            summary.examples
        );
    }

    /// Bridge strands span voids by design; the audit must report them but never count
    /// them as model defects. The overhang fixture is the small regression case (bar +
    /// deck slab: the overlapping solids make bridge midpoints depth-2 by parity).
    #[test]
    fn bridge_lines_spanning_voids_are_not_model_defects() {
        for role in [
            "Bridge::Line",
            "Support::OrganicTree",
            "Adhesion::Skirt",
            "Adhesion::Brim",
            "Adhesion::Raft",
            "Fin::AntiWarpMouseEar",
            "Aero::Windbreak",
            "Purge::FrontStrip",
            "Raft::Base",
        ] {
            assert!(is_off_part_role(role), "{role} must be off-part");
        }
        for role in [
            "Perimeter::Outer",
            "Perimeter::HoleOuter",
            "Infill::Sparse",
            "Infill::Gyroid",
            "Skin::SolidBottom",
            "Skin::SolidTop",
            "Skin::TopSurface",
            "Ironing::Pass",
        ] {
            assert!(!is_off_part_role(role), "{role} must stay a model role");
        }
        let summary = audit_stl(
            &fixture("generated/overhang_test.stl"),
            "supportless, fast prototype, structural",
            None,
        )
        .expect("slice + audit");
        let (in_void, outside) = summary.model_totals();
        assert_eq!(
            (in_void, outside),
            (0, 0),
            "model-role midpoints in void={in_void} outside hull={outside}; first offenders: {:?}",
            summary.examples
        );
    }

    /// Single-layer mode must agree with the all-layers pass for that layer.
    #[test]
    fn single_layer_audit_is_a_subset_of_the_full_pass() {
        let bytes = fixture("calibration_cube.stl");
        let full = audit_stl(&bytes, "fast prototype, structural", None).expect("full audit");
        let one = audit_stl(&bytes, "fast prototype, structural", Some(5)).expect("layer audit");
        assert_eq!(one.layers_audited, 1);
        let (one_void, one_outside) = one.model_totals();
        let (full_void, full_outside) = full.model_totals();
        assert!(one_void <= full_void && one_outside <= full_outside);
    }
}
