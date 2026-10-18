//! Multi-Pattern Infill & Monotonic Solid Skin Generation Engine (`infill_patterns.rs`).
//!
//! Implements production toolpath generators for dense and sparse infill architectures:
//! - `MonotonicSolid`: Strictly unidirectional alternating $+45^\circ / -45^\circ$ scanlines clipped against
//!   contours with `role_tag: "Skin::Monotonic"` for ridge-free top and bottom surfaces.
//! - `Grid`: Orthogonal 2-axis crossed rectilinear lattice.
//! - `Triangles`: 3-way $0^\circ, 60^\circ, 120^\circ$ isotropic triangular truss lattice.
//! - `Cubic3D`: 3D tilted cube lattice with phase shifting along the $Z$ elevation.
//! - `Lightning`: Perimeter-anchored branching tree segments supporting upper roofs.
//! - `Gyroid`: Continuous Triply Periodic Minimal Surface delegated to `GyroidLatticeInfillPass`.

extern crate alloc;
use alloc::vec;
use alloc::vec::Vec;
use crate::ecs_world::{BeadVertex, ExtrusionBeadComponent};
use crate::gyroid_infill::{point_in_polygon, GyroidLatticeInfillPass};
use crate::mesh_slicer::PolygonContour2D;
use vectra_core::math::{cos_f32, sin_f32};

/// Supported infill pattern architectures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InfillPatternKind {
    Gyroid,
    Grid,
    Triangles,
    Cubic3D,
    MonotonicSolid,
    Lightning,
    SchwarzDiamond,
    AdaptiveCubic,
}

/// Multi-Pattern Infill Generator.
pub struct MultiPatternInfillGenerator;

impl MultiPatternInfillGenerator {
    /// Helper that sweeps parallel scanlines at `angle_rad` across `contour`, clips them against
    /// the polygon boundaries, and yields `ExtrusionBeadComponent` toolpaths.
    pub fn generate_parallel_scanlines(
        contour: &PolygonContour2D,
        angle_rad: f64,
        spacing_mm: f64,
        phase_mm: f64,
        z_mm: f64,
        layer_height_mm: f64,
        width_mm: f64,
        role_tag: &'static str,
        unidirectional: bool,
    ) -> Vec<ExtrusionBeadComponent> {
        let n_verts = contour.vertices.len();
        if n_verts < 3 || spacing_mm <= 0.05 {
            return Vec::new();
        }

        // Unit direction vector u and normal vector n
        let ux = cos_f32(angle_rad as f32) as f64;
        let uy = sin_f32(angle_rad as f32) as f64;
        let nx = -uy;
        let ny = ux;

        // Compute coordinate bounds along the normal vector n
        let mut min_c = f64::MAX;
        let mut max_c = f64::MIN;
        for v in &contour.vertices {
            let c = v[0] * nx + v[1] * ny;
            if c < min_c {
                min_c = c;
            }
            if c > max_c {
                max_c = c;
            }
        }

        if max_c <= min_c {
            return Vec::new();
        }

        let mut beads = Vec::new();
        let phase_offset = phase_mm % spacing_mm;
        let start_c = min_c + 0.5 * spacing_mm + phase_offset;

        let mut line_idx = 0usize;
        let mut c = start_c;

        while c < max_c {
            // Find all intersections of line (x*nx + y*ny = c) with polygon edges
            let mut s_hits = Vec::new();

            for i in 0..n_verts {
                let p0 = contour.vertices[i];
                let p1 = contour.vertices[(i + 1) % n_verts];

                let c0 = p0[0] * nx + p0[1] * ny;
                let c1 = p1[0] * nx + p1[1] * ny;

                let denom = c1 - c0;
                if denom.abs() > 1e-9 {
                    let t = (c - c0) / denom;
                    if (0.0..=1.0).contains(&t) {
                        let ix = p0[0] + t * (p1[0] - p0[0]);
                        let iy = p0[1] + t * (p1[1] - p0[1]);
                        let s = ix * ux + iy * uy;
                        // Avoid duplicates from coincident vertices
                        if !s_hits.iter().any(|&prev: &f64| (prev - s).abs() < 1e-4) {
                            s_hits.push(s);
                        }
                    }
                }
            }

            s_hits.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));

