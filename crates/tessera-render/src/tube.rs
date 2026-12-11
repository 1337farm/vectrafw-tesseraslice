//! Static unit-tube base mesh: one low-poly octagonal tube swept by the
//! shader from `[0,0,0]` to `[0,0,1]`, sealed at both ends.
//!
//! The ring lives in the `xy` plane: `x` is lateral (scaled by extrusion
//! width), `y` is vertical (scaled by layer height). `bead_profile` is the
//! normalized vertical position (-1 layer bottom … +1 layer top) driving the
//! seam-AO groove in the shader.
//!
//! Both tube ends carry a cap fan to an axis center vertex (`xy == 0`,
//! `z = 0/1`, detected by the vertex shader, which shades centers with the
//! axial normal). Caps are required, not decorative: `.vir` stores one
//! quintic packet per bead run and consecutive packets essentially never
//! share endpoints exactly (layer-0 benchy audit: 37 of 738 joints within
//! 1 µm, mean micro-gap 13 µm inside the skirt loop), so uncapped tubes
//! show a dark open hole at every packet joint — the dotted/dashed lines.
//! With sealed ends a joint reads as solid filament at any zoom; true
//! travel gaps still show background between two closed ends, as they should.

/// Eight-sided sealed tube: 18 vertices (2 rings x 8 + 2 cap centers),
/// 96 indices (8 side quads x 2 + 2 cap fans x 8).
/// Default quality: hero walls. Use fewer sides for infill, more for closeups.
pub const TUBE_SIDES: usize = 8;

/// Budget LOD for matte infill: 12 vertices, 36 indices.
pub const TUBE_SIDES_INFILL: usize = 6;

/// Impostor quad for frozen inner/infill: 4 vertices, 6 indices (2 tris).
/// Same `TubeMesh` packing as the swept tubes so it rides the same vertex
/// + instance buffer layouts; the impostor vertex entry (`vs_impostor`)
/// reinterprets `pos.x` as the ribbon side sign (x = -0.5 left, +0.5 right)
/// and `pos.z` as the tube end, expanding a camera-facing ribbon around the
/// true elliptical section in-shader. The fragment entry (`fs_impostor`)
/// ray-marches the analytic cylinder + flat caps, so coverage matches the
/// meshed tube while vertex work drops 14 -> 4 per instance.

/// Hero LOD for closeups: 32 vertices, 96 indices.
pub const TUBE_SIDES_HERO: usize = 16;

/// Build an `n`-sided swept tube (`sides >= 3`): `2*sides+2` vertices,
/// `12*sides` indices, same winding and profile conventions as
/// [`unit_tube_octagon`]. Deterministic: vertex `i` is ring `i / sides`
/// (0 = start `z=0`, 1 = end `z=1`), angle `-PI/2 + 2*PI*(i % sides)/sides`,
/// so a vertex always sits exactly at the layer bottom (`profile == -1`,
/// deepest groove on every LOD); the top (`+1`) is exact on even counts.
/// The final two vertices are the start/end cap centers (`xy == 0`,
/// `z = 0/1`, axial normals, `profile == 0`); the trailing `6*sides`
/// indices are the two cap fans (start fan first, then end fan).
pub fn unit_tube_ngon(sides: usize) -> TubeMesh {
    assert!(sides >= 3, "tube needs at least 3 sides");
    let mut positions = Vec::with_capacity(sides * 2);
    let mut normals = Vec::with_capacity(sides * 2);
    let mut profiles = Vec::with_capacity(sides * 2);
    for ring in 0..=1u32 {
        for i in 0..sides {
            let theta = -std::f32::consts::FRAC_PI_2
                + 2.0 * std::f32::consts::PI * (i as f32) / (sides as f32);
            let (c, s) = (theta.cos(), theta.sin());
            positions.push([0.5 * c, 0.5 * s, ring as f32]);
            normals.push([c, s, 0.0]);
            profiles.push(s); // vertical position: -1 bottom … +1 top
        }
    }
    let mut indices = Vec::with_capacity(sides * 12);
    for i in 0..sides {
        let a = i as u32;
        let b = (if i + 1 == sides { 0 } else { i + 1 }) as u32;
        let c = sides as u32 + (if i + 1 == sides { 0 } else { i + 1 }) as u32;
        let d = sides as u32 + i as u32;
        indices.extend_from_slice(&[a, b, c, a, c, d]);
    }
    // End caps: fan each ring to its axis center. All fans are wound
    // outward-facing in unit space (start fan: front face -z, end fan:
    // +z, sides: radially out), matching the sides — see the
    // `tube_all_faces_wound_outward_ccw` test. The shader frame mirrors
    // once, so the tube pipeline culls Back with front_face Cw.
    let c0 = (2 * sides) as u32;
    let c1 = (2 * sides + 1) as u32;
    positions.push([0.0, 0.0, 0.0]);
    normals.push([0.0, 0.0, -1.0]);
    profiles.push(0.0); // cap centers carry no seam groove
    positions.push([0.0, 0.0, 1.0]);
    normals.push([0.0, 0.0, 1.0]);
    profiles.push(0.0);
    for i in 0..sides {
        let a = i as u32;
        let b = (if i + 1 == sides { 0 } else { i + 1 }) as u32;
        indices.extend_from_slice(&[c0, b, a]);
    }
    for i in 0..sides {
        let d = sides as u32 + i as u32;
        let e = sides as u32 + (if i + 1 == sides { 0 } else { i + 1 }) as u32;
        indices.extend_from_slice(&[c1, d, e]);
    }
    TubeMesh {
        positions,
        normals,
        profiles,
        indices,
    }
}

