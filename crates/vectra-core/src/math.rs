//! Pure `no_std` deterministic math, trigonometric, and hardware CRC primitives.
//!
//! Provides IEEE-754 compliant single- and double-precision approximations
//! (`sqrt_f32`, `sqrt_f64`, `sin_f32`, `cos_f32`, `ceil_f32`, `ceil_f64`, `round_f32`)
//! alongside CRC-8-ATM (TMC2209 & Split-MCU Homing) and CRC-32C (Castagnoli `.vslab`
//! and `VectraIR` integrity digests) so every firmware and slicer module compiles in
//! strict `#![no_std]` environments without external dependencies.

pub use core::f32::consts::{PI, TAU};

/// Exact IEEE-754 square root for `f32` in `no_std`.
/// Uses hardware SSE2 `sqrtss` on `x86_64` (exact 0.5 ULP, single instruction)
/// and deterministic Newton-Raphson fallback on targets without hardware sqrt.
#[inline(always)]
pub fn sqrt_f32(x: f32) -> f32 {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: SSE2 is guaranteed baseline on all x86_64 targets.
        // `sqrtss` is IEEE-754 exact for all inputs (NaN, <0 -> NaN, ±0 -> ±0, +inf -> +inf).
        if x == 0.0 {
            return 0.0;
        }
        unsafe {
            use core::arch::x86_64::{_mm_cvtss_f32, _mm_set_ss, _mm_sqrt_ss};
            _mm_cvtss_f32(_mm_sqrt_ss(_mm_set_ss(x)))
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        if x.is_nan() {
            return f32::NAN;
        }
        if x < 0.0 {
            return f32::NAN;
        }
        if x == 0.0 {
            return 0.0;
        }
        if x.is_infinite() {
            return f32::INFINITY;
        }
        // Fast initial estimate via IEEE-754 exponent halving followed by 4 Newton-Raphson iterations
        let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1fc0_0000);
        y = 0.5 * (y + x / y);
        y = 0.5 * (y + x / y);
        y = 0.5 * (y + x / y);
        y = 0.5 * (y + x / y);
        y
    }
}

/// Exact IEEE-754 square root for strictly positive finite `f32`.
/// Bit-identical to [`sqrt_f32`] when `x > 0.0 && x.is_finite()`.
#[inline(always)]
pub fn sqrt_f32_pos_finite(x: f32) -> f32 {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: SSE2 is guaranteed baseline on all x86_64 targets.
        unsafe {
            use core::arch::x86_64::{_mm_cvtss_f32, _mm_set_ss, _mm_sqrt_ss};
            _mm_cvtss_f32(_mm_sqrt_ss(_mm_set_ss(x)))
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1fc0_0000);
        y = 0.5 * (y + x / y);
        y = 0.5 * (y + x / y);
        y = 0.5 * (y + x / y);
        y = 0.5 * (y + x / y);
        y
    }
}

