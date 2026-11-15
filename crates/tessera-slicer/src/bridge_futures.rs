//! Bridge futures F1-F4: NEW proof-gated plugins, default-off.
//!
//! Scaffold only — no wiring into the slicing pipeline, no behavior change to
//! existing bridge code. Each future is an isolated, unit-tested primitive:
//! - F1 `CounterboreSpan`: counterbore lip span descriptor (data only).
//! - F2 `order_outside_in` / `WaveOrder`: outside-in print order.
//! - F3 `TentSpec`: tent jot descriptor + validity gate.
//! - F4 `ArchSpec` / `arch_point`: shallow arch (rise/span <= 10%) + parabola.

extern crate alloc;
use alloc::vec::Vec;

/// F1: counterbore lip span descriptor (proof-gated, default-off).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CounterboreSpan {
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
    pub lip_depth_mm: f64,
}

/// F2: outside-in print order over `count` lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaveOrder {
    pub indices: Vec<usize>,
}

/// Returns indices [0, count-1, 1, count-2, ...] (outside-in alternation).
/// Empty => empty. Deterministic.
pub fn order_outside_in(count: usize) -> WaveOrder {
    let mut indices = Vec::with_capacity(count);
    let mut lo: usize = 0;
    let mut hi: usize = count;
    // hi is exclusive upper bound; loop while items remain.
    while lo < hi {
        indices.push(lo);
        lo += 1;
        if lo < hi {
            hi -= 1;
            indices.push(hi);
        }
    }
    WaveOrder { indices }
}

/// F3: tent jot descriptor (proof-gated, default-off).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TentSpec {
    pub jot_dia_mm: f64,
    pub lift_um: f64,
    pub apex_t: f64,
}

impl TentSpec {
    /// jot_dia 0.1..=0.6 mm, lift 0..=400 um, apex 0..=1.
    pub fn valid(&self) -> bool {
        (0.1..=0.6).contains(&self.jot_dia_mm)
            && (0.0..=400.0).contains(&self.lift_um)
            && (0.0..=1.0).contains(&self.apex_t)
    }
}

/// F4: shallow arch descriptor (proof-gated, default-off).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArchSpec {
    pub rise_mm: f64,
    pub span_mm: f64,
}

impl ArchSpec {
    /// rise >= 0, span > 0, rise/span <= 0.10.
    pub fn valid(&self) -> bool {
        if !(self.rise_mm >= 0.0) {
            return false;
        }
        if !(self.span_mm > 0.0) {
            return false;
        }
        self.rise_mm / self.span_mm <= 0.10
    }

    /// Apex height above baseline `z0`.
    pub fn apex_z(&self, z0: f64) -> f64 {
        z0 + self.rise_mm
    }
}

/// Parabola `z0 + 4*rise*t*(1-t)` for t in [0,1]; clamps t.
pub fn arch_point(t: f64, z0: f64, rise: f64) -> f64 {
    let tc = if t < 0.0 {
        0.0
    } else if t > 1.0 {
        1.0
    } else {
        t
    };
    z0 + 4.0 * rise * tc * (1.0 - tc)
}

/// F1 proof gate: counterbore lip shelf (center + z + lip radius).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LipShelf {
    pub cx: f64,
    pub cy: f64,
    pub z: f64,
    pub radius_mm: f64,
}

/// F1 proof gate: all lip pairs `i < j` with `|zi - zj| <= z_tol_mm` and
/// planar center distance in `(0, max_gap_mm]`.
/// Deterministic order (i ascending, j ascending). Empty input => empty.
pub fn find_counterbore_pairs(
    shelves: &[LipShelf],
    max_gap_mm: f64,
    z_tol_mm: f64,
) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for i in 0..shelves.len() {
        for j in (i + 1)..shelves.len() {
            let dz = (shelves[i].z - shelves[j].z).abs();
            if dz > z_tol_mm {
                continue;
            }
            let dx = shelves[i].cx - shelves[j].cx;
            let dy = shelves[i].cy - shelves[j].cy;
            let d = vectra_core::math::sqrt_f64(dx * dx + dy * dy);
            if d > 0.0 && d <= max_gap_mm {
                out.push((i, j));
            }
        }
    }
    out
}

