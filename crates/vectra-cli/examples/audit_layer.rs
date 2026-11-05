//! Independent layer audit: slices the raw mesh at the requested layer's Z and
//! checks every extrusion-bead midpoint against the cross-section parity.
//!
//! A point inside an odd number of contours is solid; even is void. This does not
//! depend on the pipeline's wall classification, so it catches toolpaths in letter
//! voids or outside the hull.
//!
//! Usage: cargo run -p vectra-cli --example audit_layer -- <stl> <layer> [intent]

use std::collections::BTreeMap;
use std::fs;

use tessera_slicer::mesh_slicer::{
    stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon,
};
use tessera_slicer::polygon_clipper::{min_dist_sq_to_polygon_boundary, point_in_polygon_vertices};

fn main() {
    // Return ALL layers in report.layer_beads (not just the bounded sample)
    // so middle layers are auditable too.
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let args: Vec<String> = std::env::args().collect();
    let stl_bytes = fs::read(&args[1]).expect("read STL");
    let want: u32 = args[2].parse().unwrap();
    let intent = args
        .get(3)
        .map(|s| s.as_str())
        .unwrap_or("fast prototype, structural");

    let report = vectra_cli::run_stl_to_vectra_ir_slice_job(&stl_bytes, intent).expect("slice");
    let layer = report
        .layer_beads
        .iter()
        .find(|l| l.layer_index == want)
        .expect("requested layer is outside the bounded layer_beads sample");

    let (mut triangles, _) = vectra_cli::ingest_and_autocenter_mesh(&stl_bytes).expect("ingest");
    triangles.sort_unstable_by_key(|t| t.z_min_um());

    let mut horizon = ActiveSweepPlaneHorizon::new();
    let segments = horizon.advance_and_slice(&triangles, layer.z_mm);
    let contours = stitch_segments_topological_fixed_point(&segments);

    let largest = contours.iter().max_by(|a, b| {
        a.signed_area_mm2
            .abs()
            .partial_cmp(&b.signed_area_mm2.abs())
            .unwrap()
    });

    for (i, c) in contours.iter().enumerate() {
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
        for v in &c.vertices {
            min_x = min_x.min(v[0]);
            max_x = max_x.max(v[0]);
            min_y = min_y.min(v[1]);
            max_y = max_y.max(v[1]);
        }
        let depth_all = contours
            .iter()
            .filter(|p| {
                !core::ptr::eq(*p, c)
                    && c.vertices
                        .iter()
                        .all(|v| point_in_polygon_vertices(v[0], v[1], &p.vertices))
            })
            .count();
        let depth_first = contours
            .iter()
            .filter(|p| {
                !core::ptr::eq(*p, c)
                    && point_in_polygon_vertices(c.vertices[0][0], c.vertices[0][1], &p.vertices)
            })
            .count();
        let mut perimeter = 0.0;
        for k in 0..c.vertices.len() {
            let a = c.vertices[k];
            let b = c.vertices[if k + 1 == c.vertices.len() { 0 } else { k + 1 }];
            perimeter += ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)).sqrt();
        }
        let effective_width = if perimeter > 0.0 {
            2.0 * c.signed_area_mm2.abs() / perimeter
        } else {
            0.0
        };
        println!(
            "  contour {}: n={} area={:.2} bbox=[{:.2},{:.2}]x[{:.2},{:.2}] depth_all={} depth_first={} w_eff={:.3}",
            i,
            c.vertices.len(),
            c.signed_area_mm2,
            min_x,
            max_x,
            min_y,
            max_y,
            depth_all,
            depth_first,
            effective_width
        );
    }

    // Depth-0 contours are the outermost material outline of every island
    // (same depth logic as the print loop above). A bead midpoint counts as
    // "outside the hull" only if it is inside NO depth-0 contour — testing
    // against the single largest contour gives false positives on
    // multi-island models.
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

    let mut in_void: BTreeMap<&str, usize> = BTreeMap::new();
    let mut outside_hull: BTreeMap<&str, usize> = BTreeMap::new();
    let mut examples: Vec<String> = Vec::new();

    for bead in &layer.beads {
        let n = bead.vertices.len();
        if n < 2 {
            continue;
        }
        let seg_count = if bead.is_closed_loop { n } else { n - 1 };
        for i in 0..seg_count {
            let a = &bead.vertices[i];
            let b = &bead.vertices[if i + 1 == n { 0 } else { i + 1 }];
            let mx = 0.5 * (a.x + b.x);
            let my = 0.5 * (a.y + b.y);

            // Ignore points on a contour boundary: even-odd parity is undefined there.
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
            if depth % 2 == 0 {
                *in_void.entry(bead.role_tag).or_default() += 1;
                if examples.len() < 20 {
                    examples.push(format!(
                        "{} midpoint ({:.2},{:.2}) depth={}",
                        bead.role_tag, mx, my, depth
                    ));
                }
            }

            if !outer_contours
                .iter()
                .any(|c| point_in_polygon_vertices(mx, my, &c.vertices))
            {
                *outside_hull.entry(bead.role_tag).or_default() += 1;
            }
        }
    }

    println!(
        "layer {} z={:.3} contours={}",
        want,
        layer.z_mm,
        contours.len()
    );
    if let Some(hull) = largest {
        println!(
            "largest contour: n={} area={:.2}",
            hull.vertices.len(),
            hull.signed_area_mm2
        );
    }
    println!("extrusion midpoints in expected void: {:?}", in_void);
    println!(
        "extrusion midpoints outside all depth-0 contours: {:?}",
        outside_hull
    );
    for e in examples {
        println!("  {e}");
    }
}
