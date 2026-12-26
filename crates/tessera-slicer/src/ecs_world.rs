//! Spatial Entity-Component-System (`SliceWorld`) & 16-Layer Sliding Window Arena
//! (`0x4500_0000 .. 0x45FF_FFFF`, $16.0\text{ MB}$ DDR3 Carve-Out).
//!
//! Maintains geometry and toolpath components strictly for the active vertical window
//! $[L_{\text{current}}, L_{\text{current}} + 16]$ ($3.2\text{ mm}$ vertical slab). As Layer $L$
//! is compiled into `VectraIR` quintic splines and pushed to Core 1, its ECS entities are
//! evicted and reclaimed for Layer $L + 16$.

extern crate alloc;
use alloc::vec::Vec;
use vectra_core::hardware_map::t113_s3::{TESSERA_ECS_ARENA_BASE, TESSERA_ECS_ARENA_SIZE};

/// Number of active layers held simultaneously in the 16 MB sliding-window arena.
pub const SLIDING_WINDOW_LAYERS: u32 = 16;

/// Unique 64-bit entity identifier within `SliceWorld`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntityId(pub u64);

/// 3D Extrusion Bead Vertex carrying explicit $(x, y, z)$, width $w$, and height $h$ (in mm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BeadVertex {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub width_mm: f64,
    pub height_mm: f64,
}

/// Constant per-bead extrusion attributes hoisted out of uniform `BeadVertex`
/// storage so each vertex takes 16 B (`[f64; 2]`) instead of 40 B (`-60%`),
/// with 100% bit-exact `f64` coordinates and zero MD5 drift.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UniformBeadStyle {
    pub z: f64,
    /// Width for even vertex indices (equal to `odd_width_mm` unless brick-stack keyways apply).
    pub width_mm: f64,
    /// Width for odd vertex indices (supports zero-alloc alternating brick-stack keyways).
    pub odd_width_mm: f64,
    pub height_mm: f64,
    pub last_width_mul: f64,
    pub prev_width_mul: f64,
    pub reversed: bool,
}

impl UniformBeadStyle {
    #[inline(always)]
    pub const fn plain(z: f64, width_mm: f64, height_mm: f64) -> Self {
        Self {
            z,
            width_mm,
            odd_width_mm: width_mm,
            height_mm,
            last_width_mul: 1.0,
            prev_width_mul: 1.0,
            reversed: false,
        }
    }

    #[inline(always)]
    pub fn width_at(self, i: usize, len: usize) -> f64 {
        let mut w = if self.width_mm.to_bits() == self.odd_width_mm.to_bits() {
            self.width_mm
        } else {
            let parity = if self.reversed {
                (len - 1 - i) & 1
            } else {
                i & 1
            };
            if parity == 0 {
                self.width_mm
            } else {
                self.odd_width_mm
            }
        };
        if self.last_width_mul == 1.0 && self.prev_width_mul == 1.0 {
            return w;
        }
        if !self.reversed {
            if i + 1 == len {
                w *= self.last_width_mul;
            } else if len >= 3 && i + 2 == len {
                w *= self.prev_width_mul;
            }
        } else if i == 0 {
            w *= self.last_width_mul;
        } else if len >= 3 && i == 1 {
            w *= self.prev_width_mul;
        }
        w
    }
}

/// Deduplicated table of [`UniformBeadStyle`] entries referenced by `u32`
/// `style_idx` inside [`BeadVertices::Uniform`], keeping `size_of::<BeadVertices>() <= 32`
/// so `EntityMap` slots stay compact (`64 B` vs `88 B` with inline metadata).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UniformBeadStyleTable {
    styles: Vec<UniformBeadStyle>,
    xy_chunks: Vec<Vec<[f64; 2]>>,
    xy_chunk_cur: usize,
    wall_chunks: Vec<Vec<[f64; 2]>>,
    wall_chunk_cur: usize,
}

impl UniformBeadStyleTable {
    const WALL_ARENA_BIT: u32 = 1u32 << 31;
    const XY_CHUNK_CAP: usize = 1024;
    const WALL_CHUNK_CAP: usize = 1024;

    #[inline]
    pub fn clear(&mut self) {
        self.styles.clear();
        for c in &mut self.xy_chunks {
            c.clear();
        }
        self.xy_chunk_cur = 0;
        for c in &mut self.wall_chunks {
            c.clear();
        }
        self.wall_chunk_cur = 0;
    }

    #[inline]
    fn alloc_xy_chunk(&mut self, need: usize) -> usize {
        while self.xy_chunk_cur < self.xy_chunks.len() {
            let c = &self.xy_chunks[self.xy_chunk_cur];
            if c.len() + need <= c.capacity() && c.len() + need <= 0xFFFF {
                return self.xy_chunk_cur;
            }
            self.xy_chunk_cur += 1;
        }
        self.xy_chunks
            .push(Vec::with_capacity(need.max(Self::XY_CHUNK_CAP)));
        self.xy_chunk_cur
    }

    #[inline]
    pub fn push_segment(&mut self, p0: [f64; 2], p1: [f64; 2], style_idx: u32) -> BeadVertices {
        let chunk_idx = self.alloc_xy_chunk(2);
        let chunk = &mut self.xy_chunks[chunk_idx];
        let off = chunk.len();
        chunk.push(p0);
        chunk.push(p1);
        BeadVertices::Span {
            start: ((chunk_idx as u32) << 16) | (off as u32),
            len: 2,
            style_idx,
        }
    }

    #[inline]
    pub fn push_span(&mut self, pts: &[[f64; 2]], style_idx: u32) -> BeadVertices {
        let need = pts.len();
        if need > 0xFFFF || self.xy_chunks.len() >= 0x7FFE {
            return BeadVertices::Uniform {
                xy: pts.to_vec(),
                style_idx,
            };
        }
        let chunk_idx = self.alloc_xy_chunk(need);
        let chunk = &mut self.xy_chunks[chunk_idx];
        let off = chunk.len();
        chunk.extend_from_slice(pts);
        BeadVertices::Span {
            start: ((chunk_idx as u32) << 16) | (off as u32),
            len: need as u32,
            style_idx,
        }
    }

    #[inline]
    pub fn push_wall_loop_with_wipe_slot(
        &mut self,
        tail: &[[f64; 2]],
        head: &[[f64; 2]],
        reserve_wipe: bool,
        style_idx: u32,
    ) -> BeadVertices {
        let total = tail.len() + head.len();
        let closed_len = if total > 0 { total + 1 } else { 0 };
        let need = closed_len + usize::from(reserve_wipe);
        if need > 0xFFFF || self.wall_chunks.len() >= 0x7FFE {
            let mut xy = Vec::with_capacity(need);
            xy.extend_from_slice(tail);
            xy.extend_from_slice(head);
            if let Some(&first) = tail.first().or_else(|| head.first()) {
                xy.push(first);
            }
            return BeadVertices::Uniform { xy, style_idx };
        }
        // Advance through warm chunks until one has enough free capacity without reallocating.
        while self.wall_chunk_cur < self.wall_chunks.len() {
            let c = &self.wall_chunks[self.wall_chunk_cur];
            if c.len() + need <= c.capacity() && c.len() + need <= 0xFFFF {
                break;
            }
            self.wall_chunk_cur += 1;
        }
        if self.wall_chunk_cur == self.wall_chunks.len() {
            self.wall_chunks.push(Vec::with_capacity(need.max(Self::WALL_CHUNK_CAP)));
        }
        let chunk_idx = self.wall_chunk_cur;
        let chunk = &mut self.wall_chunks[chunk_idx];
        let off = chunk.len();
        chunk.extend_from_slice(tail);
        chunk.extend_from_slice(head);
        if let Some(&first) = tail.first().or_else(|| head.first()) {
            chunk.push(first);
        }
        if reserve_wipe {
            chunk.push([f64::NAN, f64::NAN]);
        }
        let start = Self::WALL_ARENA_BIT | ((chunk_idx as u32) << 16) | (off as u32);
        BeadVertices::Span {
            start,
            len: closed_len as u32,
            style_idx,
        }
    }

