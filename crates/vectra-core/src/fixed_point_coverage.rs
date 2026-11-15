//! Lean coverage for `vectra-core::fixed_point`: Q16.16 and Q32.32 saturating
//! arithmetic, div-by-zero, overflow saturation, sqrt, vector dot/magnitude/scale.

extern crate alloc;
use vectra_core::fixed_point::{FixedQ16_16, FixedQ32_32, FixedVec2Q32_32, FixedVec3Q32_32};
use vectra_core::math::{abs_f32, abs_f64};

fn q16_approx(a: FixedQ16_16, b: f32, tol: f32) -> bool {
    (a.to_f32() - b).abs() <= tol.max(1e-6)
}

fn q32_approx(a: FixedQ32_32, b: f32, tol: f32) -> bool {
    (a.to_f32() - b).abs() <= tol.max(1e-6)
}

// ---------------------------------------------------------------------------
// Q16.16 construction / conversion
// ---------------------------------------------------------------------------

#[test]
fn q16_from_int_and_to_int() {
    assert_eq!(FixedQ16_16::from_int(0).to_int(), 0);
    assert_eq!(FixedQ16_16::from_int(1).to_int(), 1);
    assert_eq!(FixedQ16_16::from_int(-1).to_int(), -1);
    assert_eq!(FixedQ16_16::from_int(100).to_int(), 100);
}

#[test]
fn q16_from_f32_and_to_f32_roundtrip() {
    let v = FixedQ16_16::from_f32(1.5);
    assert!(q16_approx(v, 1.5, 1e-4));
    let v2 = FixedQ16_16::from_f32(-2.25);
    assert!(q16_approx(v2, -2.25, 1e-3));
    // roundtrip: to_f32 of from_f32 is not exact due to quantization
    let back = v.to_f32();
    assert!((back - 1.5).abs() < 1e-4);
}

#[test]
fn q16_one_and_zero_constants() {
    assert_eq!(FixedQ16_16::ONE.to_int(), 1);
    assert_eq!(FixedQ16_16::ZERO.to_int(), 0);
}

// ---------------------------------------------------------------------------
// Q16.16 saturating add/sub
// ---------------------------------------------------------------------------

#[test]
fn q16_saturating_add_positive() {
    let a = FixedQ16_16::from_int(1);
    let b = FixedQ16_16::from_int(2);
    assert_eq!((a + b).to_int(), 3);
}

#[test]
fn q16_saturating_sub() {
    let a = FixedQ16_16::from_int(5);
    let b = FixedQ16_16::from_int(3);
    assert_eq!((a - b).to_int(), 2);
}

#[test]
fn q16_saturating_add_saturates_to_max() {
    let max = FixedQ16_16(i32::MAX);
    let one = FixedQ16_16::ONE;
    let r = max.saturating_add(one);
    assert_eq!(r.0, i32::MAX);
}

#[test]
fn q16_saturating_sub_saturates_to_min() {
    let min = FixedQ16_16(i32::MIN);
    let one = FixedQ16_16::ONE;
    let r = min.saturating_sub(one);
    assert_eq!(r.0, i32::MIN);
}

#[test]
fn q16_neg_saturates() {
    let min = FixedQ16_16(i32::MIN);
    let r = -min; // saturating_neg
    assert_eq!(r.0, i32::MAX);
}

// ---------------------------------------------------------------------------
// Q16.16 mul_fixed — overflow both directions
// ---------------------------------------------------------------------------

#[test]
fn q16_mul_fixed_basic() {
    let a = FixedQ16_16::from_int(2);
    let b = FixedQ16_16::from_int(3);
    assert_eq!(a.mul_fixed(b).to_int(), 6);
}

#[test]
fn q16_mul_fixed_fractional() {
    let a = FixedQ16_16::from_f32(1.5);
    let b = FixedQ16_16::from_f32(2.0);
    let prod = a.mul_fixed(b);
    assert!(q16_approx(prod, 3.0, 1e-3));
}

#[test]
fn q16_mul_fixed_overflow_positive_saturates() {
    let big = FixedQ16_16(i32::MAX / 2);
    let r = big.mul_fixed(big);
    assert_eq!(r.0, i32::MAX);
}

#[test]
fn q16_mul_fixed_overflow_negative_saturates() {
    let a = FixedQ16_16(i32::MIN / 2);
    let r = a.mul_fixed(a);
    assert_eq!(r.0, i32::MAX); // positive product, saturates to MAX
}

#[test]
fn q16_mul_fixed_negative_times_positive() {
    let a = FixedQ16_16::from_int(-2);
    let b = FixedQ16_16::from_int(3);
    assert_eq!(a.mul_fixed(b).to_int(), -6);
}

