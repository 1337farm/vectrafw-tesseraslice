//! Watertight census (Q3): sort-based mesh edge-manifold classification.
//!
//! Counts how many triangles reference each undirected mesh edge and derives a
//! small [`Census`] summary: how many edges are open (used by exactly one
//! triangle) versus non-manifold (shared by more than two triangles), plus a
//! degenerate-triangle tally.
//!
//! # Method
//! Each triangle contributes its 3 undirected edges. A corner `[u16; 3]`
//! packs into a 48-bit vertex id
//! `((x as u64) << 32) | ((y as u64) << 16) | (z as u64)`.
//! An undirected edge packs into one `u128` key
//! `((min as u128) << 64) | (max as u128)` so orientation is canonicalized.
//! All `3*T` keys are collected in a single `Vec<u128>`, sorted with
//! `sort_unstable`, and run-length encoded: run length 1 = open edge,
//! run length 2 = closed (watertight) edge, run length > 2 = non-manifold.
//!
//! # Memory
//! Peak working set is one `u128` per triangle edge: `3*T*16` bytes.
//! At `T = 225_000` that is ~10.8 MB, under the 16 MB budget.

use alloc::vec::Vec;

use crate::ingest_vault::QuantizedTriangleMicron;

/// Edge-count record keyed by a packed undirected-edge id.
///
/// Kept as the public 64-bit fast-path record type for meshes whose vertex
/// ids fit in 32 bits per endpoint (`(min << 32) | max`). The general
/// [`census_triangles`](census_triangles) path below uses full 48-bit vertex
/// ids packed into `u128` keys instead, so it does not truncate coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EdgeCount {
    pub key: u64,
    pub count: u32,
}

/// Watertight summary over a triangle soup.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Census {
    /// Number of input triangles (including degenerate ones).
    pub triangles: usize,
    /// Number of distinct undirected edges.
    pub undirected_edges: usize,
    /// Edges referenced by exactly one triangle (boundary holes).
    pub open_edges: usize,
    /// Edges referenced by more than two triangles (non-manifold).
    pub nonmanifold_edges: usize,
    /// Triangles with any two equal corners (zero area).
    pub degenerate_tris: usize,
}

/// Packs one quantized corner into a 48-bit vertex id (stored in a `u64`).
#[inline(always)]
fn vertex_id(corner: [u16; 3]) -> u64 {
    ((corner[0] as u64) << 32) | ((corner[1] as u64) << 16) | (corner[2] as u64)
}

/// Packs an undirected edge into one `u128` key with canonical orientation.
///
/// `min` occupies the high 64 bits so lexicographic `u128` order groups
/// equal edges contiguously for the run-length pass.
#[inline(always)]
fn edge_key(a: u64, b: u64) -> u128 {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    ((lo as u128) << 64) | (hi as u128)
}

/// Builds the watertight [`Census`] for `tris` via sort + run-length encode.
///
/// Degenerate triangles (any two corners equal) are tallied in
/// `degenerate_tris` and still contribute their 3 undirected edges —
/// including zero-length self-loops — so callers should repair or filter
/// degenerates first for a meaningful watertight verdict.
pub fn census_triangles(tris: &[QuantizedTriangleMicron]) -> Census {
    let mut degenerate_tris = 0usize;
    // One u128 per triangle edge; 3*T*16 B < 16 MB for T <= 225k.
    let mut keys: Vec<u128> = Vec::new();
    keys.reserve(tris.len().saturating_mul(3));
    for tri in tris.iter() {
        // Element-wise reads mirror pipeline.rs::get_tri_pts (packed repr).
        let a = vertex_id([tri.v0[0], tri.v0[1], tri.v0[2]]);
        let b = vertex_id([tri.v1[0], tri.v1[1], tri.v1[2]]);
        let c = vertex_id([tri.v2[0], tri.v2[1], tri.v2[2]]);
        if a == b || b == c || a == c {
            degenerate_tris += 1;
        }
        keys.push(edge_key(a, b));
        keys.push(edge_key(b, c));
        keys.push(edge_key(c, a));
    }
    keys.sort_unstable();

    let mut undirected_edges = 0usize;
    let mut open_edges = 0usize;
    let mut nonmanifold_edges = 0usize;
    let mut i = 0usize;
    while i < keys.len() {
        let mut j = i + 1;
        while j < keys.len() && keys[j] == keys[i] {
            j += 1;
        }
        let run = j - i;
        undirected_edges += 1;
        if run == 1 {
            open_edges += 1;
        } else if run > 2 {
            nonmanifold_edges += 1;
        }
        i = j;
    }

    Census {
        triangles: tris.len(),
        undirected_edges,
        open_edges,
        nonmanifold_edges,
        degenerate_tris,
    }
}