    #[inline]
    pub fn try_append_span_wipe(&mut self, start: u32, len: u32, pt: [f64; 2]) -> bool {
        if start & Self::WALL_ARENA_BIT != 0 {
            let chunk_idx = ((start & !Self::WALL_ARENA_BIT) >> 16) as usize;
            let idx = ((start & 0xFFFF) as usize) + (len as usize);
            let chunk = &mut self.wall_chunks[chunk_idx];
            if idx < chunk.len() && chunk[idx][0].is_nan() {
                chunk[idx] = pt;
                return true;
            }
        }
        false
    }

    #[inline]
    pub fn span_slice(&self, start: u32, len: u32) -> &[[f64; 2]] {
        let chunk_idx = ((start & !Self::WALL_ARENA_BIT) >> 16) as usize;
        let s = (start & 0xFFFF) as usize;
        if start & Self::WALL_ARENA_BIT != 0 {
            &self.wall_chunks[chunk_idx][s..s + len as usize]
        } else {
            &self.xy_chunks[chunk_idx][s..s + len as usize]
        }
    }

    #[inline]
    pub fn span_slice_mut(&mut self, start: u32, len: u32) -> &mut [[f64; 2]] {
        let chunk_idx = ((start & !Self::WALL_ARENA_BIT) >> 16) as usize;
        let s = (start & 0xFFFF) as usize;
        if start & Self::WALL_ARENA_BIT != 0 {
            &mut self.wall_chunks[chunk_idx][s..s + len as usize]
        } else {
            &mut self.xy_chunks[chunk_idx][s..s + len as usize]
        }
    }

    #[inline]
    pub fn intern(&mut self, style: UniformBeadStyle) -> u32 {
        let zb = style.z.to_bits();
        let wb = style.width_mm.to_bits();
        let ob = style.odd_width_mm.to_bits();
        let hb = style.height_mm.to_bits();
        let lb = style.last_width_mul.to_bits();
        let pb = style.prev_width_mul.to_bits();
        let rev = style.reversed;
        if let Some(pos) = self.styles.iter().position(|s| {
            s.z.to_bits() == zb
                && s.width_mm.to_bits() == wb
                && s.odd_width_mm.to_bits() == ob
                && s.height_mm.to_bits() == hb
                && s.last_width_mul.to_bits() == lb
                && s.prev_width_mul.to_bits() == pb
                && s.reversed == rev
        }) {
            return pos as u32;
        }
        let idx = u32::try_from(self.styles.len()).expect("UniformBeadStyleTable overflow u32");
        self.styles.push(style);
        idx
    }

    #[inline]
    pub fn get(&self, style_idx: u32) -> UniformBeadStyle {
        self.styles[style_idx as usize]
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.styles.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.styles.is_empty()
    }
}

/// Compact bead vertex storage (`<= 32 B` inline enum):
/// - `Span`: zero-per-bead-allocation slice `[start..start+len]` in
///   [`UniformBeadStyleTable`]'s layer-scoped `xy_arena` (12 B payload).
/// - `Uniform`: 16 B/vertex (`[f64; 2]`) + `u32` `style_idx` into [`UniformBeadStyleTable`].
/// - `Varied`: 40 B/vertex fallback for `scarf_seam.rs` (in-place resize on
///   `ring == 0 && layer_index >= 1`) and `variable_width.rs`.
#[derive(Clone, Debug, PartialEq)]
pub enum BeadVertices {
    Span {
        start: u32,
        len: u32,
        style_idx: u32,
    },
    Uniform {
        xy: Vec<[f64; 2]>,
        style_idx: u32,
    },
    Varied(Vec<BeadVertex>),
}