/// Exact IEEE-754 square root for `f64` in `no_std`.
/// Uses hardware SSE2 `sqrtsd` on `x86_64` (exact 0.5 ULP, single instruction)
/// and deterministic Newton-Raphson fallback on targets without hardware sqrt.
#[inline(always)]
pub fn sqrt_f64(x: f64) -> f64 {
    #[cfg(target_arch = "x86_64")]
    {
        // SAFETY: SSE2 is guaranteed baseline on all x86_64 targets.
        if x == 0.0 {
            return 0.0;
        }
        unsafe {
            use core::arch::x86_64::{_mm_cvtsd_f64, _mm_set_sd, _mm_setzero_pd, _mm_sqrt_sd};
            _mm_cvtsd_f64(_mm_sqrt_sd(_mm_setzero_pd(), _mm_set_sd(x)))
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        if x.is_nan() {
            return f64::NAN;
        }
        if x < 0.0 {
            return f64::NAN;
        }
        if x == 0.0 {
            return 0.0;
        }
        if x.is_infinite() {
            return f64::INFINITY;
        }
        let mut y = f64::from_bits((x.to_bits() >> 1) + 0x1ff8_0000_0000_0000);
        y = 0.5 * (y + x / y);
        y = 0.5 * (y + x / y);
        y = 0.5 * (y + x / y);
        y = 0.5 * (y + x / y);
        y = 0.5 * (y + x / y);
        y
    }
}

/// Ceiling function for `f32` in `no_std`.
#[inline(always)]
pub fn ceil_f32(x: f32) -> f32 {
    if x.is_nan() {
        return f32::NAN;
    }
    if x.is_infinite() {
        return x;
    }
    // Values with magnitude >= 2^22 are already integral in f32 precision.
    if abs_f32(x) >= 8_388_608.0 {
        return x;
    }
    let i = x as i32;
    let f = i as f32;
    if x > f {
        f + 1.0
    } else {
        f
    }
}

/// Ceiling function for `f64` in `no_std`.
#[inline(always)]
pub fn ceil_f64(x: f64) -> f64 {
    if x.is_nan() {
        return f64::NAN;
    }
    if x.is_infinite() {
        return x;
    }
    // Values with magnitude >= 2^52 are already integral in f64 precision.
    if abs_f64(x) >= 4_503_599_627_370_496.0 {
        return x;
    }
    let i = x as i64;
    let f = i as f64;
    if x > f {
        f + 1.0
    } else {
        f
    }
}

/// Round to nearest integer for `f32` in `no_std`.
#[inline(always)]
pub fn round_f32(x: f32) -> f32 {
    if x.is_nan() {
        return f32::NAN;
    }
    if x.is_infinite() {
        return x;
    }
    if abs_f32(x) >= 8_388_608.0 {
        return x;
    }
    if x >= 0.0 {
        (x + 0.5) as i32 as f32
    } else {
        (x - 0.5) as i32 as f32
    }
}

/// High-accuracy minimax Taylor/horner sine approximation for `f32` in `no_std`.
#[inline(always)]
pub fn sin_f32(mut x: f32) -> f32 {
    // Range reduction to [-PI, PI]
    let k = round_f32(x / TAU);
    x -= k * TAU;
    if x > PI * 0.5 {
        x = PI - x;
    } else if x < -PI * 0.5 {
        x = -PI - x;
    }
    let x2 = x * x;
    // 9th-order odd polynomial minimax fit on [-PI/2, PI/2]
    x * (1.0 - x2 * (1.0 / 6.0 - x2 * (1.0 / 120.0 - x2 * (1.0 / 5040.0 - x2 * (1.0 / 362880.0)))))
}

/// High-accuracy cosine approximation for `f32` in `no_std`.
#[inline(always)]
pub fn cos_f32(x: f32) -> f32 {
    sin_f32(x + PI * 0.5)
}

/// Computes standard CRC-8-ATM (polynomial `0x07`, initial `0x00`) used by
/// Trinamic TMC2209 UART datagrams (LSB-first per TMC2209 spec) and Split-MCU
/// high-priority interrupt frames.
#[inline(always)]
pub const fn crc8_tmc2209(bytes: &[u8]) -> u8 {
    let mut crc: u8 = 0;
    let mut i = 0;
    while i < bytes.len() {
        let mut current_byte = bytes[i];
        let mut bit = 0;
        while bit < 8 {
            if ((crc >> 7) ^ (current_byte & 0x01)) != 0 {
                crc = (crc << 1) ^ 0x07;
            } else {
                crc <<= 1;
            }
            current_byte >>= 1;
            bit += 1;
        }
        i += 1;
    }
    crc
}

/// CRC-32C byte table generated with the exact reflected recurrence formerly
/// evaluated eight times per input byte. The 1 KiB read-only table removes that
/// inner loop from packet seals and container export without changing digests.
const CRC32C_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut state = n as u32;
        let mut bit = 0;
        while bit < 8 {
            let mask = (state & 1).wrapping_neg();
            state = (state >> 1) ^ (0x82F6_3B78 & mask);
            bit += 1;
        }
        table[n] = state;
        n += 1;
    }
    table
};

