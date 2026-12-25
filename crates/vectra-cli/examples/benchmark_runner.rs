//! Slicing benchmark with a detailed per-stage timeline report.
//!
//! Runs the TesseraSlice slicer over a suite of test models (or a single
//! model) through the production entry point and records, per model, an
//! ordered timeline of discrete pipeline parts: input loading, model repair
//! and validation, slicing into layers, toolpath generation, infill and
//! support generation, container emission (native `.vir`; legacy G-code is
//! retired), and file write. Each timeline row carries wall time, cumulative
//! elapsed time, current and peak RSS snapshots, and allocation notes.
//!
//! Totals per model cover wall time plus unmeasured overhead, peak and final
//! memory, and on-disk sizes of every generated artifact. A system and build
//! context block (timestamp, OS, CPU/RAM, toolchain, profile, input, slicing
//! parameters) is printed and stored with the machine-readable outputs.
//!
//! Instrumentation only wraps existing calls with timers and RSS reads, so
//! sliced output is unchanged; rebuilding *without* `--features lean-profile`
//! removes the in-pipeline stage ledger entirely (zero overhead), and
//! `--no-stages` / `--no-mem` suppress stage rows and RSS reads at runtime.
//!
//! Usage:
//!   cargo run -q -p vectra-cli --example benchmark_runner
//!   cargo run -q -p vectra-cli --example benchmark_runner -- tests/fixtures/calibration_cube.stl
//!   cargo run -q -p vectra-cli --example benchmark_runner --features lean-profile -- <model>
//!   cargo run -q -p vectra-cli --example benchmark_runner -- --vir-dir ./tmp/bench-vir --no-stages
//!
//! Outputs (all paths relative to the invocation CWD unless overridden):
//!   benchmark_summary.csv   per-model aggregates (legacy columns, unchanged)
//!   benchmark_summary.json  context + per-model aggregates, timeline, and totals
//!   benchmark_timeline.csv  one row per model per timeline stage
//!   <vir-dir>/<model>.vir   sliced container per model (default ./tmp/bench-vir)

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use tessera_slicer::{
    gyroid_infill::point_in_polygon,
    lean_profile,
    mesh_slicer::{stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon},
};
use vectra_cli::ingest_and_autocenter_mesh_from_path;
use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

/// Default intent used by the shipped CLI / audit tools; keeps the benchmark
/// production-equivalent.
const INTENT: &str = "fast prototype, structural";

/// One timeline entry: a discrete, named, timed pipeline part.
#[derive(Debug, Clone)]
struct TimelineRow {
    seq: usize,
    stage: String,
    wall_ms: f64,
    cum_ms: f64,
    rss_mb: Option<f64>,
    peak_mb: Option<f64>,
    detail: bool,
    notes: String,
}

/// Portable RSS snapshot. Linux reads VmRSS (current) and VmHWM (peak) from
/// /proc/self/status; anywhere else, or on any read/parse failure, returns
/// `(None, None)` so the report degrades to `n/a` instead of failing.
fn rss_snapshot_mb() -> (Option<f64>, Option<f64>) {
    let text = std::fs::read_to_string("/proc/self/status").ok();
    let mut rss = None;
    let mut peak = None;
    if let Some(text) = text {
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                if let Some(kb) = rest
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<f64>().ok())
                {
                    rss = Some(kb / 1024.0);
                }
            } else if let Some(rest) = line.strip_prefix("VmHWM:") {
                if let Some(kb) = rest
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<f64>().ok())
                {
                    peak = Some(kb / 1024.0);
                }
            }
        }
    }
    (rss, peak)
}

/// Wall-clock helper: the timeline owner records rows; this just times `f`.
fn timed<T, E: std::fmt::Display>(f: impl FnOnce() -> Result<T, E>) -> (Result<T, String>, f64) {
    let t0 = Instant::now();
    let out = f().map_err(|e| e.to_string());
    (out, t0.elapsed().as_secs_f64() * 1000.0)
}

#[derive(Debug, Clone)]
struct BenchmarkResult {
    model_name: String,
    stl_size_bytes: u64,
    triangle_count: usize,

