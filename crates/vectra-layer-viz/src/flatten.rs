//! `.vir` → render instances: tessellate each packet's quintic, derive bead
//! width from the area polynomial, and bucket by shader line type. Separate
//! playback metadata retains packet order and tick-derived timing.
//!
//! Width math: `area_poly = [a0, ...]` is bead cross-section area in mm²
//! (`vectra_core::vectra_ir`), so `width = a0 / layer_height`, where the layer
//! height comes from consecutive layer elevations (`z_nm`). Degenerate pieces
//! are omitted from draw geometry; timed stationary pieces remain in playback.
//!
//! The contract mirrors the removed desktop parser (it cannot be depended on
//! directly); headless stats stay byte-identical for the same `.vir`.

use std::ops::Range;
use tessera_export::vir_container::{VirPrefix, VirReader};
use tessera_render::ToolpathSegmentInstance;

const TICK_SECONDS: f32 = 0.000_250;
/// Midpoint-chord deviation in mm below which a curved span is accepted as
/// straight. Derivation: the fixed-16 probe on benchy showed 90.7% of pieces
/// are visually straight at 0.02 mm (12.0% kept at 0.01 mm, 9.3% at 0.02 mm,
/// 7.0% at 0.05 mm); 0.02 mm sits far below the 0.4 mm bead and the finest
/// FDM step, so accepted spans are pixel-identical at phone zoom.
const SUBDIV_EPS_MM: f32 = 0.02;
/// Hard cap on pieces per packet: 2^5 bisection depth. Tight corners that
/// never fall below eps still terminate; straight packets exit after 1.
const SUBDIV_MAX_PIECES: usize = 32;

/// One tessellated segment in original packet order. Draw instances remain
/// role-bucketed; a timed stationary packet has no instance but retains its
/// position, role, and duration for model playback.
///
/// Heat fields carry the per-span bead-physics result (see
/// `viz::bead_physics`) so model records and baked instances never rerun
/// the simulation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlaybackSegment {
    pub instance_index: Option<usize>,
    pub start_pos: [f32; 3],
    pub end_pos: [f32; 3],
    pub role: u32,
    pub duration_secs: f32,
    /// Bead temperature °C (mid-span, decay-simulated).
    pub temp_c: f32,
    /// Part-fan duty 0..1 (from the packet PWM byte).
    pub fan_01: f32,
    /// De Gennes weld-healing index 0..1.
    pub heal_dh: f32,
    /// Carreau-Yasuda-Bagley backpressure MPa.
    pub pressure_mpa: f32,
    /// Span bead width mm (area/h at tessellation).
    pub width_mm: f32,
    /// Layer height mm used for the width derivation.
    pub height_mm: f32,
}

/// One printable layer's worth of instances plus its world-space bounds.
#[derive(Clone, Debug, Default)]
pub struct FlatLayer {
    /// Layer elevation in mm.
    pub z_mm: f32,
    /// Instances in 4 contiguous buckets (outer, inner, infill, bridge).
    pub instances: Vec<ToolpathSegmentInstance>,
    /// `ranges[b]` indexes `instances` for line-type bucket `b`.
    pub ranges: [Range<usize>; 4],
    /// Packet-ordered playback, independent of the draw buckets above.
    pub playback: Vec<PlaybackSegment>,
    /// World-space bounds over all segments (for camera fit + culling).
    pub bbox_min: [f32; 3],
    /// World-space bounds over all segments (for camera fit + culling).
    pub bbox_max: [f32; 3],
}

impl FlatLayer {
    pub fn is_empty(&self) -> bool {
        self.instances.is_empty()
    }
}

