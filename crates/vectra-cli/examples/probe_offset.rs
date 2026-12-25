//! Debug tool: report why concentric wall offsets fail for one benchy layer's contours.
use tessera_slicer::mesh_slicer::{
    stitch_segments_topological_fixed_point, ActiveSweepPlaneHorizon,
};
use tessera_slicer::polygon_clipper::{generate_multiwall_perimeters, offset_polygon_contour};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let a: Vec<String> = std::env::args().collect();
    let stl = std::fs::read(a.get(1).ok_or("missing stl arg")?)?;
    let layer: u32 = a.get(2).ok_or("missing layer arg")?.parse()?;
    let h: f64 = a.get(3).ok_or("missing h arg")?.parse()?;
    if a.len() > 4 {
        let txt = std::fs::read_to_string(&a[4])?;
        let v: Vec<[f64; 2]> = txt
            .lines()
            .filter_map(|l| {
                let mut it = l.split(' ');
                let x = it.next()?.parse().ok()?;
                let y = it.next()?.parse().ok()?;
                Some([x, y])
            })
            .collect();
        let n = v.len();
        for i in 0..n {
            let (p, q) = (v[i], v[if i + 1 == n { 0 } else { i + 1 }]);
            let d = ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt();
            if d < 0.2 {
                println!("short edge {i}: {d:.5} at {:?}", p);
            }
        }
        let c = tessera_slicer::mesh_slicer::PolygonContour2D {
            vertices: v,
            signed_area_mm2: 0.0,
        };
        for area in [0.0, 580.12, -580.12] {
            let cc = tessera_slicer::mesh_slicer::PolygonContour2D {
                vertices: c.vertices.clone(),
                signed_area_mm2: area,
            };
            let (w, i) = generate_multiwall_perimeters(&cc, 4, 0.42);
            println!(
                "stored area {area}: multiwall -> walls={} infill={}",
                w.len(),
                i.is_some()
            );
            for (k, p) in w.iter().enumerate() {
                let (mut x0, mut x1, mut y0, mut y1) = (f64::MAX, f64::MIN, f64::MAX, f64::MIN);
                for v in &p.vertices {
                    x0 = x0.min(v[0]);
                    x1 = x1.max(v[0]);
                    y0 = y0.min(v[1]);
                    y1 = y1.max(v[1]);
                }
                println!(
                    "  wall {k}: n={} area={:.2} bbox=({x0:.2},{x1:.2},{y0:.2},{y1:.2})",
                    p.vertices.len(),
                    p.signed_area_mm2
                );
            }
        }
        for k in 0..5 {
            let r = offset_polygon_contour(&c, -(k as f64 + 0.5) * 0.42, 2.5);
            println!("exact contour offset k={k}: {}", r.is_some());
        }
        return Ok(());
    }
    let (mut tris, _) = vectra_cli::ingest_and_autocenter_mesh(&stl)?;
    tris.sort_unstable_by_key(|t| t.z_min_um());
    let zmin = tris.iter().map(|t| t.z_min_um()).min().ok_or("empty mesh")? as f64 / 1000.0;
    let mut hz = ActiveSweepPlaneHorizon::new();
    for l in 0..=layer {
        let z = zmin + (l as f64 + 1.0) * h;
        let segs = hz.advance_and_slice(&tris, z);
        let cnts = stitch_segments_topological_fixed_point(&segs);
        if l != layer {
            continue;
        }
        println!("layer {} z={:.3}: {} contours", l, z, cnts.len());
        for (ci, c) in cnts.iter().enumerate() {
            let n = c.vertices.len();
            let mut minlen = f64::MAX;
            let mut short = 0;
            for i in 0..n {
                let p = c.vertices[i];
                let q = c.vertices[if i + 1 == n { 0 } else { i + 1 }];
                let d = ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt();
                minlen = minlen.min(d);
                if d < 1.0 {
                    println!("    edge {i}: len={d:.5} p={:?} q={:?}", p, q);
                    short += 1;
                }
            }
            let (w, inf) = generate_multiwall_perimeters(c, 4, 0.42);
            println!("  contour {ci}: n={n} area={:.2} minEdge={:.4} edges<0.1mm={short} -> walls={} infill={}", c.signed_area_mm2, minlen, w.len(), inf.is_some());
            for k in 0..5 {
                let r = offset_polygon_contour(c, -(k as f64 + 0.5) * 0.42, 2.5);
                println!("     offset k={k}: {}", r.is_some());
            }
        }
    }
    Ok(())
}