// ---------------------------------------------------------------------------
// Q16.16 div_fixed — by zero both signs, overflow
// ---------------------------------------------------------------------------

#[test]
fn q16_div_fixed_basic() {
    let a = FixedQ16_16::from_int(6);
    let b = FixedQ16_16::from_int(2);
    assert_eq!(a.div_fixed(b).to_int(), 3);
}

#[test]
fn q16_div_fixed_by_zero_positive_numerator_saturates_max() {
    let a = FixedQ16_16::from_int(5);
    let zero = FixedQ16_16::ZERO;
    assert_eq!(a.div_fixed(zero).0, i32::MAX);
}

#[test]
fn q16_div_fixed_by_zero_negative_numerator_saturates_min() {
    let a = FixedQ16_16::from_int(-5);
    let zero = FixedQ16_16::ZERO;
    assert_eq!(a.div_fixed(zero).0, i32::MIN);
}

#[test]
fn q16_div_fixed_by_zero_zero_numerator() {
    let zero = FixedQ16_16::ZERO;
    assert_eq!(zero.div_fixed(zero).0, i32::MAX);
}

#[test]
fn q16_abs() {
    assert_eq!(FixedQ16_16::from_int(5).abs().to_int(), 5);
    assert_eq!(FixedQ16_16::from_int(-5).abs().to_int(), 5);
    assert_eq!(FixedQ16_16::ZERO.abs().to_int(), 0);
}

// ---------------------------------------------------------------------------
// Q16.16 sqrt — zero, negative
// ---------------------------------------------------------------------------

#[test]
fn q16_sqrt_zero() {
    assert_eq!(FixedQ16_16::ZERO.sqrt_fixed().to_int(), 0);
}

#[test]
fn q16_sqrt_negative_is_zero() {
    assert_eq!(FixedQ16_16::from_int(-4).sqrt_fixed().to_int(), 0);
}

#[test]
fn q16_sqrt_positive() {
    let v = FixedQ16_16::from_f32(4.0);
    let r = v.sqrt_fixed();
    assert!(q16_approx(r, 2.0, 1e-2));
}

// ---------------------------------------------------------------------------
// Q32.32 construction / conversion
// ---------------------------------------------------------------------------

#[test]
fn q32_from_int_and_to_int() {
    assert_eq!(FixedQ32_32::from_int(0).to_int(), 0);
    assert_eq!(FixedQ32_32::from_int(100).to_int(), 100);
}

#[test]
fn q32_one_and_zero_constants() {
    assert_eq!(FixedQ32_32::ONE.to_int(), 1);
    assert_eq!(FixedQ32_32::ZERO.to_int(), 0);
}

#[test]
fn q32_from_f32_and_to_f32() {
    let v = FixedQ32_32::from_f32(1.5);
    assert!(abs_f32(v.to_f32() - 1.5) < 1e-6);
}

#[test]
fn q32_from_f64_and_to_f64() {
    let v = FixedQ32_32::from_f64(2.5);
    assert!(abs_f64(v.to_f64() - 2.5) < 1e-6);
}

// ---------------------------------------------------------------------------
// Q32.32 saturating ops
// ---------------------------------------------------------------------------

#[test]
fn q32_saturating_add() {
    let a = FixedQ32_32::from_int(1);
    let b = FixedQ32_32::from_int(2);
    assert_eq!((a + b).to_int(), 3);
}

#[test]
fn q32_saturating_add_saturates_max() {
    let max = FixedQ32_32(i64::MAX);
    let one = FixedQ32_32::ONE;
    assert_eq!(max.saturating_add(one).0, i64::MAX);
}

#[test]
fn q32_saturating_sub_saturates_min() {
    let min = FixedQ32_32(i64::MIN);
    let one = FixedQ32_32::ONE;
    assert_eq!(min.saturating_sub(one).0, i64::MIN);
}

#[test]
fn q32_abs() {
    assert_eq!(FixedQ32_32::from_int(-10).abs().to_int(), 10);
}

// ---------------------------------------------------------------------------
// Q32.32 mul_fixed overflow
// ---------------------------------------------------------------------------

#[test]
fn q32_mul_fixed_basic() {
    let a = FixedQ32_32::from_int(3);
    let b = FixedQ32_32::from_int(4);
    assert_eq!(a.mul_fixed(b).to_int(), 12);
}

#[test]
fn q32_mul_fixed_saturates_positive_overflow() {
    let big = FixedQ32_32(i64::MAX / 2);
    assert_eq!(big.mul_fixed(big).0, i64::MAX);
}

// ---------------------------------------------------------------------------
// Q32.32 div_fixed by zero
// ---------------------------------------------------------------------------

