//! First-Layer Adhesion Engine: Skirt, Brim & Multi-Tier Raft (`adhesion.rs`).
//!
//! Provides bed-adhesion primitives strictly adhering to `#![no_std]`:
//! 1. `Skirt`: N concentric loop offsets from the outer boundary of the first layer,
//!    purging the nozzle and verifying level prior to part deposition.
//! 2. `Brim`: N concentric brim loops attached directly to part perimeters,
//!    interfacing harmoniously with `CoolingFinPass` mouse-ears to avoid redundant overlapping extrusion.
//! 3. `Raft`: Multi-tier sacrificial substrate (Base, Interface, Surface layers)
//!    for warp-prone materials, applying a vertical Z-offset and air-gap to the model geometry.

extern crate alloc;
use alloc::vec;
use alloc::vec::Vec;

use crate::cooling_fins::CoolingFinPass;
use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent, PerimeterLoopComponent, SliceWorld};
use crate::mesh_slicer::PolygonContour2D;
use crate::polygon_clipper::offset_polygon_contour;
use vectra_core::math::sqrt_f64;

/// Supported first-layer bed adhesion strategies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdhesionKind {
    None,
    Skirt,
    Brim,
    Raft,
}

/// Configuration settings for the first-layer adhesion pass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AdhesionConfig {
    pub kind: AdhesionKind,
    pub skirt_loops: usize,
    pub skirt_distance_mm: f64,
    pub brim_loops: usize,
    pub raft_margin_mm: f64,
    pub raft_air_gap_mm: f64,
    pub mouse_ear_radius_mm: f64,
}

impl Default for AdhesionConfig {
    fn default() -> Self {
        Self::new_default()
    }
}

impl AdhesionConfig {
    pub const fn new_default() -> Self {
        Self {
            kind: AdhesionKind::None,
            skirt_loops: 2,
            skirt_distance_mm: 4.0,
            brim_loops: 4,
            raft_margin_mm: 5.0,
            raft_air_gap_mm: 0.15,
            mouse_ear_radius_mm: 4.0,
        }
    }
}

/// Multi-strategy bed adhesion pass generator.
pub struct AdhesionPass {
    pub config: AdhesionConfig,
}

impl AdhesionPass {
    pub const fn new(config: AdhesionConfig) -> Self {
        Self { config }
    }

    /// Generates N concentric skirt loops offset outward from each first-layer contour.
    pub fn generate_skirt(
        &self,
        contours: &[PolygonContour2D],
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        let mut beads = Vec::new();
        if self.config.skirt_loops == 0 || contours.is_empty() {
            return beads;
        }

        for contour in contours {
            if contour.vertices.len() < 3 {
                continue;
            }

            for loop_idx in 0..self.config.skirt_loops {
                let offset = self.config.skirt_distance_mm + (loop_idx as f64 + 0.5) * width_mm;
                if let Some(poly) = offset_polygon_contour(contour, offset, 2.0) {
                    let mut vertices: Vec<BeadVertex> = poly
                        .vertices
                        .iter()
                        .map(|p| BeadVertex {
                            x: p[0],
                            y: p[1],
                            z: z_mm,
                            width_mm,
                            height_mm: layer_height_mm,
                        })
                        .collect();
                    if let Some(&first) = vertices.first() {
                        vertices.push(first);
                    }

                    beads.push(ExtrusionBeadComponent {
                        vertices,
                        is_closed_loop: true,
                        role_tag: "Adhesion::Skirt",
                    });
                }
            }
        }

        beads
    }

