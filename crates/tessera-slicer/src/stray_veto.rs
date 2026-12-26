//! BROKEN-005 (plan T7) — Stray-extrusion veto for the bead→packet compile sites
//! in `mesh_slicer.rs` (`stray_veto.rs`).
//!
//! Random extrusion line segments can stick out of the part silhouette. This
//! module provides the predicate used at the three `VectraIrQuinticSplinePacket`
//! compile sites in `mesh_slicer.rs` (~lines 1101, 1221, 1695): **any extrusion
//! bead segment whose midpoint lies outside ALL depth-0 contours of the current
//! layer — i.e. outside the part silhouette, not merely inside a hole — is a
//! stray and must be dropped, never emitted.**
//!
//! Containment is a `LayerCoverage`-like index built from the layer's
//! `PolygonContour2D`s (same shape as `solid_layers::LayerCoverage`, but owned),
//! reusing `polygon_clipper::point_in_polygon_vertices` (even-odd parity) and
//! `polygon_clipper::min_dist_sq_to_polygon_boundary` (distance to boundary):
//!
//! - a contour is *depth-0* (outermost island outline) iff no other contour
//!   contains all of its vertices — the same rule `audit_layer.rs` uses, so the
//!   veto, the 2D audit and the clip net agree on what "the silhouette" is;
//! - a segment is **stray** iff its midpoint `(mx, my)` is inside NO depth-0
//!   contour AND its squared distance to EVERY contour boundary exceeds
//!   `tol²` with `tol = outer_wall_width/2 + 0.05` mm.
//!
//! Perimeter walls sit ON the surface: their centerline is only `(k+0.5)·w`
//! inside the contour, so a wall midpoint is within `w/2` of the boundary and
//! is exempt (kept). A stray, by contrast, is far outside. Roles that print
//! off-part by design (skirt/brim/raft adhesion, support, bridge, fins, purge)
//! are exempt entirely, mirroring `pipeline.rs::generating_pass_role_exempt`
//! and the 3D audit's `is_model_role` gate.
//!
//! The "current layer" coverage is published by
//! `travel_planner::TravelPlanner::plan_layer_travel_from`, the one per-layer
//! call that receives the layer's contours right before the beads are compiled.
//! The published coverage is keyed to the exact `ordered_beads` buffer it was
//! installed for, so a bead only ever sees its own layer's coverage — parallel
//! slicers (e.g. the test harness) can never veto each other's beads.

extern crate alloc;

use crate::ecs_world::ExtrusionBeadComponent;
use crate::mesh_slicer::PolygonContour2D;
use crate::polygon_clipper::{min_dist_sq_to_polygon_boundary, point_in_polygon_vertices};
use alloc::vec::Vec;

/// Default outer wall width (mm) — matches the `SynthesizedSliceProfile`
/// default (`intent_solver.rs`: `outer_wall_width_mm = 0.42`). Used as a floor
/// for the wall-boundary tolerance so thin beads hugging the surface are
/// still exempt.
pub const DEFAULT_OUTER_WALL_WIDTH_MM: f64 = 0.42;

/// Extra slack (mm) added on top of half the wall width when deciding whether a
/// midpoint is "on the boundary" (walls legitimately sit on the surface).
pub const WALL_BOUNDARY_SLACK_MM: f64 = 0.05;

/// Roles that print off-part by design (skirt/brim/raft around the model,
/// support pillars in air, bridges spanning voids, cooling fins, purge wipes).
/// Mirrors `pipeline.rs::generating_pass_role_exempt` plus the `Aero::`/`Fin::`
/// role-code-10 family and the 3D audit's `is_model_role` gate: these beads are
/// supposed to be outside the silhouette, so the veto passes them through.
pub fn role_prints_off_part_by_design(role_tag: &str) -> bool {
    role_tag.starts_with("Adhesion::")
        || role_tag.starts_with("Support::")
        || role_tag.starts_with("Bridge::")
        || role_tag.starts_with("Fin::")
        || role_tag.starts_with("Aero::")
        || role_tag.starts_with("Purge")
        || role_tag.starts_with("Raft::")
}

