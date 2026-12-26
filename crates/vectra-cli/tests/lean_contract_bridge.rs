//! CLAIM-288 — Executable Lean↔Rust contract bridge.
//!
//! Runs `lean/ContractDump.lean` through the real Lean toolchain (which imports
//! the actual spec modules — no copies), parses the `key=value` pins, and
//! asserts the Rust implementations reproduce every value on the same inputs.
//! Editing a Lean definition or the mirrored Rust code on one side only fails
//! here: that is the drift alarm. A checked-in golden dump additionally pins
//! the Lean side itself.
//!
//! Skips with a loud message when no Lean toolchain is available (gate-less
//! hosts stay green; the toolchain host runs this in `tools/verify_suite.rs`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use tessera_export::vir_container::VIR_PACKET_PAYLOAD_SIZE;
use tessera_export::{
    VirReader, VirSegmentPacket128, VirStreamContainerReader, VirStreamContainerWriter, VirWriter,
    VIR_FOOTER_SIZE, VIR_HEADER_SIZE, VIR_LAYER_ENTRY_SIZE, VIR_PACKET_BLOCK_HEADER_SIZE,
    VIR_VPB3_WORD_COUNT,
};
use tessera_slicer::adhesion::{AdhesionConfig, AdhesionPass};
use tessera_slicer::bridging::{
    point_in_solid_parity, BridgeConfig, BridgingPass, ContourParityIndex,
};
use tessera_slicer::ecs_world::{BeadVertex, BeadVertices, ExtrusionBeadComponent};
use tessera_slicer::ingest_vault::QuantizedTriangleMicron;
use tessera_slicer::ironing::{IroningConfig, IroningPass};
use tessera_slicer::mesh_slicer::PolygonContour2D;
use tessera_slicer::overhang_support::OverhangSupportPass;
use tessera_slicer::pipeline::{
    classify_contour_nesting, print_order_rank, TesseraStreamingPipeline,
};
use tessera_slicer::polygon_clipper::{ensure_winding_orientation, polygon_signed_area_mm2};
use tessera_slicer::travel_planner::{TravelPlanner, TravelPlannerConfig};
use tessera_slicer::variable_width::VariableWidthWallPass;
use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};
use vectra_layer_viz::model::load_gcode;
use vectra_motion::lookahead_planner::{LookaheadMotionPlanner, PlannerBlock};
use vectra_safety::gatekeeper::{DeterministicSafetyGatekeeper, SafetyGateVerdict};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn find_lake() -> Option<PathBuf> {
    if let Ok(bin) = std::env::var("LEAN_BIN") {
        let p = PathBuf::from(bin).join("lake");
        if p.exists() {
            return Some(p);
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        for rel in [".elan/bin/lake", "lean-4.35.0-linux/bin/lake"] {
            let p = PathBuf::from(&home).join(rel);
            if p.exists() {
                return Some(p);
            }
        }
    }
    if Command::new("lake").arg("--version").output().is_ok() {
        return Some(PathBuf::from("lake"));
    }
    None
}

fn parse_pins(output: &str) -> BTreeMap<String, String> {
    let mut pins = BTreeMap::new();
    for line in output.lines() {
        if let Some((k, v)) = line.split_once('=') {
            pins.insert(k.trim().to_string(), v.trim().to_string());
        }
    }
    pins
}

fn run_lean_dump() -> BTreeMap<String, String> {
    let lake = match find_lake() {
        Some(l) => l,
        None => {
            eprintln!(
                "SKIP: lean_contract_bridge — no Lean toolchain found (set LEAN_BIN or put lake on PATH); \
                 the Lean↔Rust contract pins were NOT verified"
            );
            return BTreeMap::new();
        }
    };
    let lean_dir = repo_root().join("lean");
    let dump_exe = lean_dir.join(".lake/build/bin/contractdump");
    let hash_file = lean_dir.join(".lake/build/bin/contractdump.sources-hash");
    // CLAIM-301: content-hash freshness — lake fingerprints by content, so an
    // mtime check alone goes permanently stale after a bare `touch`. Hash every
    // .lean source + lakefile + toolchain pin; skip the ~2.9 s warm `lake build`
    // sweep only when the stored hash matches AND the exe exists.
    let sources_hash = hash_lean_sources(&lean_dir);
    let dump_is_fresh = dump_exe.exists()
        && sources_hash.is_some()
        && std::fs::read_to_string(&hash_file)
            .ok()
            .map(|stored| stored.trim() == sources_hash.unwrap().to_string())
            .unwrap_or(false);
    let roots = [
        "TesseraSliceSpec",
        "SlicerMotion",
        "SlicerSupports",
        "SlicerInfill",
        "SlicerWallWinding",
        "SlicerExport",
        "SlicerSpline",
        "SlicerAdaptive",
        "SlicerGcode",
        "SlicerAdhesion",
        "SlicerVariableWidth",
        "SlicerIroning",
        "SlicerTravel",
        "SlicerBridging",
        "SlicerStitch",
    ];
    // CLAIM-301: skip the ~2.9 s warm `lake build` fingerprint sweep entirely
    // when the compiled dump exe is newer than every Lean source (incl. the
    // lakefile + toolchain pin). Any source edit forces the rebuild.
    if !dump_is_fresh {
        let build = Command::new(&lake)
            .arg("build")
            .args(roots)
            .arg("contractdump")
            .current_dir(&lean_dir)
            .output()
            .expect("failed to spawn lake build");
        assert!(
            build.status.success(),
            "lake build failed:\n{}",
            String::from_utf8_lossy(&build.stderr)
        );
        // Record the post-build source hash so the next run can skip the sweep.
        if let Some(h) = sources_hash {
            let _ = std::fs::write(&hash_file, h.to_string());
        }
    }

    // CLAIM-301: prefer the compiled native dump exe (`lake build contractdump`
    // is a default target; 20 ms exec) over `lean --run` interpretation (~5.4 s
    // per bridge run). Fall back to interpretation when the exe is absent.
    let dump = if dump_exe.exists() {
        Command::new(&dump_exe)
            .current_dir(&lean_dir)
            .output()
            .expect("failed to exec compiled contractdump")
    } else {
        Command::new(&lake)
            .arg("env")
            .arg("lean")
            .arg("--run")
            .arg("ContractDump.lean")
            .current_dir(&lean_dir)
            .output()
            .expect("failed to spawn lake env lean --run ContractDump.lean")
    };
    assert!(
        dump.status.success(),
        "ContractDump failed:\n{}",
        String::from_utf8_lossy(&dump.stderr)
    );

    let pins = parse_pins(&String::from_utf8_lossy(&dump.stdout));
    assert!(
        !pins.is_empty(),
        "ContractDump produced no pins — the bridge is vacuous"
    );

    let golden_path = lean_dir.join("contract_pins.golden.txt");
    let golden = parse_pins(
        &std::fs::read_to_string(&golden_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", golden_path.display())),
    );
    assert_eq!(
        pins, golden,
        "live Lean dump diverged from lean/contract_pins.golden.txt — a Lean definition changed; \
         re-run `lake env lean --run ContractDump.lean > contract_pins.golden.txt` and reconcile the Rust side"
    );
    pins
}

/// FNV-1a 64-bit hash over every `.lean` source in `lean_dir` plus the lakefile
/// and toolchain pin, in sorted path order (name bytes + content bytes).
/// `None` when the directory is unreadable or holds no sources.
fn hash_lean_sources(lean_dir: &Path) -> Option<u64> {
    let mut sources: Vec<PathBuf> = Vec::new();
    let entries = std::fs::read_dir(lean_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let keep = match path.extension().and_then(|s| s.to_str()) {
            Some("lean") => true,
            _ => matches!(
                path.file_name().and_then(|s| s.to_str()),
                Some("lakefile.lean") | Some("lean-toolchain")
            ),
        };
        if keep {
            sources.push(path);
        }
    }
    if sources.is_empty() {
        return None;
    }
    sources.sort();
    let mut hash: u64 = 0xcbf29ce484222325;
    for src in &sources {
        for b in src
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.as_bytes())
            .unwrap_or(&[])
        {
            hash ^= *b as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x100000001b3);
        let content = std::fs::read(src).ok()?;
        for b in &content {
            hash ^= *b as u64;
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    Some(hash)
}

fn pin<'a>(pins: &'a BTreeMap<String, String>, key: &str) -> &'a str {
    pins.get(key).unwrap_or_else(|| panic!("missing pin {key}"))
}

fn pin_int(pins: &BTreeMap<String, String>, key: &str) -> i64 {
    pin(pins, key)
        .parse()
        .unwrap_or_else(|e| panic!("pin {key}={} is not an i64: {e}", pin(pins, key)))
}

fn pin_bool(pins: &BTreeMap<String, String>, key: &str) -> bool {
    pin(pins, key) == "true"
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> PolygonContour2D {
    let mut c = PolygonContour2D {
        vertices: vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]],
        signed_area_mm2: 0.0,
    };
    c.signed_area_mm2 = polygon_signed_area_mm2(&c);
    c
}

#[test]
fn test_lean_rust_contract_bridge() {
    let pins = run_lean_dump();
    if pins.is_empty() {
        return;
    }

    scanline_parity_and_bridge_spans(&pins);
    nesting_depth_parity(&pins);
    motion_peak_and_junction(&pins);
    motion_stop_distance(&pins);
    support_pillar_layers(&pins);
    winding_and_print_order(&pins);
    winding_area_clamp_pins(&pins);
    layers_safety_fuzzyskin_pins(&pins);
    scalar_clamp_pins(&pins);
    export_spline_adaptive_pins(&pins);
    gcode_parser_invariant_pins(&pins);
    adhesion_offset_pins(&pins);
    raft_pins(&pins);
    mouse_ear_pins(&pins);
    bridging_lattice_pins(&pins);
    stitch_argmin_pins(&pins);
    general_angle_band_pins(&pins);
    variable_width_pins(&pins);
    ironing_pins(&pins);
    travel_planner_pins(&pins);
}

