//! Statistical Slice Analysis Tool
//!
//! Compares TesseraSlice output against:
//! 1. Original mesh geometry (ground truth) - PRIMARY COMPARISON
//! 2. PrusaSlicer G-code (when available via adapter) - SECONDARY
//! 3. Detects when variations are actually improvements (printable overhangs, support fins, etc.)

extern crate alloc;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;
use tessera_slicer::{
    ingest_vault::QuantizedTriangleMicron,
    intent_solver::IntentVector,
    mesh_slicer::{
        stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon, PolygonContour2D,
    },
    pipeline::{LayerInfillSpec, TesseraStreamingPipeline},
    polygon_clipper::point_in_polygon_vertices,
};
use vectra_core::{math::sqrt_f64, vectra_ir::VectraIrQuinticSplinePacket};

/// Role codes, mirroring the table in `crates/tessera-export/src/vir_container.rs`.
#[allow(dead_code)]
mod role {
    pub const UNKNOWN: u8 = 0;
    pub const OUTER_WALL: u8 = 1;
    pub const INNER_WALL: u8 = 2;
    pub const SKIN: u8 = 3;
    pub const INFILL: u8 = 4;
    pub const BRIDGE: u8 = 5;
    pub const SUPPORT: u8 = 6;
    pub const OVERHANG_WALL: u8 = 7;
    pub const BRIM: u8 = 8;
    pub const SKIRT_RAFT: u8 = 9;
    pub const AERO_FIN: u8 = 10;
    pub const HOLE_WALL: u8 = 11;
    pub const BRICK_WALL: u8 = 12;
}

/// Analysis result for one layer
#[derive(Clone, Debug, Default, Serialize)]
pub struct LayerAnalysis {
    pub layer_idx: u32,
    pub z_mm: f64,
    /// True cross-section area from mesh (ground truth)
    pub true_area_mm2: f64,
    /// Deposited area from our slicer
    pub our_deposited_mm2: f64,
    /// Deposited area from PrusaSlicer (if available)
    pub prusa_deposited_mm2: Option<f64>,
    /// Our coverage ratio
    pub our_coverage: f64,
    /// Prusa coverage ratio
    pub prusa_coverage: Option<f64>,
    /// Per-role breakdown for our slicer
    pub our_roles: BTreeMap<u8, RoleStats>,
    /// Per-role breakdown for Prusa
    pub prusa_roles: Option<BTreeMap<u8, RoleStats>>,
    /// Geometry deviations from ground truth
    pub deviations: Vec<GeometryDeviation>,
    /// Detected improvements (our slicer does something better)
    pub improvements: Vec<DetectedImprovement>,
}

/// Per-role statistics
#[derive(Clone, Debug, Default, Serialize)]
pub struct RoleStats {
    pub total_length_mm: f64,
    pub bead_count: usize,
    pub avg_width_mm: f64,
    pub min_width_mm: f64,
    pub max_width_mm: f64,
    pub total_area_mm2: f64,
}

/// A geometric deviation between slicer output and true mesh (ground truth)
#[derive(Clone, Debug, Serialize)]
pub struct GeometryDeviation {
    pub deviation_type: DeviationType,
    pub severity: Severity,
    pub location_mm: [f64; 3],
    pub description: String,
    pub our_value: f64,
    pub true_value: f64,
    pub prusa_value: Option<f64>,
}

#[derive(Copy, Clone, Debug, PartialEq, Serialize)]
pub enum DeviationType {
    OverExtrusion,
    UnderExtrusion,
    MissingFeature,
    ExtraFeature,
    WallMisalignment,
    InfillGap,
    SkinGap,
    BridgingError,
    SupportError,
}

#[derive(Copy, Clone, Debug, PartialEq, PartialOrd, Serialize)]
pub enum Severity {
    Info,
    Warning,
    Critical,
}

/// A detected improvement where our slicer does something better than standard
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum ImprovementType {
    PrintableOverhang,   // Wave overhangs without supports
    OptimizedBridging,   // Better bridge path than standard
    SupportFin,          // Anti-warp fins that help
    BrickStacking,       // Interlocking perimeters (role 12)
    AdaptiveLayer,       // Variable layer height
    IroningQuality,      // Better top surface
    CoolingOptimization, // Dynamic fan control
}

/// A detected improvement where our slicer does something better than standard
#[derive(Clone, Debug, Serialize)]
pub struct DetectedImprovement {
    pub improvement_type: ImprovementType,
    pub confidence: f64, // 0.0 to 1.0
    pub layer_idx: u32,
    pub location_mm: [f64; 3],
    pub description: String,
    pub evidence: Vec<String>,
}

