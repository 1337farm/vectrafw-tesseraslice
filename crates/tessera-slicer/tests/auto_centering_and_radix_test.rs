use tessera_slicer::brick_stack_plugin::BrickStackPerimeterPass;
use tessera_slicer::ecs_world::{
    BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld,
};
use tessera_slicer::infill_patterns::MultiPatternInfillGenerator;
use tessera_slicer::ingest_vault::{IngestVault, QuantizedTriangleMicron};
use tessera_slicer::mesh_slicer::PolygonContour2D;
use tessera_slicer::scarf_seam::ScarfJointSeamPass;
use tessera_slicer::stl_parser::{write_binary_stl_buffer, BinaryStlStreamParser};
use tessera_slicer::variable_width::VariableWidthWallPass;

#[test]
fn test_cad_centered_negative_coordinates_and_auto_centering() {
    // Mimic 3D Benchy coordinates: X in [-29.18, 30.83], Y in [-15.50, 15.50], Z in [0.0, 48.0]
    let tri1: ([[f32; 3]; 3], u16) = (
        [
            [-29.18, -15.50, 0.0],
            [30.83, -15.50, 0.0],
            [0.0, 15.50, 10.0],
        ],
        0,
    );
    let tri2: ([[f32; 3]; 3], u16) = (
        [[-10.0, -10.0, 10.0], [10.0, -10.0, 10.0], [0.0, 10.0, 48.0]],
        1,
    );

    let mut stl_bytes = Vec::new();
    write_binary_stl_buffer(&[tri1, tri2], &mut stl_bytes);

    // Pass 1: Stream feed without error on negative coordinates
    let mut parser1 = BinaryStlStreamParser::new();
    let mut vault = IngestVault::new();
    for chunk in stl_bytes.chunks(64) {
        let res = vault.stream_feed_pass1(&mut parser1, chunk);
        assert!(
            res.is_ok(),
            "Pass 1 parser must accept CAD-centered coordinates"
        );
    }

    assert!(parser1.is_complete());
    assert_eq!(vault.total_triangles, 2);

    // Verify auto-centering offset calculation:
    // X extent: [-29.18, 30.83] -> midpoint = 0.825 -> offset = 110.0 - 0.825 = 109.175
    // Y extent: [-15.50, 15.50] -> midpoint = 0.0 -> offset = 110.0 - 0.0 = 110.0
    // Z extent: [0.0, 48.0] -> offset = 0.0
    let offset = vault.compute_auto_centering_offset();
    assert!((offset[0] - 109.175).abs() < 0.01);
    assert!((offset[1] - 110.0).abs() < 0.01);
    assert!((offset[2] - 0.0).abs() < 0.01);

    // Pass 2: Ingest with auto-centering translation offset applied
    let mut parser2 = BinaryStlStreamParser::new();
    parser2.set_translation_offset(offset);
    let mut raw_triangles = Vec::new();
    for chunk in stl_bytes.chunks(64) {
        let res = parser2.feed_chunk(chunk, |t| raw_triangles.push(t));
        assert!(res.is_ok());
    }

    assert_eq!(raw_triangles.len(), 2);

    // Verify triangles are now centered on bed: X in [80.0, 140.0], Y in [94.5, 125.5]
    for tri in &raw_triangles {
        // Quantized 4 um: 1 mm = 250 units
        let x0 = tri.v0[0] as f32 / 250.0;
        let y0 = tri.v0[1] as f32 / 250.0;
        assert!(
            (79.0..=141.0).contains(&x0),
            "X coordinate {} must be within bed center region",
            x0
        );
        assert!(
            (93.0..=127.0).contains(&y0),
            "Y coordinate {} must be within bed center region",
            y0
        );
    }

    // Pass 2 Radix Scatter into sorted array
    let mut sorted_triangles = vec![QuantizedTriangleMicron::default(); 2];
    let crc = vault.pass2_radix_scatter_and_vault(&raw_triangles, &mut sorted_triangles);
    assert!(crc > 0);
    assert!(sorted_triangles[0].z_min_um() <= sorted_triangles[1].z_min_um());

    // Candidate range lookup for Z=5mm (5000 um)
    let (b_start, b_end) = vault.candidate_range_for_z(5000, 2);
    assert!(b_end >= b_start);
}