/// `insideByParity`/`isBridgeSpan` (SlicerInfill) ↔ `point_in_solid_parity`,
/// `ContourParityIndex` and `BridgingPass::collect_bridge_spans` (bridging.rs).
/// The 1-D scanline crossings `[0, 10, 20, 30]` lift to two unit-height
/// rectangles; with an even total crossing count, Lean's "crossings ≤ x" parity
/// and the +X ray cast agree (boundary queries included: x=30 is the right edge
/// and both models report air).
fn scanline_parity_and_bridge_spans(pins: &BTreeMap<String, String>) {
    let contours = vec![rect(0.0, 0.0, 10.0, 1.0), rect(20.0, 0.0, 30.0, 1.0)];
    let index = ContourParityIndex::new(&contours);

    for (key, x) in [
        ("insideByParity_0_10_20_30_x-1", -1.0),
        ("insideByParity_0_10_20_30_x5", 5.0),
        ("insideByParity_0_10_20_30_x15", 15.0),
        ("insideByParity_0_10_20_30_x25", 25.0),
        ("insideByParity_0_10_20_30_x30", 30.0),
    ] {
        let lean = pin_bool(pins, key);
        let brute = point_in_solid_parity([x, 0.5], &contours);
        let indexed = index.point_in_solid_parity([x, 0.5]);
        assert_eq!(
            brute, indexed,
            "parity index diverges from brute force at x={x}"
        );
        assert_eq!(
            lean, brute,
            "Lean insideByParity disagrees with Rust parity at x={x}"
        );
    }

    let prev = vec![rect(0.0, 0.0, 10.0, 1.0)];
    let prev_index = ContourParityIndex::new(&prev);
    for (key, s) in [
        ("isBridgeSpan_solid0to10_0_20_-1", -1.0),
        ("isBridgeSpan_solid0to10_0_20_5", 5.0),
        ("isBridgeSpan_solid0to10_0_20_10", 10.0),
        ("isBridgeSpan_solid0to10_0_20_15", 15.0),
    ] {
        let lean = pin_bool(pins, key);
        let in_interval = 0.0 <= s && s < 20.0;
        let rust_span = in_interval && !prev_index.point_in_solid_parity([s, 0.5]);
        assert_eq!(
            lean, rust_span,
            "Lean isBridgeSpan disagrees with Rust parity+interval at s={s}"
        );
    }

    let pass = BridgingPass::new(BridgeConfig::new_default());
    let current = rect(0.0, 0.0, 20.0, 1.0);
    let anchored_prev = vec![rect(0.0, 0.0, 10.0, 1.0), rect(15.0, 0.0, 20.0, 1.0)];
    let spans = pass.collect_bridge_spans(&current, &[], &anchored_prev, 0.0, 1.0);
    assert_eq!(
        spans.len(),
        1,
        "expected exactly one bridge span over the air gap, got {spans:?}"
    );
    assert!(
        (spans[0].s0 - 10.0).abs() < 1e-3 && (spans[0].s1 - 15.0).abs() < 1e-3,
        "bridge span should cover [10, 15] over the air gap, got [{}, {}]",
        spans[0].s0,
        spans[0].s1
    );
}

/// `isSolidEvenOdd` (TesseraSliceSpec) ↔ `classify_contour_nesting` +
/// point parity (pipeline.rs / bridging.rs). A point inside the outer contour
/// only sits at point-depth 1 (solid); inside the hole at depth 2 (air).
fn nesting_depth_parity(pins: &BTreeMap<String, String>) {
    let outer = rect(0.0, 0.0, 40.0, 40.0);
    let inner = rect(10.0, 10.0, 30.0, 30.0);
    let contours = vec![outer.clone(), inner.clone()];

    let (depths, _parents, holes) = classify_contour_nesting(&contours);
    assert_eq!(depths, vec![0, 1], "outer/inner contour depths");
    assert_eq!(holes[0].len(), 1, "outer contour must own the inner hole");
    assert_eq!(holes[1].len(), 0, "inner contour owns no holes");

    assert_eq!(
        pin_bool(pins, "isSolidEvenOdd_1"),
        point_in_solid_parity([5.0, 5.0], &contours)
    );
    assert_eq!(
        pin_bool(pins, "isSolidEvenOdd_2"),
        point_in_solid_parity([20.0, 20.0], &contours)
    );
}

/// `peakSpeedSq`/`junctionFeasible` (SlicerMotion, fixed point ×1000) ↔ the
/// lookahead planner's backward/forward passes (lookahead_planner.rs). A single
/// block from rest must exit at `sqrt(min(vMax², 2·a·s))/1000`; a follower
/// block whose nominal speed exceeds the reachable entry energy gets clamped
/// exactly to the feasibility boundary.
fn motion_peak_and_junction(pins: &BTreeMap<String, String>) {
    for (key, v_max, expected_exit) in [
        ("peakSpeedSq_0_4000_2000_5000", 5.0f32, 4.0f32),
        ("peakSpeedSq_0_4000_2000_3000", 3.0, 3.0),
    ] {
        let squared = pin_int(pins, key);
        let mut planner = LookaheadMotionPlanner::with_default_deviation();
        planner
            .push_block(PlannerBlock::new(
                [0.0, 0.0, 0.0],
                [2.0, 0.0, 0.0],
                0.0,
                v_max,
                4.0,
            ))
            .expect("blocks must fit the lookahead window");
        planner
            .push_block(PlannerBlock::new(
                [2.0, 0.0, 0.0],
                [12.0, 0.0, 0.0],
                0.0,
                5.0,
                4.0,
            ))
            .expect("blocks must fit the lookahead window");
        let block = planner.blocks[0].as_ref().unwrap();
        assert_eq!(block.entry_speed_mms, 0.0, "block starts from rest");
        assert_eq!(
            block.exit_speed_mms, expected_exit,
            "Lean {key}={squared} implies exit {expected_exit} mm/s"
        );
    }

    for (key, v_nom, dist, clamps) in [
        ("junctionFeasible_4000_0_4000_3000", 4.0f32, 3.0f32, false),
        ("junctionFeasible_5000_0_4000_3000", 5.0, 3.0, true),
        ("junctionFeasible_4000_0_4000_2000", 4.0, 2.0, false),
        ("junctionFeasible_4100_0_4000_2000", 4.1, 2.0, true),
    ] {
        let lean_feasible = pin_bool(pins, key);
        assert_eq!(
            !clamps, lean_feasible,
            "Lean {key} must match whether the planner clamps the junction"
        );
        let mut planner = LookaheadMotionPlanner::with_default_deviation();
        planner
            .push_block(PlannerBlock::new(
                [0.0, 0.0, 0.0],
                [10.0, 0.0, 0.0],
                0.0,
                v_nom,
                4.0,
            ))
            .unwrap();
        planner
            .push_block(PlannerBlock::new(
                [10.0, 0.0, 0.0],
                [10.0 + dist, 0.0, 0.0],
                0.0,
                10.0,
                4.0,
            ))
            .unwrap();
        let exit0 = planner.blocks[0].as_ref().unwrap().exit_speed_mms;
        if clamps {
            let boundary = (2.0f32 * 4.0 * dist).sqrt();
            assert!(
                exit0 < v_nom && (exit0 - boundary).abs() < 1e-4,
                "infeasible junction must clamp to the energy boundary {boundary}, got {exit0}"
            );
        } else {
            assert_eq!(
                exit0, v_nom,
                "feasible junction must keep the nominal speed"
            );
        }
    }
}

/// `stopDist`/`stopDistCeil` (SlicerMotion) ↔ the decel phase of
/// `compile_block_to_quintic_packets` (lookahead_planner.rs). Exact division
/// pins must match exactly; the inexact pin must land in `[floor, ceil]` and
/// cover the kinetic energy (`2·a·l_dec ≥ v²`), the safety property
/// `stopDistCeil_covers_energy` proves for the ceil form.
fn motion_stop_distance(pins: &BTreeMap<String, String>) {
    let decel_len = |entry: f32, exit: f32, nominal: f32, dist: f32, accel: f32| {
        let mut block = PlannerBlock::new([0.0, 0.0, 0.0], [dist, 0.0, 0.0], 0.0, nominal, accel);
        block.entry_speed_mms = entry;
        block.exit_speed_mms = exit;
        let planner = LookaheadMotionPlanner::with_default_deviation();
        let packets = planner.compile_block_to_quintic_packets(&block, 0.0, &mut 0);
        let phase_len = |p: &vectra_core::vectra_ir::VectraIrQuinticSplinePacket| {
            let end = |c: &[f32; 6]| c.iter().sum::<f32>();
            let dx = end(&p.poly_x) - p.poly_x[0];
            let dy = end(&p.poly_y) - p.poly_y[0];
            let dz = end(&p.poly_z) - p.poly_z[0];
            ((dx * dx + dy * dy + dz * dz) as f64).sqrt()
        };
        phase_len(&packets[2])
    };

    let exact = pin_int(pins, "stopDist_4000_4000");
    assert_eq!(
        exact,
        pin_int(pins, "stopDistCeil_4000_4000"),
        "exact division: floor == ceil"
    );
    let l_dec = decel_len(4.0, 0.0, 4.0, 2.0, 4.0);
    assert!(
        (l_dec - exact as f64 / 1000.0).abs() < 1e-6,
        "decel phase {l_dec} mm must equal stopDist {exact}/1000 mm"
    );

    let floor = pin_int(pins, "stopDist_1000_3000");
    let ceil = pin_int(pins, "stopDistCeil_1000_3000");
    assert_eq!(floor + 1, ceil, "inexact division: ceil == floor + 1");
    let l_dec = decel_len(1.0, 0.0, 1.0, 1.0, 3.0);
    assert!(
        l_dec >= floor as f64 / 1000.0 && l_dec <= ceil as f64 / 1000.0,
        "decel phase {l_dec} mm must lie in [{floor}, {ceil}]/1000 mm"
    );
    let covered = 2.0 * 3.0f64 * l_dec;
    assert!(
        covered + 1e-9 >= 1.0,
        "energy coverage violated: 2·a·l_dec = {covered} < v² = 1.0"
    );
}

/// `supportMaxLayer`/`pillarOnLayer`/`pillarPlacementOK` (SlicerSupports) ↔
/// `OverhangSupportPass::support_max_layer` (overhang_support.rs) — the real
/// call, not a formula mirror; the collision gate conjunct is the same
/// `!isSolid(l·h)` the pass must respect.
fn support_pillar_layers(pins: &BTreeMap<String, String>) {
    let support_max_layer = |z_min_mm: f64, layer_height_mm: f64| -> u32 {
        OverhangSupportPass::support_max_layer(z_min_mm, layer_height_mm)
    };
    assert_eq!(
        support_max_layer(5.0, 0.228) as i64,
        pin_int(pins, "supportMaxLayer_5000_228"),
        "supportMaxLayer 5000 228 (z_min 5.0 mm, h 0.228 mm)"
    );
    assert_eq!(
        support_max_layer(1.0, 4.0) as i64,
        pin_int(pins, "supportMaxLayer_1000_4000"),
        "supportMaxLayer saturates at 0 below one layer"
    );

    let max_layer = pin_int(pins, "supportMaxLayer_5000_228");
    assert_eq!(pin_bool(pins, "pillarOnLayer_5000_228_20"), 20 <= max_layer);
    assert_eq!(pin_bool(pins, "pillarOnLayer_5000_228_21"), 21 <= max_layer);

    let is_solid = |z_mm: f64| (z_mm * 1000.0) as i64 == 6000;
    let placement_ok = |l: u32| l <= max_layer as u32 && !is_solid(l as f64 * 2.0);
    assert_eq!(
        pin_bool(pins, "pillarPlacementOK_solid6000_10000_2000_3"),
        placement_ok(3),
        "pillar at l·h = 6.0 mm collides with solid material"
    );
    assert_eq!(
        pin_bool(pins, "pillarPlacementOK_solid6000_10000_2000_2"),
        placement_ok(2),
        "pillar at l·h = 4.0 mm is in air"
    );

    let slab = collision_box_mesh(6.0, 8.0, 0.0, 20.0, 0.0, 20.0);
    let crossings = OverhangSupportPass::vertical_surface_crossings_z(&slab, 5.0, 3.0);
    let solid_at = |z_mm: f64| OverhangSupportPass::model_solid_at_z(&crossings, z_mm);
    assert!(
        !solid_at(4.0) && solid_at(6.0) && solid_at(7.0) && !solid_at(8.0),
        "closed box z∈[6,8] must be solid exactly inside (boundary = air)"
    );
    let slab_ok = |l: u32| l <= max_layer as u32 && !solid_at(l as f64 * 2.0);
    assert_eq!(
        pin_bool(pins, "pillarPlacementOK_slab6to8_10000_2000_3"),
        slab_ok(3),
        "pillar z-span start 6.0 mm lies inside the [6,8] slab"
    );
    assert_eq!(
        pin_bool(pins, "pillarPlacementOK_slab6to8_10000_2000_2"),
        slab_ok(2),
        "pillar z-span start 4.0 mm is below the slab"
    );
    assert_eq!(
        pin_bool(pins, "pillarPlacementOK_slab6to8_10000_2000_4"),
        slab_ok(4),
        "pillar z-span start 8.0 mm sits on the slab top boundary (air)"
    );
}

