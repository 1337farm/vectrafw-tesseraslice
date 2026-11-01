//! Benchmark Runner for TesseraSlice Slicer
//!
//! Runs the slicer on a suite of test models and collects comprehensive metrics:
//! - Performance: slice time, memory usage, CPU time
//! - Quality: layer coverage, travel distance, filament usage, travel ratio
//! - Output: G-code size, layer count, packet count
//!
//! Slicing goes through the production entry point
//! (`run_stl_to_vectra_ir_slice_job_from_path` with the default intent), so the
//! benchmarked toolpaths match the shipped `.vir`.
//!
//! Results are saved as CSV for comparison with PrusaSlicer

extern crate alloc;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use tessera_slicer::{
    mesh_slicer::{
        stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon,
    },
    gyroid_infill::point_in_polygon,
};
use vectra_cli::ingest_and_autocenter_mesh_from_path;
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

/// Default intent used by the shipped CLI / audit tools; keeps the benchmark
/// production-equivalent.
const INTENT: &str = "fast prototype, structural";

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
    travel_ratio: f64, // travel / (travel + extrusion path length)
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
    // Resolve fixtures relative to this crate so the benchmark can run from
    // any CWD (the summary CSV is written into the CWD).
    let test_dir = Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/generated"
    ));
    let mut entries: Vec<PathBuf> = std::fs::read_dir(test_dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().map_or(false, |e| e == "stl"))
        .collect();
    entries.sort();

    println!("Found {} test models", entries.len());

    let mut all_results = Vec::new();

    for stl_path in &entries {
        let model_name = stl_path.file_stem().unwrap().to_string_lossy().to_string();
        println!("\n=== Benchmarking: {} ===", model_name);

        let metadata = std::fs::metadata(stl_path)?;
        let stl_size = metadata.len();

        // Measure ingest time (also produces the triangles used for the
        // per-layer true cross-section areas below)
        let ingest_start = Instant::now();
        let (mut triangles, _offset) = ingest_and_autocenter_mesh_from_path(stl_path)?;
        let ingest_time = ingest_start.elapsed().as_secs_f64() * 1000.0;
        let triangle_count = triangles.len();

        println!("  Triangles: {}, Ingest: {:.1}ms", triangle_count, ingest_time);

        // Production-equivalent slicing: same entry point + intent as the
        // shipped `.vir` path (audit_print uses the same call).
        let slice_start = Instant::now();
        let report =
            vectra_cli::run_stl_to_vectra_ir_slice_job_from_path(stl_path, INTENT)?;
        let total_slice_time = slice_start.elapsed().as_secs_f64() * 1000.0;

        // Layer height of the solved profile (bead width = area / layer height)
        let gbnf = vectra_cli::SlmGbnfCompiler::compile_natural_language_to_json(INTENT);
        let (_iv, profile) = vectra_cli::TwoStageIntentSolver::solve(&gbnf)?;
        let h = profile.layer_height_mm as f64;

        let total_layers = report.vir_layers.len() as u32;

        triangles.sort_unstable_by_key(|t| t.z_min_um());
        let mut horizon = ActiveSweepPlaneHorizon::new();

        let mut layer_coverages = Vec::with_capacity(report.vir_layers.len());

        for span in &report.vir_layers {
            let z = span.z_nm as f64 / 1e6;
            let segments = horizon.advance_and_slice(&triangles, z);
            let contours = stitch_segments_topological_fixed_point(&segments);

            // True cross-section area of the mesh at this layer's Z
            // (nested hole loops subtracted).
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

            let end = span.first_packet + span.packet_count;
            let layer_pkts = &report.spline_packets[span.first_packet..end];

            // Analyze layer
            let (_deposited, coverage, _roles) = analyze_packets(layer_pkts, h, true_area);
            layer_coverages.push(coverage);
        }

        // Peak resident memory of this process (VmHWM is the high-water mark,
        // so it must be read only after the model has been fully processed).
        let peak_memory_mb = peak_rss_mb();

        // Compute aggregate metrics
        let result = compute_benchmark_result(
            model_name,
            stl_size,
            triangle_count,
            ingest_time,
            total_slice_time,
            total_layers,
            &report.spline_packets,
            &layer_coverages,
            peak_memory_mb,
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

    Ok(())
}

/// Arc length of one quintic spline packet, approximated by summing the 8
/// chord segments between `eval_position` samples at u = 0, 1/8, ..., 1.
fn packet_arc_length_mm(pkt: &VectraIrQuinticSplinePacket) -> f64 {
    let mut len = 0.0f64;
    let mut prev = pkt.eval_position(0.0);
    for k in 1..=8u32 {
        let p = pkt.eval_position(k as f32 / 8.0);
        let dx = p[0] as f64 - prev[0] as f64;
        let dy = p[1] as f64 - prev[1] as f64;
        let dz = p[2] as f64 - prev[2] as f64;
        len += (dx * dx + dy * dy + dz * dz).sqrt();
        prev = p;
    }
    len
}

/// Peak resident set size (VmHWM from /proc/self/status) in MB.
fn peak_rss_mb() -> f64 {
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmHWM:") {
                if let Some(kb_str) = rest.trim().split_whitespace().next() {
                    if let Ok(kb) = kb_str.parse::<f64>() {
                        return kb / 1024.0; // kB -> MB
                    }
                }
            }
        }
    }
    0.0
}

