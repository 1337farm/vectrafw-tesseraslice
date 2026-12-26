//! Regression test for Issue 3C:
//! Layer 0 print integrity: bottom text outlines must not collide with outer walls,
//! inner walls, solid bottom skin, or skirt.
//!
//! Asserts physical print safety invariants on Layer 0:
//! 1. Engraved letter voids / hole walls (Perimeter::Hole) must never be crossed
//!    by solid bottom skin scanlines, perimeter walls, or shear wipes.
//! 2. Outer walls must never cross solid skin or adjacent perimeters.
//! 3. Skirt must maintain complete clearance and never cross any model perimeters or supports.
//! 4. Total critical extrusion segment intersections on Layer 0 must equal 0.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use tessera_slicer::adhesion::AdhesionKind;
use tessera_slicer::infill_patterns::InfillPatternKind;
use tessera_slicer::intent_solver::IntentVector;
use tessera_slicer::mesh_slicer::PolygonContour2D;
use tessera_slicer::pipeline::{LayerInfillSpec, TesseraStreamingPipeline};

fn ccw(ax: f64, ay: f64, bx: f64, by: f64, cx: f64, cy: f64) -> bool {
    (cy - ay) * (bx - ax) > (by - ay) * (cx - ax)
}

fn segments_intersect(
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
    cx: f64,
    cy: f64,
    dx: f64,
    dy: f64,
) -> bool {
    let d_ab = (bx - ax).hypot(by - ay);
    let d_cd = (dx - cx).hypot(dy - cy);
    if d_ab < 1e-4 || d_cd < 1e-4 {
        return false;
    }
    let eps = 1e-4;
    let dist_sq =
        |x0: f64, y0: f64, x1: f64, y1: f64| (x1 - x0) * (x1 - x0) + (y1 - y0) * (y1 - y0);
    if dist_sq(ax, ay, cx, cy) < eps
        || dist_sq(ax, ay, dx, dy) < eps
        || dist_sq(bx, by, cx, cy) < eps
        || dist_sq(bx, by, dx, dy) < eps
    {
        return false;
    }

    ccw(ax, ay, cx, cy, dx, dy) != ccw(bx, by, cx, cy, dx, dy)
        && ccw(ax, ay, bx, by, cx, cy) != ccw(ax, ay, bx, by, dx, dy)
}

/// CW axis-aligned rectangle (negative area = void / hole)
fn cw_rect(x0: f64, y0: f64, x1: f64, y1: f64) -> PolygonContour2D {
    let vertices = vec![[x0, y0], [x0, y1], [x1, y1], [x1, y0]];
    let signed_area_mm2 = PolygonContour2D::compute_signed_area(&vertices);
    assert!(signed_area_mm2 < 0.0);
    PolygonContour2D {
        vertices,
        signed_area_mm2,
    }
}

/// CCW axis-aligned rectangle (positive area = solid outer contour)
fn ccw_rect(x0: f64, y0: f64, x1: f64, y1: f64) -> PolygonContour2D {
    let vertices = vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
    let signed_area_mm2 = PolygonContour2D::compute_signed_area(&vertices);
    assert!(signed_area_mm2 > 0.0);
    PolygonContour2D {
        vertices,
        signed_area_mm2,
    }
}

#[derive(Clone, Debug)]
struct ExtrusionSegment {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    role: String,
}

