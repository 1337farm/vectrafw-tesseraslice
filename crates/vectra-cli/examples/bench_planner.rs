//! Host-side throughput benchmark for the lookahead B-spline solver
//! (FW-10 banded storage). Prints waypoints / solve time / ns per waypoint.
//!
//! Usage: cargo run -p vectra-cli --example bench_planner

use std::time::Instant;
use vectra_motion::lookahead_planner::solve_pentadiagonal_c4_bspline_segments;

fn main() {
    for &n in &[100usize, 500, 2000, 8000] {
        let wps: Vec<[f32; 3]> = (0..n)
            .map(|k| {
                [
                    k as f32 * 0.01,
                    (k as f32 * 0.01).sin(),
                    (k as f32 * 0.005).cos(),
                ]
            })
            .collect();
        // warmup + 3 timed runs, take min
        let mut best = f64::MAX;
        for _ in 0..4 {
            let t0 = Instant::now();
            let segs = solve_pentadiagonal_c4_bspline_segments(&wps);
            let dt = t0.elapsed().as_secs_f64();
            assert_eq!(segs.len(), n - 1);
            if dt < best {
                best = dt;
            }
        }
        println!(
            "waypoints={n:>5}  solve={:.3} ms  ({:.1} ns/waypoint, banded 13*(n+5) f64)",
            best * 1e3,
            best * 1e9 / n as f64
        );
    }
}
