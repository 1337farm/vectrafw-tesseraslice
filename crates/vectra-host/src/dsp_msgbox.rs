#![forbid(unsafe_code)]
//! Cadence HiFi4 DSP (@ 600 MHz) `MSGBOX` (`0x0300_3000`) & Closed-Loop RLS Resonance Tracker (`dsp_msgbox.rs`).
//!
//! Hardware Audit Invariant: The Allwinner T113-S3 bonds out a single Cadence HiFi4 DSP
//! operating at $600\text{ MHz}$ mapped via hardware Message Box (`MSGBOX` at `0x0300_3000`).
//!
//! Processing $3.2\text{ kHz}$ `LIS2DW12TR` accelerometer telemetry streamed from the Toolhead E-Board,
//! this module computes the real-time structural residual acceleration error vector:
//! $$\mathbf{e}_a[n] = \mathbf{a}_{\text{meas}}[n] - \ddot{\mathbf{q}}_{\text{ref}}[n]$$
//! and executes a Recursive Least Squares (RLS) system identification update with forgetting
//! factor $\lambda = 0.9995$ to track shifts in modal frequencies $\omega_x, \omega_y$ as
//! belt tension relaxes over thermal cycles.

use core::f32::consts::PI;
use vectra_core::hardware_map::t113_s3::MSGBOX_BASE;
use vectra_core::math::cos_f32;
use vectra_core::mmio::{MmioReg, ReadOnly, ReadWrite};

/// `MSGBOX` FIFO Status & Message Register Offsets (`0x0300_3000`).
pub const MSGBOX_FIFO_STATUS_OFFSET: usize = 0x0050;
pub const MSGBOX_MSG_STATUS_OFFSET: usize = 0x0070;
pub const MSGBOX_MSG_REG_OFFSET: usize = 0x0074;

/// Error returned when the HiFi4 DSP `MSGBOX` TX FIFO is full.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MsgBoxFull;

/// Owned singleton handle for Allwinner T113-S3 hardware `MSGBOX` channel 0.
///
/// Constructed exclusively inside `crate::registers::Peripherals::take()`.
pub struct HardwareMsgBox {
    pub fifo_status: MmioReg<u32, { MSGBOX_BASE + MSGBOX_FIFO_STATUS_OFFSET }, ReadOnly>,
    pub msg_status: MmioReg<u32, { MSGBOX_BASE + MSGBOX_MSG_STATUS_OFFSET }, ReadOnly>,
    pub msg_reg: MmioReg<u32, { MSGBOX_BASE + MSGBOX_MSG_REG_OFFSET }, ReadWrite>,
}

/// Cadence HiFi4 DSP Uncached Shared Memory Carve-Out Base (`0x47F8_0000`, 512 KB).
pub const HIFI4_DSP_UNCACHED_CARVEOUT_BASE: usize = 0x47F8_0000;
pub const HIFI4_DSP_UNCACHED_CARVEOUT_SIZE: usize = 512 * 1024;

/// Recursive Least Squares (RLS) Forgetting Factor ($\lambda = 0.9995$) for thermal belt drift tracking.
pub const RLS_FORGETTING_FACTOR_LAMBDA: f32 = 0.9995;

/// Closed-Loop HiFi4 DSP Residual Acceleration & RLS Modal Frequency Tracker.
#[derive(Clone, Copy, Debug)]
pub struct HiFi4DspRlsTracker {
    pub lambda: f32,
    pub est_fx_center_hz: f32,
    pub est_fy_center_hz: f32,
    pub cov_px: f32,
    pub cov_py: f32,
    pub last_residual_accel_mm_s2: [f32; 2],
}

impl HiFi4DspRlsTracker {
    pub const fn new_ad5m_default() -> Self {
        Self {
            lambda: RLS_FORGETTING_FACTOR_LAMBDA,
            est_fx_center_hz: 62.5,
            est_fy_center_hz: 47.0,
            cov_px: 1.0,
            cov_py: 1.0,
            last_residual_accel_mm_s2: [0.0; 2],
        }
    }

    /// Evaluates the structural residual acceleration error vector
    /// $\mathbf{e}_a[n] = \mathbf{a}_{\text{meas}}[n] - \ddot{\mathbf{q}}_{\text{ref}}[n]$
    /// and updates the RLS modal frequency estimates `(fx_hz, fy_hz)`.
    pub fn update_rls_sample(
        &mut self,
        a_meas_mm_s2: [f32; 2],
        q_ddot_ref_mm_s2: [f32; 2],
        observed_peak_fx_hz: f32,
        observed_peak_fy_hz: f32,
    ) -> (f32, f32) {
        let ex = a_meas_mm_s2[0] - q_ddot_ref_mm_s2[0];
        let ey = a_meas_mm_s2[1] - q_ddot_ref_mm_s2[1];
        self.last_residual_accel_mm_s2 = [ex, ey];

        // Scalar RLS parameter update with forgetting factor lambda = 0.9995
        let kx = self.cov_px / (self.lambda + self.cov_px);
        self.est_fx_center_hz += kx * (observed_peak_fx_hz - self.est_fx_center_hz);
        self.cov_px = (1.0 - kx) * self.cov_px / self.lambda;

        let ky = self.cov_py / (self.lambda + self.cov_py);
        self.est_fy_center_hz += ky * (observed_peak_fy_hz - self.est_fy_center_hz);
        self.cov_py = (1.0 - ky) * self.cov_py / self.lambda;

        self.est_fx_center_hz = self.est_fx_center_hz.clamp(35.0, 95.0);
        self.est_fy_center_hz = self.est_fy_center_hz.clamp(25.0, 80.0);

        (self.est_fx_center_hz, self.est_fy_center_hz)
    }