/// One contour of the current layer, with its bounding box for cheap rejects.
#[derive(Clone, Copy)]
struct ContourSpan {
    start: u32,
    end: u32,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl ContourSpan {
    #[inline(always)]
    fn may_contain(&self, x: f64, y: f64) -> bool {
        x >= self.min_x && x <= self.max_x && y >= self.min_y && y <= self.max_y
    }

    /// Squared distance from `(x, y)` to the contour's bounding box (0 when inside).
    #[inline(always)]
    fn bbox_dist_sq(&self, x: f64, y: f64) -> f64 {
        let dx = if x < self.min_x {
            self.min_x - x
        } else if x > self.max_x {
            x - self.max_x
        } else {
            0.0
        };
        let dy = if y < self.min_y {
            self.min_y - y
        } else if y > self.max_y {
            y - self.max_y
        } else {
            0.0
        };
        dx * dx + dy * dy
    }
}

#[inline(always)]
fn floor_to_isize(v: f64) -> isize {
    let i = v as isize;
    if (i as f64) > v { i - 1 } else { i }
}

/// Owned per-layer containment index (`LayerCoverage`-like): the layer's
/// contours packed into a single flat vertex slab plus the depth-0 (outermost) subset,
/// and a zero-alloc 2 KiB inline 128x128 `inside_bits` cell oracle built in one O(E)
/// scanline pass that proves interior midpoints non-stray in O(1).
pub struct LayerCoverage {
    all_vertices: Vec<[f64; 2]>,
    contours: Vec<ContourSpan>,
    /// Indices into `contours` of the depth-0 (outermost) contours.
    outer: Vec<usize>,
    /// Zero-alloc 128x128 bitset (`2 KiB`): bit `(cx, cy)` is 1 iff no depth-0 edge
    /// passes within `pad` of cell `(cx, cy)` AND the cell center has odd outer parity.
    grid_origin_x: f64,
    grid_origin_y: f64,
    grid_inv_cell: f64,
    grid_nx: usize,
    grid_ny: usize,
    inside_bits: [[u64; 2]; 128],
}

impl LayerCoverage {
    /// Builds the coverage from the layer's contours. A contour is depth-0 iff
    /// no *other* contour contains all of its vertices (the `audit_layer.rs`
    /// rule, multi-island safe: every island's outline is depth-0).
    pub fn from_contours(contours: &[PolygonContour2D]) -> Self {
        let mut out = Self {
            all_vertices: Vec::new(),
            contours: Vec::with_capacity(contours.len()),
            outer: Vec::new(),
            grid_origin_x: 0.0,
            grid_origin_y: 0.0,
            grid_inv_cell: 0.0,
            grid_nx: 0,
            grid_ny: 0,
            inside_bits: [[0u64; 2]; 128],
        };
        out.rebuild_from_contours(contours);
        out
    }

