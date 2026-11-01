//! Bare-metal deterministic Q16.16 and Q32.32 fixed-point arithmetic for `no_std`.
//!
//! Provides overflow-safe fixed-point numeric primitives and 2D/3D vector spaces
//! for MCU step generation, kinematics integration, and high-frequency numerical loops
//! avoiding floating point non-determinism.

/// 32-bit signed fixed-point type with 16 integer bits and 16 fractional bits (Q16.16).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
#[repr(transparent)]
pub struct FixedQ16_16(pub i32);

/// 64-bit signed fixed-point type with 32 integer bits and 32 fractional bits (Q32.32).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
#[repr(transparent)]
pub struct FixedQ32_32(pub i64);

impl FixedQ16_16 {
    pub const ZERO: Self = Self(0);
    pub const ONE: Self = Self(1 << 16);
    pub const FRACTION_MASK: i32 = 0x0000_FFFF;
    pub const SCALE: f32 = 65536.0;

    #[inline(always)]
    pub const fn from_int(v: i32) -> Self {
        Self(v.saturating_mul(1 << 16))
    }

    #[inline(always)]
    pub const fn to_int(self) -> i32 {
        self.0 >> 16
    }

    #[inline(always)]
    pub fn from_f32(v: f32) -> Self {
        Self((v * Self::SCALE) as i32)
    }

    #[inline(always)]
    pub fn to_f32(self) -> f32 {
        self.0 as f32 / Self::SCALE
    }

    #[inline(always)]
    pub const fn saturating_add(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0))
    }

    #[inline(always)]
    pub const fn saturating_sub(self, other: Self) -> Self {
        Self(self.0.saturating_sub(other.0))
    }

    #[inline(always)]
    pub const fn mul_fixed(self, other: Self) -> Self {
        let prod = (self.0 as i64) * (other.0 as i64);
        let shifted = prod >> 16;
        if shifted > i32::MAX as i64 {
            Self(i32::MAX)
        } else if shifted < i32::MIN as i64 {
            Self(i32::MIN)
        } else {
            Self(shifted as i32)
        }
    }

    #[inline(always)]
    pub const fn div_fixed(self, other: Self) -> Self {
        if other.0 == 0 {
            if self.0 >= 0 {
                return Self(i32::MAX);
            } else {
                return Self(i32::MIN);
            }
        }
        let num = (self.0 as i64) << 16;
        let q = num / (other.0 as i64);
        if q > i32::MAX as i64 {
            Self(i32::MAX)
        } else if q < i32::MIN as i64 {
            Self(i32::MIN)
        } else {
            Self(q as i32)
        }
    }

    #[inline(always)]
    pub const fn abs(self) -> Self {
        Self(self.0.saturating_abs())
    }

    #[inline]
    pub fn sqrt_fixed(self) -> Self {
        if self.0 <= 0 {
            return Self(0);
        }
        // y = isqrt(self.0 << 16)
        let n = (self.0 as u64) << 16;
        let mut root: u64 = 0;
        let mut bit: u64 = 1 << 62;
        let mut rem = n;
        while bit > rem {
            bit >>= 2;
        }
        while bit != 0 {
            if rem >= root + bit {
                rem -= root + bit;
                root = (root >> 1) + bit;
            } else {
                root >>= 1;
            }
            bit >>= 2;
        }
        Self(root as i32)
    }
}

impl FixedQ32_32 {
    pub const ZERO: Self = Self(0);
    pub const ONE: Self = Self(1i64 << 32);
    pub const SCALE: f64 = 4294967296.0;

    #[inline(always)]
    pub const fn from_int(v: i64) -> Self {
        Self(v.saturating_mul(1i64 << 32))
    }

    #[inline(always)]
    pub const fn to_int(self) -> i64 {
        self.0 >> 32
    }

    #[inline(always)]
    pub fn from_f32(v: f32) -> Self {
        Self((v as f64 * Self::SCALE) as i64)
    }

    #[inline(always)]
    pub fn to_f32(self) -> f32 {
        (self.0 as f64 / Self::SCALE) as f32
    }

    #[inline(always)]
    pub fn from_f64(v: f64) -> Self {
        Self((v * Self::SCALE) as i64)
    }