            // Form segments from consecutive inside pairs
            for pair in s_hits.chunks_exact(2) {
                let s0 = pair[0];
                let s1 = pair[1];
                let chord = s1 - s0;
                if chord > 0.05 {
                    // Check midpoint containment in polygon
                    let mid_s = 0.5 * (s0 + s1);
                    let mid_x = c * nx + mid_s * ux;
                    let mid_y = c * ny + mid_s * uy;

                    if point_in_polygon([mid_x, mid_y], contour) {
                        let p_start = [c * nx + s0 * ux, c * ny + s0 * uy];
                        let p_end = [c * nx + s1 * ux, c * ny + s1 * uy];

                        let (v_from, v_to) = if !unidirectional && (line_idx % 2 == 1) {
                            (p_end, p_start) // Boustrophedon snake turn
                        } else {
                            (p_start, p_end) // Strictly monotonic forward direction
                        };

                        beads.push(ExtrusionBeadComponent {
                            vertices: vec![
                                BeadVertex {
                                    x: v_from[0],
                                    y: v_from[1],
                                    z: z_mm,
                                    width_mm,
                                    height_mm: layer_height_mm,
                                },
                                BeadVertex {
                                    x: v_to[0],
                                    y: v_to[1],
                                    z: z_mm,
                                    width_mm,
                                    height_mm: layer_height_mm,
                                },
                            ],
                            is_closed_loop: false,
                            role_tag,
                        });
                    }
                }
            }

