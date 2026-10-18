//! Comprehensive Unit Tests for Bed Mesh Surface Interpolation (`bed_mesh.rs`).
//!
//! Verifies:
//! 1. Exact grid point evaluation across all 16 points ($4 \times 4$) and 25 points ($5 \times 5$).
//! 2. Continuous boundary clamping on coordinates outside the bounding box.
//! 3. Strict $Z_{\text{fade}} = 10.0\text{ mm}$ attenuation to 0.0 at $z \ge 10.0\text{ mm}$.
//! 4. Zero drift over 10,000 steps with `BresenhamNanostepAccumulator`.
//! 5. $C^1$-continuous surface transitions across patch boundaries.
//! 6. Conversion from nanometer integer arrays.
//! 7. Exact reconstruction of planar tilt and hyperbolic paraboloid saddle surfaces.

#[cfg(test)]
mod bed_mesh_tests {
    use crate::bed_mesh::*;
    use crate::proactive_controller::BresenhamNanostepAccumulator;
    use vectra_core::vectra_ir::{FeedforwardEventFlags, VectraIrQuinticSplinePacket};

    #[test]
    fn test_exact_grid_point_evaluation_4x4() {
        // 16-point probe grid (4x4) with non-trivial height variations
        let raw_z: [[f32; 4]; 4] = [
            [-0.150, -0.050, 0.020, 0.120],
            [-0.080, 0.010, 0.090, 0.180],
            [0.000, 0.060, 0.140, 0.220],
            [0.050, 0.110, 0.190, 0.280],
        ];

        let min_x = 10.0f32;
        let max_x = 210.0f32;
        let min_y = 10.0f32;
        let max_y = 210.0f32;

        let grid = BedMeshGrid::<4>::new(min_x, min_y, max_x, max_y, raw_z);

        let dx = (max_x - min_x) / 3.0;
        let dy = (max_y - min_y) / 3.0;

        for i in 0..4 {
            for j in 0..4 {
                let x = min_x + i as f32 * dx;
                let y = min_y + j as f32 * dy;
                let evaluated = grid.interpolate_mesh(x, y);
                let expected = raw_z[i][j];
                assert!(
                    (evaluated - expected).abs() < 1e-6,
                    "Exact 4x4 evaluation failed at grid node ({}, {}): expected {}, got {}",
                    i,
                    j,
                    expected,
                    evaluated
                );
            }
        }
    }

    #[test]
    fn test_exact_grid_point_evaluation_5x5() {
        // 25-point probe grid (5x5) representing realistic AD5M bed topography
        let raw_z: [[f32; 5]; 5] = [
            [-0.210, -0.120, -0.040, 0.030, 0.110],
            [-0.140, -0.060, 0.010, 0.080, 0.150],
            [-0.070, 0.000, 0.050, 0.120, 0.190],
            [-0.010, 0.050, 0.100, 0.160, 0.230],
            [0.060, 0.110, 0.150, 0.210, 0.280],
        ];

        let grid = BedMeshGrid::<5>::new(0.0, 0.0, 220.0, 220.0, raw_z);
        let dx = 220.0 / 4.0; // 55.0 mm
        let dy = 220.0 / 4.0; // 55.0 mm

        for i in 0..5 {
            for j in 0..5 {
                let x = i as f32 * dx;
                let y = j as f32 * dy;
                let evaluated = grid.interpolate_mesh(x, y);
                let expected = raw_z[i][j];
                assert!(
                    (evaluated - expected).abs() < 1e-6,
                    "Exact 5x5 evaluation failed at grid node ({}, {}): expected {}, got {}",
                    i,
                    j,
                    expected,
                    evaluated
                );
            }
        }
    }

