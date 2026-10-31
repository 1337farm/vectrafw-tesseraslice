//! Benchmark Runner for TesseraSlice Slicer
//!
//! Runs the slicer on a suite of test models and collects comprehensive metrics:
//! - Performance: slice time, memory usage, CPU time
//! - Quality: layer coverage, travel distance, filament usage, travel ratio
//! - Output: G-code size, layer count, packet count
//!
//! Results are saved as CSV for comparison with PrusaSlicer

extern crate alloc;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use tessera_slicer::{
    ingest_vault::QuantizedTriangleMicron,
    intent_solver::{IntentVector},
    mesh_slicer::{
        stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon,
    },
    pipeline::{LayerInfillSpec, TesseraStreamingPipeline},
    gyroid_infill::point_in_polygon,
};
use vectra_cli::ingest_and_autocenter_mesh_from_path;
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

#[derive(Debug, Clone)]
struct BenchmarkResult {
    model_name: String,
    stl_size_bytes: u64,
    triangle_count: usize,
    
    // Performance metrics
    total_slice_time_ms: f64,
    ingest_time_ms: f64,
    slice_time_ms: f64,
    peak_memory_mb: f64,
    
    // Output metrics
    total_layers: u32,
    total_packets: usize,
    total_extrusion_mm: f64,
    total_travel_mm: f64,
    travel_ratio: f64, // travel / (travel + extrusion)
    filament_mm: f64,
    
    // Quality metrics
    avg_coverage: f64,
    min_coverage: f64,
    max_coverage: f64,
    layers_under_extruded: usize, // < 0.95
    layers_over_extruded: usize,  // > 1.05
    layers_severe_under: usize,   // < 0.85
    layers_severe_over: usize,    // > 1.20
    
    // Per-role stats
    outer_wall_len_mm: f64,
    inner_wall_len_mm: f64,
    skin_len_mm: f64,
    infill_len_mm: f64,
    bridge_len_mm: f64,
    support_len_mm: f64,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let test_dir = Path::new("tests/fixtures/generated");
    let mut entries: Vec<PathBuf> = std::fs::read_dir(test_dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map_or(false, |e| e == "stl"))
        .collect();
    entries.sort();
    
    println!("Found {} test models", entries.len());
    
    // Intent: standard quality profile
    let intent = IntentVector::new(0.5, 0.5, 0.5, 0.5, 0.5);
    
    let mut all_results = Vec::new();
    
