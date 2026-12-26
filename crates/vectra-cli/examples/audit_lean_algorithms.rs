//! LEAN algorithm audit for the slicing pipeline.
//!
//! Three gates, all measured (no constants guessed, no prose claims):
//!
//! 1. **Stage ledger** — which pass of `execute_full_layer_with_infill_supports_and_lookahead`
//!    spends the slice's wall clock. Requires the `lean-profile` feature; without it the
//!    section reports how to enable it and the gate is skipped.
//! 2. **Empirical complexity** — doubling experiments on the real primitives (nesting
//!    classification, multi-wall offsetting, contour offsetting, scanline infill, travel
//!    NN + 2-opt). The measured exponent `p = log(t(4n)/t(n)) / log(4)` must stay inside the
//!    algorithm's documented budget; a superlinear regression fails the audit.
//! 3. **Output waste** — degenerate geometry that costs time and prints nothing: duplicate
//!    consecutive vertices (zero-length extrusion segments) and beads too short to be a
//!    bead.
//!
//! 4. **Perf regression** (needs `lean-profile`) — the run's perf artifact is
//!    compared against a committed baseline (`tests/perf_baselines/<fixture>.
//!    perf_baseline.json`): the whole-slice wall time and every pinned stage must
//!    stay inside `baseline + max(absolute_ms, baseline * pct)`. A stage or the
//!    slice that exceeds its budget fails the audit. `--write-baseline <path>`
//!    records a fresh baseline from the current run.
//!
//! Usage:
//! ```text
//! cargo run -p vectra-cli --example audit_lean_algorithms --features lean-profile -- \
//!     [fixture.stl] [intent] [--baseline <path>] [--write-baseline <path>] [--no-baseline]
//! ```
//! Exit code 1 when any gate fails.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use tessera_slicer::ecs_world::{BeadVertex, BeadVertices, ExtrusionBeadComponent};
use tessera_slicer::infill_patterns::{MultiPatternInfillGenerator, ScanlineSpec};
use tessera_slicer::lean_profile;
use tessera_slicer::mesh_slicer::PolygonContour2D;
use tessera_slicer::pipeline::classify_contour_nesting;
use tessera_slicer::polygon_clipper::{generate_multiwall_perimeters, offset_polygon_contour};
use tessera_slicer::travel_planner::{TravelPlanner, TravelPlannerConfig};
use vectra_cli::perf_baseline;

const DEFAULT_INTENT: &str = "supportless, fast prototype, structural";
const RUNS: usize = 3;
/// Below this the timer resolution/startup noise dominates a doubling ratio.
const NOISE_FLOOR_S: f64 = 2.0e-6;

/// Parsed command line. Positional order is preserved (`fixture`, `intent`) so
/// existing invocations keep working; perf-gate paths are explicit flags.
struct Args {
    fixture: PathBuf,
    intent: String,
    baseline: Option<PathBuf>,
    write_baseline: Option<PathBuf>,
    no_baseline: bool,
}