/// Closed axis-aligned box mesh (12 triangles) spanning the given mm bounds —
/// the collision geometry for the `pillarPlacementOK` seam stitches.
fn collision_box_mesh(
    z_lo: f64,
    z_hi: f64,
    x_lo: f64,
    x_hi: f64,
    y_lo: f64,
    y_hi: f64,
) -> Vec<QuantizedTriangleMicron> {
    let bottom = [
        [x_lo, y_lo, z_lo],
        [x_hi, y_lo, z_lo],
        [x_hi, y_hi, z_lo],
        [x_lo, y_hi, z_lo],
    ];
    let top = [
        [x_lo, y_lo, z_hi],
        [x_hi, y_lo, z_hi],
        [x_hi, y_hi, z_hi],
        [x_lo, y_hi, z_hi],
    ];
    let mut tris = Vec::new();
    let push =
        |a: [f64; 3], b: [f64; 3], c: [f64; 3], out: &mut Vec<QuantizedTriangleMicron>| {
            let q = |p: [f64; 3]| [p[0] as f32, p[1] as f32, p[2] as f32];
            out.push(QuantizedTriangleMicron::from_mm(q(a), q(b), q(c), 0));
        };
    push(bottom[0], bottom[1], bottom[2], &mut tris);
    push(bottom[0], bottom[2], bottom[3], &mut tris);
    push(top[0], top[2], top[1], &mut tris);
    push(top[0], top[3], top[2], &mut tris);
    for i in 0..4 {
        let j = (i + 1) % 4;
        push(bottom[i], bottom[j], top[j], &mut tris);
        push(bottom[i], top[j], top[i], &mut tris);
    }
    tris
}

/// `ensureWinding`/`reverseContour` (TesseraSliceSpec) ↔
/// `ensure_winding_orientation` (polygon_clipper.rs); `printOrderPhase` ↔
/// `print_order_rank` (pipeline.rs).
fn winding_and_print_order(pins: &BTreeMap<String, String>) {
    let mut cw = PolygonContour2D {
        vertices: vec![[0.0, 0.0], [0.0, 4.0], [4.0, 4.0], [4.0, 0.0]],
        signed_area_mm2: -16.0,
    };
    ensure_winding_orientation(&mut cw, true);
    assert!(
        (cw.signed_area_mm2 * 2.0 - pin_int(pins, "ensureWinding_cw_ccw") as f64).abs() < 1e-9,
        "Rust signed area is half the Lean doubled area"
    );
    let once = cw.signed_area_mm2;
    ensure_winding_orientation(&mut cw, true);
    assert_eq!(
        cw.signed_area_mm2, once,
        "winding normalization is idempotent"
    );

    let mut ccw = PolygonContour2D {
        vertices: vec![[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]],
        signed_area_mm2: 16.0,
    };
    ensure_winding_orientation(&mut ccw, true);
    assert!(
        (ccw.signed_area_mm2 * 2.0 - pin_int(pins, "ensureWinding_ccw_ccw") as f64).abs() < 1e-9,
        "Rust signed area is half the Lean doubled area"
    );
    assert_eq!(
        -(ccw.signed_area_mm2 * 2.0) as i64,
        pin_int(pins, "reverseContour_ccw"),
        "reversal negates the signed area"
    );

    for (key, role_tag) in [
        ("printOrderPhase_5", "Perimeter::OuterWall"),
        ("printOrderPhase_6", "Bridge::default"),
        ("printOrderPhase_7", "Infill::Sparse"),
        ("printOrderPhase_8", "Infill::Solid"),
        ("printOrderPhase_9", "Skin::TopSurface"),
        ("printOrderPhase_11", "Mystery::unmapped"),
    ] {
        assert_eq!(
            print_order_rank(role_tag) as i64,
            pin_int(pins, key),
            "print order phase for {role_tag}"
        );
    }
}

/// `signedArea2`/`isOuterContour`/`isHoleContour`/`isHoleDepth`/`clampOffset`
/// (SlicerWallWinding) ↔ `polygon_signed_area_mm2` /
/// `ensure_winding_orientation` (polygon_clipper.rs),
/// `classify_contour_nesting` (pipeline.rs) and the bead-width clamp envelope
/// (variable_width.rs). Rust's f64 shoelace area is half Lean's doubled
/// integer area (`signedArea2`); reversal negates it (grounds
/// `signedArea2_reverse_flips`), and the bead-width clamp envelope is the
/// exact production expression `target.clamp(min, max)` at
/// variable_width.rs:178 with the real `VariableWidthWallPass` fields (a full
/// `modulate_bead_widths` call cannot reach target 7 because
/// `is_thin_region` gates modulation to `[2·w_min, 2·w_max]`).
fn winding_area_clamp_pins(pins: &BTreeMap<String, String>) {
    let ccw_rect = rect(0.0, 0.0, 4.0, 4.0);
    assert_eq!(
        (polygon_signed_area_mm2(&ccw_rect) * 2.0) as i64,
        pin_int(pins, "winding_ccwRect_area2"),
        "CCW rect: Rust doubled area == Lean signedArea2"
    );

    let mut cw = PolygonContour2D {
        vertices: vec![[0.0, 0.0], [0.0, 4.0], [4.0, 4.0], [4.0, 0.0]],
        signed_area_mm2: 0.0,
    };
    cw.signed_area_mm2 = polygon_signed_area_mm2(&cw);
    assert_eq!(
        (cw.signed_area_mm2 * 2.0) as i64,
        pin_int(pins, "winding_cwRect_area2"),
        "CW rect: Rust doubled area == Lean signedArea2"
    );

    let tri = PolygonContour2D {
        vertices: vec![[0.0, 0.0], [2.0, 0.0], [0.0, 2.0]],
        signed_area_mm2: 0.0,
    };
    assert_eq!(
        (polygon_signed_area_mm2(&tri) * 2.0) as i64,
        pin_int(pins, "winding_ccwTri_area2"),
        "CCW triangle: Rust doubled area == Lean signedArea2"
    );

    assert_eq!(
        pin_bool(pins, "winding_ccwRect_isOuter"),
        ccw_rect.signed_area_mm2 > 0.0
    );
    assert_eq!(
        pin_bool(pins, "winding_ccwRect_isHole"),
        ccw_rect.signed_area_mm2 < 0.0
    );
    assert_eq!(
        pin_bool(pins, "winding_cwRect_isOuter"),
        cw.signed_area_mm2 > 0.0
    );
    assert_eq!(
        pin_bool(pins, "winding_cwRect_isHole"),
        cw.signed_area_mm2 < 0.0
    );

    let degenerate = PolygonContour2D {
        vertices: vec![[1.0, 1.0], [3.0, 3.0]],
        signed_area_mm2: 0.0,
    };
    assert_eq!(
        polygon_signed_area_mm2(&degenerate),
        0.0,
        "two-vertex rings are degenerate (signedArea2_pair_zero)"
    );

    ensure_winding_orientation(&mut cw, true);
    assert!(
        (cw.signed_area_mm2 * 2.0 + pin_int(pins, "winding_reverseCcwRect_area2") as f64).abs()
            < 1e-9,
        "reversed CW rect == reversed CCW rect area (signedArea2_reverse_flips)"
    );

    let outer = rect(0.0, 0.0, 40.0, 40.0);
    let letter = rect(10.0, 10.0, 30.0, 30.0);
    let counter = rect(15.0, 15.0, 25.0, 25.0);
    let (depths, _parents, _holes) = classify_contour_nesting(&vec![outer, letter, counter]);
    assert_eq!(depths, vec![0, 1, 2], "3-level nest: hull/letter/counter");
    for (key, depth) in [
        ("winding_depth0_isHole", 0usize),
        ("winding_depth1_isHole", 1),
        ("winding_depth2_isHole", 2),
    ] {
        assert_eq!(
            pin_bool(pins, key),
            depth % 2 == 1,
            "isHoleDepth parity for depth {depth}"
        );
    }

    let pass = VariableWidthWallPass::new(1.0, 4.0, 2.0);
    for (key, target) in [
        ("winding_clampOffset_7", 7.0f64),
        ("winding_clampOffset_neg2", -2.0),
        ("winding_clampOffset_3", 3.0),
    ] {
        let clamped = target.clamp(pass.min_width_mm, pass.max_width_mm);
        assert_eq!(
            clamped as i64,
            pin_int(pins, key),
            "clampOffset {target} in the [{}, {}] bead-width envelope",
            pass.min_width_mm,
            pass.max_width_mm
        );
    }
}

/// `layerCount`/`layerZ` (SlicerLayers) ↔ `TesseraStreamingPipeline::
/// total_layers_for_span`/`layer_cut_plane_z` (pipeline.rs) — the real seams
/// the pipeline itself calls; `ad5mEnvelope`/`scalarOk`/`verifySegment`
/// (SlicerSafety, FW-04 NaN rejection + AD5M envelope) ↔
/// `DeterministicSafetyGatekeeper::verify_segment` (vectra-safety) — real
/// calls on a fresh horizon; `subDivCount` (SlicerFuzzySkin, SLC-08 guard) ↔
/// the exact production expression at fuzzy_skin.rs (formula mirror of
/// `((l / point_distance).round_ties_even_or_floor() as usize).max(1).min(64)`,
/// whose impl is round-half-up `(x + 0.5) as i64` — matching Lean's
/// `(len + dist/2)/dist`). `subPoint` is golden-only (f64 lerp in Rust vs the
/// integer model).
fn layers_safety_fuzzyskin_pins(pins: &BTreeMap<String, String>) {
    assert_eq!(
        TesseraStreamingPipeline::total_layers_for_span(0.0, 4.6, 0.228) as i64,
        pin_int(pins, "layerCount_0_4600_228"),
        "layerCount 0 4600 228 (span 4.6 mm, h 0.228 mm)"
    );
    assert_eq!(
        TesseraStreamingPipeline::total_layers_for_span(0.0, 0.1, 0.4) as i64,
        pin_int(pins, "layerCount_0_100_400"),
        "layerCount 0 100 400 (span below one layer saturates at 1)"
    );
    assert_eq!(
        (TesseraStreamingPipeline::layer_cut_plane_z(0.0, 0.228, 0) * 1000.0).round() as i64,
        pin_int(pins, "layerZ_0_228_0"),
        "layerZ 0 228 0 (first cut plane at one layer height)"
    );
    assert_eq!(
        (TesseraStreamingPipeline::layer_cut_plane_z(0.0, 0.228, 20) * 1000.0).round() as i64,
        pin_int(pins, "layerZ_0_228_20"),
        "layerZ 0 228 20"
    );

    let mut gate = DeterministicSafetyGatekeeper::new_ad5m_default();
    gate.reset_horizon();
    let mut verdict_for = |start: [f64; 3]| {
        gate.verify_segment(
            start,
            [20.0, 10.0, 0.2],
            50.0,
            5000.0,
            1.0,
            200.0,
            170.0,
            15.0,
        )
    };
    assert!(
        matches!(
            verdict_for([f64::NAN, 10.0, 0.2]),
            SafetyGateVerdict::Rejected { .. }
        ),
        "NaN vertex must be rejected (FW-04)"
    );
    assert!(
        matches!(
            verdict_for([221.0, 10.0, 0.2]),
            SafetyGateVerdict::Rejected { .. }
        ),
        "221 mm exceeds the 220 mm AD5M bed envelope"
    );
    assert_eq!(
        verdict_for([10.0, 10.0, 0.2]),
        SafetyGateVerdict::Approved,
        "fully in-envelope segment must be approved"
    );

    let sub_div_count = |len: f64, dist: f64| -> i64 {
        let n = (len / dist + 0.5) as i64;
        n.max(1).min(64)
    };
    assert_eq!(
        sub_div_count(2.0, 0.5),
        pin_int(pins, "subDivCount_2000_500"),
        "subDivCount 2000 500"
    );
    assert_eq!(
        sub_div_count(100.0, 0.1),
        pin_int(pins, "subDivCount_100000_100"),
        "subDivCount 100000 100 (SLC-08 cap at 64)"
    );
    assert_eq!(
        sub_div_count(0.4, 0.5),
        pin_int(pins, "subDivCount_400_500"),
        "subDivCount 400 500 (SLC-08 floor at 1)"
    );
    assert_eq!(
        pin_int(pins, "subPoint_0_100_3_4"),
        75,
        "golden-only subPoint pin"
    );
}