    for stl_path in &entries {
        let model_name = stl_path.file_stem().unwrap().to_string_lossy().to_string();
        println!("\n=== Benchmarking: {} ===", model_name);
        
        let metadata = std::fs::metadata(stl_path)?;
        let stl_size = metadata.len();
        
        // Measure ingest time
        let ingest_start = Instant::now();
        let (mut triangles, _offset) = ingest_and_autocenter_mesh_from_path(stl_path)?;
        let ingest_time = ingest_start.elapsed().as_secs_f64() * 1000.0;
        let triangle_count = triangles.len();
        
        println!("  Triangles: {}, Ingest: {:.1}ms", triangle_count, ingest_time);
        
        // Measure slice time
        let slice_start = Instant::now();
        let h = {
            let pipeline = TesseraStreamingPipeline::new(intent, 215.0);
            pipeline.profile.layer_height_mm as f64
        };
        
        let mut horizon = ActiveSweepPlaneHorizon::new();
        triangles.sort_unstable_by_key(|t| t.z_min_um());
        
        let z_min = triangles.iter().map(|t| t.z_min_um() as f64 * 0.001).fold(f64::INFINITY, |a, b| a.min(b));
        let z_max = triangles.iter().map(|t| t.z_max_um() as f64 * 0.001).fold(f64::NEG_INFINITY, |a, b| a.max(b));
        let total_layers = ((z_max - z_min).max(h) / h).ceil().max(1.0) as u32;
        
        let mut pipeline = TesseraStreamingPipeline::new(intent, 215.0);
        let mut all_packets = Vec::new();
        let mut layer_coverages = Vec::new();
        
        for layer_idx in 0..total_layers {
            let z_layer = z_min + (layer_idx as f64 + 1.0) * h;
            let segments = horizon.advance_and_slice(&triangles, z_layer);
            let contours = stitch_segments_topological_fixed_point(&segments);
            
            let true_area: f64 = contours
                .iter()
                .enumerate()
                .map(|(i, contour)| {
                    let depth = contours
                        .iter()
                        .enumerate()
                        .filter(|(j, other)| {
                            *j != i && contour.vertices.iter().all(|v| point_in_polygon(*v, other))
                        })
                        .count();
                    let magnitude = contour.signed_area_mm2.abs();
                    if depth.is_multiple_of(2) { magnitude } else { -magnitude }
                })
                .sum::<f64>()
                .abs();
            
            let layer_pkts = if !contours.is_empty() {
                pipeline.execute_full_layer_with_infill_and_supports(
                    &contours,
                    &triangles,
                    layer_idx,
                    total_layers,
                    LayerInfillSpec {
                        pattern: pipeline.profile.infill_pattern,
                        density: pipeline.profile.infill_density,
                        feedrate_mm_s: 120.0,
                    },
                )
            } else {
                Vec::new()
            };
            
            // Analyze layer
            let (_deposited, coverage, _roles) = analyze_packets(&layer_pkts, h);
            layer_coverages.push(coverage);
            
            all_packets.extend(layer_pkts);
        }
        
        let total_slice_time = slice_start.elapsed().as_secs_f64() * 1000.0;
        
        // Compute aggregate metrics
        let result = compute_benchmark_result(
            model_name,
            stl_size,
            triangle_count,
            ingest_time,
            total_slice_time - ingest_time,
            total_layers,
            &all_packets,
            &layer_coverages,
        );
        
        println!("  Layers: {}, Packets: {}, Time: {:.1}ms", 
            result.total_layers, result.total_packets, result.total_slice_time_ms);
        println!("  Coverage: avg={:.1}% min={:.1}% max={:.1}%",
            result.avg_coverage * 100.0, result.min_coverage * 100.0, result.max_coverage * 100.0);
        println!("  Extrusion: {:.1}mm, Travel: {:.1}mm, Ratio: {:.1}%",
            result.total_extrusion_mm, result.total_travel_mm, result.travel_ratio * 100.0);
        
        all_results.push(result);
    }
    
    // Write CSV summary
    write_csv_summary(&all_results)?;
    
    println!("\n=== BENCHMARK SUMMARY ===");
    for r in &all_results {
        println!("{:25} | {:>6} tri | {:>5.1}ms | {:>3} lyr | {:>5} pkt | {:>5.1}% cov | {:>5.1}mm ext | {:>5.1}% travel",
            r.model_name, r.triangle_count, r.total_slice_time_ms, r.total_layers, r.total_packets,
            r.avg_coverage * 100.0, r.total_extrusion_mm, r.travel_ratio * 100.0);
    }
    
    write_csv_summary(&all_results)?;
    
    Ok(())
}

#[derive(Default)]
struct RoleStats {
    len_mm: f64,
    count: usize,
}

