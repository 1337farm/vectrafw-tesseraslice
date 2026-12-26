//! Stage A half-plane conformance proof (bead-mid plane rule).
//!
//! Pure unit tests for the bead-mid plane rule used alongside the
//! half-layer projection in `slice_viz`:
//! slab(i) = (top(i) - h, top(i)], top(i) = z_min + (i+1)*h.
//! A bead spans [bot, top] (top-anchored, `bot = min(v.z - v.height)`),
//! bead-mid `m = (bot + top) / 2` selects the owner slab for full beads
//! (mid strictly inside the slab). For staggered beads the mid lies exactly
//! on a slab boundary, so a single-point owner is ambiguous and conformance
//! must use the positive-area span overlap (1 or 2 slabs), i.e. the 3D
//! segment test, not one 2D parity sample.
//!
//! The `overlaps` / `layers_for_span` helpers below intentionally duplicate
//! the ~10-line eps=1e-9 predicate from the `slice_viz` example instead of
//! importing it, so this proof stays self-contained and cannot drift with
//! example-only edits.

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

/// Bead-mid plane: centre of the vertical span.
fn bead_mid(bot: f64, top: f64) -> f64 {
    0.5 * (bot + top)
}

/// Owner slab for a mid-plane point under (lo, hi] slab semantics:
/// `slab(i) = (z_min + i*h, z_min + (i+1)*h]`, so a point exactly on a
/// boundary belongs to the lower slab. The `- EPS` guard band makes that
/// assignment robust to binary-floating-point noise (e.g. (1.1+1.3)/2 is
/// 1.2000000000000002, whose raw ratio 1.2/0.2 rounds to 6.000000000000001
/// and would `ceil` into the upper slab). Plain `floor` without the guard
/// has the same instability in the other direction.
fn slab_for_mid(mid: f64, z_min: f64, h: f64) -> i64 {
    ((mid - z_min - EPS) / h).floor() as i64
}

/// Centre of slab `i`; the robust height for a 2D parity silhouette sample.
fn slab_mid(i: u32, z_min: f64, h: f64) -> f64 {
    z_min + (i as f64 + 0.5) * h
}

#[test]
fn full_bead_mid_lands_in_single_slab() {
    // Nominal full bead [1.0, 1.2], h = 0.2, z_min = 0: fills slab 5 = (1.0, 1.2].
    let (bot, top) = (1.0, 1.2);
    let mid = bead_mid(bot, top);
    assert!(
        (mid - 1.1).abs() < 1e-12,
        "mid of [1.0,1.2] is 1.1, got {}",
        mid
    );
    assert_eq!(slab_for_mid(mid, 0.0, 0.2), 5);
    // Span overlap agrees: exactly one slab, the same one the mid selects.
    assert_eq!(layers_for_span(bot, top, 0.0, 0.2, 20), vec![5]);
    // Mid is strictly interior: away from both walls by more than EPS.
    let (lo, hi) = (1.0, 1.2);
    assert!(mid > lo + EPS && mid < hi - EPS);
}

#[test]
fn staggered_bead_mid_on_boundary_spans_two_slabs() {
    // Staggered full-height bead [1.1, 1.3] straddles slab 5 (1.0,1.2]
    // and slab 6 (1.2,1.4]; its mid is exactly the shared boundary 1.2.
    let (bot, top) = (1.1, 1.3);
    let mid = bead_mid(bot, top);
    assert!(
        (mid - 1.2).abs() < 1e-12,
        "mid of [1.1,1.3] is 1.2, got {}",
        mid
    );
    // Span projection still maps to 2 slabs with positive area each.
    assert_eq!(layers_for_span(bot, top, 0.0, 0.2, 20), vec![5, 6]);
    // But the single-point owner is degenerate: 1.2 is on the interface, so
    // under (lo, hi] it belongs to the lower slab (5). Raw floating point
    // is unstable here -- (1.1+1.3)/2 rounds to 1.2000000000000002, so an
    // unguarded floor/ceil flips to 6 with 1 ulp of noise. The `- EPS` guard
    // band pins the exact boundary to the lower slab, but ONE index still
    // cannot represent a bead that physically occupies TWO slabs.
    assert_eq!(slab_for_mid(mid, 0.0, 0.2), 5);
    // Slab-mid silhouette: sample parity at slab centres (1.1 and 1.3),
    // not at the 1.2 interface. At the interface the 2D contour changes
    // topology (mesh slice plane), point-in-polygon parity is degenerate
    // and flips with floating-point noise, so conformance here needs the 3D
    // segment test (span overlap with positive area, eps 1e-9) rather than
    // one 2D parity probe at the bead mid.
    let c5 = slab_mid(5, 0.0, 0.2);
    let c6 = slab_mid(6, 0.0, 0.2);
    assert!((c5 - 1.1).abs() < 1e-12);
    assert!((c6 - 1.3).abs() < 1e-12);
    // Both slab centres lie within the closed span [1.1, 1.3]; the span
    // overlaps both slabs with positive area (proven by layers_for_span
    // above), while the single mid point sits on the shared wall.
    assert!(c5 >= bot - EPS && c5 <= top + EPS);
    assert!(c6 >= bot - EPS && c6 <= top + EPS);
    assert!((mid - 1.2).abs() <= EPS);
}