#[test]
fn test_sliding_window_scoping_guards() {
    let mut world = SliceWorld::new();

    // Spawn entities on Layer 1 (current) and Layer 0 (older layer in sliding window)
    let e_l0 = world.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 1,
            layer_index: 0,
            concentric_ring_index: 1,
            has_upper_neighbor: true,
            has_lower_neighbor: false,
        },
        ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 50.0,
                    y: 50.0,
                    z: 0.20,
                    width_mm: 0.45,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 60.0,
                    y: 50.0,
                    z: 0.20,
                    width_mm: 0.45,
                    height_mm: 0.20,
                },
            ].into(),
            is_closed_loop: true,
            role_tag: "Perimeter::Inner",
        },
    );

    let e_l1 = world.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 1,
            layer_index: 1,
            concentric_ring_index: 1,
            has_upper_neighbor: true,
            has_lower_neighbor: true,
        },
        ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 50.0,
                    y: 50.0,
                    z: 0.40,
                    width_mm: 0.45,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 60.0,
                    y: 50.0,
                    z: 0.40,
                    width_mm: 0.45,
                    height_mm: 0.20,
                },
            ].into(),
            is_closed_loop: true,
            role_tag: "Perimeter::Inner",
        },
    );

    // Apply BrickStack pass strictly scoped to Layer 1
    let brick_pass = BrickStackPerimeterPass::with_layer(0.50, 1);
    brick_pass.run_pass(&mut world, 0.2);
    brick_pass.apply_radial_interlocking_keyways(&mut world);

    // Verify: Layer 0 bead was NOT touched
    let b_l0 = world.beads.get(&e_l0).unwrap();
    assert_eq!(
        b_l0.role_tag, "Perimeter::Inner",
        "Layer 0 bead must not be mutated"
    );
    let b_l0v = b_l0.vertices.materialized(&Default::default());
    assert_eq!(b_l0v[0].z, 0.20);
    assert_eq!(b_l0v[0].width_mm, 0.45);

    // Verify: Layer 1 bead WAS mutated
    let b_l1 = world.beads.get(&e_l1).unwrap();
    assert_eq!(b_l1.role_tag, "Perimeter::BrickStaggeredFull");
    // Lower-seam straddle: the full-height ring drops half a layer onto the
    // odd course below ([0.2,0.4] -> [0.1,0.3]), chaining the half-bond
    // column with no unbonded pocket (wall_solid_bond). The old upward
    // stagger landed a full slab too high and left odd columns void.
    assert!((b_l1.vertices.materialized(&Default::default())[0].z - 0.30).abs() < 1e-4);

    // Test AeroThermal draft shield layer scoping and distinct ring index
    let _e_outer_l0 = world.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 1,
            layer_index: 0,
            concentric_ring_index: 0,
            has_upper_neighbor: true,
            has_lower_neighbor: false,
        },
        ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 100.0,
                    y: 100.0,
                    z: 0.20,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 110.0,
                    y: 100.0,
                    z: 0.20,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
            ].into(),
            is_closed_loop: true,
            role_tag: "Perimeter::Outer",
        },
    );

    let _e_outer_l1 = world.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 1,
            layer_index: 1,
            concentric_ring_index: 0,
            has_upper_neighbor: true,
            has_lower_neighbor: true,
        },
        ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 100.0,
                    y: 100.0,
                    z: 0.40,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 110.0,
                    y: 100.0,
                    z: 0.40,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
            ].into(),
            is_closed_loop: true,
            role_tag: "Perimeter::Outer",
        },
    );
}

