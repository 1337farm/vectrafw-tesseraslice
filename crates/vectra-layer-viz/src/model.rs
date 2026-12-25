//! Shared model: load `.vir` (via crate `flatten`) or `.gcode` (own parser)
//! into per-layer segment lists with durations, and locate(t) for playback.

use crate::flatten::{flatten_prefix_layer, flatten_vir, flatten_vir_range, FlatLayer};
use tessera_export::vir_container::VirPrefix;

/// One printed segment (extruded bead or travel move) within a layer.
/// The `line` field is deprecated — HUD text is now formatted on demand from
/// the segment's own coordinates + role, so `Layer::lines` (the old `Vec<String>`
/// per layer) is gone. This shrinks the WASM heap by ~1-2 KB per layer on benchy.
///
/// Heat fields (`temp_c`, `fan_01`, `heal_dh`, `pressure_mpa`) feed the
/// visualization heatmap modes (baked to linear RGB by `viz::heat_albedo`).
/// `.vir` fills them from packet telemetry + the bead-physics port; `.gcode`
/// fills them with parser defaults (215 °C nozzle, layer-ramped fan) run
/// through the same physics so both formats heat-tint identically.
#[derive(Clone, Debug)]
pub struct Seg {
    pub a: [f32; 2],
    pub b: [f32; 2],
    pub extrude: bool,
    pub dur: f32,
    /// Bit-packed retraction/wipe metadata recorded from `.gcode`/`.vir` (`0` = unset):
    /// bits `0..=11` = retraction length in 0.01 mm (`0..=40.95 mm`),
    /// bit `12` = guillotine wipe before travel, bit `13` = explicit retraction recorded.
    pub _line_reserved: usize,
    pub role: u32,
    /// Bead temperature °C (mid-span, decay-simulated from nozzle + fan + Z).
    pub temp_c: f32,
    /// Part-fan duty 0..1.
    pub fan_01: f32,
    /// De Gennes weld-healing index 0..1.
    pub heal_dh: f32,
    /// Carreau-Yasuda-Bagley backpressure MPa.
    pub pressure_mpa: f32,
    /// Bead width mm (span width at tessellation; nominal 0.42 for gcode).
    pub width_mm: f32,
    /// Layer/bead height mm (nominal 0.2 for gcode).
    pub height_mm: f32,
}

/// Pack retraction distance (mm) and wipe flag into `Seg::_line_reserved`.
#[inline]
pub fn pack_retract_meta(retract_mm: f32, wiped: bool, has_retract: bool) -> usize {
    let q = if retract_mm.is_finite() {
        (retract_mm.clamp(0.0, 40.95) * 100.0 + 0.5) as usize & 0x0FFF
    } else {
        0
    };
    q | ((wiped as usize) << 12) | ((has_retract as usize) << 13)
}

impl Seg {
    /// Decode `(has_explicit_retract, retract_mm, wiped)` from `_line_reserved`.
    #[inline]
    pub fn retract_meta(&self) -> (bool, f32, bool) {
        let m = self._line_reserved;
        ((m & (1 << 13)) != 0, (m & 0x0FFF) as f32 * 0.01, (m & (1 << 12)) != 0)
    }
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
    let layers = flat_layers_to_records(&flat);
    Ok(assemble_vir_model(path, layers))
}

/// One chunk of `.vir` layers as [`Layer`] records with `t0 = 0` (running
/// times are assigned by [`assemble_vir_model`] after the final z-sort).
/// Used by the chunked WASM loader; `load_vir` above is the atomic path
/// through the same helpers so both agree exactly.
pub fn vir_layer_records(bytes: &[u8], start: u32, count: u32) -> Result<Vec<Layer>, String> {
    let flat = flatten_vir_range(bytes, start, count)?;
    Ok(flat_layers_to_records(&flat))
}