/// Maps a [`Census`] to a slicer repair-mode code.
///
/// # Thresholds
/// - `"W"` (watertight): `open_edges == 0 && nonmanifold_edges == 0`.
/// - `"O"` (open, small hole fraction): open-edge fraction
///   `open_edges / undirected_edges < 0.01` (1%). A mesh with non-manifold
///   edges but zero open edges also lands here (fraction 0).
/// - `"S"` (soup / heavy repair): anything else.
///
/// `skin_width_mm` is reserved for future tolerance scaling (e.g. treating
/// pinholes below one skin width as closable); it currently does not affect
/// the verdict.
pub fn mode_for(c: &Census, skin_width_mm: f64) -> &'static str {
    let _ = skin_width_mm;
    if c.open_edges == 0 && c.nonmanifold_edges == 0 {
        return "W";
    }
    let denom = c.undirected_edges.max(1) as f64;
    if (c.open_edges as f64) / denom < 0.01 {
        "O"
    } else {
        "S"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// Builds a triangle directly from quantized corners (flags = 0).
    fn tri(a: [u16; 3], b: [u16; 3], c: [u16; 3]) -> QuantizedTriangleMicron {
        QuantizedTriangleMicron {
            v0: a,
            v1: b,
            v2: c,
            flags: 0,
        }
    }

    // Tetrahedron corners.
    const A: [u16; 3] = [0, 0, 0];
    const B: [u16; 3] = [250, 0, 0];
    const C: [u16; 3] = [0, 250, 0];
    const D: [u16; 3] = [0, 0, 250];
    const E: [u16; 3] = [250, 250, 0];

    #[test]
    fn tetrahedron_is_closed() {
        let tris = vec![
            tri(A, B, C),
            tri(A, B, D),
            tri(A, C, D),
            tri(B, C, D),
        ];
        let c = census_triangles(&tris);
        assert_eq!(
            c,
            Census {
                triangles: 4,
                undirected_edges: 6,
                open_edges: 0,
                nonmanifold_edges: 0,
                degenerate_tris: 0,
            }
        );
        assert_eq!(mode_for(&c, 0.4), "W");
    }

    #[test]
    fn single_triangle_has_three_open_edges() {
        let tris = vec![tri(A, B, C)];
        let c = census_triangles(&tris);
        assert_eq!(c.triangles, 1);
        assert_eq!(c.undirected_edges, 3);
        assert_eq!(c.open_edges, 3);
        assert_eq!(c.nonmanifold_edges, 0);
        assert_eq!(c.degenerate_tris, 0);
        // Open fraction 3/3 = 1.0 -> heavy repair.
        assert_eq!(mode_for(&c, 0.4), "S");
    }

    #[test]
    fn two_tris_sharing_edge() {
        let tris = vec![tri(A, B, C), tri(A, B, D)];
        let c = census_triangles(&tris);
        // Shared edge AB (count 2); AC, BC, AD, BD open.
        assert_eq!(c.triangles, 2);
        assert_eq!(c.undirected_edges, 5);
        assert_eq!(c.open_edges, 4);
        assert_eq!(c.nonmanifold_edges, 0);
        assert_eq!(c.degenerate_tris, 0);
        assert_eq!(mode_for(&c, 0.4), "S");
    }

    #[test]
    fn three_tris_sharing_edge_is_nonmanifold() {
        let tris = vec![tri(A, B, C), tri(A, B, D), tri(A, B, E)];
        let c = census_triangles(&tris);
        // Edge AB referenced 3x -> non-manifold; 6 boundary edges open.
        assert_eq!(c.triangles, 3);
        assert_eq!(c.undirected_edges, 7);
        assert_eq!(c.open_edges, 6);
        assert_eq!(c.nonmanifold_edges, 1);
        assert_eq!(c.degenerate_tris, 0);
        assert_eq!(mode_for(&c, 0.4), "S");
    }

    #[test]
    fn degenerate_tri_with_duplicated_corner() {
        let tris = vec![tri(A, A, B)];
        let c = census_triangles(&tris);
        assert_eq!(c.triangles, 1);
        assert_eq!(c.degenerate_tris, 1);
        // Edges: (A,A) x1 open, (A,B) x2 closed -> 2 undirected, 1 open.
        assert_eq!(c.undirected_edges, 2);
        assert_eq!(c.open_edges, 1);
        assert_eq!(c.nonmanifold_edges, 0);
    }

    #[test]
    fn mode_thresholds() {
        // Perfect -> W.
        let w = Census {
            triangles: 100,
            undirected_edges: 150,
            open_edges: 0,
            nonmanifold_edges: 0,
            degenerate_tris: 0,
        };
        assert_eq!(mode_for(&w, 0.4), "W");
        // Small open fraction 5/1000 = 0.005 < 0.01 -> O.
        let o = Census {
            triangles: 1000,
            undirected_edges: 1000,
            open_edges: 5,
            nonmanifold_edges: 0,
            degenerate_tris: 0,
        };
        assert_eq!(mode_for(&o, 0.4), "O");
        // Large open fraction 50/1000 = 0.05 -> S.
        let s = Census {
            triangles: 1000,
            undirected_edges: 1000,
            open_edges: 50,
            nonmanifold_edges: 0,
            degenerate_tris: 0,
        };
        assert_eq!(mode_for(&s, 0.4), "S");
        // Boundary: exactly 1% is NOT small -> S.
        let b = Census {
            triangles: 100,
            undirected_edges: 100,
            open_edges: 1,
            nonmanifold_edges: 0,
            degenerate_tris: 0,
        };
        assert_eq!(mode_for(&b, 0.4), "S");
        // Empty mesh (no edges at all) -> W (vacuously perfect).
        let empty = census_triangles(&[]);
        assert_eq!(empty.triangles, 0);
        assert_eq!(empty.undirected_edges, 0);
        assert_eq!(mode_for(&empty, 0.4), "W");
    }

    #[test]
    fn edge_orientation_is_canonical() {
        // Same undirected triangle with reversed winding shares all edges.
        let tris = vec![tri(A, B, C), tri(A, C, B)];
        let c = census_triangles(&tris);
        assert_eq!(c.undirected_edges, 3);
        assert_eq!(c.open_edges, 0);
        assert_eq!(c.nonmanifold_edges, 0);
        assert_eq!(mode_for(&c, 0.4), "W");
    }
}