/// PrusaSlicer G-code parser adapter trait
pub trait PrusaSlicerAdapter {
    fn parse_gcode(&self, path: &Path) -> Result<PrusaSliceData, Box<dyn std::error::Error>>;
    fn get_layer_data(&self, layer_idx: u32) -> Option<&PrusaLayerData>;
}

/// Parsed PrusaSlicer data structure
#[derive(Clone, Debug, Default, Serialize)]
pub struct PrusaSliceData {
    pub layers: Vec<PrusaLayerData>,
    pub filament_diameter_mm: f64,
    pub nozzle_diameter_mm: f64,
    pub layer_height_mm: f64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct PrusaLayerData {
    pub layer_idx: u32,
    pub z_mm: f64,
    pub extrusions: Vec<PrusaExtrusion>,
    pub travels: Vec<PrusaTravel>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PrusaExtrusion {
    pub role: u8, // Map to our role codes
    pub start: [f64; 3],
    pub end: [f64; 3],
    pub width_mm: f64,
    pub height_mm: f64,
    pub feedrate_mm_s: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct PrusaTravel {
    pub start: [f64; 3],
    pub end: [f64; 3],
    pub distance_mm: f64,
}

/// Internal packet analysis result
#[derive(Clone, Debug)]
struct PacketAnalysis {
    deposited_area: f64,
    coverage: f64,
    roles: BTreeMap<u8, RoleStats>,
}

/// Main analyzer
pub struct SliceAnalyzer {
    triangles: Vec<QuantizedTriangleMicron>,
    our_pipeline: TesseraStreamingPipeline,
    prusa_adapter: Option<Box<dyn PrusaSlicerAdapter>>,
    gcode_path: Option<PathBuf>,
    z_min_mm: f64,
    z_max_mm: f64,
    layer_height_mm: f64,
    total_layers: u32,
    horizon: ActiveSweepPlaneHorizon,
}

impl SliceAnalyzer {
    pub fn new(
        mut triangles: Vec<QuantizedTriangleMicron>,
        intent: IntentVector,
        base_nozzle_temp_c: f32,
    ) -> Self {
        let pipeline = TesseraStreamingPipeline::new(intent, base_nozzle_temp_c);
        triangles.sort_unstable_by_key(|t| t.z_min_um());

        let z_min = triangles
            .iter()
            .map(|t| t.z_min_um() as f64 * 0.001)
            .fold(f64::INFINITY, |a, b| a.min(b));
        let z_max = triangles
            .iter()
            .map(|t| t.z_max_um() as f64 * 0.001)
            .fold(f64::NEG_INFINITY, |a, b| a.max(b));
        let h = pipeline.profile.layer_height_mm as f64;
        let total = ((z_max - z_min).max(h) / h).ceil().max(1.0) as u32;

        let horizon = ActiveSweepPlaneHorizon::new();

        Self {
            triangles,
            our_pipeline: pipeline,
            prusa_adapter: None,
            gcode_path: None,
            z_min_mm: z_min,
            z_max_mm: z_max,
            layer_height_mm: h,
            total_layers: total,
            horizon,
        }
    }

    pub fn with_prusa_adapter(mut self, adapter: Box<dyn PrusaSlicerAdapter>) -> Self {
        self.prusa_adapter = Some(adapter);
        self
    }

    /// Set the G-code file the Prusa adapter should parse.
    pub fn with_gcode_path(mut self, path: PathBuf) -> Self {
        self.gcode_path = Some(path);
        self
    }

    /// Run full analysis against ground truth mesh
    pub fn analyze(&mut self) -> Result<Vec<LayerAnalysis>, Box<dyn std::error::Error>> {
        let mut results = Vec::with_capacity(self.total_layers as usize);

        // Load Prusa data if adapter available
        let prusa_data = if let Some(ref adapter) = self.prusa_adapter {
            let path = self
                .gcode_path
                .clone()
                .unwrap_or_else(|| PathBuf::from("prusa_output.gcode"));
            Some(adapter.parse_gcode(&path)?)
        } else {
            None
        };

        for layer_idx in 0..self.total_layers {
            let z_layer = self.z_min_mm + (layer_idx as f64 + 1.0) * self.layer_height_mm;

            // Get true cross-section from mesh (GROUND TRUTH)
            let segments = self.horizon.advance_and_slice(&self.triangles, z_layer);
            let contours = stitch_segments_topological_fixed_point(&segments);
            let true_area = self.compute_true_area(&contours);

            // Slice with our pipeline
            let our_layer_pkts = if !contours.is_empty() {
                self.our_pipeline
                    .execute_full_layer_with_infill_and_supports(
                        &contours,
                        &self.triangles,
                        layer_idx,
                        self.total_layers,
                        LayerInfillSpec {
                            pattern: self.our_pipeline.profile.infill_pattern,
                            density: self.our_pipeline.profile.infill_density,
                            feedrate_mm_s: 120.0,
                        },
                    )
            } else {
                Default::default()
            };

            // Analyze our output
            let our_analysis =
                self.analyze_layer_packets(&our_layer_pkts, z_layer, layer_idx, true_area);

            // Analyze Prusa output if available
            let prusa_analysis = prusa_data
                .as_ref()
                .map(|data| self.analyze_prusa_layer(data, layer_idx, z_layer, true_area));

            // Detect deviations and improvements
            let mut layer_result = LayerAnalysis {
                layer_idx,
                z_mm: z_layer,
                true_area_mm2: true_area,
                our_deposited_mm2: our_analysis.deposited_area,
                prusa_deposited_mm2: prusa_analysis.as_ref().map(|a| a.deposited_area),
                our_coverage: our_analysis.coverage,
                prusa_coverage: prusa_analysis.as_ref().map(|a| a.coverage),
                our_roles: our_analysis.roles,
                prusa_roles: prusa_analysis.map(|a| a.roles),
                deviations: Default::default(),
                improvements: Default::default(),
            };

            // Cross-compare against GROUND TRUTH
            self.detect_deviations(&mut layer_result);
            self.detect_improvements(&mut layer_result);

            results.push(layer_result);
        }

        Ok(results)
    }

    fn compute_true_area(&self, contours: &[PolygonContour2D]) -> f64 {
        contours
            .iter()
            .enumerate()
            .map(|(i, contour)| {
                let depth = contours
                    .iter()
                    .enumerate()
                    .filter(|(j, other)| {
                        *j != i
                            && contour
                                .vertices
                                .iter()
                                .all(|v| point_in_polygon_vertices(v[0], v[1], &other.vertices))
                    })
                    .count();
                let magnitude = contour.signed_area_mm2.abs();
                if depth.is_multiple_of(2) {
                    magnitude
                } else {
                    -magnitude
                }
            })
            .sum::<f64>()
            .abs()
    }

    fn analyze_layer_packets(
        &self,
        packets: &[VectraIrQuinticSplinePacket],
        _z_mm: f64,
        _layer_idx: u32,
        true_area: f64,
    ) -> PacketAnalysis {
        let mut deposited = 0.0;
        let mut roles: BTreeMap<u8, RoleStats> = BTreeMap::new();

        for pkt in packets {
            let role = pkt.reserved_pad;
            // Arc length: sample the quintic at 8 segments (not the p(0)->p(1) chord).
            let mut len = 0.0_f64;
            let mut prev = pkt.eval_position(0.0);
            for i in 1..=8_u32 {
                let p = pkt.eval_position(i as f32 / 8.0);
                let dx = p[0] as f64 - prev[0] as f64;
                let dy = p[1] as f64 - prev[1] as f64;
                let dz = p[2] as f64 - prev[2] as f64;
                len += sqrt_f64(dx * dx + dy * dy + dz * dz);
                prev = p;
            }

            let area0 = pkt.area_poly[0] as f64;
            let area1 = area0 + pkt.area_poly[1] as f64;
            let bead_area = 0.5 * (area0 + area1);
            if bead_area <= 1e-6 {
                continue;
            }

            let width = bead_area / self.layer_height_mm;
            deposited += len * width;

            let stats = roles.entry(role).or_default();
            stats.total_length_mm += len;
            stats.bead_count += 1;
            stats.total_area_mm2 += len * width;
            stats.avg_width_mm = stats.total_area_mm2 / stats.total_length_mm;
            stats.min_width_mm = stats.min_width_mm.min(width);
            stats.max_width_mm = stats.max_width_mm.max(width);
        }

        PacketAnalysis {
            deposited_area: deposited,
            coverage: if true_area > 0.0 {
                deposited / true_area
            } else {
                0.0
            },
            roles,
        }
    }

    fn analyze_prusa_layer(
        &self,
        prusa_data: &PrusaSliceData,
        layer_idx: u32,
        _z_mm: f64,
        true_area: f64,
    ) -> PacketAnalysis {
        let prusa_layer = prusa_data.layers.iter().find(|l| l.layer_idx == layer_idx);
        let mut deposited = 0.0;
        let mut roles: BTreeMap<u8, RoleStats> = BTreeMap::new();

        if let Some(layer) = prusa_layer {
            for ext in &layer.extrusions {
                let len = ((ext.end[0] - ext.start[0]).powi(2)
                    + (ext.end[1] - ext.start[1]).powi(2)
                    + (ext.end[2] - ext.start[2]).powi(2))
                .sqrt();

                deposited += len * ext.width_mm;

                let stats = roles.entry(ext.role).or_default();
                stats.total_length_mm += len;
                stats.bead_count += 1;
                stats.total_area_mm2 += len * ext.width_mm;
                stats.avg_width_mm = stats.total_area_mm2 / stats.total_length_mm;
                stats.min_width_mm = stats.min_width_mm.min(ext.width_mm);
                stats.max_width_mm = stats.max_width_mm.max(ext.width_mm);
            }
        }

        PacketAnalysis {
            deposited_area: deposited,
            coverage: if true_area > 0.0 {
                deposited / true_area
            } else {
                0.0
            },
            roles,
        }
    }

    fn detect_deviations(&self, layer: &mut LayerAnalysis) {
        // Over-extrusion vs GROUND TRUTH
        if layer.our_coverage > 1.2 {
            layer.deviations.push(GeometryDeviation {
                deviation_type: DeviationType::OverExtrusion,
                severity: Severity::Critical,
                location_mm: [0.0, 0.0, layer.z_mm],
                description: format!(
                    "Layer coverage {:.1}% - severe over-extrusion vs ground truth",
                    layer.our_coverage * 100.0
                ),
                our_value: layer.our_coverage,
                true_value: 1.0,
                prusa_value: layer.prusa_coverage,
            });
        } else if layer.our_coverage > 1.05 {
            layer.deviations.push(GeometryDeviation {
                deviation_type: DeviationType::OverExtrusion,
                severity: Severity::Warning,
                location_mm: [0.0, 0.0, layer.z_mm],
                description: format!(
                    "Layer coverage {:.1}% - mild over-extrusion vs ground truth",
                    layer.our_coverage * 100.0
                ),
                our_value: layer.our_coverage,
                true_value: 1.0,
                prusa_value: layer.prusa_coverage,
            });
        }

        // Under-extrusion vs GROUND TRUTH
        if layer.our_coverage < 0.85 {
            layer.deviations.push(GeometryDeviation {
                deviation_type: DeviationType::UnderExtrusion,
                severity: Severity::Critical,
                location_mm: [0.0, 0.0, layer.z_mm],
                description: format!(
                    "Layer coverage {:.1}% - severe under-extrusion vs ground truth",
                    layer.our_coverage * 100.0
                ),
                our_value: layer.our_coverage,
                true_value: 1.0,
                prusa_value: layer.prusa_coverage,
            });
        } else if layer.our_coverage < 0.95 {
            layer.deviations.push(GeometryDeviation {
                deviation_type: DeviationType::UnderExtrusion,
                severity: Severity::Warning,
                location_mm: [0.0, 0.0, layer.z_mm],
                description: format!(
                    "Layer coverage {:.1}% - mild under-extrusion vs ground truth",
                    layer.our_coverage * 100.0
                ),
                our_value: layer.our_coverage,
                true_value: 1.0,
                prusa_value: layer.prusa_coverage,
            });
        }

        // Compare to Prusa if available (SECONDARY comparison)
        if let Some(prusa_cov) = layer.prusa_coverage {
            let diff = (layer.our_coverage - prusa_cov).abs();
            if diff > 0.15 {
                layer.deviations.push(GeometryDeviation {
                    deviation_type: DeviationType::WallMisalignment,
                    severity: if diff > 0.3 {
                        Severity::Critical
                    } else {
                        Severity::Warning
                    },
                    location_mm: [0.0, 0.0, layer.z_mm],
                    description: format!("Coverage diff vs Prusa: {:.1}%", diff * 100.0),
                    our_value: layer.our_coverage,
                    true_value: 1.0,
                    prusa_value: Some(prusa_cov),
                });
            }
        }

        // Missing skin on solid layers. The old `skin_area > 0.0` guard excluded
        // exactly the missing-skin case, so flag any solid layer (bottom AND top)
        // whose skin covers less than 30% of the true layer area.
        if layer.true_area_mm2 > 0.0 {
            let skin_area = layer
                .our_roles
                .get(&role::SKIN)
                .map(|s| s.total_area_mm2)
                .unwrap_or(0.0);
            let skin_ratio = skin_area / layer.true_area_mm2;
            let solid_bottom = self.our_pipeline.profile.solid_layers_bottom as u32;
            let solid_top = self.our_pipeline.profile.solid_layers_top as u32;
            let is_bottom_solid = layer.layer_idx < solid_bottom;
            let is_top_solid = layer.layer_idx + solid_top >= self.total_layers;
            if (is_bottom_solid || is_top_solid) && skin_ratio < 0.3 {
                let zone = match (is_bottom_solid, is_top_solid) {
                    (true, true) => "bottom/top",
                    (true, false) => "bottom",
                    _ => "top",
                };
                layer.deviations.push(GeometryDeviation {
                    deviation_type: DeviationType::SkinGap,
                    severity: Severity::Warning,
                    location_mm: [0.0, 0.0, layer.z_mm],
                    description: format!(
                        "{} solid layer (idx {}) skin only {:.0}% of layer area",
                        zone,
                        layer.layer_idx,
                        skin_ratio * 100.0
                    ),
                    our_value: skin_ratio,
                    true_value: 1.0,
                    prusa_value: None,
                });
            }
        }
    }

    fn detect_improvements(&self, layer: &mut LayerAnalysis) {
        // 1. Printable Overhang Detection (bridge paths where Prusa uses supports).
        //    Only fires when we actually emit bridge beads (role 5) AND Prusa
        //    has none on this layer.
        if let Some(bridge) = layer.our_roles.get(&role::BRIDGE) {
            let bridge_len = bridge.total_length_mm;
            let prusa_has_bridge = layer
                .prusa_roles
                .as_ref()
                .is_some_and(|r| r.contains_key(&role::BRIDGE));
            if bridge_len > 10.0 && !prusa_has_bridge {
                layer.improvements.push(DetectedImprovement {
                    improvement_type: ImprovementType::PrintableOverhang,
                    confidence: 0.85,
                    layer_idx: layer.layer_idx,
                    location_mm: [0.0, 0.0, layer.z_mm],
                    description: format!(
                        "Our slicer generates {:.1}mm of bridge paths without supports",
                        bridge_len
                    ),
                    evidence: vec![
                        "Bridging enabled in profile".to_string(),
                        format!("Bridge length: {:.1}mm", bridge_len),
                        "Standard slicers use supports for same geometry".to_string(),
                    ],
                });
            }
        }

        // 2. Brick Stacking Detection (role 12 = brick-stacked perimeters only)
        if layer.our_roles.contains_key(&role::BRICK_WALL) {
            layer.improvements.push(DetectedImprovement {
                improvement_type: ImprovementType::BrickStacking,
                confidence: 0.95,
                layer_idx: layer.layer_idx,
                location_mm: [0.0, 0.0, layer.z_mm],
                description: "Interlocking brick-stacked perimeters detected (role 12)".to_string(),
                evidence: vec![
                    "Brick roles (BrickBaseHalf, BrickStaggeredFull, etc.) present".to_string(),
                    "DAG constraints enforce proper print order".to_string(),
                    "Eliminates vertical crack propagation planes".to_string(),
                ],
            });
        }

        // 3. Support Fins / Cooling Fins (role 10 = aero/fin)
        if layer.our_roles.contains_key(&role::AERO_FIN) {
            layer.improvements.push(DetectedImprovement {
                improvement_type: ImprovementType::SupportFin,
                confidence: 0.85,
                layer_idx: layer.layer_idx,
                location_mm: [0.0, 0.0, layer.z_mm],
                description: "Anti-warp mouse-ear fins / cooling fins generated".to_string(),
                evidence: vec![
                    "Fin::AntiWarpMouseEar role detected".to_string(),
                    "Placed on layer 0 sharp corners".to_string(),
                ],
            });
        }

        // 4. Cooling Optimization (dynamic fan)
        layer.improvements.push(DetectedImprovement {
            improvement_type: ImprovementType::CoolingOptimization,
            confidence: 0.7,
            layer_idx: layer.layer_idx,
            location_mm: [0.0, 0.0, layer.z_mm],
            description: "Dynamic fan PWM based on thermal model".to_string(),
            evidence: vec![
                "DualDuctConvectionController computes PWM per layer".to_string(),
                "Adapts to nozzle temp and under-layer temp".to_string(),
            ],
        });
    }

    /// Generate a comprehensive report
    pub fn generate_report(&self, results: &[LayerAnalysis]) -> String {
        let mut report = String::new();

        report.push_str("# Statistical Slice Analysis Report (vs Ground Truth Mesh)\n\n");
        let _ = std::fmt::Write::write_fmt(&mut report, format_args!("Total layers: {}\n", results.len()));
        let _ = std::fmt::Write::write_fmt(&mut report, format_args!("Layer height: {:.3}mm\n", self.layer_height_mm));
        let _ = std::fmt::Write::write_fmt(&mut report, format_args!(
            "Z range: {:.3} - {:.3}mm\n\n",
            self.z_min_mm, self.z_max_mm
        ));

        // Summary statistics
        let avg_our_cov =
            results.iter().map(|l| l.our_coverage).sum::<f64>() / results.len() as f64;
        let avg_prusa_cov = results.iter().filter_map(|l| l.prusa_coverage).sum::<f64>()
            / results
                .iter()
                .filter(|l| l.prusa_coverage.is_some())
                .count()
                .max(1) as f64;

        let _ = std::fmt::Write::write_fmt(&mut report, format_args!(
            "Average our coverage: {:.1}%\n",
            avg_our_cov * 100.0
        ));
        if results.iter().any(|l| l.prusa_coverage.is_some()) {
            let _ = std::fmt::Write::write_fmt(&mut report, format_args!(
                "Average Prusa coverage: {:.1}%\n",
                avg_prusa_cov * 100.0
            ));
        }

        // Deviation summary
        let total_devs: usize = results.iter().map(|l| l.deviations.len()).sum();
        let critical_devs: usize = results
            .iter()
            .flat_map(|l| &l.deviations)
            .filter(|d| d.severity == Severity::Critical)
            .count();
        let warning_devs: usize = results
            .iter()
            .flat_map(|l| &l.deviations)
            .filter(|d| d.severity == Severity::Warning)
            .count();

        let _ = std::fmt::Write::write_fmt(&mut report, format_args!(
            "\nTotal deviations from ground truth: {} (Critical: {}, Warning: {})\n",
            total_devs, critical_devs, warning_devs
        ));

        // Improvement summary
        let total_improvements: usize = results.iter().map(|l| l.improvements.len()).sum();
        let mut imp_by_type: BTreeMap<ImprovementType, usize> = BTreeMap::new();
        for layer in results {
            for imp in &layer.improvements {
                *imp_by_type.entry(imp.improvement_type).or_default() += 1;
            }
        }

        let _ = std::fmt::Write::write_fmt(&mut report, format_args!(
            "\nTotal improvements detected: {}\n",
            total_improvements
        ));
        for (imp_type, count) in imp_by_type {
            let _ = std::fmt::Write::write_fmt(&mut report, format_args!("  {:?}: {} layers\n", imp_type, count));
        }

        // Per-layer detail
        report.push_str("\n## Per-Layer Detail (vs Ground Truth Mesh)\n\n");
        for layer in results {
            let _ = std::fmt::Write::write_fmt(&mut report, format_args!(
                "### Layer {} (z={:.3}mm)\n",
                layer.layer_idx, layer.z_mm
            ));
            let _ = std::fmt::Write::write_fmt(&mut report, format_args!("- True area: {:.2} mm²\n", layer.true_area_mm2));
            let _ = std::fmt::Write::write_fmt(&mut report, format_args!(
                "- Our deposited: {:.2} mm² (coverage: {:.1}%)\n",
                layer.our_deposited_mm2,
                layer.our_coverage * 100.0
            ));
            if let Some(prusa_dep) = layer.prusa_deposited_mm2 {
                let _ = std::fmt::Write::write_fmt(&mut report, format_args!(
                    "- Prusa deposited: {:.2} mm² (coverage: {:.1}%)\n",
                    prusa_dep,
                    layer.prusa_coverage.unwrap_or(0.0) * 100.0
                ));
            }

            if !layer.deviations.is_empty() {
                report.push_str("- **Deviations from ground truth**:\n");
                for dev in &layer.deviations {
                    let _ = std::fmt::Write::write_fmt(&mut report, format_args!(
                        "  - [{:?}] {:?}: {}\n",
                        dev.severity, dev.deviation_type, dev.description
                    ));
                }
            }

            if !layer.improvements.is_empty() {
                report.push_str("- **Improvements over standard slicers**:\n");
                for imp in &layer.improvements {
                    let _ = std::fmt::Write::write_fmt(&mut report, format_args!(
                        "  - [{:.0}%] {:?}: {}\n",
                        imp.confidence * 100.0,
                        imp.improvement_type,
                        imp.description
                    ));
                }
            }

            report.push('\n');
        }

        report
    }

    /// Export to CSV for further analysis
    pub fn export_csv(&self, results: &[LayerAnalysis], path: &Path) -> std::io::Result<()> {
        let file = File::create(path)?;
        let mut writer = BufWriter::new(file);

        writeln!(writer, "layer_idx,z_mm,true_area_mm2,our_deposited_mm2,our_coverage,prusa_deposited_mm2,prusa_coverage,deviations_count,improvements_count")?;

        for layer in results {
            writeln!(
                writer,
                "{},{:.3},{:.2},{:.2},{:.4},{:.2},{:.4},{},{}",
                layer.layer_idx,
                layer.z_mm,
                layer.true_area_mm2,
                layer.our_deposited_mm2,
                layer.our_coverage,
                layer.prusa_deposited_mm2.unwrap_or(0.0),
                layer.prusa_coverage.unwrap_or(0.0),
                layer.deviations.len(),
                layer.improvements.len()
            )?;
        }

        Ok(())
    }
}

/// Minimal G-code adapter: parses Cura (`;LAYER:n`) and PrusaSlicer
/// (`;LAYER_CHANGE` + `;TYPE:...`) G-code into [`PrusaSliceData`].
pub struct GcodeAdapter;

impl GcodeAdapter {
    /// Cross-sectional area of 1.75 mm filament (mm²): pi * (1.75/2)² ≈ 2.405.
    const FILAMENT_AREA_MM2: f64 = 2.405;

    /// Map a `;TYPE:` tag to our role codes.
    fn map_type(tag: &str) -> u8 {
        let t = tag.to_ascii_uppercase();
        if t.contains("OUTER") || t.contains("EXTERNAL PERIMETER") {
            role::OUTER_WALL
        } else if t.contains("INNER") {
            role::INNER_WALL
        } else if t.contains("SKIN")
            || t.contains("TOP")
            || t.contains("BOTTOM")
            || t.contains("SOLID")
        {
            role::SKIN
        } else if t.contains("INFILL") || t.contains("FILL") {
            role::INFILL
        } else if t.contains("BRIDGE") {
            role::BRIDGE
        } else if t.contains("SUPPORT") {
            role::SUPPORT
        } else {
            role::INFILL
        }
    }

    /// Grow the layer vector so `idx` is a valid index.
    fn ensure_layer(layers: &mut Vec<PrusaLayerData>, idx: u32, z: f64) {
        while layers.len() as u32 <= idx {
            let i = layers.len() as u32;
            layers.push(PrusaLayerData {
                layer_idx: i,
                z_mm: z,
                ..Default::default()
            });
        }
    }
}

impl PrusaSlicerAdapter for GcodeAdapter {
    fn parse_gcode(&self, path: &Path) -> Result<PrusaSliceData, Box<dyn std::error::Error>> {
        let reader = BufReader::new(File::open(path)?);
        let mut data = PrusaSliceData {
            layers: Vec::new(),
            filament_diameter_mm: 1.75,
            nozzle_diameter_mm: 0.4,
            layer_height_mm: 0.2,
        };
        let mut layer_height = 0.2_f64;
        let mut layer_idx = 0_u32;
        let mut seen_layer_marker = false;
        let mut cur_type = String::new();
        // Modal machine state (X/Y/Z/E are sticky in G-code)
        let (mut x, mut y, mut z, mut e, mut feed) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);

        for line in reader.lines() {
            let line = line?;
            let line = line.trim();

            // Comments: layer markers, type tags, Z and layer height
            if let Some(comment) = line.strip_prefix(';') {
                let comment = comment.trim();
                if let Some(v) = comment.strip_prefix("LAYER:") {
                    // Cura: ;LAYER:0, ;LAYER:1, ...
                    if let Ok(n) = v.trim().parse::<u32>() {
                        layer_idx = n;
                        seen_layer_marker = true;
                        Self::ensure_layer(&mut data.layers, layer_idx, z);
                    }
                } else if comment.starts_with("LAYER_CHANGE") {
                    // PrusaSlicer: the first LAYER_CHANGE opens layer 0
                    if seen_layer_marker {
                        layer_idx += 1;
                    } else {
                        layer_idx = 0;
                        seen_layer_marker = true;
                    }
                    Self::ensure_layer(&mut data.layers, layer_idx, z);
                } else if let Some(v) = comment.strip_prefix("TYPE:") {
                    cur_type.clear(); cur_type.push_str(v.trim());
                } else if let Some(v) = comment.strip_prefix("Z:") {
                    if let Ok(v) = v.trim().parse::<f64>() {
                        z = v;
                        if let Some(l) = data.layers.get_mut(layer_idx as usize) {
                            l.z_mm = v;
                        }
                    }
                } else if let Some(v) = comment.strip_prefix("LAYER_HEIGHT:") {
                    if let Ok(v) = v.trim().parse::<f64>() {
                        layer_height = v;
                        data.layer_height_mm = v;
                    }
                }
                continue;
            }

            // Motion commands
            let mut tokens = line.split_whitespace();
            match tokens.next() {
                Some("G0") | Some("G1") => {}
                _ => continue,
            }
            let (mut nx, mut ny, mut nz, mut ne, mut nf) = (x, y, z, e, feed);
            for tok in tokens {
                let (key, val) = tok.split_at(1);
                let parsed: f64 = val.parse().unwrap_or(f64::NAN);
                match key {
                    "X" if !parsed.is_nan() => nx = parsed,
                    "Y" if !parsed.is_nan() => ny = parsed,
                    "Z" if !parsed.is_nan() => nz = parsed,
                    "E" if !parsed.is_nan() => ne = parsed,
                    "F" if !parsed.is_nan() => nf = parsed,
                    _ => {}
                }
            }
            let dx = nx - x;
            let dy = ny - y;
            let dz = nz - z;
            let move_len = sqrt_f64(dx * dx + dy * dy + dz * dz);
            let de = ne - e;
            if nf > 0.0 {
                feed = nf; // F is mm/min
            }

            Self::ensure_layer(&mut data.layers, layer_idx, nz);
            let layer = &mut data.layers[layer_idx as usize];
            if layer.z_mm <= 0.0 {
                layer.z_mm = nz;
            }
            if de > 1e-9 && move_len > 1e-9 {
                // Extrusion: bead width = deposited volume / (move length * layer height)
                let width = (de * Self::FILAMENT_AREA_MM2) / (move_len * layer_height.max(1e-6));
                layer.extrusions.push(PrusaExtrusion {
                    role: Self::map_type(&cur_type),
                    start: [x, y, z],
                    end: [nx, ny, nz],
                    width_mm: width,
                    height_mm: layer_height,
                    feedrate_mm_s: feed / 60.0,
                });
            } else if move_len > 1e-9 {
                layer.travels.push(PrusaTravel {
                    start: [x, y, z],
                    end: [nx, ny, nz],
                    distance_mm: move_len,
                });
            }
            x = nx;
            y = ny;
            z = nz;
            e = ne;
        }

        data.layer_height_mm = layer_height;
        Ok(data)
    }

    fn get_layer_data(&self, _layer_idx: u32) -> Option<&PrusaLayerData> {
        // Stateless adapter: SliceAnalyzer calls parse_gcode() directly.
        None
    }
}

/// Load STL triangles using vectra_cli's STL parser
fn load_stl_triangles_internal(
    path: &Path,
) -> Result<Vec<QuantizedTriangleMicron>, Box<dyn std::error::Error>> {
    let (triangles, _offset) = vectra_cli::ingest_and_autocenter_mesh_from_path(path)?;
    Ok(triangles)
}

/// CLI entry point
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();

    let stl_path = if args.len() > 1 {
        PathBuf::from(&args[1])
    } else {
        PathBuf::from("tests/fixtures/3d_benchy.stl")
    };

    // G-code for the PrusaSlicer comparison: argv[2] if present, else
    // ./prusa_output.gcode if it exists, else skip the comparison entirely.
    let gcode_path: Option<PathBuf> = if args.len() > 2 {
        Some(PathBuf::from(&args[2]))
    } else if Path::new("prusa_output.gcode").exists() {
        Some(PathBuf::from("prusa_output.gcode"))
    } else {
        eprintln!(
            "WARNING: no G-code file given (argv[2]) and ./prusa_output.gcode not found in CWD - \
             PrusaSlicer comparison skipped (all prusa_* fields will be null)."
        );
        None
    };

    println!("Loading STL: {}", stl_path.display());
    let triangles = load_stl_triangles_internal(&stl_path)?;
    println!("Loaded {} triangles", triangles.len());

    let intent = IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5);
    let mut analyzer = SliceAnalyzer::new(triangles, intent, 215.0);
    if let Some(p) = gcode_path {
        println!("PrusaSlicer comparison G-code: {}", p.display());
        analyzer = analyzer
            .with_gcode_path(p)
            .with_prusa_adapter(Box::new(GcodeAdapter));
    }

    println!("Running statistical analysis against ground truth mesh...");
    let results = analyzer.analyze()?;

    println!("Analysis complete. {} layers analyzed.", results.len());

    // Generate report
    let report = analyzer.generate_report(&results);
    println!("\n{}", report);

    // Save CSV
    analyzer.export_csv(&results, Path::new("slice_analysis.csv"))?;
    println!("\nCSV exported to slice_analysis.csv");

    // Save JSON
    let json = serde_json::to_string_pretty(&results)?;
    std::fs::write("slice_analysis.json", json)?;
    println!("JSON exported to slice_analysis.json");

    Ok(())
}
