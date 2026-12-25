//! Deterministic Outer-Wall Fuzzy Skin Jitter Generator (`fuzzy_skin.rs`).
//!
//! Applies controlled, deterministic pseudorandom transverse surface perturbation to outer
//! perimeters (`"Perimeter::Outer"`) using a 64-bit XorShift PRNG:
//! - Yields a fine matte / textured tactile finish concealing layer lines.
//! - Strictly omitted on Layer 0 (`no jitter on first layer`) to preserve bed adhesion and sealing.
//! - Strictly omitted on inner walls and infill structures.
//! - Governed by configurable amplitude (`thickness_mm`) and spatial wavelength (`point_distance_mm`).

extern crate alloc;
use alloc::vec::Vec;

use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent};
use vectra_core::math::sqrt_f64;

/// Configuration parameters for deterministic fuzzy skin generation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FuzzySkinConfig {
    pub enabled: bool,
    pub thickness_mm: f64,
    pub point_distance_mm: f64,
    pub seed: u64,
}

impl Default for FuzzySkinConfig {
    fn default() -> Self {
        Self::new_default()
    }
}

impl FuzzySkinConfig {
    pub const fn new_default() -> Self {
        Self {
            enabled: false,
            thickness_mm: 0.30,      // 0.30 mm maximum displacement
            point_distance_mm: 0.80, // 0.80 mm node spacing along perimeter
            seed: 0x517C_C1B7_2722_0A95,
        }
    }
}

/// Fuzzy skin outer-wall modifier pass.
pub struct FuzzySkinPass {
    pub config: FuzzySkinConfig,
}

impl FuzzySkinPass {
    pub const fn new(config: FuzzySkinConfig) -> Self {
        Self { config }
    }

    /// Evaluates deterministic pseudorandom jitter for a given node using Xorshift64*.
    fn evaluate_jitter(&self, layer_index: u32, seg_idx: usize, sub_idx: usize) -> f64 {
        let mut x = self.config.seed
            ^ ((layer_index as u64) << 32)
            ^ ((seg_idx as u64) << 16)
            ^ (sub_idx as u64);
        if x == 0 {
            x = 0x853c_49e6_748f_ea9b;
        }

        // XorShift64* generator
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        let r = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        let u = ((r >> 32) as u32 as f64) / (u32::MAX as f64); // [0.0, 1.0]

        (u * 2.0 - 1.0) * self.config.thickness_mm
    }

    /// Applies deterministic fuzzy skin jitter to `bead` if applicable.
    /// Returns `true` if jitter was applied.
    pub fn apply_fuzzy_skin_to_bead(
        &self,
        bead: &mut ExtrusionBeadComponent,
        layer_index: u32,
    ) -> bool {
        let empty = crate::ecs_world::UniformBeadStyleTable::default();
        self.apply_fuzzy_skin_to_bead_styled(bead, layer_index, &empty)
    }

    pub fn apply_fuzzy_skin_to_bead_styled(
        &self,
        bead: &mut ExtrusionBeadComponent,
        layer_index: u32,
        styles: &crate::ecs_world::UniformBeadStyleTable,
    ) -> bool {
        // Enforce invariants:
        // 1. Must be enabled.
        // 2. Strictly NO jitter on Layer 0 (protect bed adhesion).
        // 3. Strictly outer walls only ("Perimeter::Outer").
        if !self.config.enabled || layer_index == 0 || bead.role_tag != "Perimeter::Outer" {
            return false;
        }

        let orig_len = bead.vertices.len();
        if orig_len < 3 {
            return false;
        }

        let is_closed = bead.is_closed_loop;
        let n_edges = if is_closed {
            orig_len.saturating_sub(1)
        } else {
            orig_len - 1
        };

        let mut new_vertices = Vec::with_capacity(orig_len * 2);

        for i in 0..n_edges {
            let v0 = bead.vertices.vertex(i, styles);
            let v1 = bead.vertices.vertex(if i + 1 == orig_len { 0 } else { i + 1 }, styles);

            let dx = v1.x - v0.x;
            let dy = v1.y - v0.y;
            let l = sqrt_f64(dx * dx + dy * dy);

            if l < 1e-4 {
                new_vertices.push(v0);
                continue;
            }

            // Outward normal: (-dy/l, dx/l)
            let nx = -dy / l;
            let ny = dx / l;

            // SECURITY (SLC-08): point_distance_mm <= 0 gives inf/negative ->
            // `as usize` saturates to a huge value and the loop below pushes
            // billions of vertices (hang/OOM). Clamp to a sane bound.
            let point_distance_mm = if self.config.point_distance_mm.is_finite()
                && self.config.point_distance_mm > 1e-3
            {
                self.config.point_distance_mm
            } else {
                1.0
            };
            let sub_divisions =
                (((l / point_distance_mm).round_ties_even_or_floor() as usize).max(1)).min(64);
            let ds = 1.0 / (sub_divisions as f64);

            for k in 0..sub_divisions {
                let t = (k as f64) * ds;
                let base_x = v0.x + t * dx;
                let base_y = v0.y + t * dy;

                let jitter = self.evaluate_jitter(layer_index, i, k);

                new_vertices.push(BeadVertex {
                    x: base_x + nx * jitter,
                    y: base_y + ny * jitter,
                    z: v0.z,
                    width_mm: v0.width_mm,
                    height_mm: v0.height_mm,
                });
            }
        }

        if is_closed && !new_vertices.is_empty() {
            let first = new_vertices[0];
            new_vertices.push(first);
        }

        bead.vertices = crate::ecs_world::BeadVertices::Varied(new_vertices);
        true
    }
}

trait FloatFloorHelper {
    fn round_ties_even_or_floor(self) -> f64;
}