    /// Finds corner coordinates where `CoolingFinPass` mouse-ears are placed.
    fn collect_mouse_ear_centers(&self, contours: &[PolygonContour2D]) -> Vec<[f64; 2]> {
        let mut centers = Vec::new();
        let cooling = CoolingFinPass::ad5m_default();
        let r = cooling.mouse_ear_radius_mm;
        let neck_dist = r + cooling.mouse_ear_neck_gap_mm;

        for contour in contours {
            let n = contour.vertices.len();
            if n < 3 {
                continue;
            }

            for i in 0..n {
                let p_prev = contour.vertices[(i + n - 1) % n];
                let p_curr = contour.vertices[i];
                let p_next = contour.vertices[(i + 1) % n];

                let e1 = [p_curr[0] - p_prev[0], p_curr[1] - p_prev[1]];
                let e2 = [p_next[0] - p_curr[0], p_next[1] - p_curr[1]];

                let l1 = sqrt_f64(e1[0] * e1[0] + e1[1] * e1[1]);
                let l2 = sqrt_f64(e2[0] * e2[0] + e2[1] * e2[1]);

                if l1 < 1e-4 || l2 < 1e-4 {
                    continue;
                }

                let u1 = [e1[0] / l1, e1[1] / l1];
                let u2 = [e2[0] / l2, e2[1] / l2];

                let cross = u1[0] * u2[1] - u1[1] * u2[0];
                let dot = u1[0] * u2[0] + u1[1] * u2[1];

                if cross > 0.05 && dot < 0.35 {
                    let n1 = [u1[1], -u1[0]];
                    let n2 = [u2[1], -u2[0]];

                    let bx = n1[0] + n2[0];
                    let by = n1[1] + n2[1];
                    let b_len = sqrt_f64(bx * bx + by * by);

                    let (dir_x, dir_y) = if b_len > 1e-4 {
                        (bx / b_len, by / b_len)
                    } else {
                        (n1[0], n1[1])
                    };

                    centers.push([p_curr[0] + dir_x * neck_dist, p_curr[1] + dir_y * neck_dist]);
                }
            }
        }

        centers
    }

    /// Generates N concentric brim loops attached to first-layer perimeters.
    /// Interacts with `CoolingFinPass` mouse-ears to avoid overlapping extrusion.
    pub fn generate_brim(
        &self,
        contours: &[PolygonContour2D],
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        let mut beads = Vec::new();
        if self.config.brim_loops == 0 || contours.is_empty() {
            return beads;
        }

        let mouse_ear_centers = self.collect_mouse_ear_centers(contours);
        let safe_r2 = self.config.mouse_ear_radius_mm * self.config.mouse_ear_radius_mm;

        for contour in contours {
            if contour.vertices.len() < 3 {
                continue;
            }

            for loop_idx in 0..self.config.brim_loops {
                let offset = (loop_idx as f64 + 0.5) * width_mm;
                if let Some(poly) = offset_polygon_contour(contour, offset, 2.0) {
                    let mut vertices = Vec::new();

                    for p in &poly.vertices {
                        let mut pt = *p;
                        // Check if vertex falls inside any mouse-ear circle
                        for c in &mouse_ear_centers {
                            let dx = pt[0] - c[0];
                            let dy = pt[1] - c[1];
                            let d2 = dx * dx + dy * dy;
                            if d2 < safe_r2 {
                                // Deflect outward around mouse ear to avoid redundant overlapping extrusion
                                let d = sqrt_f64(d2);
                                let outward_r = self.config.mouse_ear_radius_mm + offset;
                                if d > 1e-4 {
                                    pt[0] = c[0] + (dx / d) * outward_r;
                                    pt[1] = c[1] + (dy / d) * outward_r;
                                } else {
                                    pt[0] += outward_r;
                                }
                            }
                        }

                        vertices.push(BeadVertex {
                            x: pt[0],
                            y: pt[1],
                            z: z_mm,
                            width_mm,
                            height_mm: layer_height_mm,
                        });
                    }

                    if vertices.len() >= 3 {
                        if let Some(&first) = vertices.first() {
                            vertices.push(first);
                        }
                        beads.push(ExtrusionBeadComponent {
                            vertices,
                            is_closed_loop: true,
                            role_tag: "Adhesion::Brim",
                        });
                    }
                }
            }
        }

        beads
    }