/// Total layer count of a `.vir` container (0 on invalid input — the
/// chunked loader surfaces the real parse error from `vir_layer_records`).
pub fn vir_layer_count(bytes: &[u8]) -> u32 {
    tessera_export::vir_container::VirReader::open(bytes)
        .map(|r| r.layer_count())
        .unwrap_or(0)
}

/// Parse ONE layer from a partially-downloaded container for the streaming
/// loader: same tessellation worker as every other path (via
/// [`flatten_prefix_layer`]), so streamed layers are byte-identical to the
/// atomic parse. `prev_z_mm` is the running elevation from previously
/// streamed layers (0.0 before layer 0); returns the [`Layer`] record plus
/// the new running elevation for the next call.
pub fn vir_prefix_layer_record(
    prefix: &VirPrefix,
    layer: u32,
    prev_z_mm: f32,
) -> Result<(Layer, f32), String> {
    let (flat, next_prev) = flatten_prefix_layer(prefix, layer, prev_z_mm)?;
    let mut recs = flat_layers_to_records(&[flat]);
    recs.pop().map(|r| (r, next_prev)).ok_or_else(|| format!("vir: prefix layer {layer} vanished"))
}

fn flat_layers_to_records(flat: &[FlatLayer]) -> Vec<Layer> {
    let mut layers = Vec::with_capacity(flat.len());
    for fl in flat {
        let mut segs = Vec::with_capacity(fl.playback.len());
        for playback in &fl.playback {
            let s = playback.start_pos;
            let e = playback.end_pos;
            segs.push(Seg {
                a: [s[0], s[1]],
                b: [e[0], e[1]],
                // Jump-derived travels ride the same playback lane as beads
                // (dur = beads + travels); viz keys travel rendering/HUD/pick
                // off this flag, never off `role`/`line_type` alone.
                extrude: playback.extrude,
                dur: playback.duration_secs,
                _line_reserved: pack_retract_meta(
                    playback.retract_mm,
                    playback.wiped,
                    playback.has_retract,
                ),
                role: playback.role,
                temp_c: playback.temp_c,
                fan_01: playback.fan_01,
                heal_dh: playback.heal_dh,
                pressure_mpa: playback.pressure_mpa,
                width_mm: playback.width_mm,
                height_mm: playback.height_mm,
            });
        }
        layers.push(Layer {
            z: fl.z_mm,
            segs,
            t0: 0.0,
        });
    }
    layers
}

/// Assemble [`Layer`] records into a [`Model`]: stable z-sort (bottom
/// layer first — same contract as `flatten_vir`), running `t0`, 2D bbox
/// union over segment endpoints, total duration. Sorting is stable so
/// equal-z layers keep file order.
pub fn assemble_vir_model(name: &str, mut layers: Vec<Layer>) -> Model {
    layers.sort_by(|a, b| a.z.partial_cmp(&b.z).unwrap_or(std::cmp::Ordering::Equal));
    let (mut bmin, mut bmax) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    let mut t0 = 0.0f32;
    for l in layers.iter_mut() {
        l.t0 = t0;
        t0 += l.dur();
        for s in &l.segs {
            for p in [s.a, s.b] {
                for ax in 0..2 {
                    bmin[ax] = bmin[ax].min(p[ax]);
                    bmax[ax] = bmax[ax].max(p[ax]);
                }
            }
        }
    }
    Model {
        name: name.to_string(),
        total_dur: t0,
        layers,
        bbox_min: bmin,
        bbox_max: bmax,
    }
}