/// F1 proof gate: build a [`CounterboreSpan`] from shelf centers `i`, `j`
/// with `lip_depth_mm` = min radii. `None` if either index is out of range.
pub fn lip_span(shelves: &[LipShelf], i: usize, j: usize) -> Option<CounterboreSpan> {
    if i >= shelves.len() || j >= shelves.len() {
        return None;
    }
    let a = shelves[i];
    let b = shelves[j];
    let lip = if a.radius_mm < b.radius_mm {
        a.radius_mm
    } else {
        b.radius_mm
    };
    Some(CounterboreSpan {
        x0: a.cx,
        y0: a.cy,
        x1: b.cx,
        y1: b.cy,
        lip_depth_mm: lip,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outside_in_empty() {
        assert_eq!(order_outside_in(0).indices, Vec::<usize>::new());
    }

    #[test]
    fn outside_in_single() {
        assert_eq!(order_outside_in(1).indices, alloc::vec![0]);
    }

    #[test]
    fn outside_in_five() {
        assert_eq!(order_outside_in(5).indices, alloc::vec![0, 4, 1, 3, 2]);
    }

    #[test]
    fn tent_valid_and_invalid() {
        let good = TentSpec {
            jot_dia_mm: 0.3,
            lift_um: 200.0,
            apex_t: 0.5,
        };
        assert!(good.valid());
        // Boundary values are valid.
        assert!(TentSpec {
            jot_dia_mm: 0.1,
            lift_um: 0.0,
            apex_t: 0.0
        }
        .valid());
        assert!(TentSpec {
            jot_dia_mm: 0.6,
            lift_um: 400.0,
            apex_t: 1.0
        }
        .valid());
        // Out-of-range cases are invalid.
        assert!(!TentSpec {
            jot_dia_mm: 0.05,
            lift_um: 200.0,
            apex_t: 0.5
        }
        .valid());
        assert!(!TentSpec {
            jot_dia_mm: 0.7,
            lift_um: 200.0,
            apex_t: 0.5
        }
        .valid());
        assert!(!TentSpec {
            jot_dia_mm: 0.3,
            lift_um: 401.0,
            apex_t: 0.5
        }
        .valid());
        assert!(!TentSpec {
            jot_dia_mm: 0.3,
            lift_um: -1.0,
            apex_t: 0.5
        }
        .valid());
        assert!(!TentSpec {
            jot_dia_mm: 0.3,
            lift_um: 200.0,
            apex_t: 1.5
        }
        .valid());
    }

    #[test]
    fn arch_valid_invalid_and_apex() {
        let good = ArchSpec {
            rise_mm: 1.0,
            span_mm: 20.0,
        };
        assert!(good.valid());
        assert!((good.apex_z(0.2) - 1.2).abs() < 1e-12);
        // Apex of parabola at t=0.5 equals z0+rise; endpoints equal z0.
        let z0 = 0.2;
        let rise = 1.0;
        assert!((arch_point(0.5, z0, rise) - (z0 + rise)).abs() < 1e-12);
        assert!((arch_point(0.0, z0, rise) - z0).abs() < 1e-12);
        assert!((arch_point(1.0, z0, rise) - z0).abs() < 1e-12);
        // Invalid: negative rise, non-positive span, rise/span > 10%.
        assert!(!ArchSpec {
            rise_mm: -0.5,
            span_mm: 20.0
        }
        .valid());
        assert!(!ArchSpec {
            rise_mm: 1.0,
            span_mm: 0.0
        }
        .valid());
        assert!(!ArchSpec {
            rise_mm: 3.0,
            span_mm: 20.0
        }
        .valid());
    }

    #[test]
    fn counterbore_pairs_empty() {
        let empty: alloc::vec::Vec<LipShelf> = alloc::vec::Vec::new();
        assert_eq!(
            find_counterbore_pairs(&empty, 5.0, 0.05),
            alloc::vec::Vec::new()
        );
    }

    #[test]
    fn counterbore_pairs_single() {
        let shelves = [LipShelf {
            cx: 0.0,
            cy: 0.0,
            z: 1.0,
            radius_mm: 2.0,
        }];
        assert!(find_counterbore_pairs(&shelves, 5.0, 0.05).is_empty());
    }

    #[test]
    fn counterbore_pairs_coplanar_within_gap() {
        let shelves = [
            LipShelf {
                cx: 0.0,
                cy: 0.0,
                z: 1.0,
                radius_mm: 2.0,
            },
            LipShelf {
                cx: 3.0,
                cy: 0.0,
                z: 1.0,
                radius_mm: 4.0,
            },
        ];
        assert_eq!(
            find_counterbore_pairs(&shelves, 5.0, 0.05),
            alloc::vec![(0, 1)]
        );
    }

    #[test]
    fn counterbore_pairs_z_mismatch() {
        let shelves = [
            LipShelf {
                cx: 0.0,
                cy: 0.0,
                z: 1.0,
                radius_mm: 2.0,
            },
            LipShelf {
                cx: 3.0,
                cy: 0.0,
                z: 1.5,
                radius_mm: 2.0,
            },
        ];
        assert!(find_counterbore_pairs(&shelves, 5.0, 0.05).is_empty());
    }

    #[test]
    fn counterbore_pairs_too_far() {
        let shelves = [
            LipShelf {
                cx: 0.0,
                cy: 0.0,
                z: 1.0,
                radius_mm: 2.0,
            },
            LipShelf {
                cx: 10.0,
                cy: 0.0,
                z: 1.0,
                radius_mm: 2.0,
            },
        ];
        assert!(find_counterbore_pairs(&shelves, 5.0, 0.05).is_empty());
    }

    #[test]
    fn lip_span_depths_and_bad_index() {
        let shelves = [
            LipShelf {
                cx: 0.0,
                cy: 1.0,
                z: 2.0,
                radius_mm: 2.0,
            },
            LipShelf {
                cx: 3.0,
                cy: 4.0,
                z: 2.0,
                radius_mm: 5.0,
            },
        ];
        let span = lip_span(&shelves, 0, 1).expect("valid indices must yield a span");
        assert!((span.x0 - 0.0).abs() < 1e-12);
        assert!((span.y0 - 1.0).abs() < 1e-12);
        assert!((span.x1 - 3.0).abs() < 1e-12);
        assert!((span.y1 - 4.0).abs() < 1e-12);
        assert!((span.lip_depth_mm - 2.0).abs() < 1e-12);
        // Reversed order takes the same min radius but swaps endpoints.
        let rev = lip_span(&shelves, 1, 0).expect("reversed indices must yield a span");
        assert!((rev.lip_depth_mm - 2.0).abs() < 1e-12);
        assert!((rev.x0 - 3.0).abs() < 1e-12);
        assert!(lip_span(&shelves, 0, 2).is_none());
        assert!(lip_span(&shelves, 2, 0).is_none());
    }
}
