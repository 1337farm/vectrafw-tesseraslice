//! End-to-End Out-of-Core Streaming Slicer Coordinator (`pipeline.rs`).
//!
//! Orchestrates the complete `TesseraSlice` pipeline inside the 16 MB DDR3 sliding window:
//! 1. Ingests raw STL triangles -> Two-Pass $O(N)$ Radix Sorter -> `.vslab` eMMC archive.
//! 2. Compiles user intent (via GBNF SLM JSON or prompt) -> Stage 1 $SO(3)$ orientation
//!    & Stage 2 parameter synthesis (`SynthesizedSliceProfile`).
//! 3. Slices each Z-slab layer into closed `PolygonContour2D` islands, generates concentric
//!    perimeter rings, runs `BrickStackPerimeterPass`, `AeroThermalWindbreakPass`, and
//!    `FirstLayerRheologyPass`, topologically orders entities via `PrintOrderConstraint`,
//!    and emits sealed `VectraIrQuinticSplinePacket` frames while evicting completed layers.

extern crate alloc;
use alloc::vec::Vec;
use crate::aero_thermal::AeroThermalWindbreakPass;
use crate::brick_stack_plugin::BrickStackPerimeterPass;
use crate::ecs_world::{
    BeadVertex, EntityId, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld,
    SLIDING_WINDOW_LAYERS,
};
use crate::first_layer_rheology::FirstLayerRheologyPass;
use crate::ingest_vault::{IngestVault, QuantizedTriangleMicron};
use crate::intent_solver::{IntentVector, MultiObjectiveIntentSolver, SynthesizedSliceProfile};
use crate::mesh_slicer::{
    chain_segments_into_polygons, encode_bead_to_vectra_ir_splines, intersect_triangle_at_z,
    PolygonContour2D,
};
use crate::adaptive_layers::{AdaptiveLayerConfig, AdaptiveLayerPlanner};
use crate::adhesion::{AdhesionConfig, AdhesionKind, AdhesionPass};
use crate::bridging::{BridgeConfig, BridgingPass};
use crate::cooling_fins::CoolingFinPass;
use crate::fuzzy_skin::{FuzzySkinConfig, FuzzySkinPass};
use crate::infill_patterns::{InfillPatternKind, MultiPatternInfillGenerator};
use crate::ironing::{IroningConfig, IroningPass};
use crate::overhang_support::OverhangSupportPass;
use crate::plugin_hooks::{HookExecutionContext, SlicerHookStage, SlicerPluginManager};
use crate::polygon_clipper::generate_multiwall_perimeters;
use crate::purge_ooze::PurgeAndAntiOozePass;
use crate::scarf_seam::ScarfJointSeamPass;
use crate::solid_layers::{SolidLayersConfig, SolidLayersPass};
use crate::travel_planner::{TravelPlanner, TravelPlannerConfig};
use crate::variable_width::VariableWidthWallPass;
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

/// Alias for `BrickStackPerimeterPass` representing the Brick-Stacking Topology Plugin.
pub type BrickStackTopologyPlugin = BrickStackPerimeterPass;

/// Alias for `AeroThermalWindbreakPass` representing the Aero-Thermal Cooling and Draft Shield Pass.
pub type AeroThermalCoolingPass = AeroThermalWindbreakPass;

/// Alias for `ScarfJointSeamPass` representing the continuous scarf seam pass.
pub type ScarfSeamPass = ScarfJointSeamPass;

/// Complete Out-of-Core Z-Slab Slicing Pipeline Executive.
pub struct TesseraStreamingPipeline {
    pub world: SliceWorld,
    pub intent: IntentVector,
    pub profile: SynthesizedSliceProfile,
    pub base_nozzle_temp_c: f32,
    pub cumulative_extruder_mm: f32,
    pub plugin_manager: SlicerPluginManager,
}

impl TesseraStreamingPipeline {
    pub fn new(intent: IntentVector, base_nozzle_temp_c: f32) -> Self {
        let profile = MultiObjectiveIntentSolver::solve_stage2_parameters(intent);
        Self {
            world: SliceWorld::new(),
            intent,
            profile,
            base_nozzle_temp_c,
            cumulative_extruder_mm: 0.0,
            plugin_manager: SlicerPluginManager::new(),
        }
    }

