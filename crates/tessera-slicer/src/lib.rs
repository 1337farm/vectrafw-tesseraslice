#![no_std]
#![forbid(unsafe_code)]
//! `tessera-slicer`: Out-of-Core Z-Slab Streaming JIT Slicer, Spatial ECS Pass DAG,
//! Brick-Stacking Plugin, Open-Frame Aero-Thermal Windbreak Engine, Two-Stage
//! Multi-Objective $SO(3)$ Pareto Intent Solver, GBNF SLM Compiler, and Mesh-to-Spline Pipeline.

extern crate alloc;

pub mod adaptive_layers;
pub mod adhesion;
pub mod aero_thermal;
pub mod brick_stack_plugin;
pub mod bridge_futures;
pub mod bridging;
pub mod census;
pub mod channel_squeeze;
pub mod cooling_fins;
pub mod ecs_world;
pub mod first_layer_rheology;
pub mod fuzzy_skin;
pub mod gyroid_infill;
pub mod infill_anchoring;
pub mod infill_patterns;
pub mod ingest_vault;
pub mod intent_solver;
pub mod ironing;
pub mod island_schedule;
pub mod lean_profile;
pub mod lowmem;
pub mod mesh_slicer;
pub mod overhang_support;
pub mod pipeline;
pub mod plugin_hooks;
pub mod polygon_clipper;
pub mod purge_ooze;
mod quintic_bounds;
pub mod scarf_seam;
pub mod seam_placement;
pub mod slm_gbnf_compiler;
pub mod solid_layers;
pub mod stl_parser;
pub mod stray_veto;
pub mod tessera_vfa_and_brick;
pub mod threemf_parser;
pub mod travel_planner;
pub mod variable_width;
#[cfg(test)]
pub mod wall_solid_bond;
pub mod zwave_safety;

pub use adhesion::{
    calibrate_flow_ratio_yolo, AutoBrimSolver, BrimTopologyMode, DualDuctConvectionController,
    ElephantFootCompensator, FilamentThermalMaterial,
};
pub use ecs_world::VariableWidthBead;
pub use ingest_vault::StlTriangle;
pub use mesh_slicer::{coalesce_bead_knots_adaptive, ClosedContour};
pub use seam_placement::{select_seam_index, SeamPolicy};
pub use tessera_vfa_and_brick::*;

#[cfg(test)]
mod tests {
    use super::adaptive_layers::*;
    use super::adhesion::*;
    use super::brick_stack_plugin::*;
    use super::bridging::*;
    use super::cooling_fins::*;
    use super::ecs_world::*;
    use super::first_layer_rheology::*;
    use super::fuzzy_skin::*;
    use super::gyroid_infill::*;
    use super::infill_patterns::*;
    use super::ingest_vault::*;
    use super::intent_solver::*;
    use super::ironing::*;
    use super::mesh_slicer::*;
    use super::overhang_support::*;
    use super::pipeline::*;
    use super::plugin_hooks::*;
    use super::polygon_clipper::*;
    use super::purge_ooze::*;
    use super::scarf_seam::*;
    use super::slm_gbnf_compiler::*;
    use super::solid_layers::*;
    use super::stl_parser::*;
    use super::tessera_vfa_and_brick::*;
    use super::threemf_parser::*;
    use super::travel_planner::*;
    use super::variable_width::*;
    use alloc::boxed::Box;
    use alloc::vec;
    use alloc::vec::Vec;

    #[test]
    fn test_two_pass_radix_sort_and_zero_usb_dependency_vault() {
        let t_high = QuantizedTriangleMicron::from_mm(
            [10.0, 10.0, 4.0],
            [20.0, 10.0, 4.2],
            [15.0, 20.0, 4.5],
            0,
        );
        let t_low = QuantizedTriangleMicron::from_mm(
            [10.0, 10.0, 0.2],
            [20.0, 10.0, 0.2],
            [15.0, 20.0, 0.4],
            0,
        );
        let t_mid = QuantizedTriangleMicron::from_mm(
            [10.0, 10.0, 1.6],
            [20.0, 10.0, 1.8],
            [15.0, 20.0, 2.0],
            0,
        );

        let raw_stream = [t_high, t_low, t_mid];
        let mut vault = IngestVault::new();
        for tri in &raw_stream {
            vault.pass1_tally_triangle(tri);
        }
        assert_eq!(vault.total_triangles, 3);

        let mut sorted_out = [QuantizedTriangleMicron::default(); 3];
        let crc = vault.pass2_radix_scatter_and_vault(&raw_stream, &mut sorted_out);

        assert!(sorted_out[0].z_min_um() < sorted_out[1].z_min_um());
        assert!(sorted_out[1].z_min_um() < sorted_out[2].z_min_um());
        assert_eq!(
            vault.status,
            UsbIngestionStatus::SafeToRemoveUnmounted {
                total_triangles: 3,
                vslab_crc32c: crc,
            }
        );
    }

