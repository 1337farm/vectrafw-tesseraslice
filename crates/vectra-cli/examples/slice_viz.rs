//! Flat 2D per-slice layer visualizer with half-layer projection.
//!
//! Shows a top-down (XY) projection of one integer full layer `L`, at full
//! layer detail. Half-layer brick beads (0.5h base/top caps, 1.0h staggered
//! rings straddling a seam, 1.5h first-course) are projected into every full
//! slab they overlap with positive area:
//! - intersects exactly one slab  -> shown only in that layer,
//! - intersects two slabs         -> shown in both (aliased to two),
//! - never more than two, because every brick bead satisfies
//!   `height <= 1.5h < 2h`, so an interval of length < 2h meets at most two
//!   consecutive h-slabs with positive overlap.
//!
//! Slab definition (matches `vectra-cli/src/lib.rs` and
//! `pipeline::run_automated_slice_to_packets`):
//!   slab(i) = (top(i) - h, top(i}],  top(i) = z_min + (i+1)*h.
//! A bead spans [bot, top] with `top = max(v.z)`, `bot = min(v.z - v.height_mm)`
//! (top-anchored; verified against `brick_stack_plugin.rs`: base half lowers `z`
//! and halves height, staggered raises `z` by 0.5h, top cap halves height in
//! place). Positive overlap (`top > lo + eps && bot < hi - eps`, eps = 1e-9)
//! counts; pure boundary touches do not.
//!
//! Usage:
//!   cargo run -p vectra-cli --example slice_viz -- <stl> <layer> <out.html> [intent]
//!
//! Output is one self-contained HTML file (no network, no JS): summary table +
//! one SVG with contours (grey), beads color-coded by role (half-layer beads
//! dashed), void midpoints (red) and outside-hull midpoints (orange).

use std::collections::BTreeMap;
use std::fs;

use tessera_slicer::mesh_slicer::{
    stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon,
};
use tessera_slicer::polygon_clipper::{min_dist_sq_to_polygon_boundary, point_in_polygon_vertices};

const OVERLAP_EPS: f64 = 1e-9;

/// Vertical span of one bead: [bot, top], top-anchored.
fn bead_span(xs: &[(f64, f64, f64, f64)]) -> (f64, f64) {
    // (x, y, z_top, height)
    let mut top = f64::NEG_INFINITY;
    let mut bot = f64::INFINITY;
    for &(_, _, z, h) in xs {
        if z > top {
            top = z;
        }
        let b = z - h;
        if b < bot {
            bot = b;
        }
    }
    (bot, top)
}

/// Positive-overlap test of [bot, top] against (lo, hi].
fn overlaps(lo: f64, hi: f64, bot: f64, top: f64) -> bool {
    top > lo + OVERLAP_EPS && bot < hi - OVERLAP_EPS
}

/// All integer full layers whose slab positively overlaps the bead span.
/// Length is 0, 1, or 2 (proof: span length < 2h meets <= 2 slabs).
fn layers_for_span(bot: f64, top: f64, z_min: f64, h: f64, total: u32) -> Vec<u32> {
    let mut out = Vec::new();
    if top <= bot || h <= 0.0 || total == 0 {
        return out;
    }
    // Candidate indices around the span; clamping keeps this O(1).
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
    } else if role.starts_with("Perimeter::BrickBaseHalf")
        || role.starts_with("Perimeter::BrickTopFlushHalf")
        || role.starts_with("Perimeter::BrickTopCapHalf")
    {
        "#9467bd"
    } else if role.starts_with("Perimeter::BrickStaggeredFull")
        || role.starts_with("Perimeter::Brick")
    {
        "#8c564b"
    } else if role.starts_with("Perimeter::Hole") {
        "#2ca02c"
    } else if role.starts_with("Perimeter::") {
        "#17becf"
    } else if role.starts_with("Skin::TopSurface") || role.starts_with("Skin::MonotonicTop") {
        "#ff7f0e"
    } else if role.starts_with("Skin::") {
        "#ffbb78"
    } else if role.starts_with("Bridge::") {
        "#d62728"
    } else if role.starts_with("Infill::") {
        "#7f7f7f"
    } else if role.starts_with("Support::") {
        "#bcbd22"
    } else if role.starts_with("Adhesion::Brim") {
        "#e377c2"
    } else if role.starts_with("Adhesion::") || role.starts_with("Raft::") {
        "#f7b6d2"
    } else if role.starts_with("Aero::") || role.starts_with("Fin::") {
        "#98df8a"
    } else if role.starts_with("Ironing::") {
        "#9edae5"
    } else if role.starts_with("Purge::") {
        "#393939"
    } else {
        "#000000"
    }
}

