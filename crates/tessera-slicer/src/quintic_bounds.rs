//! Full-interval bounds for power-basis quintic packet axes.

const DEGREE: usize = 5;
// VectraIR stores coefficients and evaluates `u` as f32. Subdivision beyond the
// 24-bit f32 mantissa cannot resolve a distinct parameter interval near 1.0.
const MAX_DEPTH: u32 = f32::MANTISSA_DIGITS;

fn binomial(n: usize, k: usize) -> f64 {
    let mut value = 1.0f64;
    for i in 0..k {
        value *= (n - i) as f64;
        value /= (i + 1) as f64;
    }
    value
}

/// Converts p(u)=sum(a_k*u^k) to Bernstein coefficients on [0,1].
///
/// With p(u)=sum(b_j*B_j^5(u)), B_j^5=C(5,j)u^j(1-u)^(5-j),
/// coefficient matching gives b_j=sum(k=0..j) C(j,k)/C(5,k)*a_k.
fn bernstein_coefficients(power: &[f32; 6]) -> [f64; 6] {
    let mut b = [0.0f64; 6];
    for (j, out) in b.iter_mut().enumerate() {
        for (k, &a) in power.iter().enumerate().take(j + 1) {
            *out += binomial(j, k) / binomial(DEGREE, k) * a as f64;
        }
    }
    b
}

fn split_bernstein(b: &[f64; 6]) -> ([f64; 6], [f64; 6]) {
    let mut rows = [[0.0f64; 6]; 6];
    rows[0] = *b;
    for row in 1..=DEGREE {
        for col in 0..=(DEGREE - row) {
            rows[row][col] = 0.5 * (rows[row - 1][col] + rows[row - 1][col + 1]);
        }
    }
    let mut left = [0.0f64; 6];
    let mut right = [0.0f64; 6];
    for i in 0..=DEGREE {
        left[i] = rows[i][0];
        right[DEGREE - i] = rows[i][DEGREE - i];
    }
    (left, right)
}

fn eval(power: &[f32; 6], u: f64) -> f64 {
    power
        .iter()
        .rev()
        .fold(0.0f64, |value, &coefficient| value * u + coefficient as f64)
}

fn hull_outside(b: &[f64; 6], min: f64, max: f64) -> bool {
    b.iter()
        .any(|&value| !value.is_finite() || value < min || value > max)
}

fn outside_recursive(
    power: &[f32; 6],
    b: &[f64; 6],
    u0: f64,
    u1: f64,
    depth: u32,
    min: f64,
    max: f64,
) -> bool {
    // A Bernstein polynomial lies inside its control-point convex hull. An
    // entirely in-range hull is therefore a proof, not a sampling heuristic.
    if !hull_outside(b, min, max) {
        return false;
    }
    let mid = 0.5 * (u0 + u1);
    let value = eval(power, mid);
    if !value.is_finite() || value < min || value > max {
        return true;
    }
    if depth >= MAX_DEPTH || mid <= u0 || mid >= u1 {
        // The unresolved hull extends beyond the safety envelope at the finest
        // meaningful f32 parameter resolution. Conservatively retain the guard.
        return true;
    }
    let (left, right) = split_bernstein(b);
    outside_recursive(power, &left, u0, mid, depth + 1, min, max)
        || outside_recursive(power, &right, mid, u1, depth + 1, min, max)
}

/// Returns true when a quintic axis can leave `[min, max]` anywhere on `[0,1]`.
pub(crate) fn quintic_axis_outside(power: &[f32; 6], min: f64, max: f64) -> bool {
    if !min.is_finite() || !max.is_finite() || min > max {
        return true;
    }
    let start = eval(power, 0.0);
    let end = eval(power, 1.0);
    if !start.is_finite()
        || !end.is_finite()
        || start < min
        || start > max
        || end < min
        || end > max
    {
        return true;
    }
    let b = bernstein_coefficients(power);
    outside_recursive(power, &b, 0.0, 1.0, 0, min, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_to_bernstein_preserves_values() {
        let power = [0.0, 1.0, 0.0, 8.0, -14.0, 6.0];
        let b = bernstein_coefficients(&power);
        for i in 0..=16 {
            let u = i as f64 / 16.0;
            let bernstein = b
                .iter()
                .enumerate()
                .map(|(j, &coefficient)| {
                    coefficient
                        * binomial(DEGREE, j)
                        * u.powi(j as i32)
                        * (1.0 - u).powi((DEGREE - j) as i32)
                })
                .sum::<f64>();
            assert!((eval(&power, u) - bernstein).abs() < 1e-10);
        }
    }

    #[test]
    fn catches_overshoot_missed_by_endpoint_and_midpoint_samples() {
        let power = [0.0, 1.0, 0.0, 8.0, -14.0, 6.0];
        assert!((0.0..=1.0).contains(&eval(&power, 0.5)));
        assert!(quintic_axis_outside(&power, 0.0, 1.0));
    }

    #[test]
    fn accepts_curves_entirely_inside_the_envelope() {
        // p(u)=4u(1-u), whose maximum is exactly 1 at u=0.5.
        let power = [0.0, 4.0, -4.0, 0.0, 0.0, 0.0];
        assert!(!quintic_axis_outside(&power, 0.0, 1.0));
        let linear = [0.25, 0.5, 0.0, 0.0, 0.0, 0.0];
        assert!(!quintic_axis_outside(&linear, 0.0, 1.0));
    }

    #[test]
    fn rejects_nonfinite_and_invalid_inputs() {
        assert!(quintic_axis_outside(
            &[f32::NAN, 0.0, 0.0, 0.0, 0.0, 0.0],
            0.0,
            1.0
        ));
        assert!(quintic_axis_outside(&[0.0; 6], 1.0, 0.0));
    }
}
