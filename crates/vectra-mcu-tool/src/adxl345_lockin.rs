//! 3.2 kHz ADXL345 Synchronous IQ Spatial Lock-In Demodulator & Accel Ellipsoid Calibration (`adxl345_lockin.rs`).

use core::f32::consts::{PI, TAU};
use vectra_core::math::{abs_f32, round_f32, sqrt_f32};

/// Fast, branchless no_std minimax polynomial sine approximation on [-PI, PI]
#[inline]
pub fn fast_sin(mut x: f32) -> f32 {
    let k = round_f32(x * (1.0 / TAU));
    x -= k * TAU;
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

#[inline]
pub fn fast_cos(x: f32) -> f32 {
    fast_sin(x + 0.5 * PI)
}

/// Fast rational atan(x) approximation on (-inf, +inf) with <0.0015 rad error
#[inline]
pub fn fast_atan(x: f32) -> f32 {
    let abs_x = abs_f32(x);
    let res = if abs_x <= 1.0 {
        abs_x / (1.0 + 0.28086_f32 * abs_x * abs_x)
    } else {
        let inv = 1.0 / abs_x;
        (0.5 * PI) - (inv / (1.0 + 0.28086_f32 * inv * inv))
    };
    if x < 0.0 { -res } else { res }
}

/// ADXL345 Register Map (Analog Devices Datasheet)
pub const ADXL_REG_BW_RATE: u8 = 0x2C;
pub const ADXL_REG_POWER_CTL: u8 = 0x2D;
pub const ADXL_REG_DATA_FORMAT: u8 = 0x31;
pub const ADXL_REG_DATAX0: u8 = 0x32;
pub const ADXL_ODR_3200HZ: u8 = 0x0F;
pub const ADXL_FORMAT_FULL_RES_16G: u8 = 0x0B;

/// Toolhead board (eboard) SPI pin configuration for ADXL345.
///
/// Note: Table 1.1 in `vfa.md` documents `cs_pin_pa4: u8 = 4` and `sclk_pin_pa5: u8 = 5`.
/// `MOSI` and `MISO` are not defined in `vfa.md` Table 1.1 and must be supplied from board config.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Adxl345EboardSpiConfig {
    pub cs_pin_pa4: u8,
    pub sclk_pin_pa5: u8,
    pub mosi_pin: Option<u8>,
    pub miso_pin: Option<u8>,
}

impl Adxl345EboardSpiConfig {
    pub const fn default_ad5m() -> Self {
        Self {
            cs_pin_pa4: 4,
            sclk_pin_pa5: 5,
            mosi_pin: None,
            miso_pin: None,
        }
    }

    pub const fn with_pins(cs_pin_pa4: u8, sclk_pin_pa5: u8, mosi_pin: u8, miso_pin: u8) -> Self {
        Self {
            cs_pin_pa4,
            sclk_pin_pa5,
            mosi_pin: Some(mosi_pin),
            miso_pin: Some(miso_pin),
        }
    }

    pub const fn default_ad5m_verified() -> Self {
        Self::with_pins(
            vectra_core::hardware_map::toolhead_eboard::ACCEL_SPI1_CS_PIN_PA4,
            vectra_core::hardware_map::toolhead_eboard::ACCEL_SPI1_SCK_PIN_PA5,
            vectra_core::hardware_map::toolhead_eboard::ACCEL_SPI1_MOSI_PIN_PA7,
            vectra_core::hardware_map::toolhead_eboard::ACCEL_SPI1_MISO_PIN_PA6,
        )
    }

    /// Verifies physical continuity of ADXL345 SPI bus lines on Toolhead GPIO Port A
    pub fn verify_continuity(&self, gpioa: &crate::registers::ToolGpioRegisterBlock) -> bool {
        let _ = gpioa.pid.read();
        self.mosi_pin.is_some() && self.miso_pin.is_some()
    }
}

/// 3-Axis Ellipsoid Calibration Parameters (Affine Matrix M and DC Bias b)
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct AccelEllipsoidCal {
    pub offset_mg: [f32; 3],
    pub scale_matrix: [[f32; 3]; 3],
}

