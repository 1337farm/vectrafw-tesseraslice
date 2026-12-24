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
use core::sync::atomic::{AtomicBool, Ordering};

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
struct ContourIndex {
    vertices: Vec<[f64; 2]>,
    min_x: f64,
    min_y: f64,
    max_x: f64,
    max_y: f64,
}

impl ContourIndex {
    fn of(c: &PolygonContour2D) -> Self {
        let mut out = Self {
            vertices: Vec::with_capacity(c.vertices.len()),
            min_x: f64::INFINITY,
            min_y: f64::INFINITY,
            max_x: f64::NEG_INFINITY,
            max_y: f64::NEG_INFINITY,
        };
        out.refill_from(c);
        out
    }

    fn refill_from(&mut self, c: &PolygonContour2D) {
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for v in &c.vertices {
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
        self.vertices.clear();
        self.vertices.extend_from_slice(&c.vertices);
        self.min_x = min_x;
        self.min_y = min_y;
        self.max_x = max_x;
        self.max_y = max_y;
    }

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

/// Owned per-layer containment index (`LayerCoverage`-like): the layer's
/// contours plus the subset that are depth-0 (outermost island outlines).
pub struct LayerCoverage {
    contours: Vec<ContourIndex>,
    /// Indices into `contours` of the depth-0 (outermost) contours.
    outer: Vec<usize>,
}

impl LayerCoverage {
    /// Builds the coverage from the layer's contours. A contour is depth-0 iff
    /// no *other* contour contains all of its vertices (the `audit_layer.rs`
    /// rule, multi-island safe: every island's outline is depth-0).
    pub fn from_contours(contours: &[PolygonContour2D]) -> Self {
        let mut out = Self {
            contours: Vec::with_capacity(contours.len()),
            outer: Vec::new(),
        };
        out.rebuild_from_contours(contours);
        out
    }

    /// Rebuilds the coverage in place, reusing the `contours` slots, inner
    /// `vertices` buffers, and `outer` index vector across layers.
    pub fn rebuild_from_contours(&mut self, contours: &[PolygonContour2D]) {
        let n = contours.len();
        for (i, c) in contours.iter().enumerate() {
            if i < self.contours.len() {
                self.contours[i].refill_from(c);
            } else {
                self.contours.push(ContourIndex::of(c));
            }
        }
        self.contours.truncate(n);
        let idx = &self.contours;
        self.outer.clear();
        for i in 0..idx.len() {
            let mut nested = false;
            for j in 0..idx.len() {
                if i == j {
                    continue;
                }
                let cj = &idx[j];
                // Cheap reject: j can only contain i if j's bbox covers i's bbox.
                if cj.min_x > idx[i].min_x
                    || cj.min_y > idx[i].min_y
                    || cj.max_x < idx[i].max_x
                    || cj.max_y < idx[i].max_y
                {
                    continue;
                }
                if idx[i]
                    .vertices
                    .iter()
                    .all(|v| point_in_polygon_vertices(v[0], v[1], &cj.vertices))
                {
                    nested = true;
                    break;
                }
            }
            if !nested {
                self.outer.push(i);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.contours.is_empty()
    }

    /// Stray predicate for one bead segment `a→b`: the segment is stray iff its
    /// midpoint is outside every depth-0 contour (outside the part silhouette)
    /// AND farther than `tol` from every contour boundary, where
    /// `tol = max(wall_width_mm, DEFAULT_OUTER_WALL_WIDTH_MM)/2 + 0.05`.
    ///
    /// `wall_width_mm` is the bead's own width: for a ring-0 perimeter that is
    /// exactly the profile's `outer_wall_width_mm`, whose centerline sits
    /// `outer_wall_width/2` inside the contour — hence within `tol` of the
    /// boundary and exempt. Points merely inside a hole are NOT stray (they
    /// are still inside a depth-0 contour); that is the separate `in_void`
    /// defect class.
    pub fn segment_is_stray(&self, ax: f64, ay: f64, bx: f64, by: f64, wall_width_mm: f64) -> bool {
        if self.outer.is_empty() {
            // No outermost contour (empty/degenerate layer): never veto.
            return false;
        }
        let mx = 0.5 * (ax + bx);
        let my = 0.5 * (ay + by);

        // Inside any depth-0 contour → inside the part silhouette → keep.
        for &i in &self.outer {
            let c = &self.contours[i];
            if c.may_contain(mx, my) && point_in_polygon_vertices(mx, my, &c.vertices) {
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
            if min_dist_sq_to_polygon_boundary(mx, my, &c.vertices) <= tol_sq {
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

static VETO_LOCK: AtomicBool = AtomicBool::new(false);
#[cfg(not(test))]
struct SyncVetoSlot(core::cell::UnsafeCell<Option<ActiveVeto>>);
#[cfg(not(test))]
unsafe impl Sync for SyncVetoSlot {}
#[cfg(not(test))]
static VETO_SLOT: SyncVetoSlot = SyncVetoSlot(core::cell::UnsafeCell::new(None));

struct VetoLockGuard;

impl VetoLockGuard {
    fn acquire() -> Self {
        while VETO_LOCK
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        Self
    }
}

impl Drop for VetoLockGuard {
    fn drop(&mut self) {
        VETO_LOCK.store(false, Ordering::Release);
    }
}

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
    let _old = {
        let _guard = VetoLockGuard::acquire();
        // Safe: VetoLockGuard provides mutual exclusion across all readers and writers.
        unsafe { core::mem::replace(&mut *VETO_SLOT.0.get(), active) }
    };
}

#[cfg(test)]
fn install_active(active: Option<ActiveVeto>) {
    let rc = active.map(alloc::rc::Rc::new);
    TEST_VETO.with(|slot| {
        *slot.borrow_mut() = rc;
    });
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

#[cfg(not(test))]
fn read_active<R>(addr: usize, f: impl Fn(&LayerCoverage) -> R) -> R {
    let _guard = VetoLockGuard::acquire();
    // Safe: VetoLockGuard provides mutual exclusion across all readers and writers.
    match unsafe { &*VETO_SLOT.0.get() } {
        Some(active) if addr >= active.bead_lo && addr < active.bead_hi => f(&active.coverage),
        _ => f(&EMPTY_COVERAGE),
    }
}

#[cfg(test)]
fn read_active<R>(addr: usize, f: impl Fn(&LayerCoverage) -> R) -> R {
    let snapshot = TEST_VETO.with(|slot| slot.borrow().as_ref().map(alloc::rc::Rc::clone));
    match snapshot {
        Some(active) if addr >= active.bead_lo && addr < active.bead_hi => f(&active.coverage),
        _ => f(&EMPTY_COVERAGE),
    }
}

// A shared empty coverage so `read_active`'s no-coverage path can still call
// `f` uniformly (it never vetoes: `outer` is empty).
static EMPTY_COVERAGE: LayerCoverage = LayerCoverage {
    contours: Vec::new(),
    outer: Vec::new(),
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
            vertices: vec![bv(x0, y0), bv(x1, y1)],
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
        assert!(!VETO_LOCK.load(Ordering::Relaxed));
        let result = std::panic::catch_unwind(|| {
            let _guard = VetoLockGuard::acquire();
            assert!(VETO_LOCK.load(Ordering::Relaxed));
            panic!("exercise veto-lock unwinding");
        });
        assert!(result.is_err());
        assert!(!VETO_LOCK.load(Ordering::Relaxed));

        let guard = VetoLockGuard::acquire();
        assert!(VETO_LOCK.load(Ordering::Relaxed));
        drop(guard);
        assert!(!VETO_LOCK.load(Ordering::Relaxed));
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
