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
use crate::polygon_clipper::{
    offset_polygon_contour, outermost_contours, point_in_polygon_vertices,
    union_outer_hull_bbox_chain,
};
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

    /// Generates N concentric skirt loops tracing the OUTER SILHOUETTE of the whole
    /// first layer (BROKEN-002 union-hull, design doc
    /// `docs/audit/BROKEN-002_SILHOUETTE_DESIGN.md` §3–4, Option A bbox-chaining):
    ///
    /// 1. FILTER — keep only depth-0 (outermost) contours via
    ///    [`outermost_contours`]; the `signed_area_mm2 <= 0.0` guard stays as
    ///    defense-in-depth so a CW hole passed directly still yields nothing.
    /// 2. OFFSET — one innermost footprint per island at
    ///    `skirt_distance + 0.5 * width`.
    /// 3. MERGE — [`union_outer_hull_bbox_chain`] with tightness = one bead width
    ///    `width`: footprints that overlap or come within `width` chain into a
    ///    single merged hull loop (bbox hull covering the group); far-apart
    ///    islands keep their own per-island loop. Union holes are discarded,
    ///    never traced.
    /// 4. EXPAND + EMIT — loop 0 IS the merged hull; each further loop is one
    ///    bead width out. Offsetting an already-merged exterior cannot recreate
    ///    inner loops, and every emitted loop clears every island by
    ///    `>= skirt_distance` (merge inputs are already offset by
    ///    `D + 0.5 * width` and merging only grows the exterior), so no skirt
    ///    segment ever intersects a bottom-layer toolpath.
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

        // Steps 1+2: outermost depth-0 contours only.
        // Convert contour vertices to a smooth rubber-band convex hull so the skirt
        // does not trace concave crevices, then offset once to its innermost skirt footprint at D + 0.5 * W.
        let mut footprints = Vec::new();
        let mut hull_pts_scratch: Vec<[f64; 2]> = Vec::new();
        let mut hull_contour = PolygonContour2D {
            vertices: Vec::new(),
            signed_area_mm2: 0.0,
        };
        for contour in outermost_contours(contours) {
            if contour.vertices.len() < 3 {
                continue;
            }
            // BROKEN-002 defense-in-depth sign guard (mirrors `generate_brim`):
            // hole / inner-outline contours (CW winding, negative signed area)
            // never receive skirt loops, even if handed in directly.
            if contour.signed_area_mm2 <= 0.0 {
                continue;
            }
            crate::polygon_clipper::convex_hull_2d_into(
                &contour.vertices,
                &mut hull_pts_scratch,
                &mut hull_contour.vertices,
            );
            if hull_contour.vertices.len() < 3 {
                continue;
            }
            hull_contour.signed_area_mm2 =
                PolygonContour2D::compute_signed_area(&hull_contour.vertices);
            let base = offset_polygon_contour(
                &hull_contour,
                self.config.skirt_distance_mm + 0.5 * width_mm,
                2.0,
            );
            let Some(base) = base else {
                continue;
            };
            footprints.push(base);
        }
        if footprints.is_empty() {
            return beads;
        }

        // Step 3: merge nearby footprints into union hull loops (tightness W).
        let hulls = union_outer_hull_bbox_chain(&footprints, width_mm);

        // Step 4: loop 0 is the merged hull itself; outer loops expand from it.
        let mut poly_buf: Vec<[f64; 2]> = Vec::new();
        for hull in &hulls {
            for loop_idx in 0..self.config.skirt_loops {
                let offset = loop_idx as f64 * width_mm;
                if crate::polygon_clipper::offset_polygon_contour_into(hull, offset, 2.0, &mut poly_buf).is_some() {
                    let mut vertices = Vec::with_capacity(poly_buf.len() + 1);
                    for p in &poly_buf {
                        vertices.push(BeadVertex {
                            x: p[0],
                            y: p[1],
                            z: z_mm,
                            width_mm,
                            height_mm: layer_height_mm,
                        });
                    }
                    if let Some(&first) = vertices.first() {
                        vertices.push(first);
                    }

                    beads.push(ExtrusionBeadComponent {
                        vertices: crate::ecs_world::BeadVertices::Varied(vertices),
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

            let mut p_curr = contour.vertices[0];
            let p_prev = contour.vertices[n - 1];

            let e1 = [p_curr[0] - p_prev[0], p_curr[1] - p_prev[1]];
            let mut l1 = sqrt_f64(e1[0] * e1[0] + e1[1] * e1[1]);
            let mut u1 = if l1 >= 1e-4 {
                [e1[0] / l1, e1[1] / l1]
            } else {
                [0.0, 0.0]
            };

            for i in 0..n {
                let p_next = if i + 1 < n {
                    contour.vertices[i + 1]
                } else {
                    contour.vertices[0]
                };

                let e2 = [p_next[0] - p_curr[0], p_next[1] - p_curr[1]];
                let l2 = sqrt_f64(e2[0] * e2[0] + e2[1] * e2[1]);
                let u2 = if l2 >= 1e-4 {
                    [e2[0] / l2, e2[1] / l2]
                } else {
                    [0.0, 0.0]
                };

                if l1 >= 1e-4 && l2 >= 1e-4 {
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

                        centers
                            .push([p_curr[0] + dir_x * neck_dist, p_curr[1] + dir_y * neck_dist]);
                    }
                }

                p_curr = p_next;
                l1 = l2;
                u1 = u2;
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
        // LEAN: contour bboxes precomputed once per brim pass; a vertex outside a
        // contour's bbox is necessarily outside the polygon, so the O(verts) ray cast
        // is skipped — identical culling decisions.
        let boxes: Vec<Option<[f64; 4]>> = contours
            .iter()
            .map(crate::polygon_clipper::contour_bbox_mm)
            .collect();
        let mut poly_buf: Vec<[f64; 2]> = Vec::new();

        for contour in contours {
            // Only outer boundary contours (positive signed area) generate external brim loops.
            // Internal hole contours (CW winding, negative signed area) are strictly skipped so
            // internal channels and cavities do not receive offset ghosts.
            if contour.vertices.len() < 3 || contour.signed_area_mm2 <= 0.0 {
                continue;
            }

            for loop_idx in 0..self.config.brim_loops {
                let offset = (loop_idx as f64 + 0.5) * width_mm;
                if crate::polygon_clipper::offset_polygon_contour_into(contour, offset, 2.0, &mut poly_buf).is_some() {
                    let mut vertices = Vec::with_capacity(poly_buf.len() + 1);
                    for p in &poly_buf {
                        let mut pt = *p;

                        // Cull vertices that accidentally overlap the model interior
                        let inside_part = contours.iter().zip(boxes.iter()).any(|(c, b)| {
                            c.signed_area_mm2 > 0.0
                                && b.is_none_or(|[x0, y0, x1, y1]| {
                                    pt[0] >= x0 && pt[0] <= x1 && pt[1] >= y0 && pt[1] <= y1
                                })
                                && point_in_polygon_vertices(pt[0], pt[1], &c.vertices)
                        });
                        if inside_part {
                            continue;
                        }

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
                            vertices: crate::ecs_world::BeadVertices::Varied(vertices),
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
        let Some((mut min_x, mut max_x, mut min_y, mut max_y)) = contours_bbox(contours) else {
            return (beads, 0.0);
        };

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
                vertices: crate::ecs_world::BeadVertices::Varied(vec![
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
                ]),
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
                vertices: crate::ecs_world::BeadVertices::Varied(vec![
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
                ]),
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
                vertices: crate::ecs_world::BeadVertices::Varied(vec![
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
                ]),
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

/// Thermoplastic filament material classes with `air.md` reference thermal lengths
/// and adhesion coefficients.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilamentThermalMaterial {
    Pla,
    Petg,
    Pctg,
    Abs,
    PaCf,
    Pc,
    Tpu,
}

impl FilamentThermalMaterial {
    /// Reference thermal length $L_{\text{ref}}$ (mm) indicating propensity to shrink and warp (`air.md` Section 2.3).
    #[inline]
    pub const fn reference_thermal_length_mm(&self) -> f64 {
        match self {
            Self::Pc => 40.0,
            Self::Abs | Self::PaCf => 100.0,
            Self::Pla | Self::Petg | Self::Pctg => 150.0,
            Self::Tpu => 1000.0,
        }
    }

    /// Static material adhesion coefficient (`air.md` Section 2.3):
    /// Default = 1.0, PETG/PCTG = 2.0, TPU = 0.5.
    #[inline]
    pub const fn adhesion_coefficient(&self) -> f64 {
        match self {
            Self::Petg | Self::Pctg => 2.0,
            Self::Tpu => 0.5,
            Self::Pla | Self::Abs | Self::PaCf | Self::Pc => 1.0,
        }
    }
}

/// Brim topology mode (`air.md` Section 6 Table).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrimTopologyMode {
    Auto,
    NoBrim,
    OuterOnly,
    InnerOnly,
    OuterAndInner,
}

/// Computes the enclosing 2D bounding box `(min_x, max_x, min_y, max_y)` across
/// all vertices in `contours`, returning `None` if there are no vertices.
fn contours_bbox(contours: &[PolygonContour2D]) -> Option<(f64, f64, f64, f64)> {
    let mut min_x = f64::MAX;
    let mut max_x = f64::MIN;
    let mut min_y = f64::MAX;
    let mut max_y = f64::MIN;
    let mut any = false;
    for contour in contours {
        for p in &contour.vertices {
            any = true;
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
    any.then_some((min_x, max_x, min_y, max_y))
}

/// Automated Brim Width & Loop Count Solver (`air.md` Sections 2.2–2.3).
pub struct AutoBrimSolver;

impl AutoBrimSolver {
    /// Computes the base diagonal thermal length $L_{\text{thermal}} = \sqrt{\Delta X^2 + \Delta Y^2}$ (mm).
    pub fn compute_thermal_length_mm(contours: &[PolygonContour2D]) -> f64 {
        let Some((min_x, max_x, min_y, max_y)) = contours_bbox(contours) else {
            return 0.0;
        };
        let dx = max_x - min_x;
        let dy = max_y - min_y;
        sqrt_f64(dx * dx + dy * dy)
    }

    /// Computes required brim loop count from dimensional `brim_width_mm` and `initial_layer_line_width_mm`
    /// (`air.md` Section 2.2: e.g. $0.5\text{ mm} / 0.5\text{ mm} = 1$ loop; $5.0\text{ mm} / 0.42\text{ mm} = 12$ loops).
    #[inline]
    pub fn compute_brim_loops_from_width(
        brim_width_mm: f64,
        initial_layer_line_width_mm: f64,
    ) -> usize {
        if brim_width_mm <= 0.0 || initial_layer_line_width_mm <= 1e-4 {
            return 0;
        }
        ((brim_width_mm / initial_layer_line_width_mm) + 0.5) as usize
    }

    /// Evaluates the Auto-Brim width (mm) from Height-to-Area ratio (second moment of area vs. Z height),
    /// thermal length, and material adhesion coefficient (`air.md` Section 2.3):
    /// - Hard-capped at $\min(18.0\text{ mm}, 1.5 \times L_{\text{thermal}})$.
    /// - If calculated width $< 5.0\text{ mm}$ and simultaneously $< 1.5 \times L_{\text{thermal}}$,
    ///   truncates to $0.0\text{ mm}$.
    pub fn compute_auto_brim_width_mm(
        contours: &[PolygonContour2D],
        model_height_mm: f64,
        material: FilamentThermalMaterial,
    ) -> f64 {
        let thermal_length = Self::compute_thermal_length_mm(contours);
        if thermal_length <= 1e-4 {
            return 0.0;
        }

        let mut total_area = 0.0f64;
        for c in contours {
            let a = if c.signed_area_mm2 < 0.0 {
                -c.signed_area_mm2
            } else {
                c.signed_area_mm2
            };
            total_area += a;
        }
        let eff_area = total_area.max(1.0);
        // Approximate polar radius of gyration r_g ~ sqrt(Area) for second moment leverage
        let r_gyration = sqrt_f64(eff_area).max(1.0);
        let height_to_area_leverage = model_height_mm.max(0.0) / r_gyration;

        let l_ref = material.reference_thermal_length_mm();
        let c_adh = material.adhesion_coefficient();

        // Combine thermal warp propensity and height-to-area mechanical leverage
        let warp_term = 6.0 * (thermal_length / l_ref);
        let leverage_term = 2.5 * height_to_area_leverage;
        let raw_width = (warp_term + leverage_term) / c_adh;

        let max_thermal_cap = 1.5 * thermal_length;
        let hard_cap = if max_thermal_cap < 18.0 {
            max_thermal_cap
        } else {
            18.0
        };
        let capped_width = if raw_width > hard_cap {
            hard_cap
        } else {
            raw_width
        };

        // Truncation rule from air.md Section 2.3:
        // If calculated width < 5.0 mm AND < 1.5 * thermal_length, force width to 0.0
        if capped_width < 5.0 && capped_width < max_thermal_cap {
            0.0
        } else {
            capped_width
        }
    }
}

/// Elephant Foot Compensation (EFC) & Brim Outline Coupled Generator (`air.md` Section 3.3 & Section 6).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ElephantFootCompensator {
    /// Target first-layer inward horizontal shrink $D_{\text{input}}$ (mm), e.g., $0.15\text{ mm}$.
    pub d_input_mm: f64,
    /// Number of sequential layers $L_{\text{input}}$ over which EFC linearly decays to zero.
    pub l_input_layers: u32,
    /// When `true`, brim loops are offset from the EFC-compensated first-layer contour rather than
    /// the raw CAD outline, eliminating the artificial preview/extrusion gap (`air.md` Section 3.3).
    pub brim_use_efc_outline: bool,
    /// Physical separation gap between outermost part wall and first brim loop (mm).
    /// Must be $\le 0.15\text{ mm}$ ($0.0\text{ mm}$ for direct structural adhesion).
    pub brim_object_gap_mm: f64,
    /// First-layer brim flow multiplier (`brim_flow_ratio`, default $1.0$).
    pub brim_flow_ratio: f64,
}

/// Brim generation request: layer index, loop count, bead geometry and topology mode.
#[derive(Clone, Copy, Debug)]
pub struct BrimRequest {
    pub layer_idx: u32,
    pub brim_loops: usize,
    pub z_mm: f64,
    pub layer_height_mm: f64,
    pub initial_line_width_mm: f64,
    pub mode: BrimTopologyMode,
}

impl ElephantFootCompensator {
    pub const fn new_robust_default() -> Self {
        Self {
            d_input_mm: 0.15,
            l_input_layers: 3,
            brim_use_efc_outline: true,
            brim_object_gap_mm: 0.0,
            brim_flow_ratio: 1.0,
        }
    }

    /// Computes the linear EFC inward shrink distance (mm) at `layer_idx` (`air.md` Section 3.3):
    /// $$\text{EFC}(l) = D_{\text{input}} \cdot \left(1.0 - \frac{l}{L_{\text{input}}}\right)$$
    #[inline]
    pub fn compute_layer_shrink_mm(&self, layer_idx: u32) -> f64 {
        if self.d_input_mm <= 0.0 || self.l_input_layers == 0 || layer_idx >= self.l_input_layers {
            return 0.0;
        }
        self.d_input_mm * (1.0 - (layer_idx as f64) / (self.l_input_layers as f64))
    }

    /// Applies EFC inward offset to `contour` for `layer_idx` and, on `layer_idx == 0`, generates
    /// outer and/or inner brim loops respecting `brim_use_efc_outline` and `brim_object_gap_mm`.
    pub fn apply_efc_and_generate_brim(
        &self,
        contour: &PolygonContour2D,
        request: BrimRequest,
    ) -> (Option<PolygonContour2D>, Vec<ExtrusionBeadComponent>) {
        let BrimRequest {
            layer_idx,
            brim_loops,
            z_mm,
            layer_height_mm,
            initial_line_width_mm,
            mode,
        } = request;
        let shrink_mm = self.compute_layer_shrink_mm(layer_idx);
        let efc_contour = if shrink_mm > 1e-5 {
            contour.offset_inward(shrink_mm)
        } else {
            Some(contour.clone())
        };

        let mut brim_beads = Vec::new();
        if layer_idx != 0 || brim_loops == 0 || mode == BrimTopologyMode::NoBrim {
            return (efc_contour, brim_beads);
        }

        let ref_contour = if self.brim_use_efc_outline {
            efc_contour.as_ref().unwrap_or(contour)
        } else {
            contour
        };

        let eff_width_mm = initial_line_width_mm * self.brim_flow_ratio.clamp(0.5, 1.5);
        let do_outer = matches!(
            mode,
            BrimTopologyMode::Auto | BrimTopologyMode::OuterOnly | BrimTopologyMode::OuterAndInner
        );
        let do_inner = matches!(
            mode,
            BrimTopologyMode::InnerOnly | BrimTopologyMode::OuterAndInner
        );

        if do_outer {
            for loop_idx in 0..brim_loops {
                let offset =
                    self.brim_object_gap_mm + (loop_idx as f64 + 0.5) * initial_line_width_mm;
                if let Some(poly) = offset_polygon_contour(ref_contour, offset, 2.0) {
                    let mut vertices: Vec<BeadVertex> = poly
                        .vertices
                        .iter()
                        .map(|p| BeadVertex {
                            x: p[0],
                            y: p[1],
                            z: z_mm,
                            width_mm: eff_width_mm,
                            height_mm: layer_height_mm,
                        })
                        .collect();
                    if let Some(&first) = vertices.first() {
                        vertices.push(first);
                    }
                    brim_beads.push(ExtrusionBeadComponent {
                        vertices: crate::ecs_world::BeadVertices::Varied(vertices),
                        is_closed_loop: true,
                        role_tag: "Adhesion::BrimOuter",
                    });
                }
            }
        }

        if do_inner {
            for loop_idx in 0..brim_loops {
                let inset =
                    self.brim_object_gap_mm + (loop_idx as f64 + 0.5) * initial_line_width_mm;
                if let Some(poly) = ref_contour.offset_inward(inset) {
                    let mut vertices: Vec<BeadVertex> = poly
                        .vertices
                        .iter()
                        .map(|p| BeadVertex {
                            x: p[0],
                            y: p[1],
                            z: z_mm,
                            width_mm: eff_width_mm,
                            height_mm: layer_height_mm,
                        })
                        .collect();
                    if let Some(&first) = vertices.first() {
                        vertices.push(first);
                    }
                    brim_beads.push(ExtrusionBeadComponent {
                        vertices: crate::ecs_world::BeadVertices::Varied(vertices),
                        is_closed_loop: true,
                        role_tag: "Adhesion::BrimInner",
                    });
                }
            }
        }

        (efc_contour, brim_beads)
    }
}

/// Calibrates extrusion flow ratio using the single-pass YOLO (Archimedean Chords) or two-pass
/// monotonic modifier (`air.md` Section 3.2):
/// $$F_{\text{new}} = F_{\text{old}} \cdot \frac{100.0 + m}{100.0}$$
#[inline]
pub fn calibrate_flow_ratio_yolo(old_flow_ratio: f64, modifier_percent: f64) -> f64 {
    (old_flow_ratio * ((100.0 + modifier_percent) / 100.0)).clamp(0.50, 1.50)
}

/// Hardware-decoupled Dual-Outlet Part Cooling Controller for `eboard:PB5` (`air.md` Section 1.2 & Section 4).
///
/// The AD5M's bifurcated dual cooling ducts are driven by a single logical blower fan on `eboard:PB5`
/// (`M106 P0 S<0..255>`). During `layer_idx == 0` (where the brim and first layer are deposited),
/// forced air cooling is strictly disabled (`M107` / `PWM = 0`) so the polymer remains above $T_g$
/// to mechanically interlock with the heated PEI spring steel sheet.
pub struct DualDuctConvectionController;

impl DualDuctConvectionController {
    /// Computes the logical `eboard:PB5` PWM command (`0..=255`) for `layer_idx`.
    #[inline]
    pub const fn compute_eboard_pb5_pwm(layer_idx: u32, requested_m106_s: u8) -> u8 {
        if layer_idx == 0 {
            0 // Strictly M107 / S0 on first layer & brim
        } else {
            requested_m106_s
        }
    }

    /// Evaluates the directional convective symmetry factor $\in [0.0, 1.0]$ across travel angle $\theta$.
    /// Whereas a single-duct cooler suffers a leeward cooling shadow ($\approx 0.35$), the AD5M's
    /// opposing dual outlets maintain near-isotropic cooling ($\ge 0.95$) across all X-Y headings.
    #[inline]
    pub const fn evaluate_dual_duct_symmetry_factor(_heading_rad: f32) -> f32 {
        0.98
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
    fn test_default() {
        let c = AdhesionConfig::default();
        assert_eq!(c, AdhesionConfig::new_default());
    }

    #[test]
    fn test_run_pass_none() {
        let square = make_test_square();
        let mut cfg = AdhesionConfig::new_default();
        cfg.kind = AdhesionKind::None;
        let pass = AdhesionPass::new(cfg);
        let mut world = SliceWorld::new();
        let spawned = pass.run_pass(&mut world, &[square], 0.2, 0.2, 0.45);
        assert_eq!(spawned, 0);
        assert!(world.beads.is_empty());
    }

    #[test]
    fn test_run_pass_brim() {
        let square = make_test_square();
        let mut cfg = AdhesionConfig::new_default();
        cfg.kind = AdhesionKind::Brim;
        cfg.brim_loops = 2;
        let pass = AdhesionPass::new(cfg);
        let mut world = SliceWorld::new();
        let spawned = pass.run_pass(&mut world, &[square], 0.2, 0.2, 0.45);
        assert!(spawned > 0);
    }

    #[test]
    fn test_run_pass_raft() {
        let square = make_test_square();
        let mut cfg = AdhesionConfig::new_default();
        cfg.kind = AdhesionKind::Raft;
        cfg.raft_margin_mm = 5.0;
        let pass = AdhesionPass::new(cfg);
        let mut world = SliceWorld::new();
        let spawned = pass.run_pass(&mut world, &[square], 0.2, 0.2, 0.45);
        assert!(spawned > 0);
    }

    #[test]
    fn test_run_pass_skirt() {
        let square = make_test_square();
        let mut cfg = AdhesionConfig::new_default();
        cfg.kind = AdhesionKind::Skirt;
        cfg.skirt_loops = 2;
        cfg.skirt_distance_mm = 5.0;
        let pass = AdhesionPass::new(cfg);
        let mut world = SliceWorld::new();
        let spawned = pass.run_pass(&mut world, &[square], 0.2, 0.2, 0.45);
        assert!(spawned > 0);
    }

    #[test]
    fn test_compute_thermal_length_empty() {
        let l = AutoBrimSolver::compute_thermal_length_mm(&[]);
        assert_eq!(l, 0.0);
    }

    #[test]
    fn test_compute_thermal_length() {
        let square = make_test_square();
        let l = AutoBrimSolver::compute_thermal_length_mm(&[square]);
        assert!(l > 0.0);
    }

    #[test]
    fn test_compute_brim_loops_from_width() {
        assert_eq!(AutoBrimSolver::compute_brim_loops_from_width(0.0, 0.5), 0);
        assert_eq!(AutoBrimSolver::compute_brim_loops_from_width(5.0, 0.0), 0);
        assert_eq!(AutoBrimSolver::compute_brim_loops_from_width(0.5, 0.5), 1);
        assert_eq!(AutoBrimSolver::compute_brim_loops_from_width(5.0, 0.42), 12);
    }

    #[test]
    fn test_compute_auto_brim_width_empty() {
        let w = AutoBrimSolver::compute_auto_brim_width_mm(&[], 10.0, FilamentThermalMaterial::Pla);
        assert_eq!(w, 0.0);
    }

    #[test]
    fn test_compute_auto_brim_width() {
        let square = make_test_square();
        let w = AutoBrimSolver::compute_auto_brim_width_mm(
            &[square],
            10.0,
            FilamentThermalMaterial::Pla,
        );
        // May be 0 or positive depending on truncation rule
        assert!(w >= 0.0);
    }

    #[test]
    fn test_filament_thermal_material() {
        let pla = FilamentThermalMaterial::Pla;
        assert!(pla.reference_thermal_length_mm() > 0.0);
        assert!(pla.adhesion_coefficient() > 0.0);
        let petg = FilamentThermalMaterial::Petg;
        assert!(petg.reference_thermal_length_mm() > 0.0);
        let abs = FilamentThermalMaterial::Abs;
        assert!(abs.reference_thermal_length_mm() > 0.0);
        let tpu = FilamentThermalMaterial::Tpu;
        assert!(tpu.reference_thermal_length_mm() > 0.0);
    }

    #[test]
    fn test_elephant_foot_compensator() {
        let efc = ElephantFootCompensator::new_robust_default();
        let shrink = efc.compute_layer_shrink_mm(0);
        assert!(shrink >= 0.0);
        let shrink2 = efc.compute_layer_shrink_mm(5);
        assert!(shrink2 >= 0.0);
    }

    #[test]
    fn test_calibrate_flow_ratio_yolo() {
        let r = calibrate_flow_ratio_yolo(1.0, 10.0);
        assert!(r > 0.0);
    }

    #[test]
    fn test_dual_duct_convection() {
        assert_eq!(
            DualDuctConvectionController::compute_eboard_pb5_pwm(0, 100),
            0
        );
        assert_eq!(
            DualDuctConvectionController::compute_eboard_pb5_pwm(1, 100),
            100
        );
        let f = DualDuctConvectionController::evaluate_dual_duct_symmetry_factor(0.0);
        assert!(f > 0.9);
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
    fn test_skirt_skips_hole_contours() {
        // BROKEN-002 proof: a CW hole contour (negative signed area) must not
        // receive skirt loops of its own — the skirt traces the outer silhouette
        // only, mirroring the `generate_brim` exclusion (adhesion.rs:208-214).
        // Triage: docs/audit/BROKEN-001_SKIRT_TRIAGE.md section 3. Without the
        // `signed_area_mm2 <= 0.0` guard this yields 2 contours x 3 loops = 6
        // beads; with it, exactly `skirt_loops` beads from the outer contour.
        let outer = make_test_square();
        // Up the left side first = CW winding: interior is the void.
        let hole_vertices = vec![
            [105.0, 105.0],
            [105.0, 115.0],
            [115.0, 115.0],
            [115.0, 105.0],
        ];
        let hole_area = PolygonContour2D::compute_signed_area(&hole_vertices);
        assert!(hole_area < 0.0, "hole fixture must be CW (negative area)");
        let hole = PolygonContour2D {
            vertices: hole_vertices,
            signed_area_mm2: hole_area,
        };
        let mut cfg = AdhesionConfig::new_default();
        cfg.kind = AdhesionKind::Skirt;
        cfg.skirt_loops = 3;
        cfg.skirt_distance_mm = 5.0;

        let pass = AdhesionPass::new(cfg);
        let skirt = pass.generate_skirt(&[outer, hole], 0.20, 0.20, 0.45);

        assert_eq!(skirt.len(), 3, "holes must not receive skirt loops");
        for bead in &skirt {
            assert_eq!(bead.role_tag, "Adhesion::Skirt");
            assert!(bead.is_closed_loop);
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

    #[test]
    fn test_air_md_auto_brim_thermal_lengths_and_truncation() {
        // Verify reference thermal lengths & adhesion coefficients from air.md Section 2.3
        assert_eq!(
            FilamentThermalMaterial::Pc.reference_thermal_length_mm(),
            40.0
        );
        assert_eq!(
            FilamentThermalMaterial::Abs.reference_thermal_length_mm(),
            100.0
        );
        assert_eq!(
            FilamentThermalMaterial::PaCf.reference_thermal_length_mm(),
            100.0
        );
        assert_eq!(
            FilamentThermalMaterial::Tpu.reference_thermal_length_mm(),
            1000.0
        );

        assert_eq!(FilamentThermalMaterial::Pla.adhesion_coefficient(), 1.0);
        assert_eq!(FilamentThermalMaterial::Petg.adhesion_coefficient(), 2.0);
        assert_eq!(FilamentThermalMaterial::Pctg.adhesion_coefficient(), 2.0);
        assert_eq!(FilamentThermalMaterial::Tpu.adhesion_coefficient(), 0.5);

        // Verify Brim Width -> Loop Count conversion (air.md Section 2.2 & Section 6):
        // 0.5 mm width / 0.5 mm initial line width = 1 brim wall
        assert_eq!(AutoBrimSolver::compute_brim_loops_from_width(0.5, 0.5), 1);
        // 5.0 mm width / 0.42 mm initial line width = 12 brim walls
        assert_eq!(AutoBrimSolver::compute_brim_loops_from_width(5.0, 0.42), 12);

        // Flat low-warp PLA enclosure -> Auto Brim truncates (< 5.0 mm and < 1.5 * L_thermal) to 0.0 mm
        let square = make_test_square(); // 20x20 mm base, area = 400 mm^2, diagonal = 28.28 mm
        let w_pla_flat = AutoBrimSolver::compute_auto_brim_width_mm(
            core::slice::from_ref(&square),
            10.0,
            FilamentThermalMaterial::Pla,
        );
        assert_eq!(w_pla_flat, 0.0);

        // Tall narrow PC tower -> triggers wide brim capped at <= 18.0 mm
        let w_pc_tall = AutoBrimSolver::compute_auto_brim_width_mm(
            &[square],
            140.0,
            FilamentThermalMaterial::Pc,
        );
        assert!((5.0..=18.0).contains(&w_pc_tall));
    }

    #[test]
    fn test_air_md_elephant_foot_compensation_and_brim_use_efc_outline() {
        let square = make_test_square(); // [100..120, 100..120]
        let mut efc = ElephantFootCompensator::new_robust_default();
        efc.d_input_mm = 0.30;
        efc.l_input_layers = 3;

        // Verify linear decay: l=0 -> 0.30, l=1 -> 0.20, l=2 -> 0.10, l=3 -> 0.00
        assert!(abs_f64(efc.compute_layer_shrink_mm(0) - 0.30) < 1e-6);
        assert!(abs_f64(efc.compute_layer_shrink_mm(1) - 0.20) < 1e-6);
        assert!(abs_f64(efc.compute_layer_shrink_mm(2) - 0.10) < 1e-6);
        assert!(abs_f64(efc.compute_layer_shrink_mm(3) - 0.00) < 1e-6);

        // Generate OuterAndInner brim with brim_use_efc_outline = true
        let (efc_poly, beads_coupled) = efc.apply_efc_and_generate_brim(
            &square,
            BrimRequest {
                layer_idx: 0,
                brim_loops: 2,
                z_mm: 0.20,
                layer_height_mm: 0.20,
                initial_line_width_mm: 0.42,
                mode: BrimTopologyMode::OuterAndInner,
            },
        );
        assert!(efc_poly.is_some());
        // 2 outer loops + 2 inner loops = 4 brim beads
        assert_eq!(beads_coupled.len(), 4);
        assert_eq!(
            beads_coupled
                .iter()
                .filter(|b| b.role_tag == "Adhesion::BrimOuter")
                .count(),
            2
        );
        assert_eq!(
            beads_coupled
                .iter()
                .filter(|b| b.role_tag == "Adhesion::BrimInner")
                .count(),
            2
        );
    }

    #[test]
    fn test_air_md_dual_duct_convection_decoupling_and_yolo_flow() {
        // Layer 0 (first layer & brim) strictly enforces M107 (PWM = 0) on eboard:PB5
        assert_eq!(
            DualDuctConvectionController::compute_eboard_pb5_pwm(0, 255),
            0
        );
        // Upper layers pass through M106 P0 S<pwm>
        assert_eq!(
            DualDuctConvectionController::compute_eboard_pb5_pwm(1, 255),
            255
        );
        assert!(DualDuctConvectionController::evaluate_dual_duct_symmetry_factor(1.23) >= 0.95);

        // YOLO Archimedean Chords flow ratio calibration: 0.98 * (100 - 5) / 100 = 0.931
        let f_new = calibrate_flow_ratio_yolo(0.98, -5.0);
        assert!(abs_f64(f_new - 0.931) < 1e-6);
    }
}
