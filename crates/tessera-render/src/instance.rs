//! Per-instance toolpath segment: one hardware instance per consecutive
//! bead-vertex pair, straight from the sliced toolpath data.
//!
//! Layout is shader-driven: [`ToolpathSegmentInstance`] is 48 bytes,
//! 16-byte aligned, with field offsets matching `slicer_pbr.wgsl`
//! (`InstanceInput` locations 3..7).

/// Slicer line-type buckets consumed by the shader (`line_type`).
///
/// The shader tunes roughness per bucket: outer walls glossy, infill matte,
/// bridges/overhangs dulled by cooling.
#[repr(u32)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum LineType {
    /// 0 — Outer walls, solid skin, adhesion loops. Slow = smooth, glossy.
    OuterWall = 0,
    /// 1 — Inner walls, hole and brick perimeters.
    InnerWall = 1,
    /// 2 — Sparse infill, supports, unknowns. Fast = matte.
    Infill = 2,
    /// 3 — Bridges and overhangs. High cooling = slightly dull.
    BridgeOrOverhang = 3,
}

/// Byte stride of one [`ToolpathSegmentInstance`] (= `size_of`, 48).
pub const INSTANCE_STRIDE_BYTES: usize = 48;
/// Byte stride of one unit-tube vertex (float32x3 + float32x3 + float32 = 28).
pub const VERTEX_STRIDE_BYTES: usize = 28;

/// One instanced toolpath segment.
///
/// Wire order is explicit: control point `i`, line type, control point `i+1`,
/// extrusion width, layer height, then the heat albedo (linear-light RGB,
/// baked per visualization mode; zeros in role mode) padded to the 16-byte
/// boundary.
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ToolpathSegmentInstance {
    /// Control point `i` (mm, Z-up world).
    pub start_pos: [f32; 3],
    /// Role code consumed by the shader (`line_type`). In the viz path this
    /// is the `.vir`/`.gcode` role code 0..=12 (0 = travel hairline /
    /// unknown-role, 1..=12 = printed bead roles) plus furniture rows 13/14,
    /// chrome 15..=20 and nozzle 21 — NOT the legacy [`LineType`] 0..=3
    /// slicer buckets below. `LineType::OuterWall = 0` collides with travel
    /// row 0 by value, so consumers must key travel-vs-bead off
    /// `(extrude, role)`, never off `line_type` alone.
    pub line_type: u32,
    /// Control point `i+1` (mm, Z-up world).
    pub end_pos: [f32; 3],
    /// Bead width across the segment (mm). Endpoints are averaged by the builder.
    pub extrusion_width: f32,
    /// Layer height of the segment (mm). Endpoints are averaged by the builder.
    pub layer_height: f32,
    /// Heat-mode albedo (linear-light RGB, baked per visualization mode by
    /// `vectra_layer_viz::heat_rgb`; zeros in role mode). Occupies the old
    /// 16-byte alignment padding so the 48-byte stride is unchanged.
    pub heat_rgb: [f32; 3],
}

impl ToolpathSegmentInstance {
    /// Build one instance from an endpoint pair. Width/height are averaged
    /// across the endpoints so variable-width beads taper smoothly instead of
    /// stepping per segment.
    pub fn new(
        start: [f32; 3],
        end: [f32; 3],
        line_type: u32,
        start_width_mm: f32,
        end_width_mm: f32,
        start_height_mm: f32,
        end_height_mm: f32,
    ) -> Self {
        Self {
            start_pos: start,
            line_type,
            end_pos: end,
            extrusion_width: 0.5 * (start_width_mm + end_width_mm),
            layer_height: 0.5 * (start_height_mm + end_height_mm),
            heat_rgb: [0.0; 3],
        }
    }

    /// Attach a baked heat-mode albedo (linear-light RGB). The shader uses
    /// it only when the `color_mode` uniform is non-zero on a toolpath
    /// role (`line_type <= 12`); role mode keeps zeros.
    pub fn with_heat(mut self, rgb: [f32; 3]) -> Self {
        self.heat_rgb = rgb;
        self
    }

