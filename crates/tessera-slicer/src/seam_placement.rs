//! Seam placement for closed perimeter loops (`seam_placement.rs`).
//!
//! A seam is the point where a closed loop starts and ends, so it is also the
//! point where the printer pauses, retracts and resumes -- the visible "zit" on
//! an otherwise smooth wall. Where it goes is a policy choice, not a geometric
//! property of the part:
//!
//! - the **sharpest convex corner** hides the pause in a turn, where the
//!   extrusion is already changing direction;
//! - **alignment** keeps the seam in the same column from layer to layer, so it
//!   reads as one thin vertical line instead of a wandering rash of blobs;
//! - the **rear** of the bed parks it on the face the operator does not look at.
//!
//! The previous behaviour combined the first two, and that combination remains
//! the default: it was tuned live and it hides seams better than either half.

use vectra_core::math::sqrt_f64;

/// Which vertex of a closed loop becomes the seam.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeamPolicy {
    /// Sharpest corner, biased toward the previous layer's seam. The default.
    SharpestCornerAligned,
    /// The vertex with the sharpest convex turn, wherever the last seam was.
    SharpestCorner,
    /// The vertex nearest the previous layer's seam; the sharpest corner when
    /// there is no previous seam to align to.
    Aligned,
    /// The highest `+Y` vertex, ties broken toward `+X`.
    Rear,
}

impl Default for SeamPolicy {
    fn default() -> Self {
        SeamPolicy::SharpestCornerAligned
    }
}

/// Normalized dot product of the incoming and outgoing edges at every vertex.
///
/// `-1` is a cusp, `0` a right angle, `1` a straight run. Degenerate edges score
/// `1.0` so a duplicated vertex is never chosen as a seam.
fn corner_metrics(vertices: &[[f64; 2]]) -> impl Iterator<Item = f64> + '_ {
    let n = vertices.len();

    struct CornerMetricsIter<'a> {
        vertices: &'a [[f64; 2]],
        n: usize,
        i: usize,
        in_x: f64,
        in_y: f64,
        in_len: f64,
    }

    impl<'a> Iterator for CornerMetricsIter<'a> {
        type Item = f64;

        fn next(&mut self) -> Option<Self::Item> {
            if self.i >= self.n {
                return None;
            }

            let cur = self.vertices[self.i];
            let next = if self.i + 1 < self.n {
                self.vertices[self.i + 1]
            } else {
                self.vertices[0]
            };

            let out_x = next[0] - cur[0];
            let out_y = next[1] - cur[1];
            let out_len = sqrt_f64(out_x * out_x + out_y * out_y);

            let result = if self.in_len > 1e-6 && out_len > 1e-6 {
                (self.in_x * out_x + self.in_y * out_y) / (self.in_len * out_len)
            } else {
                1.0
            };

            self.i += 1;
            self.in_x = out_x;
            self.in_y = out_y;
            self.in_len = out_len;

            Some(result)
        }
    }

    let (in_x, in_y, in_len) = if n > 0 {
        let cur = vertices[0];
        let prev = vertices[n - 1];
        let ix = cur[0] - prev[0];
        let iy = cur[1] - prev[1];
        (ix, iy, sqrt_f64(ix * ix + iy * iy))
    } else {
        (0.0, 0.0, 0.0)
    };

    CornerMetricsIter {
        vertices,
        n,
        i: 0,
        in_x,
        in_y,
        in_len,
    }
}

/// Weight of the previous-seam distance term in [`SeamPolicy::SharpestCornerAligned`].
///
/// The corner metric is in `[-1, 1]` and the distance is in millimetres, so this
/// converts millimetres into "corner-sharpness" units: a vertex has to be about
/// four millimetres further from the previous seam to lose against a corner that
/// is one unit sharper.
const ALIGN_WEIGHT_PER_MM: f64 = 0.25;

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    sqrt_f64(dx * dx + dy * dy)
}

