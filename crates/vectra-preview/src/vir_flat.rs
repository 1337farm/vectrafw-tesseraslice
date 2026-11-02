//! `.vir` → render instances: flatten each packet's quintic to a straight
//! segment (endpoints `eval(0)` / `eval(1)`), derive bead width from the area
//! polynomial, and bucket by shader line type.
//!
//! Width math: `area_poly = [a0, ...]` is bead cross-section area in mm²
//! (`vectra_core::vectra_ir`), so `width = a0 / layer_height`, where the layer
//! height comes from consecutive layer elevations (`z_nm`). Degenerate packets
//! (zero-length) are dropped — the GPU tube builder skips them too
//! (`build_instances_from_vertices`).

use std::ops::Range;
use tessera_export::vir_container::VirReader;
use tessera_render::{line_type_for_role_code, ToolpathSegmentInstance};

/// One printable layer's worth of instances plus its world-space bounds.
#[derive(Clone, Debug, Default)]
pub struct FlatLayer {
    /// Layer elevation in mm.
    pub z_mm: f32,
    /// Instances in 4 contiguous buckets (outer, inner, infill, bridge).
    pub instances: Vec<ToolpathSegmentInstance>,
    /// `ranges[b]` indexes `instances` for line-type bucket `b`.
    pub ranges: [Range<usize>; 4],
    /// World-space bounds over all segments (for camera fit + culling).
    pub bbox_min: [f32; 3],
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
    let mut layers = Vec::with_capacity(n as usize);
    let mut prev_z_mm = 0.0f32;
    for li in 0..n {
        let entry = reader.layer_entry(li).ok_or_else(|| format!("vir: no entry for layer {li}"))?;
        let z_mm = entry.z_nm as f32 / 1e6;
        // Layer height from elevation delta; first layer uses its own z.
        let mut h_mm = if li == 0 { z_mm } else { z_mm - prev_z_mm };
        prev_z_mm = z_mm;
        if !(h_mm > 0.05) {
            h_mm = 0.2; // degenerate elevation: fall back to nominal
        }
        let packets = reader.packets_from(li).map_err(|e| format!("vir layer {li}: {e:?}"))?;
        let mut typed: [Vec<ToolpathSegmentInstance>; 4] =
            [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        let mut bbox_min = [f32::INFINITY; 3];
        let mut bbox_max = [f32::NEG_INFINITY; 3];
        for pkt in &packets {
            let s = pkt.eval_position(0.0);
            let e = pkt.eval_position(1.0);
            let dx = e[0] - s[0];
            let dy = e[1] - s[1];
            let dz = e[2] - s[2];
            if dx * dx + dy * dy + dz * dz <= 1e-12 {
                continue; // degenerate: duplicate control points
            }
            let line_type = line_type_for_role_code(pkt.reserved_pad);
            let width = (pkt.area_poly[0] / h_mm).clamp(0.05, 2.5);
            let inst = ToolpathSegmentInstance::new(s, e, line_type, width, width, h_mm, h_mm);
            if inst.len_sq() <= 1e-12 {
                continue;
            }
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
            typed[line_type.min(3) as usize].push(inst);
        }
        let mut instances = Vec::new();
        let mut ranges = [0..0, 0..0, 0..0, 0..0];
        for (b, bucket) in typed.into_iter().enumerate() {
            let start = instances.len();
            instances.extend(bucket);
            ranges[b] = start..instances.len();
        }
        if bbox_min[0] == f32::INFINITY {
            bbox_min = [0.0; 3];
            bbox_max = [0.0; 3];
        }
        layers.push(FlatLayer { z_mm, instances, ranges, bbox_min, bbox_max });
    }
    Ok(layers)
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
        let bytes = container_with_layers(&[(
            228000,
            vec![straight_packet(0.0, 10.0, 1, 0.084)],
        )]);
        let layers = flatten_vir(&bytes).expect("valid container");
        assert_eq!(layers.len(), 1);
        assert!((layers[0].z_mm - 0.228).abs() < 1e-6);
        assert_eq!(layers[0].instances.len(), 1);
        let inst = layers[0].instances[0];
        assert_eq!(inst.line_type, 0, "role 1 = outer wall bucket");
        assert_eq!(inst.start_pos, [0.0, 0.0, 0.2]);
        assert_eq!(inst.end_pos, [10.0, 0.0, 0.2]);
        // width = a0 / h = 0.084 / 0.228 ≈ 0.368.
        assert!((inst.extrusion_width - 0.084 / 0.228).abs() < 1e-4);
        assert!((inst.layer_height - 0.228).abs() < 1e-6);
        // Bucket 0 holds the single instance; the rest are empty.
        assert_eq!(layers[0].ranges[0], 0..1);
        assert!(layers[0].ranges[1].is_empty() && layers[0].ranges[2].is_empty());
    }

    #[test]
    fn flatten_drops_degenerate_and_buckets_roles() {
        let bytes = container_with_layers(&[(
            228000,
            vec![
                straight_packet(5.0, 5.0, 4, 0.09), // zero-length: dropped
                straight_packet(0.0, 1.0, 4, 0.09), // role 4 -> bucket 2
                straight_packet(0.0, 1.0, 5, 0.09), // role 5 -> bucket 3
                straight_packet(0.0, 1.0, 2, 0.09), // role 2 -> bucket 1
            ],
        )]);
        let layers = flatten_vir(&bytes).expect("valid container");
        assert_eq!(layers[0].instances.len(), 3);
        assert_eq!(layers[0].ranges[0], 0..0);
        assert_eq!(layers[0].ranges[1], 0..1);
        assert_eq!(layers[0].ranges[2], 1..2);
        assert_eq!(layers[0].ranges[3], 2..3);
        let types: Vec<u32> = layers[0].instances.iter().map(|i| i.line_type).collect();
        assert_eq!(types, vec![1, 2, 3], "bucket-ordered");
    }

    #[test]
    fn flatten_rejects_garbage_and_reports_layer() {
        assert!(flatten_vir(&[]).is_err());
        assert!(flatten_vir(&[0u8; 64]).is_err());
        assert!(flatten_vir(b"not a vir container....................").is_err());
    }

    #[test]
    fn union_bbox_skips_empty_layers() {
        let bytes = container_with_layers(&[
            (228000, vec![]),
            (456000, vec![straight_packet(0.0, 10.0, 1, 0.084)]),
        ]);
        let layers = flatten_vir(&bytes).expect("valid container");
        assert!(layers[0].is_empty());
        let (lo, hi) = union_bbox(&layers).expect("one non-empty layer");
        assert_eq!(lo, [0.0, 0.0, 0.2]);
        assert_eq!(hi, [10.0, 0.0, 0.2]);
        assert!(union_bbox(&layers[0..1]).is_none());
    }
}