    /// Populates `SliceWorld` for `layer_index` by intersecting `.vslab` triangles at $Z = z_{\text{mm}}$,
    /// chaining closed polygons, and generating `profile.perimeter_count` concentric perimeter rings.
    pub fn slice_vslab_layer(
        &mut self,
        vslab_sorted: &[QuantizedTriangleMicron],
        layer_index: u32,
        total_layers: u32,
    ) -> usize {
        let h_mm = self.profile.layer_height_mm as f64;
        let z_mm = (layer_index as f64 + 1.0) * h_mm;
        let z_um = (z_mm * 1000.0) as u32;

        let mut segments = Vec::new();
        for tri in vslab_sorted {
            if tri.z_min_um() <= z_um && tri.z_max_um() >= z_um {
                if let Some(seg) = intersect_triangle_at_z(tri, z_mm) {
                    segments.push(seg);
                }
            }
        }

        let contours = chain_segments_into_polygons(&segments);
        self.spawn_contour_perimeters(&contours, layer_index, total_layers)
    }

    /// Generates concentric perimeter rings (`0 .. profile.perimeter_count`) for a slice layer's
    /// closed 2D contours and inserts them into `SliceWorld`.
    pub fn spawn_contour_perimeters(
        &mut self,
        contours: &[PolygonContour2D],
        layer_index: u32,
        total_layers: u32,
    ) -> usize {
        let h_mm = self.profile.layer_height_mm as f64;
        let z_mm = (layer_index as f64 + 1.0) * h_mm;
        let mut spawned = 0usize;

        for (island_idx, contour) in contours.iter().enumerate() {
            for ring in 0..self.profile.perimeter_count {
                let width_mm = if ring == 0 {
                    self.profile.outer_wall_width_mm as f64
                } else {
                    self.profile.inner_wall_width_mm as f64
                };
                let inset = (ring as f64) * width_mm;
                let active_poly = if ring == 0 {
                    Some(contour.clone())
                } else {
                    contour.offset_inward(inset)
                };

                if let Some(poly) = active_poly {
                    let mut vertices: Vec<BeadVertex> = poly
                        .vertices
                        .iter()
                        .map(|p| BeadVertex {
                            x: p[0],
                            y: p[1],
                            z: z_mm,
                            width_mm,
                            height_mm: h_mm,
                        })
                        .collect();
                    if let Some(&first) = vertices.first() {
                        vertices.push(first);
                    }

                    self.world.spawn_perimeter(
                        PerimeterLoopComponent {
                            island_id: island_idx as u32,
                            layer_index,
                            concentric_ring_index: ring as u32,
                            has_upper_neighbor: (layer_index + 1) < total_layers,
                            has_lower_neighbor: layer_index > 0,
                        },
                        ExtrusionBeadComponent {
                            vertices,
                            is_closed_loop: true,
                            role_tag: if ring == 0 {
                                "Perimeter::Outer"
                            } else {
                                "Perimeter::Inner"
                            },
                        },
                    );
                    spawned += 1;
                }
            }
        }
        spawned
    }