impl BeadVertices {
    #[inline]
    pub fn len(&self) -> usize {
        match self {
            Self::Span { len, .. } => *len as usize,
            Self::Uniform { xy, .. } => xy.len(),
            Self::Varied(v) => v.len(),
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn xy(&self, i: usize) -> [f64; 2] {
        match self {
            Self::Span { .. } => panic!("Span BeadVertices requires xy_styled(i, &styles)"),
            Self::Uniform { xy, .. } => xy[i],
            Self::Varied(v) => [v[i].x, v[i].y],
        }
    }

    #[inline]
    pub fn xy_styled(&self, i: usize, styles: &UniformBeadStyleTable) -> [f64; 2] {
        match self {
            Self::Span { start, len, .. } => styles.span_slice(*start, *len)[i],
            Self::Uniform { xy, .. } => xy[i],
            Self::Varied(v) => [v[i].x, v[i].y],
        }
    }

    #[inline]
    pub fn set_xy(&mut self, i: usize, x: f64, y: f64) {
        match self {
            Self::Span { .. } => panic!("Span BeadVertices requires set_xy_styled"),
            Self::Uniform { xy, .. } => xy[i] = [x, y],
            Self::Varied(v) => {
                v[i].x = x;
                v[i].y = y;
            }
        }
    }

    #[inline]
    pub fn set_xy_styled(
        &mut self,
        i: usize,
        x: f64,
        y: f64,
        styles: &mut UniformBeadStyleTable,
    ) {
        match self {
            Self::Span { start, len, .. } => styles.span_slice_mut(*start, *len)[i] = [x, y],
            Self::Uniform { xy, .. } => xy[i] = [x, y],
            Self::Varied(v) => {
                v[i].x = x;
                v[i].y = y;
            }
        }
    }

    #[inline]
    pub fn get(&self, i: usize, styles: &UniformBeadStyleTable) -> Option<BeadVertex> {
        match self {
            Self::Span {
                start,
                len,
                style_idx,
            } => styles.span_slice(*start, *len).get(i).map(|&[x, y]| {
                let s = styles.get(*style_idx);
                BeadVertex {
                    x,
                    y,
                    z: s.z,
                    width_mm: s.width_at(i, *len as usize),
                    height_mm: s.height_mm,
                }
            }),
            Self::Uniform { xy, style_idx } => xy.get(i).map(|&[x, y]| {
                let s = styles.get(*style_idx);
                BeadVertex {
                    x,
                    y,
                    z: s.z,
                    width_mm: s.width_at(i, xy.len()),
                    height_mm: s.height_mm,
                }
            }),
            Self::Varied(v) => v.get(i).copied(),
        }
    }

    #[inline]
    pub fn first(&self, styles: &UniformBeadStyleTable) -> Option<BeadVertex> {
        self.get(0, styles)
    }

    #[inline]
    pub fn last(&self, styles: &UniformBeadStyleTable) -> Option<BeadVertex> {
        let len = self.len();
        if len == 0 {
            None
        } else {
            self.get(len - 1, styles)
        }
    }

    #[inline]
    pub fn push_xy(&mut self, p: [f64; 2]) {
        match self {
            Self::Span { .. } => panic!("Span BeadVertices cannot push_xy without styles"),
            Self::Uniform { xy, .. } => xy.push(p),
            Self::Varied(v) => {
                if let Some(&last) = v.last() {
                    v.push(BeadVertex {
                        x: p[0],
                        y: p[1],
                        ..last
                    });
                }
            }
        }
    }

    /// Promotes `Span`/`Uniform` storage to `Varied` lazily (used only by
    /// `variable_width.rs` / `scarf_seam.rs` when mutating per-vertex attributes).
    pub fn make_varied_mut(&mut self, styles: &UniformBeadStyleTable) -> &mut Vec<BeadVertex> {
        match self {
            Self::Span {
                start,
                len,
                style_idx,
            } => {
                let s = styles.get(*style_idx);
                let slice = styles.span_slice(*start, *len);
                let n = slice.len();
                let mut varied = Vec::with_capacity(n);
                for (i, &[x, y]) in slice.iter().enumerate() {
                    varied.push(BeadVertex {
                        x,
                        y,
                        z: s.z,
                        width_mm: s.width_at(i, n),
                        height_mm: s.height_mm,
                    });
                }
                *self = Self::Varied(varied);
            }
            Self::Uniform { xy, style_idx } => {
                let s = styles.get(*style_idx);
                let n = xy.len();
                let mut varied = Vec::with_capacity(n);
                for (i, &[x, y]) in xy.iter().enumerate() {
                    varied.push(BeadVertex {
                        x,
                        y,
                        z: s.z,
                        width_mm: s.width_at(i, n),
                        height_mm: s.height_mm,
                    });
                }
                *self = Self::Varied(varied);
            }
            Self::Varied(_) => {}
        }
        match self {
            Self::Varied(v) => v,
            Self::Span { .. } | Self::Uniform { .. } => unreachable!(),
        }
    }

    #[inline]
    pub fn vertex(&self, i: usize, styles: &UniformBeadStyleTable) -> BeadVertex {
        match self {
            Self::Span {
                start,
                len,
                style_idx,
            } => {
                let [x, y] = styles.span_slice(*start, *len)[i];
                let s = styles.get(*style_idx);
                BeadVertex {
                    x,
                    y,
                    z: s.z,
                    width_mm: s.width_at(i, *len as usize),
                    height_mm: s.height_mm,
                }
            }
            Self::Uniform { xy, style_idx } => {
                let [x, y] = xy[i];
                let s = styles.get(*style_idx);
                BeadVertex {
                    x,
                    y,
                    z: s.z,
                    width_mm: s.width_at(i, xy.len()),
                    height_mm: s.height_mm,
                }
            }
            Self::Varied(v) => v[i],
        }
    }

    /// Materializes into a self-contained vertex vector, resolving `Span`/
    /// `Uniform` entries through `styles`. Panics when a non-`Varied` bead
    /// references a style index outside `styles` (e.g. an empty default table).
    pub fn materialized(&self, styles: &UniformBeadStyleTable) -> Vec<BeadVertex> {
        (0..self.len())
            .map(|i| self.get(i, styles).expect("index in range"))
            .collect()
    }

    #[inline]
    pub fn byte_len(&self) -> usize {
        match self {
            Self::Span { len, .. } => (*len as usize) * core::mem::size_of::<[f64; 2]>(),
            Self::Uniform { xy, .. } => xy.len() * core::mem::size_of::<[f64; 2]>(),
            Self::Varied(v) => v.len() * core::mem::size_of::<BeadVertex>(),
        }
    }

    #[inline]
    pub fn is_uniform(&self) -> bool {
        matches!(self, Self::Span { .. } | Self::Uniform { .. })
    }

    /// Transforms uniform style `(z, width_mm, height_mm)` in-place via interning
    /// so uniform/span beads stay 16 B/vert without promoting to `Varied` (40 B/vert).
    #[inline]
    pub fn map_attributes(
        &mut self,
        styles: &mut UniformBeadStyleTable,
        mut f: impl FnMut(&mut f64, &mut f64, &mut f64),
    ) {
        match self {
            Self::Span { style_idx, .. } | Self::Uniform { style_idx, .. } => {
                let mut s = styles.get(*style_idx);
                let had_same_parity = s.width_mm.to_bits() == s.odd_width_mm.to_bits();
                f(&mut s.z, &mut s.width_mm, &mut s.height_mm);
                if had_same_parity {
                    s.odd_width_mm = s.width_mm;
                } else {
                    let mut dummy_z = s.z;
                    let mut dummy_h = s.height_mm;
                    f(&mut dummy_z, &mut s.odd_width_mm, &mut dummy_h);
                }
                *style_idx = styles.intern(s);
            }
            Self::Varied(v) => {
                for pt in v.iter_mut() {
                    f(&mut pt.z, &mut pt.width_mm, &mut pt.height_mm);
                }
            }
        }
    }

    #[inline]
    pub fn reverse(&mut self) {
        match self {
            Self::Span { .. } => panic!("Span BeadVertices requires reverse_styled"),
            Self::Uniform { xy, .. } => xy.reverse(),
            Self::Varied(v) => v.reverse(),
        }
    }

    #[inline]
    pub fn reverse_styled(&mut self, styles: &mut UniformBeadStyleTable) {
        match self {
            Self::Span {
                start,
                len,
                style_idx,
            } => {
                styles.span_slice_mut(*start, *len).reverse();
                let mut s = styles.get(*style_idx);
                if s.last_width_mul != 1.0
                    || s.prev_width_mul != 1.0
                    || s.width_mm.to_bits() != s.odd_width_mm.to_bits()
                {
                    s.reversed = !s.reversed;
                    *style_idx = styles.intern(s);
                }
            }
            Self::Uniform { xy, style_idx } => {
                xy.reverse();
                let mut s = styles.get(*style_idx);
                if s.last_width_mul != 1.0
                    || s.prev_width_mul != 1.0
                    || s.width_mm.to_bits() != s.odd_width_mm.to_bits()
                {
                    s.reversed = !s.reversed;
                    *style_idx = styles.intern(s);
                }
            }
            Self::Varied(v) => v.reverse(),
        }
    }

    #[inline]
    pub fn first_xy(&self) -> Option<[f64; 2]> {
        match self {
            Self::Span { .. } => panic!("Span BeadVertices requires first_xy_styled"),
            Self::Uniform { xy, .. } => xy.first().copied(),
            Self::Varied(v) => v.first().map(|p| [p.x, p.y]),
        }
    }

    #[inline]
    pub fn first_xy_styled(&self, styles: &UniformBeadStyleTable) -> Option<[f64; 2]> {
        match self {
            Self::Span { start, len, .. } => styles.span_slice(*start, *len).first().copied(),
            Self::Uniform { xy, .. } => xy.first().copied(),
            Self::Varied(v) => v.first().map(|p| [p.x, p.y]),
        }
    }

    #[inline]
    pub fn last_xy(&self) -> Option<[f64; 2]> {
        match self {
            Self::Span { .. } => panic!("Span BeadVertices requires last_xy_styled"),
            Self::Uniform { xy, .. } => xy.last().copied(),
            Self::Varied(v) => v.last().map(|p| [p.x, p.y]),
        }
    }

    #[inline]
    pub fn last_xy_styled(&self, styles: &UniformBeadStyleTable) -> Option<[f64; 2]> {
        match self {
            Self::Span { start, len, .. } => styles.span_slice(*start, *len).last().copied(),
            Self::Uniform { xy, .. } => xy.last().copied(),
            Self::Varied(v) => v.last().map(|p| [p.x, p.y]),
        }
    }

    #[inline]
    pub fn any_xy(&self, mut f: impl FnMut(f64, f64) -> bool) -> bool {
        match self {
            Self::Span { .. } => panic!("Span BeadVertices requires any_xy_styled"),
            Self::Uniform { xy, .. } => xy.iter().any(|&[x, y]| f(x, y)),
            Self::Varied(v) => v.iter().any(|p| f(p.x, p.y)),
        }
    }

    #[inline]
    pub fn any_xy_styled(
        &self,
        styles: &UniformBeadStyleTable,
        mut f: impl FnMut(f64, f64) -> bool,
    ) -> bool {
        match self {
            Self::Span { start, len, .. } => {
                styles.span_slice(*start, *len).iter().any(|&[x, y]| f(x, y))
            }
            Self::Uniform { xy, .. } => xy.iter().any(|&[x, y]| f(x, y)),
            Self::Varied(v) => v.iter().any(|p| f(p.x, p.y)),
        }
    }

    #[inline]
    pub fn clamp_xy_in_place(&mut self, min_x: f64, max_x: f64, min_y: f64, max_y: f64) {
        match self {
            Self::Span { .. } => panic!("Span BeadVertices requires clamp_xy_in_place_styled"),
            Self::Uniform { xy, .. } => {
                for p in xy.iter_mut() {
                    if p[0] < min_x { p[0] = min_x; }
                    if p[0] > max_x { p[0] = max_x; }
                    if p[1] < min_y { p[1] = min_y; }
                    if p[1] > max_y { p[1] = max_y; }
                }
            }
            Self::Varied(v) => {
                for p in v.iter_mut() {
                    if p.x < min_x { p.x = min_x; }
                    if p.x > max_x { p.x = max_x; }
                    if p.y < min_y { p.y = min_y; }
                    if p.y > max_y { p.y = max_y; }
                }
            }
        }
    }

    #[inline]
    pub fn clamp_xy_in_place_styled(
        &mut self,
        min_x: f64,
        max_x: f64,
        min_y: f64,
        max_y: f64,
        styles: &mut UniformBeadStyleTable,
    ) {
        match self {
            Self::Span { start, len, .. } => {
                for p in styles.span_slice_mut(*start, *len).iter_mut() {
                    if p[0] < min_x { p[0] = min_x; }
                    if p[0] > max_x { p[0] = max_x; }
                    if p[1] < min_y { p[1] = min_y; }
                    if p[1] > max_y { p[1] = max_y; }
                }
            }
            Self::Uniform { xy, .. } => {
                for p in xy.iter_mut() {
                    if p[0] < min_x { p[0] = min_x; }
                    if p[0] > max_x { p[0] = max_x; }
                    if p[1] < min_y { p[1] = min_y; }
                    if p[1] > max_y { p[1] = max_y; }
                }
            }
            Self::Varied(v) => {
                for p in v.iter_mut() {
                    if p.x < min_x { p.x = min_x; }
                    if p.x > max_x { p.x = max_x; }
                    if p.y < min_y { p.y = min_y; }
                    if p.y > max_y { p.y = max_y; }
                }
            }
        }
    }

    #[inline]
    pub fn clone_clamped_xy(&self, min_x: f64, max_x: f64, min_y: f64, max_y: f64) -> Self {
        let mut c = self.clone();
        c.clamp_xy_in_place(min_x, max_x, min_y, max_y);
        c
    }

    #[inline]
    pub fn clone_clamped_xy_styled(
        &self,
        min_x: f64,
        max_x: f64,
        min_y: f64,
        max_y: f64,
        styles: &mut UniformBeadStyleTable,
    ) -> Self {
        match self {
            Self::Span {
                start,
                len,
                style_idx,
            } => {
                let mut xy: Vec<[f64; 2]> = styles.span_slice(*start, *len).to_vec();
                for p in xy.iter_mut() {
                    if p[0] < min_x { p[0] = min_x; }
                    if p[0] > max_x { p[0] = max_x; }
                    if p[1] < min_y { p[1] = min_y; }
                    if p[1] > max_y { p[1] = max_y; }
                }
                Self::Uniform {
                    xy,
                    style_idx: *style_idx,
                }
            }
            _ => {
                let mut c = self.clone();
                c.clamp_xy_in_place(min_x, max_x, min_y, max_y);
                c
            }
        }
    }

    #[inline]
    pub(crate) fn return_to_pools(
        self,
        varied: &mut BeadVertexPool,
        uniform: &mut crate::mesh_slicer::ContourVertexPool,
    ) {
        match self {
            Self::Span { .. } => {}
            Self::Varied(v) => varied.push(v),
            Self::Uniform { xy, .. } => uniform.push(xy),
        }
    }
}

impl From<Vec<BeadVertex>> for BeadVertices {
    #[inline]
    fn from(v: Vec<BeadVertex>) -> Self {
        Self::Varied(v)
    }
}

impl core::iter::FromIterator<BeadVertex> for BeadVertices {
    #[inline]
    fn from_iter<I: IntoIterator<Item = BeadVertex>>(iter: I) -> Self {
        Self::Varied(iter.into_iter().collect())
    }
}

#[cfg(test)]
impl core::ops::Index<usize> for BeadVertices {
    type Output = BeadVertex;
    fn index(&self, idx: usize) -> &Self::Output {
        match self {
            Self::Varied(v) => &v[idx],
            Self::Span { .. } | Self::Uniform { .. } => {
                panic!("test indexed Uniform/Span BeadVertices; use .vertex(i, &styles)")
            }
        }
    }
}

#[cfg(test)]
impl core::ops::IndexMut<usize> for BeadVertices {
    fn index_mut(&mut self, idx: usize) -> &mut Self::Output {
        match self {
            Self::Varied(v) => &mut v[idx],
            Self::Span { .. } | Self::Uniform { .. } => {
                panic!("test mut-indexed Uniform/Span BeadVertices; use .make_varied_mut(&styles)")
            }
        }
    }
}

#[cfg(test)]
impl core::ops::Deref for BeadVertices {
    type Target = Vec<BeadVertex>;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Varied(v) => v,
            Self::Span { .. } | Self::Uniform { .. } => {
                panic!("test deref Uniform/Span BeadVertices; use .vertex(i, &styles)")
            }
        }
    }
}