    /// Rebuilds the coverage in place, reusing the flat vertex slab, span table,
    /// and `outer` index vector across layers with zero per-contour allocations.
    pub fn rebuild_from_contours(&mut self, contours: &[PolygonContour2D]) {
        self.all_vertices.clear();
        self.contours.clear();
        let total_verts: usize = contours.iter().map(|c| c.vertices.len()).sum();
        if self.all_vertices.capacity() < total_verts {
            self.all_vertices.reserve(total_verts - self.all_vertices.len());
        }
        if self.contours.capacity() < contours.len() {
            self.contours.reserve(contours.len() - self.contours.len());
        }
        for c in contours {
            let start = self.all_vertices.len() as u32;
            let (mut min_x, mut min_y, mut max_x, mut max_y) =
                (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
            for &v in &c.vertices {
                if v[0] < min_x {
                    min_x = v[0];
                }
                if v[0] > max_x {
                    max_x = v[0];
                }
                if v[1] < min_y {
                    min_y = v[1];
                }
                if v[1] > max_y {
                    max_y = v[1];
                }
            }
            self.all_vertices.extend_from_slice(&c.vertices);
            let end = self.all_vertices.len() as u32;
            self.contours.push(ContourSpan {
                start,
                end,
                min_x,
                min_y,
                max_x,
                max_y,
            });
        }
        let idx = &self.contours;
        let all_v = &self.all_vertices;
        self.outer.clear();
        for i in 0..idx.len() {
            let ci = &idx[i];
            let vi = &all_v[ci.start as usize..ci.end as usize];
            let mut nested = false;
            for j in 0..idx.len() {
                if i == j {
                    continue;
                }
                let cj = &idx[j];
                // Cheap reject: j can only contain i if j's bbox covers i's bbox.
                if cj.min_x > ci.min_x
                    || cj.min_y > ci.min_y
                    || cj.max_x < ci.max_x
                    || cj.max_y < ci.max_y
                {
                    continue;
                }
                let vj = &all_v[cj.start as usize..cj.end as usize];
                if vi
                    .iter()
                    .all(|v| point_in_polygon_vertices(v[0], v[1], vj))
                {
                    nested = true;
                    break;
                }
            }
            if !nested {
                self.outer.push(i);
            }
        }
        self.rebuild_outer_oracle();
    }

    /// Single-pass O(E) zero-alloc build of the 128x128 `inside_bits` oracle.
    fn rebuild_outer_oracle(&mut self) {
        self.grid_nx = 0;
        self.grid_ny = 0;
        if self.outer.is_empty() {
            return;
        }
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        );
        for &ci in &self.outer {
            let c = &self.contours[ci];
            if c.min_x < min_x { min_x = c.min_x; }
            if c.min_y < min_y { min_y = c.min_y; }
            if c.max_x > max_x { max_x = c.max_x; }
            if c.max_y > max_y { max_y = c.max_y; }
        }
        if !(max_x > min_x && max_y > min_y)
            || !min_x.is_finite()
            || !min_y.is_finite()
            || !max_x.is_finite()
            || !max_y.is_finite()
        {
            return;
        }

        let span = (max_x - min_x).max(max_y - min_y);
        // Leave 1 margin cell on each side so cell 0 is strictly outside all outer contours.
        let cell = (span / 124.0).max(0.5);
        let inv_cell = 1.0 / cell;
        let origin_x = min_x - cell;
        let origin_y = min_y - cell;
        let nx = (((max_x - origin_x) * inv_cell) as usize + 2).min(128);
        let ny = (((max_y - origin_y) * inv_cell) as usize + 2).min(128);
        self.grid_origin_x = origin_x;
        self.grid_origin_y = origin_y;
        self.grid_inv_cell = inv_cell;
        self.grid_nx = nx;
        self.grid_ny = ny;

        let mut boundary = [[0u64; 2]; 128];
        let mut toggle = [[0u64; 2]; 128];

        let pad = 1e-3f64;
        let max_cx = (nx - 1) as isize;
        let max_cy = (ny - 1) as isize;
        let all_v = &self.all_vertices;

        for &ci in &self.outer {
            let c = &self.contours[ci];
            let pts = &all_v[c.start as usize..c.end as usize];
            let n = pts.len();
            if n < 3 {
                continue;
            }
            let mut j = n - 1;
            for i in 0..n {
                let (x0, y0) = (pts[i][0], pts[i][1]);
                let (x1, y1) = (pts[j][0], pts[j][1]);
                let ex_lo = x0.min(x1) - pad;
                let ex_hi = x0.max(x1) + pad;
                let ey_lo = y0.min(y1) - pad;
                let ey_hi = y0.max(y1) + pad;
                let cx0 = floor_to_isize((ex_lo - origin_x) * inv_cell).clamp(0, max_cx) as usize;
                let cx1 = floor_to_isize((ex_hi - origin_x) * inv_cell).clamp(0, max_cx) as usize;
                let cy0 = floor_to_isize((ey_lo - origin_y) * inv_cell).clamp(0, max_cy) as usize;
                let cy1 = floor_to_isize((ey_hi - origin_y) * inv_cell).clamp(0, max_cy) as usize;

                // 1. Mark conservative boundary cells touched by the edge.
                if cx1 - cx0 <= 2 || cy1 - cy0 <= 2 {
                    for cy in cy0..=cy1 {
                        for cx in cx0..=cx1 {
                            boundary[cy][cx >> 6] |= 1u64 << (cx & 63);
                        }
                    }
                } else {
                    let dx = x1 - x0;
                    let inv_dy = 1.0 / (y1 - y0);
                    for cy in cy0..=cy1 {
                        let slab_y0 = origin_y + (cy as f64) * cell - pad;
                        let slab_y1 = origin_y + ((cy + 1) as f64) * cell + pad;
                        let ta = ((slab_y0 - y0) * inv_dy).clamp(0.0, 1.0);
                        let tb = ((slab_y1 - y0) * inv_dy).clamp(0.0, 1.0);
                        let xa = x0 + ta * dx;
                        let xb = x0 + tb * dx;
                        let rx0 = floor_to_isize((xa.min(xb) - pad - origin_x) * inv_cell)
                            .clamp(cx0 as isize, cx1 as isize) as usize;
                        let rx1 = floor_to_isize((xa.max(xb) + pad - origin_x) * inv_cell)
                            .clamp(cx0 as isize, cx1 as isize) as usize;
                        for cx in rx0..=rx1 {
                            boundary[cy][cx >> 6] |= 1u64 << (cx & 63);
                        }
                    }
                }

                // 2. Accumulate exact scanline parity toggles at every straddled row center.
                if y0 != y1 {
                    let inv_dy = (x1 - x0) / (y1 - y0 + 1e-12);
                    for cy in cy0..=cy1 {
                        let row_y = origin_y + (cy as f64 + 0.5) * cell;
                        if (y0 > row_y) != (y1 > row_y) {
                            let x_cross = inv_dy * (row_y - y0) + x0;
                            let t = (x_cross - origin_x) * inv_cell - 0.5;
                            let k = if t < 0.0 { 0usize } else { (t as usize) + 1 };
                            if k < nx {
                                toggle[cy][k >> 6] ^= 1u64 << (k & 63);
                            }
                        }
                    }
                }
                j = i;
            }
        }

        // 3. Prefix-XOR each row's 128-bit toggle mask and clear boundary cells.
        for cy in 0..ny {
            let mut w0 = toggle[cy][0];
            w0 ^= w0 << 1;
            w0 ^= w0 << 2;
            w0 ^= w0 << 4;
            w0 ^= w0 << 8;
            w0 ^= w0 << 16;
            w0 ^= w0 << 32;
            let carry = (w0 as i64 >> 63) as u64;
            let mut w1 = toggle[cy][1];
            w1 ^= w1 << 1;
            w1 ^= w1 << 2;
            w1 ^= w1 << 4;
            w1 ^= w1 << 8;
            w1 ^= w1 << 16;
            w1 ^= w1 << 32;
            w1 ^= carry;
            self.inside_bits[cy][0] = w0 & !boundary[cy][0];
            self.inside_bits[cy][1] = w1 & !boundary[cy][1];
        }
    }