    /// Executes the active DAG slicing passes (`BrickStackPerimeterPass`, `AeroThermalWindbreakPass`,
    /// `FirstLayerRheologyPass`), compiles `layer_index` into `VectraIrQuinticSplinePacket` frames,
    /// and advances the 16-layer sliding window to reclaim memory.
    pub fn execute_passes_and_compile_layer(
        &mut self,
        layer_index: u32,
        feedrate_mm_s: f32,
    ) -> Vec<VectraIrQuinticSplinePacket> {
        if self.profile.enable_brick_stacking {
            BrickStackPerimeterPass::new(self.profile.brick_stagger_ratio)
                .run_pass(&mut self.world);
        }
        ScarfJointSeamPass::new_default().run_pass(&mut self.world);
        AeroThermalWindbreakPass::ad5m_open_frame_default().run_pass(&mut self.world);
        let rheo = FirstLayerRheologyPass::new_default();
        rheo.run_pass(&mut self.world);

        let (layer_temp_c, layer_fan_pwm) = rheo.thermal_profile_for_layer(
            self.base_nozzle_temp_c,
            self.profile.max_part_fan_pwm,
            layer_index,
        );

        // Collect all entities on `layer_index` and order them via Kahn's DAG topological sort
        // over `PrintOrderConstraint` edges (with ascending Z elevation tie-breaking).
        let raw_layer_entities: Vec<EntityId> = self
            .world
            .perimeters
            .iter()
            .filter(|(_, m)| m.layer_index == layer_index)
            .map(|(id, _)| *id)
            .collect();
        let layer_entities = self.world.topological_sort_entities(&raw_layer_entities);

        let mut packets = Vec::new();
        if self.profile.enable_travel_opt {
            let planner = TravelPlanner::new(TravelPlannerConfig::new_default());
            let mut layer_beads: Vec<ExtrusionBeadComponent> = Vec::new();
            for id in &layer_entities {
                if let Some(bead) = self.world.beads.get(id) {
                    layer_beads.push(bead.clone());
                }
            }
            let report = planner.plan_layer_travel(&layer_beads, &[]);
            for bead in &report.ordered_beads {
                let mut seg_pkts = encode_bead_to_vectra_ir_splines(
                    bead,
                    feedrate_mm_s,
                    layer_temp_c,
                    layer_fan_pwm,
                    &mut self.cumulative_extruder_mm,
                );
                packets.append(&mut seg_pkts);
            }
        } else {
            for id in layer_entities {
                if let Some(bead) = self.world.beads.get(&id) {
                    let mut seg_pkts = encode_bead_to_vectra_ir_splines(
                        bead,
                        feedrate_mm_s,
                        layer_temp_c,
                        layer_fan_pwm,
                        &mut self.cumulative_extruder_mm,
                    );
                    packets.append(&mut seg_pkts);
                }
            }
        }

        // Maintain strict 16-layer sliding window inside the 16 MB arena
        if layer_index >= SLIDING_WINDOW_LAYERS {
            let new_base = layer_index - SLIDING_WINDOW_LAYERS + 1;
            self.world.advance_sliding_window(new_base);
        }

        packets
    }

    /// Executes a complete vertical layer slice by orchestrating:
    /// 1. Multi-wall concentric perimeters and infill boundary generation via `generate_multiwall_perimeters`.
    /// 2. Variable-width wall pass (`VariableWidthWallPass`).
    /// 3. Infill generation via `MultiPatternInfillGenerator` (solid monotonic skin on top/bottom,
    ///    sparse infill on intermediate layers).
    /// 4. Overhang sacrificial support pillars via `OverhangSupportPass`.
    /// 5. Interleaved brick stacking via `BrickStackTopologyPlugin` (`BrickStackPerimeterPass`).
    /// 6. Continuous scarf joint seams via `ScarfSeamPass` (`ScarfJointSeamPass`).
    /// 7. Aerothermal draft shield generation via `AeroThermalCoolingPass` (`AeroThermalWindbreakPass`).
    /// 8. First-layer rheology thermal/cooling ramp (`FirstLayerRheologyPass`).
    /// 9. Topological DAG sorting and compilation to sealed `VectraIrQuinticSplinePacket` frames.
    pub fn execute_full_layer_with_infill_and_supports(
        &mut self,
        contours: &[PolygonContour2D],
        triangles: &[QuantizedTriangleMicron],
        layer_index: u32,
        total_layers: u32,
        infill_pattern: InfillPatternKind,
        infill_density: f64,
        feedrate_mm_s: f32,
    ) -> Vec<VectraIrQuinticSplinePacket> {
        let h_mm = if self.profile.enable_adaptive_layers && !triangles.is_empty() {
            let planner = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());
            let z_nominal = (layer_index as f64) * (self.profile.layer_height_mm as f64);
            planner.evaluate_target_layer_height_at_z(triangles, z_nominal)
        } else {
            self.profile.layer_height_mm as f64
        };
        let z_mm = (layer_index as f64 + 1.0) * h_mm;
        let mut ctx = HookExecutionContext::new(
            layer_index,
            z_mm,
            self.base_nozzle_temp_c,
            self.profile.max_part_fan_pwm,
        );

        // PreMultiWall plugin hook
        self.plugin_manager
            .execute_stage(SlicerHookStage::PreMultiWall, &mut self.world, &mut ctx);

        // First-layer bed adhesion (Skirt / Brim / Raft)
        if layer_index == 0 && self.profile.adhesion_kind != AdhesionKind::None {
            let adhesion_cfg = AdhesionConfig {
                kind: self.profile.adhesion_kind,
                skirt_loops: self.profile.skirt_loops as usize,
                brim_loops: self.profile.brim_loops as usize,
                ..AdhesionConfig::new_default()
            };
            let adhesion_pass = AdhesionPass::new(adhesion_cfg);
            adhesion_pass.run_pass(
                &mut self.world,
                contours,
                z_mm,
                h_mm,
                self.profile.outer_wall_width_mm as f64,
            );
        }

