//! Pressure Advance (PA) Calibration Schedule Generator & Parabolic Vertex Fitter.
//!
//! Provides parameter generation for test lines and calibration towers, and fits
//! corner bulge measurements to a quadratic least-squares model to extract optimal $K^*$:
//! $$B(K) = a K^2 + b K + c \implies K^* = -\frac{b}{2a}$$

extern crate alloc;
use alloc::vec::Vec;
use vectra_core::math::abs_f64;

/// Single segment in a Pressure Advance line test pattern.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaLineSegment {
    pub line_index: usize,
    pub k_value: f32,
    pub start_x: f32,
    pub start_y: f32,
    pub end_x: f32,
    pub end_y: f32,
    pub slow_speed_mm_s: f32,
    pub fast_speed_mm_s: f32,
    pub accel_mm_s2: f32,
}

/// Height-band definition for a Pressure Advance calibration tower.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaTowerBand {
    pub band_index: usize,
    pub layer_start: usize,
    pub layer_end: usize,
    pub z_start_mm: f32,
    pub z_end_mm: f32,
    pub k_value: f32,
}

/// Generates a schedule of calibration test lines spaced parallel to each other.
///
/// Each line is printed with an incrementally higher pressure advance value $K \in [k_{\text{min}}, k_{\text{max}}]$.
pub fn generate_pa_line_schedule(
    k_min: f32,
    k_max: f32,
    steps: usize,
    start_xy: [f32; 2],
    line_length_mm: f32,
    spacing_mm: f32,
) -> Vec<PaLineSegment> {
    let num_steps = steps.max(2);
    let mut schedule = Vec::with_capacity(num_steps);

    let dk = (k_max - k_min) / (num_steps - 1) as f32;

    for i in 0..num_steps {
        let k = k_min + i as f32 * dk;
        let y = start_xy[1] + i as f32 * spacing_mm;

        schedule.push(PaLineSegment {
            line_index: i,
            k_value: k,
            start_x: start_xy[0],
            start_y: y,
            end_x: start_xy[0] + line_length_mm,
            end_y: y,
            slow_speed_mm_s: 20.0,
            fast_speed_mm_s: 100.0,
            accel_mm_s2: 5000.0,
        });
    }

    schedule
}

/// Generates a schedule of layer height bands for a Pressure Advance calibration tower.
///
/// $K$ increases uniformly across the vertical span from `k_min` to `k_max`.
pub fn generate_pa_tower_schedule(
    k_min: f32,
    k_max: f32,
    num_bands: usize,
    total_height_mm: f32,
    layer_height_mm: f32,
) -> Vec<PaTowerBand> {
    let bands = num_bands.max(2);
    let total_layers = ((total_height_mm / layer_height_mm.max(0.01)) as usize).max(bands);
    let layers_per_band = total_layers / bands;

    let dk = (k_max - k_min) / (bands - 1) as f32;
    let mut schedule = Vec::with_capacity(bands);

    for b in 0..bands {
        let layer_start = b * layers_per_band;
        let layer_end = if b == bands - 1 {
            total_layers
        } else {
            (b + 1) * layers_per_band
        };

        let z_start = layer_start as f32 * layer_height_mm;
        let z_end = layer_end as f32 * layer_height_mm;
        let k = k_min + b as f32 * dk;

        schedule.push(PaTowerBand {
            band_index: b,
            layer_start,
            layer_end,
            z_start_mm: z_start,
            z_end_mm: z_end,
            k_value: k,
        });
    }

    schedule
}

/// Fits measured corner bulge versus Pressure Advance parameter pairs $(K_i, B_i)$
/// to a quadratic model $B(K) = a K^2 + b K + c$ using least-squares, returning the
/// optimal vertex $K^* = -b / (2a)$ where corner deformation is minimized.
///
/// Falls back safely to minimum-bulge measurement if the quadratic fit is concave or ill-conditioned.
pub fn fit_pressure_advance(measurements: &[(f32, f32)]) -> f32 {
    if measurements.is_empty() {
        return 0.0;
    }
    if measurements.len() == 1 {
        return measurements[0].0.max(0.0);
    }
    if measurements.len() == 2 {
        let (k0, b0) = measurements[0];
        let (k1, b1) = measurements[1];
        return if b0 <= b1 { k0 } else { k1 }.max(0.0);
    }

    let mut min_k = f64::MAX;
    let mut max_k = f64::MIN;
    let mut best_measured_k = measurements[0].0 as f64;
    let mut min_measured_bulge = measurements[0].1 as f64;

    let mut sum_k4 = 0.0f64;
    let mut sum_k3 = 0.0f64;
    let mut sum_k2 = 0.0f64;
    let mut sum_k1 = 0.0f64;
    let n = measurements.len() as f64;

    let mut sum_k2_y = 0.0f64;
    let mut sum_k1_y = 0.0f64;
    let mut sum_y = 0.0f64;

    for &(k_f, y_f) in measurements {
        let k = k_f as f64;
        let y = y_f as f64;

        if k < min_k {
            min_k = k;
        }
        if k > max_k {
            max_k = k;
        }
        if y < min_measured_bulge {
            min_measured_bulge = y;
            best_measured_k = k;
        }

        let k2 = k * k;
        let k3 = k2 * k;
        let k4 = k3 * k;

        sum_k4 += k4;
        sum_k3 += k3;
        sum_k2 += k2;
        sum_k1 += k;

        sum_k2_y += k2 * y;
        sum_k1_y += k * y;
        sum_y += y;
    }

    // Solve 3x3 normal equations: M * [a, b, c]^T = R
    // [ sum_k4  sum_k3  sum_k2 ] [ a ]   [ sum_k2_y ]
    // [ sum_k3  sum_k2  sum_k1 ] [ b ] = [ sum_k1_y ]
    // [ sum_k2  sum_k1    N    ] [ c ]   [ sum_y    ]
    let m00 = sum_k4;
    let m01 = sum_k3;
    let m02 = sum_k2;
    let m10 = sum_k3;
    let m11 = sum_k2;
    let m12 = sum_k1;
    let m20 = sum_k2;
    let m21 = sum_k1;
    let m22 = n;

    let r0 = sum_k2_y;
    let r1 = sum_k1_y;
    let r2 = sum_y;

    let det_m = m00 * (m11 * m22 - m12 * m21)
        - m01 * (m10 * m22 - m12 * m20)
        + m02 * (m10 * m21 - m11 * m20);

    if abs_f64(det_m) < 1e-15 {
        return best_measured_k as f32;
    }

    let inv_det = 1.0 / det_m;

    let det_a = r0 * (m11 * m22 - m12 * m21)
        - m01 * (r1 * m22 - m12 * r2)
        + m02 * (r1 * m21 - m11 * r2);

    let det_b = m00 * (r1 * m22 - m12 * r2)
        - r0 * (m10 * m22 - m12 * m20)
        + m02 * (m10 * r2 - r1 * m20);

    let a = det_a * inv_det;
    let b = det_b * inv_det;

    // Check if quadratic is strictly convex (opens upward, minimum exists at vertex)
    if a > 1e-6 {
        let k_opt = -b / (2.0 * a);
        // Clamp to physical valid span of test data
        let clamped = k_opt.clamp(min_k, max_k);
        clamped as f32
    } else {
        // Concave or degenerate linear fit: return the measurement with minimum bulge
        best_measured_k as f32
    }
}
