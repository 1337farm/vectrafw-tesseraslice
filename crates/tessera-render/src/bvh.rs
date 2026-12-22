//! Compact packed vertex/bead formats and iterative 3-axis 12-bin SAH flat BVH
//! builder for Tier 2B progressive compute path tracing (`pathtrace_v2.wgsl`).
//!
//! Design choices:
//! - [`PtVertex`] is strictly 24 bytes (no `vec3` 16-byte WGSL padding) with
//!   octahedral `snorm16x2` normals and extrusion tangents (Cigolle et al. 2014).
//! - [`PtBead`] is strictly 32 bytes (two `vec4<f32>` in WGSL) representing an
//!   exact analytical elliptic-cross-section capsule (`r_xy = width/2`,
//!   `r_z = height/2`) — 12× fewer primitives than polygonized swept tubes,
//!   with exact $C^1$ analytical normals and zero polygon faceting.
//! - [`BvhNode`] is strictly 32 bytes (cache-line-friendly, 24-bit right-child
//!   index up to 16.7M nodes, low 8 bits primitive count, `0` = internal).
//! - Iterative build avoids recursion stack overflow on WASM32's 1 MiB stack.
//! - Always emits at least 1 dummy leaf node so WebGPU storage bindings stay
//!   non-empty even on an empty scene (the shader gates traversal on `has_bvh`).

use bytemuck::{Pod, Zeroable};

/// Packed path-tracer vertex (24 bytes, 4-byte aligned in Rust and WGSL).
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, Pod, Zeroable)]
pub struct PtVertex {
    pub px: f32,
    pub py: f32,
    pub pz: f32,
    /// Octahedral `snorm16x2` unit surface normal.
    pub n_oct: u32,
    /// Octahedral `snorm16x2` unit nozzle extrusion tangent.
    pub t_oct: u32,
    /// Low 16 bits: `profile_v` in `[-1, 1]` as `snorm16`; high 16 bits: `mat_id`.
    pub v_mat: u32,
}

impl PtVertex {
    #[inline]
    pub fn new(pos: [f32; 3], normal: [f32; 3], tangent: [f32; 3], profile_v: f32, mat_id: u16) -> Self {
        let qv = (profile_v.clamp(-1.0, 1.0) * 32767.0).round() as i16 as u16;
        Self {
            px: pos[0],
            py: pos[1],
            pz: pos[2],
            n_oct: encode_oct_snorm16(normal),
            t_oct: encode_oct_snorm16(tangent),
            v_mat: (qv as u32) | ((mat_id as u32) << 16),
        }
    }

    #[inline]
    pub fn pos(self) -> [f32; 3] {
        [self.px, self.py, self.pz]
    }
}

/// Analytical elliptic-cross-section extruded filament capsule (32 bytes, matches
/// two `vec4<f32>` in `pathtrace_v2.wgsl`).
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, Pod, Zeroable)]
pub struct PtBead {
    /// `[ax, ay, az, r_xy]` — start centerline mm and horizontal half-width `width * 0.5`.
    pub a_rxy: [f32; 4],
    /// `[bx, by, bz, r_z]` — end centerline mm and vertical half-height `height * 0.5`.
    pub b_rz: [f32; 4],
}

impl PtBead {
    /// Stores `[ax, ay, az, r_xy]` and `[bx, by, bz, sz = r_xy / r_z]` so the GPU
    /// never divides per ray-bead test while preserving exact 3D capsule precision.
    #[inline]
    pub fn new(a: [f32; 3], b: [f32; 3], r_xy: f32, r_z: f32) -> Self {
        let rxy = r_xy.max(0.025);
        let rz = r_z.max(0.01);
        Self {
            a_rxy: [a[0], a[1], a[2], rxy],
            b_rz: [b[0], b[1], b[2], rxy / rz],
        }
    }

    #[inline]
    pub fn r_z(self) -> f32 {
        self.a_rxy[3] / self.b_rz[3].max(1e-4)
    }

    #[inline]
    pub fn aabb(self) -> ([f32; 3], [f32; 3]) {
        let rxy = self.a_rxy[3];
        let rz = self.r_z();
        (
            [
                self.a_rxy[0].min(self.b_rz[0]) - rxy,
                self.a_rxy[1].min(self.b_rz[1]) - rxy,
                self.a_rxy[2].min(self.b_rz[2]) - rz,
            ],
            [
                self.a_rxy[0].max(self.b_rz[0]) + rxy,
                self.a_rxy[1].max(self.b_rz[1]) + rxy,
                self.a_rxy[2].max(self.b_rz[2]) + rz,
            ],
        )
    }
}