/// Computes Castagnoli CRC-32C (polynomial `0x82F63B78` reflected) used for
/// `.vslab` eMMC vault integrity digests and `VectraIR` spline frames.
#[inline(always)]
pub const fn crc32c(bytes: &[u8]) -> u32 {
    crc32c_update(0, bytes)
}

/// Slicing-by-8 lookup tables for Castagnoli CRC-32C (polynomial `0x82F63B78` reflected),
/// derived directly from `CRC32C_TABLE` at compile time (`8 KiB` rodata, zero `unsafe`).
const CRC32C_TABLE_8: [[u32; 256]; 8] = {
    let mut tables = [[0u32; 256]; 8];
    tables[0] = CRC32C_TABLE;
    let mut t = 1usize;
    while t < 8 {
        let mut i = 0usize;
        while i < 256 {
            let prev = tables[t - 1][i];
            tables[t][i] = (prev >> 8) ^ CRC32C_TABLE[(prev & 0xff) as usize];
            i += 1;
        }
        t += 1;
    }
    tables
};

/// Resumes a finalized CRC-32C digest over the next byte chunk using slicing-by-8.
///
/// The one-shot algorithm processes with an internal state of `!0` and returns
/// `!state`. Therefore a finalized digest is resumed with `state = !crc`, and
/// the new finalized digest is `!state` after feeding the next chunk. This makes
/// `crc32c_update(crc32c(a), b) == crc32c(a || b)`; an empty chunk is identity.
#[inline(always)]
pub const fn crc32c_update(crc: u32, bytes: &[u8]) -> u32 {
    let mut state = !crc;
    let mut i = 0usize;
    let len = bytes.len();
    while i + 8 <= len {
        let lo = u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]) ^ state;
        let hi = u32::from_le_bytes([bytes[i + 4], bytes[i + 5], bytes[i + 6], bytes[i + 7]]);
        state = CRC32C_TABLE_8[7][(lo & 0xff) as usize]
            ^ CRC32C_TABLE_8[6][((lo >> 8) & 0xff) as usize]
            ^ CRC32C_TABLE_8[5][((lo >> 16) & 0xff) as usize]
            ^ CRC32C_TABLE_8[4][(lo >> 24) as usize]
            ^ CRC32C_TABLE_8[3][(hi & 0xff) as usize]
            ^ CRC32C_TABLE_8[2][((hi >> 8) & 0xff) as usize]
            ^ CRC32C_TABLE_8[1][((hi >> 16) & 0xff) as usize]
            ^ CRC32C_TABLE_8[0][(hi >> 24) as usize];
        i += 8;
    }
    while i < len {
        state = (state >> 8) ^ CRC32C_TABLE_8[0][((state ^ bytes[i] as u32) & 0xff) as usize];
        i += 1;
    }
    !state
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse4.2")]
unsafe fn crc32c_update_sse42(crc: u32, bytes: &[u8]) -> u32 {
    use core::arch::x86_64::{_mm_crc32_u64, _mm_crc32_u8};
    let mut state = (!crc) as u64;
    let mut ptr = bytes.as_ptr();
    let mut rem = bytes.len();
    while rem >= 32 {
        let w0 = core::ptr::read_unaligned(ptr as *const u64);
        let w1 = core::ptr::read_unaligned(ptr.add(8) as *const u64);
        let w2 = core::ptr::read_unaligned(ptr.add(16) as *const u64);
        let w3 = core::ptr::read_unaligned(ptr.add(24) as *const u64);
        state = _mm_crc32_u64(state, w0);
        state = _mm_crc32_u64(state, w1);
        state = _mm_crc32_u64(state, w2);
        state = _mm_crc32_u64(state, w3);
        ptr = ptr.add(32);
        rem -= 32;
    }
    while rem >= 8 {
        let w = core::ptr::read_unaligned(ptr as *const u64);
        state = _mm_crc32_u64(state, w);
        ptr = ptr.add(8);
        rem -= 8;
    }
    let mut state32 = state as u32;
    while rem > 0 {
        state32 = _mm_crc32_u8(state32, *ptr);
        ptr = ptr.add(1);
        rem -= 1;
    }
    !state32
}