        // 1. Generate multi-wall concentric perimeter loops and innermost infill boundary
        for (island_idx, contour) in contours.iter().enumerate() {
            let (perimeters, infill_boundary) = generate_multiwall_perimeters(
                contour,
                self.profile.perimeter_count as usize,
                self.profile.outer_wall_width_mm as f64,
            );

            for (ring, poly) in perimeters.into_iter().enumerate() {
                let wall_w = if ring == 0 {
                    self.profile.outer_wall_width_mm as f64
                } else {
                    self.profile.inner_wall_width_mm as f64
                };

                let mut vertices: Vec<BeadVertex> = poly
                    .vertices
                    .iter()
                    .map(|p| BeadVertex {
                        x: p[0],
                        y: p[1],
                        z: z_mm,
                        width_mm: wall_w,
                        height_mm: h_mm,
                    })
                    .collect();
                if let Some(&first) = vertices.first() {
                    vertices.push(first);
                }

                let mut bead = ExtrusionBeadComponent {
                    vertices,
                    is_closed_loop: true,
                    role_tag: if ring == 0 {
                        "Perimeter::Outer"
                    } else {
                        "Perimeter::Inner"
                    },
                };

                if self.profile.enable_fuzzy_skin && ring == 0 {
                    let fuzzy_cfg = FuzzySkinConfig {
                        enabled: true,
                        thickness_mm: self.profile.fuzzy_skin_thickness_mm as f64,
                        point_distance_mm: self.profile.fuzzy_skin_point_distance_mm as f64,
                        ..FuzzySkinConfig::new_default()
                    };
                    let fuzzy_pass = FuzzySkinPass::new(fuzzy_cfg);
                    fuzzy_pass.apply_fuzzy_skin_to_bead(&mut bead, layer_index);
                }

                self.world.spawn_perimeter(
                    PerimeterLoopComponent {
                        island_id: island_idx as u32,
                        layer_index,
                        concentric_ring_index: ring as u32,
                        has_upper_neighbor: (layer_index + 1) < total_layers,
                        has_lower_neighbor: layer_index > 0,
                    },
                    bead,
                );
            }

            // PreInfill plugin hook
            self.plugin_manager
                .execute_stage(SlicerHookStage::PreInfill, &mut self.world, &mut ctx);

            // Infill generation
            if let Some(infill_poly) = infill_boundary {
                let is_skin = layer_index == 0 || (layer_index + 1) >= total_layers;
                let infill_beads = if self.profile.enable_solid_skin_detection {
                    let solid_pass = SolidLayersPass::new(SolidLayersConfig::new(
                        self.profile.solid_layers_top as usize,
                        self.profile.solid_layers_bottom as usize,
                    ));
                    let above = if (layer_index + 1) >= total_layers {
                        &[][..]
                    } else {
                        contours
                    };
                    let below = if layer_index == 0 {
                        &[][..]
                    } else {
                        contours
                    };
                    let sparse_spacing = (self.profile.inner_wall_width_mm as f64)
                        / infill_density.clamp(0.05, 1.0);
                    solid_pass.generate_classified_infill(
                        &infill_poly,
                        above,
                        below,
                        z_mm,
                        layer_index,
                        h_mm,
                        self.profile.inner_wall_width_mm as f64,
                        sparse_spacing,
                    )
                } else if is_skin {
                    MultiPatternInfillGenerator::generate_monotonic_solid_skin(
                        &infill_poly,
                        z_mm,
                        layer_index,
                        h_mm,
                        self.profile.inner_wall_width_mm as f64,
                    )
                } else {
                    MultiPatternInfillGenerator::generate_sparse_infill(
                        infill_pattern,
                        &infill_poly,
                        z_mm,
                        layer_index,
                        h_mm,
                        self.profile.inner_wall_width_mm as f64,
                        infill_density,
                    )
                };

                for (b_idx, bead) in infill_beads.into_iter().enumerate() {
                    let meta = PerimeterLoopComponent {
                        island_id: 50_000 + (island_idx as u32 * 1_000) + (b_idx as u32),
                        layer_index,
                        concentric_ring_index: 254,
                        has_upper_neighbor: (layer_index + 1) < total_layers,
                        has_lower_neighbor: layer_index > 0,
                    };
                    self.world.spawn_perimeter(meta, bead);
                }
            }
        }