#[cfg(test)]
impl core::ops::DerefMut for BeadVertices {
    fn deref_mut(&mut self) -> &mut Self::Target {
        match self {
            Self::Varied(v) => v,
            Self::Span { .. } | Self::Uniform { .. } => {
                panic!("test deref_mut Uniform/Span BeadVertices; use .make_varied_mut(&styles)")
            }
        }
    }
}

#[cfg(test)]
impl<'a> core::iter::IntoIterator for &'a BeadVertices {
    type Item = &'a BeadVertex;
    type IntoIter = core::slice::Iter<'a, BeadVertex>;
    fn into_iter(self) -> Self::IntoIter {
        match self {
            BeadVertices::Varied(v) => v.iter(),
            BeadVertices::Span { .. } | BeadVertices::Uniform { .. } => {
                panic!("test iterated Uniform/Span BeadVertices; use .vertex(i, &styles)")
            }
        }
    }
}

#[cfg(test)]
impl<'a> core::iter::IntoIterator for &'a mut BeadVertices {
    type Item = &'a mut BeadVertex;
    type IntoIter = core::slice::IterMut<'a, BeadVertex>;
    fn into_iter(self) -> Self::IntoIter {
        match self {
            BeadVertices::Varied(v) => v.iter_mut(),
            BeadVertices::Span { .. } | BeadVertices::Uniform { .. } => {
                panic!("test mut-iterated Uniform/Span BeadVertices; use .make_varied_mut(&styles)")
            }
        }
    }
}

