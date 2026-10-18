//! Extrusion Multiplier (Flow Rate) Estimator & Caliper Outlier Filter.
//!
//! Evaluates measured single-wall perimeter bead thicknesses against nominal slicer
//! extrusion width $W_{\text{expected}}$ using median-of-$N$ outlier rejection, deriving
//! calibrated flow multipliers bounded strictly in $[0.85, 1.10]$:
//! $$\text{Multiplier}_{\text{new}} = \text{clamp}\left(\text{Multiplier}_{\text{current}} \cdot \frac{W_{\text{expected}}}{\bar{W}_{\text{inliers}}}, 0.85, 1.10\right)$$

extern crate alloc;
use alloc::vec::Vec;
use vectra_core::math::abs_f32;

/// Minimum allowable extrusion flow multiplier.
pub const MIN_EXTRUSION_MULTIPLIER: f32 = 0.85;
/// Maximum allowable extrusion flow multiplier.
pub const MAX_EXTRUSION_MULTIPLIER: f32 = 1.10;

/// Comprehensive result of flow rate estimation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlowCalibrationReport {
    /// Baseline extrusion multiplier used during calibration print (e.g. 1.00).
    pub current_multiplier: f32,
    /// Expected single-wall line width in mm (e.g. 0.40 mm or 0.45 mm).
    pub expected_thickness_mm: f32,
    /// Total count of valid physical measurement samples provided.
    pub raw_sample_count: usize,
    /// Count of samples retained after statistical outlier rejection.
    pub inlier_count: usize,
    /// Count of rejected outlier samples.
    pub outlier_count: usize,
    /// Filtered inlier mean thickness in mm.
    pub effective_thickness_mm: f32,
    /// Unclamped mathematical flow multiplier.
    pub unclamped_multiplier: f32,
    /// Recommended extrusion multiplier clamped within `[0.85, 1.10]`.
    pub recommended_multiplier: f32,
}

/// Estimates the optimal extrusion multiplier from caliper wall thickness measurements.
///
/// Filters physical measurement noise and user caliper slips using median absolute deviation
/// (MAD) outlier rejection, then computes the calibrated flow ratio and clamps to $[0.85, 1.10]$.
pub fn estimate_extrusion_multiplier(
    current_multiplier: f32,
    expected_thickness_mm: f32,
    measurements_mm: &[f32],
) -> FlowCalibrationReport {
    let curr_mult_safe = current_multiplier.clamp(0.5, 2.0);
    let exp_thick_safe = expected_thickness_mm.clamp(0.10, 2.0);

    // 1. Filter out non-positive, degenerate, or extreme readings
    let mut valid_samples: Vec<f32> = measurements_mm
        .iter()
        .copied()
        .filter(|&w| w > 0.05 && w < 5.0 && !w.is_nan())
        .collect();

    if valid_samples.is_empty() {
        let clamped = curr_mult_safe.clamp(MIN_EXTRUSION_MULTIPLIER, MAX_EXTRUSION_MULTIPLIER);
        return FlowCalibrationReport {
            current_multiplier: curr_mult_safe,
            expected_thickness_mm: exp_thick_safe,
            raw_sample_count: 0,
            inlier_count: 0,
            outlier_count: 0,
            effective_thickness_mm: exp_thick_safe,
            unclamped_multiplier: curr_mult_safe,
            recommended_multiplier: clamped,
        };
    }

    // Sort valid samples to compute median
    valid_samples.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));
    let n = valid_samples.len();
    let median = if n % 2 == 1 {
        valid_samples[n / 2]
    } else {
        0.5 * (valid_samples[n / 2 - 1] + valid_samples[n / 2])
    };

    // 2. Compute Median Absolute Deviation (MAD) for robust outlier detection
    let mut deviations: Vec<f32> = valid_samples
        .iter()
        .map(|&w| abs_f32(w - median))
        .collect();
    deviations.sort_by(|a, b| a.partial_cmp(b).unwrap_or(core::cmp::Ordering::Equal));

    let mad = if n % 2 == 1 {
        deviations[n / 2]
    } else {
        0.5 * (deviations[n / 2 - 1] + deviations[n / 2])
    };

    // Outlier rejection threshold: 2.5 * 1.4826 * MAD (approx 2.5-sigma equivalent)
    // with a minimum threshold floor of 0.04 mm to avoid over-filtering tight clusters
    let threshold = (3.5 * mad).max(0.04);

    let mut inliers = Vec::with_capacity(n);
    let mut outlier_count = 0usize;

    for &w in &valid_samples {
        if abs_f32(w - median) <= threshold {
            inliers.push(w);
        } else {
            outlier_count += 1;
        }
    }

    // Fallback if all samples were somehow flagged
    if inliers.is_empty() {
        inliers.push(median);
        outlier_count = n.saturating_sub(1);
    }

    let inlier_sum: f32 = inliers.iter().sum();
    let effective_thickness = inlier_sum / inliers.len() as f32;

    let unclamped_multiplier = if effective_thickness > 1e-4 {
        curr_mult_safe * (exp_thick_safe / effective_thickness)
    } else {
        curr_mult_safe
    };

    let recommended_multiplier =
        unclamped_multiplier.clamp(MIN_EXTRUSION_MULTIPLIER, MAX_EXTRUSION_MULTIPLIER);

    FlowCalibrationReport {
        current_multiplier: curr_mult_safe,
        expected_thickness_mm: exp_thick_safe,
        raw_sample_count: n,
        inlier_count: inliers.len(),
        outlier_count,
        effective_thickness_mm: effective_thickness,
        unclamped_multiplier,
        recommended_multiplier,
    }
}