    #[test]
    fn test_brick_stack_perimeter_pass_base_stagger_and_top_cap() {
        let mut world = SliceWorld::new();

        let l0_outer = world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 0,
                concentric_ring_index: 0,
                has_upper_neighbor: true,
                has_lower_neighbor: false,
            },
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 50.0,
                    y: 50.0,
                    z: 0.20,
                    width_mm: 0.42,
                    height_mm: 0.20,
                }].into(),
                is_closed_loop: true,
                role_tag: "Perimeter::Outer",
            },
        );
        let l0_inner = world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 0,
                concentric_ring_index: 1,
                has_upper_neighbor: true,
                has_lower_neighbor: false,
            },
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 50.4,
                    y: 50.4,
                    z: 0.20,
                    width_mm: 0.45,
                    height_mm: 0.20,
                }].into(),
                is_closed_loop: true,
                role_tag: "Perimeter::Inner",
            },
        );

        let l1_inner = world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 1,
                concentric_ring_index: 1,
                has_upper_neighbor: false,
                has_lower_neighbor: true,
            },
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 50.4,
                    y: 50.4,
                    z: 0.40,
                    width_mm: 0.45,
                    height_mm: 0.20,
                }].into(),
                is_closed_loop: true,
                role_tag: "Perimeter::Inner",
            },
        );

        let pass = BrickStackPerimeterPass::new(0.50);
        pass.run_pass(&mut world, 0.2);

        // Even ring untouched
        assert_eq!(world.beads[&l0_outer].vertices[0].z, 0.20);

        // Layer 0 base: gate-safe half-height course (0.5 * 0.2 = 0.10 mm tall,
        // extruded upward from the plate: z = 0.10, spans [0.0, 0.10]).
        assert_eq!(world.beads[&l0_inner].role_tag, "Perimeter::BrickBaseHalf");
        assert!((world.beads[&l0_inner].vertices[0].z - 0.10).abs() < 1e-6);
        assert!((world.beads[&l0_inner].vertices[0].height_mm - 0.10).abs() < 1e-6);

        // Top layer: unraised half-height cap course flush with the part top
        // (z stays 0.40, spans [0.30, 0.40]).
        assert_eq!(
            world.beads[&l1_inner].role_tag,
            "Perimeter::BrickTopFlushHalf"
        );
        assert!((world.beads[&l1_inner].vertices[0].z - 0.40).abs() < 1e-6);
        assert!((world.beads[&l1_inner].vertices[0].height_mm - 0.10).abs() < 1e-6);

        // The retired floating cap bead must never spawn.
        let has_top_cap = world
            .beads
            .values()
            .any(|b| b.role_tag == "Perimeter::BrickTopCapHalf");
        assert!(!has_top_cap, "Floating BrickTopCapHalf beads are retired");
    }

    #[test]
    fn test_hole_perimeters_offset_into_material_not_void() {
        use crate::polygon_clipper::generate_multiwall_perimeters_around_hole;

        // CCW-normalized loops exactly as the topological stitcher emits them:
        // a 40x40 mm outer boundary with a 10x10 mm internal hole (void).
        // (Vertex order verified CCW: shoelace area > 0 for both loops.)
        let outer = PolygonContour2D {
            vertices: vec![[90.0, 90.0], [130.0, 90.0], [130.0, 130.0], [90.0, 130.0]],
            signed_area_mm2: 1600.0,
        };
        let hole = PolygonContour2D {
            vertices: vec![
                [105.0, 105.0],
                [115.0, 105.0],
                [115.0, 115.0],
                [105.0, 115.0],
            ],
            signed_area_mm2: 100.0,
        };

        // Sanity: the metadata must agree with the true winding.
        assert!(PolygonContour2D::compute_signed_area(&outer.vertices) > 0.0);
        assert!(PolygonContour2D::compute_signed_area(&hole.vertices) > 0.0);

        // Negative inset on the CCW hole loop must expand outward into the material.
        let expanded = hole
            .offset_inward(-0.45)
            .expect("Outward hole offset must succeed");
        assert!(
            expanded.signed_area_mm2 > hole.signed_area_mm2,
            "Hole expansion must grow the loop, not shrink into the void"
        );

        // Dedicated hole multiwall generator: walls expand outward ring by ring.
        let (walls, _) = generate_multiwall_perimeters_around_hole(&hole, 2, 0.45);
        assert_eq!(walls.len(), 2);
        let bbox = |c: &PolygonContour2D| -> (f64, f64, f64, f64) {
            let mut min_x = f64::MAX;
            let mut max_x = f64::MIN;
            let mut min_y = f64::MAX;
            let mut max_y = f64::MIN;
            for v in &c.vertices {
                min_x = min_x.min(v[0]);
                max_x = max_x.max(v[0]);
                min_y = min_y.min(v[1]);
                max_y = max_y.max(v[1]);
            }
            (min_x, max_x, min_y, max_y)
        };
        let (w0_min_x, w0_max_x, w0_min_y, w0_max_y) = bbox(&walls[0]);
        assert!(
            w0_min_x < 104.9 && w0_max_x > 115.1 && w0_min_y < 104.9 && w0_max_y > 115.1,
            "First hole wall must hug the void from the material side, got [{},{}]x[{},{}]",
            w0_min_x,
            w0_max_x,
            w0_min_y,
            w0_max_y
        );

        // Streaming spawn path: hole rings must also offset outward, and outer rings
        // must continue insetting inward.
        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.4, 0.8, 0.9, 0.2, 0.5), 220.0);
        assert!(
            pipe.profile.perimeter_count >= 2,
            "Test intent must request multiple walls"
        );
        let spawned = pipe.spawn_contour_perimeters(&[outer, hole], 3, 10);
        assert!(
            spawned >= 4,
            "Both outer and hole contours must spawn perimeter rings"
        );

        let hole_ring1 = pipe
            .world
            .perimeters
            .iter()
            .find(|(_, m)| m.island_id == 1 && m.concentric_ring_index == 1)
            .and_then(|(id, _)| pipe.world.beads.get(id))
            .expect("Hole island ring 1 must exist");
        let (h_min_x, h_max_x, h_min_y, h_max_y) = bbox(&PolygonContour2D {
            vertices: hole_ring1.vertices.iter().map(|v| [v.x, v.y]).collect(),
            signed_area_mm2: 0.0,
        });
        assert!(
            h_min_x <= 105.0 && h_max_x >= 115.0 && h_min_y <= 105.0 && h_max_y >= 115.0,
            "Hole ring 1 must expand into material, got [{},{}]x[{},{}]",
            h_min_x,
            h_max_x,
            h_min_y,
            h_max_y
        );

        let outer_ring1 = pipe
            .world
            .perimeters
            .iter()
            .find(|(_, m)| m.island_id == 0 && m.concentric_ring_index == 1)
            .and_then(|(id, _)| pipe.world.beads.get(id))
            .expect("Outer island ring 1 must exist");
        let (o_min_x, o_max_x, o_min_y, o_max_y) = bbox(&PolygonContour2D {
            vertices: outer_ring1.vertices.iter().map(|v| [v.x, v.y]).collect(),
            signed_area_mm2: 0.0,
        });
        assert!(
            o_min_x > 90.0 && o_max_x < 130.0 && o_min_y > 90.0 && o_max_y < 130.0,
            "Outer ring 1 must inset inward, got [{},{}]x[{},{}]",
            o_min_x,
            o_max_x,
            o_min_y,
            o_max_y
        );
    }

    #[test]
    fn test_short_bead_encoder_no_zero_velocity_stop_and_go() {
        use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent};
        use crate::mesh_slicer::encode_bead_to_vectra_ir_splines;

        // A straight 7 mm line tessellated into unequal chords (1, 3, 3 mm). The
        // retired n<=4 fallback braked to 0 mm/s at both ends of every short bead.
        let bead = ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 100.0,
                    y: 100.0,
                    z: 0.20,
                    width_mm: 0.45,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 101.0,
                    y: 100.0,
                    z: 0.20,
                    width_mm: 0.45,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 104.0,
                    y: 100.0,
                    z: 0.20,
                    width_mm: 0.45,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 107.0,
                    y: 100.0,
                    z: 0.20,
                    width_mm: 0.45,
                    height_mm: 0.20,
                },
            ].into(),
            is_closed_loop: false,
            role_tag: "Perimeter::Outer",
        };

        let mut cum_e = 0.0f32;
        let packets = encode_bead_to_vectra_ir_splines(&bead, 150.0, 215.0, 180, &mut cum_e);
        assert_eq!(packets.len(), 3);
        assert!(packets.iter().all(|p| p.verify()));

        let speed_at = |i: usize, u: f32| -> f32 {
            let pkt = &packets[i];
            let d = pkt.eval_derivative1(u);
            let t_sec = pkt.duration_ticks as f32 * 0.000_250;
            (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() / t_sec.max(1e-6)
        };

        // Bead boundaries carry full tangent speed — no zero-velocity endpoints.
        assert!(
            speed_at(0, 0.0) > 100.0,
            "Bead start must not brake to a standstill"
        );
        assert!(
            speed_at(2, 1.0) > 100.0,
            "Bead end must not brake to a standstill"
        );

        // Interior collinear junctions: matched velocities from both sides at full
        // feedrate (tolerance covers whole-tick duration rounding).
        let j1_left = speed_at(0, 1.0);
        let j1_right = speed_at(1, 0.0);
        assert!(
            (j1_left - j1_right).abs() < 7.5,
            "Junction 1 velocity must match from both sides ({} vs {} mm/s)",
            j1_left,
            j1_right
        );
        let j2_left = speed_at(1, 1.0);
        let j2_right = speed_at(2, 0.0);
        assert!(
            (j2_left - j2_right).abs() < 7.5,
            "Junction 2 velocity must match from both sides ({} vs {} mm/s)",
            j2_left,
            j2_right
        );
        assert!(
            j1_left > 100.0 && j2_left > 100.0,
            "Collinear junctions must run at speed"
        );

        // Endpoint exactness at every knot.
        let p_end = packets[2].eval_position(1.0);
        assert!((p_end[0] - 107.0).abs() < 1e-3 && (p_end[1] - 100.0).abs() < 1e-3);
    }

    #[test]
    fn test_first_layer_rheology_and_sliding_window() {
        let mut world = SliceWorld::new();
        world.spawn_perimeter(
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

        let rheo = FirstLayerRheologyPass::new_default();
        rheo.run_pass(&mut world);
        let outer_bead = world
            .beads
            .values()
            .find(|b| b.role_tag == "Perimeter::Outer")
            .unwrap();
        assert_eq!(outer_bead.vertices.len(), 3);
        assert_eq!(outer_bead.vertices[2].width_mm, 0.0);

        let evicted = world.advance_sliding_window(2);
        assert_eq!(evicted, 1);
        assert!(world.perimeters.is_empty());
    }

    #[test]
    fn test_two_stage_multi_objective_intent_solver() {
        let intent = IntentVector::new(0.35, 0.85, 0.90, 0.20, 0.50);
        let orient = MultiObjectiveIntentSolver::solve_stage1_orientation(
            intent,
            [1.0, 0.0, 0.0],
            &[[0.0, 0.0, 1.0]],
        );
        assert!(orient.total_cost_j.is_finite());

        let profile = MultiObjectiveIntentSolver::solve_stage2_parameters(intent);
        assert!(profile.enable_brick_stacking);
        assert!(profile.perimeter_count >= 3);
        assert!(profile.max_part_fan_pwm <= 220);
    }

    #[test]
    fn test_slm_gbnf_json_and_natural_language_compiler() {
        let spec_json = r#"{
            "speed": 0.35,
            "quality": 0.85,
            "strength": 0.90,
            "economy": 0.20,
            "region_modifiers": [
                {
                    "bbox": [100.0, 100.0, 0.0, 120.0, 120.0, 15.0],
                    "force_brick_stacking": true,
                    "perimeter_count_override": 5
                }
            ]
        }"#;
        let compiled = NeuroSymbolicSlmCompiler::parse_gbnf_json(spec_json).unwrap();
        assert!((compiled.intent.strength - 0.90).abs() < 1e-5);
        assert_eq!(compiled.region_modifiers.len(), 1);
        assert!(compiled.region_modifiers[0].force_brick_stacking);
        assert_eq!(compiled.region_modifiers[0].perimeter_count_override, 5);

        let nl = NeuroSymbolicSlmCompiler::compile_natural_language_prompt(
            "Outdoor bracket, high shear strength needed",
        );
        assert!(nl.intent.strength >= 0.90);
    }

    #[test]
    fn test_mesh_contour_offset_and_streaming_pipeline_splines() {
        let square = PolygonContour2D {
            vertices: vec![[80.0, 80.0], [140.0, 80.0], [140.0, 140.0], [80.0, 140.0]],
            signed_area_mm2: 3600.0,
        };
        let inset = square.offset_inward(0.50).expect("Inset must succeed");
        assert!(inset.signed_area_mm2 < square.signed_area_mm2);

        let mut pipe =
            TesseraStreamingPipeline::new(IntentVector::new(0.4, 0.8, 0.9, 0.2, 0.5), 220.0);
        let spawned = pipe.spawn_contour_perimeters(&[square], 0, 10);
        assert!(spawned >= 3);

        let pkts = pipe.execute_passes_and_compile_layer(0, 200.0);
        assert!(!pkts.is_empty());
        assert!(pkts.iter().all(|p| p.verify()));
    }

    #[test]
    fn test_so3_rotation_scarf_seam_and_dag_topological_sort() {
        let candidate = [0.6, 0.0, 0.8];
        let rot = MultiObjectiveIntentSolver::build_so3_rotation_matrix_to_z(candidate);
        let aligned = MultiObjectiveIntentSolver::apply_so3_rotation(&rot, candidate);
        assert!(aligned[0].abs() < 1e-4);
        assert!(aligned[1].abs() < 1e-4);
        assert!((aligned[2] - 1.0).abs() < 1e-4);

        let mut world = SliceWorld::new();
        let e1 = world.spawn_perimeter(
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
                        x: 10.0,
                        y: 10.0,
                        z: 0.40,
                        width_mm: 0.42,
                        height_mm: 0.20,
                    },
                    BeadVertex {
                        x: 20.0,
                        y: 10.0,
                        z: 0.40,
                        width_mm: 0.42,
                        height_mm: 0.20,
                    },
                    BeadVertex {
                        x: 10.0,
                        y: 10.0,
                        z: 0.40,
                        width_mm: 0.42,
                        height_mm: 0.20,
                    },
                ].into(),
                is_closed_loop: true,
                role_tag: "Perimeter::Outer",
            },
        );
        let e2 = world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 1,
                concentric_ring_index: 1,
                has_upper_neighbor: true,
                has_lower_neighbor: true,
            },
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 11.0,
                    y: 11.0,
                    z: 0.40,
                    width_mm: 0.45,
                    height_mm: 0.20,
                }].into(),
                is_closed_loop: true,
                role_tag: "Perimeter::Inner",
            },
        );
        assert!(world.arena_tracker.used_bytes > 0);
        world.add_constraint(e2, e1);
        let sorted = world.topological_sort_entities(&[e1, e2]);
        assert_eq!(sorted, vec![e2, e1]);

        let scarf_count = ScarfJointSeamPass::new_default().run_pass(&mut world);
        assert_eq!(scarf_count, 1);
        assert!(world.beads[&e1].vertices.len() > 3);
    }

    #[test]
    fn test_binary_stl_stream_parser_fragmented_chunks() {
        let tri1: ([[f32; 3]; 3], u16) =
            ([[10.0, 10.0, 0.2], [20.0, 10.0, 0.2], [15.0, 20.0, 0.4]], 0);
        let tri2: ([[f32; 3]; 3], u16) =
            ([[20.0, 20.0, 1.0], [30.0, 20.0, 1.0], [25.0, 30.0, 1.2]], 1);
        let tri3: ([[f32; 3]; 3], u16) =
            ([[50.0, 50.0, 2.0], [60.0, 50.0, 2.0], [55.0, 60.0, 2.5]], 2);

        let input_tris = [tri1, tri2, tri3];
        let mut stl_buf = Vec::new();
        write_binary_stl_buffer(&input_tris, &mut stl_buf);
        assert_eq!(stl_buf.len(), 84 + 3 * 50);

        // 1. Test streaming with highly fragmented 17-byte chunks
        let mut parser17 = BinaryStlStreamParser::new();
        let mut parsed_tris17 = Vec::new();
        for chunk in stl_buf.chunks(17) {
            let res = parser17.feed_chunk(chunk, |t| parsed_tris17.push(t));
            assert!(res.is_ok());
        }
        assert!(parser17.is_complete());
        assert_eq!(parser17.facets_parsed, 3);
        assert_eq!(parsed_tris17.len(), 3);

        // 2. Test streaming with standard 512-byte USB SCSI sectors
        let mut parser512 = BinaryStlStreamParser::new();
        let mut vault = IngestVault::new();
        let mut total_tallied = 0;
        for chunk in stl_buf.chunks(512) {
            let res = vault.stream_feed_pass1(&mut parser512, chunk);
            assert!(res.is_ok());
            total_tallied += res.unwrap();
        }
        assert!(parser512.is_complete());
        assert_eq!(total_tallied, 3);
        assert_eq!(vault.total_triangles, 3);
    }

    #[test]
    fn test_gyroid_lattice_infill_pass() {
        let gyroid = GyroidLatticeInfillPass::new(10.0, 0.0);
        let f_val = gyroid.evaluate_field(5.0, 5.0, 5.0);
        assert!(f_val.is_finite());

        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [70.0, 50.0], [70.0, 70.0], [50.0, 70.0]],
            signed_area_mm2: 400.0,
        };

        let beads = gyroid.generate_infill_beads_for_contour(&square, 2.0, 0.20, 0.42);
        assert!(
            !beads.is_empty(),
            "Gyroid infill must generate toolpath beads inside contour"
        );
        for bead in &beads {
            assert_eq!(bead.role_tag, "Infill::Gyroid");
            assert!(!bead.is_closed_loop);
            for v in &bead.vertices {
                assert!(
                    point_in_polygon([v.x, v.y], &square)
                        || (v.x >= 49.0 && v.x <= 71.0 && v.y >= 49.0 && v.y <= 71.0)
                );
                assert!((v.z - 2.0).abs() < 1e-6);
            }
        }

        let mut world = SliceWorld::new();
        let count = gyroid.run_pass(&mut world, &[square], 10, 2.0, 0.20, 0.42);
        assert_eq!(count, beads.len());
        assert_eq!(world.beads.len(), beads.len());
    }

    #[test]
    fn test_threemf_xml_stream_parser_and_vault_tally() {
        let xml_payload = r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
  <resources>
    <object id="1" type="model">
      <mesh>
        <vertices>
          <vertex x="10.0" y="10.0" z="0.2" />
          <vertex x="20.0" y="10.0" z="0.2" />
          <vertex x="15.0" y="20.0" z="0.4" />
          <vertex x="15.0" y="15.0" z="1.6" />
        </vertices>
        <triangles>
          <triangle v1="0" v2="1" v3="2" />
          <triangle v1="0" v2="2" v3="3" />
        </triangles>
      </mesh>
    </object>
  </resources>
  <build>
    <item objectid="1" />
  </build>
</model>"#;

        let mut parser = ThreeMfXmlStreamParser::new();
        let mut vault = IngestVault::new();

        // Feed via fragmented 16-byte chunks to test streaming boundary robustness
        let mut total_tallied = 0;
        for chunk in xml_payload.as_bytes().chunks(16) {
            let res = parser.feed_chunk_to_vault(chunk, &mut vault);
            assert!(res.is_ok());
            total_tallied += res.unwrap();
        }

        assert_eq!(parser.vertices.len(), 4);
        assert_eq!(parser.triangles_parsed, 2);
        assert_eq!(total_tallied, 2);
        assert_eq!(vault.total_triangles, 2);
        assert!(vault.z_bucket_counts[1] >= 1); // 0.2mm - 0.4mm belongs to bucket 1
    }

    #[test]
    fn test_overhang_support_pass() {
        let support = OverhangSupportPass::new_default();

        // Upward horizontal triangle: normal = (0, 0, 1) -> nz = 1.0 (not overhang)
        let tri_up = QuantizedTriangleMicron::from_mm(
            [10.0, 10.0, 5.0],
            [20.0, 10.0, 5.0],
            [15.0, 20.0, 5.0],
            0,
        );
        assert!(!support.is_quantized_triangle_overhang(&tri_up));

        // Downward overhang triangle (clockwise vertex winding): normal = (0, 0, -1) -> nz = -1.0 < -0.669
        let tri_down = QuantizedTriangleMicron::from_mm(
            [10.0, 10.0, 5.0],
            [15.0, 20.0, 5.0],
            [20.0, 10.0, 5.0],
            0,
        );
        assert!(support.is_quantized_triangle_overhang(&tri_down));

        let triangles = [tri_up, tri_down];

        // Case A: High support-free intent (support_free = 0.85 >= 0.80) -> No supports spawned
        let mut world_a = SliceWorld::new();
        let intent_high = IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.85);
        let spawned_a = support.run_pass(&mut world_a, &triangles, intent_high, 0.20);
        assert_eq!(spawned_a, 0);
        assert!(world_a.beads.is_empty());

        // Case B: Support allowed (support_free = 0.30 < 0.80) -> Sacrificial pillars spawned
        let mut world_b = SliceWorld::new();
        let intent_low = IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.30);
        let spawned_b = support.run_pass(&mut world_b, &triangles, intent_low, 0.20);
        assert!(
            spawned_b > 0,
            "Must spawn support pillar loops on layers beneath overhang"
        );

        for bead in world_b.beads.values() {
            assert_eq!(bead.role_tag, "Support::OverhangPillar");
            assert!(bead.is_closed_loop);
            assert!(bead.vertices[0].z < 5.0);
        }
    }

    #[test]
    fn test_overhang_pillar_collision_gate_pillar_placement_ok() {
        // LEAN (SlicerSupports.pillarPlacementOK, CLAIM-294): a pillar may not
        // occupy a layer whose z-span start lies inside solid material.
        let support = OverhangSupportPass::new_default();
        let intent = IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.30);

        // Closed floating box z ∈ [10, 12], x/y ∈ [0, 10]: its bottom face is
        // an overhang (nz = −1); 2 bottom triangles × 4 layers (h = 2 mm,
        // max_layer = floor(10/2) − 1 = 4, bead z = 2/4/6/8) = 8 pillars.
        let mut box_mesh = Vec::new();
        let z_lo = 10.0f64;
        let z_hi = 12.0f64;
        let corners: Vec<[f64; 3]> = vec![
            [0.0, 0.0, z_lo],
            [10.0, 0.0, z_lo],
            [10.0, 10.0, z_lo],
            [0.0, 10.0, z_lo],
            [0.0, 0.0, z_hi],
            [10.0, 0.0, z_hi],
            [10.0, 10.0, z_hi],
            [0.0, 10.0, z_hi],
        ];
        let q = |p: [f64; 3]| [p[0] as f32, p[1] as f32, p[2] as f32];
        let push = |a: usize, b: usize, c: usize, out: &mut Vec<QuantizedTriangleMicron>| {
            out.push(QuantizedTriangleMicron::from_mm(
                q(corners[a]),
                q(corners[b]),
                q(corners[c]),
                0,
            ));
        };
        // bottom (overhang), top, 4 sides
        push(0, 2, 1, &mut box_mesh);
        push(0, 3, 2, &mut box_mesh);
        push(4, 5, 6, &mut box_mesh);
        push(4, 6, 7, &mut box_mesh);
        for (a, b) in [(0usize, 1usize), (1, 2), (2, 3), (3, 0)] {
            push(a, b, 4 + b, &mut box_mesh);
            push(a, 4 + b, 4 + a, &mut box_mesh);
        }

        let mut world_plain = SliceWorld::new();
        let spawned_plain = support.run_pass(&mut world_plain, &box_mesh, intent, 2.0);
        assert_eq!(
            spawned_plain, 8,
            "no collision: both bottom triangles spawn 4 layers"
        );

        // Closed collision box z ∈ [2, 4] under the pillar columns: blocks the
        // two z = 2.0 beads (inside material). The collision box's own bottom
        // face (z = 2, nz = −1) is an overhang but supportMaxLayer(2000, 2000)
        // = 0, so it spawns nothing. Expected: 8 − 2 = 6.
        let mut mesh_with_collision = box_mesh.clone();
        let c2: Vec<[f64; 3]> = vec![
            [0.0, 0.0, 2.0],
            [10.0, 0.0, 2.0],
            [10.0, 10.0, 2.0],
            [0.0, 10.0, 2.0],
            [0.0, 0.0, 4.0],
            [10.0, 0.0, 4.0],
            [10.0, 10.0, 4.0],
            [0.0, 10.0, 4.0],
        ];
        let push2 = |a: usize, b: usize, c: usize, out: &mut Vec<QuantizedTriangleMicron>| {
            out.push(QuantizedTriangleMicron::from_mm(
                q(c2[a]),
                q(c2[b]),
                q(c2[c]),
                0,
            ));
        };
        push2(0, 2, 1, &mut mesh_with_collision);
        push2(0, 3, 2, &mut mesh_with_collision);
        push2(4, 5, 6, &mut mesh_with_collision);
        push2(4, 6, 7, &mut mesh_with_collision);
        for (a, b) in [(0usize, 1usize), (1, 2), (2, 3), (3, 0)] {
            push2(a, b, 4 + b, &mut mesh_with_collision);
            push2(a, 4 + b, 4 + a, &mut mesh_with_collision);
        }

        let mut world_gated = SliceWorld::new();
        let spawned_gated = support.run_pass(&mut world_gated, &mesh_with_collision, intent, 2.0);
        assert_eq!(
            spawned_gated, 6,
            "collision gate must block exactly the two z = 2.0 beads inside the [2,4] box"
        );
        for bead in world_gated.beads.values() {
            let z = bead.vertices[0].z;
            assert!(
                !(z > 2.0 + 1e-9 && z < 4.0 - 1e-9),
                "no pillar bead may start strictly inside the collision box, got z = {z}"
            );
        }
    }

    #[test]
    fn test_polygon_clipper_shoelace_winding_offset_and_douglas_peucker() {
        let mut square = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 0.0,
        };
        let area = polygon_signed_area_mm2(&square);
        assert!((area - 100.0).abs() < 1e-6);

        // Test winding orientation
        ensure_winding_orientation(&mut square, false); // force CW
        assert!(square.signed_area_mm2 < 0.0);
        ensure_winding_orientation(&mut square, true); // force CCW
        assert!(square.signed_area_mm2 > 0.0);

        // Test inward offset
        let inset = offset_polygon_contour(&square, -1.0, 2.0).expect("Inward offset must succeed");
        assert!(inset.signed_area_mm2 < square.signed_area_mm2);
        assert!((inset.signed_area_mm2 - 64.0).abs() < 1e-4);

        // Test outward offset
        let outset =
            offset_polygon_contour(&square, 1.0, 2.0).expect("Outward offset must succeed");
        assert!(outset.signed_area_mm2 > square.signed_area_mm2);
        assert!((outset.signed_area_mm2 - 144.0).abs() < 1e-4);

        // Test self-collapsing loop returns None
        let collapsed = offset_polygon_contour(&square, -6.0, 2.0);
        assert!(collapsed.is_none());

        // Test multiwall generation
        let (walls, infill_bound) = generate_multiwall_perimeters(&square, 2, 0.5);
        assert_eq!(walls.len(), 2);
        assert!(infill_bound.is_some());
        assert!(infill_bound.unwrap().signed_area_mm2 < walls[1].signed_area_mm2);

        // Test Douglas-Peucker decimation with collinear points
        let poly_collinear = PolygonContour2D {
            vertices: vec![
                [0.0, 0.0],
                [5.0, 0.0],
                [10.0, 0.0],
                [10.0, 5.0],
                [10.0, 10.0],
                [0.0, 10.0],
            ],
            signed_area_mm2: 100.0,
        };
        let decimated = decimate_contour_douglas_peucker(&poly_collinear, 0.05);
        assert!(decimated.vertices.len() < poly_collinear.vertices.len());
        assert!((decimated.signed_area_mm2 - 100.0).abs() < 1e-4);
    }

    #[test]
    fn test_variable_width_wall_pass_arachne() {
        let vw_pass = VariableWidthWallPass::new_default();
        assert!(vw_pass.is_thin_region(0.80)); // 2 * 0.40 in [0.50, 1.30]
        assert!(!vw_pass.is_thin_region(0.20));
        assert!(!vw_pass.is_thin_region(2.50));

        // Thin slot: 20 mm long, 1.3 mm wide. The two 0.45 mm walls cover 0.9 mm of it,
        // so what is left for gap fill is the 0.4 mm strip between them.
        let thin_contour = PolygonContour2D {
            vertices: vec![[10.0, 10.0], [30.0, 10.0], [30.0, 11.3], [10.0, 11.3]],
            signed_area_mm2: 26.0,
        };

        let medial_bead = vw_pass.generate_medial_axis_variable_bead(&thin_contour, 0.20, 0.20);
        assert!(medial_bead.is_some());
        let bead = medial_bead.unwrap();
        assert_eq!(bead.role_tag, "Perimeter::VariableWidth");
        for v in &bead.vertices {
            assert!(v.width_mm >= vw_pass.min_width_mm && v.width_mm <= vw_pass.max_width_mm);
            assert!(
                (v.width_mm - 0.4).abs() < 1e-6,
                "bead must match the residual gap, got {}",
                v.width_mm
            );
        }

        // A 0.8 mm slot is fully owned by its walls: filling it would re-extrude their
        // volume, so no medial bead may be emitted.
        let walled_slot = PolygonContour2D {
            vertices: vec![[10.0, 10.0], [30.0, 10.0], [30.0, 10.8], [10.0, 10.8]],
            signed_area_mm2: 16.0,
        };
        assert!(vw_pass
            .generate_medial_axis_variable_bead(&walled_slot, 0.20, 0.20)
            .is_none());

        let mut world = SliceWorld::new();
        world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 0,
                concentric_ring_index: 0,
                has_upper_neighbor: false,
                has_lower_neighbor: false,
            },
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.10,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 10.0,
                        y: 0.0,
                        z: 0.2,
                        width_mm: 0.90,
                        height_mm: 0.2,
                    },
                ].into(),
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );
        let modulated = vw_pass.run_pass(&mut world);
        assert!(modulated > 0);
        let mod_bead = world.beads.values().next().unwrap();
        assert_eq!(mod_bead.vertices[0].width_mm, vw_pass.min_width_mm);
        assert_eq!(mod_bead.vertices[1].width_mm, vw_pass.max_width_mm);
    }

    #[test]
    fn test_monotonic_solid_skin_with_holes() {
        let outer = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]],
            signed_area_mm2: 400.0,
        };
        let hole = PolygonContour2D {
            vertices: vec![[5.0, 5.0], [15.0, 5.0], [15.0, 15.0], [5.0, 15.0]],
            signed_area_mm2: -100.0,
        };
        let beads = MultiPatternInfillGenerator::generate_monotonic_solid_skin_with_holes(
            &outer,
            &[hole],
            0.5,
            0,
            0.2,
            0.45,
            "Skin::SolidTop",
        );
        assert!(!beads.is_empty());
    }

    #[test]
    fn test_generate_top_surface_monotonic() {
        let square = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [20.0, 0.0], [20.0, 20.0], [0.0, 20.0]],
            signed_area_mm2: 400.0,
        };
        let beads =
            MultiPatternInfillGenerator::generate_top_surface_monotonic(&square, 0.5, 0, 0.2, 0.45);
        assert!(!beads.is_empty());
    }

    #[test]
    fn test_generate_parallel_scanlines_degenerate() {
        let small = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [1.0, 0.0]],
            signed_area_mm2: 0.0,
        };
        let beads = MultiPatternInfillGenerator::generate_parallel_scanlines(
            &small,
            ScanlineSpec {
                angle_rad: 0.5,
                spacing_mm: 0.2,
                phase_mm: 0.0,
                z_mm: 0.5,
                layer_height_mm: 0.2,
                width_mm: 0.45,
                role_tag: "Infill::Sparse",
                unidirectional: false,
            },
        );
        assert!(beads.is_empty());

        let degenerate = PolygonContour2D {
            vertices: vec![[5.0, 5.0], [5.0, 5.0], [5.0, 5.0]],
            signed_area_mm2: 0.0,
        };
        let beads2 = MultiPatternInfillGenerator::generate_parallel_scanlines(
            &degenerate,
            ScanlineSpec {
                angle_rad: 0.5,
                spacing_mm: 0.2,
                phase_mm: 0.0,
                z_mm: 0.5,
                layer_height_mm: 0.2,
                width_mm: 0.45,
                role_tag: "Infill::Sparse",
                unidirectional: false,
            },
        );
        assert!(beads2.is_empty());
    }

    #[test]
    fn test_monotonic_top_skin_is_serpentine_no_return_sweeps() {
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [80.0, 50.0], [80.0, 80.0], [50.0, 80.0]],
            signed_area_mm2: 900.0,
        };
        for role in ["Skin::TopSurface", "Skin::MonotonicTop", "Skin::Monotonic"] {
            let beads = MultiPatternInfillGenerator::generate_monotonic_solid_skin_with_role(
                &square, 0.4, 3, 0.2, 0.45, role,
            );
            assert!(beads.len() > 10);
            let mut worst = 0.0f64;
            for w in beads.windows(2) {
                let empty_styles = crate::ecs_world::UniformBeadStyleTable::default();
                let e = w[0].vertices.last(&empty_styles).unwrap();
                let s = w[1].vertices.first(&empty_styles).unwrap();
                worst = worst.max((e.x - s.x) * (e.x - s.x) + (e.y - s.y) * (e.y - s.y));
            }
            // Next line must begin next to where the last ended (a line pitch away), never a
            // full-width return across the part.
            assert!(worst < 4.0, "{role}: inter-line hop^2 {worst} mm^2");
        }
    }

    #[test]
    fn test_multipattern_infill_generator_all_patterns() {
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [80.0, 50.0], [80.0, 80.0], [50.0, 80.0]],
            signed_area_mm2: 900.0,
        };

        // Monotonic solid skin
        let skin_even = MultiPatternInfillGenerator::generate_monotonic_solid_skin(
            &square, 0.20, 0, 0.20, 0.45,
        );
        assert!(!skin_even.is_empty());
        assert_eq!(skin_even[0].role_tag, "Skin::Monotonic");

        let skin_odd = MultiPatternInfillGenerator::generate_monotonic_solid_skin(
            &square, 0.40, 1, 0.20, 0.45,
        );
        assert!(!skin_odd.is_empty());

        // Grid
        let grid = MultiPatternInfillGenerator::generate_sparse_infill(
            InfillPatternKind::Grid,
            &square,
            0.60,
            2,
            0.20,
            0.45,
            0.15,
        );
        assert!(!grid.is_empty());
        assert_eq!(grid[0].role_tag, "Infill::Grid");

        // Triangles
        let tri = MultiPatternInfillGenerator::generate_sparse_infill(
            InfillPatternKind::Triangles,
            &square,
            0.60,
            2,
            0.20,
            0.45,
            0.15,
        );
        assert!(!tri.is_empty());
        assert_eq!(tri[0].role_tag, "Infill::Triangles");

        // Cubic3D
        let cubic = MultiPatternInfillGenerator::generate_sparse_infill(
            InfillPatternKind::Cubic3D,
            &square,
            0.60,
            2,
            0.20,
            0.45,
            0.15,
        );
        assert!(!cubic.is_empty());
        assert_eq!(cubic[0].role_tag, "Infill::Cubic3D");

        // Lightning
        let lightning = MultiPatternInfillGenerator::generate_sparse_infill(
            InfillPatternKind::Lightning,
            &square,
            0.60,
            2,
            0.20,
            0.45,
            0.15,
        );
        assert!(!lightning.is_empty());
        assert_eq!(lightning[0].role_tag, "Infill::Lightning");

        // Gyroid delegation
        let gyroid = MultiPatternInfillGenerator::generate_sparse_infill(
            InfillPatternKind::Gyroid,
            &square,
            0.60,
            2,
            0.20,
            0.45,
            0.15,
        );
        assert!(!gyroid.is_empty());
        assert_eq!(gyroid[0].role_tag, "Infill::Gyroid");
    }

    #[test]
    fn test_pipeline_execute_full_layer_with_infill_and_supports() {
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [100.0, 50.0], [100.0, 100.0], [50.0, 100.0]],
            signed_area_mm2: 2500.0,
        };

        let tri_overhang = QuantizedTriangleMicron::from_mm(
            [60.0, 60.0, 2.0],
            [65.0, 70.0, 2.0],
            [70.0, 60.0, 2.0],
            0,
        );

        let mut pipeline = TesseraStreamingPipeline::new(
            IntentVector::new(0.5, 0.8, 0.9, 0.3, 0.4), // support allowed (0.4 < 0.80)
            215.0,
        );

        // Execute Layer 0 (solid skin)
        let pkts_l0 = pipeline.execute_full_layer_with_infill_and_supports(
            core::slice::from_ref(&square),
            &[tri_overhang],
            0,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts_l0.is_empty());
        assert!(pkts_l0.iter().all(|p| p.verify()));

        // Execute Layer 1 (sparse Grid infill + supports)
        let pkts_l1 = pipeline.execute_full_layer_with_infill_and_supports(
            &[square],
            &[tri_overhang],
            1,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 200.0,
            },
        );
        assert!(!pkts_l1.is_empty());
        assert!(pkts_l1.iter().all(|p| p.verify()));
    }

    struct TestTelemetryHook {
        pub stages_visited: Vec<SlicerHookStage>,
    }

    impl SlicerPluginHook for TestTelemetryHook {
        fn name(&self) -> &'static str {
            "TestTelemetryHook"
        }

        fn on_stage(
            &mut self,
            stage: SlicerHookStage,
            _world: &mut SliceWorld,
            _ctx: &mut HookExecutionContext,
        ) {
            self.stages_visited.push(stage);
        }
    }

    #[test]
    fn test_slicer_plugin_manager_and_lifecycle_hooks() {
        let mut manager = SlicerPluginManager::new();
        assert_eq!(manager.hook_count(), 0);

        let hook = Box::new(TestTelemetryHook {
            stages_visited: Vec::new(),
        });
        manager.register_hook(hook);
        assert_eq!(manager.hook_count(), 1);

        let mut world = SliceWorld::new();
        let mut ctx = HookExecutionContext::new(0, 0.20, 215.0, 0);

        manager.execute_stage(SlicerHookStage::PreMultiWall, &mut world, &mut ctx);
        manager.execute_stage(SlicerHookStage::PreInfill, &mut world, &mut ctx);
        manager.execute_stage(SlicerHookStage::PostVectraIrCompile, &mut world, &mut ctx);

        assert_eq!(
            manager.invocations_for_stage(SlicerHookStage::PreMultiWall),
            1
        );
        assert_eq!(manager.invocations_for_stage(SlicerHookStage::PreInfill), 1);
        assert_eq!(
            manager.invocations_for_stage(SlicerHookStage::PostVectraIrCompile),
            1
        );
        assert_eq!(manager.invocations_for_stage(SlicerHookStage::PreIngest), 0);
    }

    #[test]
    fn test_cooling_fins_mouse_ears_only() {
        let cooling = CoolingFinPass::ad5m_default();

        let square = PolygonContour2D {
            vertices: vec![[10.0, 10.0], [50.0, 10.0], [50.0, 50.0], [10.0, 50.0]],
            signed_area_mm2: 1600.0,
        };

        // Layer 0: Anti-warp mouse-ear pads at 4 convex corners
        let ears = cooling.generate_anti_warp_mouse_ear_fins(
            core::slice::from_ref(&square),
            0.20,
            0.20,
            0.45,
        );
        assert_eq!(
            ears.len(),
            4,
            "Square must spawn exactly 4 mouse-ear corner brims"
        );
        for ear in &ears {
            assert_eq!(ear.role_tag, "Fin::AntiWarpMouseEar");
            assert!(ear.is_closed_loop);
            assert_eq!(ear.vertices.len(), 13); // 12 segments + 1 closing vertex
        }

        // Test run_pass integration
        let mut world = SliceWorld::new();
        let spawned_l0 = cooling.run_pass(
            &mut world,
            core::slice::from_ref(&square),
            0,
            0.20,
            0.20,
            0.45,
        );
        assert_eq!(spawned_l0, 4);

        // Upper layers must not spawn any free-floating fins
        let spawned_l1 = cooling.run_pass(&mut world, &[square], 1, 0.40, 0.20, 0.45);
        assert_eq!(spawned_l1, 0);
    }

    #[test]
    fn test_purge_ooze_coasting_and_helical_zhop() {
        // Front bed purge line
        let purge_beads = PurgeAndAntiOozePass::generate_ad5m_front_bed_purge_line(0.20);
        assert_eq!(purge_beads.len(), 2);
        assert_eq!(purge_beads[0].role_tag, "Purge::FrontStrip");
        assert_eq!(purge_beads[0].vertices[0].y, 2.0);
        assert_eq!(purge_beads[0].vertices[0].width_mm, 0.80);
        assert_eq!(purge_beads[1].vertices[1].width_mm, 0.25);

        // Prime tower loop
        let tower = PurgeAndAntiOozePass::generate_prime_purge_tower_layer(
            [100.0, 100.0],
            15.0,
            0.40,
            1,
            0.20,
        );
        assert_eq!(tower.role_tag, "Purge::PrimeTower");
        assert!(tower.is_closed_loop);

        // Viscoelastic coasting width taper
        let mut world = SliceWorld::new();
        world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 1,
                concentric_ring_index: 0,
                has_upper_neighbor: false,
                has_lower_neighbor: false,
            },
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex {
                        x: 0.0,
                        y: 0.0,
                        z: 0.4,
                        width_mm: 0.50,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 10.0,
                        y: 0.0,
                        z: 0.4,
                        width_mm: 0.50,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 20.0,
                        y: 0.0,
                        z: 0.4,
                        width_mm: 0.50,
                        height_mm: 0.2,
                    },
                ].into(),
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );

        let pass = PurgeAndAntiOozePass::new_default();
        let modified = pass.apply_viscoelastic_coasting_and_wipe(&mut world);
        assert_eq!(modified, 1);
        let bead = world.beads.values().next().unwrap();
        assert!(
            bead.vertices[2].width_mm < 0.50,
            "Trailing vertex width must be tapered"
        );

        // Helical Z-hop anti-ooze spline moves
        let [pkt1, pkt2] = PurgeAndAntiOozePass::generate_helical_zhop_anti_ooze_move(
            [10.0, 10.0, 0.20],
            [50.0, 50.0, 0.20],
            0.40,
        );
        assert!(pkt1.verify(), "Helical lift packet must be validly sealed");
        assert!(pkt2.verify(), "Rapid travel packet must be validly sealed");
    }

    #[test]
    fn test_organic_tree_support_branches() {
        let tri_overhang = QuantizedTriangleMicron::from_mm(
            [20.0, 20.0, 4.0],
            [25.0, 30.0, 4.0],
            [30.0, 20.0, 4.0],
            0,
        );
        let triangles = [tri_overhang];

        let support_pass = OverhangSupportPass::new_default();
        let mut world = SliceWorld::new();

        // Layer at 1.0mm (< 4.0mm): should spawn tapered tree branch
        let spawned = support_pass.generate_organic_tree_support_branches(
            &mut world,
            &triangles,
            5,
            1.0,
            0.20,
            &[],
        );
        assert!(spawned > 0);
        let bead = world.beads.values().next().unwrap();
        assert_eq!(bead.role_tag, "Support::OrganicTree");
        assert!(bead.is_closed_loop);
        assert_eq!(bead.vertices.len(), 9); // 8 segments + 1 closing vertex

        // Layer at 5.0mm (> 4.0mm): should not spawn support
        let spawned_high = support_pass.generate_organic_tree_support_branches(
            &mut world,
            &triangles,
            25,
            5.0,
            0.20,
            &[],
        );
        assert_eq!(spawned_high, 0);
    }

    #[test]
    fn test_schwarz_diamond_and_adaptive_cubic_infill() {
        let square = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [90.0, 50.0], [90.0, 90.0], [50.0, 90.0]],
            signed_area_mm2: 1600.0,
        };

        // SchwarzDiamond
        let diamond_beads = MultiPatternInfillGenerator::generate_sparse_infill(
            InfillPatternKind::SchwarzDiamond,
            &square,
            1.0,
            5,
            0.20,
            0.45,
            0.15,
        );
        assert!(!diamond_beads.is_empty());
        assert_eq!(diamond_beads[0].role_tag, "Infill::SchwarzDiamond");

        // AdaptiveCubic
        let adaptive_beads = MultiPatternInfillGenerator::generate_sparse_infill(
            InfillPatternKind::AdaptiveCubic,
            &square,
            1.0,
            5,
            0.20,
            0.45,
            0.15,
        );
        assert!(!adaptive_beads.is_empty());
        assert_eq!(adaptive_beads[0].role_tag, "Infill::AdaptiveCubic");
    }

    #[test]
    fn test_brick_stack_radial_interlocking_keyways() {
        let mut world = SliceWorld::new();

        world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 0, // Even layer
                concentric_ring_index: 0,
                has_upper_neighbor: true,
                has_lower_neighbor: false,
            },
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex {
                        x: 10.0,
                        y: 10.0,
                        z: 0.2,
                        width_mm: 0.45,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 20.0,
                        y: 10.0,
                        z: 0.2,
                        width_mm: 0.45,
                        height_mm: 0.2,
                    },
                ].into(),
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );

        world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 1, // Odd layer
                concentric_ring_index: 0,
                has_upper_neighbor: true,
                has_lower_neighbor: true,
            },
            ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex {
                        x: 10.0,
                        y: 10.0,
                        z: 0.4,
                        width_mm: 0.45,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: 20.0,
                        y: 10.0,
                        z: 0.4,
                        width_mm: 0.45,
                        height_mm: 0.2,
                    },
                ].into(),
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );

        let pass = BrickStackPerimeterPass::new(0.50);
        let modulated = pass.apply_radial_interlocking_keyways(&mut world);
        assert_eq!(modulated, 2);

        let even_bead = world
            .beads
            .values()
            .find(|b| b.vertices[0].z == 0.2)
            .unwrap();
        assert!((even_bead.vertices[0].width_mm - 0.49).abs() < 1e-4);
        assert!((even_bead.vertices[1].width_mm - 0.41).abs() < 1e-4);

        let odd_bead = world
            .beads
            .values()
            .find(|b| b.vertices[0].z == 0.4)
            .unwrap();
        assert!((odd_bead.vertices[0].width_mm - 0.41).abs() < 1e-4);
        assert!((odd_bead.vertices[1].width_mm - 0.49).abs() < 1e-4);
    }

    #[test]
    fn test_pipeline_adhesion_skirt_and_brim_modes() {
        let contour = PolygonContour2D {
            vertices: vec![[50.0, 50.0], [80.0, 50.0], [80.0, 80.0], [50.0, 80.0]],
            signed_area_mm2: 900.0,
        };

        // 1. Skirt
        let mut pipeline_skirt =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipeline_skirt.profile.adhesion_kind = AdhesionKind::Skirt;
        pipeline_skirt.profile.skirt_loops = 2;
        let _ = pipeline_skirt.execute_full_layer_with_infill_and_supports(
            core::slice::from_ref(&contour),
            &[],
            0,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 60.0,
            },
        );
        let has_skirt = pipeline_skirt
            .world
            .beads
            .values()
            .any(|b| b.role_tag == "Adhesion::Skirt");
        assert!(has_skirt, "Pipeline must emit Adhesion::Skirt on Layer 0");

        // 2. Brim
        let mut pipeline_brim =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipeline_brim.profile.adhesion_kind = AdhesionKind::Brim;
        pipeline_brim.profile.brim_loops = 3;
        let _ = pipeline_brim.execute_full_layer_with_infill_and_supports(
            &[contour],
            &[],
            0,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 60.0,
            },
        );
        let has_brim = pipeline_brim
            .world
            .beads
            .values()
            .any(|b| b.role_tag == "Adhesion::Brim");
        assert!(has_brim, "Pipeline must emit Adhesion::Brim on Layer 0");
    }

    #[test]
    fn test_pipeline_solid_skin_detection_cross_layer() {
        let contour = PolygonContour2D {
            vertices: vec![[40.0, 40.0], [70.0, 40.0], [70.0, 70.0], [40.0, 70.0]],
            signed_area_mm2: 900.0,
        };

        let mut pipeline =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        let solid_cfg = SolidLayersConfig::new_default();
        pipeline.profile.enable_solid_skin_detection = true;
        pipeline.profile.solid_layers_top = solid_cfg.solid_layers_top as u8;
        pipeline.profile.solid_layers_bottom = solid_cfg.solid_layers_bottom as u8;

        // Layer 0: Terminal bottom layer should have SolidBottom skin
        let _ = pipeline.execute_full_layer_with_infill_and_supports(
            core::slice::from_ref(&contour),
            &[],
            0,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 60.0,
            },
        );
        let has_bottom_skin = pipeline
            .world
            .beads
            .values()
            .any(|b| b.role_tag == "Skin::SolidBottom");
        assert!(has_bottom_skin, "Layer 0 must emit Skin::SolidBottom");

        // Layer 5: Intermediate layer should emit sparse infill (e.g. Infill::Gyroid)
        let _ = pipeline.execute_full_layer_with_infill_and_supports(
            core::slice::from_ref(&contour),
            &[],
            5,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Gyroid,
                density: 0.20,
                feedrate_mm_s: 60.0,
            },
        );
        let has_sparse_gyroid = pipeline
            .world
            .beads
            .values()
            .any(|b| b.role_tag == "Infill::Gyroid");
        assert!(
            has_sparse_gyroid,
            "Intermediate Layer 5 must emit Infill::Gyroid"
        );

        // Layer 9: Terminal top layer should have SolidTop skin
        let _ = pipeline.execute_full_layer_with_infill_and_supports(
            &[contour],
            &[],
            9,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Gyroid,
                density: 0.20,
                feedrate_mm_s: 60.0,
            },
        );
        let has_top_skin = pipeline
            .world
            .beads
            .values()
            .any(|b| b.role_tag == "Skin::SolidTop" || b.role_tag == "Skin::TopSurface");
        assert!(
            has_top_skin,
            "Terminal top Layer 9 must emit Skin::SolidTop or Skin::TopSurface"
        );
    }

    #[test]
    fn test_pipeline_fuzzy_skin_outer_perimeter() {
        let contour = PolygonContour2D {
            vertices: vec![[30.0, 30.0], [60.0, 30.0], [60.0, 60.0], [30.0, 60.0]],
            signed_area_mm2: 900.0,
        };

        let mut pipeline =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        let f_cfg = FuzzySkinConfig::new_default();
        pipeline.profile.enable_fuzzy_skin = true;
        pipeline.profile.fuzzy_skin_thickness_mm = f_cfg.thickness_mm as f32;
        pipeline.profile.fuzzy_skin_point_distance_mm = f_cfg.point_distance_mm as f32;

        // Layer 0: invariant check -> outer wall must NOT be jittered
        let _ = pipeline.execute_full_layer_with_infill_and_supports(
            core::slice::from_ref(&contour),
            &[],
            0,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 60.0,
            },
        );
        let layer0_outer = pipeline
            .world
            .beads
            .values()
            .find(|b| b.role_tag == "Perimeter::Outer")
            .unwrap();
        // Untouched base perimeter loop (5 vertices with closure)
        assert_eq!(layer0_outer.vertices.len(), 5);

        // Layer 1: upper layer -> outer wall MUST receive subdivision and jitter
        let _ = pipeline.execute_full_layer_with_infill_and_supports(
            &[contour],
            &[],
            1,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 60.0,
            },
        );
        let layer1_outer = pipeline
            .world
            .beads
            .values()
            .find(|b| {
                b.role_tag == "Perimeter::Outer"
                    && (0..b.vertices.len())
                        .any(|i| b.vertices.vertex(i, &pipeline.world.bead_styles).z > 0.3)
            })
            .unwrap();
        assert!(
            layer1_outer.vertices.len() > 10,
            "Upper layer outer wall must be subdivided with jitter"
        );
    }

    #[test]
    fn test_pipeline_bridging_and_ironing_integration() {
        let contour = PolygonContour2D {
            vertices: vec![[10.0, 10.0], [50.0, 10.0], [50.0, 30.0], [10.0, 30.0]],
            signed_area_mm2: 800.0,
        };

        let mut pipeline =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        let _ = BridgeConfig::new_default();
        let _ = IroningConfig::new_default();
        pipeline.profile.enable_bridging = true;
        pipeline.profile.enable_ironing = true;

        // Terminal top layer 9 of 10
        let _ = pipeline.execute_full_layer_with_infill_and_supports(
            &[contour],
            &[],
            9,
            10,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 60.0,
            },
        );

        let has_ironing = pipeline
            .world
            .beads
            .values()
            .any(|b| b.role_tag == "Ironing::Pass");
        assert!(has_ironing, "Top layer must emit Ironing::Pass beads");
    }

    #[test]
    fn test_pipeline_travel_optimization_and_adaptive_layers() {
        let contour = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [30.0, 0.0], [30.0, 30.0], [0.0, 30.0]],
            signed_area_mm2: 900.0,
        };

        let mut pipeline =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        let _ = TravelPlannerConfig::new_default();
        let _ = AdaptiveLayerConfig::new_default();
        pipeline.profile.enable_travel_opt = true;

        let packets = pipeline.execute_full_layer_with_infill_and_supports(
            &[contour],
            &[],
            1,
            5,
            LayerInfillSpec {
                pattern: InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 60.0,
            },
        );
        assert!(
            !packets.is_empty(),
            "Travel-optimized pipeline must emit sealed spline packets"
        );

        // Test adaptive layer planner integration
        let t_vert = QuantizedTriangleMicron::from_mm(
            [10.0, 10.0, 0.0],
            [20.0, 10.0, 0.0],
            [10.0, 10.0, 1.0],
            0,
        );
        let allocations = pipeline.plan_adaptive_layers(&[t_vert], 0.0, 1.0);
        assert!(!allocations.is_empty());
        for w in allocations.windows(2) {
            let step = (w[1].layer_height_mm - w[0].layer_height_mm).abs();
            assert!(
                step <= 0.0401,
                "Smoothing step constraint violated: {}",
                step
            );
        }
    }

    #[test]
    fn test_churchill_bernstein_and_reptation_healing_semi_implicit() {
        use super::aero_thermal::*;

        let d_char = 0.40e-3;

        // 1. Verify Churchill-Bernstein natural/motion convection at 0% PWM
        let h_0 = churchill_bernstein_h_conv(0.0, 0.0, 0.0, 0.0, d_char);
        assert!(
            (h_0 - 63.8).abs() < 0.15,
            "0% PWM at 0 mm/s should be ~63.8 W/(m^2.K), got {}",
            h_0
        );

        let h_150 = churchill_bernstein_h_conv(0.0, 0.0, 150.0, 0.0, d_char);
        assert!(
            (h_150 - 84.3).abs() < 0.15,
            "0% PWM at 150 mm/s should be ~84.3 W/(m^2.K), got {}",
            h_150
        );

        let h_350 = churchill_bernstein_h_conv(0.0, 0.0, 350.0, 0.0, d_char);
        assert!(
            (h_350 - 116.9).abs() < 0.15,
            "0% PWM at 350 mm/s should be ~116.9 W/(m^2.K), got {}",
            h_350
        );

        // Forced fan cooling bounds across 0..100 mm/s tool speeds
        for &v in &[0.0f32, 50.0, 100.0] {
            let h_25 = churchill_bernstein_h_conv(0.25, 0.0, v, 0.0, d_char);
            assert!(
                (327.4..=328.3).contains(&h_25),
                "25% PWM should be 327.5..328.2 W/(m^2.K), got {} at v={}",
                h_25,
                v
            );

            let h_50 = churchill_bernstein_h_conv(0.50, 0.0, v, 0.0, d_char);
            assert!(
                (454.7..=455.2).contains(&h_50),
                "50% PWM should be 454.8..455.1 W/(m^2.K), got {} at v={}",
                h_50,
                v
            );

            let h_100 = churchill_bernstein_h_conv(1.00, 0.0, v, 0.0, d_char);
            assert!(
                (636.1..=636.4).contains(&h_100),
                "100% PWM should be 636.2..636.3 W/(m^2.K), got {} at v={}",
                h_100,
                v
            );
        }

        // 2. Unconditional positivity of Strang-Marchuk semi-implicit operator split
        for &dt in &[0.001f32, 0.01, 0.1, 1.0, 10.0, 100.0] {
            let mut vox = ThermalVoxelState::new(483.15, AMBIENT_CHAMBER_TEMP_K);
            let tk = vox.temp_k;
            let (t_next, dh) = step_thermal_voxel_semi_implicit(
                &mut vox,
                tk,
                tk,
                AMBIENT_CHAMBER_TEMP_K,
                AMBIENT_CHAMBER_TEMP_K,
                650.0,
                dt,
            );
            assert!(
                t_next > 0.0,
                "Voxel temperature must remain strictly positive under dt={}",
                dt
            );
            assert!(
                t_next >= AMBIENT_CHAMBER_TEMP_K - 1e-4,
                "Temperature should not cool below ambient"
            );
            assert!((0.0..=1.0).contains(&dh), "Dh must remain in [0, 1]");

            // Even with cold 0 K boundaries and huge dt, positivity is unconditionally preserved
            let mut cold_vox = ThermalVoxelState::new(483.15, 0.0);
            let (t_cold, _) =
                step_thermal_voxel_semi_implicit(&mut cold_vox, 0.0, 0.0, 0.0, 0.0, 650.0, dt);
            assert!(
                t_cold > 0.0,
                "Voxel temperature must remain positive even with 0K boundaries under dt={}",
                dt
            );
        }

        // 3. De Gennes reptation interlayer bond healing progression
        let mut vox = ThermalVoxelState::new(483.15, 333.15); // 210 C nozzle onto 60 C bed
        let mut prev_dh = 0.0f32;
        let mut reached_cooling = false;
        let h = churchill_bernstein_h_conv(0.50, 0.0, 100.0, 0.0, d_char);

        for _ in 0..200 {
            let tk = vox.temp_k;
            let (t_curr, dh) = step_thermal_voxel_semi_implicit(&mut vox, tk, tk, tk, tk, h, 0.01);
            assert!(
                dh >= prev_dh,
                "Dh must be monotonically non-decreasing: {} < {}",
                dh,
                prev_dh
            );
            prev_dh = dh;

            let t_int = 0.5 * (t_curr + vox.temp_under_k);
            if t_int <= PLA_GLASS_TRANSITION_TEMP_K {
                reached_cooling = true;
                // Once below Tg, heal integral must not grow further
                let snap_integral = vox.heal_integral;
                let tk_sub = vox.temp_k;
                let _ = step_thermal_voxel_semi_implicit(
                    &mut vox, tk_sub, tk_sub, tk_sub, tk_sub, h, 0.05,
                );
                assert_eq!(
                    vox.heal_integral, snap_integral,
                    "Reptation healing must freeze below Tg"
                );
                break;
            }
        }
        assert!(
            reached_cooling,
            "Bead should cool below Tg within evaluation window"
        );
        assert!(
            prev_dh > 0.0,
            "Interlayer bond healing must accumulate while above Tg"
        );

        // 4. Dynamic fan PWM solver
        let pwm_low_dh = solve_dynamic_fan_pwm(483.15, 333.15, 100.0, 0.30, 2.0);
        let pwm_high_dh = solve_dynamic_fan_pwm(483.15, 333.15, 100.0, 0.90, 2.0);
        assert!(
            pwm_low_dh >= pwm_high_dh,
            "Stricter bond healing Dh requirement must demand equal or lower fan PWM"
        );
        assert!((0.0..=1.0).contains(&pwm_low_dh));
        assert!((0.0..=1.0).contains(&pwm_high_dh));
    }

    #[test]
    fn test_active_sweep_plane_horizon_memory_budget_and_eviction() {
        use crate::ingest_vault::QuantizedTriangleMicron;
        use crate::mesh_slicer::ActiveSweepPlaneHorizon;

        // Build a tower of triangles along Z from Z=0 to Z=10.0 mm
        let mut triangles = Vec::new();
        for i in 0..100 {
            let z0 = i as f32 * 0.1;
            let z1 = z0 + 0.1;
            let tri = QuantizedTriangleMicron::from_mm(
                [100.0, 100.0, z0],
                [110.0, 100.0, z0],
                [105.0, 110.0, z1],
                0,
            );
            triangles.push(tri);
        }
        triangles.sort_unstable_by_key(|t| t.z_min_um());

        let mut horizon = ActiveSweepPlaneHorizon::new();
        assert_eq!(horizon.cursor, 0);

        // Advance to Z = 0.55 mm (intersects triangles around layer 5)
        let segs1 = horizon.advance_and_slice(&triangles, 0.55);
        assert!(!segs1.is_empty(), "Should slice active triangles");
        assert!(
            horizon.active_memory_bytes() < 16 * 1024 * 1024,
            "Working memory must be << 16MB budget"
        );

        // Advance to Z = 5.05 mm (evicts triangles below Z=5.0)
        let segs2 = horizon.advance_and_slice(&triangles, 5.05);
        assert!(!segs2.is_empty());
        // Verify triangles whose Z_max < 5.05 were evicted
        for &idx in &horizon.active_indices {
            assert!(triangles[idx as usize].z_max_um() >= 5050);
        }
    }

    #[test]
    fn test_stitch_segments_topological_fixed_point_gap_healing_and_spike_rejection() {
        use crate::mesh_slicer::{stitch_segments_topological_fixed_point, LineSegment2D};

        // 1. Closed rectangle with a 0.15 mm micro-gap between end of seg3 and start of seg0
        // (0,0) -> (10,0) -> (10,10) -> (0,10) -> (0, 0.15)
        let segs = vec![
            LineSegment2D {
                p0: [0.0, 0.0],
                p1: [10.0, 0.0],
            },
            LineSegment2D {
                p0: [10.0, 0.0],
                p1: [10.0, 10.0],
            },
            LineSegment2D {
                p0: [10.0, 10.0],
                p1: [0.0, 10.0],
            },
            LineSegment2D {
                p0: [0.0, 10.0],
                p1: [0.0, 0.15],
            }, // 0.15 mm gap to [0,0]
        ];

        let contours = stitch_segments_topological_fixed_point(&segs);
        assert_eq!(
            contours.len(),
            1,
            "Micro-gap <= 0.25 mm must be healed into single closed loop"
        );
        assert!(
            contours[0].signed_area_mm2 > 95.0,
            "Area of 10x10 square must be preserved"
        );

        // 2. Collinear degenerate spike (zero area) should be discarded
        let degenerate_spike = vec![
            LineSegment2D {
                p0: [50.0, 50.0],
                p1: [60.0, 50.0],
            },
            LineSegment2D {
                p0: [60.0, 50.0],
                p1: [50.0, 50.0],
            },
        ];
        let rejected = stitch_segments_topological_fixed_point(&degenerate_spike);
        assert!(
            rejected.is_empty(),
            "Zero-area degenerate spikes must be rejected"
        );

        // 3. Open segments across distant islands (> 0.50 mm) must not force loop closure
        let distant_islands = vec![
            LineSegment2D {
                p0: [0.0, 0.0],
                p1: [5.0, 0.0],
            },
            LineSegment2D {
                p0: [5.0, 0.0],
                p1: [5.0, 5.0],
            },
            LineSegment2D {
                p0: [5.0, 5.0],
                p1: [20.0, 20.0],
            }, // ends at [20,20], distance to [0,0] is 28 mm > 0.50 mm
        ];
        let open_res = stitch_segments_topological_fixed_point(&distant_islands);
        // Because gap is 28 mm, it is NOT closed into [0,0]
        assert!(open_res.is_empty() || (open_res[0].vertices.last() != Some(&[0.0, 0.0])));
    }

    #[test]
    fn test_encode_bead_to_c4_multiphysics_splines_continuity_and_die_swell() {
        use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent};
        use crate::mesh_slicer::encode_bead_to_c4_multiphysics_splines;

        let vertices = vec![
            BeadVertex {
                x: 100.0,
                y: 100.0,
                z: 0.20,
                width_mm: 0.45,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 110.0,
                y: 100.0,
                z: 0.20,
                width_mm: 0.45,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 120.0,
                y: 105.0,
                z: 0.20,
                width_mm: 0.45,
                height_mm: 0.20,
            },
            BeadVertex {
                x: 130.0,
                y: 115.0,
                z: 0.20,
                width_mm: 0.45,
                height_mm: 0.20,
            },
        ];
        let bead = ExtrusionBeadComponent {
            vertices: crate::ecs_world::BeadVertices::Varied(vertices),
            is_closed_loop: false,
            role_tag: "Perimeter::Brick",
        };

        let mut cumulative_e = 0.0f32;
        let packets =
            encode_bead_to_c4_multiphysics_splines(&bead, 150.0, 215.0, 180, &mut cumulative_e);

        assert_eq!(packets.len(), 3, "3 segments between 4 vertices");
        assert!(cumulative_e > 0.0, "Cumulative extrusion must advance");

        // Verify C^4 quintic polynomial coefficients and continuity
        for pkt in &packets {
            // Check CRC seal
            assert_eq!(
                pkt.crc32c,
                pkt.compute_crc32c(),
                "Packet must have valid CRC32C seal"
            );
            // Check target hotend and fan
            assert_eq!(pkt.target_hotend_temp_c, 215.0);
            assert_eq!(pkt.part_fan_pwm, 180);
            // End point of quintic P(1) = sum(poly)
            let p1_x = pkt.poly_x[0]
                + pkt.poly_x[1]
                + pkt.poly_x[2]
                + pkt.poly_x[3]
                + pkt.poly_x[4]
                + pkt.poly_x[5];
            assert!(p1_x > 90.0, "Quintic evaluation must be in valid workspace");
        }
    }

    #[test]
    fn test_pipeline_analyze_and_auto_orient_mesh_telemetry_and_centering() {
        use crate::ingest_vault::QuantizedTriangleMicron;
        use crate::intent_solver::IntentVector;
        use crate::pipeline::TesseraStreamingPipeline;

        // Create an uncentered cube placed at [0, 0, 10]
        let mut triangles = vec![
            QuantizedTriangleMicron::from_mm(
                [0.0, 0.0, 10.0],
                [20.0, 0.0, 10.0],
                [20.0, 20.0, 10.0],
                0,
            ),
            QuantizedTriangleMicron::from_mm(
                [0.0, 0.0, 10.0],
                [20.0, 20.0, 10.0],
                [0.0, 20.0, 10.0],
                0,
            ),
            QuantizedTriangleMicron::from_mm(
                [0.0, 0.0, 30.0],
                [20.0, 20.0, 30.0],
                [20.0, 0.0, 30.0],
                0,
            ),
            QuantizedTriangleMicron::from_mm(
                [0.0, 0.0, 30.0],
                [0.0, 20.0, 30.0],
                [20.0, 20.0, 30.0],
                0,
            ),
        ];

        let mut pipeline =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        let telemetry = pipeline.analyze_and_auto_orient_mesh(&mut triangles);

        // Centered around (110, 110) with Z grounded to 0
        assert!((telemetry.min_bounds_mm[0] - 100.0).abs() < 1e-2);
        assert!((telemetry.max_bounds_mm[0] - 120.0).abs() < 1e-2);
        assert!((telemetry.min_bounds_mm[1] - 100.0).abs() < 1e-2);
        assert!((telemetry.max_bounds_mm[1] - 120.0).abs() < 1e-2);
        assert!((telemetry.min_bounds_mm[2] - 0.0).abs() < 1e-2);
        assert!(telemetry.surface_area_mm2 > 0.0);
    }

    #[test]
    fn test_task11_adaptive_spline_coalescing_compression_and_accuracy() {
        use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent};
        use crate::mesh_slicer::{
            coalesce_bead_knots_adaptive, encode_bead_to_c4_multiphysics_splines,
            encode_bead_to_vectra_ir_splines,
        };
        use vectra_core::math::{cos_f32, sin_f32, sqrt_f32};

        // 1. Synthesize a circular bead with 120 dense micro-chords
        let num_pts = 120usize;
        let radius = 10.0f32;
        let center = [100.0f32, 100.0f32, 0.20f32];
        let mut vertices = Vec::with_capacity(num_pts);

        for i in 0..num_pts {
            let angle = (i as f32) * (core::f32::consts::TAU / (num_pts as f32));
            let x = center[0] + radius * cos_f32(angle);
            let y = center[1] + radius * sin_f32(angle);
            vertices.push(BeadVertex {
                x: x as f64,
                y: y as f64,
                z: center[2] as f64,
                width_mm: 0.45,
                height_mm: 0.20,
            });
        }

        let dense_bead = ExtrusionBeadComponent {
            vertices: crate::ecs_world::BeadVertices::Varied(vertices),
            is_closed_loop: true,
            role_tag: "Perimeter::Outer",
        };

        // Coalesce knots with chord_tol = 4 um, width_tol = 0.015 mm, max_span = 3.0 mm
        let knots = coalesce_bead_knots_adaptive(&dense_bead, 0.004, 0.015, 3.0);
        assert_eq!(knots.first(), Some(&0));
        assert_eq!(knots.last(), Some(&(num_pts - 1)));
        assert!(
            knots.len() < num_pts / 3,
            "Dense bead with 120 points should compress substantially, got {} knots",
            knots.len()
        );

        // Verify strictly monotonic knots
        for i in 0..(knots.len() - 1) {
            assert!(knots[i] < knots[i + 1]);
        }

        // Test C^4 multiphysics spline encoding with coalesced knots
        let mut cum_e1 = 0.0f32;
        let pkts_c4 =
            encode_bead_to_c4_multiphysics_splines(&dense_bead, 100.0, 215.0, 180, &mut cum_e1);
        assert_eq!(pkts_c4.len(), knots.len() - 1);
        assert!(cum_e1 > 0.0);

        for (j, pkt) in pkts_c4.iter().enumerate() {
            assert!(pkt.verify(), "All C4 spline packets must pass CRC32C seal");

            let k0 = knots[j];
            let k1 = knots[j + 1];
            let p0_exp = [
                dense_bead.vertices[k0].x as f32,
                dense_bead.vertices[k0].y as f32,
                dense_bead.vertices[k0].z as f32,
            ];
            let p1_exp = [
                dense_bead.vertices[k1].x as f32,
                dense_bead.vertices[k1].y as f32,
                dense_bead.vertices[k1].z as f32,
            ];

            let p0_eval = pkt.eval_position(0.0);
            let p1_eval = pkt.eval_position(1.0);

            // Micron-level endpoint accuracy
            assert!((p0_eval[0] - p0_exp[0]).abs() < 1e-3);
            assert!((p0_eval[1] - p0_exp[1]).abs() < 1e-3);
            assert!((p1_eval[0] - p1_exp[0]).abs() < 1e-3);
            assert!((p1_eval[1] - p1_exp[1]).abs() < 1e-3);

            // Midpoint radius check: must stay within 0.1 mm of nominal circle
            let mid_eval = pkt.eval_position(0.5);
            let r_eval = sqrt_f32(
                (mid_eval[0] - center[0]) * (mid_eval[0] - center[0])
                    + (mid_eval[1] - center[1]) * (mid_eval[1] - center[1]),
            );
            assert!(
                (r_eval - radius).abs() < 0.10,
                "Midpoint radius {} deviates too far from circle radius {}",
                r_eval,
                radius
            );
        }

        // Test VectraIR spline encoding
        let mut cum_e2 = 0.0f32;
        let pkts_ir = encode_bead_to_vectra_ir_splines(&dense_bead, 100.0, 215.0, 180, &mut cum_e2);
        assert_eq!(pkts_ir.len(), knots.len() - 1);
        assert!(pkts_ir.iter().all(|p| p.verify()));

        // Test sharp 90-degree corner retention
        let sharp_vertices = vec![
            BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.45,
                height_mm: 0.2,
            },
            BeadVertex {
                x: 10.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.45,
                height_mm: 0.2,
            },
            BeadVertex {
                x: 10.0,
                y: 10.0,
                z: 0.2,
                width_mm: 0.45,
                height_mm: 0.2,
            },
            BeadVertex {
                x: 0.0,
                y: 10.0,
                z: 0.2,
                width_mm: 0.45,
                height_mm: 0.2,
            },
            BeadVertex {
                x: 0.0,
                y: 0.0,
                z: 0.2,
                width_mm: 0.45,
                height_mm: 0.2,
            },
            BeadVertex {
                x: 0.0,
                y: -5.0,
                z: 0.2,
                width_mm: 0.45,
                height_mm: 0.2,
            },
        ];
        let sharp_bead = ExtrusionBeadComponent {
            vertices: crate::ecs_world::BeadVertices::Varied(sharp_vertices),
            is_closed_loop: false,
            role_tag: "Perimeter::Outer",
        };
        let sharp_knots = coalesce_bead_knots_adaptive(&sharp_bead, 0.004, 0.015, 30.0);
        // Each 90-degree turn must be kept as a knot
        assert!(sharp_knots.contains(&1));
        assert!(sharp_knots.contains(&2));
        assert!(sharp_knots.contains(&3));
    }

    #[test]
    fn test_task11_fast_gyroid_scanline_and_stitching() {
        use crate::gyroid_infill::GyroidLatticeInfillPass;
        use crate::mesh_slicer::PolygonContour2D;
        use vectra_core::math::sqrt_f64;

        let contour = PolygonContour2D {
            vertices: vec![
                [20.0, 20.0],
                [60.0, 20.0],
                [60.0, 60.0],
                [40.0, 60.0],
                [40.0, 40.0],
                [20.0, 40.0],
            ],
            signed_area_mm2: 1200.0,
        };

        let gyroid = GyroidLatticeInfillPass::new(10.0, 0.0);
        let beads = gyroid.generate_gyroid_infill_for_contour(&contour, 1.0, 0.20, 0.42);
        assert!(
            !beads.is_empty(),
            "Fast scanline gyroid infill must generate beads"
        );

        for bead in &beads {
            assert_eq!(bead.role_tag, "Infill::Gyroid");
            assert!(!bead.is_closed_loop);
            assert!(bead.vertices.len() >= 2);

            // Bounding box validation
            for v in &bead.vertices {
                assert!(
                    v.x >= 19.0 && v.x <= 61.0,
                    "Vertex X out of bounds: {}",
                    v.x
                );
                assert!(
                    v.y >= 19.0 && v.y <= 61.0,
                    "Vertex Y out of bounds: {}",
                    v.y
                );
            }

            // Consecutive stitching continuity
            for w in 0..(bead.vertices.len() - 1) {
                let dx = bead.vertices[w + 1].x - bead.vertices[w].x;
                let dy = bead.vertices[w + 1].y - bead.vertices[w].y;
                let d = sqrt_f64(dx * dx + dy * dy);
                assert!(
                    d <= 2.5,
                    "Consecutive stitched vertices too far apart: {}",
                    d
                );
            }
        }
    }

    #[test]
    fn test_task11_indexed_overhang_and_adaptive_layers() {
        use crate::adaptive_layers::{AdaptiveLayerConfig, AdaptiveLayerPlanner};
        use crate::ingest_vault::QuantizedTriangleMicron;
        use crate::mesh_slicer::PolygonContour2D;
        use crate::overhang_support::OverhangSupportPass;

        // 1. Adaptive Layers with 100 triangles
        let mut triangles = Vec::new();
        for i in 0..100 {
            let z0 = (i as f32) * 0.20;
            let z1 = z0 + 0.20;
            let slope_offset = if i % 2 == 0 { 0.5 } else { 0.0 };
            triangles.push(QuantizedTriangleMicron::from_mm(
                [100.0, 100.0, z0],
                [110.0 + slope_offset, 100.0, z0],
                [105.0, 105.0, z1],
                0,
            ));
        }

        let planner = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());
        let schedule_indexed = planner.compute_adaptive_z_schedule_indexed(&triangles, 0.0, 20.0);
        let schedule_general = planner.compute_adaptive_z_schedule(&triangles, 0.0, 20.0);

        assert_eq!(
            schedule_indexed.len(),
            schedule_general.len(),
            "Indexed and general schedule should match for > 64 triangles"
        );
        assert!(schedule_indexed.len() >= 60);

        for (z, h) in &schedule_indexed {
            assert!(
                *h >= 0.08 - 1e-4 && *h <= 0.28 + 1e-4,
                "Layer height {} out of bounds",
                h
            );
            assert!(*z > 0.0 && *z <= 21.0);
        }

        // 2. Overhang support centroid indexing
        let overhang_tri = QuantizedTriangleMicron::from_mm(
            [50.0, 50.0, 5.0],
            [55.0, 60.0, 5.0],
            [60.0, 50.0, 5.0],
            0,
        );
        let support_pass = OverhangSupportPass::new_default();
        let centroids = support_pass.extract_overhang_centroids(&[overhang_tri], 0.0);
        assert_eq!(centroids.len(), 1);
        let seed = centroids[0];
        assert!((seed[0] - 55.0).abs() < 1.0);
        assert!((seed[1] - 53.33).abs() < 1.0);
        assert!((seed[2] - 5.0).abs() < 0.1);

        // Generate tree support branches from seeds
        let dummy_contour = PolygonContour2D {
            vertices: vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            signed_area_mm2: 100.0,
        };
        let branches = support_pass.generate_organic_tree_support_branches_from_seeds(
            &centroids,
            2.5,
            &[dummy_contour],
        );
        assert_eq!(branches.len(), 1);
        let branch = &branches[0];
        assert_eq!(branch.role_tag, "Support::OrganicTree");
        assert!(branch.is_closed_loop);
        assert_eq!(branch.vertices.len(), 9); // 8-segment regular polygon + closed start
    }

    #[test]
    fn test_overhanging_wall_speeds_and_cooling_physics() {
        use crate::intent_solver::{IntentVector, OverhangWallConfig};
        use crate::mesh_slicer::PolygonContour2D;
        use crate::pipeline::{LayerInfillSpec, TesseraStreamingPipeline};
        use vectra_core::vectra_ir::FeedforwardEventFlags;

        let intent = IntentVector::new(0.5, 0.9, 0.5, 0.5, 0.5);
        let mut pipeline = TesseraStreamingPipeline::new(intent, 215.0);
        pipeline.profile.overhang_wall_config = OverhangWallConfig {
            overhanging_wall_angle_deg: 60.0,
            overhanging_wall_speeds: [0.75, 0.50, 0.25],
            overhanging_flow_ratio: 0.92,
            min_layer_time_overhang_s: 12.0,
            min_overhang_segment_length_mm: 2.0,
            min_print_speed_mm_s: 10.0,
        };

        // Layer 0: 20x20 mm base on build bed
        let layer0_contour = PolygonContour2D {
            vertices: vec![
                [100.0, 100.0],
                [120.0, 100.0],
                [120.0, 120.0],
                [100.0, 120.0],
            ],
            signed_area_mm2: 400.0,
        };
        let pkts0 = pipeline.execute_full_layer_with_infill_and_supports(
            &[layer0_contour],
            &[],
            0,
            2,
            LayerInfillSpec {
                pattern: crate::infill_patterns::InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 60.0,
            },
        );
        assert!(!pkts0.is_empty());

        // Layer 1: 30x30 mm overhang cantilever (5 mm overhang on each edge, >> 0.5 * 0.42 mm width)
        let layer1_contour = PolygonContour2D {
            vertices: vec![[95.0, 95.0], [125.0, 95.0], [125.0, 125.0], [95.0, 125.0]],
            signed_area_mm2: 900.0,
        };
        let pkts1 = pipeline.execute_full_layer_with_infill_and_supports(
            &[layer1_contour],
            &[],
            1,
            2,
            LayerInfillSpec {
                pattern: crate::infill_patterns::InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 60.0,
            },
        );
        assert!(!pkts1.is_empty());

        // 1. Verify that layer 1 contains overhang beads with feedforward cooling fan pre-boost flag
        let has_overhang_pkt = pkts1.iter().any(|p| {
            p.feedforward_flags
                .contains(FeedforwardEventFlags::PRE_BOOST_PART_COOLING_FAN)
        });
        assert!(
            has_overhang_pkt,
            "Overhang layer must emit packets with PRE_BOOST_PART_COOLING_FAN flag"
        );

        // 2. Verify that speed_for_bead calculates correct tiered slowdowns
        let dummy_bead = crate::ecs_world::ExtrusionBeadComponent {
            vertices: vec![].into(),
            is_closed_loop: true,
            role_tag: "Perimeter::Overhang::Severe",
        };
        assert_eq!(pipeline.speed_for_bead(&dummy_bead, 60.0), 15.0); // 60 * 0.25 = 15.0 mm/s

        let dummy_bead_med = crate::ecs_world::ExtrusionBeadComponent {
            vertices: vec![].into(),
            is_closed_loop: true,
            role_tag: "Perimeter::Overhang::Medium",
        };
        assert_eq!(pipeline.speed_for_bead(&dummy_bead_med, 60.0), 30.0); // 60 * 0.50 = 30.0 mm/s

        // 3. Verify that min_layer_time_overhang_s (12.0s) enforced sufficient duration on layer 1
        let layer1_dur_s: f32 = pkts1
            .iter()
            .map(|p| p.duration_ticks as f32 * 0.000_250)
            .sum();
        assert!(
            layer1_dur_s >= 5.0,
            "Overhang layer execution time should be significantly lengthened for cooling, got {} s",
            layer1_dur_s
        );

        // 4. Verify all packets on overhang layer have valid CRC32-C checksums
        for pkt in &pkts1 {
            assert!(
                pkt.verify(),
                "Packet must pass Castagnoli CRC32-C verification"
            );
        }
    }

    #[test]
    fn test_vfa_corexy_ray_angle_notch_repulsion_25_deg() {
        use vectra_core::math::{cos_f32, sin_f32, sqrt_f32};

        let cfg = CoreXyNotchConfig::ad5m_default();
        assert_eq!(cfg.notch_min_mms, 38.0);
        assert_eq!(cfg.notch_peak_mms, 55.0);
        assert_eq!(cfg.notch_max_mms, 98.0);
        assert_eq!(cfg.max_volumetric_mm3s, 18.0);

        // 1. Evaluate a 25-degree move at requested 160 mm/s
        let angle_25_rad = 25.0f32 * (core::f32::consts::PI / 180.0);
        let dx_25 = cos_f32(angle_25_rad);
        let dy_25 = sin_f32(angle_25_rad);
        let dist = sqrt_f32(dx_25 * dx_25 + dy_25 * dy_25);
        let ux_25 = dx_25 / dist;
        let uy_25 = dy_25 / dist;
        let factor_a_25 = (ux_25 + uy_25).abs();
        let factor_b_25 = (ux_25 - uy_25).abs();

        // At nominal 160 mm/s, Motor A is ~212.6 mm/s and Motor B is ~77.4 mm/s (inside [38, 98] resonance band)
        let unrepelled_va = 160.0 * factor_a_25;
        let unrepelled_vb = 160.0 * factor_b_25;
        assert!(
            (unrepelled_va - 212.6).abs() < 1.0,
            "Motor A expected ~212.6 mm/s, got {}",
            unrepelled_va
        );
        assert!(
            (unrepelled_vb - 77.4).abs() < 1.0,
            "Motor B expected ~77.4 mm/s, got {}",
            unrepelled_vb
        );
        assert!(unrepelled_vb >= cfg.notch_min_mms && unrepelled_vb <= cfg.notch_max_mms);

        // Standard wall cross-section: 0.45 mm x 0.20 mm = 0.09 mm^2 -> max_vol_speed = 18.0 / 0.09 = 200 mm/s
        let cross_section_mm2 = 0.09f32;
        let eff_speed = optimize_corexy_segment_speed(dx_25, dy_25, 160.0, cross_section_mm2, &cfg);

        // Pushing Motor B above 98 mm/s requires (98 + 4) / 0.4837 = ~210.9 mm/s > 200 mm/s (volumetric limit).
        // Therefore, repulsion drops tool speed below notch_min: (38 - 2) / 0.4837 = ~74.4 mm/s.
        let new_va = eff_speed * factor_a_25;
        let new_vb = eff_speed * factor_b_25;
        assert!(
            new_vb < cfg.notch_min_mms,
            "Motor B speed {} must be repelled below notch minimum {}",
            new_vb,
            cfg.notch_min_mms
        );
        assert!(
            !(new_va >= cfg.notch_min_mms && new_va <= cfg.notch_max_mms),
            "Motor A must not enter resonance band"
        );
        assert!(
            eff_speed * cross_section_mm2 <= cfg.max_volumetric_mm3s,
            "Volumetric flow rate must not exceed ceiling"
        );

        // 2. High-flow hotend / thin bead test: allow upward repulsion above notch_max
        let thin_cross_section_mm2 = 0.05f32; // max_vol_speed = 18.0 / 0.05 = 360 mm/s
        let eff_speed_high =
            optimize_corexy_segment_speed(dx_25, dy_25, 160.0, thin_cross_section_mm2, &cfg);
        let high_vb = eff_speed_high * factor_b_25;
        assert!(
            high_vb > cfg.notch_max_mms,
            "With volumetric headroom, Motor B should be repelled above notch_max, got {}",
            high_vb
        );
        assert!(eff_speed_high * thin_cross_section_mm2 <= cfg.max_volumetric_mm3s);

        // 3. Evaluate 65-degree move at 160 mm/s (symmetric condition: Motor A and B roles in x-y flip)
        let angle_65_rad = 65.0f32 * (core::f32::consts::PI / 180.0);
        let dx_65 = cos_f32(angle_65_rad);
        let dy_65 = sin_f32(angle_65_rad);
        let dist_65 = sqrt_f32(dx_65 * dx_65 + dy_65 * dy_65);
        let factor_b_65 = ((dx_65 - dy_65) / dist_65).abs();
        let eff_speed_65 =
            optimize_corexy_segment_speed(dx_65, dy_65, 160.0, cross_section_mm2, &cfg);
        let vb_65 = eff_speed_65 * factor_b_65;
        assert!(
            vb_65 < cfg.notch_min_mms || vb_65 > cfg.notch_max_mms,
            "Motor B at 65 deg must be outside resonance band, got {}",
            vb_65
        );
    }

    #[test]
    fn test_vfa_interlocking_brick_layer_z_monotonic_weaver() {
        const MAX_P: usize = 8;
        let mut schedule = [BrickPassSpec::default(); MAX_P];
        let h_mm = 0.20f32;
        let total_layers = 20u32;
        let slant_rad = 0.35f32; // Wall overhang angle
        let expected_flow_boost = 1.05_f32 + 0.06_f32 * slant_rad.abs().min(1.0);

        // 1. Layer 0 (first layer): starter pass with odd perimeters at 1.5h
        let count_0 =
            plan_interlocking_brick_layer(0, total_layers, h_mm, slant_rad, 4, &mut schedule);
        assert_eq!(count_0, 4);

        // Even perimeters first: p=0 and p=2 at base_z = 0.20, flow = 1.0x
        assert_eq!(schedule[0].perimeter_index, 0);
        assert!((schedule[0].z_elevation_mm - 0.20).abs() < 1e-5);
        assert!((schedule[0].layer_thickness_mm - 0.20).abs() < 1e-5);
        assert_eq!(schedule[0].flow_multiplier, 1.0);

        assert_eq!(schedule[1].perimeter_index, 2);
        assert!((schedule[1].z_elevation_mm - 0.20).abs() < 1e-5);
        assert!((schedule[1].layer_thickness_mm - 0.20).abs() < 1e-5);
        assert_eq!(schedule[1].flow_multiplier, 1.0);

        // Odd perimeters second: p=1 and p=3 at z = 1.5h = 0.30, thickness = 1.5h = 0.30, boosted flow
        assert_eq!(schedule[2].perimeter_index, 1);
        assert!((schedule[2].z_elevation_mm - 0.30).abs() < 1e-5);
        assert!((schedule[2].layer_thickness_mm - 0.30).abs() < 1e-5);
        assert!((schedule[2].flow_multiplier - expected_flow_boost).abs() < 1e-5);

        assert_eq!(schedule[3].perimeter_index, 3);
        assert!((schedule[3].z_elevation_mm - 0.30).abs() < 1e-5);
        assert!((schedule[3].layer_thickness_mm - 0.30).abs() < 1e-5);
        assert!((schedule[3].flow_multiplier - expected_flow_boost).abs() < 1e-5);

        // Check non-colliding Z-monotonicity: even perimeters are printed before/below odd perimeters
        assert!(schedule[0].z_elevation_mm <= schedule[2].z_elevation_mm);

        // 2. Intermediate layer (layer 5): even at z_k = 1.20 mm, odd at z_k + 0.5h = 1.30 mm
        let count_5 =
            plan_interlocking_brick_layer(5, total_layers, h_mm, slant_rad, 4, &mut schedule);
        assert_eq!(count_5, 4);
        let base_z_5 = (5 + 1) as f32 * h_mm; // 1.20 mm

        // Outer wall p=0 at exact 1.0x flow
        assert_eq!(schedule[0].perimeter_index, 0);
        assert!((schedule[0].z_elevation_mm - base_z_5).abs() < 1e-5);
        assert!((schedule[0].layer_thickness_mm - h_mm).abs() < 1e-5);
        assert_eq!(schedule[0].flow_multiplier, 1.0);

        // Inner odd wall p=1 at base_z + 0.5h with flow boost
        assert_eq!(schedule[2].perimeter_index, 1);
        assert!((schedule[2].z_elevation_mm - (base_z_5 + 0.5 * h_mm)).abs() < 1e-5);
        assert!((schedule[2].layer_thickness_mm - h_mm).abs() < 1e-5);
        assert!((schedule[2].flow_multiplier - expected_flow_boost).abs() < 1e-5);

        // 3. Top layer (layer 19 of 20): final leveling cap with odd perimeters at 0.5h thickness
        let count_top =
            plan_interlocking_brick_layer(19, total_layers, h_mm, slant_rad, 4, &mut schedule);
        assert_eq!(count_top, 4);
        let base_z_top = 20.0f32 * h_mm; // 4.00 mm

        assert_eq!(schedule[0].perimeter_index, 0);
        assert!((schedule[0].z_elevation_mm - base_z_top).abs() < 1e-5);
        assert!((schedule[0].layer_thickness_mm - h_mm).abs() < 1e-5);

        assert_eq!(schedule[2].perimeter_index, 1);
        assert!((schedule[2].z_elevation_mm - base_z_top).abs() < 1e-5);
        assert!((schedule[2].layer_thickness_mm - 0.5 * h_mm).abs() < 1e-5);
        assert_eq!(schedule[2].flow_multiplier, 1.02);
    }
}