#[test]
fn q32_div_fixed_by_zero_positive_saturates_max() {
    assert_eq!(
        FixedQ32_32::from_int(5).div_fixed(FixedQ32_32::ZERO).0,
        i64::MAX
    );
}

#[test]
fn q32_div_fixed_by_zero_negative_saturates_min() {
    assert_eq!(
        FixedQ32_32::from_int(-5).div_fixed(FixedQ32_32::ZERO).0,
        i64::MIN
    );
}

// ---------------------------------------------------------------------------
// Q32.32 sqrt
// ---------------------------------------------------------------------------

#[test]
fn q32_sqrt_zero_and_negative() {
    assert_eq!(FixedQ32_32::ZERO.sqrt_fixed().to_int(), 0);
    assert_eq!(FixedQ32_32::from_int(-1).sqrt_fixed().to_int(), 0);
}

#[test]
fn q32_sqrt_positive() {
    let v = FixedQ32_32::from_f32(9.0);
    assert!(q32_approx(v.sqrt_fixed(), 3.0, 1e-2));
}

// ---------------------------------------------------------------------------
// FixedVec2Q32_32
// ---------------------------------------------------------------------------

#[test]
fn vec2_zero_default() {
    let v = FixedVec2Q32_32::default();
    assert_eq!(v.x, FixedQ32_32::ZERO);
    assert_eq!(v.y, FixedQ32_32::ZERO);
}

#[test]
fn vec2_new_from_f32() {
    let v = FixedVec2Q32_32::from_f32(1.0, 2.0);
    assert!(q32_approx(v.x, 1.0, 1e-5));
    assert!(q32_approx(v.y, 2.0, 1e-5));
}

#[test]
fn vec2_dot() {
    let a = FixedVec2Q32_32::from_f32(1.0, 2.0);
    let b = FixedVec2Q32_32::from_f32(3.0, 4.0);
    let d = a.dot(b);
    assert!(q32_approx(d, 1.0 * 3.0 + 2.0 * 4.0, 1e-3));
}

#[test]
fn vec2_magnitude_squared() {
    let v = FixedVec2Q32_32::from_f32(3.0, 4.0);
    let m = v.magnitude_squared();
    assert!(q32_approx(m, 25.0, 1e-3));
}

#[test]
fn vec2_magnitude() {
    let v = FixedVec2Q32_32::from_f32(3.0, 4.0);
    let m = v.magnitude();
    assert!(q32_approx(m, 5.0, 1e-2));
}

#[test]
fn vec2_scale() {
    let v = FixedVec2Q32_32::from_f32(1.0, 2.0);
    let s = FixedQ32_32::from_int(3);
    let r = v.scale(s);
    assert!(q32_approx(r.x, 3.0, 1e-3));
    assert!(q32_approx(r.y, 6.0, 1e-3));
}

#[test]
fn vec2_saturating_add_sub() {
    let a = FixedVec2Q32_32::from_f32(1.0, 2.0);
    let b = FixedVec2Q32_32::from_f32(3.0, 4.0);
    let sum = a.saturating_add(b);
    assert!(q32_approx(sum.x, 4.0, 1e-5));
    assert!(q32_approx(sum.y, 6.0, 1e-5));
    let diff = a.saturating_sub(b);
    assert!(q32_approx(diff.x, -2.0, 1e-5));
    assert!(q32_approx(diff.y, -2.0, 1e-5));
}

// ---------------------------------------------------------------------------
// FixedVec3Q32_32
// ---------------------------------------------------------------------------

#[test]
fn vec3_zero_default() {
    let v = FixedVec3Q32_32::default();
    assert_eq!(v.z, FixedQ32_32::ZERO);
}

#[test]
fn vec3_dot() {
    let a = FixedVec3Q32_32::from_f32(1.0, 2.0, 3.0);
    let b = FixedVec3Q32_32::from_f32(4.0, 5.0, 6.0);
    let d = a.dot(b);
    assert!(q32_approx(d, 1.0 * 4.0 + 2.0 * 5.0 + 3.0 * 6.0, 1e-3));
}

#[test]
fn vec3_magnitude() {
    let v = FixedVec3Q32_32::from_f32(1.0, 2.0, 2.0);
    assert!(q32_approx(v.magnitude(), 3.0, 1e-2));
}

#[test]
fn vec3_scale() {
    let v = FixedVec3Q32_32::from_f32(1.0, 1.0, 1.0);
    let r = v.scale(FixedQ32_32::from_int(2));
    assert!(q32_approx(r.x, 2.0, 1e-5));
    assert!(q32_approx(r.y, 2.0, 1e-5));
    assert!(q32_approx(r.z, 2.0, 1e-5));
}