#[test]
fn test_schwarz_diamond_analytical_surface_equation() {
    // Verify analytical TPMS Schwarz Diamond equation:
    // f(x,y,z) = cos(X)cos(Y)cos(Z) - sin(X)sin(Y)sin(Z)
    // At (0, 0, 0): cos(0)^3 - sin(0)^3 = 1 - 0 = 1
    let val_origin =
        MultiPatternInfillGenerator::evaluate_schwarz_diamond(0.0, 0.0, 0.0, 10.0, 0.0);
    assert!((val_origin - 1.0).abs() < 1e-4);

    // At (2.5, 2.5, 2.5) with lambda=10.0: k*x = 2pi * 2.5/10 = pi/2
    // cos(pi/2)^3 - sin(pi/2)^3 = 0 - 1 = -1
    let val_pi2 = MultiPatternInfillGenerator::evaluate_schwarz_diamond(2.5, 2.5, 2.5, 10.0, 0.0);
    assert!((val_pi2 - (-1.0)).abs() < 1e-4);

    // Generate infill beads inside contour
    let contour = PolygonContour2D {
        vertices: vec![[10.0, 10.0], [30.0, 10.0], [30.0, 30.0], [10.0, 30.0]],
        signed_area_mm2: 400.0,
    };

    let beads = MultiPatternInfillGenerator::generate_schwarz_diamond_infill(
        &contour, 1.0, 0.20, 0.45, 5.0,
    );
    assert!(
        !beads.is_empty(),
        "Schwarz Diamond must produce extrusion beads"
    );
    for bead in &beads {
        assert_eq!(bead.role_tag, "Infill::SchwarzDiamond");
    }
}

#[test]
fn test_scarf_seam_continuous_ramps() {
    let mut world = SliceWorld::new();

    // Closed loop with perimeter length ~40 mm
    let e = world.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 1,
            layer_index: 1,
            concentric_ring_index: 0,
            has_upper_neighbor: true,
            has_lower_neighbor: true,
        },
        ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 100.0,
                    y: 100.0,
                    z: 0.20,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 110.0,
                    y: 100.0,
                    z: 0.20,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 110.0,
                    y: 110.0,
                    z: 0.20,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 100.0,
                    y: 110.0,
                    z: 0.20,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 100.0,
                    y: 100.0,
                    z: 0.20,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
            ].into(),
            is_closed_loop: true,
            role_tag: "Perimeter::Outer",
        },
    );

    let scarf_pass = ScarfJointSeamPass::with_layer(4.0, 4, 3.5, 1);
    let count = scarf_pass.run_pass(&mut world);
    assert_eq!(count, 1);

    let bead = &world.beads[&e];
    // Must contain both start up-ramp and end down-ramp
    assert!(bead.vertices.len() >= 8);

    // Verify start ramp height increases from near-zero
    let vertices = bead.vertices.materialized(&Default::default());
    assert!(vertices[0].height_mm < 0.05);
    assert!(vertices[4].height_mm > 0.18);

    // Verify end ramp height decreases to near-zero
    let last = bead.vertices.last(&Default::default()).unwrap();
    assert!(last.height_mm < 0.05);
}

#[test]
fn test_variable_width_medial_axis_integration() {
    let vw = VariableWidthWallPass::new_default();
    // 1.3 mm slot: the two 0.45 mm walls leave a 0.4 mm strip for gap fill.
    let slot = PolygonContour2D {
        vertices: vec![[10.0, 10.0], [30.0, 10.0], [30.0, 11.3], [10.0, 11.3]],
        signed_area_mm2: 26.0,
    };

    let bead = vw.generate_medial_axis_variable_bead(&slot, 0.40, 0.20);
    assert!(bead.is_some());
    let b = bead.unwrap();
    assert_eq!(b.role_tag, "Perimeter::VariableWidth");
    assert!(b.vertices.len() >= 2);
    let vertices = b.vertices.materialized(&Default::default());
    for v in &vertices {
        assert!(v.width_mm >= 0.25 && v.width_mm <= 0.65);
        assert!(
            (v.width_mm - 0.4).abs() < 1e-6,
            "gap fill must be the residual width, got {}",
            v.width_mm
        );
    }

    // A 0.8 mm slot is already filled by its walls; adding a bead would double-extrude it.
    let walled = PolygonContour2D {
        vertices: vec![[10.0, 10.0], [30.0, 10.0], [30.0, 10.8], [10.0, 10.8]],
        signed_area_mm2: 16.0,
    };
    assert!(vw
        .generate_medial_axis_variable_bead(&walled, 0.40, 0.20)
        .is_none());
}