/// Tessellation spans for one packet: intervals tiling [0,1] in order.
/// Straight packets yield exactly one span; curved packets bisect until the
/// midpoint-chord deviation falls below [`SUBDIV_EPS_MM`], capped at
/// [`SUBDIV_MAX_PIECES`] spans (tight corners terminate at the cap).
/// Shared endpoints are re-evaluated deterministically by the caller, so
/// adjacent spans always meet exactly; durations stay proportional to span
/// width. Non-finite evaluations terminate subdivision (never split).
fn adaptive_spans(pkt: &vectra_core::vectra_ir::VectraIrQuinticSplinePacket) -> Vec<(f32, f32)> {
    let curved = pkt.poly_x[2..]
        .iter()
        .chain(&pkt.poly_y[2..])
        .chain(&pkt.poly_z[2..])
        .any(|c| *c != 0.0);
    if !curved {
        return vec![(0.0, 1.0)];
    }
    let mut out = Vec::new();
    let mut stack = vec![(0.0f32, 1.0f32)];
    while let Some((a, b)) = stack.pop() {
        let m = (a + b) * 0.5;
        let s = pkt.eval_position(a);
        let e = pkt.eval_position(b);
        let mid = pkt.eval_position(m);
        let chord = [
            (s[0] + e[0]) * 0.5,
            (s[1] + e[1]) * 0.5,
            (s[2] + e[2]) * 0.5,
        ];
        let dx = mid[0] - chord[0];
        let dy = mid[1] - chord[1];
        let dz = mid[2] - chord[2];
        let dev = (dx * dx + dy * dy + dz * dz).sqrt();
        let finite = dev.is_finite()
            && s.iter().chain(e.iter()).chain(mid.iter()).all(|v| v.is_finite());
        // +1 for the two children replacing this span; cap counts final spans.
        if finite && dev > SUBDIV_EPS_MM && out.len() + stack.len() + 2 <= SUBDIV_MAX_PIECES {
            stack.push((m, b));
            stack.push((a, m));
        } else {
            out.push((a, b));
        }
    }
    out
}