/// 32-byte flat binary BVH node matching `pathtrace_v2.wgsl`.
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, Pod, Zeroable)]
pub struct BvhNode {
    pub min_x: f32,
    pub min_y: f32,
    pub min_z: f32,
    /// If `count == 0`: left child index. Else: first primitive index.
    pub left_or_first: u32,
    pub max_x: f32,
    pub max_y: f32,
    pub max_z: f32,
    /// Low 8 bits: primitive count (`0` = internal). High 24 bits: right child index.
    pub count_and_right: u32,
}

impl BvhNode {
    #[inline]
    pub fn tri_count(self) -> u32 {
        self.count_and_right & 0xFF
    }

    #[inline]
    pub fn right_child(self) -> u32 {
        self.count_and_right >> 8
    }

    #[inline]
    fn leaf(bmin: [f32; 3], bmax: [f32; 3], first: u32, count: u32) -> Self {
        debug_assert!(count > 0 && count <= 255);
        Self {
            min_x: bmin[0],
            min_y: bmin[1],
            min_z: bmin[2],
            left_or_first: first,
            max_x: bmax[0],
            max_y: bmax[1],
            max_z: bmax[2],
            count_and_right: count & 0xFF,
        }
    }

    #[inline]
    fn internal(bmin: [f32; 3], bmax: [f32; 3], left: u32, right: u32) -> Self {
        debug_assert!(right < (1 << 24));
        Self {
            min_x: bmin[0],
            min_y: bmin[1],
            min_z: bmin[2],
            left_or_first: left,
            max_x: bmax[0],
            max_y: bmax[1],
            max_z: bmax[2],
            count_and_right: right << 8,
        }
    }
}

/// Encode a unit 3D vector into octahedral `snorm16x2` (matches WGSL `unpack2x16snorm`).
#[inline]
pub fn encode_oct_snorm16(n: [f32; 3]) -> u32 {
    let sum = n[0].abs() + n[1].abs() + n[2].abs();
    let (mut ox, mut oy) = if sum > 1e-12 && sum.is_finite() {
        (n[0] / sum, n[1] / sum)
    } else {
        (0.0, 0.0)
    };
    if n[2] < 0.0 {
        let sx = if ox >= 0.0 { 1.0 } else { -1.0 };
        let sy = if oy >= 0.0 { 1.0 } else { -1.0 };
        (ox, oy) = ((1.0 - oy.abs()) * sx, (1.0 - ox.abs()) * sy);
    }
    let qx = (ox.clamp(-1.0, 1.0) * 32767.0).round() as i16 as u16;
    let qy = (oy.clamp(-1.0, 1.0) * 32767.0).round() as i16 as u16;
    (qx as u32) | ((qy as u32) << 16)
}

/// Decode an octahedral `snorm16x2` vector (Rust mirror of WGSL `decode_oct`).
#[inline]
pub fn decode_oct_snorm16(packed: u32) -> [f32; 3] {
    let fx = ((packed & 0xFFFF) as i16 as f32 / 32767.0).clamp(-1.0, 1.0);
    let fy = (((packed >> 16) & 0xFFFF) as i16 as f32 / 32767.0).clamp(-1.0, 1.0);
    let mut nx = fx;
    let mut ny = fy;
    let nz = 1.0 - fx.abs() - fy.abs();
    let t = (-nz).max(0.0);
    nx += if nx >= 0.0 { -t } else { t };
    ny += if ny >= 0.0 { -t } else { t };
    let l = (nx * nx + ny * ny + nz * nz).sqrt().max(1e-12);
    [nx / l, ny / l, nz / l]
}

#[derive(Copy, Clone)]
struct PrimRef {
    bmin: [f32; 3],
    bmax: [f32; 3],
    centroid: [f32; 3],
    prim_idx: u32,
}

#[inline]
fn empty_aabb() -> ([f32; 3], [f32; 3]) {
    ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3])
}