    pub fn is_empty(&self) -> bool {
        self.contours.is_empty()
    }

    /// Stray predicate for one bead segment `a→b`: the segment is stray iff its
    /// midpoint is outside every depth-0 contour (outside the part silhouette)
    /// AND farther than `tol` from every contour boundary, where
    /// `tol = max(wall_width_mm, DEFAULT_OUTER_WALL_WIDTH_MM)/2 + 0.05`.
    pub fn segment_is_stray(&self, ax: f64, ay: f64, bx: f64, by: f64, wall_width_mm: f64) -> bool {
        if self.outer.is_empty() {
            // No outermost contour (empty/degenerate layer): never veto.
            return false;
        }
        let mx = 0.5 * (ax + bx);
        let my = 0.5 * (ay + by);

        // O(1) zero-alloc oracle fast path: bit 1 proves strictly inside at least one depth-0 contour.
        if self.grid_nx > 0 {
            let fx = (mx - self.grid_origin_x) * self.grid_inv_cell;
            let fy = (my - self.grid_origin_y) * self.grid_inv_cell;
            if fx >= 0.0 && fy >= 0.0 {
                let cx = fx as usize;
                let cy = fy as usize;
                if cx < self.grid_nx && cy < self.grid_ny {
                    if (self.inside_bits[cy][cx >> 6] >> (cx & 63)) & 1 != 0 {
                        return false;
                    }
                }
            }
        }

        let all_v = &self.all_vertices;

        // Inside any depth-0 contour → inside the part silhouette → keep.
        for &i in &self.outer {
            let c = &self.contours[i];
            if c.may_contain(mx, my)
                && point_in_polygon_vertices(mx, my, &all_v[c.start as usize..c.end as usize])
            {
                return false;
            }
        }

        // Near a contour boundary → a wall sitting ON the surface → keep.
        let tol = 0.5 * wall_width_mm.max(DEFAULT_OUTER_WALL_WIDTH_MM) + WALL_BOUNDARY_SLACK_MM;
        let tol_sq = tol * tol;
        for c in &self.contours {
            if c.bbox_dist_sq(mx, my) > tol_sq {
                continue;
            }
            if min_dist_sq_to_polygon_boundary(mx, my, &all_v[c.start as usize..c.end as usize])
                <= tol_sq
            {
                return false;
            }
        }

        // Outside every depth-0 contour and far from every boundary → stray.
        true
    }
}

/// The currently published layer coverage together with the bead-buffer range
/// it applies to (`bead_lo..bead_hi` is the `ordered_beads` slice the installer
/// was handed; a bead pointer inside that range belongs to this layer).
struct ActiveVeto {
    coverage: alloc::sync::Arc<LayerCoverage>,
    bead_lo: usize,
    bead_hi: usize,
}

/// Shareable prebuilt layer coverage so per-island travel planning avoids
/// rebuilding `LayerCoverage::from_contours` for every group on the same layer.
#[derive(Default)]
pub struct PrebuiltLayerCoverage(Option<alloc::sync::Arc<LayerCoverage>>);

impl PrebuiltLayerCoverage {
    pub fn from_contours(contours: &[PolygonContour2D]) -> Self {
        let mut out = Self(None);
        out.rebuild_from_contours(contours);
        out
    }