    /// Packs `(fx_center_hz, fy_center_hz)` into a 32-bit fixed-point word (`u16` centi-Hz each)
    /// for transmission across the hardware `MSGBOX` (`0x0300_3000`) between HiFi4 DSP and ARM Core 1.
    #[inline(always)]
    pub fn pack_msgbox_word(fx_hz: f32, fy_hz: f32) -> u32 {
        let fx_chz = (fx_hz.clamp(0.0, 650.0) * 100.0) as u16;
        let fy_chz = (fy_hz.clamp(0.0, 650.0) * 100.0) as u16;
        ((fx_chz as u32) << 16) | (fy_chz as u32)
    }

    /// Unpacks a 32-bit `MSGBOX` word into `(fx_center_hz, fy_center_hz)`.
    #[inline(always)]
    pub fn unpack_msgbox_word(word: u32) -> (f32, f32) {
        let fx_chz = (word >> 16) as u16;
        let fy_chz = (word & 0xFFFF) as u16;
        ((fx_chz as f32) * 0.01, (fy_chz as f32) * 0.01)
    }

    /// Writes a 32-bit message word to hardware `MSGBOX` channel 0 (`0x0300_3074`)
    /// after verifying the TX FIFO is not full (`FIFO_STATUS[0] == 0`).
    pub fn try_write_hardware_msgbox(
        msgbox: &mut HardwareMsgBox,
        word: u32,
    ) -> Result<(), MsgBoxFull> {
        if (msgbox.fifo_status.read() & 0x01) != 0 {
            return Err(MsgBoxFull);
        }
        msgbox.msg_reg.write(word);
        Ok(())
    }

    /// Polls hardware `MSGBOX` channel 0 and reads a pending 32-bit word from the HiFi4 DSP if available.
    pub fn poll_hardware_msgbox(msgbox: &HardwareMsgBox) -> Option<u32> {
        if (msgbox.msg_status.read() & 0x07) != 0 {
            Some(msgbox.msg_reg.read())
        } else {
            None
        }
    }
}

/// Sliding-Window Short-Time Fourier Transform (STFT) / Goertzel Spectral Peak Analyzer
/// running on the Cadence HiFi4 DSP (@ 600 MHz) over $3.2\text{ kHz}$ `LIS2DW12TR`
/// residual acceleration samples $\mathbf{e}_a[n] = \mathbf{a}_{\text{meas}}[n] - \ddot{\mathbf{q}}_{\text{ref}}[n]$.
pub struct StftSpectralPeakAnalyzer {
    pub window_ex: [f32; 256],
    pub window_ey: [f32; 256],
    pub write_idx: usize,
    pub sample_rate_hz: f32,
}

impl StftSpectralPeakAnalyzer {
    pub const WINDOW_LEN: usize = 256;

    pub const fn new_3200hz() -> Self {
        Self {
            window_ex: [0.0; 256],
            window_ey: [0.0; 256],
            write_idx: 0,
            sample_rate_hz: 3200.0,
        }
    }

    /// Pushes a new residual acceleration sample $\mathbf{e}_a[n] = (e_x, e_y)$ into the circular STFT window.
    #[inline(always)]
    pub fn push_residual_sample(&mut self, ex_mm_s2: f32, ey_mm_s2: f32) {
        self.window_ex[self.write_idx] = ex_mm_s2;
        self.window_ey[self.write_idx] = ey_mm_s2;
        self.write_idx = (self.write_idx + 1) & (Self::WINDOW_LEN - 1);
    }

    /// Evaluates the Goertzel spectral power at `target_freq_hz` across a 256-sample buffer.
    pub fn goertzel_power(
        samples: &[f32; 256],
        start_idx: usize,
        sample_rate_hz: f32,
        target_freq_hz: f32,
    ) -> f32 {
        let omega = 2.0 * PI * target_freq_hz / sample_rate_hz;
        let coeff = 2.0 * cos_f32(omega);
        let mut s_prev = 0.0f32;
        let mut s_prev2 = 0.0f32;

        for i in 0..Self::WINDOW_LEN {
            let idx = (start_idx + i) & (Self::WINDOW_LEN - 1);
            let s = samples[idx] + coeff * s_prev - s_prev2;
            s_prev2 = s_prev;
            s_prev = s;
        }
        (s_prev2 * s_prev2 + s_prev * s_prev - coeff * s_prev * s_prev2).max(0.0)
    }

    /// Sweeps the structural resonance band ($[30\text{ Hz}, 90\text{ Hz}]$ at $1.0\text{ Hz}$ resolution)
    /// using the Goertzel STFT bank to identify the dominant modal frequencies `(peak_fx_hz, peak_fy_hz)`
    /// and feeds them directly into `rls_tracker`.
    pub fn extract_peaks_and_update_rls(
        &self,
        rls_tracker: &mut HiFi4DspRlsTracker,
        latest_a_meas: [f32; 2],
        latest_q_ddot_ref: [f32; 2],
    ) -> (f32, f32) {
        let mut best_fx_hz = rls_tracker.est_fx_center_hz;
        let mut best_px = -1.0f32;
        let mut best_fy_hz = rls_tracker.est_fy_center_hz;
        let mut best_py = -1.0f32;

        for f_int in 20..=120 {
            let freq = f_int as f32;
            let px =
                Self::goertzel_power(&self.window_ex, self.write_idx, self.sample_rate_hz, freq);
            if px > best_px {
                best_px = px;
                best_fx_hz = freq;
            }
            let py =
                Self::goertzel_power(&self.window_ey, self.write_idx, self.sample_rate_hz, freq);
            if py > best_py {
                best_py = py;
                best_fy_hz = freq;
            }
        }

        rls_tracker.update_rls_sample(latest_a_meas, latest_q_ddot_ref, best_fx_hz, best_fy_hz)
    }
}
