//! Static unit-tube base mesh: one low-poly octagonal tube swept by the
//! shader from `[0,0,0]` to `[0,0,1]`.
//!
//! The ring lives in the `xy` plane: `x` is lateral (scaled by extrusion
//! width), `y` is vertical (scaled by layer height). `bead_profile` is the
//! normalized vertical position (-1 layer bottom … +1 layer top) driving the
//! seam-AO groove in the shader. Caps are omitted by design: consecutive
//! instances overlap at shared joints, so caps would z-fight.

/// Eight-sided tube: 16 vertices (2 rings x 8), 48 indices (8 quads x 2).
pub const TUBE_SIDES: usize = 8;

/// CPU-side unit tube: positions (`xy` in [-0.5, 0.5], `z` in {0, 1}),
/// outward radial normals, per-vertex bead profile, triangle indices.
#[derive(Clone, Debug)]
pub struct TubeMesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub profiles: Vec<f32>,
    pub indices: Vec<u32>,
}

/// Build the canonical octagonal tube. Deterministic: vertex `i` is ring
/// `i / 8` (0 = start `z=0`, 1 = end `z=1`), angle `2π(i % 8)/8`.
pub fn unit_tube_octagon() -> TubeMesh {
    let mut positions = Vec::with_capacity(TUBE_SIDES * 2);
    let mut normals = Vec::with_capacity(TUBE_SIDES * 2);
    let mut profiles = Vec::with_capacity(TUBE_SIDES * 2);
    for ring in 0..=1u32 {
        for i in 0..TUBE_SIDES {
            let theta = 2.0 * std::f32::consts::PI * (i as f32) / (TUBE_SIDES as f32);
            let (c, s) = (theta.cos(), theta.sin());
            positions.push([0.5 * c, 0.5 * s, ring as f32]);
            normals.push([c, s, 0.0]);
            profiles.push(s); // vertical position: -1 bottom … +1 top
        }
    }
    let mut indices = Vec::with_capacity(TUBE_SIDES * 6);
    for i in 0..TUBE_SIDES {
        let a = i as u32;
        let b = ((i + 1) % TUBE_SIDES) as u32;
        let c = TUBE_SIDES as u32 + ((i + 1) % TUBE_SIDES) as u32;
        let d = TUBE_SIDES as u32 + i as u32;
        indices.extend_from_slice(&[a, b, c, a, c, d]);
    }
    TubeMesh { positions, normals, profiles, indices }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tube_counts_and_ranges() {
        let t = unit_tube_octagon();
        assert_eq!(t.positions.len(), 16);
        assert_eq!(t.normals.len(), 16);
        assert_eq!(t.profiles.len(), 16);
        assert_eq!(t.indices.len(), 48);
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
        assert!((lo + 1.0).abs() < 1e-6, "profile reaches -1 at layer bottom");
        assert!((hi - 1.0).abs() < 1e-6, "profile reaches +1 at layer top");
    }

    #[test]
    fn tube_normals_radial_and_indices_valid() {
        let t = unit_tube_octagon();
        for (p, n) in t.positions.iter().zip(t.normals.iter()) {
            let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            assert!((l - 1.0).abs() < 1e-6, "unit normals");
            assert!(n[2].abs() < 1e-6, "normals lie in the ring plane");
            // Outward: normal points away from the tube axis.
            assert!(n[0] * p[0] + n[1] * p[1] > 0.0, "normals point outward");
        }
        for ix in &t.indices {
            assert!((*ix as usize) < t.positions.len(), "indices in range");
        }
        // Every quad emits the same (a,b,c),(a,c,d) pattern.
        for q in 0..TUBE_SIDES {
            let chunk = &t.indices[q * 6..q * 6 + 6];
            let a = q as u32;
            let b = ((q + 1) % TUBE_SIDES) as u32;
            let c = TUBE_SIDES as u32 + ((q + 1) % TUBE_SIDES) as u32;
            let d = TUBE_SIDES as u32 + q as u32;
            assert_eq!(chunk, &[a, b, c, a, c, d], "quad {q} winding");
        }
    }
}