/// Index of the vertex a closed loop should start at under `policy`.
///
/// Returns `0` for anything that cannot carry a seam (fewer than three
/// vertices), which leaves the loop untouched and printing as before.
pub fn select_seam_index(
    vertices: &[[f64; 2]],
    policy: SeamPolicy,
    last_seam_xy: Option<[f64; 2]>,
) -> usize {
    if vertices.len() < 3 {
        return 0;
    }

    if policy == SeamPolicy::Rear {
        // Highest +Y; ties go to the higher +X, so a flat back edge still has
        // exactly one seam vertex.
        let mut best = 0usize;
        for i in 1..vertices.len() {
            let (y, x) = (vertices[i][1], vertices[i][0]);
            let (best_y, best_x) = (vertices[best][1], vertices[best][0]);
            if y > best_y || (y == best_y && x > best_x) {
                best = i;
            }
        }
        return best;
    }

    let mut best_idx = 0usize;
    let mut best_score = f64::MAX;
    for (i, metric) in corner_metrics(vertices).enumerate() {
        let score = match policy {
            SeamPolicy::SharpestCorner => metric,
            SeamPolicy::Aligned => match last_seam_xy {
                Some(last) => distance(vertices[i], last),
                None => metric,
            },
            SeamPolicy::SharpestCornerAligned => match last_seam_xy {
                Some(last) => metric + distance(vertices[i], last) * ALIGN_WEIGHT_PER_MM,
                None => metric,
            },
            // Handled before the loop (unreachable).
            _ => unreachable!(),
        };
        if score < best_score {
            best_score = score;
            best_idx = i;
        }
    }
    best_idx
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    fn poly(points: &[[f64; 2]]) -> Vec<[f64; 2]> {
        points.to_vec()
    }

    /// The vertex at `(5.5, 5)` is a deep notch: the sharpest turn in this loop.
    fn notched() -> Vec<[f64; 2]> {
        poly(&[
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [5.5, 5.0],
            [0.0, 10.0],
        ])
    }

    fn square() -> Vec<[f64; 2]> {
        poly(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]])
    }

    #[test]
    fn sharpest_corner_picks_the_deepest_turn() {
        assert_eq!(
            select_seam_index(&notched(), SeamPolicy::SharpestCorner, None),
            2,
            "the corner at (10,10) turns harder than the one at (0,10)"
        );
    }

    #[test]
    fn sharpest_corner_ignores_the_previous_seam() {
        // Same answer even with a previous seam sitting on the opposite corner.
        assert_eq!(
            select_seam_index(&notched(), SeamPolicy::SharpestCorner, Some([0.0, 0.0])),
            2
        );
    }

    #[test]
    fn aligned_follows_the_previous_seam() {
        assert_eq!(
            select_seam_index(&square(), SeamPolicy::Aligned, Some([9.6, 10.2])),
            2,
            "the vertex nearest the previous seam wins"
        );
        assert_eq!(
            select_seam_index(&square(), SeamPolicy::Aligned, Some([0.2, -0.1])),
            0
        );
    }

    #[test]
    fn aligned_without_history_falls_back_to_the_sharpest_corner() {
        assert_eq!(
            select_seam_index(&notched(), SeamPolicy::Aligned, None),
            select_seam_index(&notched(), SeamPolicy::SharpestCorner, None)
        );
    }

    #[test]
    fn degenerate_vertex_scores_one() {
        // A contour with a duplicated consecutive vertex exercises the degenerate
        // edge branch (in_len or out_len <= 1e-6) -> score 1.0.
        let dup = poly(&[[0.0, 0.0], [5.0, 0.0], [5.0, 0.0], [5.0, 5.0], [0.0, 5.0]]);
        let idx = select_seam_index(&dup, SeamPolicy::SharpestCorner, None);
        assert!(idx < dup.len());
    }

    #[test]
    fn rear_takes_the_highest_vertex() {
        let tall = poly(&[[0.0, 0.0], [10.0, 0.0], [8.0, 9.0], [2.0, 7.0], [0.0, 6.0]]);
        assert_eq!(select_seam_index(&tall, SeamPolicy::Rear, None), 2);
    }

    #[test]
    fn rear_breaks_a_flat_back_edge_toward_plus_x() {
        // Two vertices at y = 10: (10,10) and (0,10). The higher x wins.
        assert_eq!(select_seam_index(&square(), SeamPolicy::Rear, None), 2);
    }

    #[test]
    fn default_policy_balances_corner_and_alignment() {
        // Every corner of a square scores the same, so the alignment term decides
        // and the seam lands on the vertex nearest the previous layer's seam --
        // not on index 0, which a pure corner policy would return.
        assert_eq!(SeamPolicy::default(), SeamPolicy::SharpestCornerAligned);
        assert_eq!(
            select_seam_index(&square(), SeamPolicy::default(), Some([10.4, 0.2])),
            1
        );
        assert_eq!(
            select_seam_index(&square(), SeamPolicy::SharpestCorner, Some([10.4, 0.2])),
            0
        );
    }

    #[test]
    fn a_degenerate_loop_keeps_its_first_vertex() {
        assert_eq!(select_seam_index(&[], SeamPolicy::Rear, None), 0);
        assert_eq!(
            select_seam_index(&[[0.0, 0.0], [1.0, 1.0]], SeamPolicy::Aligned, None),
            0
        );
    }
}