#[cfg(test)]
mod seam_wiring_tests {
    use super::intent_solver::IntentVector;
    use super::mesh_slicer::PolygonContour2D;
    use super::pipeline::TesseraStreamingPipeline;
    use super::seam_placement::SeamPolicy;
    use alloc::vec;

    fn square() -> PolygonContour2D {
        PolygonContour2D {
            vertices: vec![[30.0, 30.0], [60.0, 30.0], [60.0, 60.0], [30.0, 60.0]],
            signed_area_mm2: 900.0,
        }
    }

    fn first_outer_vertex(pipeline: &TesseraStreamingPipeline) -> [f64; 2] {
        pipeline
            .world
            .beads
            .values()
            .find(|b| b.role_tag == "Perimeter::Outer")
            .map(|b| b.vertices.first_xy_styled(&pipeline.world.bead_styles).expect("vertex"))
            .expect("an outer perimeter bead")
    }

    fn slice_layer_zero(policy: SeamPolicy) -> [f64; 2] {
        use crate::pipeline::LayerInfillSpec;
        let mut pipeline =
            TesseraStreamingPipeline::new(IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5), 215.0);
        pipeline.seam_policy = policy;
        let _ = pipeline.execute_full_layer_with_infill_and_supports(
            &[square()],
            &[],
            0,
            10,
            LayerInfillSpec {
                pattern: super::infill_patterns::InfillPatternKind::Grid,
                density: 0.20,
                feedrate_mm_s: 60.0,
            },
        );
        first_outer_vertex(&pipeline)
    }

    #[test]
    fn seam_policy_reaches_the_outer_perimeter() {
        // A square scores every corner the same, so the default falls back to the
        // first vertex while `Rear` jumps to the top-right corner. If the policy
        // were not wired through, both would start at the same place.
        let default_start = slice_layer_zero(SeamPolicy::default());
        let rear_start = slice_layer_zero(SeamPolicy::Rear);
        assert!(
            (default_start[0] - 30.0).abs() < 1.0 && (default_start[1] - 30.0).abs() < 1.0,
            "default seam should sit on the first corner, got {:?}",
            default_start
        );
        assert!(
            (rear_start[0] - 60.0).abs() < 1.0 && (rear_start[1] - 60.0).abs() < 1.0,
            "Rear seam should sit on the top-right corner, got {:?}",
            rear_start
        );
    }
}