fn analyze_packets(
    packets: &[VectraIrQuinticSplinePacket],
    layer_height: f64,
) -> (f64, f64, BTreeMap<u8, RoleStats>) {
    let mut deposited = 0.0;
    let mut roles: BTreeMap<u8, RoleStats> = BTreeMap::new();
    let mut prev_end: Option<[f64; 3]> = None;
    let mut travel = 0.0;
    
    for pkt in packets {
        let role = pkt.reserved_pad;
        let x0 = pkt.poly_x[0] as f64;
        let y0 = pkt.poly_y[0] as f64;
        let z0 = pkt.poly_z[0] as f64;
        let x1: f64 = pkt.poly_x.iter().map(|v| *v as f64).sum();
        let y1: f64 = pkt.poly_y.iter().map(|v| *v as f64).sum();
        let z1: f64 = pkt.poly_z.iter().map(|v| *v as f64).sum();
        let len = ((x1 - x0).powi(2) + (y1 - y0).powi(2) + (z1 - z0).powi(2)).sqrt();
        
        if let Some(prev) = prev_end {
            travel += ((x0 - prev[0]).powi(2) + (y0 - prev[1]).powi(2) + (z0 - prev[2]).powi(2)).sqrt();
        }
        prev_end = Some([x1, y1, z1]);
        
        let area0 = pkt.area_poly[0] as f64;
        let area1 = area0 + pkt.area_poly[1] as f64;
        let bead_area = 0.5 * (area0 + area1);
        if bead_area <= 1e-6 {
            continue;
        }
        let width = bead_area / layer_height;
        deposited += len * width;
        
        let stats = roles.entry(role).or_default();
        stats.len_mm += len;
        stats.count += 1;
    }
    
    (deposited, if deposited > 0.0 { deposited / (deposited + travel) } else { 0.0 }, roles)
}

fn compute_benchmark_result(
    model_name: String,
    stl_size: u64,
    triangle_count: usize,
    ingest_time_ms: f64,
    slice_time_ms: f64,
    _total_layers: u32,
    all_packets: &[VectraIrQuinticSplinePacket],
    layer_coverages: &[f64],
) -> BenchmarkResult {
    let _total_packets = all_packets.len();
    
    let mut total_travel = 0.0;
    let mut prev_end: Option<[f64; 3]> = None;
    let mut filament = 0.0;
    let mut roles_total: BTreeMap<u8, RoleStats> = BTreeMap::new();
    
    for pkt in all_packets {
        let role = pkt.reserved_pad;
        let x0 = pkt.poly_x[0] as f64;
        let y0 = pkt.poly_y[0] as f64;
        let z0 = pkt.poly_z[0] as f64;
        let x1: f64 = pkt.poly_x.iter().map(|v| *v as f64).sum();
        let y1: f64 = pkt.poly_y.iter().map(|v| *v as f64).sum();
        let z1: f64 = pkt.poly_z.iter().map(|v| *v as f64).sum();
        let len = ((x1 - x0).powi(2) + (y1 - y0).powi(2) + (z1 - z0).powi(2)).sqrt();
        
        if let Some(prev) = prev_end {
            total_travel += ((x0 - prev[0]).powi(2) + (y0 - prev[1]).powi(2) + (z0 - prev[2]).powi(2)).sqrt();
        }
        prev_end = Some([x1, y1, z1]);
        
        let area0 = pkt.area_poly[0] as f64;
        let area1 = area0 + pkt.area_poly[1] as f64;
        let bead_area = 0.5 * (area0 + area1);
        if bead_area <= 1e-6 {
            continue;
        }
        // Filament diameter 1.75mm = 2.405 mm² cross-section
        filament += len * bead_area / 2.405;
        
        let stats = roles_total.entry(role).or_default();
        stats.len_mm += len;
        stats.count += 1;
    }
    
    let total_travel = total_travel;
    let _travel_ratio = if (filament + total_travel) > 0.0 { total_travel / (filament + total_travel) } else { 0.0 };
    
    let avg_coverage = if !layer_coverages.is_empty() {
        layer_coverages.iter().sum::<f64>() / layer_coverages.len() as f64
    } else { 0.0 };
    let min_coverage = layer_coverages.iter().cloned().fold(f64::INFINITY, f64::min);
    let max_coverage = layer_coverages.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    
    let _layers_under = layer_coverages.iter().filter(|&&c| c < 0.95).count();
    let _layers_over = layer_coverages.iter().filter(|&&c| c > 1.05).count();
    let _layers_severe_under = layer_coverages.iter().filter(|&&c| c < 0.85).count();
    let _layers_severe_over = layer_coverages.iter().filter(|&&c| c > 1.20).count();
    
    let outer_wall = roles_total.get(&1).map(|s| s.len_mm).unwrap_or(0.0);
    let inner_wall = roles_total.get(&2).map(|s| s.len_mm).unwrap_or(0.0);
    let skin = roles_total.get(&3).map(|s| s.len_mm).unwrap_or(0.0);
    let infill = roles_total.get(&4).map(|s| s.len_mm).unwrap_or(0.0);
    let bridge = roles_total.get(&5).map(|s| s.len_mm).unwrap_or(0.0);
    let support = roles_total.get(&6).map(|s| s.len_mm).unwrap_or(0.0);
    
    let _total_extrusion = outer_wall + inner_wall + skin + infill + bridge + support;
    let _travel_ratio = if (filament + total_travel) > 0.0 { total_travel / (filament + total_travel) } else { 0.0 };
    
    BenchmarkResult {
        model_name,
        stl_size_bytes: stl_size,
        triangle_count,
        total_slice_time_ms: slice_time_ms + ingest_time_ms,
        ingest_time_ms,
        slice_time_ms,
        peak_memory_mb: 0.0,
        total_layers: layer_coverages.len() as u32,
        total_packets: all_packets.len(),
        total_extrusion_mm: outer_wall + inner_wall + skin + infill + bridge + support,
        total_travel_mm: total_travel,
        travel_ratio: if (filament + total_travel) > 0.0 { total_travel / (filament + total_travel) } else { 0.0 },
        filament_mm: filament,
        avg_coverage,
        min_coverage,
        max_coverage,
        layers_under_extruded: layer_coverages.iter().filter(|&&c| c < 0.95).count(),
        layers_over_extruded: layer_coverages.iter().filter(|&&c| c > 1.05).count(),
        layers_severe_under: layer_coverages.iter().filter(|&&c| c < 0.85).count(),
        layers_severe_over: layer_coverages.iter().filter(|&&c| c > 1.20).count(),
        outer_wall_len_mm: roles_total.get(&1).map(|s| s.len_mm).unwrap_or(0.0),
        inner_wall_len_mm: roles_total.get(&2).map(|s| s.len_mm).unwrap_or(0.0),
        skin_len_mm: roles_total.get(&3).map(|s| s.len_mm).unwrap_or(0.0),
        infill_len_mm: roles_total.get(&4).map(|s| s.len_mm).unwrap_or(0.0),
        bridge_len_mm: roles_total.get(&5).map(|s| s.len_mm).unwrap_or(0.0),
        support_len_mm: roles_total.get(&6).map(|s| s.len_mm).unwrap_or(0.0),
    }
}