/// Flatten every layer of a `.vir` container into render instances.
/// `Err` on truncated/invalid containers (message only — no panics).
pub fn flatten_vir(bytes: &[u8]) -> Result<Vec<FlatLayer>, String> {
    let reader = VirReader::open(bytes).map_err(|e| format!("vir open: {e:?}"))?;
    let n = reader.layer_count();
    let (mut layers, _) = flatten_layer_range(&reader, 0, n, None)?;
    // Render-order contract: index 0 = bottom layer (bed first). The slicer
    // writes layers in print order, but sort by elevation so the invariant
    // holds even for a container whose entries were not stored in order —
    // anything that renders layers one at a time iterates bottom-to-top.
    layers.sort_by(|a, b| {
        a.z_mm
            .partial_cmp(&b.z_mm)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(layers)
}

/// Parse one layer range `[start, start+count)` of a `.vir` container, in
/// file order with NO z-sort. Chunked loaders call this per range, concat
/// the ranges in file order, and z-sort once at the end — identical to
/// [`flatten_vir`] when the ranges tile `[0, n)`. Ranges are clamped; an
/// empty range yields no layers. The elevation delta of the first layer
/// is seeded from entry `start - 1` (first layer of the file keeps the
/// historical own-z rule).
pub fn flatten_vir_range(
    bytes: &[u8],
    start: u32,
    count: u32,
) -> Result<Vec<FlatLayer>, String> {
    let reader = VirReader::open(bytes).map_err(|e| format!("vir open: {e:?}"))?;
    let n = reader.layer_count();
    let start = start.min(n);
    let count = count.min(n - start);
    let prev = if start == 0 {
        None
    } else {
        reader.layer_entry(start - 1).map(|e| e.z_nm as f32 / 1e6)
    };
    let (layers, _) = flatten_layer_range(&reader, start, count, prev)?;
    Ok(layers)
}

/// Parse ONE layer from a partially-downloaded container for the streaming
/// loader: same [`flatten_one_layer`] worker as the range path, so streamed
/// layers render identically to the atomic parse once the download finishes.
/// `prev_z_mm` is the running elevation from previously streamed layers
/// (0.0 before layer 0); returns the layer plus the new running elevation.
pub fn flatten_prefix_layer(
    prefix: &VirPrefix,
    layer: u32,
    prev_z_mm: f32,
) -> Result<(FlatLayer, f32), String> {
    let entry = prefix
        .layer_entry(layer)
        .ok_or_else(|| format!("vir: no entry for layer {layer}"))?;
    let z_mm = entry.z_nm as f32 / 1e6;
    let packets = prefix
        .packets_for(layer)
        .map_err(|e| format!("vir layer {layer}: {e:?}"))?;
    Ok(flatten_one_layer(layer, z_mm, prev_z_mm, &packets))
}

/// Single-layer tessellation worker shared by [`flatten_layer_range`]
/// (full-container reads) and [`flatten_prefix_layer`] (streaming reads
/// from a [`VirPrefix`]): identical bytes in give identical layers out, so
/// a streamed model converges exactly on the atomic parse.
fn flatten_one_layer(
    li: u32,
    z_mm: f32,
    prev_z_mm: f32,
    packets: &[vectra_core::vectra_ir::VectraIrQuinticSplinePacket],
) -> (FlatLayer, f32) {
    // Layer height from elevation delta; first layer uses its own z.
    let mut h_mm = if li == 0 { z_mm } else { z_mm - prev_z_mm };
    let prev_z_mm = z_mm;
    if !(h_mm > 0.05) {
        h_mm = 0.2; // degenerate elevation: fall back to nominal
    }
    let mut typed: [Vec<ToolpathSegmentInstance>; 4] =
        [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    // Bucket/local draw index (if any), endpoints, role, duration and the
    // per-span bead-physics result; packet order is retained independently
    // of the draw buckets.
    let mut pending_playback: Vec<(
        usize,
        Option<usize>,
        [f32; 3],
        [f32; 3],
        u32,
        f32,
        f32,
        f32,
        f32,
        f32,
        f32,
        f32,
    )> = Vec::new();
    let mut bbox_min = [f32::INFINITY; 3];
    let mut bbox_max = [f32::NEG_INFINITY; 3];
    for pkt in packets {
        // Adaptive spans tile [0,1] exactly: straight packets yield one
        // span, curved packets bisect until the midpoint-chord deviation
        // falls below SUBDIV_EPS_MM (cap SUBDIV_MAX_PIECES). Durations
        // stay proportional to param span so playback speed is unchanged.
        let spans = adaptive_spans(pkt);
        let packet_duration = pkt.duration_ticks as f32 * TICK_SECONDS;
        let mut elapsed_duration = 0.0;
        let line_type = pkt.reserved_pad; // raw role code 0..12, not bucketed
        let width = (pkt.area_poly[0] / h_mm).clamp(0.05, 2.5);
        let fan_01 = pkt.part_fan_pwm as f32 / 255.0;
        use tessera_render::line_type_for_role_code;
        let bucket = line_type_for_role_code(pkt.reserved_pad) as usize;
        let mut s = pkt.eval_position(0.0);
        let piece_count = spans.len();
        for (piece, (u0, u1)) in spans.iter().enumerate() {
            let e = pkt.eval_position(*u1);
            // Span widths sum to 1 in exact arithmetic; the final
            // remainder absorbs f32 rounding so the sequential sum is
            // exactly the packet's tick-derived duration.
            let duration = if piece + 1 == piece_count {
                packet_duration - elapsed_duration
            } else {
                packet_duration * (u1 - u0)
            };
            let _ = u0;
            elapsed_duration += duration;
            let inst =
                ToolpathSegmentInstance::new(s, e, line_type as u32, width, width, h_mm, h_mm);
            if inst.len_sq() > 1e-12 {
                for p in [s, e] {
                    for a in 0..3 {
                        if p[a] < bbox_min[a] {
                            bbox_min[a] = p[a];
                        }
                        if p[a] > bbox_max[a] {
                            bbox_max[a] = p[a];
                        }
                    }
                }
                // Per-span bead physics (legacy `simulateThermalProfile`
                // port): 3D span speed + packet fan/nozzle + layer Z give
                // the decayed bead temp, reptation healing and melt
                // backpressure stored on the playback record.
                let span_len = ((e[0] - s[0]).powi(2)
                    + (e[1] - s[1]).powi(2)
                    + (e[2] - s[2]).powi(2))
                .sqrt();
                let span_speed = if duration > 1e-9 { span_len / duration } else { 0.0 };
                let (span_temp, span_heal, span_press) = crate::viz::bead_physics(
                    span_speed,
                    width,
                    h_mm,
                    duration,
                    fan_01,
                    pkt.target_hotend_temp_c,
                    z_mm,
                );
                let bucket_index = typed[bucket].len();
                typed[bucket].push(inst);
                pending_playback.push((
                    bucket,
                    Some(bucket_index),
                    s,
                    e,
                    line_type as u32,
                    duration,
                    span_temp,
                    fan_01,
                    span_heal,
                    span_press,
                    width,
                    h_mm,
                ));
            } else if duration > 0.0 {
                // A stationary timed packet is playback dwell, not draw
                // geometry. Keep it without emitting a degenerate tube.
                // Dwell carries ambient temps and no healing/pressure.
                pending_playback.push((bucket, None, s, e, line_type as u32, duration, 25.0, fan_01, 0.0, 0.0, width, h_mm));
            }
            s = e;
        }
    }
    let mut instances = Vec::new();
    let mut ranges = [0..0, 0..0, 0..0, 0..0];
    for (b, bucket) in typed.into_iter().enumerate() {
        let start = instances.len();
        instances.extend(bucket);
        ranges[b] = start..instances.len();
    }
    let playback = pending_playback
        .into_iter()
        .map(
            |(bucket, index, start_pos, end_pos, role, duration_secs, temp_c, fan_01, heal_dh, pressure_mpa, width_mm, height_mm)| PlaybackSegment {
                instance_index: index.map(|index| ranges[bucket].start + index),
                start_pos,
                end_pos,
                role,
                duration_secs,
                temp_c,
                fan_01,
                heal_dh,
                pressure_mpa,
                width_mm,
                height_mm,
            },
        )
        .collect();
    if bbox_min[0] == f32::INFINITY {
        bbox_min = [0.0; 3];
        bbox_max = [0.0; 3];
    }
    let layer = FlatLayer {
        z_mm,
        instances,
        ranges,
        playback,
        bbox_min,
        bbox_max,
    };
    (layer, prev_z_mm)
}

/// Shared per-layer packet loop behind [`flatten_vir`] and
/// [`flatten_vir_range`]. Returns the layers plus the running `prev_z_mm`.
fn flatten_layer_range(
    reader: &VirReader,
    start: u32,
    count: u32,
    prev_z_in: Option<f32>,
) -> Result<(Vec<FlatLayer>, f32), String> {
    let mut layers = Vec::with_capacity(count as usize);
    let mut prev_z_mm = prev_z_in.unwrap_or(0.0f32);
    for li in start..start + count {
        let entry = reader
            .layer_entry(li)
            .ok_or_else(|| format!("vir: no entry for layer {li}"))?;
        let z_mm = entry.z_nm as f32 / 1e6;
        let packets = reader
            .packets_from(li)
            .map_err(|e| format!("vir layer {li}: {e:?}"))?;
        let (layer, next_prev) = flatten_one_layer(li, z_mm, prev_z_mm, &packets);
        prev_z_mm = next_prev;
        layers.push(layer);
    }
    Ok((layers, prev_z_mm))
}

/// Union bounds over a layer slice (for camera fit).
pub fn union_bbox(layers: &[FlatLayer]) -> Option<([f32; 3], [f32; 3])> {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    let mut any = false;
    for l in layers {
        if l.is_empty() {
            continue;
        }
        any = true;
        for a in 0..3 {
            lo[a] = lo[a].min(l.bbox_min[a]);
            hi[a] = hi[a].max(l.bbox_max[a]);
        }
    }
    any.then_some((lo, hi))
}

/// Headless summary for the `--check`-style gate and the WASM `stats()` call:
/// `(layers, instances, Option<(bbox_min, bbox_max)>)`.
pub fn stats(bytes: &[u8]) -> Result<(u32, usize, Option<([f32; 3], [f32; 3])>), String> {
    let layers = flatten_vir(bytes)?;
    let n = layers.len() as u32;
    let inst = layers.iter().map(|l| l.instances.len()).sum();
    Ok((n, inst, union_bbox(&layers)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessera_export::vir_container::VirWriter;
    use vectra_core::vectra_ir::VectraIrQuinticSplinePacket;

    fn straight_packet(x0: f32, x1: f32, role: u8, area: f32) -> VectraIrQuinticSplinePacket {
        // Power-basis: p(u) = c0 + c1*u; start = c0, end = c0 + c1.
        let mut pkt = VectraIrQuinticSplinePacket {
            poly_x: [x0, x1 - x0, 0.0, 0.0, 0.0, 0.0],
            poly_y: [0.0; 6],
            poly_z: [0.2, 0.0, 0.0, 0.0, 0.0, 0.0],
            area_poly: [area, 0.0, 0.0, 0.0],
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

    fn container_with_layers(specs: &[(u64, Vec<VectraIrQuinticSplinePacket>)]) -> Vec<u8> {
        let mut w = VirWriter::new();
        for (z_nm, pkts) in specs {
            w.push_layer(*z_nm, 0, pkts);
        }
        w.finish()
    }

    #[test]
    fn flatten_straight_packet_endpoints_role_width() {
        let bytes = container_with_layers(&[(228000, vec![straight_packet(0.0, 10.0, 1, 0.084)])]);
        let layers = flatten_vir(&bytes).expect("flatten");
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].instances.len(), 1);
        let inst = &layers[0].instances[0];
        // role 1 (outer wall) → bucket 0; width = 0.084/0.228 ≈ 0.368.
        assert_eq!(layers[0].ranges[0].len(), 1);
        let w = 0.084 / 0.228;
        assert!(
            (inst.extrusion_width - w).abs() < 1e-4,
            "width = area/h, got {}",
            inst.extrusion_width
        );
    }

    #[test]
    fn flatten_curved_packet_preserves_interior_bounds_and_tick_duration() {
        let mut curved = straight_packet(0.0, 0.0, 1, 0.084);
        curved.poly_x = [0.0, 0.0, 4.0, -4.0, 0.0, 0.0];
        curved.duration_ticks = 4_001;
        curved.seal();
        let bytes = container_with_layers(&[(200000, vec![curved])]);
        let layers = flatten_vir(&bytes).expect("flatten");
        let layer = &layers[0];

        // Adaptive: bows 1.0 mm off-chord, so it subdivides — but far fewer
        // than the old fixed 16, and spans still tile [0,1] exactly.
        assert!(layer.instances.len() >= 2, "bows subdivide");
        assert!(layer.instances.len() <= SUBDIV_MAX_PIECES);
        assert_eq!(layer.playback.len(), layer.instances.len());
        assert!(layer.bbox_max[0] >= 0.5);
        assert_eq!(
            layer
                .playback
                .iter()
                .map(|segment| segment.duration_secs)
                .sum::<f32>(),
            4_001.0 * TICK_SECONDS
        );
        for (index, segment) in layer.playback.iter().enumerate() {
            assert_eq!(segment.instance_index, Some(index));
        }
        // Spans are contiguous: each piece starts where the last ended.
        for w in layer.playback.windows(2) {
            assert_eq!(w[0].end_pos, w[1].start_pos);
        }
    }

    #[test]
    fn adaptive_gentle_arc_needs_few_pieces() {
        // 0.05 mm bow over 10 mm: midpoint deviation 0.025 mm, one bisection
        // drops children to ~0.006 mm, so 2 spans suffice.
        let mut gentle = straight_packet(0.0, 10.0, 1, 0.084);
        gentle.poly_y = [0.0, 0.0, 0.2, -0.2, 0.0, 0.0]; // bow 0.05 at u=0.5
        gentle.duration_ticks = 100;
        gentle.seal();
        let spans = adaptive_spans(&gentle);
        assert!(spans.len() <= 4, "gentle arc: {} spans", spans.len());
        // Tiles [0,1] exactly in order.
        assert!((spans[0].0 - 0.0).abs() < 1e-6);
        assert!((spans.last().unwrap().1 - 1.0).abs() < 1e-6);
        for w in spans.windows(2) {
            assert!((w[0].1 - w[1].0).abs() < 1e-6);
        }
    }

    #[test]
    fn adaptive_near_straight_packet_with_noise_coeffs_stays_single() {
        // Tiny nonzero high-order coeffs (slicer noise) must not force
        // subdivision: deviation sits far below eps.
        let mut noisy = straight_packet(0.0, 10.0, 1, 0.084);
        noisy.poly_x[2] = 1e-7;
        noisy.poly_y[3] = -1e-7;
        noisy.seal();
        assert_eq!(adaptive_spans(&noisy), vec![(0.0, 1.0)]);
    }

    #[test]
    fn adaptive_tight_corner_hits_cap_gracefully() {
        // Hairpin bow (4 mm off-chord): bisection subdivides deeply but must
        // terminate bounded with exact tiling and no panic, wherever the
        // cap or eps stops it.
        let mut hairpin = straight_packet(0.0, 0.0, 1, 0.084);
        hairpin.poly_x = [0.0, 0.0, 32.0, -32.0, 0.0, 0.0];
        hairpin.seal();
        let spans = adaptive_spans(&hairpin);
        assert!(
            spans.len() >= 8 && spans.len() <= SUBDIV_MAX_PIECES,
            "deep but bounded: {} spans",
            spans.len()
        );
        assert!((spans[0].0 - 0.0).abs() < 1e-6);
        assert!((spans.last().unwrap().1 - 1.0).abs() < 1e-6);
        for w in spans.windows(2) {
            assert!((w[0].1 - w[1].0).abs() < 1e-6);
        }
    }

    #[test]
    fn flatten_timed_stationary_packet_retains_playback_without_draw_geometry() {
        let stationary = straight_packet(5.0, 5.0, 4, 0.084);
        let bytes = container_with_layers(&[(200000, vec![stationary])]);
        let layers = flatten_vir(&bytes).expect("flatten");
        assert!(layers[0].instances.is_empty());
        assert_eq!(layers[0].playback.len(), 1);
        let playback = layers[0].playback[0];
        assert_eq!(playback.instance_index, None);
        assert_eq!(playback.start_pos, [5.0, 0.0, 0.2]);
        assert_eq!(playback.end_pos, playback.start_pos);
        assert_eq!(playback.duration_secs, 4.0 * TICK_SECONDS);
    }

    #[test]
    fn flatten_drops_degenerate_and_clamps_width() {
        let bytes = container_with_layers(&[(
            200000,
            vec![
                straight_packet(5.0, 5.0, 4, 0.084),  // zero-length: dropped
                straight_packet(0.0, 10.0, 4, 100.0), // huge area: clamped to 2.5
            ],
        )]);
        let layers = flatten_vir(&bytes).expect("flatten");
        assert_eq!(layers[0].instances.len(), 1);
        assert!(layers[0].instances[0].extrusion_width <= 2.5 + 1e-6);
    }

    #[test]
    fn flatten_rejects_truncated() {
        assert!(flatten_vir(&[0u8; 10]).is_err());
        assert!(flatten_vir(&[]).is_err());
    }

    #[test]
    fn union_bbox_skips_empty_layers() {
        let bytes = container_with_layers(&[
            (200000, vec![]),
            (400000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
        ]);
        let layers = flatten_vir(&bytes).expect("flatten");
        let (lo, hi) = union_bbox(&layers).expect("bbox");
        assert!(lo[0] <= 0.0 && hi[0] >= 10.0);
    }

    #[test]
    fn flatten_layers_are_bottom_to_top() {
        // Layers rendered one at a time must go bottom-to-top: index 0 = bed
        // layer (lowest z), strictly ascending z afterwards. The slicer writes
        // in print order; the sort in flatten_vir also covers out-of-order
        // container entries.
        let bytes = container_with_layers(&[
            (228000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
            (456000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
            (684000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
        ]);
        let layers = flatten_vir(&bytes).expect("flatten");
        assert_eq!(layers.len(), 3);
        assert!(
            (layers[0].z_mm - 0.228).abs() < 1e-6,
            "layer 0 is the 0.228 mm bed layer"
        );
        for w in layers.windows(2) {
            assert!(w[0].z_mm < w[1].z_mm, "z strictly ascending bottom-to-top");
        }

        // Out-of-order container entries are still flattened bottom-to-top.
        let shuffled = container_with_layers(&[
            (684000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
            (228000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
            (456000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
        ]);
        let layers = flatten_vir(&shuffled).expect("flatten shuffled");
        let zs: Vec<f32> = layers.iter().map(|l| l.z_mm).collect();
        assert_eq!(zs, vec![0.228, 0.456, 0.684]);
    }

    #[test]
    fn flatten_range_tiles_atomic_when_chunked() {
        // CLAIM-1128: chunked loader parity — ranges tile [0, n), concat in
        // file order, z-sort once == atomic flatten_vir.
        let bytes = container_with_layers(&[
            (200000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
            (400000, vec![straight_packet(0.0, 12.0, 4, 0.084)]),
            (600000, vec![straight_packet(0.0, 14.0, 1, 0.084)]),
            (800000, vec![straight_packet(0.0, 16.0, 1, 0.084)]),
            (1000000, vec![straight_packet(0.0, 18.0, 1, 0.084)]),
        ]);
        let atomic = flatten_vir(&bytes).expect("atomic");
        let mut tiled = Vec::new();
        for start in [0u32, 2, 4] {
            let count = if start == 4 { 1 } else { 2 };
            tiled.extend(flatten_vir_range(&bytes, start, count).expect("range"));
        }
        assert_eq!(tiled.len(), atomic.len());
        tiled.sort_by(|a, b| {
            a.z_mm
                .partial_cmp(&b.z_mm)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for (t, a) in tiled.iter().zip(atomic.iter()) {
            assert!((t.z_mm - a.z_mm).abs() < 1e-6);
            assert_eq!(t.instances.len(), a.instances.len());
            assert_eq!(t.playback.len(), a.playback.len());
        }
        // Clamp: start/count past the end yield no layers, never a panic.
        assert!(flatten_vir_range(&bytes, 99, 10).expect("clamp").is_empty());
        assert!(flatten_vir_range(&bytes, 5, 10).expect("clamp-end").is_empty());
    }

    #[test]
    fn flatten_prefix_matches_range_and_tracks_partial() {
        // CLAIM-1136: streaming parity — layer-by-layer prefix parse equals
        // the range path (empty layers included), and a cut buffer exposes
        // only the leading complete run instead of erroring.
        use tessera_export::vir_container::{open_prefix, VirError};
        let bytes = container_with_layers(&[
            (200000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
            (400000, vec![]),
            (600000, vec![straight_packet(0.0, 14.0, 4, 0.084)]),
        ]);
        let prefix = open_prefix(&bytes).expect("full prefix");
        assert_eq!(prefix.layer_count(), 3);
        assert_eq!(prefix.available_layers(), 3);
        assert!(prefix.packets_for(1).expect("empty layer").is_empty());
        let mut prev = 0.0f32;
        for li in 0..3u32 {
            let (layer, next) = flatten_prefix_layer(&prefix, li, prev).expect("prefix layer");
            prev = next;
            let range = flatten_vir_range(&bytes, li, 1).expect("range");
            assert_eq!(range.len(), 1);
            assert!((layer.z_mm - range[0].z_mm).abs() < 1e-6);
            assert_eq!(layer.instances.len(), range[0].instances.len());
            assert_eq!(layer.ranges, range[0].ranges);
            assert_eq!(layer.playback, range[0].playback);
            assert_eq!(layer.bbox_min, range[0].bbox_min);
            assert_eq!(layer.bbox_max, range[0].bbox_max);
        }
        // Header + table + first block header only: table parses, no layer
        // is complete, and a shorter cut is Truncated — never garbage.
        let table_end = 24 + 3 * 32;
        let cut = open_prefix(&bytes[..table_end + 16]).expect("table prefix");
        assert_eq!(cut.layer_count(), 3);
        assert_eq!(cut.available_layers(), 0);
        assert!(matches!(open_prefix(&bytes[..10]), Err(VirError::Truncated)));
    }
}