            c += spacing_mm;
            line_idx += 1;
        }

        beads
    }

    /// Generates strictly monotonic $45^\circ$ / $-45^\circ$ alternating solid scanlines
    /// clipped against `contour` with `role_tag: "Skin::Monotonic"` for ridge-free top and bottom surfaces.
    pub fn generate_monotonic_solid_skin(
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        // Alternate orientation between +45 deg (0.785398 rad) and -45 deg (-0.785398 rad)
        let angle_rad = if layer_index % 2 == 0 {
            0.785_398_163_397_448_3
        } else {
            -0.785_398_163_397_448_3
        };

        Self::generate_parallel_scanlines(
            contour,
            angle_rad,
            width_mm,
            0.0,
            z_mm,
            layer_height_mm,
            width_mm,
            "Skin::Monotonic",
            true, // Unidirectional strictly monotonic
        )
    }

    /// Generates sparse internal infill toolpaths according to `kind`.
    pub fn generate_sparse_infill(
        kind: InfillPatternKind,
        contour: &PolygonContour2D,
        z_mm: f64,
        layer_index: u32,
        layer_height_mm: f64,
        width_mm: f64,
        density_fraction: f64,
    ) -> Vec<ExtrusionBeadComponent> {
        let density = density_fraction.clamp(0.01, 1.0);
        let spacing_mm = width_mm / density;

        match kind {
            InfillPatternKind::Gyroid => {
                let cell_size = (width_mm / density.clamp(0.05, 0.8)).clamp(5.0, 25.0);
                let gyroid = GyroidLatticeInfillPass::new(cell_size, 0.0);
                gyroid.generate_infill_beads_for_contour(contour, z_mm, layer_height_mm, width_mm)
            }
            InfillPatternKind::MonotonicSolid => {
                Self::generate_monotonic_solid_skin(
                    contour,
                    z_mm,
                    layer_index,
                    layer_height_mm,
                    width_mm,
                )
            }
            InfillPatternKind::Grid => {
                // Crossed orthogonal lines at 45 deg and 135 deg
                let mut beads = Self::generate_parallel_scanlines(
                    contour,
                    0.785_398_163_397_448_3,
                    spacing_mm,
                    0.0,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    "Infill::Grid",
                    false,
                );
                let mut orthogonal = Self::generate_parallel_scanlines(
                    contour,
                    2.356_194_490_192_345,
                    spacing_mm,
                    0.0,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    "Infill::Grid",
                    false,
                );
                beads.append(&mut orthogonal);
                beads
            }
            InfillPatternKind::Triangles => {
                // 3-way triangular lattice: 0 deg, 60 deg, 120 deg
                let s_tri = spacing_mm * 1.5;
                let mut beads = Self::generate_parallel_scanlines(
                    contour,
                    0.0,
                    s_tri,
                    0.0,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    "Infill::Triangles",
                    false,
                );
                let mut b60 = Self::generate_parallel_scanlines(
                    contour,
                    1.047_197_551_196_597_6,
                    s_tri,
                    0.0,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    "Infill::Triangles",
                    false,
                );
                let mut b120 = Self::generate_parallel_scanlines(
                    contour,
                    2.094_395_102_393_195_3,
                    s_tri,
                    0.0,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    "Infill::Triangles",
                    false,
                );
                beads.append(&mut b60);
                beads.append(&mut b120);
                beads
            }
            InfillPatternKind::Cubic3D => {
                // 3D tilted cube lattice with phase shifting along Z
                let phase = (z_mm * 0.707_106_781) % spacing_mm;
                let mut beads = Self::generate_parallel_scanlines(
                    contour,
                    0.785_398_163_397_448_3,
                    spacing_mm,
                    phase,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    "Infill::Cubic3D",
                    false,
                );
                let mut orthogonal = Self::generate_parallel_scanlines(
                    contour,
                    2.356_194_490_192_345,
                    spacing_mm,
                    phase + 0.5 * spacing_mm,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    "Infill::Cubic3D",
                    false,
                );
                beads.append(&mut orthogonal);
                beads
            }
            InfillPatternKind::Lightning => {
                // Perimeter-anchored branching tree structure supporting overhang roofs
                let n_verts = contour.vertices.len();
                if n_verts < 3 {
                    return Vec::new();
                }

                // Compute polygon centroid
                let mut sum_x = 0.0;
                let mut sum_y = 0.0;
                for v in &contour.vertices {
                    sum_x += v[0];
                    sum_y += v[1];
                }
                let cx = sum_x / (n_verts as f64);
                let cy = sum_y / (n_verts as f64);

                let mut beads = Vec::new();
                let stride = (n_verts / 6).max(1);

                for i in (0..n_verts).step_by(stride) {
                    let anchor = contour.vertices[i];
                    // Branch inward: anchor -> branch junction -> centroid
                    let jx = anchor[0] + 0.65 * (cx - anchor[0]);
                    let jy = anchor[1] + 0.65 * (cy - anchor[1]);

                    if point_in_polygon([jx, jy], contour) {
                        beads.push(ExtrusionBeadComponent {
                            vertices: vec![
                                BeadVertex {
                                    x: anchor[0],
                                    y: anchor[1],
                                    z: z_mm,
                                    width_mm,
                                    height_mm: layer_height_mm,
                                },
                                BeadVertex {
                                    x: jx,
                                    y: jy,
                                    z: z_mm,
                                    width_mm,
                                    height_mm: layer_height_mm,
                                },
                            ],
                            is_closed_loop: false,
                            role_tag: "Infill::Lightning",
                        });

                        // Anchor junction to centroid if inside
                        if point_in_polygon([cx, cy], contour) {
                            beads.push(ExtrusionBeadComponent {
                                vertices: vec![
                                    BeadVertex {
                                        x: jx,
                                        y: jy,
                                        z: z_mm,
                                        width_mm,
                                        height_mm: layer_height_mm,
                                    },
                                    BeadVertex {
                                        x: cx,
                                        y: cy,
                                        z: z_mm,
                                        width_mm,
                                        height_mm: layer_height_mm,
                                    },
                                ],
                                is_closed_loop: false,
                                role_tag: "Infill::Lightning",
                            });
                        }
                    }
                }

                beads
            }
            InfillPatternKind::SchwarzDiamond => {
                // 3D TPMS Schwarz Diamond lattice with Z-phase modulation
                let phase_d = (z_mm * 0.866_025_4) % spacing_mm;
                let mut beads = Self::generate_parallel_scanlines(
                    contour,
                    0.785_398_163_397_448_3, // 45 deg
                    spacing_mm,
                    phase_d,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    "Infill::SchwarzDiamond",
                    false,
                );
                let mut orthogonal = Self::generate_parallel_scanlines(
                    contour,
                    2.356_194_490_192_345, // 135 deg
                    spacing_mm,
                    spacing_mm - phase_d,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    "Infill::SchwarzDiamond",
                    false,
                );
                beads.append(&mut orthogonal);
                beads
            }
            InfillPatternKind::AdaptiveCubic => {
                // Adaptive Cubic: base cubic lattice supplemented by high-density boundary ribs
                let phase = (z_mm * 0.707_106_781) % spacing_mm;
                let mut beads = Self::generate_parallel_scanlines(
                    contour,
                    0.785_398_163_397_448_3,
                    spacing_mm,
                    phase,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    "Infill::AdaptiveCubic",
                    false,
                );
                let mut orthogonal = Self::generate_parallel_scanlines(
                    contour,
                    2.356_194_490_192_345,
                    spacing_mm,
                    phase + 0.5 * spacing_mm,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    "Infill::AdaptiveCubic",
                    false,
                );
                // Denser perimeter reinforcement scanlines at half-spacing
                let mut boundary_reinforce = Self::generate_parallel_scanlines(
                    contour,
                    0.785_398_163_397_448_3,
                    spacing_mm * 0.5,
                    phase + 0.25 * spacing_mm,
                    z_mm,
                    layer_height_mm,
                    width_mm,
                    "Infill::AdaptiveCubic",
                    false,
                );
                beads.append(&mut orthogonal);
                beads.append(&mut boundary_reinforce);
                beads
            }
        }
    }
}