#[inline]
fn grow_aabb(bmin: &mut [f32; 3], bmax: &mut [f32; 3], pmin: [f32; 3], pmax: [f32; 3]) {
    bmin[0] = bmin[0].min(pmin[0]);
    bmin[1] = bmin[1].min(pmin[1]);
    bmin[2] = bmin[2].min(pmin[2]);
    bmax[0] = bmax[0].max(pmax[0]);
    bmax[1] = bmax[1].max(pmax[1]);
    bmax[2] = bmax[2].max(pmax[2]);
}

#[inline]
fn grow_pt(bmin: &mut [f32; 3], bmax: &mut [f32; 3], p: [f32; 3]) {
    bmin[0] = bmin[0].min(p[0]);
    bmin[1] = bmin[1].min(p[1]);
    bmin[2] = bmin[2].min(p[2]);
    bmax[0] = bmax[0].max(p[0]);
    bmax[1] = bmax[1].max(p[1]);
    bmax[2] = bmax[2].max(p[2]);
}

#[inline]
fn half_area(bmin: [f32; 3], bmax: [f32; 3]) -> f32 {
    let dx = (bmax[0] - bmin[0]).max(0.0);
    let dy = (bmax[1] - bmin[1]).max(0.0);
    let dz = (bmax[2] - bmin[2]).max(0.0);
    dx * dy + dy * dz + dz * dx
}

