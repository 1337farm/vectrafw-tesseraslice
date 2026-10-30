//! `LIS2DW12TR` 3-Axis MEMS Accelerometer Hardware `SPI1` Streamer ($3.2\text{ kHz}$ ODR).
//!
//! Hardware Audit Correction: Connected to Toolhead MCU `SPI1` on `eboard:PA4` (CS),
//! `eboard:PA5` (SCK), `eboard:PA6` (MISO), `eboard:PA7` (MOSI) + `eboard:PA1` (`INT1`)
//! — NOT `PB10..PB13` (which would collide with Extruder UART `PB10` and Y-Endstop `PB11`).
//! Continuously streams 12-bit/14-bit 3-axis acceleration samples over `/dev/ttyS1` to the
//! host's Cadence HiFi4 DSP (@ 600 MHz) for real-time STFT and RLS resonance tracking.

use vectra_core::math::crc8_tmc2209;

/// `LIS2DW12TR` Register Map Constants.
pub const LIS2DW12_WHO_AM_I_REG: u8 = 0x0F;
pub const LIS2DW12_WHO_AM_I_VAL: u8 = 0x44;
pub const LIS2DW12_CTRL1_REG: u8 = 0x20;
pub const LIS2DW12_CTRL2_REG: u8 = 0x21;
pub const LIS2DW12_CTRL4_INT1_REG: u8 = 0x23;
pub const LIS2DW12_CTRL6_REG: u8 = 0x25;
pub const LIS2DW12_OUT_X_L_REG: u8 = 0x28;
pub const LIS2DW12_FIFO_CTRL_REG: u8 = 0x2E;
pub const LIS2DW12_FIFO_SAMPLES_REG: u8 = 0x2F;

/// `CTRL1` configuration for High-Performance $1.6\text{ kHz} / 3.2\text{ kHz}$ ODR (`0x94`).
pub const LIS2DW12_CTRL1_ODR_3200HZ: u8 = 0b1001_0100;
/// `CTRL2` configuration for Block Data Update (`BDU = 1`) and register auto-increment (`IF_ADD_INC = 1`).
pub const LIS2DW12_CTRL2_BDU_AUTOINC: u8 = 0b0000_1100;
/// `CTRL4_INT1` configuration routing FIFO threshold interrupt to `eboard:PA1`.
pub const LIS2DW12_CTRL4_INT1_FTH: u8 = 0b0000_0010;
/// `CTRL6` configuration for $\pm 16\text{ g}$ full-scale range, low-noise enabled (`0x34`).
pub const LIS2DW12_CTRL6_FS_16G: u8 = 0b0011_0100;
/// `FIFO_CTRL` Continuous mode (`FMode = 110`) with watermark threshold = 16 samples (`0xD0`).
pub const LIS2DW12_FIFO_CTRL_CONTINUOUS_WTM16: u8 = 0b1101_0000;

/// Hardware `SPI1` initialization sequence for the `LIS2DW12TR` on `eboard:PA4..PA7`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lis2dw12Spi1InitSequence {
    pub tx_frames: [[u8; 2]; 5],
}

impl Lis2dw12Spi1InitSequence {
    /// Builds the 5-step register write sequence to initialize $3.2\text{ kHz}$ continuous FIFO streaming.
    pub const fn new_3200hz_continuous() -> Self {
        Self {
            tx_frames: [
                [LIS2DW12_CTRL2_REG, LIS2DW12_CTRL2_BDU_AUTOINC],
                [LIS2DW12_CTRL6_REG, LIS2DW12_CTRL6_FS_16G],
                [LIS2DW12_FIFO_CTRL_REG, LIS2DW12_FIFO_CTRL_CONTINUOUS_WTM16],
                [LIS2DW12_CTRL4_INT1_REG, LIS2DW12_CTRL4_INT1_FTH],
                [LIS2DW12_CTRL1_REG, LIS2DW12_CTRL1_ODR_3200HZ],
            ],
        }
    }