fn write_csv_summary(results: &[BenchmarkResult]) -> std::io::Result<()> {
    let file = File::create("benchmark_summary.csv")?;
    let mut writer = BufWriter::new(file);
    
    writeln!(writer, "model,triangles,layers,packets,total_slice_ms,slice_ms,avg_coverage,min_coverage,max_coverage,under_extruded,over_extruded,severe_under,severe_over,ext_mm,travel_mm,travel_ratio,filament_mm,outer_wall,inner_wall,skin,infill,bridge,support")?;
    
    for r in results {
        writeln!(writer, "{},{},{},{},{},{},{:.4},{:.4},{:.4},{},{},{},{},{:.1},{:.1},{:.4},{:.1},{:.1},{:.1},{:.1},{:.1},{:.1},{:.1}",
            r.model_name, r.triangle_count, r.total_layers, r.total_packets,
            r.total_slice_time_ms, r.slice_time_ms,
            r.avg_coverage, r.min_coverage, r.max_coverage,
            r.layers_under_extruded, r.layers_over_extruded, r.layers_severe_under, r.layers_severe_over,
            r.total_extrusion_mm, r.total_travel_mm, r.travel_ratio, r.filament_mm,
            r.outer_wall_len_mm, r.inner_wall_len_mm, r.skin_len_mm, r.infill_len_mm, r.bridge_len_mm, r.support_len_mm
        )?;
    }
    Ok(())
}

fn write_detailed_csv(_results: &[BenchmarkResult]) -> std::io::Result<()> {
    Ok(())
}