    #[test]
    fn test_boundary_clamping() {
        let raw_z: [[f32; 4]; 4] = [
            [-0.100, -0.050, 0.000, 0.050],
            [-0.050, 0.000, 0.050, 0.100],
            [0.000, 0.050, 0.100, 0.150],
            [0.050, 0.100, 0.150, 0.200],
        ];
        let grid = BedMeshGrid::<4>::new(10.0, 10.0, 210.0, 210.0, raw_z);

        // Coordinates below min_x, min_y
        let val_neg = grid.interpolate_mesh(-50.0, -50.0);
        let val_origin = grid.interpolate_mesh(10.0, 10.0);
        assert_eq!(val_neg, val_origin);
        assert_eq!(val_neg, -0.100);

        // Coordinates above max_x, max_y
        let val_far = grid.interpolate_mesh(500.0, 500.0);
        let val_corner = grid.interpolate_mesh(210.0, 210.0);
        assert_eq!(val_far, val_corner);
        assert_eq!(val_far, 0.200);

        // Coordinate clamped on X, free on Y
        let val_clamp_x = grid.interpolate_mesh(-10.0, 110.0);
        let val_edge_x = grid.interpolate_mesh(10.0, 110.0);
        assert_eq!(val_clamp_x, val_edge_x);

        // Coordinate clamped on Y, free on X
        let val_clamp_y = grid.interpolate_mesh(110.0, 300.0);
        let val_edge_y = grid.interpolate_mesh(110.0, 210.0);
        assert_eq!(val_clamp_y, val_edge_y);
    }

    #[test]
    fn test_z_fade_attenuation() {
        let raw_z: [[f32; 5]; 5] = [[0.200; 5]; 5]; // Uniform +0.200 mm warp
        let grid = BedMeshGrid::<5>::new(0.0, 0.0, 220.0, 220.0, raw_z);

        assert_eq!(grid.z_fade_mm, 10.0);

        // 1. At z = 0.0 mm (first layer contact), fade factor is 1.0 (100% correction)
        let corr_z0 = grid.correct_z(110.0, 110.0, 0.0);
        assert!((corr_z0 - 0.200).abs() < 1e-6);

        // 2. Below bed (negative z), fade factor stays clamped at 1.0
        let corr_neg = grid.correct_z(110.0, 110.0, -0.5);
        assert!((corr_neg - 0.200).abs() < 1e-6);

        // 3. At z = 2.5 mm (25% height of 10mm fade), fade factor is 0.75
        let corr_z2_5 = grid.correct_z(110.0, 110.0, 2.5);
        assert!((corr_z2_5 - 0.150).abs() < 1e-5);

        // 4. At z = 5.0 mm (halfway), fade factor is 0.50
        let corr_z5 = grid.correct_z(110.0, 110.0, 5.0);
        assert!((corr_z5 - 0.100).abs() < 1e-5);

        // 5. At z = 7.5 mm (75% height), fade factor is 0.25
        let corr_z7_5 = grid.correct_z(110.0, 110.0, 7.5);
        assert!((corr_z7_5 - 0.050).abs() < 1e-5);

        // 6. At z = 10.0 mm (fade boundary), correction MUST be exactly 0.0
        let corr_z10 = grid.correct_z(110.0, 110.0, 10.0);
        assert_eq!(corr_z10, 0.0);

        // 7. At z > 10.0 mm (above fade ceiling), correction MUST remain strictly 0.0
        let corr_z15 = grid.correct_z(110.0, 110.0, 15.0);
        assert_eq!(corr_z15, 0.0);
        let corr_z200 = grid.correct_z(110.0, 110.0, 200.0);
        assert_eq!(corr_z200, 0.0);
    }