/// `clampVal` (TesseraSliceSpec) ↔ the f64 clamp semantics used at the
/// scanline clamp sites (pipeline.rs); `extrusionHead`/`centripetalAcc` have
/// no distinct Rust mirror (trivial identities) and are pinned by the golden
/// file alone.
fn scalar_clamp_pins(pins: &BTreeMap<String, String>) {
    for (key, x, lo, hi) in [
        ("clampVal_5_0_3", 5.0f64, 0.0f64, 3.0f64),
        ("clampVal_-2_0_3", -2.0, 0.0, 3.0),
        ("clampVal_1_0_3", 1.0, 0.0, 3.0),
    ] {
        let clamped = x.clamp(lo, hi);
        assert_eq!(
            clamped as i64,
            pin_int(pins, key),
            "clampVal {x} [{lo}, {hi}]"
        );
    }
    for key in ["extrusionHead_1000_50", "centripetalAcc_3_5"] {
        assert!(!pin(pins, key).is_empty(), "golden pin {key} must exist");
    }
}

/// `SlicerExport`/`SlicerSpline`/`SlicerAdaptive` (CLAIM-295) ↔ the real `.vir`
/// container writers (vir_container.rs), `VectraIrQuinticSplinePacket::
/// eval_position` (vectra_ir.rs) and the bead-width/layer-height clamps. Both
/// container layouts are exercised end-to-end through the real writers and
/// re-opened with the real readers. The indexed format uses the variable-length
/// VPB3 codec (post `1955fe2`), so the exact total size is data-dependent; the
/// bridge pins the structural constants and the fixed overhead
/// (`24 + L·32 + N·(16+27) + 8` for `N` nonempty layers) plus bounds checks
/// (≥ VPB3 minimum, ≤ VPB1 equivalent), while the stream format pins its exact
/// total size (`64 + P·128 + L·64`).
fn export_spline_adaptive_pins(pins: &BTreeMap<String, String>) {
    assert_eq!(
        VIR_HEADER_SIZE as i64,
        pin_int(pins, "virIndexedHeaderSize"),
        "indexed .vir header size"
    );
    assert_eq!(
        VIR_LAYER_ENTRY_SIZE as i64,
        pin_int(pins, "virIndexedLayerEntrySize"),
        "indexed .vir layer entry size"
    );
    assert_eq!(
        VIR_PACKET_PAYLOAD_SIZE as i64,
        pin_int(pins, "virPacketPayloadSize"),
        "raw packet payload size (VPB3 compresses below this)"
    );
    assert_eq!(
        VIR_PACKET_BLOCK_HEADER_SIZE as i64,
        pin_int(pins, "virPacketBlockHeaderSize"),
        "VPB3 block header size"
    );
    assert_eq!(
        VIR_VPB3_WORD_COUNT as i64,
        pin_int(pins, "virVpb3WordCount"),
        "VPB3 word count per packet"
    );
    assert_eq!(
        (VIR_PACKET_BLOCK_HEADER_SIZE + VIR_VPB3_WORD_COUNT) as i64,
        pin_int(pins, "vpb3BlockOverhead"),
        "VPB3 per-block fixed overhead (header + word-mode bytes)"
    );
    assert_eq!(
        VIR_FOOTER_SIZE as i64,
        pin_int(pins, "virFooterSize"),
        "indexed .vir footer size"
    );

    let spline = |x: [f32; 6]| {
        let mut p = VectraIrQuinticSplinePacket {
            poly_x: x,
            poly_y: [0.0; 6],
            poly_z: [0.0; 6],
            area_poly: [0.0; 4],
            duration_ticks: 1,
            target_extruder_mm: 0.0,
            target_hotend_temp_c: 0.0,
            part_fan_pwm: 0,
            reserved_pad: 0,
            feedforward_flags: FeedforwardEventFlags(0),
            crc32c: 0,
        };
        p.seal();
        p
    };

    // Indexed container end-to-end (VPB3): 2 nonempty layers / 3 packets.
    // VPB3 is variable-length, so pin the fixed overhead and bounds instead of
    // an exact total size.
    let mut writer = VirWriter::new();
    writer.push_layer(
        200_000,
        500_000,
        &[spline([3.0, 1.0, 4.0, 1.0, 5.0, 9.0]), spline([0.0; 6])],
    );
    writer.push_layer(400_000, 1_000_000, &[spline([0.0; 6])]);
    let indexed = writer.finish();

    // Fixed VPB3 overhead: header + 2 layer entries + 2 blocks × (16+27) + footer.
    let vpb3_overhead = VIR_HEADER_SIZE
        + 2 * VIR_LAYER_ENTRY_SIZE
        + 2 * (VIR_PACKET_BLOCK_HEADER_SIZE + VIR_VPB3_WORD_COUNT)
        + VIR_FOOTER_SIZE;
    assert_eq!(
        vpb3_overhead as i64,
        pin_int(pins, "containerSizeIndexedOverhead_2_2"),
        "VPB3 fixed overhead matches Lean"
    );
    // Minimum: overhead + 2 blocks × 26 words × 4 bytes (all CONST_WORD).
    let vpb3_min = vpb3_overhead + 2 * 26 * 4;
    // VPB1-equivalent upper bound: raw 108-byte payloads + 16-byte block headers.
    let vpb1_equivalent = VIR_HEADER_SIZE
        + 2 * VIR_LAYER_ENTRY_SIZE
        + 3 * VIR_PACKET_PAYLOAD_SIZE
        + 2 * VIR_PACKET_BLOCK_HEADER_SIZE
        + VIR_FOOTER_SIZE;
    assert_eq!(
        vpb1_equivalent as i64,
        pin_int(pins, "containerSizeIndexedVpb1Equivalent_2_3_2"),
        "VPB1-equivalent upper bound matches Lean"
    );
    assert!(
        indexed.len() >= vpb3_min,
        "indexed .vir size {} below VPB3 minimum {}",
        indexed.len(),
        vpb3_min
    );
    assert!(
        indexed.len() <= vpb1_equivalent,
        "indexed .vir size {} exceeds VPB1-equivalent bound {} — VPB3 compression regressed",
        indexed.len(),
        vpb1_equivalent
    );

    let reader = VirReader::open(&indexed).expect("indexed .vir container must open");
    assert_eq!(reader.layer_count(), 2);
    assert_eq!(reader.packet_count(), 3);
    assert!(reader.verify());

    // Stream container end-to-end: 2 layers / 3 packets → 576 B, layer index
    // table at 64 + 3·128 = 448.
    let mut stream = VirStreamContainerWriter::new();
    let mut pkts = Vec::new();
    for seg in 0..3u32 {
        let mut p = VirSegmentPacket128 {
            segment_id: seg,
            ..Default::default()
        };
        p.seal();
        pkts.push(p);
    }
    stream.push_layer(0.2, 0.2, 15.0, 2.5, [0.0, 0.0, 220.0, 220.0], &pkts[..2]);
    stream.push_layer(0.4, 0.4, 30.0, 5.0, [0.0, 0.0, 220.0, 220.0], &pkts[2..]);
    let streamed = stream.finish();
    assert_eq!(
        streamed.len(),
        pin_int(pins, "containerSizeStream_2_3") as usize,
        "stream .vir total size"
    );
    let sreader =
        VirStreamContainerReader::open(&streamed).expect("stream .vir container must open");
    assert_eq!(sreader.layer_count(), 2);
    assert_eq!(sreader.total_segment_count(), 3);
    assert_eq!(
        sreader.header().layer_index_offset,
        pin_int(pins, "layerIndexOffsetStream_3") as u64,
        "stream .vir layer index offset"
    );

    // Quintic Horner: c0..c5 = 3,1,4,1,5,9 → p(0)=3, p(1)=23, p(2)=397.
    let q = spline([3.0, 1.0, 4.0, 1.0, 5.0, 9.0]);
    assert_eq!(
        q.eval_position(0.0)[0] as i64,
        pin_int(pins, "quinticEval_3_1_4_1_5_9_u0"),
        "quintic p(0) = c0"
    );
    assert_eq!(
        q.eval_position(1.0)[0] as i64,
        pin_int(pins, "quinticEval_3_1_4_1_5_9_u1"),
        "quintic p(1) = Σ cᵢ"
    );
    assert_eq!(
        q.eval_position(2.0)[0] as i64,
        pin_int(pins, "quinticEval_3_1_4_1_5_9_u2"),
        "quintic Horner at u=2"
    );

    // Bead width = area/height clamped to [50, 2500] (µm-scaled mirror of the
    // flatten.rs production expression `(area / h).clamp(0.05, 2.5)` mm).
    for (key, area) in [
        ("beadWidth_84000_228", 84000.0f64),
        ("beadWidth_100000_228", 100000.0),
        ("beadWidth_1000000_228", 1000000.0),
        ("beadWidth_1000_228", 1000.0),
    ] {
        let w = (area / 228.0).clamp(50.0, 2500.0) as i64;
        assert_eq!(
            w,
            pin_int(pins, key),
            "beadWidth {area}/228 clamp [50, 2500]"
        );
    }

    // Adaptive layer-height clamp into [50, 2500].
    for (key, h) in [
        ("clampHeight_50_2500_368", 368i64),
        ("clampHeight_50_2500_10", 10),
        ("clampHeight_50_2500_5000", 5000),
    ] {
        assert_eq!(
            h.clamp(50, 2500),
            pin_int(pins, key),
            "clampHeight {h} [50, 2500]"
        );
    }
}