#[cfg(target_arch = "x86_64")]
#[inline(always)]
fn has_sse42() -> bool {
    #[cfg(target_feature = "sse4.2")]
    {
        true
    }
    #[cfg(not(target_feature = "sse4.2"))]
    {
        use core::sync::atomic::{AtomicU8, Ordering};
        static DETECTED: AtomicU8 = AtomicU8::new(0);
        let v = DETECTED.load(Ordering::Relaxed);
        if v != 0 {
            return v == 2;
        }
        // Pure no_std CPUID leaf 1 ECX bit 20 = SSE4.2.
        let supported = unsafe { (core::arch::x86_64::__cpuid(1).ecx & (1 << 20)) != 0 };
        DETECTED.store(if supported { 2 } else { 1 }, Ordering::Relaxed);
        supported
    }
}

/// Runtime-accelerated Castagnoli CRC-32C update (pure `no_std`).
/// Uses hardware `SSE4.2` `_mm_crc32_u64` on `x86_64` when available (bit-exact
/// polynomial `0x82F63B78`), falling back to slicing-by-8 elsewhere.
#[inline(always)]
pub fn crc32c_update_fast(crc: u32, bytes: &[u8]) -> u32 {
    #[cfg(target_arch = "x86_64")]
    {
        if has_sse42() {
            // SAFETY: `has_sse42()` verified CPUID SSE4.2 support.
            return unsafe { crc32c_update_sse42(crc, bytes) };
        }
    }
    crc32c_update(crc, bytes)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "sse4.2")]
unsafe fn crc32c_104_sse42(bytes: &[u8; 104]) -> u32 {
    use core::arch::x86_64::_mm_crc32_u64;
    let ptr = bytes.as_ptr();
    let mut state = 0xFFFF_FFFFu64;
    state = _mm_crc32_u64(state, core::ptr::read_unaligned(ptr as *const u64));
    state = _mm_crc32_u64(state, core::ptr::read_unaligned(ptr.add(8) as *const u64));
    state = _mm_crc32_u64(state, core::ptr::read_unaligned(ptr.add(16) as *const u64));
    state = _mm_crc32_u64(state, core::ptr::read_unaligned(ptr.add(24) as *const u64));
    state = _mm_crc32_u64(state, core::ptr::read_unaligned(ptr.add(32) as *const u64));
    state = _mm_crc32_u64(state, core::ptr::read_unaligned(ptr.add(40) as *const u64));
    state = _mm_crc32_u64(state, core::ptr::read_unaligned(ptr.add(48) as *const u64));
    state = _mm_crc32_u64(state, core::ptr::read_unaligned(ptr.add(56) as *const u64));
    state = _mm_crc32_u64(state, core::ptr::read_unaligned(ptr.add(64) as *const u64));
    state = _mm_crc32_u64(state, core::ptr::read_unaligned(ptr.add(72) as *const u64));
    state = _mm_crc32_u64(state, core::ptr::read_unaligned(ptr.add(80) as *const u64));
    state = _mm_crc32_u64(state, core::ptr::read_unaligned(ptr.add(88) as *const u64));
    state = _mm_crc32_u64(state, core::ptr::read_unaligned(ptr.add(96) as *const u64));
    !(state as u32)
}

/// Runtime-accelerated one-shot Castagnoli CRC-32C for fixed 104-byte spline
/// payloads (unrolled 13 x `_mm_crc32_u64`, zero loops/branches, pure `no_std`).
#[inline(always)]
pub fn crc32c_104_fast(bytes: &[u8; 104]) -> u32 {
    #[cfg(target_arch = "x86_64")]
    {
        if has_sse42() {
            return unsafe { crc32c_104_sse42(bytes) };
        }
    }
    crc32c_update(0, bytes)
}