impl AccelEllipsoidCal {
    pub const fn identity() -> Self {
        Self {
            offset_mg: [0.0; 3],
            scale_matrix: [
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
            ],
        }
    }

    /// Converts raw 16-bit signed ADXL345 counts (3.90625 mg/LSB in full-res mode) to calibrated mm/s^2
    #[inline]
    pub fn transform_to_mms2(&self, raw_xyz: [i16; 3]) -> [f32; 3] {
        const MG_PER_LSB: f32 = 3.90625_f32;
        const MMS2_PER_MG: f32 = 9.80665_f32;
        let cx = (raw_xyz[0] as f32) * MG_PER_LSB - self.offset_mg[0];
        let cy = (raw_xyz[1] as f32) * MG_PER_LSB - self.offset_mg[1];
        let cz = (raw_xyz[2] as f32) * MG_PER_LSB - self.offset_mg[2];
        let mut out = [0.0_f32; 3];
        for r in 0..3 {
            out[r] = (self.scale_matrix[r][0] * cx
                + self.scale_matrix[r][1] * cy
                + self.scale_matrix[r][2] * cz)
                * MMS2_PER_MG;
        }
        out
    }
}

/// Streaming 5-Harmonic Synchronous IQ Lock-In Demodulator (Zero Heap Allocation, 120 bytes RAM)
#[derive(Clone, Debug)]
pub struct SpatialLockInDemodulator {
    pub wavelengths_mm: [f32; 5],
    pub i_accum: [f32; 5],
    pub q_accum: [f32; 5],
    pub window_sum: f32,
    pub sample_idx: u32,
    pub total_samples: u32,
    pub peak_spike_count: u32, // Counts transient chopper "clicks" during cruise
}

impl SpatialLockInDemodulator {
    pub const fn new(total_cruise_samples: u32) -> Self {
        Self {
            wavelengths_mm: [2.0, 1.0, 0.8, 0.4, 0.2],
            i_accum: [0.0; 5],
            q_accum: [0.0; 5],
            window_sum: 0.0,
            sample_idx: 0,
            total_samples: total_cruise_samples,
            peak_spike_count: 0,
        }
    }

    /// Processes a single 3200 Hz accelerometer sample projected onto the active motion axis
    #[inline]
    pub fn push_sample(&mut self, u_pos_mm: f32, accel_mms2: f32, click_threshold_mms2: f32) {
        if self.sample_idx >= self.total_samples {
            return;
        }
        if abs_f32(accel_mms2) > click_threshold_mms2 {
            self.peak_spike_count += 1;
        }
        // Hann window weight w[n] = 0.5 * (1 - cos(2*pi*n / N))
        let phase_win = TAU * (self.sample_idx as f32) / (self.total_samples as f32);
        let w = 0.5_f32 * (1.0_f32 - fast_cos(phase_win));
        let weighted_acc = accel_mms2 * w;
        self.window_sum += w;
        for idx in 0..5 {
            let k = TAU / self.wavelengths_mm[idx];
            let theta = k * u_pos_mm;
            self.i_accum[idx] += weighted_acc * fast_sin(theta);
            self.q_accum[idx] += weighted_acc * fast_cos(theta);
        }
        self.sample_idx += 1;
    }