fn build_bvh_from_refs(refs: &mut [PrimRef], max_leaf_prims: usize) -> Vec<BvhNode> {
    let prim_count = refs.len();
    if prim_count == 0 {
        return vec![BvhNode::default()];
    }
    // Keep total node count safely below 2^24 (24-bit right_child field).
    let leaf_cap = max_leaf_prims.clamp(1, 255).max((prim_count / 6_000_000).min(255));
    let mut nodes = Vec::with_capacity((prim_count / leaf_cap.max(1)) * 2 + 2);
    nodes.push(BvhNode::default());

    const BINS: usize = 12;
    const MAX_DEPTH: u32 = 30;
    // Compute root bounds once; every child inherits its bounds directly from
    // the partition loop, eliminating one full `PrimRef` scan per tree level.
    let (mut root_bmin, mut root_bmax) = empty_aabb();
    let (mut root_cmin, mut root_cmax) = empty_aabb();
    for r in refs.iter() {
        grow_aabb(&mut root_bmin, &mut root_bmax, r.bmin, r.bmax);
        grow_pt(&mut root_cmin, &mut root_cmax, r.centroid);
    }

    struct WorkItem {
        node_idx: usize,
        start: usize,
        len: usize,
        depth: u32,
        bmin: [f32; 3],
        bmax: [f32; 3],
        cmin: [f32; 3],
        cmax: [f32; 3],
    }

    let mut stack: Vec<WorkItem> = Vec::with_capacity(64);
    stack.push(WorkItem {
        node_idx: 0,
        start: 0,
        len: prim_count,
        depth: 0,
        bmin: root_bmin,
        bmax: root_bmax,
        cmin: root_cmin,
        cmax: root_cmax,
    });

    while let Some(item) = stack.pop() {
        let WorkItem {
            node_idx,
            start,
            len,
            depth,
            mut bmin,
            mut bmax,
            cmin,
            cmax,
        } = item;
        // Pad degenerate zero-thickness slabs by 1e-4 mm so axis-aligned ray
        // slab intersection never suffers exact-equality misses.
        for a in 0..3 {
            if bmax[a] - bmin[a] < 1e-4 {
                bmin[a] -= 5e-5;
                bmax[a] += 5e-5;
            }
        }
        if len <= leaf_cap || (depth >= MAX_DEPTH && len <= 255) || nodes.len() + 2 >= (1 << 24) {
            // If degenerate deep pile > 255, split in half below instead of overflowing u8.
            if len <= 255 {
                nodes[node_idx] = BvhNode::leaf(bmin, bmax, start as u32, len as u32);
                continue;
            }
        }

        let slice = &mut refs[start..start + len];
        let extent = [cmax[0] - cmin[0], cmax[1] - cmin[1], cmax[2] - cmin[2]];

        let mut mid = len / 2;
        let (mut lbmin, mut lbmax) = empty_aabb();
        let (mut lcmin, mut lcmax) = empty_aabb();
        let (mut rbmin, mut rbmax) = empty_aabb();
        let (mut rcmin, mut rcmax) = empty_aabb();
        let mut bounds_computed = false;

        if depth < MAX_DEPTH - 2 {
            // Full 3-axis binned SAH: evaluates X, Y, and Z splits and picks the
            // globally lowest-cost partition. For layered 3D prints (flat Z-slabs +
            // curved XY walls), evaluating all 3 axes significantly tightens child
            // AABBs and reduces GPU ray-box + ray-primitive intersection counts.
            let mut best_cost = f32::INFINITY;
            let mut best_axis = 0usize;
            let mut best_split_pos = 0.0f32;
            let mut found_split = false;

            let mut bin_min = [[[f32::INFINITY; 3]; BINS]; 3];
            let mut bin_max = [[[f32::NEG_INFINITY; 3]; BINS]; 3];
            let mut bin_cnt = [[0u32; BINS]; 3];
            let mut scale = [0.0f32; 3];
            let mut active = [false; 3];
            for axis in 0..3usize {
                if extent[axis] > 1e-6 {
                    scale[axis] = (BINS as f32) / extent[axis];
                    active[axis] = true;
                }
            }
            if active[0] && active[1] && active[2] {
                let s0 = scale[0];
                let s1 = scale[1];
                let s2 = scale[2];
                let c0 = cmin[0];
                let c1 = cmin[1];
                let c2 = cmin[2];
                for r in slice.iter() {
                    let b0 = (((r.centroid[0] - c0) * s0) as usize).min(BINS - 1);
                    bin_cnt[0][b0] += 1;
                    grow_aabb(&mut bin_min[0][b0], &mut bin_max[0][b0], r.bmin, r.bmax);

                    let b1 = (((r.centroid[1] - c1) * s1) as usize).min(BINS - 1);
                    bin_cnt[1][b1] += 1;
                    grow_aabb(&mut bin_min[1][b1], &mut bin_max[1][b1], r.bmin, r.bmax);

                    let b2 = (((r.centroid[2] - c2) * s2) as usize).min(BINS - 1);
                    bin_cnt[2][b2] += 1;
                    grow_aabb(&mut bin_min[2][b2], &mut bin_max[2][b2], r.bmin, r.bmax);
                }
            } else if active[0] || active[1] || active[2] {
                for r in slice.iter() {
                    if active[0] {
                        let b = (((r.centroid[0] - cmin[0]) * scale[0]) as usize).min(BINS - 1);
                        bin_cnt[0][b] += 1;
                        grow_aabb(&mut bin_min[0][b], &mut bin_max[0][b], r.bmin, r.bmax);
                    }
                    if active[1] {
                        let b = (((r.centroid[1] - cmin[1]) * scale[1]) as usize).min(BINS - 1);
                        bin_cnt[1][b] += 1;
                        grow_aabb(&mut bin_min[1][b], &mut bin_max[1][b], r.bmin, r.bmax);
                    }
                    if active[2] {
                        let b = (((r.centroid[2] - cmin[2]) * scale[2]) as usize).min(BINS - 1);
                        bin_cnt[2][b] += 1;
                        grow_aabb(&mut bin_min[2][b], &mut bin_max[2][b], r.bmin, r.bmax);
                    }
                }
            }
            if active[0] || active[1] || active[2] {
                for axis in 0..3usize {
                    if !active[axis] {
                        continue;
                    }
                    let mut left_area = [0.0f32; BINS - 1];
                    let mut left_cnt = [0u32; BINS - 1];
                    let (mut lmin, mut lmax) = empty_aabb();
                    let mut lsum = 0u32;
                    for i in 0..BINS - 1 {
                        lsum += bin_cnt[axis][i];
                        if bin_cnt[axis][i] > 0 {
                            grow_aabb(&mut lmin, &mut lmax, bin_min[axis][i], bin_max[axis][i]);
                        }
                        left_cnt[i] = lsum;
                        left_area[i] = if lsum > 0 { half_area(lmin, lmax) } else { 0.0 };
                    }
                    let (mut rmin, mut rmax) = empty_aabb();
                    let mut rsum = 0u32;
                    for i in (1..BINS).rev() {
                        rsum += bin_cnt[axis][i];
                        if bin_cnt[axis][i] > 0 {
                            grow_aabb(&mut rmin, &mut rmax, bin_min[axis][i], bin_max[axis][i]);
                        }
                        let lc = left_cnt[i - 1];
                        if lc > 0 && rsum > 0 {
                            let cost = left_area[i - 1] * (lc as f32) + half_area(rmin, rmax) * (rsum as f32);
                            if cost < best_cost {
                                best_cost = cost;
                                best_axis = axis;
                                best_split_pos = cmin[axis] + (i as f32) / scale[axis];
                                found_split = true;
                            }
                        }
                    }
                }
            }

            if found_split {
                let mut i = 0usize;
                let mut j = len;
                while i < j {
                    let r = slice[i];
                    if r.centroid[best_axis] < best_split_pos {
                        grow_aabb(&mut lbmin, &mut lbmax, r.bmin, r.bmax);
                        grow_pt(&mut lcmin, &mut lcmax, r.centroid);
                        i += 1;
                    } else {
                        grow_aabb(&mut rbmin, &mut rbmax, r.bmin, r.bmax);
                        grow_pt(&mut rcmin, &mut rcmax, r.centroid);
                        j -= 1;
                        slice.swap(i, j);
                    }
                }
                if i > 0 && i < len {
                    mid = i;
                    bounds_computed = true;
                }
            }
        }

        if !bounds_computed {
            (lbmin, lbmax) = empty_aabb();
            (lcmin, lcmax) = empty_aabb();
            (rbmin, rbmax) = empty_aabb();
            (rcmin, rcmax) = empty_aabb();
            for r in &slice[..mid] {
                grow_aabb(&mut lbmin, &mut lbmax, r.bmin, r.bmax);
                grow_pt(&mut lcmin, &mut lcmax, r.centroid);
            }
            for r in &slice[mid..] {
                grow_aabb(&mut rbmin, &mut rbmax, r.bmin, r.bmax);
                grow_pt(&mut rcmin, &mut rcmax, r.centroid);
            }
        }

        let left_idx = nodes.len();
        let right_idx = left_idx + 1;
        nodes.push(BvhNode::default());
        nodes.push(BvhNode::default());
        nodes[node_idx] = BvhNode::internal(bmin, bmax, left_idx as u32, right_idx as u32);
        // Push larger child first so the smaller child is processed first (keeps
        // DFS stack compact and matches front-to-back cache locality).
        let left_len = mid;
        let right_len = len - mid;
        let left_item = WorkItem {
            node_idx: left_idx,
            start,
            len: left_len,
            depth: depth + 1,
            bmin: lbmin,
            bmax: lbmax,
            cmin: lcmin,
            cmax: lcmax,
        };
        let right_item = WorkItem {
            node_idx: right_idx,
            start: start + mid,
            len: right_len,
            depth: depth + 1,
            bmin: rbmin,
            bmax: rbmax,
            cmin: rcmin,
            cmax: rcmax,
        };
        if left_len >= right_len {
            stack.push(left_item);
            stack.push(right_item);
        } else {
            stack.push(right_item);
            stack.push(left_item);
        }
    }

    nodes
}