#[derive(Default)]
struct RoleStats {
    len_mm: f64,
    count: usize,
}

/// Returns (deposited_area_mm2, coverage, per-role stats).
/// Coverage = deposited area / true cross-section area of the layer, so it can
/// exceed 1.0 when beads overlap or spill outside the contour.
fn analyze_packets(
    packets: &[VectraIrQuinticSplinePacket],
    layer_height: f64,
    true_area: f64,
) -> (f64, f64, BTreeMap<u8, RoleStats>) {
    let mut deposited = 0.0;
    let mut roles: BTreeMap<u8, RoleStats> = BTreeMap::new();

    for pkt in packets {
        let role = pkt.reserved_pad;
        let len = packet_arc_length_mm(pkt);

        let area0 = pkt.area_poly[0] as f64;
        let area1 = area0 + pkt.area_poly[1] as f64;
        let bead_area = 0.5 * (area0 + area1);
        if area0 <= 1e-6 {
            continue; // travel-only packet
        }
        let width = bead_area / layer_height;
        deposited += len * width;

        let stats = roles.entry(role).or_default();
        stats.len_mm += len;
        stats.count += 1;
    }

    let coverage = if true_area > 0.0 { deposited / true_area } else { 0.0 };
    (deposited, coverage, roles)
}

fn compute_benchmark_result(
    model_name: String,
    stl_size: u64,
    triangle_count: usize,
    ingest_time_ms: f64,
    slice_time_ms: f64,
    total_layers: u32,
    all_packets: &[VectraIrQuinticSplinePacket],
    layer_coverages: &[f64],
    peak_memory_mb: f64,
) -> BenchmarkResult {
    let mut total_travel = 0.0;
    let mut prev_end: Option<[f64; 3]> = None;
    let mut filament = 0.0;
    let mut total_extrusion_path = 0.0;
    let mut roles_total: BTreeMap<u8, RoleStats> = BTreeMap::new();

    for pkt in all_packets {
        let role = pkt.reserved_pad;
        let p0 = pkt.eval_position(0.0);
        let p1 = pkt.eval_position(1.0);
        let len = packet_arc_length_mm(pkt);

        if let Some(prev) = prev_end {
            let dx = p0[0] as f64 - prev[0];
            let dy = p0[1] as f64 - prev[1];
            let dz = p0[2] as f64 - prev[2];
            total_travel += (dx * dx + dy * dy + dz * dz).sqrt();
        }
        prev_end = Some([p1[0] as f64, p1[1] as f64, p1[2] as f64]);

        let area0 = pkt.area_poly[0] as f64;
        let area1 = area0 + pkt.area_poly[1] as f64;
        let bead_area = 0.5 * (area0 + area1);
        if area0 <= 1e-6 {
            continue; // travel-only packet: no extrusion path, no filament
        }
        total_extrusion_path += len;
        // Filament diameter 1.75mm = 2.405 mm² cross-section
        filament += len * bead_area / 2.405;

        let stats = roles_total.entry(role).or_default();
        stats.len_mm += len;
        stats.count += 1;
    }

    // Travel ratio over path lengths (both in mm), not filament consumption.
    let travel_ratio = if (total_travel + total_extrusion_path) > 0.0 {
        total_travel / (total_travel + total_extrusion_path)
    } else {
        0.0
    };

    let avg_coverage = if !layer_coverages.is_empty() {
        layer_coverages.iter().sum::<f64>() / layer_coverages.len() as f64
    } else { 0.0 };
    let min_coverage = layer_coverages.iter().cloned().fold(f64::INFINITY, f64::min);
    let max_coverage = layer_coverages.iter().cloned().fold(f64::NEG_INFINITY, f64::max);

    let outer_wall = roles_total.get(&1).map(|s| s.len_mm).unwrap_or(0.0);
    let inner_wall = roles_total.get(&2).map(|s| s.len_mm).unwrap_or(0.0);
    let skin = roles_total.get(&3).map(|s| s.len_mm).unwrap_or(0.0);
    let infill = roles_total.get(&4).map(|s| s.len_mm).unwrap_or(0.0);
    let bridge = roles_total.get(&5).map(|s| s.len_mm).unwrap_or(0.0);
    let support = roles_total.get(&6).map(|s| s.len_mm).unwrap_or(0.0);

    BenchmarkResult {
        model_name,
        stl_size_bytes: stl_size,
        triangle_count,
        total_slice_time_ms: slice_time_ms + ingest_time_ms,
        ingest_time_ms,
        slice_time_ms,
        peak_memory_mb,
        total_layers,
        total_packets: all_packets.len(),
        total_extrusion_mm: outer_wall + inner_wall + skin + infill + bridge + support,
        total_travel_mm: total_travel,
        travel_ratio,
        filament_mm: filament,
        avg_coverage,
        min_coverage,
        max_coverage,
        layers_under_extruded: layer_coverages.iter().filter(|&&c| c < 0.95).count(),
        layers_over_extruded: layer_coverages.iter().filter(|&&c| c > 1.05).count(),
        layers_severe_under: layer_coverages.iter().filter(|&&c| c < 0.85).count(),
        layers_severe_over: layer_coverages.iter().filter(|&&c| c > 1.20).count(),
        outer_wall_len_mm: outer_wall,
        inner_wall_len_mm: inner_wall,
        skin_len_mm: skin,
        infill_len_mm: infill,
        bridge_len_mm: bridge,
        support_len_mm: support,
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