fn parse_args() -> Args {
    let mut positionals: Vec<String> = Vec::new();
    let mut baseline = None;
    let mut write_baseline = None;
    let mut no_baseline = false;
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--baseline" => baseline = it.next().map(PathBuf::from),
            "--write-baseline" => write_baseline = it.next().map(PathBuf::from),
            "--no-baseline" => no_baseline = true,
            _ if arg.starts_with("--") => {
                eprintln!("unknown flag: {arg}");
                std::process::exit(2);
            }
            _ => positionals.push(arg),
        }
    }
    Args {
        fixture: PathBuf::from(
            positionals
                .first()
                .cloned()
                .unwrap_or_else(|| "tests/fixtures/calibration_cube.stl".to_string()),
        ),
        intent: positionals
            .get(1)
            .cloned()
            .unwrap_or_else(|| DEFAULT_INTENT.to_string()),
        baseline,
        write_baseline,
        no_baseline,
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = parse_args();

    println!(
        "LEAN-ALGO-AUDIT fixture={} intent={:?} features::lean_profile={}",
        args.fixture.display(),
        args.intent,
        lean_profile::enabled()
    );

    let mut failures = 0usize;
    let wall_s = audit_stage_ledger(&args, &mut failures);
    audit_complexity(&mut failures);
    audit_output_waste(&args.fixture, &args.intent, wall_s, &mut failures);

    if failures == 0 {
        println!("LEAN-ALGO-AUDIT PASS (0 violations)");
    } else {
        println!("LEAN-ALGO-AUDIT FAIL ({failures} violations)");
        std::process::exit(1);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 1. Stage ledger
// ---------------------------------------------------------------------------

/// Slices the fixture once with the ledger enabled and prints the per-stage share.
/// Returns the measured end-to-end slice wall time in seconds.
fn audit_stage_ledger(args: &Args, failures: &mut usize) -> f64 {
    let Ok(bytes) = fs::read(&args.fixture) else { eprintln!("read STL: {}", args.fixture.display()); *failures += 1; return 0.0; };
    lean_profile::reset();

    let started = Instant::now();
    let Ok(report) = vectra_cli::run_stl_to_vectra_ir_slice_job(&bytes, &args.intent) else { eprintln!("slice failed"); *failures += 1; return 0.0; };
    let wall_s = started.elapsed().as_secs_f64();

    let snap = lean_profile::snapshot();
    println!(
        "LEAN-STAGE fixture={} wall_ms={:.1}",
        args.fixture.display(),
        wall_s * 1e3
    );
    if snap.is_empty() {
        println!("LEAN-STAGE-SKIPPED reason=feature-off (rerun with --features lean-profile)");
        return wall_s;
    }

    let mut rows: Vec<(String, u64, u64, bool)> = snap
        .iter()
        .map(|(st, ns, calls)| (st.name().to_string(), *ns, *calls, st.is_parent()))
        .collect();
    rows.sort_by_key(|(_, ns, _, _)| std::cmp::Reverse(*ns));
    // Parent buckets contain their children, so counting them would double the total.
    let total_ns: u64 = rows.iter().filter(|r| !r.3).map(|(_, ns, _, _)| *ns).sum();

    for (name, ns, calls, parent) in &rows {
        let pct = if total_ns > 0 {
            100.0 * *ns as f64 / total_ns as f64
        } else {
            0.0
        };
        println!(
            "LEAN-STAGE-ROW pass={:<22} calls={:<8} ms={:<9.2} share={:>5.1}%{}",
            name,
            calls,
            *ns as f64 / 1e6,
            pct,
            if *parent {
                " [parent: excluded from total]"
            } else {
                ""
            }
        );
    }
    let unattributed_ms = (wall_s * 1e9 - total_ns as f64).max(0.0) / 1e6;
    println!(
        "LEAN-STAGE-TOTAL instrumented_ms={:.2} unattributed_ms={:.2} (DAG sort, supports, streaming drive)",
        total_ns as f64 / 1e6,
        unattributed_ms
    );

    // System perf log gates: the artifact must stay inside its byte cap and the
    // metering itself inside its overhead budget. Both are printed, so a run that
    // reports them is also the proof that produced them.
    match lean_profile::finish_run(report.layer_count, wall_s) {
        Some(artifact) => {
            let layer_sum: u64 = artifact
                .layer_rows
                .iter()
                .map(|row| row.ns.iter().sum::<u64>())
                .sum();
            let all_stage_ns: u64 = artifact.stages.iter().map(|row| row.ns).sum();
            println!(
                "LEAN-PERF-LOG spans={} ns_per_span={:.1} overhead_ms={:.2} overhead_budget_ms={:.2} overhead_pct={:.3} artifact_bytes={} cap_bytes={} layer_stride={} truncated={}",
                artifact.span_count,
                artifact.ns_per_span,
                artifact.overhead_ms,
                lean_profile::overhead_budget_ms(artifact.wall_s),
                artifact.overhead_pct,
                artifact.artifact_bytes,
                lean_profile::ARTIFACT_CAP_BYTES,
                artifact.layer_stride,
                artifact.truncated
            );
            println!(
                "LEAN-PERF-LAYERS rows={} max_rows={} covered_ms={:.2} all_stage_ms={:.2}",
                artifact.layer_rows.len(),
                lean_profile::MAX_LAYER_ROWS,
                layer_sum as f64 / 1e6,
                all_stage_ns as f64 / 1e6
            );
            if artifact.artifact_bytes > lean_profile::ARTIFACT_CAP_BYTES {
                println!(
                    "LEAN-PERF-FAIL artifact_bytes={} exceeds cap {}",
                    artifact.artifact_bytes,
                    lean_profile::ARTIFACT_CAP_BYTES
                );
                *failures += 1;
            }
            if artifact.layer_rows.len() > lean_profile::MAX_LAYER_ROWS {
                println!(
                    "LEAN-PERF-FAIL layer_rows={} exceeds cap {}",
                    artifact.layer_rows.len(),
                    lean_profile::MAX_LAYER_ROWS
                );
                *failures += 1;
            }
            // Budget = max(absolute floor, pct of wall) so a 20 ms cube is not
            // judged by a percentage of a duration shorter than the process.
            if !artifact.within_overhead_budget() {
                println!(
                    "LEAN-PERF-FAIL overhead_ms={:.2} exceeds budget {:.2} ms ({:.3}% of wall)",
                    artifact.overhead_ms,
                    lean_profile::overhead_budget_ms(artifact.wall_s),
                    artifact.overhead_pct
                );
                *failures += 1;
            }
            if layer_sum > all_stage_ns {
                println!(
                    "LEAN-PERF-FAIL per-layer rows ({layer_sum} ns) exceed the stage table ({all_stage_ns} ns); the split is double counting"
                );
                *failures += 1;
            }

            audit_perf_regression(args, &artifact, failures);
        }
        None => println!("LEAN-PERF-LOG skipped reason=feature-off"),
    }

    // Waste invariant: the ledger must actually attribute work on a real slice,
    // otherwise the instrumentation has rotted away from the call sites.
    let instrumented_calls: u64 = rows.iter().map(|(_, _, c, _)| *c).sum();
    if instrumented_calls == 0 {
        println!("LEAN-STAGE-FAIL no instrumented call ran during the slice");
        *failures += 1;
    } else if total_ns as f64 / 1e9 > wall_s * 1.05 {
        // Nested stages would double-count; catching that here keeps the shares honest.
        println!(
            "LEAN-STAGE-FAIL instrumented {:.3}s exceeds wall {:.3}s (nested buckets)",
            total_ns as f64 / 1e9,
            wall_s
        );
        *failures += 1;
    }

    // Report the layer/packet shape the ledger was measured on.
    println!(
        "LEAN-SHAPE layers={} packets={} bead_samples={} vir_layers={}",
        report.layer_count,
        report.spline_packets.len(),
        report.layer_beads.len(),
        report.vir_layers.len()
    );
    wall_s
}

/// Compares the measured perf artifact against a committed baseline (and, when
/// asked, writes one). Wall time and every pinned stage are checked, because a
/// stage can regress while the noisy whole-slice total still looks flat.
fn audit_perf_regression(args: &Args, artifact: &lean_profile::RunArtifact, failures: &mut usize) {
    let actual_wall_ms = artifact.wall_s * 1e3;
    let mut actual_stages: BTreeMap<String, u64> = BTreeMap::new();
    let mut measured: Vec<(String, u64)> = Vec::new();
    for row in &artifact.stages {
        actual_stages.insert(row.stage.name().to_owned(), row.ns);
        // Only stages that ran are pinned: a zero-call bucket has no signal, and
        // the perf probe is the meter measuring itself, not slice work.
        if row.calls > 0 && row.stage != lean_profile::Stage::PerfProbe {
            measured.push((row.stage.name().to_owned(), row.ns));
        }
    }

    if let Some(path) = &args.write_baseline {
        let baseline = perf_baseline::PerfBaseline::from_measurement(
            args.fixture.to_string_lossy().into_owned(),
            args.intent.clone(),
            actual_wall_ms,
            measured,
        );
        match baseline.write_to(path) {
            Ok(()) => println!(
                "LEAN-PERF-BASELINE-WRITE path={} wall_ms={:.1} stages={}",
                path.display(),
                actual_wall_ms,
                baseline.stages.len()
            ),
            Err(e) => {
                println!("LEAN-PERF-BASELINE-FAIL {e}");
                *failures += 1;
            }
        }
    }

    if args.no_baseline {
        println!("LEAN-PERF-REGRESSION skipped reason=--no-baseline");
        return;
    }

    // An explicitly named baseline is expected to exist (a typo must not silently
    // disable the gate); the conventional path is optional so fixtures without a
    // committed baseline still run the other three gates.
    let explicit = args.baseline.is_some();
    let baseline_path = args
        .baseline
        .clone()
        .unwrap_or_else(|| perf_baseline::default_baseline_path(&args.fixture));
    if !baseline_path.exists() {
        if explicit {
            println!(
                "LEAN-PERF-REGRESSION-FAIL baseline={} missing",
                baseline_path.display()
            );
            *failures += 1;
        } else {
            println!(
                "LEAN-PERF-REGRESSION skipped reason=no-baseline path={} (record one with --write-baseline)",
                baseline_path.display()
            );
        }
        return;
    }

    let baseline = match perf_baseline::PerfBaseline::read_from(&baseline_path) {
        Ok(b) => b,
        Err(e) => {
            println!("LEAN-PERF-REGRESSION-FAIL {e}");
            *failures += 1;
            return;
        }
    };

    let cmp = perf_baseline::compare(&baseline, actual_wall_ms, &actual_stages);
    println!(
        "LEAN-PERF-REGRESSION wall actual_ms={:.1} baseline_ms={:.1} limit_ms={:.1} status={} baseline={}",
        actual_wall_ms,
        baseline.wall_ms,
        baseline.wall_limit_ms(),
        if cmp.wall_ok { "ok" } else { "REGRESSION" },
        baseline_path.display()
    );
    for (name, stage_base) in &baseline.stages {
        let actual_ms = actual_stages.get(name).copied().unwrap_or(0) as f64 / 1e6;
        let limit_ms = baseline.stage_limit_ms(stage_base);
        println!(
            "LEAN-PERF-REGRESSION-STAGE pass={:<30} actual_ms={:<9.2} baseline_ms={:<9.2} limit_ms={:<9.2} status={}",
            name,
            actual_ms,
            stage_base.ns as f64 / 1e6,
            limit_ms,
            if actual_ms <= limit_ms { "ok" } else { "REGRESSION" }
        );
    }
    if cmp.is_ok() {
        println!(
            "LEAN-PERF-REGRESSION PASS checked_stages={} wall=ok",
            cmp.checked_stages
        );
    } else {
        for r in &cmp.regressions {
            println!(
                "LEAN-PERF-REGRESSION-FAIL kind={} name={} actual_ms={:.2} baseline_ms={:.2} limit_ms={:.2} over_ms={:.2}",
                r.kind,
                r.name,
                r.actual_ms,
                r.baseline_ms,
                r.limit_ms,
                r.over_by_ms()
            );
        }
        *failures += cmp.regressions.len();
    }
}

// ---------------------------------------------------------------------------
// 2. Empirical complexity
// ---------------------------------------------------------------------------

/// One doubling experiment: `(label, n, 4n, budget_exponent, workload)`.
struct Experiment {
    label: &'static str,
    unit: &'static str,
    small: usize,
    budget: f64,
    run: fn(usize) -> usize,
}

fn audit_complexity(failures: &mut usize) {
    let experiments = [
        Experiment {
            label: "classify_contour_nesting",
            unit: "contours",
            small: 48,
            // Declared O(n^2): every contour is tested against every candidate parent.
            budget: 2.35,
            run: |n| work_nesting(n),
        },
        Experiment {
            label: "generate_multiwall_perimeters",
            unit: "vertices",
            small: 512,
            // Declared O(V): one mitred pass per wall ring.
            budget: 1.40,
            run: |n| work_multiwall(n),
        },
        Experiment {
            label: "offset_polygon_contour",
            unit: "vertices",
            small: 1024,
            budget: 1.40,
            run: |n| work_offset(n),
        },
        Experiment {
            label: "generate_parallel_scanlines",
            unit: "vertices",
            small: 512,
            // Declared ~O(V): each scanline only visits the edges its band covers.
            budget: 1.60,
            run: |n| work_infill(n),
        },
        Experiment {
            label: "plan_layer_travel(NN+2opt)",
            unit: "beads",
            small: 150,
            // Declared O(n^2) per 2-opt round, bounded by max_2opt_iterations.
            budget: 2.40,
            run: |n| work_travel(n),
        },
    ];

    println!("LEAN-COMPLEXITY");
    for e in &experiments {
        let t_small = best_of(RUNS, || (e.run)(e.small));
        let t_big = best_of(RUNS, || (e.run)(e.small * 4));
        if t_small < NOISE_FLOOR_S {
            println!(
                "LEAN-COMPLEXITY-ROW pass={:<30} n={}->{} t_ms={:.4}->{:.4} exponent=n/a budget={:.2} verdict=INCONCLUSIVE(below {:.0}us floor)",
                e.label,
                e.small,
                e.small * 4,
                t_small * 1e3,
                t_big * 1e3,
                e.budget,
                NOISE_FLOOR_S * 1e6
            );
            continue;
        }
        let exponent = (t_big / t_small).ln() / 4.0_f64.ln();
        let verdict = if exponent <= e.budget { "PASS" } else { "FAIL" };
        if verdict == "FAIL" {
            *failures += 1;
        }
        println!(
            "LEAN-COMPLEXITY-ROW pass={:<30} {} n={}->{} t_ms={:.4}->{:.4} exponent={:.2} budget={:.2} verdict={}",
            e.label,
            e.unit,
            e.small,
            e.small * 4,
            t_small * 1e3,
            t_big * 1e3,
            exponent,
            e.budget,
            verdict
        );
    }
}

/// Minimum wall time of `runs` executions, discarding one warm-up run.
fn best_of<F: FnMut() -> usize>(runs: usize, mut f: F) -> f64 {
    let _ = f();
    let mut best = f64::INFINITY;
    for _ in 0..runs {
        let t = Instant::now();
        std::hint::black_box(f());
        best = best.min(t.elapsed().as_secs_f64());
    }
    best
}

/// `n` concentric CCW circles of 32 vertices; depth of the innermost is `n - 1`.
fn work_nesting(n: usize) -> usize {
    let contours: Vec<PolygonContour2D> =
        (0..n).map(|i| circle(40.0 - i as f64 * 0.05, 32)).collect();
    let (depths, parents, holes) = classify_contour_nesting(&contours);
    depths.len() + parents.iter().filter(|p| p.is_some()).count() + holes.len()
}

/// One island, four concentric walls.
fn work_multiwall(v: usize) -> usize {
    let c = circle(30.0, v);
    let (rings, infill) = generate_multiwall_perimeters(&c, 4, 0.45);
    rings.iter().map(|r| r.vertices.len()).sum::<usize>() + usize::from(infill.is_some())
}

fn work_offset(v: usize) -> usize {
    let c = circle(30.0, v);
    offset_polygon_contour(&c, -0.45, 2.5).map_or(0, |p| p.vertices.len())
}

fn work_infill(v: usize) -> usize {
    let c = circle(30.0, v);
    let spec = ScanlineSpec {
        angle_rad: std::f64::consts::FRAC_PI_4,
        spacing_mm: 2.25,
        phase_mm: 0.0,
        z_mm: 0.2,
        layer_height_mm: 0.2,
        width_mm: 0.45,
        role_tag: "Infill::Sparse",
        unidirectional: false,
    };
    MultiPatternInfillGenerator::generate_parallel_scanlines(&c, spec)
        .iter()
        .map(|b| b.vertices.len())
        .sum()
}

/// `n` unordered parallel beads spread over a 180 mm square.
fn work_travel(n: usize) -> usize {
    let beads: Vec<ExtrusionBeadComponent> = (0..n)
        .map(|i| {
            let gx = (i % 15) as f64 * 12.0;
            let gy = (i / 15) as f64 * 12.0;
            let jitter = ((i * 37) % 11) as f64 * 0.4;
            ExtrusionBeadComponent {
                vertices: BeadVertices::Varied(vec![
                    BeadVertex {
                        x: gx + jitter,
                        y: gy,
                        z: 0.2,
                        width_mm: 0.45,
                        height_mm: 0.2,
                    },
                    BeadVertex {
                        x: gx + 10.0,
                        y: gy + 0.5,
                        z: 0.2,
                        width_mm: 0.45,
                        height_mm: 0.2,
                    },
                ]),
                is_closed_loop: false,
                role_tag: "Infill::Sparse",
            }
        })
        .collect();
    let planner = TravelPlanner::new(TravelPlannerConfig::new_default());
    let report = planner.plan_layer_travel(&beads, &[]);
    report.ordered_beads.len() + report.travel_moves.len()
}

/// CCW polygon approximation of a circle (positive signed area = solid island).
fn circle(radius: f64, vertices: usize) -> PolygonContour2D {
    let mut out = Vec::with_capacity(vertices);
    let mut area = 0.0f64;
    for i in 0..vertices {
        let a = std::f64::consts::TAU * i as f64 / vertices as f64;
        out.push([radius * a.cos(), radius * a.sin()]);
    }
    // Shoelace, matching PolygonContour2D's signed-area convention.
    for i in 0..vertices {
        let p = out[i];
        let q = out[(i + 1) % vertices];
        area += p[0] * q[1] - q[0] * p[1];
    }
    PolygonContour2D {
        vertices: out,
        signed_area_mm2: 0.5 * area,
    }
}

// ---------------------------------------------------------------------------
// 3. Output waste
// ---------------------------------------------------------------------------

/// Counts degenerate geometry in the produced toolpaths: consecutive duplicate
/// vertices (a zero-length extrusion segment) and beads with no segment at all.
fn audit_output_waste(fixture: &PathBuf, intent: &str, wall_s: f64, failures: &mut usize) {
    // Full bead stream, not the bounded 16-layer report sample.
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let Ok(bytes) = fs::read(fixture) else { eprintln!("failed to read STL: {}", fixture.display()); std::process::exit(1); };
    let started = Instant::now();
    let Ok(report) = vectra_cli::run_stl_to_vectra_ir_slice_job(&bytes, intent) else { eprintln!("slice failed"); std::process::exit(1); };
    let full_s = started.elapsed().as_secs_f64();

    let mut beads = 0usize;
    let mut vertices = 0usize;
    let mut segments = 0usize;
    let mut zero_len = 0usize;
    let mut short_beads = 0usize;
    let mut empty_layers = 0usize;
    let mut per_layer_max: usize = 0;
    let mut zero_roles: std::collections::BTreeMap<&'static str, usize> =
        std::collections::BTreeMap::new();
    let layers = report.layer_beads.len();
    for layer in &report.layer_beads {
        per_layer_max = per_layer_max.max(layer.beads.len());
        if layer.beads.is_empty() {
            empty_layers += 1;
        }
        for bead in &layer.beads {
            beads += 1;
            vertices += bead.vertices.len();
            segments += bead.vertices.len().saturating_sub(1);
            if bead.vertices.len() < 2 {
                short_beads += 1;
            }
            let mut bead_zero = 0usize;
            for w in vectra_cli::materialize_bead_vertices(bead).windows(2) {
                if (w[0].x - w[1].x).abs() < 1e-9 && (w[0].y - w[1].y).abs() < 1e-9 {
                    bead_zero += 1;
                }
            }
            zero_len += bead_zero;
            if bead_zero > 0 {
                *zero_roles.entry(bead.role_tag).or_default() += bead_zero;
            }
        }
    }
    let avg_vertices = if beads > 0 {
        vertices as f64 / beads as f64
    } else {
        0.0
    };
    let zero_ratio = if segments > 0 {
        zero_len as f64 / segments as f64
    } else {
        0.0
    };
    let top_zero_role = zero_roles
        .iter()
        .max_by_key(|(_, n)| **n)
        .map(|(role, n)| format!("{role}:{n}"))
        .unwrap_or_else(|| "none".to_string());
    println!(
        "LEAN-WASTE layers={} beads={} vertices={} segments={} avg_vertices_per_bead={:.2} max_beads_per_layer={} zero_length_segments={} ({:.3}% of segments, top={}) short_beads={} empty_layers={} full_slice_ms={:.1} (bounded-report slice {:.1} ms)",
        layers,
        beads,
        vertices,
        segments,
        avg_vertices,
        per_layer_max,
        zero_len,
        zero_ratio * 100.0,
        top_zero_role,
        short_beads,
        empty_layers,
        full_s * 1e3,
        wall_s * 1e3
    );

    // Budget, not a zero target: closed loops repeat their seam vertex and the clip
    // path can emit a coincident vertex at a splice. Neither costs a printed segment
    // (encoders skip zero-length moves) and removing them would change .vir bytes.
    // The gate catches *growth*: measured 0.5-0.8% on cube/benchy at the 2026-11-12
    // baseline, so 1% is a regression tripwire, not an aspiration.
    const ZERO_SEGMENT_BUDGET: f64 = 0.01;
    if zero_ratio > ZERO_SEGMENT_BUDGET {
        println!(
            "LEAN-WASTE-FAIL zero_length_segments={zero_len} ({:.3}%) exceeds {:.1}% budget",
            zero_ratio * 100.0,
            ZERO_SEGMENT_BUDGET * 100.0
        );
        *failures += 1;
    }
    if short_beads > 0 {
        println!("LEAN-WASTE-FAIL short_beads={short_beads} (fewer than two vertices)");
        *failures += 1;
    }
    if beads == 0 {
        println!("LEAN-WASTE-FAIL no beads produced");
        *failures += 1;
    }
}