fn is_half_bead(role: &str, avg_h: f64, layer_h: f64) -> bool {
    role.contains("Half") || avg_h < 0.75 * layer_h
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

struct VizBead {
    role: String,
    pts: Vec<(f64, f64)>,
    avg_w: f64,
    #[allow(dead_code)] // kept for per-bead stats symmetry with avg_w
    avg_h: f64,
    half: bool,
    owner: u32,
    closed: bool,
}

fn main() {
    std::env::set_var("VECTRA_FULL_LAYER_BEADS", "1");
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("usage: slice_viz -- <stl> <layer> <out.html> [intent]");
        std::process::exit(2);
    }
    let stl_path = &args[1];
    let want: u32 = args[2].parse().unwrap_or_else(|_| {
        eprintln!("error: layer must be an integer");
        std::process::exit(2);
    });
    let out_path = &args[3];
    let intent = args
        .get(4)
        .map(|s| s.as_str())
        .unwrap_or("fast prototype, structural");

    let stl_bytes = fs::read(stl_path).unwrap_or_else(|e| {
        eprintln!("error: cannot read {}: {}", stl_path, e);
        std::process::exit(2);
    });

    let report =
        vectra_cli::run_stl_to_vectra_ir_slice_job(&stl_bytes, intent).unwrap_or_else(|e| {
            eprintln!("error: slice failed: {}", e);
            std::process::exit(2);
        });
    if want >= report.layer_count {
        eprintln!(
            "error: layer {} out of range (layer_count={})",
            want, report.layer_count
        );
        std::process::exit(2);
    }

    // Uniform grid from vir_layers (includes empty planes).
    let total = report.layer_count;
    let tops: Vec<f64> = report
        .vir_layers
        .iter()
        .map(|s| s.z_nm as f64 / 1_000_000.0)
        .collect();
    let h = if tops.len() >= 2 {
        let mut best = 0.0;
        for w in tops.windows(2) {
            let d = w[1] - w[0];
            if d > 1e-9 && (best == 0.0 || d < best) {
                best = d;
            }
        }
        if best <= 0.0 {
            0.2
        } else {
            best
        }
    } else {
        0.2
    };
    let z_min = tops[0] - h;
    let slab_hi = z_min + (want as f64 + 1.0) * h;
    let slab_lo = slab_hi - h;

    // Re-slice the mesh at the slab top for the outline.
    let (mut triangles, _) =
        vectra_cli::ingest_and_autocenter_mesh(&stl_bytes).unwrap_or_else(|e| {
            eprintln!("error: ingest failed: {}", e);
            std::process::exit(2);
        });
    triangles.sort_unstable_by_key(|t| t.z_min_um());
    let mut horizon = ActiveSweepPlaneHorizon::new();
    let segments = horizon.advance_and_slice(&triangles, slab_hi);
    let contours = stitch_segments_topological_fixed_point(&segments);

    // Collect beads whose span overlaps slab(want): owned layer plus ±1 neighbor
    // is sufficient since height < 2h, but scan all printable layers for safety.
    let mut viz: Vec<VizBead> = Vec::new();
    let mut per_role: BTreeMap<String, usize> = BTreeMap::new();
    let mut half_one = 0usize;
    let mut half_two = 0usize;
    for lb in &report.layer_beads {
        for b in &lb.beads {
            if b.vertices.is_empty() {
                continue;
            }
            let mut top = f64::NEG_INFINITY;
            let mut bot = f64::INFINITY;
            let mut wsum = 0.0;
            let mut hsum = 0.0;
            let mut pts = Vec::with_capacity(b.vertices.len());
            for v in &b.vertices {
                if v.z > top {
                    top = v.z;
                }
                let bb = v.z - v.height_mm;
                if bb < bot {
                    bot = bb;
                }
                wsum += v.width_mm;
                hsum += v.height_mm;
                pts.push((v.x, v.y));
            }
            if !(top > slab_lo + OVERLAP_EPS && bot < slab_hi - OVERLAP_EPS) {
                continue;
            }
            let n = b.vertices.len() as f64;
            let half = is_half_bead(b.role_tag, hsum / n, h);
            // Sanity: record how many slabs this bead touches (<= 2 expected).
            let touched = layers_for_span(bot, top, z_min, h, total).len();
            if half {
                if touched == 1 {
                    half_one += 1;
                } else if touched == 2 {
                    half_two += 1;
                }
            }
            *per_role.entry(b.role_tag.to_owned()).or_default() += 1;
            viz.push(VizBead {
                role: b.role_tag.to_owned(),
                pts,
                avg_w: wsum / n,
                avg_h: hsum / n,
                half,
                owner: lb.layer_index,
                closed: b.is_closed_loop,
            });
        }
    }

    // Parity audit of displayed bead midpoints vs contours.
    let mut in_void = 0usize;
    let mut outside = 0usize;
    let mut void_pts: Vec<(f64, f64)> = Vec::new();
    let mut outside_pts: Vec<(f64, f64)> = Vec::new();
    let outer: Vec<usize> = (0..contours.len())
        .filter(|&i| {
            contours
                .iter()
                .enumerate()
                .filter(|(j, o)| {
                    *j != i
                        && contours[i]
                            .vertices
                            .iter()
                            .all(|v| point_in_polygon_vertices(v[0], v[1], &o.vertices))
                })
                .count()
                == 0
        })
        .collect();
    for vb in &viz {
        let n = vb.pts.len();
        if n < 2 {
            continue;
        }
        // Full layer detail: every segment counts. Closed loops wrap last->first.
        let seg_count = if vb.closed { n } else { n - 1 };
        for i in 0..seg_count {
            let a = vb.pts[i];
            let b = vb.pts[if i + 1 == n { 0 } else { i + 1 }];
            let mx = 0.5 * (a.0 + b.0);
            let my = 0.5 * (a.1 + b.1);
            let bd = contours
                .iter()
                .map(|c| min_dist_sq_to_polygon_boundary(mx, my, &c.vertices))
                .fold(f64::MAX, f64::min);
            if bd < 0.05 * 0.05 {
                continue;
            }
            let depth = contours
                .iter()
                .filter(|c| point_in_polygon_vertices(mx, my, &c.vertices))
                .count();
            if depth % 2 == 0 {
                in_void += 1;
                if void_pts.len() < 400 {
                    void_pts.push((mx, my));
                }
            }
            let inside_outer = outer
                .iter()
                .any(|&oi| point_in_polygon_vertices(mx, my, &contours[oi].vertices));
            if !inside_outer {
                outside += 1;
                if outside_pts.len() < 400 {
                    outside_pts.push((mx, my));
                }
            }
        }
    }

    // BBox over contours + beads.
    let mut minx = f64::INFINITY;
    let mut maxx = f64::NEG_INFINITY;
    let mut miny = f64::INFINITY;
    let mut maxy = f64::NEG_INFINITY;
    for c in &contours {
        for v in &c.vertices {
            if v[0] < minx {
                minx = v[0];
            }
            if v[0] > maxx {
                maxx = v[0];
            }
            if v[1] < miny {
                miny = v[1];
            }
            if v[1] > maxy {
                maxy = v[1];
            }
        }
    }
    for vb in &viz {
        for &(x, y) in &vb.pts {
            if x < minx {
                minx = x;
            }
            if x > maxx {
                maxx = x;
            }
            if y < miny {
                miny = y;
            }
            if y > maxy {
                maxy = y;
            }
        }
    }
    if !minx.is_finite() {
        minx = -10.0;
        maxx = 10.0;
        miny = -10.0;
        maxy = 10.0;
    }
    let pad = ((maxx - minx).max(maxy - miny) * 0.05).max(1.0);
    minx -= pad;
    maxx += pad;
    miny -= pad;
    maxy += pad;

    let w_px = 860.0;
    let h_px = 620.0;
    let sx = w_px / (maxx - minx).max(1e-9);
    let sy = h_px / (maxy - miny).max(1e-9);
    let sc = sx.min(sy);
    let ox = (w_px - (maxx - minx) * sc) * 0.5;
    let oy = (h_px - (maxy - miny) * sc) * 0.5;
    let px = |x: f64, y: f64| -> (f64, f64) {
        // Y-flip for SVG (mesh +Y up, SVG +Y down).
        (ox + (x - minx) * sc, oy + (maxy - y) * sc)
    };

    let mut svg = String::new();
    let _ = std::fmt::Write::write_fmt(&mut svg, format_args!(
        "<svg width=\"{}\" height=\"{}\" viewBox=\"0 0 {} {}\" xmlns=\"http://www.w3.org/2000/svg\" role=\"img\" aria-label=\"flat projection layer {}\">\n",
        w_px as u32, h_px as u32, w_px as u32, h_px as u32, want
    ));
    svg.push_str("<rect x=\"0\" y=\"0\" width=\"860\" height=\"620\" fill=\"#ffffff\"/>\n");
    for c in &contours {
        if c.vertices.len() < 3 {
            continue;
        }
        svg.push_str("<polygon points=\"");
        for v in &c.vertices {
            let (qx, qy) = px(v[0], v[1]);
            let _ = std::fmt::Write::write_fmt(&mut svg, format_args!("{:.1},{:.1} ", qx, qy));
        }
        svg.push_str("\" fill=\"#f0f0f0\" stroke=\"#999999\" stroke-width=\"1\"/>\n");
    }
    for vb in &viz {
        if vb.pts.len() < 2 {
            continue;
        }
        let col = role_color(&vb.role);
        let dash = if vb.half {
            " stroke-dasharray=\"5,3\""
        } else {
            ""
        };
        let sw = (vb.avg_w * sc * 0.5).clamp(0.8, 6.0);
        svg.push_str("<polyline points=\"");
        for (pi, &(x, y)) in vb.pts.iter().enumerate() {
            if pi > 0 {
                svg.push(' ');
            }
            let (qx, qy) = px(x, y);
            let _ = std::fmt::Write::write_fmt(&mut svg, format_args!("{:.1},{:.1}", qx, qy));
        }
        let _ = std::fmt::Write::write_fmt(
            &mut svg,
            format_args!(
                "\" fill=\"none\" stroke=\"{}\" stroke-width=\"{:.1}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"{}><title>{} (owner {})</title></polyline>\n",
                col,
                sw,
                dash,
                html_escape(&vb.role),
                vb.owner
            ),
        );
    }
    for &(x, y) in &void_pts {
        let (qx, qy) = px(x, y);
        let _ = std::fmt::Write::write_fmt(&mut svg, format_args!(
            "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"2.2\" fill=\"#d62728\"><title>in-void midpoint</title></circle>\n",
            qx, qy
        ));
    }
    for &(x, y) in &outside_pts {
        let (qx, qy) = px(x, y);
        let _ = std::fmt::Write::write_fmt(&mut svg, format_args!(
            "<circle cx=\"{:.1}\" cy=\"{:.1}\" r=\"2.2\" fill=\"none\" stroke=\"#ff7f0e\" stroke-width=\"1.4\"><title>outside-hull midpoint</title></circle>\n",
            qx, qy
        ));
    }
    svg.push_str("</svg>\n");

    let mut roles_rows = String::new();
    for (r, c) in &per_role {
        let _ = std::fmt::Write::write_fmt(&mut roles_rows, format_args!(
            "<tr><td>{}</td><td style=\"color:{};\">■</td><td>{}</td></tr>\n",
            html_escape(r),
            role_color(r),
            c
        ));
    }
    if roles_rows.is_empty() {
        roles_rows.push_str("<tr><td colspan=\"3\">(no beads intersect this slab)</td></tr>\n");
    }

    let html = format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n<title>Slice viz — layer {want}</title>\n<style>body{{font-family:sans-serif;margin:16px;}}table{{border-collapse:collapse;}}td,th{{border:1px solid #ccc;padding:4px 8px;}}.legend span{{margin-right:12px;}}</style>\n</head>\n<body>\n<h1>Flat 2D projection — layer {want}</h1>\n<p>STL: {stl} | intent: {intent} | slab z ∈ ({lo:.3}, {hi:.3}] mm, h = {h:.4} mm, z_min = {zmin:.3} mm, layers = {total}</p>\n<p>Beads intersecting slab: {nb} (half in 1 layer: {h1}, half in 2 layers: {h2}) | contours at top: {nc} | void midpoints: {nv} | outside-hull: {no}</p>\n<div class=\"legend\"><span style=\"color:#999;\">■</span> mesh contour <span style=\"color:#1f77b4;\">■</span> outer <span style=\"color:#17becf;\">■</span> walls <span style=\"color:#9467bd;\">■</span> half-brick (dashed) <span style=\"color:#8c564b;\">■</span> staggered full <span style=\"color:#ff7f0e;\">■</span> top skin <span style=\"color:#d62728;\">●</span> in-void <span style=\"color:#ff7f0e;\">○</span> outside</div>\n{svg}\n<h2>Beads by role (intersecting this slab)</h2>\n<table><tr><th>role</th><th>color</th><th>count</th></tr>\n{rows}</table>\n<p>Rule: a half-layer bead is drawn in every integer slab it overlaps with positive area (eps 1e-9); touching a boundary with zero area does not count. Max two slabs per bead since height ≤ 1.5h &lt; 2h.</p>\n</body>\n</html>\n",
        want = want,
        stl = html_escape(stl_path),
        intent = html_escape(intent),
        lo = slab_lo,
        hi = slab_hi,
        h = h,
        zmin = z_min,
        total = total,
        nb = viz.len(),
        h1 = half_one,
        h2 = half_two,
        nc = contours.len(),
        nv = in_void,
        no = outside,
        svg = svg,
        rows = roles_rows,
    );

    fs::write(out_path, html).unwrap_or_else(|e| {
        eprintln!("error: cannot write {}: {}", out_path, e);
        std::process::exit(2);
    });
    eprintln!(
        "layer {} slab=({:.3},{:.3}] beads={} contours={} void={} outside={} wrote {}",
        want,
        slab_lo,
        slab_hi,
        viz.len(),
        contours.len(),
        in_void,
        outside,
        out_path
    );

    let _ = bead_span(&[(0.0, 0.0, 0.0, 0.0)]);
}