/// `SlicerGcode` (CLAIM-296) ↔ the real `vectra_layer_viz::model::load_gcode`
/// parser. Survey finding: no `.gcode` writer exists in the workspace — the
/// parser is the only counterpart (layers are created on Z change; the
/// `;LAYER_CHANGE`/`;Z:` marker lines are ignored by the parser itself; E
/// values are not retained in `Seg`). The Lean predicates are well-formedness
/// invariants the parser does not enforce; the bridge runs the real parser on
/// a generated well-formed program and checks its output satisfies them.
fn gcode_parser_invariant_pins(pins: &BTreeMap<String, String>) {
    fn z_strictly_increasing(zs: &[i64]) -> bool {
        zs.windows(2).all(|w| w[0] < w[1])
    }
    fn e_non_decreasing(es: &[i64]) -> bool {
        es.windows(2).all(|w| w[0] <= w[1])
    }

    // Well-formed program: 3 layers z = 0.2/0.4/0.6 mm, 4 G1 moves per layer
    // with cumulative absolute E (+0.05 mm per move ⇒ non-decreasing).
    let mut prog = String::from("G90\nM82\nG28\n;TYPE:External perimeter\n");
    let mut e = 0.0f32;
    let mut es_um = Vec::new();
    for layer in 0..3u32 {
        let z = (layer as f32 + 1.0) * 0.2;
        prog.push_str(&format!(";LAYER_CHANGE\n;Z:{z}\nG1 Z{z} F1500\n"));
        let pts = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
            [0.0, 0.0],
        ];
        for w in pts.windows(2) {
            e += 0.05;
            es_um.push((e * 1000.0).round() as i64);
            prog.push_str(&format!(
                "G1 X{:.2} Y{:.2} E{:.3} F1500\n",
                w[1][0], w[1][1], e
            ));
        }
    }

    // Lean pins on the same integer-scaled sequences.
    assert!(
        e_non_decreasing(&es_um),
        "generator must produce non-decreasing E"
    );
    assert_eq!(
        e_non_decreasing(&es_um),
        pin_bool(pins, "gcode_e_pin_bridge"),
        "E monotonicity invariant on the bridge program"
    );
    assert_eq!(
        e_non_decreasing(&[12, 5]),
        pin_bool(pins, "gcode_e_pin_decreasing"),
        "decreasing E is rejected by both sides"
    );

    // Real parser call — layer count parity (the `filterMap_lineZ_count`
    // analog: marker count in the text == parsed layers).
    let marker_count = prog.lines().filter(|l| l.trim() == ";LAYER_CHANGE").count();
    let m = load_gcode("bridge.gcode", prog.as_bytes()).expect("well-formed program must parse");
    assert_eq!(m.layers.len(), 3, "3 Z-changes => 3 layers");
    assert_eq!(
        marker_count,
        m.layers.len(),
        ";LAYER_CHANGE count == parsed layers"
    );

    // Parsed Z sequence (µm) matches the Lean pin and the invariant holds.
    let zs_um: Vec<i64> = m
        .layers
        .iter()
        .map(|l| (l.z * 1000.0).round() as i64)
        .collect();
    assert_eq!(zs_um, vec![200, 400, 600], "parsed layer Z marks (µm)");
    assert_eq!(
        z_strictly_increasing(&zs_um),
        pin_bool(pins, "gcode_z_pin_cube"),
        "Z monotonicity invariant on the parsed layers"
    );

    // Malformed program (duplicate Z): Lean flags it; the real parser silently
    // merges the duplicate into 2 layers — documented tolerance, consistent.
    // Layers open only on extruding moves (CLAIM-985 Z-hop rule), so each Z
    // stop carries extrusion; the duplicate Z still merges (CLAIM-1095).
    let dup_prog = "G90\nM82\n;LAYER_CHANGE\n;Z:0.2\nG1 Z0.2 F1500\nG1 X10 Y10 E0.5 F1500\nG1 X20 Y10 E1.0 F1500\n;LAYER_CHANGE\n;Z:0.4\nG1 Z0.4 F1500\nG1 X30 Y10 E1.5 F1500\nG1 X40 Y10 E2.0 F1500\n;LAYER_CHANGE\n;Z:0.4\nG1 Z0.4 F1500\nG1 X50 Y10 E2.5 F1500\nG1 X60 Y10 E3.0 F1500\n";
    let dup = load_gcode("dup.gcode", dup_prog.as_bytes()).expect("duplicate-Z program must parse");
    assert_eq!(
        dup.layers.len(),
        2,
        "parser merges duplicate-Z layers (tolerance)"
    );
    assert_eq!(
        z_strictly_increasing(&[200, 400, 400]),
        pin_bool(pins, "gcode_z_pin_dup"),
        "Lean flags duplicate-Z malformed; parser merges"
    );
}

/// `SlicerAdhesion` (CLAIM-297) ↔ the real `AdhesionPass::generate_skirt` /
/// `generate_brim` (adhesion.rs) and `print_order_rank` (pipeline.rs).
/// Conventions resolved: skirt loop `i` sits at `D + 0.5·W + i·W` (Lean
/// `skirtOffset (D+0.5·W) W i` — exact match), brim loop `i`'s centerline at
/// `(i + 0.5)·W` (Lean `brimOffset W (W/2) i` — half-width restatement).
/// Per-loop bbox expansion of the offset polygon equals the offset. The test
/// config zeroes `mouse_ear_radius_mm`: with the AD5M default (r = 4 mm) the
/// corner deflection swallows the entire corner region of a 100×100 rect and
/// reshapes the loops; zeroing the radius isolates the pure offset convention
/// (the ear logic itself is `CoolingFinPass` territory, not adhesion geometry).
fn adhesion_offset_pins(pins: &BTreeMap<String, String>) {
    let pass = AdhesionPass::new(AdhesionConfig {
        skirt_loops: 3,
        skirt_distance_mm: 4.0,
        brim_loops: 3,
        mouse_ear_radius_mm: 0.0,
        ..Default::default()
    });
    let square = rect(0.0, 0.0, 100.0, 100.0);

    // Skirt: loop i at D + 0.5·W + i·W = 4.21 / 4.63 / 5.05 mm.
    let skirt = pass.generate_skirt(std::slice::from_ref(&square), 0.2, 0.2, 0.42);
    assert_eq!(skirt.len(), 3, "skirt_loops = 3");
    let expected_skirt_um = [
        pin_int(pins, "skirtOffset_4210_420_0"),
        pin_int(pins, "skirtOffset_4210_420_1"),
        pin_int(pins, "skirtOffset_4210_420_2"),
    ];
    for (i, bead) in skirt.iter().enumerate() {
        assert_eq!(bead.role_tag, "Adhesion::Skirt");
        let xmin = vectra_cli::materialize_bead_vertices(bead)
            .iter()
            .map(|v| v.x)
            .fold(f64::INFINITY, f64::min);
        assert_eq!(
            (-xmin * 1000.0).round() as i64,
            expected_skirt_um[i],
            "skirt loop {i} offset (µm)"
        );
    }

    // Brim: loop i centerline at (i + 0.5)·W = 0.21 / 0.63 / 1.05 mm.
    let brim = pass.generate_brim(std::slice::from_ref(&square), 0.2, 0.2, 0.42);
    assert_eq!(brim.len(), 3, "brim_loops = 3");
    let expected_brim_um = [
        pin_int(pins, "brimOffset_420_210_0"),
        pin_int(pins, "brimOffset_420_210_1"),
        pin_int(pins, "brimOffset_420_210_2"),
    ];
    for (i, bead) in brim.iter().enumerate() {
        let xmin = vectra_cli::materialize_bead_vertices(bead)
            .iter()
            .map(|v| v.x)
            .fold(f64::INFINITY, f64::min);
        assert_eq!(
            (-xmin * 1000.0).round() as i64,
            expected_brim_um[i],
            "brim loop {i} centerline offset (µm)"
        );
    }

    // Print-order phases: real print_order_rank matches adhesionPhase.
    assert_eq!(
        print_order_rank("Adhesion::Skirt") as i64,
        pin_int(pins, "adhesionPhase_skirt")
    );
    assert_eq!(
        print_order_rank("Raft::Base") as i64,
        pin_int(pins, "adhesionPhase_raft")
    );
    assert_eq!(
        print_order_rank("Adhesion::Brim") as i64,
        pin_int(pins, "adhesionPhase_brim")
    );
    assert_eq!(
        print_order_rank("Perimeter::OuterWall") as i64,
        pin_int(pins, "adhesionPhase_part")
    );
}

/// `SlicerAdhesion` raft (CLAIM-302) ↔ the real `AdhesionPass::generate_raft`
/// (adhesion.rs:347): 3-tier serpentine lattice over the margin-expanded bbox —
/// Base (along X, 800/300 µm, spacing 2500), Interface (along Y, 500/250,
/// spacing 1000), Surface (along X, 400/200, spacing 380) — INCLUSIVE upper
/// bound (`c ≤ max`, unlike ironing's strict `<`), z stack 300/550/750 µm,
/// model offset 750 µm + air gap. Closes the CLAIM-297 "membership-only raft
/// model" gap: the Lean §3 restatement now matches the real generator exactly.
fn raft_pins(pins: &BTreeMap<String, String>) {
    let pass = AdhesionPass::new(AdhesionConfig {
        ..Default::default() // raft_margin_mm 5.0, raft_air_gap_mm 0.15
    });
    let square = rect(0.0, 0.0, 10.0, 10.0);
    let (beads, model_offset) = pass.generate_raft(std::slice::from_ref(&square), 0.0);

    // Tier counts (µm pins / lattice arithmetic: 8 / 20 / 53).
    let count_tag = |tag: &str| beads.iter().filter(|b| b.role_tag == tag).count();
    assert_eq!(
        count_tag("Raft::Base"),
        pin_int(pins, "raftBaseCount") as usize,
        "base tier line count"
    );
    assert_eq!(
        count_tag("Raft::Interface"),
        pin_int(pins, "raftIfaceCount") as usize,
        "interface tier line count"
    );
    assert_eq!(
        count_tag("Raft::Surface"),
        pin_int(pins, "raftSurfCount") as usize,
        "surface tier line count"
    );

    // Per-tier z, width, height (µm pins / 1000 → mm, 1e-9).
    let um = |key: &str| pin_int(pins, key) as f64 / 1000.0;
    for (tag, zk, wk, hk) in [
        ("Raft::Base", "raftZBase", "raftBaseW", "raftBaseH"),
        ("Raft::Interface", "raftZIface", "raftIfaceW", "raftIfaceH"),
        ("Raft::Surface", "raftZSurf", "raftSurfW", "raftSurfH"),
    ] {
        let tier: Vec<_> = beads.iter().filter(|b| b.role_tag == tag).collect();
        assert!(!tier.is_empty());
        for b in &tier {
            let vertices = vectra_cli::materialize_bead_vertices(b);
            for v in &vertices {
                assert!((v.z - um(zk)).abs() < 1e-9, "{tag} z {} vs {}", v.z, um(zk));
                assert!((v.width_mm - um(wk)).abs() < 1e-9, "{tag} width");
                assert!((v.height_mm - um(hk)).abs() < 1e-9, "{tag} height");
            }
        }
    }

    // Serpentine: base line 0 runs min→max (+x), line 1 max→min (−x).
    let base: Vec<_> = beads
        .iter()
        .filter(|b| b.role_tag == "Raft::Base")
        .collect();
    let base0v = vectra_cli::materialize_bead_vertices(base[0]);
    let base1v = vectra_cli::materialize_bead_vertices(base[1]);
    assert!(base0v[0].x < base0v[1].x, "base line 0 +x");
    assert!(base1v[0].x > base1v[1].x, "base line 1 −x");
    assert_eq!(pin_int(pins, "raftSerp0"), 1);
    assert_eq!(pin_int(pins, "raftSerp1"), -1);

    // Last counted line positions (inclusive bound: line 7 at 12900 µm; the
    // next would be 15400 > 15000).
    let base7v = vectra_cli::materialize_bead_vertices(base[7]);
    assert_eq!(
        (base7v[0].y * 1000.0).round() as i64,
        pin_int(pins, "raftBaseLast"),
        "base last line y (µm)"
    );
    let iface: Vec<_> = beads
        .iter()
        .filter(|b| b.role_tag == "Raft::Interface")
        .collect();
    let iface19v = vectra_cli::materialize_bead_vertices(iface[19]);
    assert_eq!(
        (iface19v[0].x * 1000.0).round() as i64,
        pin_int(pins, "raftIfaceLast"),
        "interface last line x (µm)"
    );
    let surf: Vec<_> = beads
        .iter()
        .filter(|b| b.role_tag == "Raft::Surface")
        .collect();
    let surf52v = vectra_cli::materialize_bead_vertices(surf[52]);
    assert_eq!(
        (surf52v[0].y * 1000.0).round() as i64,
        pin_int(pins, "raftSurfLast"),
        "surface last line y (µm)"
    );

    // Model z-offset: 750 µm stack + 150 µm air gap = 900 µm.
    assert!(
        (model_offset - um("raftModelOffset")).abs() < 1e-9,
        "model z offset {model_offset} vs {}",
        um("raftModelOffset")
    );

    // Empty contours: no beads, zero offset (adhesion.rs early return).
    let (empty, empty_offset) = pass.generate_raft(&[], 0.0);
    assert!(empty.is_empty() && empty_offset == 0.0, "empty contour set");
}