/// Build a flat binary BVH over `indices` (triangle list into `verts`) using
/// iterative 3-axis 12-bin SAH. Returns `(nodes, reordered_indices)`.
///
/// When `indices` has fewer than 3 elements, returns a single empty placeholder
/// node and an empty index list so GPU buffers stay valid and non-empty.
pub fn build_flat_bvh(
    verts: &[PtVertex],
    indices: &[u32],
    max_leaf_tris: usize,
) -> (Vec<BvhNode>, Vec<u32>) {
    let raw_tris = indices.len() / 3;
    if raw_tris == 0 || verts.is_empty() {
        return (vec![BvhNode::default()], Vec::new());
    }
    let vlen = verts.len();
    let mut refs = Vec::with_capacity(raw_tris);
    for t in 0..raw_tris {
        let i0 = indices[t * 3] as usize;
        let i1 = indices[t * 3 + 1] as usize;
        let i2 = indices[t * 3 + 2] as usize;
        if i0 >= vlen || i1 >= vlen || i2 >= vlen {
            continue;
        }
        let p0 = verts[i0].pos();
        let p1 = verts[i1].pos();
        let p2 = verts[i2].pos();
        let (mut bmin, mut bmax) = (p0, p0);
        grow_pt(&mut bmin, &mut bmax, p1);
        grow_pt(&mut bmin, &mut bmax, p2);
        push_prim_ref(&mut refs, bmin, bmax, t as u32);
    }
    if refs.is_empty() {
        return (vec![BvhNode::default()], Vec::new());
    }
    let nodes = build_bvh_from_refs(&mut refs, max_leaf_tris);
    let mut out_indices = Vec::with_capacity(refs.len() * 3);
    for r in &refs {
        let base = (r.prim_idx as usize) * 3;
        out_indices.push(indices[base]);
        out_indices.push(indices[base + 1]);
        out_indices.push(indices[base + 2]);
    }
    (nodes, out_indices)
}