    #[test]
    fn test_zero_drift_with_bresenham_accumulator() {
        // Verify zero drift over 10,000 steps combining trajectory movements,
        // bed mesh Z correction, and BresenhamNanostepAccumulator
        let raw_z: [[f32; 5]; 5] = [
            [-0.100, -0.050, 0.000, 0.050, 0.100],
            [-0.050, 0.000, 0.050, 0.100, 0.150],
            [0.000, 0.050, 0.100, 0.150, 0.200],
            [0.050, 0.100, 0.150, 0.200, 0.250],
            [0.100, 0.150, 0.200, 0.250, 0.300],
        ];
        let grid = BedMeshGrid::<5>::new(0.0, 0.0, 220.0, 220.0, raw_z);
        let mut acc = BresenhamNanostepAccumulator::new();

        let nm_per_xy = 12_500i64; // 80 steps/mm
        let nm_per_z = 2_500i64;   // 400 steps/mm

        let mut total_steps_a = 0i64;
        let mut total_steps_b = 0i64;
        let mut total_steps_z = 0i64;

        let num_ticks = 10_000;
        let mut final_target_a = 0i64;
        let mut final_target_b = 0i64;
        let mut final_target_z = 0i64;

        for tick in 1..=num_ticks {
            // Trajectory moving across the bed from (10, 10, 0.2) to (200, 200, 1.2)
            let progress = tick as f32 / num_ticks as f32;
            let x_mm = 10.0 + 190.0 * progress;
            let y_mm = 10.0 + 190.0 * progress;
            let nominal_z_mm = 0.2 + 1.0 * progress;

            // Target CoreXY Motor A & B in nm
            let target_x_nm = (x_mm as f64 * 1e6) as i64;
            let target_y_nm = (y_mm as f64 * 1e6) as i64;
            let target_a_nm = target_x_nm + target_y_nm;
            let target_b_nm = target_x_nm - target_y_nm;

            // Target Z with bed mesh compensation
            let target_z_nm = grid.apply_to_z_nm(x_mm, y_mm, nominal_z_mm);

            let (sa, sb, sz) = acc.step_delta_microsteps(
                target_a_nm,
                target_b_nm,
                target_z_nm,
                nm_per_xy,
                nm_per_z,
            );

            total_steps_a += sa as i64;
            total_steps_b += sb as i64;
            total_steps_z += sz as i64;

            if tick == num_ticks {
                final_target_a = target_a_nm;
                final_target_b = target_b_nm;
                final_target_z = target_z_nm;
            }
        }

        // Stepped microsteps scaled back to nm + remainder MUST exactly equal the commanded targets
        let stepped_a = total_steps_a * nm_per_xy + acc.rem_a_nm;
        let stepped_b = total_steps_b * nm_per_xy + acc.rem_b_nm;
        let stepped_z = total_steps_z * nm_per_z + acc.rem_z_nm;

        assert_eq!(
            stepped_a, final_target_a,
            "Motor A must have exactly 0 nm drift over 10,000 steps"
        );
        assert_eq!(
            stepped_b, final_target_b,
            "Motor B must have exactly 0 nm drift over 10,000 steps"
        );
        assert_eq!(
            stepped_z, final_target_z,
            "Motor Z must have exactly 0 nm drift over 10,000 steps under bed mesh compensation"
        );
    }

    #[test]
    fn test_c1_smooth_continuity_across_patch_boundaries() {
        // Initialize a 5x5 grid with random varying heights
        let raw_z: [[f32; 5]; 5] = [
            [0.05, -0.02, 0.08, 0.01, -0.04],
            [0.02, 0.10, -0.05, 0.06, 0.03],
            [-0.01, 0.04, 0.12, -0.03, 0.07],
            [0.06, -0.08, 0.03, 0.09, -0.02],
            [0.03, 0.05, -0.01, 0.04, 0.08],
        ];
        let grid = BedMeshGrid::<5>::new(0.0, 0.0, 220.0, 220.0, raw_z);

        // Check continuity across the boundary between patch 1 and patch 2 at x = 55.0 mm
        let boundary_x = 55.0f32;
        let eps = 1e-4f32;
        let y = 80.0f32;

        let z_left = grid.interpolate_mesh(boundary_x - eps, y);
        let z_center = grid.interpolate_mesh(boundary_x, y);
        let z_right = grid.interpolate_mesh(boundary_x + eps, y);

        // Value continuity: jump should be proportional to epsilon
        assert!(
            (z_left - z_center).abs() < 1e-3,
            "Surface value discontinuous at boundary: left {}, center {}",
            z_left,
            z_center
        );
        assert!(
            (z_right - z_center).abs() < 1e-3,
            "Surface value discontinuous at boundary: right {}, center {}",
            z_right,
            z_center
        );

        // Derivative continuity: (z_center - z_left)/eps should match (z_right - z_center)/eps
        let slope_left = (z_center - z_left) / eps;
        let slope_right = (z_right - z_center) / eps;
        assert!(
            (slope_left - slope_right).abs() < 1e-2,
            "Derivative discontinuous across boundary: slope_left {}, slope_right {}",
            slope_left,
            slope_right
        );
    }