    /// Squared segment length. Zero-length instances are dropped by the
    /// builder (closed-loop duplicate points) instead of reaching the GPU.
    pub fn len_sq(&self) -> f32 {
        let dx = self.end_pos[0] - self.start_pos[0];
        let dy = self.end_pos[1] - self.start_pos[1];
        let dz = self.end_pos[2] - self.start_pos[2];
        dx * dx + dy * dy + dz * dz
    }
}

/// Map a slicer `role_tag` (e.g. `"Perimeter::Outer"`) to a shader line type.
///
/// Prefix rules, in order:
/// - `Perimeter::Overhang` → BridgeOrOverhang (3)
/// - `Perimeter::Outer`, `Perimeter::HoleOuter` → OuterWall (0)
/// - `Perimeter::*` (Inner, HoleInner, Brick) → InnerWall (1)
/// - `Skin::*, Infill::Solid*, Ironing::*` → OuterWall (0, glossy top surfaces)
/// - `Infill::*` (rest) → Infill (2)
/// - `Bridge::*` → BridgeOrOverhang (3)
/// - `Support::*` → Infill (2, matte sacrificial)
/// - `Adhesion::*, Aero::*, Fin::*` → OuterWall (0, wall-like loops/fins)
/// - anything else (incl. empty) → Infill (2, neutral matte)
pub fn line_type_for_role_tag(tag: &str) -> u32 {
    if tag.starts_with("Perimeter::Overhang") {
        LineType::BridgeOrOverhang as u32
    } else if tag.starts_with("Perimeter::Outer") || tag == "Perimeter::HoleOuter" {
        LineType::OuterWall as u32
    } else if tag.starts_with("Perimeter::") {
        LineType::InnerWall as u32
    } else if tag.starts_with("Skin::")
        || tag.starts_with("Infill::Solid")
        || tag.starts_with("Ironing::")
    {
        LineType::OuterWall as u32
    } else if tag.starts_with("Infill::") {
        LineType::Infill as u32
    } else if tag.starts_with("Bridge::") {
        LineType::BridgeOrOverhang as u32
    } else if tag.starts_with("Support::") {
        LineType::Infill as u32
    } else if tag.starts_with("Adhesion::") || tag.starts_with("Aero::") || tag.starts_with("Fin::")
    {
        LineType::OuterWall as u32
    } else {
        LineType::Infill as u32
    }
}

/// Map a `.vir` role code (see `vir_container.rs` role table, 1..=12) to a
/// shader line type. Code 0 (unknown) and anything unassigned → Infill (2).
pub fn line_type_for_role_code(code: u8) -> u32 {
    match code {
        1 | 11 => LineType::OuterWall as u32,
        2 | 12 => LineType::InnerWall as u32,
        3 | 8 | 9 | 10 => LineType::OuterWall as u32,
        4 | 6 => LineType::Infill as u32,
        5 | 7 => LineType::BridgeOrOverhang as u32,
        _ => LineType::Infill as u32,
    }
}

/// Minimal bead-vertex view so the builder does not depend on the slicer
/// crate: position + width + height per control point.
#[derive(Copy, Clone, Debug)]
pub struct ControlPoint {
    pub pos: [f32; 3],
    pub width_mm: f32,
    pub height_mm: f32,
}

/// One bead's worth of batch input: role tag, control polyline, loop flag.
pub struct BeadInput<'a> {
    pub role_tag: &'a str,
    pub points: &'a [ControlPoint],
    pub closed: bool,
}