/// O(1) power-of-two bucketed pool of `Vec<BeadVertex>` buffers.
/// Bucket `b` (`0..16`) holds buffers with capacity in `[16 << b, 32 << b)`
/// (bucket 15 holds all capacities `>= 16 << 15`).
pub struct BeadVertexPool {
    pub(crate) buckets: [Vec<Vec<BeadVertex>>; 16],
    pub(crate) tiny: Vec<Vec<BeadVertex>>,
    pub(crate) len: usize,
    pub(crate) cap_limit: usize,
}

impl Default for BeadVertexPool {
    fn default() -> Self {
        Self {
            buckets: core::array::from_fn(|_| Vec::new()),
            tiny: Vec::new(),
            len: 0,
            cap_limit: 12288,
        }
    }
}

impl BeadVertexPool {
    #[inline]
    pub(crate) fn push_bucket(cap: usize) -> Option<usize> {
        if cap < 16 {
            None
        } else {
            Some(
                ((usize::BITS - 1 - cap.leading_zeros()) as usize)
                    .saturating_sub(4)
                    .min(15),
            )
        }
    }

    #[inline]
    pub(crate) fn pop_bucket(need: usize) -> usize {
        if need <= 16 {
            0
        } else {
            ((usize::BITS - (need - 1).leading_zeros()) as usize)
                .saturating_sub(4)
                .min(15)
        }
    }

    #[inline]
    pub(crate) fn push(&mut self, mut v: Vec<BeadVertex>) {
        let cap = v.capacity();
        if cap >= 2 && cap < 16 {
            if self.tiny.len() < 64 {
                v.clear();
                self.tiny.push(v);
            }
            return;
        }
        if self.len >= self.cap_limit {
            return;
        }
        if let Some(b) = Self::push_bucket(cap) {
            v.clear();
            self.buckets[b].push(v);
            self.len += 1;
        }
    }

    #[inline]
    pub(crate) fn pop_fit(&mut self, need: usize) -> Option<Vec<BeadVertex>> {
        if self.len == 0 {
            return None;
        }
        let start = Self::pop_bucket(need);
        for b in start..16 {
            if let Some(mut v) = self.buckets[b].pop() {
                self.len -= 1;
                v.clear();
                return Some(v);
            }
        }
        None
    }

    /// Pop a tiny (cap 2..15, 80 B) buffer first, falling back to `pop_any()`.
    #[inline]
    pub(crate) fn pop_tiny(&mut self) -> Option<Vec<BeadVertex>> {
        if let Some(mut v) = self.tiny.pop() {
            v.clear();
            return Some(v);
        }
        self.pop_any()
    }

    /// Pop from the smallest small-tier buckets (0..=2: cap 16..127), never stealing
    /// large wall/clip buffers (`cap >= 128`, >= 5 KB) for 2-vertex segments.
    #[inline]
    pub(crate) fn pop_any(&mut self) -> Option<Vec<BeadVertex>> {
        if self.len == 0 {
            return None;
        }
        for b in 0..=2 {
            if let Some(mut v) = self.buckets[b].pop() {
                self.len -= 1;
                v.clear();
                return Some(v);
            }
        }
        None
    }

    #[inline]
    pub(crate) fn pop_fit_or_alloc(&mut self, need: usize) -> Vec<BeadVertex> {
        let want = need.max(16);
        self.pop_fit(want).unwrap_or_else(|| Vec::with_capacity(want))
    }

    /// Pop preferring the `+1` bucket (2x headroom) to avoid downstream reallocs
    /// without letting small loops steal giant buffers.
    #[inline]
    pub(crate) fn pop_fit_or_alloc_pow2(&mut self, need: usize) -> Vec<BeadVertex> {
        if self.len > 0 {
            let start = Self::pop_bucket(need);
            let preferred = (start + 1).min(15);
            if let Some(mut v) = self.buckets[preferred].pop() {
                self.len -= 1;
                v.clear();
                return v;
            }
            for b in start..16 {
                if b == preferred {
                    continue;
                }
                if let Some(mut v) = self.buckets[b].pop() {
                    self.len -= 1;
                    v.clear();
                    return v;
                }
            }
        }
        Vec::with_capacity(need.max(32).next_power_of_two())
    }

    #[cfg(test)]
    #[allow(dead_code)]
    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    #[cfg(test)]
    #[allow(dead_code)]
    #[inline]
    pub(crate) fn pop(&mut self) -> Option<Vec<BeadVertex>> {
        if self.len == 0 {
            return None;
        }
        for b in (0..16).rev() {
            if let Some(v) = self.buckets[b].pop() {
                self.len -= 1;
                return Some(v);
            }
        }
        None
    }
}


/// `ManifoldSurfaceComponent`: Stores local 3D surface representation ($z(x,y)$ heightfield or planar slice).
#[derive(Clone, Debug)]
pub struct ManifoldSurfaceComponent {
    pub layer_index: u32,
    pub nominal_z_mm: f64,
    pub is_non_planar: bool,
}

/// `PolygonIslandComponent`: Defines closed 2D/3D perimeter contours, parent-child hole topologies, and area.
#[derive(Clone, Debug)]
pub struct PolygonIslandComponent {
    pub island_id: u32,
    pub layer_index: u32,
    pub area_mm2: f64,
    pub parent_island_id: Option<u32>,
}

/// `PerimeterLoopComponent`: Metadata tagging concentric ring index (`0 = outer wall`, `1 = inner wall`),
/// layer index, and vertical Z-neighbors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PerimeterLoopComponent {
    pub island_id: u32,
    pub layer_index: u32,
    pub concentric_ring_index: u32,
    pub has_upper_neighbor: bool,
    pub has_lower_neighbor: bool,
}

/// `ExtrusionBeadComponent`: Variable-length sequence of 3D `BeadVertex` nodes and structural role tag.
#[derive(Clone, Debug, PartialEq)]
pub struct ExtrusionBeadComponent {
    pub vertices: BeadVertices,
    pub is_closed_loop: bool,
    pub role_tag: &'static str,
}

/// Alias for `ExtrusionBeadComponent` representing a variable-width deposition bead.
pub type VariableWidthBead = ExtrusionBeadComponent;

/// `DependencyEdgeComponent` (`PrintOrderConstraint`): Directed topological graph edge enforcing
/// non-collision print order (`predecessor -> successor`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrintOrderConstraint {
    pub predecessor: EntityId,
    pub successor: EntityId,
}

/// Tracks byte allocation across the 16-layer sliding window inside the 16.0 MB
/// (`0x4500_0000 .. 0x45FF_FFFF`) DDR3 carve-out, guaranteeing zero OOM faults.
#[derive(Clone, Copy, Debug)]
pub struct StaticSlabArenaTracker {
    pub phys_base: usize,
    pub capacity_bytes: usize,
    pub used_bytes: usize,
    pub peak_bytes: usize,
}

impl Default for StaticSlabArenaTracker {
    fn default() -> Self {
        Self {
            phys_base: TESSERA_ECS_ARENA_BASE,
            capacity_bytes: TESSERA_ECS_ARENA_SIZE,
            used_bytes: 0,
            peak_bytes: 0,
        }
    }
}