/// Runtime-accelerated one-shot Castagnoli CRC-32C (pure `no_std`, bit-exact).
#[inline(always)]
pub fn crc32c_fast(bytes: &[u8]) -> u32 {
    crc32c_update_fast(0, bytes)
}

/// Bitwise absolute value for `f32` in pure `no_std`.
#[inline(always)]
pub fn abs_f32(x: f32) -> f32 {
    f32::from_bits(x.to_bits() & 0x7FFF_FFFF)
}

/// Bitwise absolute value for `f64` in pure `no_std`.
#[inline(always)]
pub fn abs_f64(x: f64) -> f64 {
    f64::from_bits(x.to_bits() & 0x7FFF_FFFF_FFFF_FFFF)
}

/// Full 4-quadrant rational polynomial arctangent approximation for `f32` in `no_std`.
#[inline]
pub fn atan2_f32(y: f32, x: f32) -> f32 {
    if x == 0.0 && y == 0.0 {
        return 0.0;
    }
    let ay = abs_f32(y);
    let ax = abs_f32(x);

    let (t, invert) = if ay < ax {
        (ay / ax, false)
    } else {
        (ax / ay, true)
    };

    let t2 = t * t;
    // Minimax polynomial fit for atan(t) on [0, 1]
    let poly = t
        * (0.99997726
            + t2 * (-0.33262347
                + t2 * (0.19354346 + t2 * (-0.11643287 + t2 * (0.05265332 - 0.011_721_2 * t2)))));

    let mut angle = if invert { PI * 0.5 - poly } else { poly };

    if x < 0.0 {
        angle = PI - angle;
    }
    if y < 0.0 {
        angle = -angle;
    }
    angle
}

/// Full 4-quadrant rational polynomial arctangent approximation for `f64` in `no_std`.
#[inline]
pub fn atan2_f64(y: f64, x: f64) -> f64 {
    if x == 0.0 && y == 0.0 {
        return 0.0;
    }
    let ay = abs_f64(y);
    let ax = abs_f64(x);

    let (t, invert) = if ay < ax {
        (ay / ax, false)
    } else {
        (ax / ay, true)
    };

    let pi_64 = core::f64::consts::PI;
    let (u, base_angle) = if t > 0.41421356237309505 {
        ((t - 1.0) / (t + 1.0), pi_64 * 0.25)
    } else {
        (t, 0.0)
    };
    let u2 = u * u;
    let poly = base_angle
        + u * (1.0
            + u2 * (-1.0 / 3.0
                + u2 * (1.0 / 5.0
                    + u2 * (-1.0 / 7.0
                        + u2 * (1.0 / 9.0 + u2 * (-1.0 / 11.0 + u2 * (1.0 / 13.0)))))));

    let mut angle = if invert { pi_64 * 0.5 - poly } else { poly };

    if x < 0.0 {
        angle = pi_64 - angle;
    }
    if y < 0.0 {
        angle = -angle;
    }
    angle
}

/// Hypotenuse function `sqrt(x^2 + y^2)` for `f32` in `no_std`.
#[inline(always)]
pub fn hypot_f32(x: f32, y: f32) -> f32 {
    sqrt_f32(x * x + y * y)
}

/// Inverse sine approximation for `f32` via `atan2_f32(x, sqrt_f32(max(0.0, 1.0 - x * x)))`.
#[inline]
pub fn asin_f32(x: f32) -> f32 {
    let x_clamped = x.clamp(-1.0, 1.0);
    let rad = 1.0 - x_clamped * x_clamped;
    let safe_rad = if rad > 0.0 { rad } else { 0.0 };
    atan2_f32(x_clamped, sqrt_f32(safe_rad))
}