    // Performance metrics
    total_slice_time_ms: f64,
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

/// Per-model report: aggregate metrics plus the ordered stage timeline.
struct ModelReport {
    summary: BenchmarkResult,
    timeline: Vec<TimelineRow>,
    vir_bytes: u64,
    vir_path: String,
    overhead_ms: f64,
    final_rss_mb: Option<f64>,
}

fn fmt_mb(v: Option<f64>) -> String {
    v.map_or("n/a".to_string(), |m| format!("{m:.2}"))
}

fn print_timeline_table(model: &str, timeline: &[TimelineRow]) {
    println!("  -- timeline: {model} --");
    println!(
        "  {:>3}  {:28}  {:>10}  {:>10}  {:>9}  {:>9}  notes",
        "seq", "stage", "wall_ms", "cum_ms", "rss_MB", "peak_MB"
    );
    for r in timeline {
        println!(
            "  {:>3}  {:28}  {:>10.2}  {:>10.2}  {:>9}  {:>9}  {}",
            r.seq,
            r.stage,
            r.wall_ms,
            r.cum_ms,
            fmt_mb(r.rss_mb),
            fmt_mb(r.peak_mb),
            r.notes
        );
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let t_run_start = Instant::now();
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("usage: benchmark_runner [--vir-dir DIR] [--csv PATH] [--json PATH] [--timeline-csv PATH] [--no-stages] [--no-mem] [model.stl]");
        println!("  no args: slice every tests/fixtures/generated/*.stl (sorted); one arg ending in .stl: slice just that model");
        return Ok(());
    }
    let get_flag = |name: &str| -> Option<String> {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1).cloned())
    };
    let vir_dir =
        PathBuf::from(get_flag("--vir-dir").unwrap_or_else(|| "./tmp/bench-vir".to_string()));
    let csv_path = get_flag("--csv").unwrap_or_else(|| "benchmark_summary.csv".to_string());
    let json_path = get_flag("--json").unwrap_or_else(|| "benchmark_summary.json".to_string());
    let timeline_csv_path =
        get_flag("--timeline-csv").unwrap_or_else(|| "benchmark_timeline.csv".to_string());
    let want_stages = !args.iter().any(|a| a == "--no-stages");
    let want_mem = !args.iter().any(|a| a == "--no-mem");
    let single = args.iter().find(|a| a.ends_with(".stl")).cloned();

    // Resolve fixtures relative to this crate so the benchmark can run from
    // any CWD (the summary CSV is written into the CWD).
    let entries: Vec<PathBuf> = if let Some(one) = single {
        let p = PathBuf::from(&one);
        if !p.is_file() {
            eprintln!("error: missing input model: {}", p.display());
            eprintln!("usage: benchmark_runner [--vir-dir DIR] [model.stl]");
            std::process::exit(2);
        }
        vec![p]
    } else {
        let test_dir = Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/generated"
        ));
        if !test_dir.is_dir() {
            eprintln!("error: missing fixtures dir: {}", test_dir.display());
            std::process::exit(2);
        }
        let mut entries: Vec<PathBuf> = std::fs::read_dir(test_dir)?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "stl"))
            .collect();
        entries.sort();
        entries
    };

    std::fs::create_dir_all(&vir_dir)
        .map_err(|e| format!("cannot create vir dir {}: {e}", vir_dir.display()))?;

    println!("Found {} test models", entries.len());
    println!(
        "intent={INTENT:?} stages_detail={} mem_snapshots={} vir_dir={}",
        want_stages && lean_profile::enabled(),
        want_mem,
        vir_dir.display()
    );

    let mut all_results = Vec::new();
    let mut failures = 0usize;

    for stl_path in &entries {
        match bench_one(stl_path, &vir_dir, want_stages, want_mem) {
            Ok(rep) => {
                print_timeline_table(&rep.summary.model_name, &rep.timeline);
                println!(
                    "  Layers: {}, Packets: {}, Time: {:.1}ms (overhead {:.1}ms)",
                    rep.summary.total_layers,
                    rep.summary.total_packets,
                    rep.summary.total_slice_time_ms,
                    rep.overhead_ms
                );
                println!(
                    "  Coverage: avg={:.1}% min={:.1}% max={:.1}%",
                    rep.summary.avg_coverage * 100.0,
                    rep.summary.min_coverage * 100.0,
                    rep.summary.max_coverage * 100.0
                );
                println!(
                    "  Extrusion: {:.1}mm, Travel: {:.1}mm, Ratio: {:.1}%",
                    rep.summary.total_extrusion_mm,
                    rep.summary.total_travel_mm,
                    rep.summary.travel_ratio * 100.0
                );
                println!(
                    "  Peak RSS: {:.2} MB, final RSS: {}, vir: {} bytes ({})",
                    rep.summary.peak_memory_mb,
                    fmt_mb(rep.final_rss_mb),
                    rep.vir_bytes,
                    rep.vir_path
                );
                all_results.push(rep);
            }
            Err((partial_timeline, err)) => {
                failures += 1;
                eprintln!("FAILED {}: {err}", stl_path.display());
                if !partial_timeline.is_empty() {
                    eprintln!("  partial timeline up to failure:");
                    print_timeline_table(&stl_path.to_string_lossy(), &partial_timeline);
                }
            }
        }
    }

    // Write CSV summary (legacy columns, unchanged)
    write_csv_summary(
        &all_results.iter().map(|r| &r.summary).collect::<Vec<_>>(),
        &csv_path,
    )?;
    write_timeline_csv(&all_results, &timeline_csv_path)?;
    let (json_bytes, context) = write_json_summary(
        &all_results,
        &json_path,
        t_run_start.elapsed().as_secs_f64() * 1000.0,
    )?;

    println!("\n=== BENCHMARK SUMMARY ===");
    for r in &all_results {
        let s = &r.summary;
        println!("{:25} | {:>6} tri | {:>5.1}ms | {:>3} lyr | {:>5} pkt | {:>5.1}% cov | {:>5.1}mm ext | {:>5.1}% travel",
            s.model_name, s.triangle_count, s.total_slice_time_ms, s.total_layers, s.total_packets,
            s.avg_coverage * 100.0, s.total_extrusion_mm, s.travel_ratio * 100.0);
    }
    let total_vir: u64 = all_results.iter().map(|r| r.vir_bytes).sum();
    let total_models = all_results.len();
    println!("models={total_models} failures={failures} vir_total={total_vir} bytes csv={csv_path} json={json_path} ({json_bytes} bytes) timeline={timeline_csv_path}");
    println!("{context}");
    if failures > 0 {
        eprintln!("{failures} model(s) failed; see per-model errors above");
        std::process::exit(1);
    }

    Ok(())
}

