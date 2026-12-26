//! Q7 layer-proof golden tests.
//!
//! Unit coverage for `tessera_export::layer_proof` (empty / single /
//! two-proof order / non-finite) plus one fast cube-only integration test
//! that slices `fixtures/calibration_cube.stl` via `vectra_cli` and checks
//! every bead span touches 1-2 slabs.

use tessera_export::layer_proof::{decode_proof_count, encode_proof_json, LayerProof};

#[test]
fn empty_vec_encodes_empty_array_count_zero() {
    let json = encode_proof_json(&[]);
    assert_eq!(json, "[]");
    assert_eq!(decode_proof_count(&json), 0);
}

#[test]
fn single_proof_round_trips_with_exact_substrings() {
    let proofs = [LayerProof {
        layer_index: 0,
        z_top_mm: 0.2,
        h_mm: 0.2,
        miss_frac: 0.0,
        phantom_frac: 0.0,
        double_frac: 0.0,
        repairs: 0,
        census_mode: 0,
    }];
    let json = encode_proof_json(&proofs);
    assert!(
        json.contains("\"layer\":0"),
        "missing layer substring: {json}"
    );
    assert!(
        json.contains("\"z_top\":0.200000"),
        "missing z_top substring: {json}"
    );
    assert!(
        json.contains("\"mode\":0"),
        "missing mode substring: {json}"
    );
    assert_eq!(decode_proof_count(&json), 1);
}

#[test]
fn two_proofs_preserve_order_count_two() {
    let proofs = [
        LayerProof {
            layer_index: 0,
            z_top_mm: 0.2,
            h_mm: 0.2,
            miss_frac: 0.0,
            phantom_frac: 0.0,
            double_frac: 0.0,
            repairs: 0,
            census_mode: 0,
        },
        LayerProof {
            layer_index: 1,
            z_top_mm: 0.4,
            h_mm: 0.2,
            miss_frac: 0.25,
            phantom_frac: 0.125,
            double_frac: 0.5,
            repairs: 2,
            census_mode: 1,
        },
    ];
    let json = encode_proof_json(&proofs);
    assert_eq!(decode_proof_count(&json), 2);
    let first = json.find("\"layer\":0").expect("first proof missing");
    let second = json.find("\"layer\":1").expect("second proof missing");
    assert!(first < second, "order not preserved: {json}");
}

#[test]
fn non_finite_floats_encode_zero() {
    let proofs = [LayerProof {
        layer_index: 0,
        z_top_mm: f64::INFINITY,
        h_mm: f64::NEG_INFINITY,
        miss_frac: f64::NAN,
        phantom_frac: f64::INFINITY,
        double_frac: f64::NAN,
        repairs: 0,
        census_mode: 0,
    }];
    let json = encode_proof_json(&proofs);
    assert_eq!(decode_proof_count(&json), 1);
    // Every non-finite float field must encode as 0.000000.
    assert!(
        json.contains("\"z_top\":0.000000"),
        "non-finite z_top not zeroed: {json}"
    );
    assert!(
        json.contains("\"h\":0.000000"),
        "non-finite h not zeroed: {json}"
    );
    assert!(
        json.contains("\"miss\":0.000000"),
        "non-finite miss not zeroed: {json}"
    );
    assert!(
        json.contains("\"phantom\":0.000000"),
        "non-finite phantom not zeroed: {json}"
    );
    assert!(
        json.contains("\"double\":0.000000"),
        "non-finite double not zeroed: {json}"
    );
    let lowered = json.to_lowercase();
    assert!(!lowered.contains("inf"), "leaked inf: {json}");
    assert!(!lowered.contains("nan"), "leaked nan: {json}");
}

// --- Integration helper (local copy of the slab-overlap rule; eps = 1e-9).
// Do not import from the `slice_viz` example.

const EPS: f64 = 1e-9;

fn overlaps(lo: f64, hi: f64, bot: f64, top: f64) -> bool {
    top > lo + EPS && bot < hi - EPS
}

fn layers_for_span(bot: f64, top: f64, z_min: f64, h: f64, total: u32) -> Vec<u32> {
    let mut out = Vec::new();
    if top <= bot || h <= 0.0 || total == 0 {
        return out;
    }
    let first = ((bot - z_min) / h).floor() as i64;
    for li in (first - 1)..=(first + 3) {
        if li < 0 || li >= total as i64 {
            continue;
        }
        let hi = z_min + (li as f64 + 1.0) * h;
        let lo = hi - h;
        if overlaps(lo, hi, bot, top) {
            out.push(li as u32);
        }
    }
    out
}

#[test]
fn cube_slice_bead_spans_touch_one_or_two_slabs() {
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".to_string());
    let cube = std::path::PathBuf::from(manifest).join("fixtures/calibration_cube.stl");
    let bytes = std::fs::read(&cube).expect("read calibration_cube.stl");
    let report = vectra_cli::run_stl_to_vectra_ir_slice_job(&bytes, "fast prototype, structural")
        .expect("slice cube");
    assert!(report.layer_count > 0, "cube slice produced no layers");

    // Derive uniform slab geometry from the reported layer tops.
    let tops: Vec<f64> = report
        .vir_layers
        .iter()
        .map(|s| s.z_nm as f64 / 1_000_000.0)
        .collect();
    assert!(!tops.is_empty(), "cube slice produced no vir layers");
    let mut h = 0.0;
    for w in tops.windows(2) {
        let d = w[1] - w[0];
        if d > 1e-9 && (h == 0.0 || d < h) {
            h = d;
        }
    }
    assert!(h > 0.0, "could not derive layer height");
    let z_min = tops[0] - h;

    let mut checked = 0usize;
    for lb in &report.layer_beads {
        for bead in &lb.beads {
            if bead.vertices.is_empty() {
                continue;
            }
            let mut top = f64::NEG_INFINITY;
            let mut bot = f64::INFINITY;
            let vertices = vectra_cli::materialize_bead_vertices(bead);
            for v in &vertices {
                if v.z > top {
                    top = v.z;
                }
                let b = v.z - v.height_mm;
                if b < bot {
                    bot = b;
                }
            }
            let touched = layers_for_span(bot, top, z_min, h, report.layer_count);
            assert!(
                (1..=2).contains(&touched.len()),
                "bead {} span [{bot}, {top}] touches {:?}, want 1-2 slabs",
                bead.role_tag,
                touched
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "cube slice produced no beads to check");
}