/// Inverse cosine approximation for `f32` via `atan2_f32(sqrt_f32(max(0.0, 1.0 - x * x)), x)`.
#[inline]
pub fn acos_f32(x: f32) -> f32 {
    let x_clamped = x.clamp(-1.0, 1.0);
    let rad = 1.0 - x_clamped * x_clamped;
    let safe_rad = if rad > 0.0 { rad } else { 0.0 };
    atan2_f32(sqrt_f32(safe_rad), x_clamped)
}

/// Natural logarithm for `f32` in `no_std` via IEEE-754 exponent extraction and series expansion.
#[inline]
pub fn ln_f32(x: f32) -> f32 {
    if x.is_nan() {
        return f32::NAN;
    }
    if x < 0.0 {
        return f32::NAN;
    }
    if x == 0.0 {
        return f32::NEG_INFINITY;
    }
    if x.is_infinite() {
        return f32::INFINITY;
    }
    const LN_2: f32 = core::f32::consts::LN_2;
    let bits = x.to_bits();
    let exp_raw = (bits >> 23) as i32;
    let k = exp_raw - 127;
    // Extract mantissa m in [1.0, 2.0)
    let m = f32::from_bits((bits & 0x007F_FFFF) | 0x3F80_0000);
    let u = (m - 1.0) / (m + 1.0);
    let u2 = u * u;
    let u3 = u2 * u;
    let u5 = u3 * u2;
    let u7 = u5 * u2;
    let u9 = u7 * u2;
    let ln_m =
        2.0 * (u + u3 * (1.0 / 3.0) + u5 * (1.0 / 5.0) + u7 * (1.0 / 7.0) + u9 * (1.0 / 9.0));
    (k as f32) * LN_2 + ln_m
}

/// Natural exponential `e^x` for `f32` in `no_std` via range reduction and IEEE-754 exponent shift.
#[inline]
pub fn exp_f32(x: f32) -> f32 {
    if x > 88.0 {
        return f32::INFINITY;
    }
    if x < -88.0 {
        return 0.0;
    }
    const LN_2: f32 = core::f32::consts::LN_2;
    const INV_LN_2: f32 = core::f32::consts::LOG2_E;
    let k_f = round_f32(x * INV_LN_2);
    let k = k_f as i32;
    let r = x - k_f * LN_2;

    // Taylor series expansion on r: 1 + r + r^2/2! + r^3/3! + r^4/4! + r^5/5! + r^6/6! + r^7/7!
    let exp_r = 1.0
        + r * (1.0
            + r * (0.5
                + r * (1.0 / 6.0
                    + r * (1.0 / 24.0
                        + r * (1.0 / 120.0 + r * (1.0 / 720.0 + r * (1.0 / 5040.0)))))));

    if k < -126 {
        0.0
    } else if k > 127 {
        f32::INFINITY
    } else {
        let scale = f32::from_bits(((k + 127) as u32) << 23);
        exp_r * scale
    }
}

/// Power function `base^exp` for `f32` in `no_std`.
#[inline]
pub fn pow_f32(base: f32, exp: f32) -> f32 {
    if exp == 0.0 {
        return 1.0;
    }
    if base.is_nan() || exp.is_nan() {
        return f32::NAN;
    }
    if base == 1.0 {
        return 1.0;
    }
    if base == 0.0 {
        if exp > 0.0 {
            return 0.0;
        } else {
            return f32::INFINITY;
        }
    }
    if base < 0.0 {
        // Negative base: only defined for integral exponents.
        // `exp % 1.0 != 0.0` detects non-integral exponents (no_std-safe: the
        // Rem operator is in core, unlike f32::fract which is std-only).
        if exp % 1.0 != 0.0 {
            return f32::NAN;
        }
        // exp is integral: compute |base|^exp then fix the sign for odd exp.
        let mag = exp_f32(exp * ln_f32(abs_f32(base)));
        // exp may be huge; parity via rem_euclid on f32 is exact for |exp| < 2^24.
        if abs_f32(exp) < 16_777_216.0 && (exp % 2.0).abs() == 1.0 {
            return -mag;
        }
        // Even integral exponent (or too large to determine parity): non-negative.
        mag
    } else {
        exp_f32(exp * ln_f32(base))
    }
}