/// `SlicerAdhesion` §5 mouse-ear deflection (CLAIM-303) ↔ the real
/// `AdhesionPass::generate_brim` (adhesion.rs:252) + `collect_mouse_ear_centers`
/// (adhesion.rs:180): sharp convex corner = `cross > 0.05 ∧ dot < 0.35` on unit
/// edges, center at `corner + (r + neck_gap)·bisector` with `r = 4.0` and
/// `neck_gap = 0.15` hardcoded from `CoolingFinPass::ad5m_default()`; a brim
/// vertex with `d² < r²` (STRICT — boundary untouched) is moved radially to
/// `r + offset` from the ear center. Two documented quirks asserted here:
/// (1) the deflection can land the vertex INSIDE the part footprint (the
/// inside-part cull runs BEFORE deflection), and (2) the ear radius comes from
/// `CoolingFinPass::ad5m_default()` while the deflection target radius comes
/// from `AdhesionConfig.mouse_ear_radius_mm` — dual sources that happen to
/// agree at the default 4.0 mm.
/// Bridge-scan chord lattice (CLAIM-304): Lean `chordSampleStep` /
/// `chordNumSamples` / `chordDs` (SlicerBridging) ↔ the f64 formulas in
/// `bridging.rs::collect_bridge_spans_indexed`. The design-doc Q5 fallback
/// doubles the base step `((spacing_mm * 0.5).max(0.10))`, the lattice count
/// floors `chord_len / step` with a 2-sample floor, and the realized pitch is
/// `chord_len / num_samples` (Lean floors to milli-mm; f64 truncation agrees).
fn bridging_lattice_pins(pins: &BTreeMap<String, String>) {
    // Effective step: base step doubled, 0.20 mm floor (milli-mm on the Lean side).
    let effective_step = |spacing_mm: f64| (spacing_mm * 0.5).max(0.10) * 2.0;
    assert_eq!(
        pin_int(pins, "chordSampleStep_420"),
        420,
        "spacing 0.42 mm → step 0.42 mm"
    );
    assert_eq!(
        pin_int(pins, "chordSampleStep_100"),
        200,
        "0.10 mm floor doubled → 0.20 mm"
    );
    assert_eq!((effective_step(0.42) * 1000.0).round() as i64, 420);
    assert_eq!((effective_step(0.1) * 1000.0).round() as i64, 200);

    // Lattice count: floor(chord_len / step), at least 2 samples.
    let num_samples = |chord_len_mm: f64, spacing_mm: f64| {
        (chord_len_mm / effective_step(spacing_mm)).max(2.0) as i64
    };
    assert_eq!(pin_int(pins, "chordNumSamples_10000_420"), 23);
    assert_eq!(
        pin_int(pins, "chordNumSamples_840_420"),
        2,
        "exact 2-step chord"
    );
    assert_eq!(
        pin_int(pins, "chordNumSamples_100_420"),
        2,
        "2-sample floor"
    );
    assert_eq!(num_samples(10.0, 0.42), 23);
    assert_eq!(num_samples(0.84, 0.42), 2);
    assert_eq!(num_samples(0.1, 0.42), 2);

    // Realized pitch ds = chord_len / num_samples.
    assert_eq!(pin_int(pins, "chordDs_10000_420"), 434);
    assert_eq!(
        (10.0 / 23.0 * 1000.0) as i64,
        434,
        "f64 truncation matches the Int floor"
    );

    // CLAIM-309: angle-0 sorted-crossing parity scan. The Rust fast path
    // (`ContourParityIndex::sorted_crossings_at_y` + the pointer walk in
    // `collect_bridge_spans_inner`) mirrors the Lean `parityGt` / `walkLe`
    // model: inside(s) = parity of #{crossings > s}; on the ascending list the
    // walk consumes exactly the elements <= s, so (m - ptr) % 2 is that
    // parity. Stitch: same counts on the same lists.
    assert_eq!(
        pin_bool(pins, "parityGt_514_s0"),
        true,
        "3 crossings right of 0 -> odd -> inside"
    );
    assert_eq!(
        pin_bool(pins, "parityGt_514_s2"),
        false,
        "2 crossings right of 2 -> even -> outside"
    );
    assert_eq!(
        pin_bool(pins, "parityGt_sorted_eq_unsorted"),
        true,
        "parity is order-invariant (sort soundness)"
    );
    assert_eq!(
        pin_int(pins, "walkLe_1357_s4"),
        2,
        "walk consumes 1,3 (<= 4)"
    );
    assert_eq!(pin_int(pins, "walkLe_1357_s0"), 0, "walk consumes nothing");
    assert_eq!(pin_int(pins, "walkLe_empty_s9"), 0, "empty crossing list");
    assert_eq!(
        pin_bool(pins, "walkParity_1357_s5"),
        true,
        "(4 - 3) % 2 == 1: the Rust (m - ptr) % 2 decision"
    );
    // Rust-side mirror of the walk on the same lists.
    let walk_le = |xs: &[i64], s: i64| -> usize { xs.iter().take_while(|&&x| x <= s).count() };
    assert_eq!(walk_le(&[1, 3, 5, 7], 4), 2);
    assert_eq!(walk_le(&[1, 3, 5, 7], 0), 0);
    assert_eq!(walk_le(&[], 9), 0);
    assert_eq!((4usize - walk_le(&[1, 3, 5, 7], 5)) % 2, 1);
}

/// `argminFold`/`stitchDistSq` (SlicerStitch, CLAIM-310) ↔ the
/// `best_candidate` first-strict-min update in
/// `mesh_slicer.rs::stitch_segments_inner`. The Rust mirror is the same LEFT
/// fold on the same candidate lists: replace only on a strictly smaller
/// distSq (earlier candidates win ties), which is exactly the fold the Lean
/// `argmin_zero_is_final` theorem proves cannot be beaten once a
/// zero-distance candidate is seen — the license for the Rust early exit.
fn stitch_argmin_pins(pins: &BTreeMap<String, String>) {
    // Candidates are (endpoint_idx, distSq) pairs, mirroring the Lean
    // `Nat × Int` stream.
    let argmin = |best: (usize, i64), xs: &[(usize, i64)]| -> (usize, i64) {
        xs.iter().fold(best, |b, &x| if x.1 < b.1 { x } else { b })
    };

    // First-strict-min selection: (2,1) beats (5,4); (7,3) wins as seed.
    assert_eq!(
        argmin((9, 9), &[(7, 3), (2, 1), (5, 4)]),
        (2, 1),
        "strict min over the candidate stream"
    );
    // Zero-distance candidate wins and is final (the early-exit case).
    assert_eq!(
        argmin((9, 9), &[(7, 1), (2, 0), (5, 4)]),
        (2, 0),
        "distSq 0 cannot be beaten"
    );
    assert_eq!(
        argmin((9, 9), &[(2, 0), (5, 4), (1, 0)]),
        (2, 0),
        "earlier zero wins ties (strict < update)"
    );
    // Empty candidate stream: seed survives.
    assert_eq!(argmin((3, 2), &[]), (3, 2), "no candidates -> seed");
    // Tie: earlier candidate wins (strict <, not <=).
    assert_eq!(argmin((9, 9), &[(7, 3), (2, 3)]), (7, 3), "tie -> earlier");

    // distSq pins (µm² discipline).
    assert_eq!(pin_int(pins, "argminBest_idx_543"), 2);
    assert_eq!(pin_int(pins, "argminBest_dist_543"), 1);
    assert_eq!(pin_int(pins, "argminZero_idx_7102454"), 2);
    assert_eq!(pin_int(pins, "argminZero_dist_7102454"), 0);
    assert_eq!(pin_int(pins, "argminEmpty_idx"), 3);
    assert_eq!(pin_int(pins, "argminEmpty_dist"), 2);
    assert_eq!(
        pin_int(pins, "argminTie_idx_73_23"),
        7,
        "tie -> earlier wins"
    );
    assert_eq!(pin_int(pins, "argminTie_dist_73_23"), 3);
    assert_eq!(pin_int(pins, "stitchDistSq_3_4"), 25);
    assert_eq!(pin_int(pins, "stitchDistSq_0_0"), 0);
    assert!(pin_bool(pins, "stitchDistSq_neg3_4_nonneg"), "distSq >= 0");
}

/// `bandOf`/`parityGt`/`walkLe` (SlicerBridging, CLAIM-311) ↔ the
/// `ScanlineCrossingIndex` c-band registration + chord-direction pointer walk
/// in `bridging.rs`. The Lean band-superset lemma (`toggle_band_covered`)
/// guarantees the per-scanline crossing list is complete; the walk is the
/// same strict-greater parity the CLAIM-309 mirror computes, here on the
/// s-parameterized crossing list of a general-angle scanline.
fn general_angle_band_pins(pins: &BTreeMap<String, String>) {
    // Band model: bandOf y = (y - minY) / h (floor on non-negatives).
    let band_of = |min_y: i64, h: i64, y: i64| (y - min_y) / h;
    assert_eq!(pin_int(pins, "bandOf_0_10_15"), 1);
    assert_eq!(pin_int(pins, "bandOf_0_10_3"), 0);
    assert_eq!(pin_int(pins, "bandOf_0_10_26"), 2);
    assert_eq!(pin_int(pins, "bandOf_5_7_40"), 5, "nonzero anchor");
    // Superset lemma concretely: scanline 15's band lies inside [band(3), band(26)].
    assert_eq!(pin_bool(pins, "bandCovered_3_15_26"), true);
    assert!(
        band_of(0, 10, 3) <= band_of(0, 10, 15) && band_of(0, 10, 15) <= band_of(0, 10, 26),
        "Rust band arithmetic reproduces the Lean containment"
    );

    // Chord-direction parity walk on the s-parameterized crossing list
    // [1, 4, 9]: inside at s=0 (3 crossings right), inside at s=4 (1 right),
    // outside at s=9 (0 right). The Rust `(m - ptr) % 2 == 1` decision.
    assert_eq!(pin_bool(pins, "chordParity_149_s0"), true);
    assert_eq!(pin_bool(pins, "chordParity_149_s4"), true);
    assert_eq!(pin_bool(pins, "chordParity_149_s9"), false);
    assert_eq!(pin_int(pins, "chordWalk_149_s4"), 2, "walk consumes 1, 4");
    assert_eq!(pin_bool(pins, "chordWalkParity_149_s0"), true);
    // Rust-side mirror of the same walk on the same list.
    let xs = [1_i64, 4, 9];
    let walk_le = |s: i64| xs.iter().take_while(|&&x| x <= s).count();
    assert_eq!((xs.len() - walk_le(0)) % 2, 1);
    assert_eq!((xs.len() - walk_le(4)) % 2, 1);
    assert_eq!((xs.len() - walk_le(9)) % 2, 0);
}