    /// Rebuilds the coverage in place when uniquely owned (`Arc::get_mut`),
    /// reusing every contour vertex buffer across layers.
    pub fn rebuild_from_contours(&mut self, contours: &[PolygonContour2D]) {
        if contours.is_empty() {
            self.0 = None;
            return;
        }
        if let Some(arc) = self.0.as_mut() {
            if let Some(cov) = alloc::sync::Arc::get_mut(arc) {
                cov.rebuild_from_contours(contours);
                return;
            }
        }
        self.0 = Some(alloc::sync::Arc::new(LayerCoverage::from_contours(
            contours,
        )));
    }

    pub fn install_for_beads(&self, beads: &[ExtrusionBeadComponent]) {
        let lo = beads.as_ptr() as usize;
        let hi = lo.checked_add(core::mem::size_of_val(beads));
        let active = match (hi, &self.0) {
            (Some(bead_hi), Some(coverage)) => Some(ActiveVeto {
                coverage: alloc::sync::Arc::clone(coverage),
                bead_lo: lo,
                bead_hi,
            }),
            _ => None,
        };
        install_active(active);
    }
}

// ---------------------------------------------------------------------------
// Current-layer coverage registry
//
// Production slicing is single-threaded, but the crate is also compiled as a
// plain dependency of the integration tests, which run in parallel threads.
// Two mechanisms keep the registry race-free in every build:
//
//   * the coverage is keyed to the exact bead-buffer range it was installed
//     for — two live allocations can never overlap, so a bead only ever
//     matches the coverage installed for its own group, never another
//     thread's;
//   * `#[cfg(test)]` unit-test builds additionally use a thread-local slot
//     (each libtest test runs on its own thread), so a test's install cannot
//     be observed by any other test at all.
//
// Non-test builds guard the global pointer with a tiny spinlock mutex held by
// both the installer and the readers for the whole read: the pointer is only
// swapped (and the replaced box dropped) while the lock is held, so no reader
// can ever dereference a freed box. Critical sections are short (one pointer
// swap, or one containment query), and the slicer pipeline itself is
// single-threaded, so there is no meaningful contention.
// ---------------------------------------------------------------------------

#[cfg(not(test))]
static VETO_SLOT: vectra_core::spin_cell::SpinCell<Option<ActiveVeto>> =
    vectra_core::spin_cell::SpinCell::new(None);

#[cfg(test)]
extern crate std;

#[cfg(test)]
std::thread_local! {
    static TEST_VETO: core::cell::RefCell<Option<alloc::rc::Rc<ActiveVeto>>> =
        const { core::cell::RefCell::new(None) };
}

/// Publishes `contours` as the current layer's stray-veto coverage, applying to
/// the beads in `beads` (the `ordered_beads` buffer the caller is about to
/// compile). An empty `contours` slice clears the coverage (no veto).
pub fn install_layer_coverage_for_beads(
    contours: &[PolygonContour2D],
    beads: &[ExtrusionBeadComponent],
) {
    let lo = beads.as_ptr() as usize;
    let hi = lo.checked_add(core::mem::size_of_val(beads));
    let active = match hi {
        Some(bead_hi) if !contours.is_empty() => Some(ActiveVeto {
            coverage: alloc::sync::Arc::new(LayerCoverage::from_contours(contours)),
            bead_lo: lo,
            bead_hi,
        }),
        _ => None,
    };
    install_active(active);
}

/// Clears the current-layer coverage (no veto anywhere).
pub fn clear_layer_coverage() {
    install_active(None);
}

#[cfg(not(test))]
fn install_active(active: Option<ActiveVeto>) {
    let _old = VETO_SLOT.with(|slot| core::mem::replace(slot, active));
}

#[cfg(test)]
fn install_active(active: Option<ActiveVeto>) {
    let rc = active.map(alloc::rc::Rc::new);
    TEST_VETO.with(|slot| {
        *slot.borrow_mut() = rc;
    });
}

/// Runs `f` with the active `LayerCoverage` for `bead` acquired once, avoiding
/// per-segment lock acquisitions across multi-span beads.
#[inline]
pub fn with_active_coverage<R>(
    bead: &ExtrusionBeadComponent,
    f: impl FnOnce(&LayerCoverage) -> R,
) -> R {
    let addr = bead as *const ExtrusionBeadComponent as usize;
    read_active(addr, f)
}

/// Reads the active coverage for `bead` (if the bead belongs to the installed
/// buffer) and evaluates the stray predicate on segment `a→b`.
///
/// This is the entry point used by the bead→packet compile sites in
/// `mesh_slicer.rs`. Returns `false` (keep) when no coverage applies.
pub fn bead_segment_is_stray(
    role_tag: &str,
    bead: &ExtrusionBeadComponent,
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
    wall_width_mm: f64,
) -> bool {
    if role_prints_off_part_by_design(role_tag) {
        return false;
    }
    let addr = bead as *const ExtrusionBeadComponent as usize;
    read_active(addr, |cov| {
        cov.segment_is_stray(ax, ay, bx, by, wall_width_mm)
    })
}

/// Same as [`bead_segment_is_stray`] when the caller has already verified
/// `!role_prints_off_part_by_design(role_tag)`.
#[inline]
pub fn bead_segment_is_stray_non_exempt(
    bead: &ExtrusionBeadComponent,
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
    wall_width_mm: f64,
) -> bool {
    let addr = bead as *const ExtrusionBeadComponent as usize;
    read_active(addr, |cov| {
        cov.segment_is_stray(ax, ay, bx, by, wall_width_mm)
    })
}

#[cfg(not(test))]
fn read_active<R>(addr: usize, f: impl FnOnce(&LayerCoverage) -> R) -> R {
    VETO_SLOT.with(|slot| match slot {
        Some(active) if addr >= active.bead_lo && addr < active.bead_hi => f(&active.coverage),
        _ => f(&EMPTY_COVERAGE),
    })
}

#[cfg(test)]
fn read_active<R>(addr: usize, f: impl FnOnce(&LayerCoverage) -> R) -> R {
    let snapshot = TEST_VETO.with(|slot| slot.borrow().as_ref().map(alloc::rc::Rc::clone));
    match snapshot {
        Some(active) if addr >= active.bead_lo && addr < active.bead_hi => f(&active.coverage),
        _ => f(&EMPTY_COVERAGE),
    }
}

// A shared empty coverage so `read_active`'s no-coverage path can still call
// `f` uniformly (it never vetoes: `outer` is empty).
static EMPTY_COVERAGE: LayerCoverage = LayerCoverage {
    all_vertices: Vec::new(),
    contours: Vec::new(),
    outer: Vec::new(),
    grid_origin_x: 0.0,
    grid_origin_y: 0.0,
    grid_inv_cell: 0.0,
    grid_nx: 0,
    grid_ny: 0,
    inside_bits: [[0u64; 2]; 128],
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ecs_world::BeadVertex;
    use alloc::vec;
    use alloc::vec::Vec;

    fn square(x0: f64, y0: f64, x1: f64, y1: f64) -> PolygonContour2D {
        PolygonContour2D {
            vertices: vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1], [x0, y0]],
            signed_area_mm2: (x1 - x0) * (y1 - y0),
        }
    }

    fn bv(x: f64, y: f64) -> BeadVertex {
        BeadVertex {
            x,
            y,
            z: 0.20,
            width_mm: 0.42,
            height_mm: 0.20,
        }
    }

    fn bead(x0: f64, y0: f64, x1: f64, y1: f64, role: &'static str) -> ExtrusionBeadComponent {
        ExtrusionBeadComponent {
            vertices: vec![bv(x0, y0), bv(x1, y1)].into(),
            is_closed_loop: false,
            role_tag: role,
        }
    }

    #[test]
    fn stray_segment_outside_silhouette_is_vetoed_wall_on_boundary_kept() {
        let outer = square(0.0, 0.0, 10.0, 10.0);
        let cov = LayerCoverage::from_contours(&[outer]);
        assert_eq!(cov.outer.len(), 1);

        // Stray far outside the part silhouette → vetoed.
        assert!(cov.segment_is_stray(20.0, 20.0, 22.0, 21.0, 0.42));
        // Just outside but beyond the wall tolerance (0.42/2 + 0.05 = 0.26) → stray.
        assert!(cov.segment_is_stray(-1.0, 5.0, -1.0, 6.0, 0.42));
        // Perimeter wall ON the boundary (midpoint on x=0 edge) → kept.
        assert!(!cov.segment_is_stray(0.0, 2.0, 0.0, 4.0, 0.42));
        // Wall slightly outside (fuzzy-skin style overshoot, 0.10 mm out) → kept.
        assert!(!cov.segment_is_stray(-0.10, 2.0, -0.10, 4.0, 0.42));
        // Interior segment → kept.
        assert!(!cov.segment_is_stray(2.0, 2.0, 3.0, 3.0, 0.42));
    }

    #[test]
    fn hole_midpoint_is_not_stray_and_multi_island_is_safe() {
        let outer = square(0.0, 0.0, 10.0, 10.0);
        let hole = square(2.0, 2.0, 8.0, 8.0);
        let counter = square(4.0, 4.0, 6.0, 6.0);
        let cov = LayerCoverage::from_contours(&[outer.clone(), hole, counter]);
        // Only the outermost outline is depth-0.
        assert_eq!(cov.outer.len(), 1);

        // Midpoint inside the hole (even-depth void) is still INSIDE the depth-0
        // contour → not a silhouette stray (that is the separate in_void class).
        assert!(!cov.segment_is_stray(5.0, 5.0, 5.5, 5.5, 0.42));
        // Stray outside everything → vetoed.
        assert!(cov.segment_is_stray(5.0, 15.0, 5.5, 15.5, 0.42));

        // Multi-island: two disjoint squares, both depth-0.
        let a = square(0.0, 0.0, 10.0, 10.0);
        let b = square(20.0, 20.0, 30.0, 30.0);
        let cov2 = LayerCoverage::from_contours(&[a, b]);
        assert_eq!(cov2.outer.len(), 2);
        // Inside the second island → kept (multi-island safe).
        assert!(!cov2.segment_is_stray(24.0, 24.0, 25.0, 25.0, 0.42));
        // Between the islands → stray.
        assert!(cov2.segment_is_stray(14.0, 14.0, 15.0, 15.0, 0.42));
    }

    #[test]
    fn cli07_lock_guard_releases_during_panic_unwind() {
        let slot: vectra_core::spin_cell::SpinCell<u32> = vectra_core::spin_cell::SpinCell::new(0);
        assert!(!slot.is_locked());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = slot.lock();
            assert!(slot.is_locked());
            panic!("exercise veto-lock unwinding");
        }));
        assert!(result.is_err());
        assert!(!slot.is_locked());

        let guard = slot.lock();
        assert!(slot.is_locked());
        drop(guard);
        assert!(!slot.is_locked());
    }

    #[test]
    fn installed_coverage_vetoes_only_its_own_beads_and_exempt_roles() {
        let outer = square(0.0, 0.0, 10.0, 10.0);

        // Stray wall bead and an on-boundary wall bead in the same group buffer.
        let stray_bead = bead(20.0, 20.0, 22.0, 21.0, "Perimeter::Outer");
        let wall_bead = bead(0.0, 2.0, 0.0, 4.0, "Perimeter::Outer");
        let beads: Vec<ExtrusionBeadComponent> = vec![stray_bead, wall_bead];

        install_layer_coverage_for_beads(&[outer], &beads);

        // Stray segment of a bead inside the installed buffer → vetoed.
        assert!(bead_segment_is_stray(
            "Perimeter::Outer",
            &beads[0],
            20.0,
            20.0,
            22.0,
            21.0,
            0.42
        ));
        // Wall segment on the boundary of the same bead buffer → kept.
        assert!(!bead_segment_is_stray(
            "Perimeter::Outer",
            &beads[1],
            0.0,
            2.0,
            0.0,
            4.0,
            0.42
        ));
        // Off-part-by-design role → never vetoed, even far outside.
        assert!(!bead_segment_is_stray(
            "Adhesion::Skirt",
            &beads[0],
            20.0,
            20.0,
            22.0,
            21.0,
            0.42
        ));
        assert!(!bead_segment_is_stray(
            "Support::OrganicTree",
            &beads[0],
            20.0,
            20.0,
            22.0,
            21.0,
            0.42
        ));

        // A bead OUTSIDE the installed buffer (different allocation) sees no
        // coverage → kept (this is what makes parallel tests race-free).
        let foreign = bead(20.0, 20.0, 22.0, 21.0, "Perimeter::Outer");
        assert!(!bead_segment_is_stray(
            "Perimeter::Outer",
            &foreign,
            20.0,
            20.0,
            22.0,
            21.0,
            0.42
        ));

        // Clearing the coverage disables the veto entirely.
        clear_layer_coverage();
        assert!(!bead_segment_is_stray(
            "Perimeter::Outer",
            &beads[0],
            20.0,
            20.0,
            22.0,
            21.0,
            0.42
        ));
    }
}
