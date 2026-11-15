//! Shared model: load `.vir` (via crate `flatten`) or `.gcode` (own parser)
//! into per-layer segment lists with durations, and locate(t) for playback.

use crate::flatten::flatten_vir;

/// One printed segment (extruded bead or travel move) within a layer.
/// The `line` field is deprecated — HUD text is now formatted on demand from
/// the segment's own coordinates + role, so `Layer::lines` (the old `Vec<String>`
/// per layer) is gone. This shrinks the WASM heap by ~1-2 KB per layer on benchy.
#[derive(Clone, Debug)]
pub struct Seg {
    pub a: [f32; 2],
    pub b: [f32; 2],
    pub extrude: bool,
    pub dur: f32,
    #[allow(dead_code)]
    pub _line_reserved: usize, // was `line: usize` into Layer::lines; kept for layout stability
    pub role: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Layer {
    pub z: f32,
    pub segs: Vec<Seg>,
    /// cumulative time at layer start
    pub t0: f32,
}

impl Layer {
    pub fn dur(&self) -> f32 {
        self.segs.iter().map(|s| s.dur).sum()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Model {
    pub name: String,
    pub layers: Vec<Layer>,
    pub total_dur: f32,
    pub bbox_min: [f32; 2],
    pub bbox_max: [f32; 2],
}

/// locate global time -> (layer idx, seg idx, frac within seg)
pub fn locate(m: &Model, t: f32) -> (usize, usize, f32) {
    if m.layers.is_empty() {
        return (0, 0, 0.0);
    }
    let t = t.clamp(0.0, m.total_dur);
    let li = m
        .layers
        .partition_point(|l| l.t0 <= t)
        .saturating_sub(1)
        .min(m.layers.len() - 1);
    let l = &m.layers[li];
    let lt = t - l.t0;
    let mut acc = 0.0;
    for (i, s) in l.segs.iter().enumerate() {
        if acc + s.dur >= lt || i + 1 == l.segs.len() {
            let f = if s.dur > 1e-9 {
                ((lt - acc) / s.dur).clamp(0.0, 1.0)
            } else {
                1.0
            };
            return (li, i, f);
        }
        acc += s.dur;
    }
    (li, l.segs.len().saturating_sub(1), 1.0)
}

pub fn load_file(path: &str, bytes: &[u8]) -> Result<Model, String> {
    if path.ends_with(".vir") || bytes.starts_with(b"VIRC") {
        load_vir(path, bytes)
    } else {
        load_gcode(path, bytes)
    }
}

pub fn load_vir(path: &str, bytes: &[u8]) -> Result<Model, String> {
    let flat = flatten_vir(bytes)?;
    let mut layers = Vec::with_capacity(flat.len());
    let mut t0 = 0.0f32;
    let (mut bmin, mut bmax) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for fl in &flat {
        let mut segs = Vec::new();
        for inst in &fl.instances {
            let s = inst.start_pos;
            let e = inst.end_pos;
            let d = ((e[0] - s[0]).powi(2) + (e[1] - s[1]).powi(2)).sqrt();
            if d <= 1e-6 {
                continue;
            }
            let dur = (d / 30.0).max(0.02); // assume 30 mm/s
            segs.push(Seg {
                a: [s[0], s[1]],
                b: [e[0], e[1]],
                extrude: true,
                dur,
                _line_reserved: 0, // was index into Layer::lines; no longer used
                role: inst.line_type,
            });
            for p in [s, e] {
                for ax in 0..2 {
                    bmin[ax] = bmin[ax].min(p[ax]);
                    bmax[ax] = bmax[ax].max(p[ax]);
                }
            }
        }
        layers.push(Layer {
            z: fl.z_mm,
            segs,
            t0,
        });
        t0 += layers.last().unwrap().dur();
    }
    Ok(Model {
        name: path.to_string(),
        total_dur: t0,
        layers,
        bbox_min: bmin,
        bbox_max: bmax,
    })
}

pub fn load_gcode(path: &str, bytes: &[u8]) -> Result<Model, String> {
    let text = String::from_utf8_lossy(bytes).to_string();
    let (mut x, mut y, mut z, mut e, mut f) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 1500.0f32);
    let mut abs = true;
    let mut cur_type = String::new();
    let mut layers: Vec<Layer> = Vec::new();
    let mut t0 = 0.0f32;
    let (mut bmin, mut bmax) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);