/// Append one timeline row; cumulative time runs from model start through
/// the end of the stage. Plain function (not a closure) so each borrow of
/// `timeline` ends with the call. Arity is inherent to the row schema.
#[allow(clippy::too_many_arguments)]
fn push_row(
    timeline: &mut Vec<TimelineRow>,
    seq: &mut usize,
    t_start: &Instant,
    stage: &str,
    wall_ms: f64,
    notes: String,
    detail: bool,
    want_mem: bool,
) {
    *seq += 1;
    let cum_ms = t_start.elapsed().as_secs_f64() * 1000.0;
    let (rss_mb, peak_mb) = if want_mem {
        rss_snapshot_mb()
    } else {
        (None, None)
    };
    timeline.push(TimelineRow {
        seq: *seq,
        stage: stage.to_string(),
        wall_ms,
        cum_ms,
        rss_mb,
        peak_mb,
        detail,
        notes,
    });
}

/// Slice one model with a per-stage timeline. On error the completed rows are
/// returned alongside the message so the caller still emits a partial table.
/// Arity is inherent to the benchmark record shape.
#[allow(clippy::too_many_lines)]
#[allow(clippy::too_many_arguments)]
fn bench_one(
    stl_path: &Path,
    vir_dir: &Path,
    want_stages: bool,
    want_mem: bool,
) -> Result<ModelReport, (Vec<TimelineRow>, String)> {
    let model_name = stl_path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string();
    let t_model_start = Instant::now();
    let mut timeline: Vec<TimelineRow> = Vec::new();
    let mut seq = 0usize;
    let fail = |timeline: Vec<TimelineRow>,
                msg: String|
     -> Result<ModelReport, (Vec<TimelineRow>, String)> { Err((timeline, msg)) };

    // 1. Input loading: raw bytes staged for parsing. The buffer is dropped
    //    immediately after sizing so it never overlaps the slicing heaps.
    let (loaded, wall_ms) = timed(|| -> Result<u64, String> {
        let bytes =
            std::fs::read(stl_path).map_err(|e| format!("read {}: {e}", stl_path.display()))?;
        Ok(bytes.len() as u64)
    });
    let stl_size = match loaded {
        Ok(v) => v,
        Err(e) => return fail(timeline, format!("input_loading: {e}")),
    };
    push_row(
        &mut timeline,
        &mut seq,
        &t_model_start,
        "input_loading",
        wall_ms,
        format!("{stl_size} bytes staged"),
        false,
        want_mem,
    );

    // 2. Repair / validation: format detect, finite checks, auto-centering.
    //    Triangles are packed quantized records (20 B each).
    //    (Bare name: imported at the top of this file.)
    let (ingested, wall_ms) = timed(|| -> Result<_, String> {
        ingest_and_autocenter_mesh_from_path(stl_path).map_err(|e| e.to_string())
    });
    let (triangles, _offset) = match ingested {
        Ok(v) => v,
        Err(e) => return fail(timeline, format!("repair_validation: {e}")),
    };
    push_row(
        &mut timeline,
        &mut seq,
        &t_model_start,
        "repair_validation",
        wall_ms,
        format!(
            "{} tris validated+centered ({} bytes resident)",
            triangles.len(),
            triangles.len() * 20
        ),
        false,
        want_mem,
    );
    let triangle_count = triangles.len();
    let ingest_time_ms = timeline.last().map(|r| r.wall_ms).unwrap_or(0.0);

    // 3-5. Slicing + toolpath + infill/support + encoding: the production
    //    entry point (packets retained in memory for the quality analysis
    //    below; the shipped `.vir` path streams them to disk instead).
    lean_profile::reset();
    let (sliced, wall_ms) = timed(|| -> Result<_, String> {
        vectra_cli::run_stl_to_vectra_ir_slice_job_from_path(stl_path, INTENT)
            .map_err(|e| e.to_string())
    });
    let report = match sliced {
        Ok(v) => v,
        Err(e) => return fail(timeline, format!("slicing_toolpath: {e}")),
    };
    let slice_time_ms = wall_ms;
    push_row(
        &mut timeline,
        &mut seq,
        &t_model_start,
        "slicing_toolpath",
        wall_ms,
        format!(
            "{} layers, {} packets in memory",
            report.vir_layers.len(),
            report.spline_packets.len()
        ),
        false,
        want_mem,
    );

    // 3b. Fine-grained in-pipeline stages (only when built with the
    //     `lean-profile` feature; otherwise this block records zero rows and
    //     the outer slicing row above remains the authoritative timing).
    if want_stages && lean_profile::enabled() {
        let cum = t_model_start.elapsed().as_secs_f64() * 1000.0;
        for (stage, ns, calls) in lean_profile::snapshot() {
            if stage.is_parent() || calls == 0 {
                continue;
            }
            seq += 1;
            let (rss_mb, peak_mb) = if want_mem {
                rss_snapshot_mb()
            } else {
                (None, None)
            };
            timeline.push(TimelineRow {
                seq,
                stage: fmt_stage_label(stage.name()),
                wall_ms: ns as f64 / 1e6,
                cum_ms: cum,
                rss_mb,
                peak_mb,
                detail: true,
                notes: fmt_stage_notes(calls),
            });
        }
    }

    // Layer height of the solved profile (bead width = area / layer height)
    let gbnf = vectra_cli::SlmGbnfCompiler::compile_natural_language_to_json(INTENT);
    let (_iv, profile) = vectra_cli::TwoStageIntentSolver::solve(&gbnf)
        .map_err(|e| (timeline.clone(), e.to_string()))?;
    let h = profile.layer_height_mm as f64;

    let total_layers = report.vir_layers.len() as u32;

    let mut sorted_tris = triangles;
    sorted_tris.sort_unstable_by_key(|t| t.z_min_um());
    let mut horizon = ActiveSweepPlaneHorizon::new();

    let mut layer_coverages = Vec::with_capacity(report.vir_layers.len());

    // 6. Quality analysis pass (second sweep over the same layers; kept out
    //    of the production total, reported as its own row).
    let t_analysis = Instant::now();
    for span in &report.vir_layers {
        let z = span.z_nm as f64 / 1e6;
        let segments = horizon.advance_and_slice(&sorted_tris, z);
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
                if depth.is_multiple_of(2) {
                    magnitude
                } else {
                    -magnitude
                }
            })
            .sum::<f64>()
            .abs();

        let end = span.first_packet + span.packet_count;
        let layer_pkts = &report.spline_packets[span.first_packet..end];

        // Analyze layer
        let (_deposited, coverage, _roles) = analyze_packets(layer_pkts, h, true_area);
        layer_coverages.push(coverage);
    }
    push_row(
        &mut timeline,
        &mut seq,
        &t_model_start,
        "quality_analysis",
        t_analysis.elapsed().as_secs_f64() * 1000.0,
        format!(
            "coverage recomputed over {} layers (analysis-only second pass)",
            layer_coverages.len()
        ),
        false,
        want_mem,
    );

    // 4. Container emission: serialize the indexed `.vir` container
    //    (native output format; legacy G-code emission is retired).
    let (emission, wall_ms) = timed(|| -> Result<Vec<u8>, String> {
        let bytes = report.indexed_vir_container();
        if bytes.is_empty() {
            return Err("emission produced zero bytes".to_string());
        }
        Ok(bytes)
    });
    let vir_bytes_vec = match emission {
        Ok(v) => v,
        Err(e) => return fail(timeline, format!("container_emission: {e}")),
    };
    push_row(
        &mut timeline,
        &mut seq,
        &t_model_start,
        "container_emission",
        wall_ms,
        format!("{} container bytes serialized", vir_bytes_vec.len()),
        false,
        want_mem,
    );

    // 5. File write: flush to disk and sync so the on-disk size is final.
    let vir_path = vir_dir.join(format!("{model_name}.vir"));
    let (written, wall_ms) = timed(|| -> Result<u64, String> {
        std::fs::write(&vir_path, &vir_bytes_vec)
            .map_err(|e| format!("write {}: {e}", vir_path.display()))?;
        let f = File::open(&vir_path).map_err(|e| format!("reopen {}: {e}", vir_path.display()))?;
        f.sync_all()
            .map_err(|e| format!("sync {}: {e}", vir_path.display()))?;
        drop(f);
        let size = std::fs::metadata(&vir_path)
            .map_err(|e| format!("stat {}: {e}", vir_path.display()))?
            .len();
        Ok(size)
    });
    let vir_bytes = match written {
        Ok(v) => v,
        Err(e) => return fail(timeline, format!("file_write: {e}")),
    };
    push_row(
        &mut timeline,
        &mut seq,
        &t_model_start,
        "file_write",
        wall_ms,
        format!("{} bytes on disk at {}", vir_bytes, vir_path.display()),
        false,
        want_mem,
    );

    // Peak resident memory of this process (VmHWM is the high-water mark,
    // so it must be read only after the model has been fully processed).
    let (final_rss_mb, peak_memory_mb) = if want_mem {
        let (rss, peak) = rss_snapshot_mb();
        (rss, peak.unwrap_or(0.0))
    } else {
        (None, 0.0)
    };

    // Compute aggregate metrics
    let result = compute_benchmark_result(
        model_name,
        stl_size,
        triangle_count,
        ingest_time_ms,
        slice_time_ms,
        total_layers,
        &report.spline_packets,
        &layer_coverages,
        peak_memory_mb,
    );

    let total_wall_ms = t_model_start.elapsed().as_secs_f64() * 1000.0;
    let measured_ms: f64 = timeline
        .iter()
        .filter(|r| !r.detail)
        .map(|r| r.wall_ms)
        .sum();
    let overhead_ms = (total_wall_ms - measured_ms).max(0.0);

    Ok(ModelReport {
        summary: result,
        timeline,
        vir_bytes,
        vir_path: vir_path.display().to_string(),
        overhead_ms,
        final_rss_mb,
    })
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

    let coverage = if true_area > 0.0 {
        deposited / true_area
    } else {
        0.0
    };
    (deposited, coverage, roles)
}