/// Incrementally append newly parsed `.vir` layers onto an existing [`Model`].
/// Fast path (monotonic non-decreasing Z, the standard `.vir` container order):
/// O(new_layers) — assigns running `t0`, extends `total_dur` and 2D bbox, and
/// returns `true`. Fallback (out-of-order Z): re-sorts and recomputes `t0` +
/// bbox cleanly, returning `false` so callers know to rebuild cached prefixes.
pub fn append_vir_layers(model: &mut Model, mut new_layers: Vec<Layer>) -> bool {
    if new_layers.is_empty() {
        return true;
    }
    let mut last_z = model.layers.last().map(|l| l.z).unwrap_or(f32::NEG_INFINITY);
    let mut monotonic = true;
    for l in &new_layers {
        if l.z < last_z {
            monotonic = false;
            break;
        }
        last_z = l.z;
    }
    if monotonic {
        let mut t0 = model.total_dur;
        if model.layers.is_empty() {
            model.bbox_min = [f32::INFINITY; 2];
            model.bbox_max = [f32::NEG_INFINITY; 2];
        }
        for l in new_layers.iter_mut() {
            l.t0 = t0;
            t0 += l.dur();
            for s in &l.segs {
                for p in [s.a, s.b] {
                    for ax in 0..2 {
                        model.bbox_min[ax] = model.bbox_min[ax].min(p[ax]);
                        model.bbox_max[ax] = model.bbox_max[ax].max(p[ax]);
                    }
                }
            }
        }
        model.total_dur = t0;
        model.layers.extend(new_layers);
        true
    } else {
        let mut all = std::mem::take(&mut model.layers);
        all.extend(new_layers);
        let name = std::mem::take(&mut model.name);
        *model = assemble_vir_model(&name, all);
        false
    }
}