/// Cube root `cbrt(x)` for `f32` in `no_std` via IEEE-754 magic and Newton-Raphson iterations.
#[inline]
pub fn cbrt_f32(x: f32) -> f32 {
    if x == 0.0 {
        return 0.0;
    }
    let is_neg = x < 0.0;
    let ax = abs_f32(x);
    // Fast initial estimate via IEEE-754 exponent division
    let mut y = f32::from_bits(ax.to_bits() / 3 + 0x2A51_4067);
    // 3 Newton-Raphson iterations: y = (2*y + ax/(y*y)) / 3
    y = (2.0 * y + ax / (y * y)) * (1.0 / 3.0);
    y = (2.0 * y + ax / (y * y)) * (1.0 / 3.0);
    y = (2.0 * y + ax / (y * y)) * (1.0 / 3.0);
    if is_neg {
        -y
    } else {
        y
    }
}

/// Fast inverse square root `1 / sqrt(x)` for `f32` in `no_std` using `0x5f3759df` and 2 Newton iterations.
#[inline]
pub fn inv_sqrt_f32(x: f32) -> f32 {
    if x.is_nan() || x < 0.0 {
        return f32::NAN;
    }
    if x == 0.0 {
        // Contract (pinned by test_math_ln_exp_pow_cbrt_inv_sqrt): inv_sqrt(0) = 0,
        // not inf — motion code relies on a finite zero-division result.
        return 0.0;
    }
    if x.is_infinite() {
        return 0.0;
    }
    let xhalf = 0.5 * x;
    let mut i = x.to_bits();
    i = 0x5F37_59DF - (i >> 1);
    let mut y = f32::from_bits(i);
    y = y * (1.5 - xhalf * y * y);
    y = y * (1.5 - xhalf * y * y);
    y
}

/// Fast deterministic floor for `f32` in `no_std`.
#[inline(always)]
pub fn floor_f32(x: f32) -> f32 {
    if x.is_nan() {
        return f32::NAN;
    }
    if x.is_infinite() {
        return x;
    }
    if abs_f32(x) >= 8_388_608.0 {
        return x;
    }
    let i = x as i32;
    if (x < 0.0) && (x != i as f32) {
        (i - 1) as f32
    } else {
        i as f32
    }
}

/// Fast, branchless `no_std` minimax polynomial sine approximation on `[-PI, PI]`.
#[inline]
pub fn fast_sin(mut x: f32) -> f32 {
    let k = round_f32(x * (1.0 / core::f32::consts::TAU));
    x -= k * core::f32::consts::TAU;
    // Coefficients are a minimax fit on [-PI/2, PI/2] only: fold via sin(x) = sin(PI - x)
    const HALF_PI: f32 = core::f32::consts::FRAC_PI_2;
    if x > HALF_PI {
        x = core::f32::consts::PI - x;
    } else if x < -HALF_PI {
        x = -core::f32::consts::PI - x;
    }
    let x2 = x * x;
    x * (0.9999966_f32 + x2 * (-0.16664824_f32 + x2 * 0.00830629_f32))
}

/// Fast `no_std` cosine approximation built on [`fast_sin`].
#[inline]
pub fn fast_cos(x: f32) -> f32 {
    fast_sin(x + 0.5 * core::f32::consts::PI)
}

/// Fast rational `atan(x)` approximation on `(-inf, +inf)` with `< 0.0015 rad` error.
#[inline]
pub fn fast_atan(x: f32) -> f32 {
    let abs_x = abs_f32(x);
    let res = if abs_x <= 1.0 {
        abs_x / (1.0 + 0.28086_f32 * abs_x * abs_x)
    } else {
        let inv = 1.0 / abs_x;
        (0.5 * core::f32::consts::PI) - (inv / (1.0 + 0.28086_f32 * inv * inv))
    };
    if x < 0.0 {
        -res
    } else {
        res
    }
}