fn mouse_ear_pins(pins: &BTreeMap<String, String>) {
    // Lean-side milli-threshold pins (earCorner / earDeflects / deflectPt /
    // earBisectorSum from contract_pins.golden.txt).
    assert!(
        pin_bool(pins, "earCorner_1000_0"),
        "90° turn is an ear corner"
    );
    assert!(!pin_bool(pins, "earCorner_40_0"), "cross below threshold");
    assert!(!pin_bool(pins, "earCorner_1000_400"), "dot above threshold");
    assert!(!pin_bool(pins, "earCorner_0_neg500"), "reflex turn");
    assert!(
        pin_bool(pins, "earCorner_51_349"),
        "just inside both thresholds"
    );
    assert!(
        pin_bool(pins, "earDeflects_1484_1600"),
        "3.852² < 4² deflects"
    );
    assert!(
        !pin_bool(pins, "earDeflects_1600_1600"),
        "exact boundary: strict <"
    );
    assert!(!pin_bool(pins, "earDeflects_1601_1600"));
    assert!(pin_bool(pins, "earDeflects_7089_10000"));
    assert_eq!(pin(pins, "deflect_345"), "(6, 8)", "3-4-5 → radius 10");
    assert_eq!(pin(pins, "earBisector_90"), "(-1, -1)", "90° bisector sum");

    // Real Rust side: 10×10 mm square, default 4.0 mm ears, 3 brim loops of
    // width 0.42 → offsets 0.21 / 0.63 / 1.05.
    let pass = AdhesionPass::new(AdhesionConfig {
        brim_loops: 3,
        mouse_ear_radius_mm: 4.0,
        ..Default::default()
    });
    let square = rect(0.0, 0.0, 10.0, 10.0);
    let brim = pass.generate_brim(std::slice::from_ref(&square), 0.2, 0.2, 0.42);
    assert_eq!(brim.len(), 3, "brim_loops = 3");

    // Ear centers: corner + 4.15·(±1/√2, ±1/√2) outward diagonal (collector is
    // private, so derive the expected centers here). k = 4.15/√2.
    let k = 4.15 / std::f64::consts::SQRT_2;
    let ear_centers = [
        [-k, -k],       // (0, 0) corner
        [10.0 + k, -k], // (10, 0)
        [10.0 + k, 10.0 + k],
        [-k, 10.0 + k],
    ];

    let width = 0.42f64;
    for (loop_idx, bead) in brim.iter().enumerate() {
        let offset = (loop_idx as f64 + 0.5) * width;
        let outward_r = 4.0 + offset;
        // Miter join on right angles: 4 corner vertices + closing repeat.
        assert_eq!(bead.vertices.len(), 5, "loop {loop_idx} vertex count");
        assert_eq!(bead.role_tag, "Adhesion::Brim");

        let vertices = vectra_cli::materialize_bead_vertices(bead);
        for v in &vertices[0..4] {
            // Every corner vertex sits inside exactly one ear circle and was
            // deflected radially to exactly `outward_r` from that center.
            let near = ear_centers
                .iter()
                .copied()
                .min_by(|a, b| {
                    let da = (v.x - a[0]).powi(2) + (v.y - a[1]).powi(2);
                    let db = (v.x - b[0]).powi(2) + (v.y - b[1]).powi(2);
                    da.partial_cmp(&db).unwrap()
                })
                .unwrap();
            let dr = ((v.x - near[0]).powi(2) + (v.y - near[1]).powi(2)).sqrt();
            assert!(
                (dr - outward_r).abs() < 1e-9,
                "loop {loop_idx} vertex ({}, {}) at radius {dr} vs {outward_r}",
                v.x,
                v.y
            );
            // Deflection direction is collinear with the corner diagonal
            // (|dx| == |dy| for the axis-aligned square's corners; the SIGN
            // differs per corner — e.g. the (10,0) corner deflects along
            // (−1,+1)/√2).
            assert!(
                ((v.x - near[0]).abs() - (v.y - near[1]).abs()).abs() < 1e-9,
                "loop {loop_idx} deflection not on the corner diagonal"
            );
        }
    }

    // DOCUMENTED QUIRK (CLAIM-297/303): the loop-0 (0,0)-corner vertex starts at
    // (−0.21, −0.21), d = 3.852 < 4 → deflected to radius 4.21 → lands at
    // (+0.0428, +0.0428), i.e. INSIDE the part footprint [0,10]² — the
    // inside-part cull runs BEFORE deflection, so the deflected vertex is kept.
    let brim0v = vectra_cli::materialize_bead_vertices(&brim[0]);
    let v00 = &brim0v[0];
    assert!(
        v00.x > 0.0 && v00.y > 0.0,
        "quirk: deflected into footprint"
    );
    assert!((v00.x - 0.0428).abs() < 1e-3, "loop-0 corner at {}", v00.x);
    // Loop 2 (offset 1.05): d = (2.9341 − 1.05)·√2 ≈ 2.664 < 4 → radius 5.05 →
    // (+0.6368, +0.6368), also inside the footprint. Boundary stays strict:
    // a vertex exactly ON r would be untouched (earDeflects_1600_1600 = false).
    let brim2v = vectra_cli::materialize_bead_vertices(&brim[2]);
    let v20 = &brim2v[0];
    assert!((v20.x - 0.6368).abs() < 1e-3, "loop-2 corner at {}", v20.x);
}

/// `SlicerVariableWidth` (CLAIM-298) ↔ the real `VariableWidthWallPass` seams
/// (variable_width.rs): `is_thin_region` (regime `[2·w_min, 2·w_max]`),
/// `residual_gap_width` (`Some(T − 2·w_nom)` iff in `[w_min, w_max]`), the
/// FULL `modulate_bead_widths` call (gate + scaling + clamp together), and
/// the clamp envelope with the real pass fields. A slot contour of width `S`
/// puts the bead vertex at min-distance `S/2` from the walls
/// (`compute_local_thickness` = min distance to any edge), so the modulated
/// width is `(S/4).clamp(w_min, w_max)` when thin — the Lean `modulate`.
fn variable_width_pins(pins: &BTreeMap<String, String>) {
    let pass = VariableWidthWallPass::new_default();

    // Thin-region gate: regime [2·0.25, 2·0.65] = [0.5, 1.3] mm.
    for (key, t_mm) in [
        ("thinRegion_250_650_500", 0.5f64),
        ("thinRegion_250_650_499", 0.499),
        ("thinRegion_250_650_1300", 1.3),
        ("thinRegion_250_650_1301", 1.301),
        ("thinRegion_250_650_1500", 1.5),
    ] {
        assert_eq!(
            pass.is_thin_region(t_mm),
            pin_bool(pins, key),
            "is_thin_region({t_mm})"
        );
    }

    // Residual gap: Some(T − 2·w_nom) iff the gap lies in [w_min, w_max].
    for (key, t_mm) in [
        ("residualGap_1200", 1.2f64),
        ("residualGap_1000", 1.0),
        ("residualGap_1750", 1.75),
        ("residualGap_1400", 1.4),
    ] {
        let s = match pass.residual_gap_width(t_mm) {
            Some(g) => format!("(some {})", (g * 1000.0).round() as i64),
            None => "none".to_string(),
        };
        assert_eq!(s, pin(pins, key), "residual_gap_width({t_mm})");
    }

    // Full real modulate_bead_widths call: single-vertex bead with an
    // anomalous 999 µm width at the center of a slot of width S mm.
    for (key, slot_mm) in [
        ("variableMod_slot1200", 1.2f64),
        ("variableMod_slot2000", 2.0),
        ("variableMod_slot2400", 2.4),
    ] {
        let contour = rect(0.0, 0.0, slot_mm, 100.0);
        let mut bead = ExtrusionBeadComponent {
            vertices: BeadVertices::Varied(vec![BeadVertex {
                x: slot_mm / 2.0,
                y: 50.0,
                z: 0.2,
                width_mm: 999.0,
                height_mm: 0.2,
            }]),
            is_closed_loop: false,
            role_tag: "VariableWidth::Medial",
        };
        pass.modulate_bead_widths(&mut bead, &contour);
        let mv = vectra_cli::materialize_bead_vertices(&bead);
        assert_eq!(
            (mv[0].width_mm * 1000.0).round() as i64,
            pin_int(pins, key),
            "modulate_bead_widths in a {slot_mm} mm slot"
        );
    }

    // Outside the thin regime (slot 3.0 mm → min_dist 1.5 > 1.3) the pass
    // leaves the anomalous width untouched: the gate is real.
    let contour = rect(0.0, 0.0, 3.0, 100.0);
    let mut bead = ExtrusionBeadComponent {
        vertices: BeadVertices::Varied(vec![BeadVertex {
            x: 1.5,
            y: 50.0,
            z: 0.2,
            width_mm: 999.0,
            height_mm: 0.2,
        }]),
        is_closed_loop: false,
        role_tag: "VariableWidth::Medial",
    };
    pass.modulate_bead_widths(&mut bead, &contour);
    let mv = vectra_cli::materialize_bead_vertices(&bead);
    assert_eq!(mv[0].width_mm, 999.0, "not thin → untouched");
    assert_eq!(
        pass.is_thin_region(1.5),
        pin_bool(pins, "thinRegion_250_650_1500"),
        "gate pin for the untouched case"
    );

    // Clamp envelope with the real pass fields (variable_width.rs:178).
    for (key, desired_um) in [
        ("clampBead_250_650_100", 100.0f64),
        ("clampBead_250_650_800", 800.0),
        ("clampBead_250_650_400", 400.0),
    ] {
        let w = (desired_um / 1000.0).clamp(pass.min_width_mm, pass.max_width_mm);
        assert_eq!(
            (w * 1000.0).round() as i64,
            pin_int(pins, key),
            "clamp envelope at {desired_um} µm"
        );
    }
}