/// CPU-side unit tube: positions (`xy` in [-0.5, 0.5], `z` in {0, 1}),
/// outward radial normals, per-vertex bead profile, triangle indices.
#[derive(Clone, Debug)]
pub struct TubeMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub profiles: Vec<f32>,
    pub indices: Vec<u32>,
}

/// Build the canonical octagonal tube: [`unit_tube_ngon`] with
/// [`TUBE_SIDES`] sides.
pub fn unit_tube_octagon() -> TubeMesh {
    unit_tube_ngon(TUBE_SIDES)
}

pub fn unit_tube_impostor() -> TubeMesh {
    TubeMesh {
        positions: vec![
            [-0.5, 0.0, 0.0],
            [0.5, 0.0, 0.0],
            [-0.5, 0.0, 1.0],
            [0.5, 0.0, 1.0],
        ],
        normals: vec![[0.0; 3]; 4],
        profiles: vec![0.0; 4],
        indices: vec![0, 1, 2, 2, 1, 3],
    }
}

/// Build the LOD impostor quad: 4 vertices, 6 indices (2 triangles).
/// Vertices are the ribbon corners: `x` in {-0.5, +0.5} is the side sign,
/// `z` in {0.0, 1.0} the tube end; `y` is unused (0.0). Normals are zero
/// (the impostor shader rebuilds the frame from the instance) and the
/// profile is 0.0 (the fragment derives it from the ray hit). Winding is
/// arbitrary: the impostor pipeline disables culling because the
/// shader-expanded ribbon winding is view-dependent.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn impostor_quad_is_four_verts_two_tris() {
        // LOD impostor pin: the ray-cast quad is 4 verts / 6 indices,
        // side signs in x, tube ends in z, zero normals + profiles (the
        // impostor shader derives everything from the instance + ray hit).
        let q = unit_tube_impostor();
        assert_eq!(q.positions.len(), 4);
        assert_eq!(q.normals.len(), 4);
        assert_eq!(q.profiles.len(), 4);
        assert_eq!(q.indices, vec![0, 1, 2, 2, 1, 3]);
        assert_eq!(q.positions[0], [-0.5, 0.0, 0.0]);
        assert_eq!(q.positions[3], [0.5, 0.0, 1.0]);
        for n in &q.normals {
            assert_eq!(*n, [0.0; 3]);
        }
        for ix in &q.indices {
            assert!((*ix as usize) < 4, "indices in range");
        }
    }

    #[test]
    fn lod_hex_counts_and_bottom_vertex() {
        // LOD pin: the frozen inner/infill mesh is 6 sides (14 verts,
        // 72 indices = 24 tris vs the octagon's 32), with the same bottom
        // vertex + profile conventions so the shared shader draws both.
        assert_eq!(TUBE_SIDES_INFILL, 6);
        let t = unit_tube_ngon(TUBE_SIDES_INFILL);
        assert_eq!(t.positions.len(), 2 * TUBE_SIDES_INFILL + 2);
        assert_eq!(t.normals.len(), 2 * TUBE_SIDES_INFILL + 2);
        assert_eq!(t.profiles.len(), 2 * TUBE_SIDES_INFILL + 2);
        assert_eq!(t.indices.len(), 12 * TUBE_SIDES_INFILL);
        assert!((t.profiles[0] + 1.0).abs() < 1e-6, "ring vertex at layer bottom");
    }

    #[test]
    fn tube_counts_and_ranges() {
        let t = unit_tube_octagon();
        assert_eq!(t.positions.len(), 2 * TUBE_SIDES + 2);
        assert_eq!(t.normals.len(), 2 * TUBE_SIDES + 2);
        assert_eq!(t.profiles.len(), 2 * TUBE_SIDES + 2);
        assert_eq!(t.indices.len(), 12 * TUBE_SIDES);
        for p in &t.positions {
            assert!(p[0] >= -0.5 - 1e-6 && p[0] <= 0.5 + 1e-6);
            assert!(p[1] >= -0.5 - 1e-6 && p[1] <= 0.5 + 1e-6);
            assert!(p[2] == 0.0 || p[2] == 1.0);
        }
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for p in &t.profiles {
            lo = lo.min(*p);
            hi = hi.max(*p);
        }
        assert!(
            (lo + 1.0).abs() < 1e-6,
            "profile reaches -1 at layer bottom"
        );
        assert!((hi - 1.0).abs() < 1e-6, "profile reaches +1 at layer top");
    }

    #[test]
    fn tube_normals_radial_and_indices_valid() {
        let t = unit_tube_octagon();
        // Ring vertices: radial unit normals pointing outward.
        for (p, n) in t
            .positions
            .iter()
            .zip(t.normals.iter())
            .take(2 * TUBE_SIDES)
        {
            let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            assert!((l - 1.0).abs() < 1e-6, "unit normals");
            assert!(n[2].abs() < 1e-6, "normals lie in the ring plane");
            // Outward: normal points away from the tube axis.
            assert!(n[0] * p[0] + n[1] * p[1] > 0.0, "normals point outward");
        }
        // Cap centers: on the axis, axial normals, no seam groove.
        let c0 = 2 * TUBE_SIDES;
        assert_eq!(t.positions[c0], [0.0, 0.0, 0.0]);
        assert_eq!(t.normals[c0], [0.0, 0.0, -1.0]);
        assert_eq!(t.positions[c0 + 1], [0.0, 0.0, 1.0]);
        assert_eq!(t.normals[c0 + 1], [0.0, 0.0, 1.0]);
        assert_eq!(t.profiles[c0], 0.0);
        assert_eq!(t.profiles[c0 + 1], 0.0);
        for ix in &t.indices {
            assert!((*ix as usize) < t.positions.len(), "indices in range");
        }
        // Every quad emits the same (a,b,c),(a,c,d) pattern.
        for q in 0..TUBE_SIDES {
            let chunk = &t.indices[q * 6..q * 6 + 6];
            let a = q as u32;
            let b = (if q + 1 == TUBE_SIDES { 0 } else { q + 1 }) as u32;
            let c = TUBE_SIDES as u32 + (if q + 1 == TUBE_SIDES { 0 } else { q + 1 }) as u32;
            let d = TUBE_SIDES as u32 + q as u32;
            assert_eq!(chunk, &[a, b, c, a, c, d], "quad {q} winding");
        }
    }

    #[test]
    fn caps_seal_both_tube_ends() {
        // Regression: open tube ends rendered dark holes at every packet
        // joint (dotted lines). Both rings must fan to an axis center.
        for sides in [3usize, TUBE_SIDES_INFILL, TUBE_SIDES, TUBE_SIDES_HERO] {
            let t = unit_tube_ngon(sides);
            let c0 = (2 * sides) as u32;
            let c1 = (2 * sides + 1) as u32;
            let cap_base = 6 * sides;
            assert_eq!(t.indices.len(), 12 * sides, "sides={sides}");
            // Start fan covers every start-ring vertex exactly once per
            // triangle edge (each ring vertex in 2 fan triangles: shared rim).
            let start_fan = &t.indices[cap_base..cap_base + 3 * sides];
            let end_fan = &t.indices[cap_base + 3 * sides..];
            for (fan, center, ring_off) in [(start_fan, c0, 0), (end_fan, c1, sides)] {
                assert_eq!(fan.len(), 3 * sides);
                let mut center_hits = 0;
                let mut rim_hits = vec![0u32; sides];
                for tri in fan.chunks_exact(3) {
                    assert!(tri.contains(&center), "fan triangle uses its center");
                    center_hits += tri.iter().filter(|&&v| v == center).count();
                    for &v in tri {
                        if v != center {
                            let r = (v as usize) - ring_off;
                            assert!(r < sides, "fan rim vertex on its own ring");
                            rim_hits[r] += 1;
                        }
                    }
                }
                assert_eq!(center_hits, sides, "center in every fan triangle");
                assert!(
                    rim_hits.iter().all(|&h| h == 2),
                    "each rim vertex shared by 2 fan triangles: {rim_hits:?}"
                );
            }
        }
    }

    #[test]
    fn ngon_lod_counts_winding_and_profiles() {
        // Budget (infill), default, hero: vertex/index budgets scale linearly.
        for sides in [3usize, TUBE_SIDES_INFILL, TUBE_SIDES, TUBE_SIDES_HERO] {
            let t = unit_tube_ngon(sides);
            assert_eq!(t.positions.len(), 2 * sides + 2, "sides={sides}");
            assert_eq!(t.indices.len(), 12 * sides, "sides={sides}");
            assert_eq!(t.profiles.len(), 2 * sides + 2);
            for (p, n) in t.positions.iter().zip(t.normals.iter()).take(2 * sides) {
                let l = (n[0] * n[0] + n[1] * n[1]).sqrt();
                assert!((l - 1.0).abs() < 1e-5, "unit radial normals");
                assert!(n[0] * p[0] + n[1] * p[1] > 0.0, "outward");
            }
            for ix in &t.indices {
                assert!((*ix as usize) < 2 * sides + 2, "indices in range");
            }
            let mut lo = f32::INFINITY;
            let mut hi = f32::NEG_INFINITY;
            for p in &t.profiles {
                lo = lo.min(*p);
                hi = hi.max(*p);
            }
            assert!((lo + 1.0).abs() < 1e-5, "bottom vertex exact on every LOD");
            // Top is exact on even counts; on odd counts the nearest vertex
            // sits PI/sides away from the pole.
            let want_top = if sides % 2 == 0 {
                1.0
            } else {
                (std::f32::consts::FRAC_PI_2 - std::f32::consts::PI / sides as f32).sin()
            };
            assert!(
                (hi - want_top).abs() < 1e-5,
                "top profile for sides={sides}"
            );
        }
        assert_eq!(TUBE_SIDES_INFILL * 2 + 2, 14);
        assert_eq!(TUBE_SIDES_HERO * 2 + 2, 34);
    }

    fn tri_normal(t: &TubeMesh, tri: &[u32]) -> [f32; 3] {
        let p = |i: u32| t.positions[i as usize];
        let (a, b, c) = (p(tri[0]), p(tri[1]), p(tri[2]));
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ]
    }

    #[test]
    fn tube_all_faces_wound_outward_ccw() {
        // Culling contract for the tube pipeline (cull Back, front Cw to
        // compensate the shader frame mirror): every triangle's front face
        // must point outward in unit space. Sides: face normal has positive
        // radial component at the triangle centroid. Caps: start fan faces
        // -z, end fan faces +z.
        for sides in [3usize, TUBE_SIDES_INFILL, TUBE_SIDES, TUBE_SIDES_HERO] {
            let t = unit_tube_ngon(sides);
            for q in 0..sides {
                for tri in [
                    &t.indices[q * 6..q * 6 + 3],
                    &t.indices[q * 6 + 3..q * 6 + 6],
                ] {
                    let n = tri_normal(&t, tri);
                    let cx = (t.positions[tri[0] as usize][0]
                        + t.positions[tri[1] as usize][0]
                        + t.positions[tri[2] as usize][0])
                        / 3.0;
                    let cy = (t.positions[tri[0] as usize][1]
                        + t.positions[tri[1] as usize][1]
                        + t.positions[tri[2] as usize][1])
                        / 3.0;
                    assert!(
                        n[0] * cx + n[1] * cy > 0.0,
                        "side quad {q} faces outward (sides={sides})"
                    );
                }
            }
            let cap_base = 6 * sides;
            for (i, tri) in t.indices[cap_base..cap_base + 3 * sides]
                .chunks_exact(3)
                .enumerate()
            {
                let n = tri_normal(&t, tri);
                assert!(
                    n[2] < 0.0,
                    "start cap fan {i} faces -z (sides={sides}): {n:?}"
                );
            }
            for (i, tri) in t.indices[cap_base + 3 * sides..]
                .chunks_exact(3)
                .enumerate()
            {
                let n = tri_normal(&t, tri);
                assert!(
                    n[2] > 0.0,
                    "end cap fan {i} faces +z (sides={sides}): {n:?}"
                );
            }
        }
    }
}