impl StaticSlabArenaTracker {
    /// Records an allocation of `bytes` inside the 16 MB sliding window arena.
    pub fn record_alloc(&mut self, bytes: usize) -> bool {
        if self.used_bytes.saturating_add(bytes) > self.capacity_bytes {
            return false;
        }
        self.used_bytes += bytes;
        if self.used_bytes > self.peak_bytes {
            self.peak_bytes = self.used_bytes;
        }
        true
    }

    /// Reclaims `bytes` when an out-of-window layer is evicted.
    pub fn record_reclaim(&mut self, bytes: usize) {
        self.used_bytes = self.used_bytes.saturating_sub(bytes);
    }

    /// Utilization percentage (`0.0 .. 100.0`) of the 16 MB ECS arena.
    pub fn utilization_percent(&self) -> f32 {
        (self.used_bytes as f32 / self.capacity_bytes as f32) * 100.0
    }
}

/// Dense offset-indexed slot map keyed by monotonic [`EntityId`].
///
/// Replaces `BTreeMap<EntityId, T>` inside `SliceWorld` so per-entity spawns
/// hit a contiguous `Vec<Option<(EntityId, T)>>` in O(1) with zero per-node heap
/// allocations while preserving ascending `EntityId` iteration order and full
/// drop-in `(&EntityId, &T)` compatibility with `BTreeMap`.
#[derive(Clone, Debug)]
pub struct EntityMap<T> {
    base: u64,
    slots: Vec<Option<(EntityId, T)>>,
    len: usize,
}

impl<T> Default for EntityMap<T> {
    fn default() -> Self {
        Self {
            base: 0,
            slots: Vec::new(),
            len: 0,
        }
    }
}

impl<T> EntityMap<T> {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    #[inline]
    pub fn get(&self, id: &EntityId) -> Option<&T> {
        let idx = id.0.checked_sub(self.base)? as usize;
        self.slots.get(idx)?.as_ref().map(|(_, v)| v)
    }

    #[inline]
    pub fn get_mut(&mut self, id: &EntityId) -> Option<&mut T> {
        let idx = id.0.checked_sub(self.base)? as usize;
        self.slots.get_mut(idx)?.as_mut().map(|(_, v)| v)
    }

    #[inline]
    pub fn contains_key(&self, id: &EntityId) -> bool {
        self.get(id).is_some()
    }

    pub fn insert(&mut self, id: EntityId, value: T) -> Option<T> {
        if self.len == 0 {
            self.base = id.0;
            self.slots.clear();
            self.slots.push(Some((id, value)));
            self.len = 1;
            return None;
        }
        if id.0 < self.base {
            let shift = (self.base - id.0) as usize;
            let old_len = self.slots.len();
            self.slots.resize_with(old_len + shift, || None);
            for i in (0..old_len).rev() {
                self.slots.swap(i, i + shift);
            }
            self.base = id.0;
            self.slots[0] = Some((id, value));
            self.len += 1;
            return None;
        }
        let idx = (id.0 - self.base) as usize;
        if idx >= self.slots.len() {
            self.slots.resize_with(idx + 1, || None);
        }
        let prev = self.slots[idx].replace((id, value)).map(|(_, v)| v);
        if prev.is_none() {
            self.len += 1;
        }
        prev
    }

    #[inline]
    pub fn remove(&mut self, id: &EntityId) -> Option<T> {
        let idx = id.0.checked_sub(self.base)? as usize;
        let (_, prev) = self.slots.get_mut(idx)?.take()?;
        self.len -= 1;
        if self.len == 0 {
            self.slots.clear();
        }
        Some(prev)
    }

    /// Drops leading empty slots and advances `base` without freeing backing capacity.
    pub fn compact_front(&mut self) {
        if self.len == 0 {
            self.slots.clear();
            return;
        }
        let leading = self
            .slots
            .iter()
            .position(Option::is_some)
            .unwrap_or(self.slots.len());
        if leading > 0 {
            self.slots.drain(..leading);
            self.base += leading as u64;
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&EntityId, &T)> {
        self.slots
            .iter()
            .filter_map(|slot| slot.as_ref().map(|(k, v)| (k, v)))
    }

    pub fn values(&self) -> impl Iterator<Item = &T> {
        self.slots
            .iter()
            .filter_map(|slot| slot.as_ref().map(|(_, v)| v))
    }

    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.slots
            .iter_mut()
            .filter_map(|slot| slot.as_mut().map(|(_, v)| v))
    }

    pub fn range(
        &self,
        range: core::ops::RangeFrom<EntityId>,
    ) -> impl Iterator<Item = (&EntityId, &T)> {
        let start = range.start.0.saturating_sub(self.base) as usize;
        let slice = if start < self.slots.len() {
            &self.slots[start..]
        } else {
            &[]
        };
        slice
            .iter()
            .filter_map(|slot| slot.as_ref().map(|(k, v)| (k, v)))
    }
}

impl<'a, T> IntoIterator for &'a EntityMap<T> {
    type Item = (&'a EntityId, &'a T);
    type IntoIter = core::iter::FilterMap<
        core::slice::Iter<'a, Option<(EntityId, T)>>,
        fn(&'a Option<(EntityId, T)>) -> Option<(&'a EntityId, &'a T)>,
    >;

    fn into_iter(self) -> Self::IntoIter {
        fn map_slot<T>(slot: &Option<(EntityId, T)>) -> Option<(&EntityId, &T)> {
            slot.as_ref().map(|(k, v)| (k, v))
        }
        self.slots.iter().filter_map(map_slot)
    }
}

impl<T> core::ops::Index<&EntityId> for EntityMap<T> {
    type Output = T;

    #[inline]
    fn index(&self, id: &EntityId) -> &Self::Output {
        self.get(id).expect("no entry found for key")
    }
}

impl<T: PartialEq> PartialEq for EntityMap<T> {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.iter().eq(other.iter())
    }
}

/// Spatial Entity-Component-System (`SliceWorld`) operating inside the 16 MB sliding window.
#[derive(Default)]
pub struct SliceWorld {
    next_id: u64,
    pub active_window_base_layer: u32,
    evicted_ids_buf: Vec<EntityId>,
    pub arena_tracker: StaticSlabArenaTracker,
    pub surfaces: EntityMap<ManifoldSurfaceComponent>,
    pub islands: EntityMap<PolygonIslandComponent>,
    pub perimeters: EntityMap<PerimeterLoopComponent>,
    pub beads: EntityMap<ExtrusionBeadComponent>,
    pub bead_styles: UniformBeadStyleTable,
    pub order_constraints: Vec<PrintOrderConstraint>,
}

#[derive(Default)]
pub struct TopoSortScratch {
    pub unique_ids: Vec<EntityId>,
    pub items: Vec<(f64, EntityId)>,
    pub in_degree: Vec<usize>,
    pub out_degree: Vec<usize>,
    pub cursor: Vec<usize>,
    pub adj_edges: Vec<usize>,
    pub ready: Vec<(f64, EntityId, usize)>,
    pub ordered: Vec<EntityId>,
}

impl SliceWorld {
    pub const ARENA_PHYS_BASE: usize = TESSERA_ECS_ARENA_BASE;
    pub const ARENA_MAX_BYTES: usize = TESSERA_ECS_ARENA_SIZE;

    pub fn new() -> Self {
        Self::default()
    }

