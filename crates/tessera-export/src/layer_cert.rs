//! Stage A proof metrics (Q4/Q7 foundation): per-layer coverage certificates.
//!
//! Pure, deterministic `no_std`-compatible helpers for auditing whether
//! extrusion-bead envelopes cover the solid interior of a layer.
//!
//! * [`grid_audit`] turns aligned per-sample boolean masks into miss /
//!   phantom / double-coverage fractions. All divisions are guarded so the
//!   function can never return `NaN`.
//! * [`bead_envelope_covers`] is the point-to-segment predicate used to build
//!   the `covered` mask: a sample point is covered when its distance to the
//!   bead centreline segment is within `half_width` (+ 1e-9 tolerance).
//!
//! [`LayerSample`] / [`LayerCert`] are the record types the Q4/Q7 audit
//! pipeline fills in (Stage A only defines the shape; sampling lives
//! elsewhere).

use vectra_core::math::sqrt_f64;

/// One coverage probe sample on a layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerSample {
    /// Sample x position in mm.
    pub x: f64,
    /// Sample y position in mm.
    pub y: f64,
    /// Whether the bead envelope covers this sample.
    pub covered: bool,
    /// Whether two or more bead envelopes cover this sample.
    pub double_covered: bool,
    /// Whether this sample lies inside solid material.
    pub solid: bool,
}

/// Per-layer coverage certificate (Stage A proof metric record).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerCert {
    /// Zero-based layer index.
    pub layer_index: u32,
    /// Layer top height in mm.
    pub z_top_mm: f64,
    /// Layer height in mm.
    pub h_mm: f64,
    /// Fraction of solid samples not covered by any bead (`miss / solid`).
    pub miss_frac: f64,
    /// Phantom extrusion length proxy in mm (`phantom_frac * solid_len`
    /// convention decided by the caller; Stage A stores the raw length).
    pub phantom_len_mm: f64,
    /// Fraction of solid samples covered twice or more.
    pub double_frac: f64,
    /// Number of repair beads issued for this layer.
    pub repairs: usize,
}

/// Audit aligned per-sample masks into `(miss_frac, phantom_frac, double_frac)`.
///
/// * `miss` = `solid && !covered` count / `solid` count.
/// * `phantom` = `!solid && covered` count / total samples considered.
/// * `double` = `solid && double_covered` count / `solid` count.
///
/// Only the first `n = min(len)` entries of the three slices are considered,
/// so mismatched lengths audit their common prefix instead of panicking.
/// Empty input (or `n == 0`) returns `(0.0, 0.0, 0.0)`. A zero solid count
/// yields `miss = 0.0` and `double = 0.0` rather than `NaN`.
pub fn grid_audit(
    solid_inside: &[bool],
    covered: &[bool],
    double_covered: &[bool],
) -> (f64, f64, f64) {
    let mut n = solid_inside.len();
    if covered.len() < n {
        n = covered.len();
    }
    if double_covered.len() < n {
        n = double_covered.len();
    }
    if n == 0 {
        return (0.0, 0.0, 0.0);
    }
    let mut solid_count = 0u64;
    let mut miss_count = 0u64;
    let mut phantom_count = 0u64;
    let mut double_count = 0u64;
    let mut i = 0usize;
    while i < n {
        let solid = solid_inside[i];
        let cov = covered[i];
        let dbl = double_covered[i];
        if solid {
            solid_count += 1;
            if !cov {
                miss_count += 1;
            }
            if dbl {
                double_count += 1;
            }
        } else if cov {
            phantom_count += 1;
        }
        i += 1;
    }
    if solid_count == 0 {
        // No solid samples: miss/double are vacuous; phantom is still a
        // fraction of the total probe count.
        let phantom = (phantom_count as f64) / (n as f64);
        return (0.0, phantom, 0.0);
    }
    let miss = (miss_count as f64) / (solid_count as f64);
    let phantom = (phantom_count as f64) / (n as f64);
    let double = (double_count as f64) / (solid_count as f64);
    (miss, phantom, double)
}

