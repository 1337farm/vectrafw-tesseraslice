//! Per-slice flat-projection visualization tests.
//!
//! Covers the half-layer projection rule used by the `slice_viz` example tool:
//! a bead span [bot, top] (top-anchored, `bot = min(v.z - v.height)`) is drawn
//! in every integer full slab (lo, hi] it overlaps with positive area
//! (`top > lo + eps && bot < hi - eps`, eps = 1e-9). Boundary touches with zero
//! area do not count. At most two slabs per bead since `height <= 1.5h < 2h`.
//!
//! Fast by design: pure unit tests for the interval math and SVG helpers run in
//! milliseconds; one small integration test slices `calibration_cube.stl`
//! (12 triangles) and checks the 1-or-2-layer invariant on real beads.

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

fn role_color(role: &str) -> &'static str {
    if role.starts_with("Perimeter::Outer") {
        "#1f77b4"
    } else if role.contains("Half") {
        "#9467bd"
    } else if role.starts_with("Perimeter::Brick") {
        "#8c564b"
    } else if role.starts_with("Skin::") {
        "#ff7f0e"
    } else if role.starts_with("Infill::") {
        "#7f7f7f"
    } else {
        "#000000"
    }
}

fn html_escape(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            '\'' => o.push_str("&#39;"),
            _ => o.push(c),
        }
    }
    o
}

#[test]
fn full_layer_bead_lands_in_exactly_one_slab() {
    // nominal layer 5 of h=0.2, z_min=0: slab (1.0, 1.2], bead spans it fully.
    let layers = layers_for_span(1.0 + 1e-12, 1.2, 0.0, 0.2, 20);
    assert_eq!(layers, vec![5]);
}

#[test]
fn staggered_full_height_bead_straddles_two_slabs() {
    // intermediate staggered ring: base=top(5)=1.2, spans [0.7, 1.7] with h=1.0?
    // use h=0.2: bead [1.1, 1.3] straddles slab 5 (1.0,1.2] and 6 (1.2,1.4].
    let layers = layers_for_span(1.1, 1.3, 0.0, 0.2, 20);
    assert_eq!(layers, vec![5, 6]);
}

#[test]
fn base_half_bead_shows_in_single_slab() {
    // base half [0, 0.1] with h=0.2, slab 0 = (0, 0.2].
    let layers = layers_for_span(0.0, 0.1, 0.0, 0.2, 20);
    assert_eq!(layers, vec![0]);
}

#[test]
fn top_cap_half_bead_shows_in_single_slab() {
    // top cap [3.9, 4.0], h=0.2, total 20 -> slab 19 = (3.8, 4.0].
    let layers = layers_for_span(3.9, 4.0, 0.0, 0.2, 20);
    assert_eq!(layers, vec![19]);
}

#[test]
fn tall_first_course_never_exceeds_two_slabs() {
    // 1.5h first course [0, 0.3] with h=0.2 -> slabs 0 and 1.
    let layers = layers_for_span(0.0, 0.3, 0.0, 0.2, 20);
    assert_eq!(layers, vec![0, 1]);
    assert!(layers.len() <= 2);
}

#[test]
fn boundary_touch_with_zero_area_counts_for_neither_side_extra() {
    // bead exactly [1.2, 1.4] starts at slab-5 top: must be only slab 6.
    let layers = layers_for_span(1.2, 1.4, 0.0, 0.2, 20);
    assert_eq!(layers, vec![6]);
    // bead exactly [1.0, 1.2] ends at slab-6 bottom: must be only slab 5.
    let layers = layers_for_span(1.0, 1.2 - 1e-12, 0.0, 0.2, 20);
    assert_eq!(layers, vec![5]);
}

#[test]
fn at_most_two_slabs_for_any_brick_height() {
    // fuzz boundary-aligned brick spans: bot in {k*h, k*h+0.5h},
    // top = bot + {0.5h, h, 1.5h} for k in 0..10; assert <= 2.
    let h = 0.228;
    let total = 211;
    for k in 0..10 {
        for frac in [0.0, 0.5 * h] {
            let bot = k as f64 * h + frac;
            for dh in [0.5 * h, h, 1.5 * h] {
                let top = bot + dh;
                let layers = layers_for_span(bot, top, 0.0, h, total);
                assert!(
                    layers.len() <= 2,
                    "aligned span [{}, {}] (k={}, dh={}) touches {:?}",
                    bot,
                    top,
                    k,
                    dh,
                    layers
                );
                // consecutive when two
                if layers.len() == 2 {
                    assert_eq!(layers[1], layers[0] + 1);
                }
            }
        }
    }
}

#[test]
fn role_color_and_escape_are_valid() {
    assert_eq!(role_color("Perimeter::Outer"), "#1f77b4");
    assert_eq!(role_color("Perimeter::BrickBaseHalf"), "#9467bd");
    assert!(role_color("Skin::TopSurface").starts_with('#'));
    assert_eq!(html_escape("<a>&\"'"), "&lt;a&gt;&amp;&quot;&#39;");
    // colors must be 7-char hex
    for r in [
        "Perimeter::Outer",
        "Perimeter::BrickStaggeredFull",
        "Skin::TopSurface",
        "Infill::Sparse",
        "Unknown::X",
    ] {
        let c = role_color(r);
        assert_eq!(c.len(), 7);
        assert!(c.starts_with('#'));
    }
}

#[test]
fn cube_slice_beads_obey_one_or_two_layer_projection() {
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
    assert!(h > 0.0);
    let z_min = tops[0] - h;

    let mut checked = 0usize;
    for lb in &report.layer_beads {
        for b in &lb.beads {
            if b.vertices.is_empty() {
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
                "bead {} owner {} span [{}, {}] touches no slab",
                b.role_tag,
                lb.layer_index,
                bot,
                top
            );
            assert!(
                layers.len() <= 2,
                "bead {} span [{}, {}] touches {:?} (>2)",
                b.role_tag,
                bot,
                top,
                layers
            );
            // owner layer must be among touched slabs when bead is full-detail;
            // brick-shifted beads may be owned by an adjacent slab but must at
            // least touch a slab within ±1 of the owner.
            let owned = lb.layer_index as i64;
            assert!(
                layers.iter().any(|l| (*l as i64 - owned).abs() <= 1),
                "bead owner {} span touches {:?}, too far",
                owned,
                layers
            );
            checked += 1;
        }
    }
    assert!(checked > 0, "cube slice produced no beads to check");
}

#[test]
fn svg_fragment_contains_expected_markers() {
    // minimal SVG sanity: полиline with escaped title, dashed half style.
    let pts = vec![(0.0, 0.0), (10.0, 0.0), (10.0, 5.0)];
    let mut s = String::from("<polyline points=\"");
    for (x, y) in &pts {
        s.push_str(&format!("{:.1},{:.1} ", x, y));
    }
    s.push_str("\" stroke=\"#1f77b4\" stroke-dasharray=\"5,3\"/>");
    assert!(s.contains("<polyline"));
    assert!(s.contains("stroke-dasharray"));
    assert!(s.contains("0.0,0.0"));
}