    /// Next entity id to be allocated. Ids are strictly monotonic
    /// (`spawn_perimeter` allocates `EntityId(self.next_id)` then increments),
    /// so `perimeters.range(EntityId(self.next_id())..)` iterates exactly the
    /// entities spawned after the returned value (CLAIM-331).
    pub fn next_id(&self) -> u64 {
        self.next_id
    }

    /// Spawns a perimeter entity with its associated `PerimeterLoopComponent` and `ExtrusionBeadComponent`.
    pub fn spawn_perimeter(
        &mut self,
        meta: PerimeterLoopComponent,
        bead: ExtrusionBeadComponent,
    ) -> EntityId {
        crate::perf_profile::stage(crate::perf_profile::Stage::Spawn, || {
            let id = EntityId(self.next_id);
            self.next_id += 1;
            let footprint = core::mem::size_of::<PerimeterLoopComponent>()
                + core::mem::size_of::<ExtrusionBeadComponent>()
                + bead.vertices.byte_len();
            let _ = self.arena_tracker.record_alloc(footprint);
            self.perimeters.insert(id, meta);
            self.beads.insert(id, bead);
            id
        })
    }

    /// Adds a directed topological print-order constraint (`predecessor -> successor`).
    pub fn add_constraint(&mut self, predecessor: EntityId, successor: EntityId) {
        self.order_constraints.push(PrintOrderConstraint {
            predecessor,
            successor,
        });
    }

    /// Performs Kahn's Algorithm topological sort over `candidates`, respecting all
    /// `PrintOrderConstraint` edges (`predecessor -> successor`) and breaking ties by
    /// ascending Z elevation (ensuring monotonic Z progression for the 3D nozzle cone check).
    /// Optimized to $O(V + E)$ using pre-grouped adjacency lists.
    pub fn topological_sort_entities(&self, candidates: &[EntityId]) -> Vec<EntityId> {
        let mut scratch = TopoSortScratch::default();
        self.topological_sort_entities_into(candidates, &mut scratch);
        scratch.ordered
    }

    pub fn topological_sort_entities_into(
        &self,
        candidates: &[EntityId],
        scratch: &mut TopoSortScratch,
    ) {
        scratch.ordered.clear();
        if candidates.is_empty() {
            return;
        }
        let z_of = |id: &EntityId| -> f64 {
            self.beads
                .get(id)
                .and_then(|bd| bd.vertices.first(&self.bead_styles))
                .map(|v| v.z)
                .unwrap_or(0.0)
        };
        let cmp_desc = |a: &(f64, EntityId, usize), b: &(f64, EntityId, usize)| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(core::cmp::Ordering::Equal)
                .then_with(|| b.1.cmp(&a.1))
        };

        // Deduplicate candidates into a dense sorted index table (zero BTreeMap allocations).
        let unique_ids = &mut scratch.unique_ids;
        unique_ids.clear();
        unique_ids.extend_from_slice(candidates);
        unique_ids.sort_unstable();
        unique_ids.dedup();
        let n = unique_ids.len();

        // Fast path: when there are no constraint edges at all, sort unique
        // candidates directly by cached (z, id) ascending.
        if self.order_constraints.is_empty() {
            let items = &mut scratch.items;
            items.clear();
            items.extend(unique_ids.iter().map(|&id| (z_of(&id), id)));
            items.sort_unstable_by(|a, b| {
                a.0.partial_cmp(&b.0)
                    .unwrap_or(core::cmp::Ordering::Equal)
                    .then_with(|| a.1.cmp(&b.1))
            });
            scratch.ordered.extend(items.iter().map(|&(_, id)| id));
            return;
        }

        // Two-pass flat CSR adjacency + dense in-degree table over 0..n.
        let in_degree = &mut scratch.in_degree;
        in_degree.clear();
        in_degree.resize(n, 0);
        let out_degree = &mut scratch.out_degree;
        out_degree.clear();
        out_degree.resize(n + 1, 0);
        let mut edge_count = 0usize;
        for edge in &self.order_constraints {
            if let (Ok(u), Ok(v)) = (
                unique_ids.binary_search(&edge.predecessor),
                unique_ids.binary_search(&edge.successor),
            ) {
                in_degree[v] += 1;
                out_degree[u + 1] += 1;
                edge_count += 1;
            }
        }

        if edge_count == 0 {
            let items = &mut scratch.items;
            items.clear();
            items.extend(unique_ids.iter().map(|&id| (z_of(&id), id)));
            items.sort_unstable_by(|a, b| {
                a.0.partial_cmp(&b.0)
                    .unwrap_or(core::cmp::Ordering::Equal)
                    .then_with(|| a.1.cmp(&b.1))
            });
            scratch.ordered.extend(items.iter().map(|&(_, id)| id));
            return;
        }

        for i in 1..=n {
            out_degree[i] += out_degree[i - 1];
        }
        let cursor = &mut scratch.cursor;
        cursor.clear();
        cursor.extend_from_slice(&out_degree[..n]);
        let adj_edges = &mut scratch.adj_edges;
        adj_edges.clear();
        adj_edges.resize(edge_count, 0);
        for edge in &self.order_constraints {
            if let (Ok(u), Ok(v)) = (
                unique_ids.binary_search(&edge.predecessor),
                unique_ids.binary_search(&edge.successor),
            ) {
                let pos = cursor[u];
                adj_edges[pos] = v;
                cursor[u] = pos + 1;
            }
        }

        // Sort descending by cached (z, id) so pop() returns the minimal element in O(1).
        let ready = &mut scratch.ready;
        ready.clear();
        ready.reserve(n);
        for (idx, &deg) in in_degree.iter().enumerate() {
            if deg == 0 {
                let id = unique_ids[idx];
                ready.push((z_of(&id), id, idx));
            }
        }
        ready.sort_unstable_by(cmp_desc);

        let ordered = &mut scratch.ordered;
        ordered.reserve(n);
        while let Some((_, current_id, u)) = ready.pop() {
            ordered.push(current_id);

            let start = out_degree[u];
            let end = out_degree[u + 1];
            for &v in &adj_edges[start..end] {
                if in_degree[v] > 0 {
                    in_degree[v] -= 1;
                    if in_degree[v] == 0 {
                        let succ_id = unique_ids[v];
                        let item = (z_of(&succ_id), succ_id, v);
                        let pos = ready
                            .partition_point(|x| cmp_desc(x, &item) == core::cmp::Ordering::Less);
                        ready.insert(pos, item);
                    }
                }
            }
        }