#[derive(Default)]
struct RoleStats {
    len_mm: f64,
    count: usize,
}

/// Aggregate per-role path lengths, travel ratio, filament use, and coverage
/// bands from the retained packets. Arity is inherent to the record shape.
#[allow(clippy::too_many_arguments)]
fn compute_benchmark_result(
    model_name: String,
    stl_size_bytes: u64,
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
    } else {
        0.0
    };
    let min_coverage = layer_coverages
        .iter()
        .cloned()
        .fold(f64::INFINITY, f64::min);
    let max_coverage = layer_coverages
        .iter()
        .cloned()
        .fold(f64::NEG_INFINITY, f64::max);

    let outer_wall = roles_total.get(&1).map(|s| s.len_mm).unwrap_or(0.0);
    let inner_wall = roles_total.get(&2).map(|s| s.len_mm).unwrap_or(0.0);
    let skin = roles_total.get(&3).map(|s| s.len_mm).unwrap_or(0.0);
    let infill = roles_total.get(&4).map(|s| s.len_mm).unwrap_or(0.0);
    let bridge = roles_total.get(&5).map(|s| s.len_mm).unwrap_or(0.0);
    let support = roles_total.get(&6).map(|s| s.len_mm).unwrap_or(0.0);

    BenchmarkResult {
        model_name,
        stl_size_bytes,
        triangle_count,
        total_slice_time_ms: slice_time_ms + ingest_time_ms,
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

fn write_csv_summary(results: &[&BenchmarkResult], path: &str) -> std::io::Result<()> {
    let file = File::create(path)?;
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

fn write_timeline_csv(reports: &[ModelReport], path: &str) -> std::io::Result<()> {
    let file = File::create(path)?;
    let mut writer = BufWriter::new(file);
    writeln!(
        writer,
        "model,seq,stage,detail,wall_ms,cum_ms,rss_mb,peak_mb,notes"
    )?;
    for r in reports {
        for row in &r.timeline {
            writeln!(
                writer,
                "{},{},{},{},{:.3},{:.3},{},{},\"{}\"",
                r.summary.model_name,
                row.seq,
                row.stage,
                row.detail,
                row.wall_ms,
                row.cum_ms,
                fmt_mb(row.rss_mb),
                fmt_mb(row.peak_mb),
                row.notes.replace('"', "'")
            )?;
        }
    }
    Ok(())
}

fn json_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// System and build context for the run. Every field degrades to
/// `"unknown"`/`null` instead of failing when the platform cannot provide it.
fn run_context(total_wall_ms: f64) -> String {
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| format!("{}s", d.as_secs()))
        .unwrap_or_else(|_| "unknown".to_string());
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get().to_string())
        .unwrap_or_else(|_| "unknown".to_string());
    let mem_kb: Option<u64> = std::fs::read_to_string("/proc/meminfo").ok().and_then(|t| {
        t.lines().find_map(|l| {
            l.strip_prefix("MemTotal:")
                .and_then(|r| r.split_whitespace().next()?.parse().ok())
        })
    });
    let toolchain = std::process::Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let profile = if cfg!(debug_assertions) {
        "dev"
    } else {
        "release"
    };
    format!("timestamp={timestamp} os={} arch={} family={} cpus={} mem_kb={} toolchain=\"{}\" profile={} intent={INTENT:?} total_wall_ms={total_wall_ms:.1}",
        std::env::consts::OS, std::env::consts::ARCH, std::env::consts::FAMILY, cpus,
        mem_kb.map_or("null".to_string(), |m| m.to_string()),
        json_escape(&toolchain), profile)
}