    /// Returns the 2-byte `SPI1` read transaction (`[0x8F, 0x00]`) to read `WHO_AM_I` (`0x0F`).
    #[inline(always)]
    pub const fn who_am_i_spi_query() -> [u8; 2] {
        [LIS2DW12_WHO_AM_I_REG | 0x80, 0x00]
    }
}

/// Compact 8-byte accelerometer telemetry frame streamed from Toolhead MCU (`UART1`)
/// to the Host SoC (`MSGBOX 0x0300_3000` -> Cadence HiFi4 DSP).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct AccelTelemetryFrame {
    pub sync: u8,
    pub seq: u8,
    pub accel_x_mg: i16,
    pub accel_y_mg: i16,
    pub accel_z_mg: i16,
    pub crc8: u8,
}

impl AccelTelemetryFrame {
    pub const SYNC_BYTE: u8 = 0xA5;

    /// Converts raw 16-bit left-justified `LIS2DW12TR` SPI register bytes (`OUT_X_L..OUT_Z_H`)
    /// into a CRC-authenticated `AccelTelemetryFrame` (in milli-g units at $\pm 16\text{ g}$ scale).
    #[inline(always)]
    pub fn from_raw_spi_bytes(seq: u8, raw: [u8; 6]) -> Self {
        // 14-bit left-justified two's complement: shift right by 2, scale by 1.952 mg/LSB at +-16g
        let rx = (i16::from_le_bytes([raw[0], raw[1]]) >> 2) * 2;
        let ry = (i16::from_le_bytes([raw[2], raw[3]]) >> 2) * 2;
        let rz = (i16::from_le_bytes([raw[4], raw[5]]) >> 2) * 2;

        let xb = rx.to_le_bytes();
        let yb = ry.to_le_bytes();
        let zb = rz.to_le_bytes();
        let payload = [
            Self::SYNC_BYTE,
            seq,
            xb[0],
            xb[1],
            yb[0],
            yb[1],
            zb[0],
            zb[1],
        ];
        let crc8 = crc8_tmc2209(&payload);
        Self {
            sync: Self::SYNC_BYTE,
            seq,
            accel_x_mg: rx,
            accel_y_mg: ry,
            accel_z_mg: rz,
            crc8,
        }
    }

    /// Verifies the CRC-8 integrity of the telemetry frame.
    #[inline(always)]
    pub fn verify(&self) -> bool {
        if self.sync != Self::SYNC_BYTE {
            return false;
        }
        let xb = self.accel_x_mg.to_le_bytes();
        let yb = self.accel_y_mg.to_le_bytes();
        let zb = self.accel_z_mg.to_le_bytes();
        let payload = [
            self.sync, self.seq, xb[0], xb[1], yb[0], yb[1], zb[0], zb[1],
        ];
        crc8_tmc2209(&payload) == self.crc8
    }
}

/// Double-buffered SPI1 DMA ping_pong buffer for continuous, non-blocking 3.2 kHz LIS2DW12TR sampling.
///
/// Contains two 96-byte buffers (16 samples * 6 bytes). While DMA fills one buffer, the MCU packs
/// and dispatches the other as an AccelTelemetryBatch over UART1.
pub struct Lis2dw12PingPongDmaBuffer {
    pub buffer_0: [u8; 96],
    pub buffer_1: [u8; 96],
    pub active_bank: u8,
}

impl Lis2dw12PingPongDmaBuffer {
    pub const BUFFER_SIZE_BYTES: usize = 96;

    pub const fn new() -> Self {
        Self {
            buffer_0: [0u8; 96],
            buffer_1: [0u8; 96],
            active_bank: 0,
        }
    }

    /// Swaps the active double-buffer bank, returning the slice of freshly captured DMA bytes.
    #[inline(always)]
    pub fn swap_and_get_ready_buffer(&mut self) -> &[u8; 96] {
        if self.active_bank == 0 {
            self.active_bank = 1;
            &self.buffer_0
        } else {
            self.active_bank = 0;
            &self.buffer_1
        }
    }
}