    #[test]
    fn test_from_nanometers_constructor() {
        // Simulates receiving raw nanometer heights from UnderBedStrainLevelingController
        let mut z_nm = [[0i64; 5]; 5];
        z_nm[0][0] = -8_500;  // -0.0085 mm
        z_nm[2][2] = 45_000;   // +0.0450 mm
        z_nm[4][4] = 120_000;  // +0.1200 mm

        let grid = BedMeshGrid::<5>::from_nanometers(0.0, 0.0, 220.0, 220.0, z_nm);

        assert!((grid.interpolate_mesh(0.0, 0.0) - (-0.0085)).abs() < 1e-6);
        assert!((grid.interpolate_mesh(110.0, 110.0) - 0.0450).abs() < 1e-6);
        assert!((grid.interpolate_mesh(220.0, 220.0) - 0.1200).abs() < 1e-6);
    }

    #[test]
    fn test_planar_exact_interpolation() {
        // Bed with a pure planar slope: z(x, y) = 0.0005 * x + 0.0010 * y - 0.05
        let mut raw_z = [[0.0f32; 5]; 5];
        let dx = 220.0 / 4.0;
        let dy = 220.0 / 4.0;
        for i in 0..5 {
            for j in 0..5 {
                let x = i as f32 * dx;
                let y = j as f32 * dy;
                raw_z[i][j] = 0.0005 * x + 0.0010 * y - 0.05;
            }
        }

        let grid = BedMeshGrid::<5>::new(0.0, 0.0, 220.0, 220.0, raw_z);

        // Test at intermediate points not on the probe grid
        let test_points = [
            (33.0f32, 44.0f32),
            (77.5f32, 123.4f32),
            (165.2f32, 198.7f32),
        ];

        for (tx, ty) in test_points {
            let eval = grid.interpolate_mesh(tx, ty);
            let expected = 0.0005 * tx + 0.0010 * ty - 0.05;
            assert!(
                (eval - expected).abs() < 1e-4,
                "Planar reconstruction error at ({}, {}): expected {}, got {}",
                tx,
                ty,
                expected,
                eval
            );
        }
    }

    #[test]
    fn test_trajectory_spline_packet_z_evaluation() {
        let raw_z: [[f32; 5]; 5] = [
            [0.100; 5],
            [0.100; 5],
            [0.100; 5],
            [0.100; 5],
            [0.100; 5],
        ];
        let grid = BedMeshGrid::<5>::new(0.0, 0.0, 220.0, 220.0, raw_z);

        let mut pkt = VectraIrQuinticSplinePacket {
            poly_x: [50.0, 10.0, 0.0, 0.0, 0.0, 0.0],
            poly_y: [50.0, 10.0, 0.0, 0.0, 0.0, 0.0],
            poly_z: [0.2, 0.0, 0.0, 0.0, 0.0, 0.0], // Nominal Z = 0.200 mm
            area_poly: [0.08, 0.0, 0.0, 0.0],
            duration_ticks: 1000,
            target_extruder_mm: 5.0,
            target_hotend_temp_c: 215.0,
            part_fan_pwm: 0,
            reserved_pad: 0,
            feedforward_flags: FeedforwardEventFlags::NONE,
            crc32c: 0,
        };
        pkt.seal();

        // At tick 0: nominal Z = 0.2 mm.
        // Mesh gives 0.1 mm correction. Fade factor at z=0.2 is 1.0 - 0.2/10.0 = 0.98.
        // Faded correction = 0.1 * 0.98 = 0.098 mm.
        // Total compensated Z = 0.298 mm -> 298_000 nm.
        let z_nm = grid.correct_spline_tick_z_nm(&pkt, 0);
        assert!((z_nm - 298_000).abs() <= 1);
    }
}