/// SlicerIroning (CLAIM-299) ↔ `ironing.rs`.
///
/// The Lean model was restated to the generator's real conventions: lines at
/// the half-spacing offset `min_c + 0.5·s + i·s` with the strict `c < max_c`
/// loop (the old `i·s` / `ceil(w/s)` model overcounts at half-multiple
/// widths), the terminal-top-layer gate, the serpentine direction toggle, the
/// flow-ratio bead height, and the `apply_time_budget` prefix truncation.
fn ironing_pins(pins: &BTreeMap<String, String>) {
    // 10×10 mm square at (100,100); raster angle 0 → normal = +y, isolating
    // the 1-D lattice (y-coordinates only).
    let contour = PolygonContour2D {
        vertices: vec![
            [100.0, 100.0],
            [110.0, 100.0],
            [110.0, 110.0],
            [100.0, 110.0],
        ],
        signed_area_mm2: 100.0,
    };
    let mut cfg = IroningConfig::new_default();
    cfg.raster_angle_rad = 0.0;
    let pass = IroningPass::new(cfg);
    let beads = pass.generate_ironing_passes(&contour, 10.0, 0.20);

    // Count: 10 mm span at 0.1 mm spacing → 100 lines (ironingCount_10000_100_50).
    assert_eq!(
        beads.len() as i64,
        pin_int(pins, "ironingCount_10000_100_50"),
        "ironing line count on a 10 mm span"
    );
    assert_eq!(beads.len(), 100);

    // Half-offset lattice: line i at y ≈ 100 + (0.5+i)·0.1. The deterministic
    // cos_f32(0)=1.0000036 scale enters twice (normal projection and bead
    // reconstruction), giving ≤ ~0.8 µm absolute error at the far edge — well
    // inside the 2e-3 mm tolerance. Line 0 sits at +0.05 mm, NOT at the
    // region edge: that is the half-spacing offset the old model missed.
    for (i, bead) in beads.iter().enumerate() {
        let expected = 100.0 + (0.5 + i as f64) * 0.1;
        let vertices = vectra_cli::materialize_bead_vertices(bead);
        assert!(
            (vertices[0].y - expected).abs() < 2e-3,
            "line {i} at y={} expected {expected}",
            vertices[0].y
        );
        assert_eq!(vertices[0].z, 10.0, "ironing z is the layer z");
        assert_eq!(vertices[0].width_mm, 0.10, "bead width = spacing");
        assert!(
            (vertices[0].height_mm - 0.02).abs() < 1e-9,
            "bead height = layer_height · flow_ratio"
        );
        assert_eq!(bead.role_tag, "Ironing::Pass");
    }

    // Serpentine: line 0 runs +x, line 1 runs −x.
    let iron0v = vectra_cli::materialize_bead_vertices(&beads[0]);
    let iron1v = vectra_cli::materialize_bead_vertices(&beads[1]);
    assert!(iron0v[0].x < iron0v[1].x, "line 0 runs +x");
    assert!(iron1v[0].x > iron1v[1].x, "line 1 runs −x (flip)");

    // Time budget: full raster = 100 lines × 10 mm = 1000 mm. With the exact
    // model segment (10 mm) and budget L = v·cap·A = 20·15 = 300 mm, the kept
    // prefix is ⌊300/10⌋ = 30 beads (keptCount_300_10). The real segments are
    // 10·cos_f32(0)² ≈ 10.000072 mm, so 30 of them (300.00216 mm) are 2.2 µm
    // over budget and the real call keeps 29 — the same exact-vs-float
    // boundary class as the CLAIM-298 f64 hazard. We pin the off-boundary
    // budget A = 101 mm² (L = 303 mm → 30 kept in both models) and assert the
    // A = 100 boundary behavior explicitly.
    let seg_len = |b: &ExtrusionBeadComponent| {
        let v = vectra_cli::materialize_bead_vertices(b);
        let dx = v[1].x - v[0].x;
        let dy = v[1].y - v[0].y;
        (dx * dx + dy * dy).sqrt()
    };
    let kept = pass.apply_time_budget(beads.clone(), 101.0);
    assert_eq!(
        kept.len() as i64,
        pin_int(pins, "ironingKept_300_10"),
        "budget prefix at L = 303 mm keeps 30 beads"
    );
    assert_eq!(kept.len(), 30);
    let kept_len: f64 = kept.iter().map(seg_len).sum();
    assert!(
        kept_len <= 20.0 * cfg.time_budget_s(101.0) + 1e-9,
        "kept prefix must fit L_budget"
    );
    // Boundary record: at A = 100 (L = 300 mm) the cos_f32²-inflated segments
    // push the 30th bead 2.2 µm over budget → 29 kept, not the exact-model 30.
    let kept100 = pass.apply_time_budget(beads.clone(), 100.0);
    assert_eq!(
        kept100.len(),
        29,
        "cos_f32² scale breaks the exact 30-bead tie"
    );
    assert!(kept100.len() < beads.len());

    // Top-layer gate (real is_top_layer calls = the Rust unit-test values).
    assert_eq!(
        IroningPass::is_top_layer(0, 10),
        pin_bool(pins, "isTop_0_10")
    );
    assert_eq!(
        IroningPass::is_top_layer(8, 10),
        pin_bool(pins, "isTop_8_10")
    );
    assert_eq!(
        IroningPass::is_top_layer(9, 10),
        pin_bool(pins, "isTop_9_10")
    );
    assert_eq!(IroningPass::is_top_layer(0, 1), pin_bool(pins, "isTop_0_1"));
    assert_eq!(IroningPass::is_top_layer(0, 0), pin_bool(pins, "isTop_0_0"));

    // Time model anchors.
    assert!((IroningConfig::estimate_time_s(400.0) - 200.0).abs() < 1e-9);
    assert_eq!(
        cfg.exceeds_time_budget(400.0),
        true,
        "0.50 s/mm² model > 0.15 s/mm² cap"
    );
    assert!(!cfg.exceeds_time_budget(0.0));
}

/// SlicerTravel (CLAIM-300) ↔ `travel_planner.rs`.
///
/// The Lean metric was restated from Manhattan to the exact µm² squared
/// Euclidean `distSq` (the planner's `dist_2d` is Euclidean; argmin
/// decisions are invariant under squaring). The order-lock model was
/// restated to the real prefix families (`Skin::`/`Perimeter::`/`Bridge::`).
fn travel_planner_pins(pins: &BTreeMap<String, String>) {
    let bead = |x0: f64, y0: f64, x1: f64, y1: f64, tag: &'static str| ExtrusionBeadComponent {
        vertices: BeadVertices::Varied(vec![
            BeadVertex {
                x: x0,
                y: y0,
                z: 1.0,
                width_mm: 0.42,
                height_mm: 0.2,
            },
            BeadVertex {
                x: x1,
                y: y1,
                z: 1.0,
                width_mm: 0.42,
                height_mm: 0.2,
            },
        ]),
        is_closed_loop: false,
        role_tag: tag,
    };
    let planner = TravelPlanner::new(TravelPlannerConfig::new_default());

    // Metric pins: the squared µm² distances from (0,0) to (3,4)/(1,7)/(5,0)
    // µm (0.003/0.004 mm etc. — the Lean model works in whole µm).
    assert_eq!(
        dist_sq_um(&[0.0, 0.0], &[0.003, 0.004]),
        pin_int(pins, "distSq_0_0_3_4")
    );
    assert_eq!(
        dist_sq_um(&[0.0, 0.0], &[0.001, 0.007]),
        pin_int(pins, "distSq_0_0_1_7")
    );
    assert_eq!(
        dist_sq_um(&[0.0, 0.0], &[0.005, 0.0]),
        pin_int(pins, "distSq_0_0_5_0")
    );

    // NN + serpentine + retraction accounting: four open Infill::Grid beads
    // on a vertical ladder 40 mm apart, nozzle starting at (5, −10). Each
    // unit is entered from its nearest end (exact f64 ties resolve to the
    // forward orientation), giving orientations as-is/flipped/as-is/flipped;
    // every inter-bead gap is 40 mm > 1.5 mm → 3 retractions (each with a
    // wipe move), no Z-hops (no perimeter crossings); the 2-opt pass finds
    // no improving swap (all candidates strictly worse) and the tour is
    // left untouched.
    let beads = vec![
        bead(0.0, 0.0, 10.0, 0.0, "Infill::Grid"),
        bead(0.0, 40.0, 10.0, 40.0, "Infill::Grid"),
        bead(0.0, 80.0, 10.0, 80.0, "Infill::Grid"),
        bead(0.0, 120.0, 10.0, 120.0, "Infill::Grid"),
    ];
    let report = planner.plan_layer_travel_from(&beads, &[], Some([5.0, -10.0]));
    let expect = [
        ([0.0, 0.0], [10.0, 0.0]),
        ([10.0, 40.0], [0.0, 40.0]),
        ([0.0, 80.0], [10.0, 80.0]),
        ([10.0, 120.0], [0.0, 120.0]),
    ];
    for (i, ((ex0, ex1), b)) in expect.iter().zip(report.ordered_beads.iter()).enumerate() {
        let bv = vectra_cli::materialize_bead_vertices(b);
        assert!(
            (bv[0].x - ex0[0]).abs() < 1e-9 && (bv[0].y - ex0[1]).abs() < 1e-9,
            "bead {i} entry at ({}, {}), expected {ex0:?}",
            bv[0].x,
            bv[0].y
        );
        assert!(
            (bv[1].x - ex1[0]).abs() < 1e-9 && (bv[1].y - ex1[1]).abs() < 1e-9,
            "bead {i} exit at ({}, {}), expected {ex1:?}",
            bv[1].x,
            bv[1].y
        );
    }
    // Input order enters each subsequent bead from its far end (3 × √1700);
    // NN re-enters each from the near end (3 × 40) — a real reduction.
    let initial = 3.0 * (1700.0f64).sqrt();
    assert!((report.initial_travel_length_mm - initial).abs() < 1e-9);
    assert!((report.optimized_travel_length_mm - 120.0).abs() < 1e-9);
    let red = (initial - 120.0) / initial * 100.0;
    assert!((report.travel_reduction_percent - red).abs() < 1e-9);
    assert_eq!(report.total_retractions, 3);
    assert_eq!(report.total_zhops, 0);
    assert_eq!(report.travel_moves.len(), 6, "3 wipe + 3 main travel moves");

    // Locked chain traversed whole: three consecutive Skin::Monotonic beads
    // form ONE chain unit (is_order_locked/shares_order_lock prefix
    // families). Entered from its natural start, the chain keeps its bead
    // order AND internal vertex orientation; the far infill bead follows.
    let beads = vec![
        bead(0.0, 0.0, 10.0, 0.0, "Skin::Monotonic"),
        bead(0.0, 5.0, 10.0, 5.0, "Skin::Monotonic"),
        bead(0.0, 10.0, 10.0, 10.0, "Skin::Monotonic"),
        bead(50.0, 50.0, 60.0, 50.0, "Infill::Grid"),
    ];
    let report = planner.plan_layer_travel_from(&beads, &[], Some([0.0, -1.0]));
    assert_eq!(report.ordered_beads.len(), 4);
    for (i, y) in [0.0f64, 5.0, 10.0].iter().enumerate() {
        let b = &report.ordered_beads[i];
        assert_eq!(b.role_tag, "Skin::Monotonic");
        let bv = vectra_cli::materialize_bead_vertices(b);
        assert!(
            (bv[0].x - 0.0).abs() < 1e-9 && (bv[0].y - y).abs() < 1e-9,
            "skin bead {i} keeps its internal orientation"
        );
    }
    assert_eq!(report.ordered_beads[3].role_tag, "Infill::Grid");
    // eval_total_travel counts every consecutive-bead gap, including the two
    // chain-internal ones: 2 × √125 (inside the chain) + √3200 (chain exit
    // (10,10) → infill entry (50,50)). Each exceeds the 1.5 mm threshold.
    let optimized = 2.0 * (125.0f64).sqrt() + (3200.0f64).sqrt();
    assert!((report.optimized_travel_length_mm - optimized).abs() < 1e-9);
    assert!((report.initial_travel_length_mm - optimized).abs() < 1e-9);
    assert!((report.travel_reduction_percent - 0.0).abs() < 1e-9);
    assert_eq!(report.total_retractions, 3);
    assert_eq!(report.total_zhops, 0);
}

/// Squared Euclidean distance in whole µm (the exact decision-equivalent of
/// the planner's Euclidean compare, matching Lean's `distSq`).
fn dist_sq_um(p0: &[f64; 2], p1: &[f64; 2]) -> i64 {
    let dx = (p1[0] - p0[0]) * 1000.0;
    let dy = (p1[1] - p0[1]) * 1000.0;
    (dx * dx + dy * dy).round() as i64
}
