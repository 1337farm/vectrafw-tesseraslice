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
use tessera_export::vir_container::VirReader;
use tessera_render::ToolpathSegmentInstance;

const TICK_SECONDS: f32 = 0.000_250;
const CURVE_SUBDIVISIONS: usize = 16;

/// One tessellated segment in original packet order. Draw instances remain
/// role-bucketed; a timed stationary packet has no instance but retains its
/// position, role, and duration for model playback.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlaybackSegment {
    pub instance_index: Option<usize>,
    pub start_pos: [f32; 3],
    pub end_pos: [f32; 3],
    pub role: u32,
    pub duration_secs: f32,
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
        // Layer height from elevation delta; first layer uses its own z.
        let mut h_mm = if li == 0 { z_mm } else { z_mm - prev_z_mm };
        prev_z_mm = z_mm;
        if !(h_mm > 0.05) {
            h_mm = 0.2; // degenerate elevation: fall back to nominal
        }
        let packets = reader
            .packets_from(li)
            .map_err(|e| format!("vir layer {li}: {e:?}"))?;
        let mut typed: [Vec<ToolpathSegmentInstance>; 4] =
            [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        // Bucket/local draw index (if any), endpoints, role and duration;
        // packet order is retained independently of the draw buckets.
        let mut pending_playback: Vec<(usize, Option<usize>, [f32; 3], [f32; 3], u32, f32)> =
            Vec::new();
        let mut bbox_min = [f32::INFINITY; 3];
        let mut bbox_max = [f32::NEG_INFINITY; 3];
        for pkt in &packets {
            let curved = pkt.poly_x[2..]
                .iter()
                .chain(&pkt.poly_y[2..])
                .chain(&pkt.poly_z[2..])
                .any(|c| *c != 0.0);
            let piece_count = if curved { CURVE_SUBDIVISIONS } else { 1 };
            let packet_duration = pkt.duration_ticks as f32 * TICK_SECONDS;
            let piece_duration = packet_duration / piece_count as f32;
            let mut elapsed_duration = 0.0;
            let line_type = pkt.reserved_pad; // raw role code 0..12, not bucketed
            let width = (pkt.area_poly[0] / h_mm).clamp(0.05, 2.5);
            use tessera_render::line_type_for_role_code;
            let bucket = line_type_for_role_code(pkt.reserved_pad) as usize;
            let mut s = pkt.eval_position(0.0);
            for piece in 0..piece_count {
                let e = pkt.eval_position((piece + 1) as f32 / piece_count as f32);
                // Uniform parameter intervals get equal time. The final remainder makes
                // their sequential f32 sum exactly the packet's tick-derived duration.
                let duration = if piece + 1 == piece_count {
                    packet_duration - elapsed_duration
                } else {
                    piece_duration
                };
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
                    let bucket_index = typed[bucket].len();
                    typed[bucket].push(inst);
                    pending_playback.push((
                        bucket,
                        Some(bucket_index),
                        s,
                        e,
                        line_type as u32,
                        duration,
                    ));
                } else if duration > 0.0 {
                    // A stationary timed packet is playback dwell, not draw
                    // geometry. Keep it without emitting a degenerate tube.
                    pending_playback.push((bucket, None, s, e, line_type as u32, duration));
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
                |(bucket, index, start_pos, end_pos, role, duration_secs)| PlaybackSegment {
                    instance_index: index.map(|index| ranges[bucket].start + index),
                    start_pos,
                    end_pos,
                    role,
                    duration_secs,
                },
            )
            .collect();
        if bbox_min[0] == f32::INFINITY {
            bbox_min = [0.0; 3];
            bbox_max = [0.0; 3];
        }
        layers.push(FlatLayer {
            z_mm,
            instances,
            ranges,
            playback,
            bbox_min,
            bbox_max,
        });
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

        assert_eq!(layer.instances.len(), CURVE_SUBDIVISIONS);
        assert_eq!(layer.playback.len(), CURVE_SUBDIVISIONS);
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
}
