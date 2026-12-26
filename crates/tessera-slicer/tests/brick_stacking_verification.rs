use tessera_slicer::brick_stack_plugin::BrickStackPerimeterPass;
use tessera_slicer::ecs_world::{
    BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld,
};

#[test]
fn test_brick_stacking_z_elevation_and_dag_constraints() {
    let mut world = SliceWorld::new();
    let h_layer = 0.40;

    // Simulate 3-layer straight wall with an inner odd wall (ring_index = 1)

    // Layer 0
    let _l0_outer = world.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 1,
            layer_index: 0,
            concentric_ring_index: 0,
            has_upper_neighbor: true,
            has_lower_neighbor: false,
        },
        ExtrusionBeadComponent {
            vertices: vec![BeadVertex {
                x: 0.0,
                y: 0.0,
                z: h_layer,
                width_mm: 0.42,
                height_mm: h_layer,
            }].into(),
            is_closed_loop: false,
            role_tag: "Perimeter::Outer",
        },
    );
    let _l0_odd = world.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 1,
            layer_index: 0,
            concentric_ring_index: 1,
            has_upper_neighbor: true,
            has_lower_neighbor: false,
        },
        ExtrusionBeadComponent {
            vertices: vec![BeadVertex {
                x: 0.42,
                y: 0.0,
                z: h_layer,
                width_mm: 0.42,
                height_mm: h_layer,
            }].into(),
            is_closed_loop: false,
            role_tag: "Perimeter::Inner",
        },
    );

    // Layer 1 (Middle layer)
    let _l1_outer = world.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 1,
            layer_index: 1,
            concentric_ring_index: 0,
            has_upper_neighbor: true,
            has_lower_neighbor: true,
        },
        ExtrusionBeadComponent {
            vertices: vec![BeadVertex {
                x: 0.0,
                y: 0.0,
                z: h_layer,
                width_mm: 0.42,
                height_mm: h_layer,
            }].into(),
            is_closed_loop: false,
            role_tag: "Perimeter::Outer",
        },
    );
    let l1_odd = world.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 1,
            layer_index: 1,
            concentric_ring_index: 1,
            has_upper_neighbor: true,
            has_lower_neighbor: true,
        },
        ExtrusionBeadComponent {
            vertices: vec![BeadVertex {
                x: 0.42,
                y: 0.0,
                z: h_layer,
                width_mm: 0.42,
                height_mm: h_layer,
            }].into(),
            is_closed_loop: false,
            role_tag: "Perimeter::Inner",
        },
    );

    // Layer 2 (Top layer)
    let _l2_outer = world.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 1,
            layer_index: 2,
            concentric_ring_index: 0,
            has_upper_neighbor: false,
            has_lower_neighbor: true,
        },
        ExtrusionBeadComponent {
            vertices: vec![BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 3.0 * h_layer,
                width_mm: 0.42,
                height_mm: h_layer,
            }].into(),
            is_closed_loop: false,
            role_tag: "Perimeter::Outer",
        },
    );
    let _l2_odd = world.spawn_perimeter(
        PerimeterLoopComponent {
            island_id: 1,
            layer_index: 2,
            concentric_ring_index: 1,
            has_upper_neighbor: false,
            has_lower_neighbor: true,
        },
        ExtrusionBeadComponent {
            vertices: vec![BeadVertex {
                x: 0.42,
                y: 0.0,
                z: 3.0 * h_layer,
                width_mm: 0.42,
                height_mm: h_layer,
            }].into(),
            is_closed_loop: false,
            role_tag: "Perimeter::Inner",
        },
    );

    let pass = BrickStackPerimeterPass::new(0.50);
    pass.run_pass(&mut world, 0.2);

    // Test specific directive: "Test BrickStackPerimeterPass on a 3-layer straight wall and verify the middle odd-ring Z elevation is exactly 0.5 * h_layer."
    // Lower-seam straddle: the middle odd ring drops half a layer onto the
    // course below (z 1.0*h -> 0.5*h), chaining the half-bond column with no
    // unbonded pocket (wall_solid_bond). Up-staggering here double-staggered
    // with the weaver and left whole odd columns floating a slab too high.
    let l1_odd_bead = world.beads.get(&l1_odd).unwrap();
    assert_eq!(l1_odd_bead.role_tag, "Perimeter::BrickStaggeredFull");
    assert!(
        (l1_odd_bead.vertices.materialized(&Default::default())[0].z - (0.5 * h_layer)).abs() < 1e-6,
        "Expected middle odd-ring Z to be 0.5 * h_layer"
    );
}