/// Build every instance for a layer, grouped into 4 contiguous line-type
/// buckets (outer, inner, infill, bridge) in that order.
///
/// A whole frame then renders in 4 draw calls (one base-tube mesh + one
/// instance range per bucket) instead of one draw per bead. Returns the
/// instances plus `ranges[b] = start..end` into the vec for bucket `b`.
/// Empty buckets yield empty ranges. Never panics.
pub fn build_layer_instances(
    beads: &[BeadInput],
) -> (Vec<ToolpathSegmentInstance>, [std::ops::Range<usize>; 4]) {
    let mut ranges = [0..0, 0..0, 0..0, 0..0];
    if beads.is_empty() {
        return (Vec::new(), ranges);
    }

    // Classify each bead once (stack-allocated for typical layers <= 512 beads).
    const STACK_BEAD_CAP: usize = 512;
    let mut stack_buckets = [0u8; STACK_BEAD_CAP];
    let mut heap_buckets: Vec<u8> = Vec::new();
    let bucket_slice: &mut [u8] = if beads.len() <= STACK_BEAD_CAP {
        &mut stack_buckets[..beads.len()]
    } else {
        heap_buckets.resize(beads.len(), 0);
        &mut heap_buckets
    };

    let mut upper_total = 0usize;
    let mut bucket_has_any = [false; 4];
    for (i, bead) in beads.iter().enumerate() {
        let bucket = line_type_for_role_tag(bead.role_tag) as u8;
        bucket_slice[i] = bucket;
        if bead.points.len() >= 2 {
            bucket_has_any[bucket as usize] = true;
            upper_total +=
                bead.points.len() - 1 + usize::from(bead.closed && bead.points.len() >= 3);
        }
    }

    if upper_total == 0 {
        return (Vec::new(), ranges);
    }

    let mut out = Vec::with_capacity(upper_total);
    for bucket in 0..4u32 {
        let start = out.len();
        if bucket_has_any[bucket as usize] {
            for (bead, &b) in beads.iter().zip(bucket_slice.iter()) {
                if b as u32 == bucket {
                    push_instances_with_line_type(bead.points, bucket, bead.closed, &mut out);
                }
            }
        }
        ranges[bucket as usize] = start..out.len();
    }
    (out, ranges)
}

#[inline]
fn push_instances_with_line_type(
    points: &[ControlPoint],
    line_type: u32,
    closed: bool,
    out: &mut Vec<ToolpathSegmentInstance>,
) {
    if points.len() < 2 {
        return;
    }
    let mut push_pair = |a: &ControlPoint, b: &ControlPoint| {
        let inst = ToolpathSegmentInstance::new(
            a.pos,
            b.pos,
            line_type,
            a.width_mm,
            b.width_mm,
            a.height_mm,
            b.height_mm,
        );
        if inst.len_sq() > 1e-12 {
            out.push(inst);
        }
    };
    for w in points.windows(2) {
        push_pair(&w[0], &w[1]);
    }
    if closed && points.len() >= 3 {
        let first = &points[0];
        let last = &points[points.len() - 1];
        let dx = last.pos[0] - first.pos[0];
        let dy = last.pos[1] - first.pos[1];
        let dz = last.pos[2] - first.pos[2];
        if dx * dx + dy * dy + dz * dz > 1e-12 {
            push_pair(last, first);
        }
    }
}

/// Append instances from one bead's control-point polyline directly into `out`.
///
/// - Consecutive pairs become instances (width/height averaged per pair).
/// - Zero-length pairs (duplicate points) are dropped.
/// - `closed`: when the polyline is a loop whose last point does not repeat
///   the first, the closing segment is appended.
/// - Empty/single-point input yields no instances. Never panics.
pub fn push_instances_from_vertices(
    points: &[ControlPoint],
    role_tag: &str,
    closed: bool,
    out: &mut Vec<ToolpathSegmentInstance>,
) {
    push_instances_with_line_type(points, line_type_for_role_tag(role_tag), closed, out);
}