    #[inline(always)]
    pub fn to_f64(self) -> f64 {
        self.0 as f64 / Self::SCALE
    }

    #[inline(always)]
    pub const fn saturating_add(self, other: Self) -> Self {
        Self(self.0.saturating_add(other.0))
    }

    #[inline(always)]
    pub const fn saturating_sub(self, other: Self) -> Self {
        Self(self.0.saturating_sub(other.0))
    }

    #[inline(always)]
    pub const fn mul_fixed(self, other: Self) -> Self {
        let prod = (self.0 as i128) * (other.0 as i128);
        let shifted = prod >> 32;
        if shifted > i64::MAX as i128 {
            Self(i64::MAX)
        } else if shifted < i64::MIN as i128 {
            Self(i64::MIN)
        } else {
            Self(shifted as i64)
        }
    }

    #[inline(always)]
    pub const fn div_fixed(self, other: Self) -> Self {
        if other.0 == 0 {
            if self.0 >= 0 {
                return Self(i64::MAX);
            } else {
                return Self(i64::MIN);
            }
        }
        let num = (self.0 as i128) << 32;
        let q = num / (other.0 as i128);
        if q > i64::MAX as i128 {
            Self(i64::MAX)
        } else if q < i64::MIN as i128 {
            Self(i64::MIN)
        } else {
            Self(q as i64)
        }
    }

    #[inline(always)]
    pub const fn abs(self) -> Self {
        Self(self.0.saturating_abs())
    }

    #[inline]
    pub fn sqrt_fixed(self) -> Self {
        if self.0 <= 0 {
            return Self(0);
        }
        let n = (self.0 as u128) << 32;
        let mut root: u128 = 0;
        let mut bit: u128 = 1 << 126;
        let mut rem = n;
        while bit > rem {
            bit >>= 2;
        }
        while bit != 0 {
            if rem >= root + bit {
                rem -= root + bit;
                root = (root >> 1) + bit;
            } else {
                root >>= 1;
            }
            bit >>= 2;
        }
        Self(root as i64)
    }
}

// Operator overloads for FixedQ16_16
impl core::ops::Add for FixedQ16_16 {
    type Output = Self;
    #[inline(always)]
    fn add(self, rhs: Self) -> Self {
        self.saturating_add(rhs)
    }
}

impl core::ops::Sub for FixedQ16_16 {
    type Output = Self;
    #[inline(always)]
    fn sub(self, rhs: Self) -> Self {
        self.saturating_sub(rhs)
    }
}

impl core::ops::Mul for FixedQ16_16 {
    type Output = Self;
    #[inline(always)]
    fn mul(self, rhs: Self) -> Self {
        self.mul_fixed(rhs)
    }
}

impl core::ops::Div for FixedQ16_16 {
    type Output = Self;
    #[inline(always)]
    fn div(self, rhs: Self) -> Self {
        self.div_fixed(rhs)
    }
}

impl core::ops::Neg for FixedQ16_16 {
    type Output = Self;
    #[inline(always)]
    fn neg(self) -> Self {
        Self(self.0.saturating_neg())
    }
}

// Operator overloads for FixedQ32_32
impl core::ops::Add for FixedQ32_32 {
    type Output = Self;
    #[inline(always)]
    fn add(self, rhs: Self) -> Self {
        self.saturating_add(rhs)
    }
}

impl core::ops::Sub for FixedQ32_32 {
    type Output = Self;
    #[inline(always)]
    fn sub(self, rhs: Self) -> Self {
        self.saturating_sub(rhs)
    }
}

impl core::ops::Mul for FixedQ32_32 {
    type Output = Self;
    #[inline(always)]
    fn mul(self, rhs: Self) -> Self {
        self.mul_fixed(rhs)
    }
}

impl core::ops::Div for FixedQ32_32 {
    type Output = Self;
    #[inline(always)]
    fn div(self, rhs: Self) -> Self {
        self.div_fixed(rhs)
    }
}

impl core::ops::Neg for FixedQ32_32 {
    type Output = Self;
    #[inline(always)]
    fn neg(self) -> Self {
        Self(self.0.saturating_neg())
    }
}

/// 2-dimensional vector with Q32.32 fixed-point components.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct FixedVec2Q32_32 {
    pub x: FixedQ32_32,
    pub y: FixedQ32_32,
}