impl FloatFloorHelper for f64 {
    #[inline(always)]
    fn round_ties_even_or_floor(self) -> f64 {
        let i = (self + 0.5) as i64;
        i as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn make_outer_bead(layer_z: f64) -> ExtrusionBeadComponent {
        ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 100.0,
                    y: 100.0,
                    z: layer_z,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 120.0,
                    y: 100.0,
                    z: layer_z,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 120.0,
                    y: 120.0,
                    z: layer_z,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 100.0,
                    y: 120.0,
                    z: layer_z,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 100.0,
                    y: 100.0,
                    z: layer_z,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
            ].into(),
            is_closed_loop: true,
            role_tag: "Perimeter::Outer",
        }
    }

    #[test]
    fn test_no_jitter_on_first_layer() {
        let mut bead = make_outer_bead(0.20);
        let orig = bead.clone();

        let mut cfg = FuzzySkinConfig::new_default();
        cfg.enabled = true;
        let pass = FuzzySkinPass::new(cfg);

        let applied = pass.apply_fuzzy_skin_to_bead(&mut bead, 0);
        assert!(!applied);
        assert_eq!(bead, orig, "Layer 0 must not receive jitter");
    }

    #[test]
    fn test_inner_perimeters_are_untouched() {
        let mut bead = make_outer_bead(0.40);
        bead.role_tag = "Perimeter::Inner";
        let orig = bead.clone();

        let mut cfg = FuzzySkinConfig::new_default();
        cfg.enabled = true;
        let pass = FuzzySkinPass::new(cfg);

        let applied = pass.apply_fuzzy_skin_to_bead(&mut bead, 1);
        assert!(!applied);
        assert_eq!(bead, orig, "Inner walls must not receive jitter");
    }

    #[test]
    fn test_deterministic_jitter_on_upper_layer() {
        let mut bead1 = make_outer_bead(0.40);
        let mut bead2 = make_outer_bead(0.40);

        let mut cfg = FuzzySkinConfig::new_default();
        cfg.enabled = true;
        cfg.thickness_mm = 0.30;
        let pass = FuzzySkinPass::new(cfg);

        let applied1 = pass.apply_fuzzy_skin_to_bead(&mut bead1, 1);
        let applied2 = pass.apply_fuzzy_skin_to_bead(&mut bead2, 1);

        assert!(applied1);
        assert!(applied2);
        assert_eq!(
            bead1, bead2,
            "Seeded PRNG must yield bitwise deterministic jitter"
        );

        // Verify bounds
        for v in &bead1.vertices {
            assert!(v.x >= 99.70 - 1e-4 && v.x <= 120.30 + 1e-4);
            assert!(v.y >= 99.70 - 1e-4 && v.y <= 120.30 + 1e-4);
        }
    }

    #[test]
    fn test_default() {
        let c = FuzzySkinConfig::default();
        assert_eq!(c, FuzzySkinConfig::new_default());
        let p = FuzzySkinPass::new(FuzzySkinConfig::default());
        assert_eq!(
            p.config.thickness_mm,
            FuzzySkinConfig::new_default().thickness_mm
        );
    }

    #[test]
    fn test_disabled_config() {
        let mut bead = make_outer_bead(0.40);
        let orig = bead.clone();
        let cfg = FuzzySkinConfig::new_default(); // enabled = false by default
        let pass = FuzzySkinPass::new(cfg);
        let applied = pass.apply_fuzzy_skin_to_bead(&mut bead, 1);
        assert!(!applied);
        assert_eq!(bead, orig);
    }

    #[test]
    fn test_seed_zero_x_branch() {
        // seed = 0 with layer/seg/sub all 0 -> x == 0 -> uses fallback constant
        let mut bead = make_outer_bead(0.40);
        let mut cfg = FuzzySkinConfig::new_default();
        cfg.enabled = true;
        cfg.seed = 0;
        let pass = FuzzySkinPass::new(cfg);
        let applied = pass.apply_fuzzy_skin_to_bead(&mut bead, 1);
        assert!(applied);
    }

    #[test]
    fn test_non_closed_loop_and_zero_length_edge() {
        // Non-closed loop bead (orig_len - 1 branch) with a zero-length edge (l < 1e-4)
        let mut bead = ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 100.0,
                    y: 100.0,
                    z: 0.40,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 100.0,
                    y: 100.0,
                    z: 0.40,
                    width_mm: 0.42,
                    height_mm: 0.20,
                }, // zero-length
                BeadVertex {
                    x: 120.0,
                    y: 100.0,
                    z: 0.40,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
            ].into(),
            is_closed_loop: false,
            role_tag: "Perimeter::Outer",
        };
        let mut cfg = FuzzySkinConfig::new_default();
        cfg.enabled = true;
        let pass = FuzzySkinPass::new(cfg);
        let applied = pass.apply_fuzzy_skin_to_bead(&mut bead, 1);
        assert!(applied);
    }

    #[test]
    fn test_too_few_vertices() {
        let mut bead = ExtrusionBeadComponent {
            vertices: vec![
                BeadVertex {
                    x: 100.0,
                    y: 100.0,
                    z: 0.40,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
                BeadVertex {
                    x: 120.0,
                    y: 100.0,
                    z: 0.40,
                    width_mm: 0.42,
                    height_mm: 0.20,
                },
            ].into(),
            is_closed_loop: true,
            role_tag: "Perimeter::Outer",
        };
        let mut cfg = FuzzySkinConfig::new_default();
        cfg.enabled = true;
        let pass = FuzzySkinPass::new(cfg);
        let applied = pass.apply_fuzzy_skin_to_bead(&mut bead, 1);
        assert!(!applied);
    }
}