#[inline]
fn contains_ascii_ci(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() {
        return true;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

pub fn load_gcode(path: &str, bytes: &[u8]) -> Result<Model, String> {
    let lossy;
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s,
        Err(_) => {
            lossy = String::from_utf8_lossy(bytes);
            lossy.as_ref()
        }
    };
    let (mut x, mut y, mut z, mut e, mut f) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 1500.0f32);
    // XYZ and E positioning modes are independent: G90/G91 select XYZ
    // absolute/relative, M82/M83 select E absolute/relative (M83 "extruder
    // relative mode" is what PrusaSlicer emits alongside G90). A single shared
    // flag misreads every Prusa file: after M83 all of XYZ was treated as
    // relative, so coordinates accumulated without bound (observed bbox_max X
    // ~245959 on a 235mm-wide model) and the headless camera fit framed empty
    // space. G90/G91 still set both (Marlin behavior) so bare G91 files keep
    // working; M82/M83 then override E only (last writer wins per group).
    let (mut abs_xyz, mut abs_e) = (true, true);
    // A new layer starts only on an *extruding* move materially above the
    // current layer. Splitting on every Z change fragments layers on Z-hop
    // files (Prusa lifts +0.6 and drops back per travel: ref_cube.gcode went
    // from 44 real layers to 153 slivers, most travel-only, so the preview
    // showed clear-color). Hop travels join the current layer and render at
    // its Z — correct for a preview. EPS sits below the finest FDM step
    // (~0.05) and above spiral-vase per-move rise (~0.002); micro-tower
    // spiral prints may merge — documented limitation.
    let mut cur_type = String::new();
    let mut layers: Vec<Layer> = Vec::new();
    let mut t0 = 0.0f32;
    let (mut bmin, mut bmax) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);

    let role_for = |t: &str| -> u32 {
        if contains_ascii_ci(t, "support") {
            6
        } else if contains_ascii_ci(t, "bridge") {
            5
        } else if contains_ascii_ci(t, "skin")
            || contains_ascii_ci(t, "top")
            || contains_ascii_ci(t, "bottom")
        {
            3
        } else if contains_ascii_ci(t, "infill") {
            4
        } else if contains_ascii_ci(t, "skirt") || contains_ascii_ci(t, "brim") {
            9
        }
        // perimeter/wall and anything unrecognized both map to outer wall (1)
        else {
            1
        }
    };

    let mut retracted_mm = 0.0f32;
    for raw in text.lines() {
        let s = raw.trim();
        if s.starts_with(";TYPE:") {
            cur_type.clear(); cur_type.push_str(s.trim_start_matches(";TYPE:").trim());
            continue;
        }
        if s.starts_with("G10") {
            retracted_mm = (retracted_mm + 0.8).min(20.0);
            continue;
        }
        if s.starts_with("G11") {
            retracted_mm = 0.0;
            continue;
        }
        if s.starts_with("G90") {
            abs_xyz = true;
            abs_e = true;
            continue;
        }
        if s.starts_with("G91") {
            abs_xyz = false;
            abs_e = false;
            continue;
        }
        if s.starts_with("M82") {
            abs_e = true;
            continue;
        }
        if s.starts_with("M83") {
            abs_e = false;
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
                "X" => nx = if abs_xyz { v } else { x + v },
                "Y" => ny = if abs_xyz { v } else { y + v },
                "Z" => nz = if abs_xyz { v } else { z + v },
                "E" => ne = if abs_e { v } else { e + v },
                "F" => nf = v,
                _ => {}
            }
        }
        let de = ne - e;
        if de < -1e-6 {
            retracted_mm = (retracted_mm - de).min(40.0);
        } else if de > 1e-6 {
            retracted_mm = (retracted_mm - de).max(0.0);
        }
        let dx = nx - x;
        let dy = ny - y;
        let dxy_sq = dx * dx + dy * dy;
        let extrude = de > 1e-9 && dxy_sq > 1e-18;

        // Layer split: extrusion at a materially different Z (see EPS note at
        // `abs_xyz` declaration). Travels — including Z-hop lift/drop pairs —
        // never split; they join the current layer. A layer with no extrusion
        // yet (staging `G0 Z40`, purge approach) adopts its first extrusion's
        // Z instead of forking a layer per staging move.
        const LAYER_SPLIT_EPS: f32 = 0.03;
        if extrude {
            if let Some(last) = layers.last_mut() {
                let top_z = last.z;
                if (nz - top_z).abs() > LAYER_SPLIT_EPS {
                    if last.segs.iter().all(|s| !s.extrude) {
                        last.z = nz;
                    } else if nz > top_z + LAYER_SPLIT_EPS {
                        t0 += last.dur();
                        layers.push(Layer {
                            z: nz,
                            segs: Vec::new(),
                            t0,
                        });
                    }
                    // Extrusion below the current Z joins it (preview-safe).
                }
            }
        }
        if dxy_sq > 1e-18 || de.abs() > 1e-9 {
            if layers.is_empty() {
                layers.push(Layer {
                    z: nz,
                    segs: Vec::new(),
                    t0,
                });
            }
            let dxy = dxy_sq.sqrt();
            let speed = (nf / 60.0).max(1.0);
            let dur = (dxy / speed).max(0.02);
            let layer_idx = layers.len().saturating_sub(1);
            let Some(li) = layers.last_mut() else {
                continue;
            };
            // Heat fields: same bead-physics port as `.vir` (nominal 0.42 x
            // 0.2 bead, 215 °C nozzle, 60 °C bed / 25 °C ambient inside).
            // Fan follows the legacy layer ramp (0 off, full by layer 3).
            let fan_01 = if layer_idx == 0 {
                0.0
            } else {
                (255.0 * layer_idx as f32 / 3.0).min(255.0) / 255.0
            };
            let (temp_c, heal_dh, pressure_mpa) = if extrude {
                crate::viz::bead_physics(speed, 0.42, 0.2, dur, fan_01, 215.0, nz)
            } else {
                (25.0, 0.0, 0.0)
            };
            li.segs.push(Seg {
                a: [x, y],
                b: [nx, ny],
                extrude,
                dur,
                _line_reserved: if !extrude {
                    pack_retract_meta(retracted_mm, false, true)
                } else {
                    0
                },
                role: if extrude { role_for(&cur_type) } else { 0 },
                temp_c,
                fan_01,
                heal_dh,
                pressure_mpa,
                width_mm: 0.42,
                height_mm: 0.2,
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
    fn gcode_m83_leaves_xyz_absolute_with_relative_e() {
        // PrusaSlicer header: G90 (XYZ absolute) + M83 (E relative). The old
        // single-flag parser treated XYZ as relative after M83, accumulating
        // coordinates without bound (bbox_max X ~245959 on ref_cube.gcode).
        let g = "G90\nM83\nG1 X10 Y0 E0.5\nG1 X20 Y5 E0.5\n";
        let m = load_gcode("m83.gcode", g.as_bytes()).unwrap();
        assert!((m.bbox_max[0] - 20.0).abs() < 1e-4, "bbox {:?}", m.bbox_max);
        assert!((m.bbox_max[1] - 5.0).abs() < 1e-4, "bbox {:?}", m.bbox_max);
        assert_eq!(m.layers[0].segs.len(), 2);
        // both moves extrude relative 0.5 and count as extrusion
        assert!(m.layers[0].segs.iter().all(|s| s.extrude));
    }

    #[test]
    fn gcode_m82_after_m83_restores_absolute_e() {
        let g = "G90\nM83\nG1 X10 Y0 E1.0\nM82\nG1 X20 Y0 E1.5\n";
        let m = load_gcode("m82.gcode", g.as_bytes()).unwrap();
        assert!((m.bbox_max[0] - 20.0).abs() < 1e-4, "bbox {:?}", m.bbox_max);
        assert!(m.layers[0].segs.iter().all(|s| s.extrude));
    }

    #[test]
    fn gcode_g91_stays_fully_relative() {
        // Bare G91 (no M-codes) keeps the legacy all-relative behavior.
        let g = "G91\nG1 X10 Y0 E0.5\nG1 X10 Y0 E0.5\n";
        let m = load_gcode("rel.gcode", g.as_bytes()).unwrap();
        assert!((m.bbox_max[0] - 20.0).abs() < 1e-4, "bbox {:?}", m.bbox_max);
        assert!(m.layers[0].segs.iter().all(|s| s.extrude));
    }

    #[test]
    fn gcode_zhop_travels_do_not_split_layers() {
        // Prusa Z-hop: lift +0.6 / drop back around travels mid-layer. The old
        // split-on-any-Z-change made one sliver per hop (ref_cube: 153 layers
        // vs 44 real, most travel-only, preview blank). Hops join the layer.
        let g = concat!(
            "G90\nM83\n",
            "G1 Z0.228 F720\n",
            ";TYPE:Perimeter\n",
            "G1 X10 Y0 E0.3\n",
            "G1 E-0.7 F2700\n",   // retract
            "G1 Z0.828 F720\n",    // hop lift (travel)
            "G1 X20 Y0 F21000\n",  // hop travel
            "G1 Z0.228 F720\n",    // hop drop (travel)
            "G1 E0.7 F1500\n",     // unretract
            "G1 X20 Y10 E0.3\n",
        );
        let m = load_gcode("hop.gcode", g.as_bytes()).unwrap();
        assert_eq!(m.layers.len(), 1, "layers: {:?}", m.layers.len());
        assert!((m.layers[0].z - 0.228).abs() < 1e-4);
        assert_eq!(m.layers[0].segs.iter().filter(|s| s.extrude).count(), 2);
    }

    #[test]
    fn gcode_extrusion_at_higher_z_starts_layer() {
        let g = "G90\nM83\nG1 Z0.228\nG1 X10 Y0 E0.3\nG1 Z0.456\nG1 X20 Y0 E0.3\n";
        let m = load_gcode("step.gcode", g.as_bytes()).unwrap();
        assert_eq!(m.layers.len(), 2);
        assert!((m.layers[1].z - 0.456).abs() < 1e-4);
    }

    #[test]
    fn gcode_prologue_staging_adopts_first_extrusion_z() {
        // Start gcode stages at Z40 then purges/prints near the bed. The old
        // code pinned layer 0 at the staging Z and never split downward.
        let g = concat!(
            "G90\nM83\n",
            "G0 Z40 F10000\n",
            "G0 X235 Z0.2 F500\n", // purge approach (travel)
            "G1 E5 X230 Z0.2 F500\n", // purge extrusion: adopts z=0.2
            "G1 Z0.228 F720\n",
            "G1 X10 Y0 E0.3\n", // first-layer extrusion joins (within EPS)
            "G1 Z0.456 F720\n",
            "G1 X20 Y0 E0.3\n", // real step: new layer
        );
        let m = load_gcode("prologue.gcode", g.as_bytes()).unwrap();
        assert_eq!(m.layers.len(), 2, "zs: {:?}", m.layers.iter().map(|l| l.z).collect::<Vec<_>>());
        assert!((m.layers[0].z - 0.2).abs() < 1e-4);
        assert!((m.layers[1].z - 0.456).abs() < 1e-4);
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
        // Z-only travels never split and no longer force an empty layer: with
        // no segment pushed, no layer exists yet (the first segment — or the
        // first extrusion's Z-adopt — creates it). Pure prologue stays empty.
        let g = "G90\nG1 Z0.2 F1500\nG1 Z0.4 F1500\n";
        let m = load_gcode("zonly.gcode", g.as_bytes()).unwrap();
        assert!(m.layers.is_empty());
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
        let mut e = 0.1f32;
        for i in 0..5 {
            // alternate X so each layer's move has non-zero length (a repeated
            // X10 would be a zero-length move and produce no segment); E must
            // rise (absolute extrusion) so each layer's move really extrudes —
            // only extruding moves at a higher Z start a new layer.
            let x = if i % 2 == 0 { 10.0 } else { 0.0 };
            g.push_str(&format!("G1 Z{z} F1500\nG1 X{x} Y0 E{e} F1500\n"));
            z += 0.2;
            e += 0.1;
        }
        let m = load_gcode("multi.gcode", g.as_bytes()).unwrap();
        assert_eq!(m.layers.len(), 5);
        for l in &m.layers {
            assert!(!l.segs.is_empty());
        }
    }

    fn straight_vir_packet(x1: f32, role: u8) -> vectra_core::vectra_ir::VectraIrQuinticSplinePacket {
        let mut pkt = vectra_core::vectra_ir::VectraIrQuinticSplinePacket {
            poly_x: [0.0, x1, 0.0, 0.0, 0.0, 0.0],
            poly_y: [0.0; 6],
            poly_z: [0.2, 0.0, 0.0, 0.0, 0.0, 0.0],
            area_poly: [0.084, 0.0, 0.0, 0.0],
            duration_ticks: 4,
            target_extruder_mm: 1.0,
            target_hotend_temp_c: 210.0,
            part_fan_pwm: 0,
            reserved_pad: role,
            feedforward_flags: vectra_core::vectra_ir::FeedforwardEventFlags(0),
            crc32c: 0,
        };
        pkt.seal();
        pkt
    }

    fn five_layer_vir() -> Vec<u8> {
        let mut w = tessera_export::vir_container::VirWriter::new();
        for (i, x1) in [10.0, 12.0, 14.0, 16.0, 18.0].iter().enumerate() {
            w.push_layer(200000 * (i as u64 + 1), 0, &[straight_vir_packet(*x1, 1)]);
        }
        w.finish()
    }

    fn assert_models_equal(a: &Model, b: &Model) {
        assert_eq!(a.layers.len(), b.layers.len(), "layer count");
        assert!((a.total_dur - b.total_dur).abs() < 1e-4, "total_dur");
        for (la, lb) in a.layers.iter().zip(b.layers.iter()) {
            assert!((la.z - lb.z).abs() < 1e-6, "z");
            assert!((la.t0 - lb.t0).abs() < 1e-4, "t0");
            assert_eq!(la.segs.len(), lb.segs.len(), "segs");
            for (sa, sb) in la.segs.iter().zip(lb.segs.iter()) {
                assert_eq!(sa.a, sb.a);
                assert_eq!(sa.b, sb.b);
                assert_eq!((sa.extrude, sa.role), (sb.extrude, sb.role));
                assert!((sa.dur - sb.dur).abs() < 1e-6);
            }
        }
        assert_eq!(a.bbox_min, b.bbox_min);
        assert_eq!(a.bbox_max, b.bbox_max);
    }

    #[test]
    fn vir_chunked_records_assemble_identical_to_atomic() {
        // CLAIM-1128: chunked path (records per range + assemble) must equal
        // the atomic load_vir on layers/z/t0/total_dur/segs/bbox.
        let bytes = five_layer_vir();
        let atomic = load_vir("a.vir", &bytes).unwrap();
        assert_eq!(vir_layer_count(&bytes), 5);
        for chunk in [1u32, 2, 7, 100] {
            let mut recs = Vec::new();
            let mut start = 0u32;
            while start < 5 {
                recs.extend(vir_layer_records(&bytes, start, chunk).unwrap());
                start += chunk;
            }
            let chunked = assemble_vir_model("a.vir", recs);
            assert_models_equal(&atomic, &chunked);
        }
    }

    #[test]
    fn vir_chunked_partial_assemble_is_prefix_consistent() {
        // A partial prefix assembles to the first k atomic layers (sorted
        // bottom-to-top, t0 running from 0) so mid-load repaints are valid.
        let bytes = five_layer_vir();
        let atomic = load_vir("a.vir", &bytes).unwrap();
        let recs = vir_layer_records(&bytes, 0, 2).unwrap();
        let partial = assemble_vir_model("a.vir", recs);
        assert_eq!(partial.layers.len(), 2);
        assert_models_equal(&partial, &assemble_vir_model("a.vir", {
            let mut r = Vec::new();
            r.extend(vir_layer_records(&bytes, 0, 2).unwrap());
            r
        }));
        assert!((partial.layers[0].z - atomic.layers[0].z).abs() < 1e-6);
        assert_eq!(partial.layers[0].t0, 0.0);
    }

    #[test]
    fn vir_records_reject_invalid_and_clamp_empty() {
        assert!(load_vir("bad.vir", &[0u8; 10]).is_err());
        assert!(vir_layer_records(&five_layer_vir(), 99, 10).unwrap().is_empty());
        assert_eq!(vir_layer_count(&[0u8; 10]), 0);
    }

    #[test]
    fn append_vir_layers_matches_atomic_for_monotonic_and_out_of_order() {
        let bytes = five_layer_vir();
        let atomic = load_vir("a.vir", &bytes).unwrap();
        let mut inc = Model {
            name: "a.vir".into(),
            ..Default::default()
        };
        for start in (0u32..5).step_by(2) {
            let chunk = vir_layer_records(&bytes, start, 2).unwrap();
            assert!(append_vir_layers(&mut inc, chunk), "sorted .vir must stay on fast path");
        }
        assert_models_equal(&atomic, &inc);

        // Out-of-order fallback must still match atomic bit-for-bit.
        let mut ooo = Model {
            name: "a.vir".into(),
            ..Default::default()
        };
        let tail = vir_layer_records(&bytes, 2, 3).unwrap();
        let head = vir_layer_records(&bytes, 0, 2).unwrap();
        assert!(append_vir_layers(&mut ooo, tail));
        assert!(!append_vir_layers(&mut ooo, head));
        assert_models_equal(&atomic, &ooo);
    }

    #[test]
    fn gcode_utf8_borrowed_vs_lossy_fallback_and_mixed_case_roles() {
        let g_valid = concat!(
            "G90\nM83\n",
            ";TYPE:WALL-OUTER\nG1 X5 Y0 E0.1 F1500\n",
            ";TYPE:Skin\nG1 X10 Y0 E0.1\n",
            ";TYPE:INFILL\nG1 X15 Y0 E0.1\n",
            ";TYPE:Support\nG1 X20 Y0 E0.1\n",
            ";TYPE:BRIDGE\nG1 X25 Y0 E0.1\n",
            ";TYPE:Skirt\nG1 X30 Y0 E0.1\n",
        );
        let m_valid = load_gcode("mixed.gcode", g_valid.as_bytes()).unwrap();
        let roles: Vec<u32> = m_valid.layers[0].segs.iter().map(|s| s.role).collect();
        assert_eq!(roles, vec![1, 3, 4, 6, 5, 9]);

        // Inject invalid UTF-8 bytes inside a comment before valid G-code lines.
        let mut g_bad = b"; comment with invalid utf8: \xFF\xFE\x80\n".to_vec();
        g_bad.extend_from_slice(g_valid.as_bytes());
        let m_bad = load_gcode("bad_utf8.gcode", &g_bad).unwrap();
        let bad_roles: Vec<u32> = m_bad.layers[0].segs.iter().map(|s| s.role).collect();
        assert_eq!(bad_roles, roles);
        assert!((m_bad.total_dur - m_valid.total_dur).abs() < 1e-6);
    }

    #[test]
    fn locate_boundary_cases() {
        // Empty model
        let empty = Model::default();
        assert_eq!(locate(&empty, -1.0), (0, 0, 0.0));
        assert_eq!(locate(&empty, 0.0), (0, 0, 0.0));
        assert_eq!(locate(&empty, 100.0), (0, 0, 0.0));

        // Negative t and t > total_dur on multi-layer model
        let m = load_gcode("cube.gcode", cube_gcode().as_bytes()).unwrap();
        assert_eq!(locate(&m, -10.0), (0, 0, 0.0));
        let last_li = m.layers.len() - 1;
        let last_si = m.layers[last_li].segs.len() - 1;
        assert_eq!(locate(&m, m.total_dur + 50.0), (last_li, last_si, 1.0));

        // Zero-duration segments
        let zero_seg = |role: u32, dur: f32| Seg {
            a: [0.0, 0.0],
            b: [5.0, 0.0],
            extrude: true,
            dur,
            _line_reserved: 0,
            role,
            temp_c: 200.0,
            fan_01: 0.0,
            heal_dh: 0.0,
            pressure_mpa: 0.0,
            width_mm: 0.42,
            height_mm: 0.2,
        };
        let mz = Model {
            name: "zero".into(),
            layers: vec![
                Layer {
                    z: 0.2,
                    segs: vec![zero_seg(1, 0.0), zero_seg(2, 1.0)],
                    t0: 0.0,
                },
                Layer {
                    z: 0.4,
                    segs: vec![],
                    t0: 1.0,
                },
            ],
            total_dur: 1.0,
            bbox_min: [0.0, 0.0],
            bbox_max: [5.0, 0.0],
        };
        // t = 0.0 matches zero-duration seg 0 with frac = 1.0
        assert_eq!(locate(&mz, 0.0), (0, 0, 1.0));
        // t = 0.5 lands on seg 1 with frac = 0.5
        let (li, si, f) = locate(&mz, 0.5);
        assert_eq!((li, si), (0, 1));
        assert!((f - 0.5).abs() < 1e-6);
        // t = 1.0 enters empty layer 1
        assert_eq!(locate(&mz, 1.0), (1, 0, 1.0));
    }

    #[test]
    fn append_vir_layers_empty_and_equal_z_fast_path() {
        let bytes = five_layer_vir();
        let mut model = Model {
            name: "inc.vir".into(),
            ..Default::default()
        };
        // Empty append stays on fast path and leaves model empty.
        assert!(append_vir_layers(&mut model, Vec::new()));
        assert!(model.layers.is_empty());

        let first = vir_layer_records(&bytes, 0, 1).unwrap();
        assert!(append_vir_layers(&mut model, first.clone()));
        assert_eq!(model.layers.len(), 1);
        // Equal-Z layer is non-decreasing -> fast path returns true.
        assert!(append_vir_layers(&mut model, first));
        assert_eq!(model.layers.len(), 2);
        assert!((model.layers[1].t0 - model.layers[0].dur()).abs() < 1e-6);
    }
}