impl FixedVec2Q32_32 {
    pub const ZERO: Self = Self {
        x: FixedQ32_32::ZERO,
        y: FixedQ32_32::ZERO,
    };

    #[inline(always)]
    pub const fn new(x: FixedQ32_32, y: FixedQ32_32) -> Self {
        Self { x, y }
    }

    #[inline(always)]
    pub fn from_f32(x: f32, y: f32) -> Self {
        Self {
            x: FixedQ32_32::from_f32(x),
            y: FixedQ32_32::from_f32(y),
        }
    }

    #[inline(always)]
    pub fn to_f32(self) -> (f32, f32) {
        (self.x.to_f32(), self.y.to_f32())
    }

    #[inline(always)]
    pub const fn saturating_add(self, other: Self) -> Self {
        Self {
            x: self.x.saturating_add(other.x),
            y: self.y.saturating_add(other.y),
        }
    }

    #[inline(always)]
    pub const fn saturating_sub(self, other: Self) -> Self {
        Self {
            x: self.x.saturating_sub(other.x),
            y: self.y.saturating_sub(other.y),
        }
    }

    #[inline(always)]
    pub const fn dot(self, other: Self) -> FixedQ32_32 {
        self.x
            .mul_fixed(other.x)
            .saturating_add(self.y.mul_fixed(other.y))
    }

    #[inline(always)]
    pub const fn magnitude_squared(self) -> FixedQ32_32 {
        self.dot(self)
    }

    #[inline]
    pub fn magnitude(self) -> FixedQ32_32 {
        self.magnitude_squared().sqrt_fixed()
    }

    #[inline(always)]
    pub const fn scale(self, scalar: FixedQ32_32) -> Self {
        Self {
            x: self.x.mul_fixed(scalar),
            y: self.y.mul_fixed(scalar),
        }
    }
}

/// 3-dimensional vector with Q32.32 fixed-point components.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct FixedVec3Q32_32 {
    pub x: FixedQ32_32,
    pub y: FixedQ32_32,
    pub z: FixedQ32_32,
}

impl FixedVec3Q32_32 {
    pub const ZERO: Self = Self {
        x: FixedQ32_32::ZERO,
        y: FixedQ32_32::ZERO,
        z: FixedQ32_32::ZERO,
    };

    #[inline(always)]
    pub const fn new(x: FixedQ32_32, y: FixedQ32_32, z: FixedQ32_32) -> Self {
        Self { x, y, z }
    }

    #[inline(always)]
    pub fn from_f32(x: f32, y: f32, z: f32) -> Self {
        Self {
            x: FixedQ32_32::from_f32(x),
            y: FixedQ32_32::from_f32(y),
            z: FixedQ32_32::from_f32(z),
        }
    }

    #[inline(always)]
    pub fn to_f32(self) -> (f32, f32, f32) {
        (self.x.to_f32(), self.y.to_f32(), self.z.to_f32())
    }

    #[inline(always)]
    pub const fn saturating_add(self, other: Self) -> Self {
        Self {
            x: self.x.saturating_add(other.x),
            y: self.y.saturating_add(other.y),
            z: self.z.saturating_add(other.z),
        }
    }

    #[inline(always)]
    pub const fn saturating_sub(self, other: Self) -> Self {
        Self {
            x: self.x.saturating_sub(other.x),
            y: self.y.saturating_sub(other.y),
            z: self.z.saturating_sub(other.z),
        }
    }

    #[inline(always)]
    pub const fn dot(self, other: Self) -> FixedQ32_32 {
        self.x
            .mul_fixed(other.x)
            .saturating_add(self.y.mul_fixed(other.y))
            .saturating_add(self.z.mul_fixed(other.z))
    }

    #[inline(always)]
    pub const fn magnitude_squared(self) -> FixedQ32_32 {
        self.dot(self)
    }

    #[inline]
    pub fn magnitude(self) -> FixedQ32_32 {
        self.magnitude_squared().sqrt_fixed()
    }

    #[inline(always)]
    pub const fn scale(self, scalar: FixedQ32_32) -> Self {
        Self {
            x: self.x.mul_fixed(scalar),
            y: self.y.mul_fixed(scalar),
            z: self.z.mul_fixed(scalar),
        }
    }
}