fn write_json_summary(
    reports: &[ModelReport],
    path: &str,
    total_wall_ms: f64,
) -> std::io::Result<(u64, String)> {
    let mut out = String::from("{\"models\":[");
    for (i, r) in reports.iter().enumerate() {
        let s = &r.summary;
        if i > 0 {
            out.push(',');
        }
        let _ = std::fmt::Write::write_fmt(&mut out, format_args!(
            "{{\"model\":\"{}\",\"stl_bytes\":{},\"triangles\":{},\"layers\":{},\"packets\":{},\"slice_ms\":{:.3},\"vir_bytes\":{},\"vir_path\":\"{}\",\"overhead_ms\":{:.3},\"peak_mb\":{:.2},\"final_mb\":\"{}\",\"timeline\":[",
            json_escape(&s.model_name), s.stl_size_bytes, s.triangle_count, s.total_layers,
            s.total_packets, s.total_slice_time_ms, r.vir_bytes, json_escape(&r.vir_path),
            r.overhead_ms, s.peak_memory_mb, fmt_mb(r.final_rss_mb)));
        for (j, row) in r.timeline.iter().enumerate() {
            if j > 0 {
                out.push(',');
            }
            let _ = std::fmt::Write::write_fmt(&mut out, format_args!(
                "{{\"seq\":{},\"stage\":\"{}\",\"detail\":{},\"wall_ms\":{:.3},\"cum_ms\":{:.3},\"rss_mb\":\"{}\",\"peak_mb\":\"{}\",\"notes\":\"{}\"}}",
                row.seq, json_escape(&row.stage), row.detail, row.wall_ms, row.cum_ms,
                fmt_mb(row.rss_mb), fmt_mb(row.peak_mb), json_escape(&row.notes)));
        }
        out.push_str("]}");
    }
    let context = run_context(total_wall_ms);
    let _ = std::fmt::Write::write_fmt(&mut out, format_args!("],\"context\":\"{}\"}}", json_escape(&context)));
    std::fs::write(path, &out)?;
    let bytes = std::fs::metadata(path)?.len();
    Ok((bytes, context))
}

