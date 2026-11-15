use std::env;
use std::path::Path;

#[test]
fn no_out_of_bounds_extrusion_beads_benchy() {
    let repo_root = env::var("CARGO_MANIFEST_DIR")
        .unwrap_or_else(|_| "/home/fff/vectrafw-tesseraslice".to_string());
    let stl_path = Path::new(&repo_root).join("../../tests/fixtures/3d_benchy.stl");
    assert!(stl_path.exists(), "benchy fixture missing");

    let intent = "fast prototype, structural";
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let report =
        vectra_cli::run_stl_to_vectra_ir_slice_job_from_path(&stl_path, intent).expect("slice job");

    // Compute model bounding box from mesh in mm.
    // QuantizedTriangleMicron vertices are stored with 0.004 mm per unit scale
    // as used by the slicer (see ingest_and_autocenter_mesh_from_path). We
    // recompute the bbox here to compare against spline points which are in mm.
    let (triangles, _) =
        vectra_cli::ingest_and_autocenter_mesh_from_path(&stl_path).expect("ingest");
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
    // Off-part roles are outside the model bbox *by design*: `pipeline.rs`'s
    // BROKEN-004 clamp explicitly skips role 6 (support), 8 (brim), 9 (skirt/raft)
    // and 10 (fin/aero) because they are generated around the part, not on it —
    // tree supports branch outward from under an overhang to reach the bed. Gating
    // them to the part bbox contradicts that contract (measured: benchy layer 1..5
    // Support::OrganicTree reaches 1.911 mm outside the bbox). They still get an
    // envelope, so a genuinely stray extrusion line is caught: the largest legal
    // excursion measured today is 1.911 mm, so 20 mm is a real defect detector.
    const OFF_PART_ROLES: [u8; 4] = [6, 8, 9, 10];
    let off_part_tol = 20.0;
    let bounds = (
        min_x - xy_tol,
        max_x + xy_tol,
        min_y - xy_tol,
        max_y + xy_tol,
        min_z - numerical_tol,
        max_z + numerical_tol,
    );

    let mut violations: Vec<(u8, f64, f64, f64, f64)> = Vec::new();
    // Off-part roles are allowed outside the part, but not arbitrarily: pin how far
    // support/brim/skirt/fin may reach. Measured today: 1.911 mm (benchy layer 1-5
    // Support::OrganicTree). Raising this ceiling requires a measurement, not a hunch.
    const OFF_PART_DRIFT_LIMIT_MM: f64 = 5.0;
    let mut max_off_part_drift: f64 = 0.0;
    let mut max_off_part_role: u8 = 0;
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
        for pkt in &report.spline_packets[start..end] {
            let role = pkt.reserved_pad;
            let off_part = OFF_PART_ROLES.contains(&role);
            let tol = if off_part { off_part_tol } else { l_xy_tol };
            let l_bounds = (
                min_x - tol,
                max_x + tol,
                min_y - tol,
                max_y + tol,
                min_z - numerical_tol,
                max_z + numerical_tol,
            );
            // Sample packet densely
            for i in 0..=16 {
                let u = i as f32 / 16.0;
                let p = pkt.eval_position(u);
                let x = p[0] as f64;
                let y = p[1] as f64;
                let z = p[2] as f64;
                if off_part {
                    // distance beyond the raw part bbox, no allowance
                    let drift = (min_x - x)
                        .max(x - max_x)
                        .max(min_y - y)
                        .max(y - max_y)
                        .max(0.0);
                    if drift > max_off_part_drift {
                        max_off_part_drift = drift;
                        max_off_part_role = role;
                    }
                }
                if x < l_bounds.0
                    || x > l_bounds.1
                    || y < l_bounds.2
                    || y > l_bounds.3
                    || z < l_bounds.4
                    || z > l_bounds.5
                {
                    violations.push((role, z_mm, x, y, z));
                }
            }
        }
    }

    // Attributable failure: the role code of each offending packet tells the next
    // agent which pass to open (0 unknown, 1 outer, 2 inner, 3 skin, 4 infill,
    // 5 bridge, 6 support, 7 overhang, 8 brim, 9 skirt/raft, 10 fin, 11 hole, 12 brick).
    assert!(
        violations.is_empty(),
        "Found {} out-of-bounds extrusion points\n  first: role={} (z_mm, x, y, z) = {:?}\n           bounds: {:?}\n  roles seen: {:?}",
        violations.len(),
        violations.first().map(|v| v.0).unwrap_or(0),
        violations.first().map(|v| (v.1, v.2, v.3, v.4)),
        bounds,
        {
            let mut roles: Vec<u8> = violations.iter().map(|v| v.0).collect();
            roles.sort_unstable();
            roles.dedup();
            roles
        }
    );

    assert!(
        max_off_part_drift <= OFF_PART_DRIFT_LIMIT_MM,
        "off-part role {} (6 support, 8 brim, 9 skirt, 10 fin) drifted {:.3} mm outside the          part bbox, limit {:.1} mm",
        max_off_part_role,
        max_off_part_drift,
        OFF_PART_DRIFT_LIMIT_MM
    );
}
