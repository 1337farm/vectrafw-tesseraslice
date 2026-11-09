use std::env;
use std::path::Path;

#[test]
fn no_out_of_bounds_extrusion_beads_benchy() {
    let repo_root = env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| "/home/fff/vectrafw-tesseraslice".to_string());
    let stl_path = Path::new(&repo_root).join("../../tests/fixtures/3d_benchy.stl");
    assert!(stl_path.exists(), "benchy fixture missing");

    let intent = "fast prototype, structural";
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let report = vectra_cli::run_stl_to_vectra_ir_slice_job_from_path(&stl_path, intent)
        .expect("slice job");

    // Compute model bounding box from mesh in mm.
    // QuantizedTriangleMicron vertices are stored with 0.004 mm per unit scale
    // as used by the slicer (see ingest_and_autocenter_mesh_from_path). We
    // recompute the bbox here to compare against spline points which are in mm.
    let (triangles, _) = vectra_cli::ingest_and_autocenter_mesh_from_path(&stl_path)
        .expect("ingest");
    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut min_z = f64::INFINITY;
    let mut max_z = f64::NEG_INFINITY;
    for tri in &triangles {
        let v0 = tri.v0;
        let v1 = tri.v1;
        let v2 = tri.v2;
        for v in [v0, v1, v2] {
            let x = v[0] as f64 * 0.004;
            let y = v[1] as f64 * 0.004;
            let z = v[2] as f64 * 0.004;
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
            min_z = min_z.min(z);
            max_z = max_z.max(z);
        }
    }
    // Centre-line precision gate: 0.2 mm numerical tolerance + half-bead clearance
    let numerical_tol = 0.2;
    let bead_half_width = 0.21;
    let xy_tol = numerical_tol + bead_half_width;
    let bounds = (
        min_x - xy_tol,
        max_x + xy_tol,
        min_y - xy_tol,
        max_y + xy_tol,
        min_z - numerical_tol,
        max_z + numerical_tol,
    );

    let mut violations = Vec::new();
    for (layer_idx, layer) in report.vir_layers.iter().enumerate() {
        let start = layer.first_packet as usize;
        let end = start + layer.packet_count as usize;
        let z_mm = layer.z_nm as f64 / 1_000_000.0;
        // On layer 0, the Adhesion::Skirt is printed outside the model boundary by design
        // to purge the nozzle and verify bed adhesion before part extrusion begins.
        // We allow skirt clearance (1.5mm) on layer 0, or verify model beads specifically.
        let l_xy_tol = if layer_idx == 0 {
            xy_tol + 1.5 // skirt clearance
        } else {
            xy_tol
        };
        let l_bounds = (
            min_x - l_xy_tol,
            max_x + l_xy_tol,
            min_y - l_xy_tol,
            max_y + l_xy_tol,
            min_z - numerical_tol,
            max_z + numerical_tol,
        );
        for pkt in &report.spline_packets[start..end] {
            // Sample packet densely
            for i in 0..=16 {
                let u = i as f32 / 16.0;
                let p = pkt.eval_position(u);
                let x = p[0] as f64;
                let y = p[1] as f64;
                let z = p[2] as f64;
                if x < l_bounds.0 || x > l_bounds.1 || y < l_bounds.2 || y > l_bounds.3 || z < l_bounds.4 || z > l_bounds.5 {
                    violations.push((z_mm, x, y, z));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "Found {} out-of-bounds extrusion points, first: {:?}\nbounds: {:?}",
        violations.len(),
        violations.first(),
        bounds
    );
}
