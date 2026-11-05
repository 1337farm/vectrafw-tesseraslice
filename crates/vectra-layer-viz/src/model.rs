//! Shared model: load `.vir` (via crate `flatten`) or `.gcode` (own parser)
//! into per-layer segment lists with durations, and locate(t) for playback.

use crate::flatten::flatten_vir;

#[derive(Clone, Debug)]
pub struct Seg {
    pub a: [f32; 2],
    pub b: [f32; 2],
    pub extrude: bool,
    pub dur: f32,
    pub line: usize, // index into Layer::lines
    pub role: u32,
}

#[derive(Clone, Debug, Default)]
pub struct Layer {
    pub z: f32,
    pub segs: Vec<Seg>,
    pub lines: Vec<String>,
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
            let f = if s.dur > 1e-9 { ((lt - acc) / s.dur).clamp(0.0, 1.0) } else { 1.0 };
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
        let mut lines = Vec::new();
        for inst in &fl.instances {
            let s = inst.start_pos;
            let e = inst.end_pos;
            let d = ((e[0] - s[0]).powi(2) + (e[1] - s[1]).powi(2)).sqrt();
            if d <= 1e-6 {
                continue;
            }
            let dur = (d / 30.0).max(0.02); // assume 30 mm/s
            let li = lines.len();
            lines.push(format!(
                "PKT z={:.2} role={} ({:.2},{:.2})->({:.2},{:.2}) w={:.2} h={:.2}",
                fl.z_mm, inst.line_type, s[0], s[1], e[0], e[1], inst.extrusion_width, inst.layer_height
            ));
            segs.push(Seg {
                a: [s[0], s[1]],
                b: [e[0], e[1]],
                extrude: true,
                dur,
                line: li,
                role: inst.line_type,
            });
            for p in [s, e] {
                for ax in 0..2 {
                    bmin[ax] = bmin[ax].min(p[ax]);
                    bmax[ax] = bmax[ax].max(p[ax]);
                }
            }
        }
        layers.push(Layer { z: fl.z_mm, segs, lines, t0 });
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
        if t.contains("support") { 6 }
        else if t.contains("bridge") { 5 }
        else if t.contains("skin") || t.contains("top") || t.contains("bottom") { 3 }
        else if t.contains("infill") { 4 }
        else if t.contains("skirt") || t.contains("brim") { 9 }
        else if t.contains("perimeter") || t.contains("wall") { 1 }
        else { 1 }
    };

    for raw in text.lines() {
        let s = raw.trim();
        if s.starts_with(";TYPE:") {
            cur_type = s.trim_start_matches(";TYPE:").trim().to_string();
            continue;
        }
        if s.starts_with("G90") || s.starts_with("M82") { abs = true; continue; }
        if s.starts_with("G91") || s.starts_with("M83") { abs = false; continue; }
        if s.starts_with("G28") { x = 0.0; y = 0.0; continue; }
        if !(s.starts_with("G0 ") || s.starts_with("G1 ") || s == "G0" || s == "G1") {
            continue;
        }
        let mut nx = x; let mut ny = y; let mut nz = z; let mut ne = e; let mut nf = f;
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
            layers.push(Layer { z: nz, segs: Vec::new(), lines: Vec::new(), t0 });
            t0 += layers.last().map(|l| l.dur()).unwrap_or(0.0);
        }
        if layers.is_empty() {
            layers.push(Layer { z: nz, segs: Vec::new(), lines: Vec::new(), t0 });
        }
        if dxy > 1e-9 || de.abs() > 1e-9 {
            let speed = (nf / 60.0).max(1.0);
            let dur = ((dxy / speed).max(0.02)).max(0.02);
            let li = layers.last_mut().unwrap();
            let line = li.lines.len();
            li.lines.push(raw.to_string());
            li.segs.push(Seg {
                a: [x, y],
                b: [nx, ny],
                extrude,
                dur,
                line,
                role: if extrude { role_for(&cur_type) } else { 0 },
            });
            for p in [[x, y], [nx, ny]] {
                bmin[0] = bmin[0].min(p[0]); bmax[0] = bmax[0].max(p[0]);
                bmin[1] = bmin[1].min(p[1]); bmax[1] = bmax[1].max(p[1]);
            }
        }
        x = nx; y = ny; z = nz; e = ne; f = nf;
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
            let pts = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0], [0.0, 0.0]];
            for w in pts.windows(2) {
                s.push_str(&format!(
                    "G1 X{:.2} Y{:.2} E{:.3} F1500\n",
                    w[1][0], w[1][1], 0.1 * (layer + 1) as f32 + w[1][0] * 0.01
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
            assert_eq!(l.segs.len(), l.lines.len());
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
        let (li_mid, si_mid, _) = locate(&m, m.layers[1].t0 + 0.0001);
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
}