#[cfg(test)]
mod tests {
    // CLAIM-346 derisking coverage for this tool: arc-length/role parity,
    // the parent-stage timeline rule, serializer edge cases, and the
    // end-to-end timeline shape on the calibration cube fixture.
    use super::*;
    use vectra_core::vectra_ir::FeedforwardEventFlags;

    /// Straight extrusion run from x0 to x1 (mm) with constant bead area.
    fn straight_pkt(x0: f32, x1: f32, role: u8, area: f32) -> VectraIrQuinticSplinePacket {
        VectraIrQuinticSplinePacket {
            poly_x: [x0, x1 - x0, 0.0, 0.0, 0.0, 0.0],
            poly_y: [0.0; 6],
            poly_z: [0.0; 6],
            area_poly: [area, 0.0, 0.0, 0.0],
            duration_ticks: 4,
            target_extruder_mm: 0.0,
            target_hotend_temp_c: 210.0,
            part_fan_pwm: 0,
            reserved_pad: role,
            feedforward_flags: FeedforwardEventFlags::NONE,
            crc32c: 0,
        }
    }

    #[test]
    fn arc_length_of_straight_run_is_its_chord() {
        let len = packet_arc_length_mm(&straight_pkt(0.0, 10.0, 1, 0.5));
        assert!((len - 10.0).abs() < 1e-4, "straight 10mm run: {len}");
    }

    #[test]
    fn arc_length_of_degenerate_packet_is_zero() {
        let idle = VectraIrQuinticSplinePacket {
            poly_x: [0.0; 6],
            poly_y: [0.0; 6],
            poly_z: [0.0; 6],
            area_poly: [0.0; 4],
            duration_ticks: 1,
            target_extruder_mm: 0.0,
            target_hotend_temp_c: 0.0,
            part_fan_pwm: 0,
            reserved_pad: 0,
            feedforward_flags: FeedforwardEventFlags::NONE,
            crc32c: 0,
        };
        assert_eq!(packet_arc_length_mm(&idle), 0.0);
    }

    #[test]
    fn arc_length_of_curve_matches_f64_closed_form() {
        // x = 10u, y = 20u^2 - 20u^3: a bulge peaking at y ~= 2.96.
        let pkt = VectraIrQuinticSplinePacket {
            poly_x: [0.0, 10.0, 0.0, 0.0, 0.0, 0.0],
            poly_y: [0.0, 0.0, 20.0, -20.0, 0.0, 0.0],
            poly_z: [0.0; 6],
            area_poly: [0.5, 0.0, 0.0, 0.0],
            duration_ticks: 4,
            target_extruder_mm: 0.0,
            target_hotend_temp_c: 210.0,
            part_fan_pwm: 0,
            reserved_pad: 3,
            feedforward_flags: FeedforwardEventFlags::NONE,
            crc32c: 0,
        };
        let len = packet_arc_length_mm(&pkt);
        let mut expect = 0.0f64;
        let mut prev = (0.0f64, 0.0f64);
        for k in 1..=8u32 {
            let u = k as f64 / 8.0;
            let p = (10.0 * u, 20.0 * u * u - 20.0 * u * u * u);
            expect += ((p.0 - prev.0).powi(2) + (p.1 - prev.1).powi(2)).sqrt();
            prev = p;
        }
        assert!(len > 10.0 && len < 13.0, "curve longer than chord: {len}");
        assert!((len - expect).abs() < 1e-4, "f32 horner vs f64 form: {len} vs {expect}");
    }

    #[test]
    fn travel_only_packets_are_excluded_from_roles() {
        let pkts = [straight_pkt(0.0, 10.0, 0, 0.0)];
        let (deposited, coverage, roles) = analyze_packets(&pkts, 0.2, 100.0);
        assert_eq!(deposited, 0.0);
        assert_eq!(coverage, 0.0);
        assert!(roles.is_empty());
    }

    #[test]
    fn analyze_roles_sum_to_deposited_and_coverage() {
        // Six extrusion roles, 10..60 mm, bead area 0.5 mm^2 at h = 0.2 mm
        // (width 2.5 mm): deposited = 2.5 * 210 = 525, coverage = 5.25.
        let pkts: Vec<_> = [1u8, 2, 3, 4, 5, 6]
            .iter()
            .enumerate()
            .map(|(i, r)| straight_pkt(0.0, 10.0 * (i as f32 + 1.0), *r, 0.5))
            .collect();
        let (deposited, coverage, roles) = analyze_packets(&pkts, 0.2, 100.0);
        assert!((deposited - 525.0).abs() < 1e-3, "deposited: {deposited}");
        assert!((coverage - 5.25).abs() < 1e-6, "coverage: {coverage}");
        for (i, r) in [1u8, 2, 3, 4, 5, 6].iter().enumerate() {
            let want = 10.0 * (i as f64 + 1.0);
            assert!((roles[r].len_mm - want).abs() < 1e-4, "role {r}: {}", roles[r].len_mm);
        }
    }

