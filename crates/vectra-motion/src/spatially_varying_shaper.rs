//! Spatially-Varying 2D CoreXY Modal Shaper & 4 kHz Skyhook Active Damping.
//!
//! Canonical re-export facade unifying Pillar 3 components from
//! [`crate::proactive_controller`], [`crate::input_shaper_bank`], and
//! [`crate::vibration_control`] so modal evaluation, centered ZVD tap
//! synthesis, and Skyhook biquad damping each live in one place.

pub use crate::input_shaper_bank::{
    compute_centered_zvd_sparse_taps, SPATIAL_FIR_HALF_DELAY as FIR_HALF_DELAY,
    SPATIAL_FIR_TAPS as FIR_TAPS,
};
pub use crate::proactive_controller::eval_corexy_spatial_modes;
pub use crate::vibration_control::{
    step_spatial_modal_shaper_and_skyhook, SpatialModalShaperState,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_corexy_spatial_modes_bed_corners_and_center() {
        let (f1_c, f2_c, c_th_c, s_th_c) = eval_corexy_spatial_modes(110.0, 110.0);
        assert!(
            (25.0..=95.0).contains(&f1_c),
            "Center f1 out of bounds: {}",
            f1_c
        );
        assert!(
            (20.0..=90.0).contains(&f2_c),
            "Center f2 out of bounds: {}",
            f2_c
        );
        let norm = c_th_c * c_th_c + s_th_c * s_th_c;
        assert!((norm - 1.0).abs() < 1e-4);

        // Corner test
        let (f1_corner, f2_corner, _, _) = eval_corexy_spatial_modes(10.0, 210.0);
        assert!(f1_corner > 0.0 && f2_corner > 0.0);
        assert!((f1_corner - f1_c).abs() > 0.5 || (f2_corner - f2_c).abs() > 0.5);
    }

    #[test]
    fn test_spatial_modal_shaper_step_glitch_free() {
        let mut state = SpatialModalShaperState::new();
        let v_in = [150.0, 100.0, 5.0, 2.5];

        let mut last_v = [0.0; 4];
        for tick in 0..120 {
            let x = 110.0 + (tick as f32) * 0.1;
            let y = 110.0 + (tick as f32) * 0.1;
            last_v = step_spatial_modal_shaper_and_skyhook(&mut state, x, y, v_in, [0.0, 0.0], 0.0);
        }

        assert!(last_v[0] > 0.0 && last_v[0] <= 160.0);
        assert!(last_v[1] > 0.0 && last_v[1] <= 110.0);
        assert_eq!(last_v[2], 5.0);
        assert_eq!(last_v[3], 2.5);
    }
}