/// Returns `true` when point `(px, py)` lies within `half_width` (+ 1e-9
/// tolerance) of the segment `a -> b`.
///
/// Robust degenerate handling: when `a == b` (zero-length segment) the test
/// degrades to point-to-point distance. The comparison is done on squared
/// distances so only one `sqrt` is needed, and a negative `half_width`
/// (beyond tolerance) never reports coverage.
pub fn bead_envelope_covers(
    px: f64,
    py: f64,
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
    half_width: f64,
) -> bool {
    let tol = half_width + 1e-9;
    if !(tol >= 0.0) {
        // Catches negative half_width past tolerance and NaN inputs:
        // NaN tolerance fails the `>=` check, so NaN never reports cover.
        return false;
    }
    let abx = bx - ax;
    let aby = by - ay;
    let len_sq = abx * abx + aby * aby;
    let dx;
    let dy;
    if len_sq == 0.0 {
        // Degenerate segment: distance to the single endpoint.
        dx = px - ax;
        dy = py - ay;
    } else {
        // Projection parameter t = dot(p - a, b - a) / |b - a|^2,
        // clamped to [0, 1] (segment, not infinite line).
        // Derivation: minimise |a + t(b - a) - p|^2 in t; the unconstrained
        // minimiser is the dot-product ratio, clamping picks the nearest
        // endpoint outside the segment span.
        let mut t = ((px - ax) * abx + (py - ay) * aby) / len_sq;
        if t < 0.0 {
            t = 0.0;
        } else if t > 1.0 {
            t = 1.0;
        }
        let cx = ax + t * abx;
        let cy = ay + t * aby;
        dx = px - cx;
        dy = py - cy;
    }
    let dist = sqrt_f64(dx * dx + dy * dy);
    dist <= tol
}