#[test]
fn test_benchy_layer0_all_hole_perimeters_exist() {
    let repo_root = std::env::var("CARGO_MANIFEST_DIR")
        .unwrap_or_else(|_| "/home/fff/vectrafw-tesseraslice/crates/tessera-slicer".to_string());
    let stl_path = Path::new(&repo_root).join("../../tests/fixtures/3d_benchy.stl");
    let stl_bytes = std::fs::read(&stl_path).expect("read benchy fixture");

    let intent = "supportless, fast prototype, structural";
    let gbnf = vectra_cli::SlmGbnfCompiler::compile_natural_language_to_json(intent);
    let (_iv, profile) = vectra_cli::TwoStageIntentSolver::solve(&gbnf).expect("solve");

    let (mut triangles, _) = vectra_cli::ingest_and_autocenter_mesh(&stl_bytes).expect("ingest");
    triangles.sort_unstable_by_key(|t| t.z_min_um());
    let h = profile.layer_height_mm as f64;
    let mut horizon = tessera_slicer::mesh_slicer::ActiveSweepPlaneHorizon::new();
    let z = h;
    let segments = horizon.advance_and_slice(&triangles, z);
    let contours = tessera_slicer::mesh_slicer::stitch_segments_topological_fixed_point(&segments);

    let mut pipeline =
        TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
    pipeline.profile = profile;

    let (depths, _parents, _) = tessera_slicer::pipeline::classify_contour_nesting(&contours);
    let efc_solver = tessera_slicer::adhesion::ElephantFootCompensator::new_robust_default();
    let efc_shrink_mm = efc_solver.compute_layer_shrink_mm(0);

    for (i, c) in contours.iter().enumerate() {
        if depths[i] % 2 == 1 {
            let (rings, _) = tessera_slicer::polygon_clipper::generate_multiwall_perimeters_around_hole_with_outset(
                c, 1, profile.outer_wall_width_mm as f64, efc_shrink_mm
            );
            eprintln!(
                "Contour {i} (area={:.2}): {} rings generated",
                c.signed_area_mm2,
                rings.len()
            );
        }
    }

    let _pkts = pipeline.execute_full_layer_with_infill_and_supports(
        &contours,
        &triangles,
        0,
        211,
        LayerInfillSpec {
            pattern: InfillPatternKind::Gyroid,
            density: 0.20,
            feedrate_mm_s: 60.0,
        },
    );

    // Test with 0 outset:
    let (rings8_zero, _) =
        tessera_slicer::polygon_clipper::generate_multiwall_perimeters_around_hole_with_outset(
            &contours[8],
            1,
            profile.outer_wall_width_mm as f64,
            0.0,
        );
    if let Some(r8) = rings8_zero.first() {
        let mut col_zero = 0;
        for (id, meta) in &pipeline.world.perimeters {
            if meta.layer_index == 0 {
                if let Some(existing) = pipeline.world.beads.get(id) {
                    if existing.role_tag.starts_with("Perimeter::Hole") {
                        let existing_v = existing.vertices.materialized(&pipeline.world.bead_styles);
                        for sw in 0..existing_v.len().saturating_sub(1) {
                            let s0 = [existing_v[sw].x, existing_v[sw].y];
                            let s1 = [existing_v[sw + 1].x, existing_v[sw + 1].y];
                            for bw in 0..r8.vertices.len().saturating_sub(1) {
                                let b0 = r8.vertices[bw];
                                let b1 = r8.vertices[bw + 1];
                                if tessera_slicer::polygon_clipper::segments_intersect_proper(
                                    s0, s1, b0, b1,
                                ) {
                                    col_zero += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        eprintln!("With outset 0.0: {} collisions", col_zero);
    }

    // Test with raw contour:
    let mut col_raw = 0;
    for (id, meta) in &pipeline.world.perimeters {
        if meta.layer_index == 0 {
            if let Some(existing) = pipeline.world.beads.get(id) {
                if existing.role_tag.starts_with("Perimeter::Hole") {
                    let existing_v = existing.vertices.materialized(&pipeline.world.bead_styles);
                    for sw in 0..existing_v.len().saturating_sub(1) {
                        let s0 = [existing_v[sw].x, existing_v[sw].y];
                        let s1 = [existing_v[sw + 1].x, existing_v[sw + 1].y];
                        for bw in 0..contours[8].vertices.len().saturating_sub(1) {
                            let b0 = contours[8].vertices[bw];
                            let b1 = contours[8].vertices[bw + 1];
                            if tessera_slicer::polygon_clipper::segments_intersect_proper(
                                s0, s1, b0, b1,
                            ) {
                                col_raw += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    eprintln!("With raw contour: {} collisions", col_raw);

    let mut hole_beads = Vec::new();
    for (id, meta) in &pipeline.world.perimeters {
        if meta.layer_index == 0 {
            if let Some(bead) = pipeline.world.beads.get(id) {
                if bead.role_tag.starts_with("Perimeter::Hole") {
                    hole_beads.push((
                        meta.island_id,
                        bead.role_tag,
                        bead.vertices.len(),
                        bead.vertices.materialized(&pipeline.world.bead_styles)[0],
                    ));
                }
            }
        }
    }
    eprintln!("Layer 0 hole beads: len={}", hole_beads.len());
    for (island, tag, n, v0) in &hole_beads {
        eprintln!(
            "  island {}: tag={} n={} v0=({:.2},{:.2})",
            island, tag, n, v0.x, v0.y
        );
    }
    assert_eq!(
        hole_beads.len(),
        8,
        "All 8 characters in 'CT3D.xyz' must have hole perimeters!"
    );
}

#[test]
fn layer0_benchy_hull_and_engraved_text_zero_collisions() {
    // Mimic the Benchy hull bottom: 60 x 30 mm outer hull with 6 engraved letter voids
    let outer_hull = ccw_rect(50.0, 50.0, 110.0, 80.0);
    let mut contours = vec![outer_hull];
    for i in 0..6 {
        let x = 58.0 + (i as f64) * 8.0;
        contours.push(cw_rect(x, 58.0, x + 5.0, 72.0));
    }

    let mut pipeline =
        TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
    pipeline.profile.adhesion_kind = AdhesionKind::Skirt;
    pipeline.profile.skirt_loops = 2;

    let _pkts = pipeline.execute_full_layer_with_infill_and_supports(
        &contours,
        &[],
        0,
        100,
        LayerInfillSpec {
            pattern: InfillPatternKind::Grid,
            density: 0.20,
            feedrate_mm_s: 60.0,
        },
    );

    // Extract all extrusion segments from the pipeline world for Layer 0
    let mut segments: Vec<ExtrusionSegment> = Vec::new();
    for bead in pipeline.world.beads.values() {
        if bead.vertices.len() < 2 {
            continue;
        }
        let vertices = bead.vertices.materialized(&pipeline.world.bead_styles);
        for w in vertices.windows(2) {
            let seg = ExtrusionSegment {
                x0: w[0].x,
                y0: w[0].y,
                x1: w[1].x,
                y1: w[1].y,
                role: bead.role_tag.to_string(),
            };
            segments.push(seg);
        }
    }

    assert!(
        !segments.is_empty(),
        "pipeline must produce extrusion segments on layer 0"
    );

    let mut collisions = 0;
    let mut collision_log = Vec::new();

    let n = segments.len();
    for i in 0..n {
        let a = &segments[i];
        let a_is_hole = a.role.starts_with("Perimeter::Hole");
        let a_is_skin = a.role.starts_with("Skin::");
        let a_is_outer = a.role.starts_with("Perimeter::Outer");
        let a_is_skirt = a.role.starts_with("Adhesion::Skirt");

        for j in (i + 1)..n {
            let b = &segments[j];
            let b_is_hole = b.role.starts_with("Perimeter::Hole");
            let b_is_skin = b.role.starts_with("Skin::");
            let b_is_outer = b.role.starts_with("Perimeter::Outer");
            let b_is_skirt = b.role.starts_with("Adhesion::Skirt");

            // Critical pairs that cause print failures on Layer 0:
            // 1. Hole perimeter crossed by Solid Skin
            // 2. Hole perimeter crossed by Outer Wall
            // 3. Solid Skin crossed by Outer Wall
            // 4. Skirt crossed by any model perimeters
            let is_critical = (a_is_hole && b_is_skin)
                || (b_is_hole && a_is_skin)
                || (a_is_hole && b_is_outer)
                || (b_is_hole && a_is_outer)
                || (a_is_skin && b_is_outer)
                || (b_is_skin && a_is_outer)
                || (a_is_skirt && (b_is_outer || b_is_hole || b_is_skin))
                || (b_is_skirt && (a_is_outer || a_is_hole || a_is_skin));

            if is_critical && segments_intersect(a.x0, a.y0, a.x1, a.y1, b.x0, b.y0, b.x1, b.y1) {
                collisions += 1;
                if collision_log.len() < 20 {
                    collision_log.push(format!(
                        "Collision: [{}] ({:.2},{:.2})->({:.2},{:.2}) intersects [{}] ({:.2},{:.2})->({:.2},{:.2})",
                        a.role, a.x0, a.y0, a.x1, a.y1,
                        b.role, b.x0, b.y0, b.x1, b.y1,
                    ));
                }
            }
        }
    }

    if collisions > 0 {
        eprintln!("FAILED: {} collisions found on Layer 0:", collisions);
        for log in &collision_log {
            eprintln!("  - {}", log);
        }
    }

    assert_eq!(
        collisions, 0,
        "Layer 0 must have ZERO colliding extrusion lines!"
    );
}

#[test]
fn vir_file_layer0_zero_collisions() {
    let benchy_vir = Path::new("target/benchy.vir");
    if !benchy_vir.exists() {
        eprintln!("target/benchy.vir not found, skipping file inspection test");
        return;
    }

    let mut f = File::open(benchy_vir).expect("open target/benchy.vir");
    let mut data = Vec::new();
    f.read_to_end(&mut data).expect("read benchy.vir");
    assert!(data.len() > 24 && &data[0..4] == b"VIRC");
    let codec = u16::from_le_bytes(data[6..8].try_into().unwrap());
    assert_eq!(codec, 2);

    let layer_count = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
    assert!(layer_count > 0);

    // Layer 0 is the first VPB2 block after the layer table.
    let l_idx = u32::from_le_bytes(data[24..28].try_into().unwrap());
    let first_pkt = u32::from_le_bytes(data[28..32].try_into().unwrap()) as usize;
    let pkt_cnt = u32::from_le_bytes(data[32..36].try_into().unwrap()) as usize;
    assert_eq!(l_idx, 0);
    assert_eq!(first_pkt, 0);

    let block_offset = 24 + layer_count * 32;
    assert_eq!(&data[block_offset..block_offset + 4], b"VPB2");
    assert_eq!(
        u32::from_le_bytes(data[block_offset + 4..block_offset + 8].try_into().unwrap()) as usize,
        pkt_cnt
    );
    let encoded_len =
        u32::from_le_bytes(data[block_offset + 8..block_offset + 12].try_into().unwrap()) as usize;
    let payload_offset = block_offset + 16;
    assert!(payload_offset + encoded_len <= data.len());
    let payload = &data[payload_offset..payload_offset + encoded_len];
    assert!(payload.len() >= 14);
    let mask = &payload[..14];
    let mut plane_offsets = [0usize; 108];
    let mut plane_const = [false; 108];
    let mut cursor = 14usize;
    for plane in 0..108 {
        plane_offsets[plane] = cursor;
        if (mask[plane >> 3] & (1u8 << (plane & 7))) != 0 {
            plane_const[plane] = true;
            cursor += 1;
        } else {
            cursor += pkt_cnt;
        }
    }
    assert_eq!(cursor, encoded_len);
    let mut segments = Vec::new();

    for p in 0..pkt_cnt {
        let mut packet = [0u8; 108];
        for (byte_index, output) in packet.iter_mut().enumerate() {
            *output = if plane_const[byte_index] {
                payload[plane_offsets[byte_index]]
            } else {
                payload[plane_offsets[byte_index] + p]
            };
        }

        let mut cx = [0.0f32; 6];
        let mut cy = [0.0f32; 6];
        for k in 0..6 {
            cx[k] = f32::from_le_bytes(packet[k * 4..(k + 1) * 4].try_into().unwrap());
            cy[k] = f32::from_le_bytes(
                packet[24 + k * 4..24 + (k + 1) * 4].try_into().unwrap(),
            );
        }
        let area0 = f32::from_le_bytes(packet[72..76].try_into().unwrap());
        let role_code = packet[101];

        if area0 > 1e-6 && role_code != 0 {
            segments.push((
                cx[0] as f64,
                cy[0] as f64,
                cx.iter().map(|&c| c as f64).sum::<f64>(),
                cy.iter().map(|&c| c as f64).sum::<f64>(),
                role_code,
            ));
        }
    }

    let mut collisions = 0;
    let n = segments.len();
    for i in 0..n {
        let (ax0, ay0, ax1, ay1, a_role) = segments[i];
        let a_is_hole = a_role == 11;
        let a_is_skin_or_wall = a_role == 1 || a_role == 2 || a_role == 3 || a_role == 12;

        for j in (i + 1)..n {
            let (bx0, by0, bx1, by1, b_role) = segments[j];
            let b_is_hole = b_role == 11;
            let b_is_skin_or_wall = b_role == 1 || b_role == 2 || b_role == 3 || b_role == 12;

            if ((a_is_hole && b_is_skin_or_wall) || (b_is_hole && a_is_skin_or_wall))
                && segments_intersect(ax0, ay0, ax1, ay1, bx0, by0, bx1, by1)
            {
                collisions += 1;
            }
        }
    }

    assert_eq!(
        collisions, 0,
        "target/benchy.vir Layer 0 has {} critical collisions!",
        collisions
    );
}