    #[test]
    fn compute_result_matches_analyze_per_role() {
        // A (role 1, 0->10) then travel-only T (10->15) then B (role 2, 25->45):
        // jumps 10->10 (0 mm) and 15->25 (10 mm) => travel 10 mm.
        let pkts = vec![
            straight_pkt(0.0, 10.0, 1, 0.5),
            straight_pkt(10.0, 15.0, 0, 0.0),
            straight_pkt(25.0, 45.0, 2, 0.5),
        ];
        let (_, _, roles) = analyze_packets(&pkts, 0.2, 100.0);
        let r = compute_benchmark_result(
            "m".to_string(), 100, 10, 1.0, 2.0, 1, &pkts, &[0.5], 64.0,
        );
        // Per-role parity between the two aggregation sites.
        assert!((r.outer_wall_len_mm - roles[&1].len_mm).abs() < 1e-9);
        assert!((r.inner_wall_len_mm - roles[&2].len_mm).abs() < 1e-9);
        assert!((r.outer_wall_len_mm - 10.0).abs() < 1e-4);
        assert!((r.inner_wall_len_mm - 20.0).abs() < 1e-4);
        // Totals: extrusion is the role sum; travel includes the jumps into
        // and out of the travel-only packet (physical moves, not extrusion).
        assert!((r.total_extrusion_mm - 30.0).abs() < 1e-4);
        assert!((r.total_travel_mm - 10.0).abs() < 1e-4);
        assert!((r.travel_ratio - 0.25).abs() < 1e-9, "ratio: {}", r.travel_ratio);
        // Filament 1.75 mm dia = 2.405 mm^2: 30 mm * 0.5 mm^2 / 2.405.
        assert!((r.filament_mm - 6.237006237006238).abs() < 1e-9, "fil: {}", r.filament_mm);
        assert_eq!(r.total_packets, 3);
        assert_eq!(r.peak_memory_mb, 64.0);
    }

    #[test]
    fn parent_stage_rule_covers_every_bucket() {
        use tessera_slicer::lean_profile::Stage;
        let parents = [
            Stage::LayerPass,
            Stage::Spawn,
            Stage::BeadClip,
            Stage::WallRings,
            Stage::SkinWalls,
            Stage::InfillAnchor,
            Stage::SkinGen,
            Stage::SkinClassify,
            Stage::SolidClassifierBuild,
            Stage::SolidClassifiedGen,
            Stage::PerfProbe,
        ];
        for s in parents {
            assert!(s.is_parent(), "{s:?} must be a parent (excluded from stage rows)");
        }
        for s in Stage::ALL {
            let want_parent = parents.contains(&s);
            assert_eq!(s.is_parent(), want_parent, "{s:?} parent flag");
        }
        // The bench_one filter mirrors this rule: retained rows are exactly
        // the non-parent buckets, so detail rows never double-count.
        let retained: Vec<Stage> =
            Stage::ALL.iter().copied().filter(|s| !s.is_parent()).collect();
        assert!(retained.contains(&Stage::Walls));
        assert!(retained.contains(&Stage::Encode));
        assert!(!retained.contains(&Stage::LayerPass));
        assert!(!retained.contains(&Stage::Spawn));
        assert_eq!(retained.len(), Stage::ALL.len() - parents.len());
    }

    #[test]
    fn json_escape_torture() {
        assert_eq!(json_escape("plain"), "plain");
        assert_eq!(json_escape(""), "");
        assert_eq!(json_escape("a\"b\\c"), "a\\\"b\\\\c");
        assert_eq!(json_escape("ünïcodé ✓"), "ünïcodé ✓");
    }