/// Build instances from one bead's control-point polyline.
///
/// - Consecutive pairs become instances (width/height averaged per pair).
/// - Zero-length pairs (duplicate points) are dropped.
/// - `closed`: when the polyline is a loop whose last point does not repeat
///   the first, the closing segment is appended.
/// - Empty/single-point input yields no instances. Never panics.
pub fn build_instances_from_vertices(
    points: &[ControlPoint],
    role_tag: &str,
    closed: bool,
) -> Vec<ToolpathSegmentInstance> {
    if points.len() < 2 {
        return Vec::new();
    }
    let cap = points.len() - 1 + usize::from(closed && points.len() >= 3);
    let mut out = Vec::with_capacity(cap);
    push_instances_from_vertices(points, role_tag, closed, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    fn cp(x: f32, y: f32, z: f32, w: f32, h: f32) -> ControlPoint {
        ControlPoint {
            pos: [x, y, z],
            width_mm: w,
            height_mm: h,
        }
    }

    #[test]
    fn instance_layout_is_48_bytes_16_aligned_with_shader_offsets() {
        assert_eq!(size_of::<ToolpathSegmentInstance>(), 48);
        // Rust-side alignment is 4 (max field alignment); the 16-byte WGSL
        // rows hold by exact offsets plus a stride that is a multiple of 16.
        assert_eq!(size_of::<ToolpathSegmentInstance>() % 16, 0);
        assert_eq!(INSTANCE_STRIDE_BYTES, 48);
        assert_eq!(offset_of!(ToolpathSegmentInstance, start_pos), 0);
        assert_eq!(offset_of!(ToolpathSegmentInstance, line_type), 12);
        assert_eq!(offset_of!(ToolpathSegmentInstance, end_pos), 16);
        assert_eq!(offset_of!(ToolpathSegmentInstance, extrusion_width), 28);
        assert_eq!(offset_of!(ToolpathSegmentInstance, layer_height), 32);
        assert_eq!(offset_of!(ToolpathSegmentInstance, heat_rgb), 36);
        // WGSL vec3 start_pos occupies 16 bytes (12 data + 4 rounding).
        assert_eq!(
            offset_of!(ToolpathSegmentInstance, end_pos)
                - offset_of!(ToolpathSegmentInstance, start_pos),
            16
        );
    }

    #[test]
    fn pod_roundtrip_preserves_bytes() {
        let inst =
            ToolpathSegmentInstance::new([1.0, 2.0, 0.2], [4.0, 6.0, 0.2], 0, 0.42, 0.42, 0.2, 0.2);
        let bytes: &[u8] = bytemuck::bytes_of(&inst);
        assert_eq!(bytes.len(), 48);
        let back: ToolpathSegmentInstance = *bytemuck::from_bytes(bytes);
        assert_eq!(back.start_pos, [1.0, 2.0, 0.2]);        assert_eq!(back.end_pos, [4.0, 6.0, 0.2]);
        assert_eq!(back.line_type, 0);
        assert_eq!(back.extrusion_width, 0.42);
        assert_eq!(back.layer_height, 0.2);
        assert_eq!(back.heat_rgb, [0.0; 3]);
        let v = vec![inst, inst];
        assert_eq!(bytemuck::cast_slice::<_, u8>(&v).len(), 96);
    }

    #[test]
    fn role_tags_cover_every_slicer_prefix_plus_fallbacks() {
        let cases: &[(&str, u32)] = &[
            ("Perimeter::Outer", 0),
            ("Perimeter::Inner", 1),
            ("Perimeter::HoleOuter", 0),
            ("Perimeter::HoleInner", 1),
            ("Perimeter::BrickStaggeredFull", 1),
            ("Perimeter::Overhang::Severe", 3),
            ("Perimeter::Overhang", 3),
            ("Skin::SolidTop", 0),
            ("Skin::TopSurface", 0),
            ("Skin::SolidBottom", 0),
            ("Infill::Solid", 0),
            ("Infill::Gyroid", 2),
            ("Infill::Sparse", 2),
            ("Ironing::Pass", 0),
            ("Bridge::Line", 3),
            ("Support::OrganicTree", 2),
            ("Support::Interface", 2),
            ("Adhesion::Skirt", 0),
            ("Adhesion::Brim", 0),
            ("Raft::Base", 2), // unknown prefix -> matte fallback
            ("Aero::WindbreakFin", 0),
            ("Fin::Anchor", 0),
            ("Travel", 2),
            ("", 2),
        ];
        for (tag, want) in cases {
            assert_eq!(line_type_for_role_tag(tag), *want, "tag {tag:?}");
        }
    }

    #[test]
    fn role_codes_cover_vir_table_0_to_12_plus_unassigned() {
        let cases: &[(u8, u32)] = &[
            (0, 2), // unknown
            (1, 0),
            (2, 1),
            (3, 0),
            (4, 2),
            (5, 3),
            (6, 2),
            (7, 3),
            (8, 0),
            (9, 0),
            (10, 0),
            (11, 0),
            (12, 1),
            (13, 2),
            (255, 2), // unassigned -> matte fallback
        ];
        for (code, want) in cases {
            assert_eq!(line_type_for_role_code(*code), *want, "code {code}");
        }
        // Tag/code mappings agree on every known role.
        let pairs: &[(&str, u8)] = &[
            ("Perimeter::Outer", 1),
            ("Perimeter::Inner", 2),
            ("Skin::SolidTop", 3),
            ("Infill::Gyroid", 4),
            ("Bridge::Line", 5),
            ("Support::X", 6),
            ("Perimeter::Overhang::Mild", 7),
            ("Adhesion::Brim", 8),
            ("Adhesion::Skirt", 9),
            ("Aero::Fin", 10),
            ("Perimeter::HoleOuter", 11),
            ("Perimeter::BrickFull", 12),
        ];
        for (tag, code) in pairs {
            assert_eq!(
                line_type_for_role_tag(tag),
                line_type_for_role_code(*code),
                "tag {tag:?} vs code {code}"
            );
        }
    }

    #[test]
    fn builder_averages_widths_and_skips_degenerates() {
        // Open polyline: 3 points -> 2 instances, widths averaged per pair.
        let pts = vec![
            cp(0.0, 0.0, 0.2, 0.40, 0.20),
            cp(10.0, 0.0, 0.2, 0.44, 0.22),
            cp(10.0, 10.0, 0.2, 0.44, 0.22),
        ];
        let insts = build_instances_from_vertices(&pts, "Perimeter::Outer", false);
        assert_eq!(insts.len(), 2);
        assert_eq!(insts[0].line_type, 0);
        assert!((insts[0].extrusion_width - 0.42).abs() < 1e-6);
        assert!((insts[0].layer_height - 0.21).abs() < 1e-6);
        assert_eq!(insts[1].start_pos, [10.0, 0.0, 0.2]);
        // Duplicate consecutive point: dropped, survivor kept.
        let dup = vec![
            cp(0.0, 0.0, 0.2, 0.42, 0.2),
            cp(0.0, 0.0, 0.2, 0.42, 0.2),
            cp(5.0, 0.0, 0.2, 0.42, 0.2),
        ];
        assert_eq!(
            build_instances_from_vertices(&dup, "Infill::Gyroid", false).len(),
            1
        );
    }

    #[test]
    fn builder_closed_loop_appends_closing_segment_once() {
        // Square without repeated first point, closed -> 4 instances.
        let sq = vec![
            cp(0.0, 0.0, 0.2, 0.42, 0.2),
            cp(10.0, 0.0, 0.2, 0.42, 0.2),
            cp(10.0, 10.0, 0.2, 0.42, 0.2),
            cp(0.0, 10.0, 0.2, 0.42, 0.2),
        ];
        let closed = build_instances_from_vertices(&sq, "Perimeter::Outer", true);
        assert_eq!(closed.len(), 4);
        assert_eq!(closed[3].end_pos, [0.0, 0.0, 0.2]);
        // Same square left open -> 3 instances.
        assert_eq!(
            build_instances_from_vertices(&sq, "Perimeter::Outer", false).len(),
            3
        );
        // Already-closed polyline (last == first) + closed flag: no double segment.
        let mut shut = sq.clone();
        shut.push(cp(0.0, 0.0, 0.2, 0.42, 0.2));
        assert_eq!(
            build_instances_from_vertices(&shut, "Perimeter::Outer", true).len(),
            4
        );
        // Degenerate inputs yield nothing, never panic.
        assert!(build_instances_from_vertices(&[], "Infill::X", false).is_empty());
        assert!(
            build_instances_from_vertices(&[cp(0.0, 0.0, 0.2, 0.42, 0.2)], "Infill::X", true)
                .is_empty()
        );
        let two_same = vec![cp(1.0, 1.0, 0.2, 0.42, 0.2), cp(1.0, 1.0, 0.2, 0.42, 0.2)];
        assert!(build_instances_from_vertices(&two_same, "Bridge::Line", false).is_empty());
    }

    #[test]
    fn batch_build_groups_four_contiguous_buckets_in_order() {
        let outer = vec![cp(0.0, 0.0, 0.2, 0.42, 0.2), cp(10.0, 0.0, 0.2, 0.42, 0.2)];
        let inner = vec![cp(0.0, 1.0, 0.2, 0.40, 0.2), cp(10.0, 1.0, 0.2, 0.40, 0.2)];
        let infill = vec![
            cp(0.0, 2.0, 0.2, 0.45, 0.2),
            cp(5.0, 2.0, 0.2, 0.45, 0.2),
            cp(5.0, 7.0, 0.2, 0.45, 0.2),
        ];
        let bridge = vec![cp(0.0, 3.0, 5.0, 0.34, 0.2), cp(20.0, 3.0, 5.0, 0.34, 0.2)];
        // Deliberately shuffled input order: output must still be bucket-ordered.
        let beads = [
            BeadInput {
                role_tag: "Infill::Gyroid",
                points: &infill,
                closed: false,
            },
            BeadInput {
                role_tag: "Bridge::Line",
                points: &bridge,
                closed: false,
            },
            BeadInput {
                role_tag: "Perimeter::Outer",
                points: &outer,
                closed: false,
            },
            BeadInput {
                role_tag: "Perimeter::Inner",
                points: &inner,
                closed: false,
            },
        ];
        let (insts, ranges) = build_layer_instances(&beads);
        assert_eq!(insts.len(), 1 + 1 + 2 + 1);
        assert_eq!(ranges[0], 0..1);
        assert_eq!(ranges[1], 1..2);
        assert_eq!(ranges[2], 2..4);
        assert_eq!(ranges[3], 4..5);
        for (bucket, range) in ranges.iter().enumerate() {
            for inst in &insts[range.clone()] {
                assert_eq!(inst.line_type, bucket as u32, "bucket {bucket} is pure");
            }
        }
        // Empty layer: no instances, all ranges empty.
        let (empty, eranges) = build_layer_instances(&[]);
        assert!(empty.is_empty());
        assert!(eranges.iter().all(|r| r.is_empty()));
    }

    #[test]
    fn push_instances_from_vertices_covers_append_closed_and_degenerate_cases() {
        let sentinel = ToolpathSegmentInstance::new(
            [99.0, 99.0, 99.0],
            [100.0, 99.0, 99.0],
            7,
            0.4,
            0.4,
            0.2,
            0.2,
        );
        let mut out = vec![sentinel];

        // Empty and single-point inputs leave `out` untouched.
        push_instances_from_vertices(&[], "Perimeter::Outer", false, &mut out);
        push_instances_from_vertices(&[cp(0.0, 0.0, 0.2, 0.4, 0.2)], "Perimeter::Outer", true, &mut out);
        assert_eq!(out.len(), 1);

        // Zero-length segments are filtered out even in a closed triangle with duplicate closing vertex.
        let loop_with_dup = vec![
            cp(0.0, 0.0, 0.2, 0.40, 0.20),
            cp(0.0, 0.0, 0.2, 0.40, 0.20), // duplicate point -> filtered
            cp(4.0, 0.0, 0.2, 0.44, 0.22),
            cp(4.0, 4.0, 0.2, 0.44, 0.22),
            cp(0.0, 0.0, 0.2, 0.40, 0.20), // explicit closing vertex -> no extra closing seg
        ];
        push_instances_from_vertices(&loop_with_dup, "Perimeter::Inner", true, &mut out);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0].line_type, 7);
        assert!(out[1..].iter().all(|i| i.line_type == LineType::InnerWall as u32));
        assert_eq!(out[3].end_pos, [0.0, 0.0, 0.2]);

        // Closed loop without duplicate closing vertex appends closing segment.
        let open_tri = vec![
            cp(0.0, 0.0, 0.4, 0.42, 0.20),
            cp(2.0, 0.0, 0.4, 0.42, 0.20),
            cp(1.0, 2.0, 0.4, 0.42, 0.20),
        ];
        let before = out.len();
        push_instances_from_vertices(&open_tri, "Bridge::Line", true, &mut out);
        assert_eq!(out.len() - before, 3);
        assert_eq!(out.last().unwrap().line_type, LineType::BridgeOrOverhang as u32);
        assert_eq!(out.last().unwrap().end_pos, [0.0, 0.0, 0.4]);
    }

    #[test]
    fn build_layer_instances_matches_reference_across_buckets_and_heap_threshold() {
        fn ref_build_layer_instances(
            beads: &[BeadInput],
        ) -> (Vec<ToolpathSegmentInstance>, [std::ops::Range<usize>; 4]) {
            let mut out = Vec::new();
            let mut ranges = [0..0, 0..0, 0..0, 0..0];
            for bucket in 0..4u32 {
                let start = out.len();
                for bead in beads {
                    if line_type_for_role_tag(bead.role_tag) != bucket {
                        continue;
                    }
                    out.extend(build_instances_from_vertices(
                        bead.points,
                        bead.role_tag,
                        bead.closed,
                    ));
                }
                ranges[bucket as usize] = start..out.len();
            }
            (out, ranges)
        }

        // All-degenerate layer (non-empty beads slice, 0 valid segments).
        let single = [cp(1.0, 2.0, 0.2, 0.4, 0.2)];
        let dup = [cp(1.0, 2.0, 0.2, 0.4, 0.2), cp(1.0, 2.0, 0.2, 0.4, 0.2)];
        let degen_beads = [
            BeadInput { role_tag: "Perimeter::Outer", points: &[], closed: false },
            BeadInput { role_tag: "Infill::Gyroid", points: &single, closed: true },
            BeadInput { role_tag: "Bridge::Line", points: &dup, closed: false },
        ];
        let (d_insts, d_ranges) = build_layer_instances(&degen_beads);
        assert!(d_insts.is_empty());
        assert_eq!(d_ranges, [0..0, 0..0, 0..0, 0..0]);

        // Exercise >512 beads (heap fallback for bucket tags) across all 4 buckets + empty/dup beads.
        let roles = [
            "Perimeter::Outer",
            "Perimeter::Inner",
            "Infill::Gyroid",
            "Bridge::Line",
            "Skin::TopSurface",
            "Perimeter::HoleInner",
            "Support::Tree",
            "Perimeter::Overhang::Severe",
        ];
        let poly_open = [
            cp(0.0, 0.0, 0.2, 0.42, 0.20),
            cp(5.0, 0.0, 0.2, 0.44, 0.22),
            cp(5.0, 0.0, 0.2, 0.44, 0.22), // duplicate vertex inside bead
            cp(5.0, 5.0, 0.2, 0.40, 0.20),
        ];
        let poly_closed = [
            cp(0.0, 0.0, 0.4, 0.40, 0.20),
            cp(3.0, 0.0, 0.4, 0.40, 0.20),
            cp(3.0, 3.0, 0.4, 0.40, 0.20),
        ];
        let poly_closed_dup = [
            cp(0.0, 0.0, 0.6, 0.40, 0.20),
            cp(2.0, 0.0, 0.6, 0.40, 0.20),
            cp(2.0, 2.0, 0.6, 0.40, 0.20),
            cp(0.0, 0.0, 0.6, 0.40, 0.20),
        ];

        let mut beads = Vec::with_capacity(640);
        for i in 0..640 {
            let role_tag = roles[i % roles.len()];
            match i % 5 {
                0 => beads.push(BeadInput { role_tag, points: &poly_open, closed: false }),
                1 => beads.push(BeadInput { role_tag, points: &poly_closed, closed: true }),
                2 => beads.push(BeadInput { role_tag, points: &poly_closed_dup, closed: true }),
                3 => beads.push(BeadInput { role_tag, points: &single, closed: false }),
                _ => beads.push(BeadInput { role_tag, points: &dup, closed: false }),
            }
        }

        let (got_insts, got_ranges) = build_layer_instances(&beads);
        let (ref_insts, ref_ranges) = ref_build_layer_instances(&beads);
        assert_eq!(got_ranges, ref_ranges);
        assert_eq!(got_insts.len(), ref_insts.len());
        for (a, b) in got_insts.iter().zip(ref_insts.iter()) {
            assert_eq!(bytemuck::bytes_of(a), bytemuck::bytes_of(b));
        }
    }

    #[test]
    fn bench_build_layer_instances_2k_beads() {
        fn ref_build_layer_instances(
            beads: &[BeadInput],
        ) -> (Vec<ToolpathSegmentInstance>, [std::ops::Range<usize>; 4]) {
            let mut out = Vec::new();
            let mut ranges = [0..0, 0..0, 0..0, 0..0];
            for bucket in 0..4u32 {
                let start = out.len();
                for bead in beads {
                    if line_type_for_role_tag(bead.role_tag) != bucket {
                        continue;
                    }
                    out.extend(build_instances_from_vertices(
                        bead.points,
                        bead.role_tag,
                        bead.closed,
                    ));
                }
                ranges[bucket as usize] = start..out.len();
            }
            (out, ranges)
        }

        let roles = [
            "Perimeter::Outer",
            "Perimeter::Inner",
            "Infill::Gyroid",
            "Bridge::Line",
            "Skin::TopSurface",
            "Support::Tree",
        ];
        let pts: Vec<ControlPoint> = (0..12)
            .map(|k| cp(k as f32 * 0.5, (k % 3) as f32 * 0.4, 0.2, 0.42, 0.20))
            .collect();
        let beads: Vec<BeadInput> = (0..2_000)
            .map(|i| BeadInput {
                role_tag: roles[i % roles.len()],
                points: &pts,
                closed: i % 2 == 0,
            })
            .collect();

        let t0 = std::time::Instant::now();
        let (got_insts, got_ranges) = build_layer_instances(&beads);
        let new_dt = t0.elapsed();

        let t1 = std::time::Instant::now();
        let (ref_insts, ref_ranges) = ref_build_layer_instances(&beads);
        let ref_dt = t1.elapsed();

        assert_eq!(got_ranges, ref_ranges);
        assert_eq!(got_insts.len(), ref_insts.len());
        eprintln!(
            "[bench] build_layer_instances 2k beads ({} instances): new={:.3}ms vs ref={:.3}ms",
            got_insts.len(),
            new_dt.as_secs_f64() * 1000.0,
            ref_dt.as_secs_f64() * 1000.0,
        );
    }

    #[test]
    fn build_layer_instances_exact_stack_cap_and_closed_2pt_bead() {
        let two_pts = [
            cp(0.0, 0.0, 0.2, 0.42, 0.20),
            cp(4.0, 0.0, 0.2, 0.42, 0.20),
        ];
        let three_pts = [
            cp(0.0, 0.0, 0.2, 0.42, 0.20),
            cp(2.0, 0.0, 0.2, 0.42, 0.20),
            cp(1.0, 2.0, 0.2, 0.42, 0.20),
        ];
        // A 2-point bead with closed=true must emit only 1 segment (no duplicate reverse closing seg)
        let mut out_2pt = Vec::new();
        push_instances_from_vertices(&two_pts, "Perimeter::Outer", true, &mut out_2pt);
        assert_eq!(out_2pt.len(), 1);

        let roles = [
            "Perimeter::Outer",
            "Perimeter::Inner",
            "Infill::Gyroid",
            "Bridge::Line",
        ];
        for count in [512usize, 513usize] {
            let beads: Vec<BeadInput> = (0..count)
                .map(|i| BeadInput {
                    role_tag: roles[i % roles.len()],
                    points: if i % 2 == 0 { &two_pts } else { &three_pts },
                    closed: true,
                })
                .collect();
            let (got_insts, got_ranges) = build_layer_instances(&beads);

            let mut ref_insts = Vec::new();
            let mut ref_ranges = [0..0, 0..0, 0..0, 0..0];
            for bucket in 0..4u32 {
                let start = ref_insts.len();
                for bead in &beads {
                    if line_type_for_role_tag(bead.role_tag) == bucket {
                        ref_insts.extend(build_instances_from_vertices(
                            bead.points,
                            bead.role_tag,
                            bead.closed,
                        ));
                    }
                }
                ref_ranges[bucket as usize] = start..ref_insts.len();
            }
            assert_eq!(got_ranges, ref_ranges, "count={count}");
            assert_eq!(got_insts.len(), ref_insts.len(), "count={count}");
            for (a, b) in got_insts.iter().zip(ref_insts.iter()) {
                assert_eq!(bytemuck::bytes_of(a), bytemuck::bytes_of(b));
            }
        }
    }
}