        // 2. Variable-width wall pass
        let vw_pass = VariableWidthWallPass::new_default();
        vw_pass.run_pass(&mut self.world);
        for (island_idx, contour) in contours.iter().enumerate() {
            if let Some(medial_bead) = vw_pass.generate_medial_axis_variable_bead(contour, z_mm, h_mm) {
                let meta = PerimeterLoopComponent {
                    island_id: 80_000 + (island_idx as u32 * 1_000),
                    layer_index,
                    concentric_ring_index: 251,
                    has_upper_neighbor: (layer_index + 1) < total_layers,
                    has_lower_neighbor: layer_index > 0,
                };
                self.world.spawn_perimeter(meta, medial_bead);
            }
        }

        // 3. Sacrificial overhang supports & organic tree branches
        if !triangles.is_empty() && self.intent.support_free < 0.80 {
            let support_pass = OverhangSupportPass::new_default();
            if layer_index == 0 {
                support_pass.run_pass(&mut self.world, triangles, self.intent, h_mm);
            }
            support_pass.generate_organic_tree_support_branches(
                &mut self.world,
                triangles,
                layer_index,
                z_mm,
                h_mm,
            );
        }
        self.plugin_manager
            .execute_stage(SlicerHookStage::PostSupportTree, &mut self.world, &mut ctx);

        // 3b. Unsupported void bridging
        if self.profile.enable_bridging && layer_index > 0 {
            let bridge_pass = BridgingPass::new(BridgeConfig::new_default());
            for (island_idx, contour) in contours.iter().enumerate() {
                let bridge_beads = bridge_pass.generate_bridge_lines(
                    contour,
                    contours,
                    z_mm,
                    h_mm,
                    self.profile.inner_wall_width_mm as f64,
                );
                for (b_idx, bead) in bridge_beads.into_iter().enumerate() {
                    let meta = PerimeterLoopComponent {
                        island_id: 60_000 + (island_idx as u32 * 1_000) + (b_idx as u32),
                        layer_index,
                        concentric_ring_index: 253,
                        has_upper_neighbor: (layer_index + 1) < total_layers,
                        has_lower_neighbor: true,
                    };
                    self.world.spawn_perimeter(meta, bead);
                }
            }
        }

        // 4. Brick-stacking staggered perimeters & interlocking keyways
        if self.profile.enable_brick_stacking {
            let brick_pass = BrickStackTopologyPlugin::with_layer(self.profile.brick_stagger_ratio, layer_index);
            brick_pass.run_pass(&mut self.world);
            brick_pass.apply_radial_interlocking_keyways(&mut self.world);
        }
        self.plugin_manager
            .execute_stage(SlicerHookStage::PostBrickStack, &mut self.world, &mut ctx);

        // 5. Anti-warp mouse-ear pads & convective cooling fins
        self.plugin_manager
            .execute_stage(SlicerHookStage::PreCoolingFins, &mut self.world, &mut ctx);
        let cooling_fins = CoolingFinPass::ad5m_default();
        cooling_fins.run_pass(
            &mut self.world,
            contours,
            layer_index,
            z_mm,
            h_mm,
            self.profile.outer_wall_width_mm as f64,
        );

        // 6. Scarf joint seams
        self.plugin_manager
            .execute_stage(SlicerHookStage::PreScarfSeam, &mut self.world, &mut ctx);
        let mut scarf_pass = ScarfSeamPass::new_default();
        scarf_pass.current_layer = Some(layer_index);
        scarf_pass.run_pass(&mut self.world);

        // 7. Open-frame aerothermal windbreak shields
        let mut aero_pass = AeroThermalCoolingPass::ad5m_open_frame_default();
        aero_pass.current_layer = Some(layer_index);
        aero_pass.run_pass(&mut self.world);

        // 8. Rheology and layer thermal ramping
        let rheo = FirstLayerRheologyPass::new_default();
        rheo.run_pass(&mut self.world);

        let (layer_temp_c, layer_fan_pwm) = rheo.thermal_profile_for_layer(
            self.base_nozzle_temp_c,
            self.profile.max_part_fan_pwm,
            layer_index,
        );
        ctx.nozzle_temp_c = layer_temp_c;
        ctx.part_fan_pwm = layer_fan_pwm;