#[test]
fn boundary_mid_plus_minus_selects_adjacent_slabs() {
    // Mid exactly on the 1.2 boundary is unstable: infinitesimal ± moves
    // fall on opposite sides. This is why Stage A keeps the eps=1e-9
    // positive-area predicate instead of a point owner for staggered beads.
    let h = 0.2;
    assert_eq!(slab_for_mid(1.2 - 1e-7, 0.0, h), 5);
    assert_eq!(slab_for_mid(1.2 + 1e-7, 0.0, h), 6);
    // And the span just below / just above the seam still obeys the
    // at-most-two-slab proof (height 1.5h < 2h so <= 2 slabs).
    assert_eq!(layers_for_span(1.0, 1.2 - 1e-12, 0.0, h, 20), vec![5]);
    assert_eq!(layers_for_span(1.2, 1.4, 0.0, h, 20), vec![6]);
    // Zero-area boundary touch never creates a third slab.
    let both = layers_for_span(1.1, 1.3, 0.0, h, 20);
    assert!(both.len() == 2 && both[1] == both[0] + 1);
}

#[test]
fn cube_half_brick_beads_obey_one_or_two_slab_projection() {
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let manifest = std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".to_string());
    let cube = std::path::PathBuf::from(manifest).join("fixtures/calibration_cube.stl");
    let bytes = std::fs::read(&cube).expect("read calibration_cube.stl");
    let report = vectra_cli::run_stl_to_vectra_ir_slice_job(&bytes, "fast prototype, structural")
        .expect("slice cube");
    assert!(report.layer_count > 0);
    assert!(!report.vir_layers.is_empty());

    let tops: Vec<f64> = report
        .vir_layers
        .iter()
        .map(|s| s.z_nm as f64 / 1_000_000.0)
        .collect();
    let mut h = 0.0;
    for w in tops.windows(2) {
        let d = w[1] - w[0];
        if d > 1e-9 && (h == 0.0 || d < h) {
            h = d;
        }
    }
    assert!(h > 0.0, "uniform layer height not found");
    let z_min = tops[0] - h;

    let mut checked_half = 0usize;
    let mut checked_all = 0usize;
    for lb in &report.layer_beads {
        for b in &lb.beads {
            if b.vertices.is_empty() {
                continue;
            }
            // Stage A focus: half-layer brick beads only.
            if !(b.role_tag.contains("Half") || b.role_tag.contains("Brick")) {
                continue;
            }
            let mut top = f64::NEG_INFINITY;
            let mut bot = f64::INFINITY;
            let vertices = vectra_cli::materialize_bead_vertices(b);
            for v in &vertices {
                if v.z > top {
                    top = v.z;
                }
                let bb = v.z - v.height_mm;
                if bb < bot {
                    bot = bb;
                }
            }
            let layers = layers_for_span(bot, top, z_min, h, report.layer_count);
            assert!(
                !layers.is_empty(),
                "half bead {} owner {} span [{}, {}] touches no slab",
                b.role_tag,
                lb.layer_index,
                bot,
                top
            );
            assert!(
                layers.len() <= 2,
                "half bead {} span [{}, {}] touches {:?} (>2)",
                b.role_tag,
                bot,
                top,
                layers
            );
            if layers.len() == 2 {
                assert_eq!(layers[1], layers[0] + 1, "two slabs must be consecutive");
            }
            // Owner layer must be among touched slabs or adjacent (±1):
            // brick-shifted beads are owned by one slab but projected into
            // the neighbour they overlap with positive area.
            let owned = lb.layer_index as i64;
            assert!(
                layers.iter().any(|l| (*l as i64 - owned).abs() <= 1),
                "half bead owner {} span touches {:?}, too far",
                owned,
                layers
            );
            checked_half += 1;
            checked_all += 1;
        }
    }
    // Count all beads too, so a cube with brick disabled still proves the
    // underlying invariant instead of passing vacuously on zero beads.
    if checked_half == 0 {
        for lb in &report.layer_beads {
            for b in &lb.beads {
                if b.vertices.is_empty() {
                    continue;
                }
                checked_all += 1;
            }
        }
    }
    assert!(checked_all > 0, "cube slice produced no beads to check");
    assert!(
        checked_half > 0,
        "cube slice produced no Half/Brick beads; brick stacking may be disabled"
    );
}