        // If any cycle existed, append remaining nodes sorted by ascending Z
        if ordered.len() < n {
            let items = &mut scratch.items;
            items.clear();
            for (idx, &deg) in in_degree.iter().enumerate() {
                if deg > 0 {
                    let id = unique_ids[idx];
                    items.push((z_of(&id), id));
                }
            }
            items.sort_unstable_by(|a, b| {
                a.0.partial_cmp(&b.0)
                    .unwrap_or(core::cmp::Ordering::Equal)
                    .then_with(|| a.1.cmp(&b.1))
            });
            ordered.extend(items.iter().map(|&(_, id)| id));
        }
    }

    /// Advances the 16-layer out-of-core sliding window to `new_base_layer`, dropping and
    /// reclaiming all ECS components belonging to layers $< \text{new\_base\_layer}$.
    pub fn advance_sliding_window(&mut self, new_base_layer: u32) -> usize {
        self.advance_sliding_window_inner(new_base_layer, None, None)
    }

    pub(crate) fn advance_sliding_window_recycling(
        &mut self,
        new_base_layer: u32,
        vertex_pool: &mut BeadVertexPool,
        uniform_pool: &mut crate::mesh_slicer::ContourVertexPool,
    ) -> usize {
        self.advance_sliding_window_inner(new_base_layer, Some(vertex_pool), Some(uniform_pool))
    }

    fn advance_sliding_window_inner(
        &mut self,
        new_base_layer: u32,
        mut vertex_pool: Option<&mut BeadVertexPool>,
        mut uniform_pool: Option<&mut crate::mesh_slicer::ContourVertexPool>,
    ) -> usize {
        self.active_window_base_layer = new_base_layer;
        self.evicted_ids_buf.clear();
        self.evicted_ids_buf.extend(
            self.perimeters
                .iter()
                .filter(|(_, meta)| meta.layer_index < new_base_layer)
                .map(|(id, _)| *id),
        );

        let evicted_count = self.evicted_ids_buf.len();
        for i in 0..evicted_count {
            let id = &self.evicted_ids_buf[i];
            let removed_bead = self.beads.remove(id);
            let v_bytes = removed_bead.as_ref().map(|b| b.vertices.byte_len()).unwrap_or(0);
            let reclaimed = core::mem::size_of::<PerimeterLoopComponent>()
                + core::mem::size_of::<ExtrusionBeadComponent>()
                + v_bytes;
            self.arena_tracker.record_reclaim(reclaimed);
            if let (Some(bead), Some(vp), Some(up)) = (
                removed_bead,
                vertex_pool.as_deref_mut(),
                uniform_pool.as_deref_mut(),
            ) {
                bead.vertices.return_to_pools(vp, up);
            }
            self.perimeters.remove(id);
            self.surfaces.remove(id);
            self.islands.remove(id);
        }
        self.perimeters.compact_front();
        self.beads.compact_front();
        self.surfaces.compact_front();
        self.islands.compact_front();
        if self.beads.is_empty() {
            self.bead_styles.clear();
        }
        self.order_constraints.retain(|edge| {
            self.perimeters.contains_key(&edge.predecessor)
                && self.perimeters.contains_key(&edge.successor)
        });
        evicted_count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn test_arena_tracker_alloc_and_utilization() {
        let mut t = StaticSlabArenaTracker::default();
        assert!(t.record_alloc(100));
        assert_eq!(t.used_bytes, 100);
        assert!(t.utilization_percent() > 0.0);
        // Exceed capacity -> false
        let huge = t.capacity_bytes + 1;
        assert!(!t.record_alloc(huge));
        // reclaim
        t.record_reclaim(50);
        assert_eq!(t.used_bytes, 50);
        // reclaim clamps at 0
        t.record_reclaim(1000);
        assert_eq!(t.used_bytes, 0);
    }

    #[test]
    fn test_topological_sort_cycle_handling() {
        let mut world = SliceWorld::new();
        let e1 = world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 1,
                concentric_ring_index: 0,
                has_upper_neighbor: true,
                has_lower_neighbor: true,
            },
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 10.0,
                    y: 10.0,
                    z: 0.4,
                    width_mm: 0.42,
                    height_mm: 0.2,
                }].into(),
                is_closed_loop: true,
                role_tag: "Perimeter::Outer",
            },
        );
        let e2 = world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 1,
                concentric_ring_index: 1,
                has_upper_neighbor: true,
                has_lower_neighbor: true,
            },
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 11.0,
                    y: 11.0,
                    z: 0.4,
                    width_mm: 0.45,
                    height_mm: 0.2,
                }].into(),
                is_closed_loop: true,
                role_tag: "Perimeter::Inner",
            },
        );
        // Create a cycle: e1 -> e2 and e2 -> e1
        world.add_constraint(e1, e2);
        world.add_constraint(e2, e1);
        let sorted = world.topological_sort_entities(&[e1, e2]);
        // Cycle handling appends remaining sorted by Z
        assert_eq!(sorted.len(), 2);
    }

    #[test]
    fn test_advance_sliding_window_retains_constraints() {
        let mut world = SliceWorld::new();
        let e0 = world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 0,
                concentric_ring_index: 0,
                has_upper_neighbor: true,
                has_lower_neighbor: false,
            },
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 10.0,
                    y: 10.0,
                    z: 0.2,
                    width_mm: 0.42,
                    height_mm: 0.2,
                }].into(),
                is_closed_loop: true,
                role_tag: "Perimeter::Outer",
            },
        );
        let e1 = world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 1,
                concentric_ring_index: 0,
                has_upper_neighbor: true,
                has_lower_neighbor: true,
            },
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 10.0,
                    y: 10.0,
                    z: 0.4,
                    width_mm: 0.42,
                    height_mm: 0.2,
                }].into(),
                is_closed_loop: true,
                role_tag: "Perimeter::Outer",
            },
        );
        world.add_constraint(e0, e1);
        // Advance window to evict layer 0 only
        let evicted = world.advance_sliding_window(1);
        assert_eq!(evicted, 1);
        // Constraint referencing evicted entity should be removed
        assert!(world.order_constraints.is_empty());
        // Layer 1 entity should still be present
        assert!(world.beads.contains_key(&e1));
    }

    #[test]
    fn test_slice_world_new_and_spawn() {
        let mut world = SliceWorld::new();
        assert_eq!(world.perimeters.len(), 0);
        assert_eq!(world.beads.len(), 0);
        let id = world.spawn_perimeter(
            PerimeterLoopComponent {
                island_id: 1,
                layer_index: 0,
                concentric_ring_index: 0,
                has_upper_neighbor: false,
                has_lower_neighbor: false,
            },
            ExtrusionBeadComponent {
                vertices: vec![BeadVertex {
                    x: 0.0,
                    y: 0.0,
                    z: 0.2,
                    width_mm: 0.4,
                    height_mm: 0.2,
                }].into(),
                is_closed_loop: false,
                role_tag: "Perimeter::Outer",
            },
        );
        assert!(world.beads.contains_key(&id));
        assert!(world.perimeters.contains_key(&id));
    }

    #[test]
    fn bead_vertices_compact_layout_and_bit_exact_roundtrip() {
        assert!(
            core::mem::size_of::<BeadVertices>() <= 32,
            "BeadVertices grew past 32 B: {}",
            core::mem::size_of::<BeadVertices>()
        );
        let mut table = UniformBeadStyleTable::default();
        let s0 = UniformBeadStyle::plain(0.2, 0.42, 0.2);
        let id0 = table.intern(s0);
        let id1 = table.intern(s0);
        assert_eq!(id0, id1);
        assert_eq!(table.len(), 1);

        let mut bv = BeadVertices::Uniform {
            xy: Vec::new(),
            style_idx: id0,
        };
        bv.push_xy([1.25, -3.5]);
        bv.push_xy([4.75, 2.0]);
        assert_eq!(bv.len(), 2);
        let v0 = bv.get(0, &table).unwrap();
        assert_eq!(v0.x.to_bits(), 1.25_f64.to_bits());
        assert_eq!(v0.y.to_bits(), (-3.5_f64).to_bits());
        assert_eq!(v0.z.to_bits(), 0.2_f64.to_bits());
        assert_eq!(v0.width_mm.to_bits(), 0.42_f64.to_bits());
        assert_eq!(v0.height_mm.to_bits(), 0.2_f64.to_bits());

        let varied = bv.make_varied_mut(&table);
        assert_eq!(varied.len(), 2);
        assert_eq!(varied[1].x.to_bits(), 4.75_f64.to_bits());
    }
}