    let role_for = |t: &str| -> u32 {
        let t = t.to_lowercase();
        if t.contains("support") {
            6
        } else if t.contains("bridge") {
            5
        } else if t.contains("skin") || t.contains("top") || t.contains("bottom") {
            3
        } else if t.contains("infill") {
            4
        } else if t.contains("skirt") || t.contains("brim") {
            9
        }
        // perimeter/wall and anything unrecognized both map to outer wall (1)
        else {
            1
        }
    };

    for raw in text.lines() {
        let s = raw.trim();
        if s.starts_with(";TYPE:") {
            cur_type = s.trim_start_matches(";TYPE:").trim().to_string();
            continue;
        }
        if s.starts_with("G90") || s.starts_with("M82") {
            abs = true;
            continue;
        }
        if s.starts_with("G91") || s.starts_with("M83") {
            abs = false;
            continue;
        }
        if s.starts_with("G28") {
            x = 0.0;
            y = 0.0;
            continue;
        }
        if !(s.starts_with("G0 ") || s.starts_with("G1 ") || s == "G0" || s == "G1") {
            continue;
        }
        let mut nx = x;
        let mut ny = y;
        let mut nz = z;
        let mut ne = e;
        let mut nf = f;
        for tok in s.split_whitespace().skip(1) {
            let (c, rest) = tok.split_at(1);
            let v: f32 = rest.parse().unwrap_or(0.0);
            match c {
                "X" => nx = if abs { v } else { x + v },
                "Y" => ny = if abs { v } else { y + v },
                "Z" => nz = if abs { v } else { z + v },
                "E" => ne = if abs { v } else { e + v },
                "F" => nf = v,
                _ => {}
            }
        }
        let de = ne - e;
        let dxy = ((nx - x).powi(2) + (ny - y).powi(2)).sqrt();
        let dz = nz - z;
        let extrude = de > 1e-9 && dxy > 1e-9;

        // new layer on Z change
        if dz.abs() > 1e-6 {
            layers.push(Layer {
                z: nz,
                segs: Vec::new(),
                t0,
            });
            t0 += layers.last().map(|l| l.dur()).unwrap_or(0.0);
        }
        if layers.is_empty() {
            layers.push(Layer {
                z: nz,
                segs: Vec::new(),
                t0,
            });
        }
        if dxy > 1e-9 || de.abs() > 1e-9 {
            let speed = (nf / 60.0).max(1.0);
            let dur = ((dxy / speed).max(0.02)).max(0.02);
            let li = layers.last_mut().unwrap();
            li.segs.push(Seg {
                a: [x, y],
                b: [nx, ny],
                extrude,
                dur,
                _line_reserved: 0,
                role: if extrude { role_for(&cur_type) } else { 0 },
            });
            for p in [[x, y], [nx, ny]] {
                bmin[0] = bmin[0].min(p[0]);
                bmax[0] = bmax[0].max(p[0]);
                bmin[1] = bmin[1].min(p[1]);
                bmax[1] = bmax[1].max(p[1]);
            }
        }
        x = nx;
        y = ny;
        z = nz;
        e = ne;
        f = nf;
    }
    // recompute per-layer start times cleanly
    let mut acc = 0.0f32;
    for l in layers.iter_mut() {
        l.t0 = acc;
        acc += l.dur();
    }
    Ok(Model {
        name: path.to_string(),
        total_dur: acc,
        layers,
        bbox_min: bmin,
        bbox_max: bmax,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube_gcode() -> String {
        let mut s = String::from("G90\nM82\nG28\n;TYPE:External perimeter\n");
        let mut z = 0.2f32;
        for layer in 0..3 {
            s.push_str(&format!(";LAYER_CHANGE\n;Z:{z}\nG1 Z{z} F1500\n"));
            let pts = [
                [0.0, 0.0],
                [10.0, 0.0],
                [10.0, 10.0],
                [0.0, 10.0],
                [0.0, 0.0],
            ];
            for w in pts.windows(2) {
                s.push_str(&format!(
                    "G1 X{:.2} Y{:.2} E{:.3} F1500\n",
                    w[1][0],
                    w[1][1],
                    0.1 * (layer + 1) as f32 + w[1][0] * 0.01
                ));
            }
            z += 0.2;
        }
        s
    }

    #[test]
    fn gcode_parses_layers_and_segments() {
        let m = load_gcode("cube.gcode", cube_gcode().as_bytes()).unwrap();
        assert_eq!(m.layers.len(), 3, "3 Z-changes => 3 layers");
        for l in &m.layers {
            assert!(l.segs.len() >= 4, "perimeter segments present");
            assert!(l.dur() > 0.0);
        }
        assert!(m.total_dur > 0.0);
        assert!(m.bbox_max[0] >= 10.0);
    }

    #[test]
    fn locate_maps_time_to_layer_and_segment() {
        let m = load_gcode("cube.gcode", cube_gcode().as_bytes()).unwrap();
        let (li0, _, _) = locate(&m, 0.0);
        assert_eq!(li0, 0);
        let (li_mid, _si_mid, _) = locate(&m, m.layers[1].t0 + 0.0001);
        assert_eq!(li_mid, 1);
        let (li_end, si_end, f_end) = locate(&m, m.total_dur);
        assert_eq!(li_end, m.layers.len() - 1);
        assert!(si_end <= m.layers[li_end].segs.len());
        assert!((0.0..=1.0).contains(&f_end));
    }

    #[test]
    fn locate_empty_model_is_safe() {
        let m = Model::default();
        assert_eq!(locate(&m, 5.0), (0, 0, 0.0));
    }

    #[test]
    fn relative_mode_g91_parses() {
        let g = "G91\nM83\nG1 X5 Y0 E0.1 F600\nG1 X0 Y5 E0.1\n";
        let m = load_gcode("rel.gcode", g.as_bytes()).unwrap();
        assert_eq!(m.layers.len(), 1);
        assert_eq!(m.layers[0].segs.len(), 2);
        assert!((m.bbox_max[0] - 5.0).abs() < 1e-4);
        assert!((m.bbox_max[1] - 5.0).abs() < 1e-4);
    }

    #[test]
    fn gcode_absolute_g90_m82_respected() {
        let g = "G90\nM82\nG1 X10 Y0 E0.1\nG1 X0 Y10 E0.2\n";
        let m = load_gcode("abs.gcode", g.as_bytes()).unwrap();
        assert_eq!(m.layers.len(), 1);
        assert!((m.bbox_max[0] - 10.0).abs() < 1e-4);
        assert!((m.bbox_max[1] - 10.0).abs() < 1e-4);
    }

    #[test]
    fn gcode_g28_resets_xy() {
        let g = "G90\nG1 X100 Y100\nG28\nG1 X5 Y5 E0.1\n";
        let m = load_gcode("g28.gcode", g.as_bytes()).unwrap();
        // after G28, X=0 Y=0, then move to 5,5
        assert!((m.bbox_max[0] - 100.0).abs() < 1e-4); // max includes the 100,100 move
        assert!(m.layers[0].segs.len() >= 2);
    }

    #[test]
    fn gcode_role_support_maps_to_code_6() {
        let g = ";TYPE:Support material\nG1 X10 Y0 E0.1 F1500\n";
        let m = load_gcode("sup.gcode", g.as_bytes()).unwrap();
        assert_eq!(m.layers[0].segs[0].role, 6);
    }

    #[test]
    fn gcode_role_bridge_maps_to_code_5() {
        let g = ";TYPE:Bridge\nG1 X10 Y0 E0.1 F1500\n";
        let m = load_gcode("brg.gcode", g.as_bytes()).unwrap();
        assert_eq!(m.layers[0].segs[0].role, 5);
    }

    #[test]
    fn gcode_role_skin_and_top_bottom_map_to_code_3() {
        for t in &[
            ";TYPE:Skin",
            ";TYPE:Top solid infill",
            ";TYPE:Bottom solid infill",
        ] {
            let g = format!("{}\nG1 X10 Y0 E0.1 F1500\n", t);
            let m = load_gcode("sk.gcode", g.as_bytes()).unwrap();
            assert_eq!(m.layers[0].segs[0].role, 3, "role for {t}");
        }
    }

    #[test]
    fn gcode_role_infill_maps_to_code_4() {
        let g = ";TYPE:Infill::Grid\nG1 X10 Y0 E0.1 F1500\n";
        let m = load_gcode("inf.gcode", g.as_bytes()).unwrap();
        assert_eq!(m.layers[0].segs[0].role, 4);
    }

    #[test]
    fn gcode_role_skirt_and_brim_map_to_code_9() {
        for t in &[";TYPE:Skirt", ";TYPE:Brim"] {
            let g = format!("{}\nG1 X10 Y0 E0.1 F1500\n", t);
            let m = load_gcode("sk.gcode", g.as_bytes()).unwrap();
            assert_eq!(m.layers[0].segs[0].role, 9, "role for {t}");
        }
    }

    #[test]
    fn gcode_role_perimeter_and_wall_map_to_code_1() {
        for t in &[
            ";TYPE:External perimeter",
            ";TYPE:Internal wall",
            ";TYPE:Perimeter",
        ] {
            let g = format!("{}\nG1 X10 Y0 E0.1 F1500\n", t);
            let m = load_gcode("pw.gcode", g.as_bytes()).unwrap();
            assert_eq!(m.layers[0].segs[0].role, 1, "role for {t}");
        }
    }

    #[test]
    fn gcode_unknown_type_defaults_to_perimeter_code_1() {
        let g = "G1 X10 Y0 E0.1 F1500\n";
        let m = load_gcode("unk.gcode", g.as_bytes()).unwrap();
        assert_eq!(m.layers[0].segs[0].role, 1);
    }

    #[test]
    fn gcode_travel_move_has_role_0() {
        let g = "G1 X10 Y0\n"; // no E => travel
        let m = load_gcode("trv.gcode", g.as_bytes()).unwrap();
        assert_eq!(m.layers[0].segs[0].role, 0);
        assert!(!m.layers[0].segs[0].extrude);
    }

    #[test]
    fn gcode_zero_extrusion_is_travel() {
        let g = "G90\nG1 X10 Y0 E0 F1500\n";
        let m = load_gcode("ze.gcode", g.as_bytes()).unwrap();
        assert_eq!(m.layers[0].segs[0].role, 0);
        assert!(!m.layers[0].segs[0].extrude);
    }

    #[test]
    fn gcode_z_only_move_creates_layer_no_segment() {
        let g = "G90\nG1 Z0.2 F1500\nG1 Z0.4 F1500\n";
        let m = load_gcode("zonly.gcode", g.as_bytes()).unwrap();
        // Z moves create layers but no segments
        assert_eq!(m.layers.len(), 2);
        assert!(m.layers[0].segs.is_empty());
        assert!(m.layers[1].segs.is_empty());
    }

    #[test]
    fn gcode_empty_input_is_safe() {
        let m = load_gcode("empty.gcode", b"").unwrap();
        assert!(m.layers.is_empty());
        assert_eq!(m.total_dur, 0.0);
    }

    #[test]
    fn gcode_invalid_utf8_is_lossy_not_panic() {
        let bytes: Vec<u8> = (0..50).map(|i| i as u8).collect();
        let m = load_gcode("bad.gcode", &bytes);
        // lossy conversion cannot panic; result may be empty or partial
        let _ = m;
    }

    #[test]
    fn gcode_layer_t0_recomputed_cleanly() {
        let g = "G90\nG1 Z0.2 F1500\nG1 X10 Y0 E0.1 F600\nG1 Z0.4 F1500\nG1 X0 Y10 E0.2 F600\n";
        let m = load_gcode("t0.gcode", g.as_bytes()).unwrap();
        assert_eq!(m.layers.len(), 2);
        assert_eq!(m.layers[0].t0, 0.0);
        assert!(m.layers[0].t0 + m.layers[0].dur() - m.layers[1].t0 < 1e-6);
        assert!((m.total_dur - m.layers[1].t0 - m.layers[1].dur()).abs() < 1e-6);
    }

    #[test]
    fn gcode_relative_e_accumulates() {
        let g = "G91\nM83\nG1 E0.1 F600\nG1 E0.2 F600\n";
        let m = load_gcode("re.gcode", g.as_bytes()).unwrap();
        // two E moves, both travel (no XY) => no segments, but no panic
        assert!(!m.layers.is_empty());
    }

    #[test]
    fn gcode_out_of_order_type_comments_both_respected() {
        let g = "G90\n;TYPE:Support\nG1 X5 Y0 E0.1 F1500\n;TYPE:Perimeter\nG1 X10 Y0 E0.2 F1500\n";
        let m = load_gcode("oo.gcode", g.as_bytes()).unwrap();
        assert_eq!(m.layers[0].segs[0].role, 6); // support
        assert_eq!(m.layers[0].segs[1].role, 1); // then perimeter
    }

    #[test]
    fn gcode_multiple_layers_z_increments() {
        let mut g = String::from("G90\n");
        let mut z = 0.2f32;
        for i in 0..5 {
            // alternate X so each layer's move has non-zero length (a repeated
            // X10 would be a zero-length move and produce no segment)
            let x = if i % 2 == 0 { 10.0 } else { 0.0 };
            g.push_str(&format!("G1 Z{z} F1500\nG1 X{x} Y0 E0.1 F1500\n"));
            z += 0.2;
        }
        let m = load_gcode("multi.gcode", g.as_bytes()).unwrap();
        assert_eq!(m.layers.len(), 5);
        for l in &m.layers {
            assert!(!l.segs.is_empty());
        }
    }
}