#[inline]
fn push_prim_ref(refs: &mut Vec<PrimRef>, bmin: [f32; 3], bmax: [f32; 3], prim_idx: u32) {
    if !bmin.iter().chain(&bmax).all(|v| v.is_finite()) {
        return;
    }
    let centroid = [
        0.5 * (bmin[0] + bmax[0]),
        0.5 * (bmin[1] + bmax[1]),
        0.5 * (bmin[2] + bmax[2]),
    ];
    refs.push(PrimRef {
        bmin,
        bmax,
        centroid,
        prim_idx,
    });
}

/// Build a flat binary BVH over analytical [`PtBead`] elliptic capsules using
/// iterative 3-axis 12-bin SAH. Returns `(nodes, reordered_beads)` so the GPU
/// reads `beads[first + i]` sequentially with zero index-buffer indirection.
pub fn build_bead_bvh(
    beads: &[PtBead],
    max_leaf_beads: usize,
) -> (Vec<BvhNode>, Vec<PtBead>) {
    if beads.is_empty() {
        return (vec![BvhNode::default()], Vec::new());
    }
    let mut refs = Vec::with_capacity(beads.len());
    for (idx, b) in beads.iter().enumerate() {
        let (bmin, bmax) = b.aabb();
        push_prim_ref(&mut refs, bmin, bmax, idx as u32);
    }
    if refs.is_empty() {
        return (vec![BvhNode::default()], Vec::new());
    }
    let nodes = build_bvh_from_refs(&mut refs, max_leaf_beads);
    let mut out_beads = Vec::with_capacity(refs.len());
    for r in &refs {
        out_beads.push(beads[r.prim_idx as usize]);
    }
    (nodes, out_beads)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn struct_sizes_and_alignment_match_wgsl() {
        assert_eq!(std::mem::size_of::<PtVertex>(), 24);
        assert_eq!(std::mem::align_of::<PtVertex>(), 4);
        assert_eq!(std::mem::size_of::<PtBead>(), 32);
        assert_eq!(std::mem::align_of::<PtBead>(), 4);
        assert_eq!(std::mem::size_of::<BvhNode>(), 32);
        assert_eq!(std::mem::align_of::<BvhNode>(), 4);
    }

    #[test]
    fn octahedral_snorm16_round_trips_unit_sphere() {
        let dirs: [[f32; 3]; 10] = [
            [1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, -1.0, 0.0],
            [0.0, 0.0, 1.0],
            [0.0, 0.0, -1.0],
            [0.5773503, 0.5773503, 0.5773503],
            [-0.5773503, 0.5773503, -0.5773503],
            [0.21, -0.87, -0.445982],
            [0.42, -0.52, 0.743774],
        ];
        for d in dirs {
            let l = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
            let u = [d[0] / l, d[1] / l, d[2] / l];
            let dec = decode_oct_snorm16(encode_oct_snorm16(u));
            let dot = u[0] * dec[0] + u[1] * dec[1] + u[2] * dec[2];
            assert!(dot > 0.99999, "oct drift for {u:?} -> {dec:?} (dot={dot})");
        }
    }

    #[test]
    fn flat_bvh_covers_all_triangles_and_handles_empty_and_degenerate() {
        let (empty_nodes, empty_idx) = build_flat_bvh(&[], &[], 4);
        assert_eq!(empty_nodes.len(), 1);
        assert!(empty_idx.is_empty());

        // Grid of 64 triangles + 40 identical coincident degenerate triangles.
        let mut verts = Vec::new();
        let mut indices = Vec::new();
        for i in 0..104usize {
            let (x, y, z) = if i < 64 {
                ((i % 8) as f32 * 3.0, (i / 8) as f32 * 2.5, (i % 5) as f32 * 0.4)
            } else {
                (50.0, 50.0, 10.0)
            };
            let base = verts.len() as u32;
            verts.push(PtVertex::new([x, y, z], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], 0.0, 1));
            verts.push(PtVertex::new([x + 1.0, y, z], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], 0.5, 1));
            verts.push(PtVertex::new([x, y + 1.0, z + 0.1], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], -0.5, 1));
            indices.extend_from_slice(&[base, base + 1, base + 2]);
        }
        let (nodes, reordered) = build_flat_bvh(&verts, &indices, 4);
        assert_eq!(reordered.len(), 104 * 3);

        let mut seen = vec![0u32; 104];
        let mut stack = vec![0usize];
        while let Some(ni) = stack.pop() {
            let n = nodes[ni];
            let cnt = n.tri_count();
            if cnt > 0 {
                for k in 0..cnt {
                    let t = (n.left_or_first + k) as usize;
                    let i0 = reordered[t * 3] as usize;
                    let tri_id = i0 / 3;
                    seen[tri_id] += 1;
                    for &vi in &reordered[t * 3..t * 3 + 3] {
                        let p = verts[vi as usize].pos();
                        assert!(p[0] >= n.min_x && p[0] <= n.max_x);
                        assert!(p[1] >= n.min_y && p[1] <= n.max_y);
                        assert!(p[2] >= n.min_z && p[2] <= n.max_z);
                    }
                }
            } else {
                let l = n.left_or_first as usize;
                let r = n.right_child() as usize;
                for c in [nodes[l], nodes[r]] {
                    assert!(c.min_x >= n.min_x - 1e-4 && c.max_x <= n.max_x + 1e-4);
                    assert!(c.min_y >= n.min_y - 1e-4 && c.max_y <= n.max_y + 1e-4);
                    assert!(c.min_z >= n.min_z - 1e-4 && c.max_z <= n.max_z + 1e-4);
                }
                stack.push(l);
                stack.push(r);
            }
        }
        assert!(seen.iter().all(|&c| c == 1), "every triangle visited exactly once");
    }

    #[test]
    fn bead_bvh_covers_all_beads_with_tight_aabbs() {
        let (empty_nodes, empty_beads) = build_bead_bvh(&[], 4);
        assert_eq!(empty_nodes.len(), 1);
        assert!(empty_beads.is_empty());

        let mut beads = Vec::new();
        for i in 0..96usize {
            let x = (i % 12) as f32 * 2.0;
            let y = (i / 12) as f32 * 1.5;
            let z = (i % 6) as f32 * 0.2;
            beads.push(PtBead::new([x, y, z], [x + 1.8, y + 0.3, z], 0.21, 0.102));
        }
        let (nodes, reordered) = build_bead_bvh(&beads, 4);
        assert_eq!(reordered.len(), 96);

        let mut visited = 0usize;
        let mut stack = vec![0usize];
        while let Some(ni) = stack.pop() {
            let n = nodes[ni];
            let cnt = n.tri_count();
            if cnt > 0 {
                for k in 0..cnt {
                    let b = reordered[(n.left_or_first + k) as usize];
                    let (bmin, bmax) = b.aabb();
                    assert!(bmin[0] >= n.min_x - 1e-4 && bmax[0] <= n.max_x + 1e-4);
                    assert!(bmin[1] >= n.min_y - 1e-4 && bmax[1] <= n.max_y + 1e-4);
                    assert!(bmin[2] >= n.min_z - 1e-4 && bmax[2] <= n.max_z + 1e-4);
                    visited += 1;
                }
            } else {
                let l = n.left_or_first as usize;
                let r = n.right_child() as usize;
                for c in [nodes[l], nodes[r]] {
                    assert!(c.min_x >= n.min_x - 1e-4 && c.max_x <= n.max_x + 1e-4);
                    assert!(c.min_y >= n.min_y - 1e-4 && c.max_y <= n.max_y + 1e-4);
                    assert!(c.min_z >= n.min_z - 1e-4 && c.max_z <= n.max_z + 1e-4);
                }
                stack.push(l);
                stack.push(r);
            }
        }
        assert_eq!(visited, 96);
    }
}