        // 9. Viscoelastic coasting and anti-ooze taper
        self.plugin_manager
            .execute_stage(SlicerHookStage::PrePurgeAndOoze, &mut self.world, &mut ctx);
        let purge_pass = PurgeAndAntiOozePass::new_default();
        purge_pass.apply_viscoelastic_coasting_and_wipe(&mut self.world);

        // 9b. Top-surface micro-planarizing ironing
        if self.profile.enable_ironing && IroningPass::is_top_layer(layer_index, total_layers) {
            let ironing_pass = IroningPass::new(IroningConfig::new_default());
            for (island_idx, contour) in contours.iter().enumerate() {
                let iron_beads = ironing_pass.generate_ironing_passes(contour, z_mm, h_mm);
                for (i_idx, bead) in iron_beads.into_iter().enumerate() {
                    let meta = PerimeterLoopComponent {
                        island_id: 70_000 + (island_idx as u32 * 1_000) + (i_idx as u32),
                        layer_index,
                        concentric_ring_index: 252,
                        has_upper_neighbor: false,
                        has_lower_neighbor: true,
                    };
                    self.world.spawn_perimeter(meta, bead);
                }
            }
        }

        // 10. DAG Topological Sort & Spline Encoding
        let raw_layer_entities: Vec<EntityId> = self
            .world
            .perimeters
            .iter()
            .filter(|(_, m)| m.layer_index == layer_index)
            .map(|(id, _)| *id)
            .collect();
        let layer_entities = self.world.topological_sort_entities(&raw_layer_entities);

        let mut packets = Vec::new();
        if self.profile.enable_travel_opt {
            let planner = TravelPlanner::new(TravelPlannerConfig::new_default());
            let mut layer_beads: Vec<ExtrusionBeadComponent> = Vec::new();
            for id in &layer_entities {
                if let Some(bead) = self.world.beads.get(id) {
                    layer_beads.push(bead.clone());
                }
            }
            let report = planner.plan_layer_travel(&layer_beads, contours);
            for bead in &report.ordered_beads {
                let mut seg_pkts = encode_bead_to_vectra_ir_splines(
                    bead,
                    feedrate_mm_s,
                    layer_temp_c,
                    layer_fan_pwm,
                    &mut self.cumulative_extruder_mm,
                );
                packets.append(&mut seg_pkts);
            }
        } else {
            for id in layer_entities {
                if let Some(bead) = self.world.beads.get(&id) {
                    let mut seg_pkts = encode_bead_to_vectra_ir_splines(
                        bead,
                        feedrate_mm_s,
                        layer_temp_c,
                        layer_fan_pwm,
                        &mut self.cumulative_extruder_mm,
                    );
                    packets.append(&mut seg_pkts);
                }
            }
        }

        // PostVectraIrCompile plugin hook
        self.plugin_manager
            .execute_stage(SlicerHookStage::PostVectraIrCompile, &mut self.world, &mut ctx);

        // 11. Maintain 16-layer sliding window
        if layer_index >= SLIDING_WINDOW_LAYERS {
            let new_base = layer_index - SLIDING_WINDOW_LAYERS + 1;
            self.world.advance_sliding_window(new_base);
        }

        packets
    }

    /// Evaluates adaptive layer allocations across `triangles` using `AdaptiveLayerPlanner`.
    pub fn plan_adaptive_layers(
        &self,
        triangles: &[QuantizedTriangleMicron],
        z_min_mm: f64,
        z_max_mm: f64,
    ) -> Vec<crate::adaptive_layers::LayerAllocation> {
        let planner = AdaptiveLayerPlanner::new(AdaptiveLayerConfig::new_default());
        planner.plan_adaptive_layers(triangles, z_min_mm, z_max_mm)
    }

    /// Helper performing the full Two-Pass Radix Vaulting on a raw triangle slice.
    pub fn vault_raw_triangles(
        raw_triangles: &[QuantizedTriangleMicron],
        sorted_out: &mut [QuantizedTriangleMicron],
    ) -> IngestVault {
        let mut vault = IngestVault::new();
        for tri in raw_triangles {
            vault.pass1_tally_triangle(tri);
        }
        vault.pass2_radix_scatter_and_vault(raw_triangles, sorted_out);
        vault
    }
}