    /// Generates a 3-tier sacrificial raft: Base, Interface, and Surface layers.
    pub fn generate_raft(
        &self,
        contours: &[PolygonContour2D],
        bed_z_mm: f64,
    ) -> (Vec<ExtrusionBeadComponent>, f64) {
        let mut beads = Vec::new();
        if contours.is_empty() {
            return (beads, 0.0);
        }

        // Compute enclosing bounding box
        let mut min_x = f64::MAX;
        let mut max_x = f64::MIN;
        let mut min_y = f64::MAX;
        let mut max_y = f64::MIN;

        for contour in contours {
            for p in &contour.vertices {
                if p[0] < min_x {
                    min_x = p[0];
                }
                if p[0] > max_x {
                    max_x = p[0];
                }
                if p[1] < min_y {
                    min_y = p[1];
                }
                if p[1] > max_y {
                    max_y = p[1];
                }
            }
        }

        let m = self.config.raft_margin_mm;
        min_x -= m;
        max_x += m;
        min_y -= m;
        max_y += m;

        // Tier 1: Base Layer (thick coarse lines along X)
        let base_h = 0.30;
        let base_w = 0.80;
        let base_spacing = 2.50;
        let z_base = bed_z_mm + base_h;

        let mut y = min_y + base_w * 0.5;
        let mut flip = false;
        while y <= max_y {
            let (x0, x1) = if flip { (max_x, min_x) } else { (min_x, max_x) };
            beads.push(ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex {
                        x: x0,
                        y,
                        z: z_base,
                        width_mm: base_w,
                        height_mm: base_h,
                    },
                    BeadVertex {
                        x: x1,
                        y,
                        z: z_base,
                        width_mm: base_w,
                        height_mm: base_h,
                    },
                ],
                is_closed_loop: false,
                role_tag: "Raft::Base",
            });
            y += base_spacing;
            flip = !flip;
        }

        // Tier 2: Interface Layer (intermediate lines along Y at 90 degrees)
        let iface_h = 0.25;
        let iface_w = 0.50;
        let iface_spacing = 1.00;
        let z_iface = z_base + iface_h;

        let mut x = min_x + iface_w * 0.5;
        flip = false;
        while x <= max_x {
            let (y0, y1) = if flip { (max_y, min_y) } else { (min_y, max_y) };
            beads.push(ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex {
                        x,
                        y: y0,
                        z: z_iface,
                        width_mm: iface_w,
                        height_mm: iface_h,
                    },
                    BeadVertex {
                        x,
                        y: y1,
                        z: z_iface,
                        width_mm: iface_w,
                        height_mm: iface_h,
                    },
                ],
                is_closed_loop: false,
                role_tag: "Raft::Interface",
            });
            x += iface_spacing;
            flip = !flip;
        }

        // Tier 3: Surface Layer (dense smooth top surface lines along X)
        let surf_h = 0.20;
        let surf_w = 0.40;
        let surf_spacing = 0.38;
        let z_surf = z_iface + surf_h;

        let mut ys = min_y + surf_w * 0.5;
        flip = false;
        while ys <= max_y {
            let (x0, x1) = if flip { (max_x, min_x) } else { (min_x, max_x) };
            beads.push(ExtrusionBeadComponent {
                vertices: vec![
                    BeadVertex {
                        x: x0,
                        y: ys,
                        z: z_surf,
                        width_mm: surf_w,
                        height_mm: surf_h,
                    },
                    BeadVertex {
                        x: x1,
                        y: ys,
                        z: z_surf,
                        width_mm: surf_w,
                        height_mm: surf_h,
                    },
                ],
                is_closed_loop: false,
                role_tag: "Raft::Surface",
            });
            ys += surf_spacing;
            flip = !flip;
        }

        let total_raft_height_mm = base_h + iface_h + surf_h;
        let model_z_offset_mm = total_raft_height_mm + self.config.raft_air_gap_mm;

        (beads, model_z_offset_mm)
    }

    /// Executes the configured adhesion strategy over `world`.
    /// Returns the number of adhesion beads spawned into `world`.
    pub fn run_pass(
        &self,
        world: &mut SliceWorld,
        contours: &[PolygonContour2D],
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> usize {
        let beads = match self.config.kind {
            AdhesionKind::None => Vec::new(),
            AdhesionKind::Skirt => self.generate_skirt(contours, z_mm, layer_height_mm, width_mm),
            AdhesionKind::Brim => self.generate_brim(contours, z_mm, layer_height_mm, width_mm),
            AdhesionKind::Raft => {
                let (raft_beads, _) = self.generate_raft(contours, 0.0);
                raft_beads
            }
        };

        let count = beads.len();
        for (idx, bead) in beads.into_iter().enumerate() {
            let meta = PerimeterLoopComponent {
                island_id: 90_000 + idx as u32,
                layer_index: 0,
                concentric_ring_index: 255,
                has_upper_neighbor: false,
                has_lower_neighbor: false,
            };
            world.spawn_perimeter(meta, bead);
        }

        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vectra_core::math::abs_f64;

    fn make_test_square() -> PolygonContour2D {
        PolygonContour2D {
            vertices: vec![
                [100.0, 100.0],
                [120.0, 100.0],
                [120.0, 120.0],
                [100.0, 120.0],
            ],
            signed_area_mm2: 400.0,
        }
    }

    #[test]
    fn test_skirt_generation() {
        let square = make_test_square();
        let mut cfg = AdhesionConfig::new_default();
        cfg.kind = AdhesionKind::Skirt;
        cfg.skirt_loops = 3;
        cfg.skirt_distance_mm = 5.0;

        let pass = AdhesionPass::new(cfg);
        let skirt = pass.generate_skirt(&[square], 0.20, 0.20, 0.45);

        assert_eq!(skirt.len(), 3);
        for bead in &skirt {
            assert_eq!(bead.role_tag, "Adhesion::Skirt");
            assert!(bead.is_closed_loop);
            assert!(bead.vertices.len() >= 4);
        }
    }

    #[test]
    fn test_brim_generation_with_mouse_ear_interaction() {
        let square = make_test_square();
        let mut cfg = AdhesionConfig::new_default();
        cfg.kind = AdhesionKind::Brim;
        cfg.brim_loops = 3;
        cfg.mouse_ear_radius_mm = 4.0;

        let pass = AdhesionPass::new(cfg);
        let brim = pass.generate_brim(&[square], 0.20, 0.20, 0.45);

        assert!(!brim.is_empty());
        for bead in &brim {
            assert_eq!(bead.role_tag, "Adhesion::Brim");
            assert!(bead.is_closed_loop);
        }
    }

    #[test]
    fn test_raft_generation_and_z_offset() {
        let square = make_test_square();
        let mut cfg = AdhesionConfig::new_default();
        cfg.kind = AdhesionKind::Raft;
        cfg.raft_margin_mm = 5.0;
        cfg.raft_air_gap_mm = 0.15;

        let pass = AdhesionPass::new(cfg);
        let (raft_beads, model_offset) = pass.generate_raft(&[square], 0.0);

        assert!(!raft_beads.is_empty());
        let has_base = raft_beads.iter().any(|b| b.role_tag == "Raft::Base");
        let has_iface = raft_beads.iter().any(|b| b.role_tag == "Raft::Interface");
        let has_surf = raft_beads.iter().any(|b| b.role_tag == "Raft::Surface");

        assert!(has_base);
        assert!(has_iface);
        assert!(has_surf);

        // base (0.30) + interface (0.25) + surface (0.20) + gap (0.15) = 0.90 mm
        let diff = abs_f64(model_offset - 0.90);
        assert!(diff < 1e-4);
    }
}