/// Returns `true` for wall-role tags (`Perimeter::*`): outer, inner, hole,
/// brick, overhang, and variable-width walls. Used by the Q4 audit to give
/// walls ownership of their band — solid skin is printed wall-to-wall and
/// bonds under the perimeters by design, so wall covers are excluded from the
/// `double` defect metric (which then scores non-wall spacing defects only).
pub fn is_wall_role(role_tag: &str) -> bool {
    role_tag.starts_with("Perimeter::")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_inputs_yield_zeros() {
        let (miss, phantom, double) = grid_audit(&[], &[], &[]);
        assert_eq!((miss, phantom, double), (0.0, 0.0, 0.0));
    }

    #[test]
    fn empty_solid_with_no_samples_is_zero_not_nan() {
        let (miss, phantom, double) = grid_audit(&[], &[], &[]);
        assert!(!miss.is_nan() && !phantom.is_nan() && !double.is_nan());
    }

    #[test]
    fn all_covered_gives_zero_miss() {
        let solid = [true, true, true, true];
        let covered = [true, true, true, true];
        let double = [false, false, false, false];
        let (miss, phantom, dbl) = grid_audit(&solid, &covered, &double);
        assert_eq!(miss, 0.0);
        assert_eq!(phantom, 0.0);
        assert_eq!(dbl, 0.0);
    }

    #[test]
    fn none_covered_gives_miss_one() {
        let solid = [true, true, true];
        let covered = [false, false, false];
        let double = [false, false, false];
        let (miss, phantom, dbl) = grid_audit(&solid, &covered, &double);
        assert_eq!(miss, 1.0);
        assert_eq!(phantom, 0.0);
        assert_eq!(dbl, 0.0);
    }

    #[test]
    fn partial_miss_and_phantom_fractions() {
        // 4 solid (1 missed), 2 void (1 phantom-covered) => n = 6.
        let solid = [true, true, true, true, false, false];
        let covered = [true, true, true, false, true, false];
        let double = [false; 6];
        let (miss, phantom, _) = grid_audit(&solid, &covered, &double);
        assert!((miss - 0.25).abs() < 1e-12, "miss = {miss}");
        assert!((phantom - (1.0 / 6.0)).abs() < 1e-12, "phantom = {phantom}");
    }

    #[test]
    fn double_counting_ratio_over_solid() {
        let solid = [true, true, true, true];
        let covered = [true, true, true, true];
        let double = [true, false, true, false];
        let (_, _, dbl) = grid_audit(&solid, &covered, &double);
        assert!((dbl - 0.5).abs() < 1e-12, "double = {dbl}");
    }

    #[test]
    fn is_wall_role_covers_every_perimeter_variant() {
        for tag in [
            "Perimeter::Outer",
            "Perimeter::Inner",
            "Perimeter::HoleOuter",
            "Perimeter::HoleInner",
            "Perimeter::BrickStaggeredFull",
            "Perimeter::BrickBaseHalf",
            "Perimeter::BrickTopFlushHalf",
            "Perimeter::Overhang::Severe",
            "Perimeter::VariableWidth",
        ] {
            assert!(is_wall_role(tag), "{tag} is a wall");
        }
        for tag in [
            "Skin::SolidTop",
            "Skin::TopSurface",
            "Skin::SolidBottom",
            "Infill::Solid",
            "Infill::Gyroid",
            "Bridge::Line",
            "Support::Interface",
            "Adhesion::Skirt",
            "Ironing::Pass",
            "",
        ] {
            assert!(!is_wall_role(tag), "{tag} is not a wall");
        }
    }

    #[test]
    fn no_solid_never_returns_nan() {
        let solid = [false, false];
        let covered = [true, false];
        let double = [false, false];
        let (miss, phantom, dbl) = grid_audit(&solid, &covered, &double);
        assert_eq!(miss, 0.0);
        assert!((phantom - 0.5).abs() < 1e-12);
        assert_eq!(dbl, 0.0);
        assert!(!miss.is_nan() && !phantom.is_nan() && !dbl.is_nan());
    }

    #[test]
    fn envelope_on_segment_reports_covered() {
        assert!(bead_envelope_covers(5.0, 0.0, 0.0, 0.0, 10.0, 0.0, 0.3));
        // Exactly on an endpoint.
        assert!(bead_envelope_covers(0.0, 0.0, 0.0, 0.0, 10.0, 0.0, 0.3));
        // On the centreline of a diagonal segment.
        assert!(bead_envelope_covers(1.0, 1.0, 0.0, 0.0, 2.0, 2.0, 0.3));
    }

    #[test]
    fn envelope_far_point_reports_uncovered() {
        assert!(!bead_envelope_covers(5.0, 5.0, 0.0, 0.0, 10.0, 0.0, 0.3));
        // Beyond the segment endpoint, outside the cap.
        assert!(!bead_envelope_covers(12.0, 0.0, 0.0, 0.0, 10.0, 0.0, 0.3));
    }

    #[test]
    fn envelope_degenerate_segment_near_reports_covered() {
        // Zero-length segment behaves as a point probe.
        assert!(bead_envelope_covers(3.0, 4.0, 3.0, 4.0, 3.0, 4.0, 0.3));
        assert!(bead_envelope_covers(3.1, 4.0, 3.0, 4.0, 3.0, 4.0, 0.3));
        assert!(!bead_envelope_covers(5.0, 4.0, 3.0, 4.0, 3.0, 4.0, 0.3));
    }

    #[test]
    fn envelope_boundary_tolerance() {
        // Point exactly at half_width must still count as covered.
        assert!(bead_envelope_covers(5.0, 0.3, 0.0, 0.0, 10.0, 0.0, 0.3));
        // Negative half width never covers a distant point.
        assert!(!bead_envelope_covers(5.0, 5.0, 0.0, 0.0, 10.0, 0.0, -0.5));
    }
}