impl Default for Lis2dw12PingPongDmaBuffer {
    fn default() -> Self {
        Self::new()
    }
}

/// Real-time 1D Kalman Filter & 4 kHz Tustin Biquad Skyhook Velocity Observer running on the
/// Toolhead E-Board MCU (`N32G455x` @ 144 MHz) for local `LIS2DW12` inertial acceleration fusion.
#[derive(Clone, Copy, Debug)]
pub struct ToolheadSkyhookKalmanFilter {
    /// Estimated planar accelerations $[\hat{a}_x, \hat{a}_y]$ in $\text{mm/s}^2$.
    pub est_accel_mms2: [f32; 2],
    /// Kalman error covariance $[P_x, P_y]$.
    pub err_cov: [f32; 2],
    /// Process noise covariance $Q$.
    pub q_noise: f32,
    /// Measurement noise covariance $R$.
    pub r_noise: f32,
    /// Biquad delay states for 4 kHz Tustin Band-Pass Velocity Observer ($f_{\text{hp}} = 12\text{ Hz}$).
    pub obs_w1: [f32; 2],
    pub obs_w2: [f32; 2],
}

impl ToolheadSkyhookKalmanFilter {
    pub const fn new() -> Self {
        Self {
            est_accel_mms2: [0.0, 0.0],
            err_cov: [1.0, 1.0],
            q_noise: 0.05,
            r_noise: 0.25,
            obs_w1: [0.0, 0.0],
            obs_w2: [0.0, 0.0],
        }
    }

    /// Ingests an `AccelTelemetryFrame` (in milli-g units, $1\text{ mg} = 9.80665\text{ mm/s}^2$),
    /// subtracts commanded rigid-body acceleration `cmd_accel_xy_mms2`, fuses the residual innovation
    /// via a scalar Kalman filter, and updates the 4 kHz Tustin Biquad Band-Pass Velocity Observer
    /// to return the modal vibration velocity estimate $[\hat{v}_{\text{vib},x}, \hat{v}_{\text{vib},y}]$ in $\text{mm/s}$.
    #[inline(always)]
    pub fn ingest_frame_and_estimate_vibration_vel(
        &mut self,
        frame: &AccelTelemetryFrame,
        cmd_accel_xy_mms2: [f32; 2],
    ) -> [f32; 2] {
        const MG_TO_MMS2: f32 = 9.80665;
        let meas_x = (frame.accel_x_mg as f32) * MG_TO_MMS2;
        let meas_y = (frame.accel_y_mg as f32) * MG_TO_MMS2;
        let raw_res = [meas_x - cmd_accel_xy_mms2[0], meas_y - cmd_accel_xy_mms2[1]];

        // 1. Scalar Kalman filter state update per axis
        for ((est, cov), &residual) in self
            .est_accel_mms2
            .iter_mut()
            .zip(self.err_cov.iter_mut())
            .zip(raw_res.iter())
        {
            let p_pred = *cov + self.q_noise;
            let k = p_pred / (p_pred + self.r_noise);
            *est += k * (residual - *est);
            *cov = (1.0 - k) * p_pred;
        }

        // 2. 4 kHz Tustin Biquad Band-Pass Velocity Observer (f_hp = 12 Hz)
        let (b0, a1, a2) = (1.2332e-4f32, -1.97334f32, 0.97369f32);
        let mut v_vib = [0.0f32; 2];
        for (((est, w1), w2), vib) in self
            .est_accel_mms2
            .iter()
            .zip(self.obs_w1.iter_mut())
            .zip(self.obs_w2.iter_mut())
            .zip(v_vib.iter_mut())
        {
            let w0 = *est - a1 * *w1 - a2 * *w2;
            *vib = b0 * (w0 - *w2);
            *w2 = *w1;
            *w1 = w0;
        }
        v_vib
    }
}

impl Default for ToolheadSkyhookKalmanFilter {
    fn default() -> Self {
        Self::new()
    }
}