    #[test]
    fn csv_summary_golden() {
        let r = BenchmarkResult {
            model_name: "cube".to_string(),
            stl_size_bytes: 684,
            triangle_count: 800,
            total_slice_time_ms: 12.5,
            slice_time_ms: 10.0,
            peak_memory_mb: 64.0,
            total_layers: 10,
            total_packets: 100,
            total_extrusion_mm: 123.456,
            total_travel_mm: 45.0,
            travel_ratio: 0.25,
            filament_mm: 6.237006237006238,
            avg_coverage: 0.98764,
            min_coverage: 0.9,
            max_coverage: 1.1,
            layers_under_extruded: 1,
            layers_over_extruded: 2,
            layers_severe_under: 0,
            layers_severe_over: 3,
            outer_wall_len_mm: 10.0,
            inner_wall_len_mm: 20.0,
            skin_len_mm: 30.0,
            infill_len_mm: 40.0,
            bridge_len_mm: 50.0,
            support_len_mm: 60.0,
        };
        let dir = std::env::temp_dir().join(format!(
            "bench_runner_346_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("tmpdir");
        let csv = dir.join("summary.csv");
        write_csv_summary(&[&r], csv.to_str().expect("utf8")).expect("csv");
        let got = std::fs::read_to_string(&csv).expect("read");
        let want = "model,triangles,layers,packets,total_slice_ms,slice_ms,avg_coverage,min_coverage,max_coverage,under_extruded,over_extruded,severe_under,severe_over,ext_mm,travel_mm,travel_ratio,filament_mm,outer_wall,inner_wall,skin,infill,bridge,support\n\
             cube,800,10,100,12.5,10,0.9876,0.9000,1.1000,1,2,0,3,123.5,45.0,0.2500,6.2,10.0,20.0,30.0,40.0,50.0,60.0\n";
        assert_eq!(got, want);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn json_summary_is_valid_json_with_timeline() {
        let r = BenchmarkResult {
            model_name: "cube \"x\"".to_string(),
            stl_size_bytes: 684,
            triangle_count: 800,
            total_slice_time_ms: 12.5,
            slice_time_ms: 10.0,
            peak_memory_mb: 64.0,
            total_layers: 10,
            total_packets: 100,
            total_extrusion_mm: 1.0,
            total_travel_mm: 0.0,
            travel_ratio: 0.0,
            filament_mm: 0.4,
            avg_coverage: 1.0,
            min_coverage: 1.0,
            max_coverage: 1.0,
            layers_under_extruded: 0,
            layers_over_extruded: 0,
            layers_severe_under: 0,
            layers_severe_over: 0,
            outer_wall_len_mm: 1.0,
            inner_wall_len_mm: 0.0,
            skin_len_mm: 0.0,
            infill_len_mm: 0.0,
            bridge_len_mm: 0.0,
            support_len_mm: 0.0,
        };
        let rep = ModelReport {
            summary: r,
            timeline: vec![TimelineRow {
                seq: 1,
                stage: "input_loading".to_string(),
                wall_ms: 0.5,
                cum_ms: 0.5,
                rss_mb: Some(10.0),
                peak_mb: Some(11.0),
                detail: false,
                notes: "7 \"bytes\" staged \\ done".to_string(),
            }],
            vir_bytes: 42,
            vir_path: "cube.vir".to_string(),
            overhead_ms: 0.1,
            final_rss_mb: Some(12.0),
        };
        let dir = std::env::temp_dir().join(format!(
            "bench_runner_346j_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("tmpdir");
        let path = dir.join("summary.json");
        let (bytes, _) =
            write_json_summary(&[rep], path.to_str().expect("utf8"), 99.0).expect("json");
        assert!(bytes > 0);
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("valid json");
        assert_eq!(v["models"][0]["model"], serde_json::Value::String("cube \"x\"".to_string()));
        assert_eq!(v["models"][0]["vir_bytes"], serde_json::json!(42));
        assert_eq!(v["models"][0]["timeline"][0]["stage"], serde_json::Value::String("input_loading".to_string()));
        // The hostile notes string survives the hand-rolled serializer.
        assert!(v["models"][0]["timeline"][0]["notes"]
            .as_str()
            .expect("str")
            .contains("bytes"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bench_one_cube_timeline_shape() {
        let stl = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/calibration_cube.stl");
        let dir = std::env::temp_dir().join(format!(
            "bench_runner_346e_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        let rep = {
            std::fs::create_dir_all(&dir).expect("tmp vir dir");
            bench_one(&stl, &dir, true, true).expect("cube must slice")
        };
        assert!(rep.summary.total_layers > 0, "layers");
        assert!(rep.summary.total_packets > 0, "packets");
        assert!(rep.vir_bytes > 0, "vir bytes");
        assert_eq!(
            std::fs::metadata(&rep.vir_path).expect("vir written").len(),
            rep.vir_bytes
        );
        // Sequence numbers run 1..=n with non-decreasing cumulative times.
        for (i, row) in rep.timeline.iter().enumerate() {
            assert_eq!(row.seq, i + 1, "seq");
            if i > 0 {
                assert!(row.cum_ms >= rep.timeline[i - 1].cum_ms, "cum monotonic");
            }
        }
        // Authoritative non-detail stage order; detail rows (lean-profile
        // builds only) are marked non-additive and never enter the overhead
        // sum, by the same filter the parent-stage rule pins above.
        let stages: Vec<&str> =
            rep.timeline.iter().filter(|r| !r.detail).map(|r| r.stage.as_str()).collect();
        assert_eq!(
            stages,
            [
                "input_loading",
                "repair_validation",
                "slicing_toolpath",
                "quality_analysis",
                "container_emission",
                "file_write"
            ]
        );
        for row in rep.timeline.iter().filter(|r| r.detail) {
            assert!(row.stage.starts_with("  stage: "), "detail prefix: {}", row.stage);
            assert!(row.notes.contains("not additive"), "detail note: {}", row.notes);
        }
        if !lean_profile::enabled() {
            assert!(rep.timeline.iter().all(|r| !r.detail), "no stage rows without the feature");
        }
        let measured: f64 =
            rep.timeline.iter().filter(|r| !r.detail).map(|r| r.wall_ms).sum();
        assert!((measured + rep.overhead_ms) > 0.0);
        assert!(rep.overhead_ms >= 0.0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

fn fmt_stage_label(name: &str) -> String {
    format!("  stage: {}", name)
}

fn fmt_stage_notes(calls: u64) -> String {
    format!("{calls} calls (breakdown of slicing_toolpath, not additive)")
}