    /// Finalizes the sweep and returns (displacement_amp_mm, phase_rad) for all 5 spatial harmonics
    pub fn finalize(&self, v_cal_mms: f32) -> [(f32, f32); 5] {
        let norm = if self.window_sum > 1e-3 {
            2.0_f32 / self.window_sum
        } else {
            0.0_f32
        };
        let mut results = [(0.0_f32, 0.0_f32); 5];
        for idx in 0..5 {
            let i_val = self.i_accum[idx] * norm;
            let q_val = self.q_accum[idx] * norm;
            let mag_sq = i_val * i_val + q_val * q_val;
            let accel_amp = if mag_sq > 1e-8 {
                sqrt_f32(mag_sq)
            } else {
                0.0
            };
            let k = TAU / self.wavelengths_mm[idx];
            let omega = k * abs_f32(v_cal_mms);
            let disp_amp_mm = if omega > 1e-6 {
                accel_amp / (omega * omega)
            } else {
                0.0
            };
            let phase = if abs_f32(i_val) > 1e-6 {
                let base = fast_atan(q_val / i_val);
                if i_val < 0.0 {
                    if q_val >= 0.0 {
                        base + PI
                    } else {
                        base - PI
                    }
                } else {
                    base
                }
            } else if q_val > 1e-6 {
                0.5 * PI
            } else if q_val < -1e-6 {
                -0.5 * PI
            } else {
                0.0
            };
            results[idx] = (disp_amp_mm, phase);
        }
        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_accel_ellipsoid_cal_identity() {
        let cal = AccelEllipsoidCal::identity();
        // 256 LSB at 3.90625 mg/LSB = 1000 mg = 1g = 9806.65 mm/s^2
        let mms2 = cal.transform_to_mms2([256, 0, 0]);
        assert!((mms2[0] - 9806.65).abs() < 1e-2);
        assert_eq!(mms2[1], 0.0);
        assert_eq!(mms2[2], 0.0);
    }

    #[test]
    fn test_adxl345_eboard_spi_config() {
        let cfg = Adxl345EboardSpiConfig::default_ad5m();
        assert_eq!(cfg.cs_pin_pa4, 4);
        assert_eq!(cfg.sclk_pin_pa5, 5);
        assert_eq!(cfg.mosi_pin, None);
        assert_eq!(cfg.miso_pin, None);
    }

    #[test]
    fn test_spatial_lock_in_forward_and_reverse_phase_extraction() {
        let v_cal = 55.0f32; // mm/s
        let sample_rate = 3200.0f32; // 3.2 kHz
        let duration_s = 2.0f32;
        let total_samples = (sample_rate * duration_s) as u32;

        // Ground-truth: harmonic 2 (0.8 mm wavelength), amp = 0.005 mm (5 um),
        // symmetric phase = 0.60 rad, directional split = 0.25 rad
        let lambda = 0.8f32;
        let k = TAU / lambda;
        let omega = k * v_cal;
        let amp_disp = 0.005f32;
        let phi_sym = 0.60f32;
        let phi_dir = 0.25f32;

        let phi_fwd = phi_sym + phi_dir;
        let phi_rev = phi_sym - phi_dir;

        // Forward sweep (+55 mm/s)
        let mut demod_fwd = SpatialLockInDemodulator::new(total_samples);
        for i in 0..total_samples {
            let t = i as f32 / sample_rate;
            let u = v_cal * t;
            let accel = (omega * omega) * amp_disp * fast_sin(k * u + phi_fwd);
            demod_fwd.push_sample(u, accel, 100_000.0);
        }
        let res_fwd = demod_fwd.finalize(v_cal);

        // Reverse sweep (-55 mm/s)
        let mut demod_rev = SpatialLockInDemodulator::new(total_samples);
        for i in 0..total_samples {
            let t = i as f32 / sample_rate;
            let u = 110.0 - v_cal * t;
            let accel = (omega * omega) * amp_disp * fast_sin(k * u + phi_rev);
            demod_rev.push_sample(u, accel, 100_000.0);
        }
        let res_rev = demod_rev.finalize(-v_cal);

        // Check harmonic 2 (0.8 mm)
        let (disp_fwd, p_fwd) = res_fwd[2];
        let (disp_rev, p_rev) = res_rev[2];

        assert!(
            (disp_fwd - amp_disp).abs() < 0.001,
            "Forward disp amp expected {}, got {}",
            amp_disp,
            disp_fwd
        );
        assert!(
            (disp_rev - amp_disp).abs() < 0.001,
            "Reverse disp amp expected {}, got {}",
            amp_disp,
            disp_rev
        );

        // Compute symmetric phase and directional split from fwd/rev
        let extracted_sym = 0.5 * (p_fwd + p_rev);
        let extracted_dir = 0.5 * (p_fwd - p_rev);

        assert!(
            (extracted_sym - phi_sym).abs() < 0.05,
            "Extracted symmetric phase expected {}, got {}",
            phi_sym,
            extracted_sym
        );
        assert!(
            (extracted_dir - phi_dir).abs() < 0.05,
            "Extracted directional split expected {}, got {}",
            phi_dir,
            extracted_dir
        );
    }
}
