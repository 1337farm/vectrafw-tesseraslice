//! Digital PLL Step Synchronizer & 4-Bit Signed Nibble Step-Batch Unpacker.
//!
//! Subsystems:
//! 1. **`MainboardPllStepSynchronizer`**:
//!    Digital Phase-Locked Loop (PI controller adjusting `TIM1_ARR` around `36,000` ticks @ 144 MHz)
//!    locking the Mainboard `N32G455VEL7` $4\text{ kHz}$ step-consumption clock to the Allwinner T113-S3
//!    host clock (`host_timestamp_us`) within $\pm 1\ \mu\text{s}$, eliminating DMA ring-buffer underruns
//!    and overruns over multi-day continuous production prints.
//! 2. **`unpack_nibble_step_batch`**:
//!    4-bit signed nibble step-batch unpacker converting compact `CompressedStepBatchFrame` bytes
//!    into `TIM1`+`DMA1` `GPIO_PBSC` atomic bit set/reset masks for X (`PB15`), Y (`PA3`), and Z (`PC4`).

use vectra_core::math::crc8_tmc2209;

/// Number of subticks in a single $250\ \mu\text{s}$ kinodynamic frame ($40\text{ kHz}$ DMA rate).
pub const SUBTICKS_PER_FRAME: usize = 10;
/// Size of the packed nibble payload in bytes ($3\text{ axes} \times 10\text{ subticks} = 30\text{ nibbles} = 15\text{ bytes}$).
pub const COMPRESSED_BATCH_NIBBLE_BYTES: usize = 15;

/// Magic header byte identifying a compressed step-batch frame (`0xC5`).
pub const COMPRESSED_FRAME_HEADER: u8 = 0xC5;

/// Nominal `TIM1_ARR` reload value for a $250\ \mu\text{s}$ ($4.0\text{ kHz}$) frame at 144 MHz.
pub const NOMINAL_TIM1_ARR: u32 = 36_000;
/// Minimum allowed `TIM1_ARR` value ($-1.0\%$ clock pull-in limit).
pub const MIN_TIM1_ARR: u32 = 35_640;
/// Maximum allowed `TIM1_ARR` value ($+1.0\%$ clock pull-in limit).
pub const MAX_TIM1_ARR: u32 = 36_360;

/// Number of 144 MHz CPU clock cycles per microsecond ($144.0$).
pub const TICKS_PER_US: f64 = 144.0;

/// Compact 4-bit signed nibble step-batch telemetry frame dispatched from Host Core 1.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CompressedStepBatchFrame {
    pub header: u8,
    pub seq: u8,
    pub host_timestamp_us: u32,
    pub packed_nibbles: [u8; COMPRESSED_BATCH_NIBBLE_BYTES],
    pub crc8: u8,
}

impl CompressedStepBatchFrame {
    /// Constructs a new sealed `CompressedStepBatchFrame` with computed CRC-8-ATM checksum.
    pub fn new(
        seq: u8,
        host_timestamp_us: u32,
        packed_nibbles: [u8; COMPRESSED_BATCH_NIBBLE_BYTES],
    ) -> Self {
        let mut frame = Self {
            header: COMPRESSED_FRAME_HEADER,
            seq,
            host_timestamp_us,
            packed_nibbles,
            crc8: 0,
        };
        frame.seal();
        frame
    }

    /// Computes and sets the CRC-8-ATM checksum over the frame header and payload.
    pub fn seal(&mut self) {
        let mut wire = [0u8; 1 + 1 + 4 + COMPRESSED_BATCH_NIBBLE_BYTES];
        wire[0] = self.header;
        wire[1] = self.seq;
        wire[2..6].copy_from_slice(&self.host_timestamp_us.to_le_bytes());
        wire[6..21].copy_from_slice(&self.packed_nibbles);
        self.crc8 = crc8_tmc2209(&wire);
    }

    /// Verifies the frame header byte and CRC-8-ATM integrity checksum.
    pub fn verify(&self) -> bool {
        if self.header != COMPRESSED_FRAME_HEADER {
            return false;
        }
        let mut wire = [0u8; 1 + 1 + 4 + COMPRESSED_BATCH_NIBBLE_BYTES];
        wire[0] = self.header;
        wire[1] = self.seq;
        wire[2..6].copy_from_slice(&self.host_timestamp_us.to_le_bytes());
        wire[6..21].copy_from_slice(&self.packed_nibbles);
        self.crc8 == crc8_tmc2209(&wire)
    }
}

/// Sign-extends a 4-bit two's complement nibble (`0x0..=0xF`) into signed `i8` (`-8..=+7`).
#[inline(always)]
pub const fn sign_extend_4bit(nibble: u8) -> i8 {
    let n = nibble & 0x0F;
    if (n & 0x08) != 0 {
        (n as i8) - 16
    } else {
        n as i8
    }
}

/// Clamps and converts a signed `i8` (`-8..=+7`) into an unsigned 4-bit nibble.
#[inline(always)]
pub const fn pack_4bit(val: i8) -> u8 {
    let clamped = if val < -8 {
        -8
    } else if val > 7 {
        7
    } else {
        val
    };
    (clamped as u8) & 0x0F
}

/// Packs 10 subticks of signed step pulses for X, Y, and Z into 15 bytes (30 nibbles).
///
/// Layout:
/// - Bytes 0..5: 10 signed nibbles for X
/// - Bytes 5..10: 10 signed nibbles for Y
/// - Bytes 10..15: 10 signed nibbles for Z
pub fn pack_nibble_step_batch(
    x_steps: &[i8; SUBTICKS_PER_FRAME],
    y_steps: &[i8; SUBTICKS_PER_FRAME],
    z_steps: &[i8; SUBTICKS_PER_FRAME],
) -> [u8; COMPRESSED_BATCH_NIBBLE_BYTES] {
    let mut out = [0u8; COMPRESSED_BATCH_NIBBLE_BYTES];

    // Bytes 0..5: X-axis 10 nibbles
    let mut i = 0;
    while i < 5 {
        let low = pack_4bit(x_steps[2 * i]);
        let high = pack_4bit(x_steps[2 * i + 1]);
        out[i] = low | (high << 4);
        i += 1;
    }

    // Bytes 5..10: Y-axis 10 nibbles
    let mut j = 0;
    while j < 5 {
        let low = pack_4bit(y_steps[2 * j]);
        let high = pack_4bit(y_steps[2 * j + 1]);
        out[5 + j] = low | (high << 4);
        j += 1;
    }

    // Bytes 10..15: Z-axis 10 nibbles
    let mut k = 0;
    while k < 5 {
        let low = pack_4bit(z_steps[2 * k]);
        let high = pack_4bit(z_steps[2 * k + 1]);
        out[10 + k] = low | (high << 4);
        k += 1;
    }

    out
}

/// Unpacks 15 bytes of packed nibbles into 10 subtick steps for X, Y, and Z.
pub fn unpack_nibbles(
    packed: &[u8; COMPRESSED_BATCH_NIBBLE_BYTES],
) -> (
    [i8; SUBTICKS_PER_FRAME],
    [i8; SUBTICKS_PER_FRAME],
    [i8; SUBTICKS_PER_FRAME],
) {
    let mut x = [0i8; SUBTICKS_PER_FRAME];
    let mut y = [0i8; SUBTICKS_PER_FRAME];
    let mut z = [0i8; SUBTICKS_PER_FRAME];

    for i in 0..5 {
        x[2 * i] = sign_extend_4bit(packed[i] & 0x0F);
        x[2 * i + 1] = sign_extend_4bit((packed[i] >> 4) & 0x0F);
    }
    for i in 0..5 {
        y[2 * i] = sign_extend_4bit(packed[5 + i] & 0x0F);
        y[2 * i + 1] = sign_extend_4bit((packed[5 + i] >> 4) & 0x0F);
    }
    for i in 0..5 {
        z[2 * i] = sign_extend_4bit(packed[10 + i] & 0x0F);
        z[2 * i + 1] = sign_extend_4bit((packed[10 + i] >> 4) & 0x0F);
    }
    (x, y, z)
}

/// Unpacks compact `CompressedStepBatchFrame` bytes into `TIM1`+`DMA1` `GPIO_PBSC` atomic
/// bit set/reset masks for X (`PB15`), Y (`PA3`), and Z (`PC4`).
pub fn unpack_nibble_step_batch(
    frame: &CompressedStepBatchFrame,
    gpioa_out: &mut [u32; SUBTICKS_PER_FRAME],
    gpiob_out: &mut [u32; SUBTICKS_PER_FRAME],
    gpioc_out: &mut [u32; SUBTICKS_PER_FRAME],
) {
    let (x_steps, y_steps, z_steps) = unpack_nibbles(&frame.packed_nibbles);

    for t in 0..SUBTICKS_PER_FRAME {
        let dx = x_steps[t];
        let dy = y_steps[t];
        let dz = z_steps[t];

        // 1. GPIOA: Y Step on PA3, Y Dir on PA2, Z Dir on PA7
        let mut mask_a: u32 = 0;
        if dy != 0 {
            mask_a |= 1 << 3; // Set PA3 high (Step pulse)
            if dy > 0 {
                mask_a |= 1 << 2; // Set PA2 high (Forward Dir)
            } else {
                mask_a |= 1 << (2 + 16); // Reset PA2 low (Reverse Dir)
            }
        } else {
            mask_a |= 1 << (3 + 16); // Reset PA3 low
        }

        if dz > 0 {
            mask_a |= 1 << 7; // Set PA7 high (Z Forward Dir)
        } else if dz < 0 {
            mask_a |= 1 << (7 + 16); // Reset PA7 low (Z Reverse Dir)
        }

        // 2. GPIOB: X Step on PB15
        let mut mask_b: u32 = 0;
        if dx != 0 {
            mask_b |= 1 << 15; // Set PB15 high (X Step pulse)
        } else {
            mask_b |= 1 << (15 + 16); // Reset PB15 low
        }

        // 3. GPIOC: Z Step on PC4, X Dir on PC0
        let mut mask_c: u32 = 0;
        if dz != 0 {
            mask_c |= 1 << 4; // Set PC4 high (Z Step pulse)
        } else {
            mask_c |= 1 << (4 + 16); // Reset PC4 low
        }

        if dx > 0 {
            mask_c |= 1 << 0; // Set PC0 high (X Forward Dir)
        } else if dx < 0 {
            mask_c |= 1 << (0 + 16); // Reset PC0 low (X Reverse Dir)
        }

        gpioa_out[t] = mask_a;
        gpiob_out[t] = mask_b;
        gpioc_out[t] = mask_c;
    }
}

/// Digital Phase-Locked Loop (DPLL) Step-Consumption Clock Synchronizer.
///
/// Implements a proportional-integral (PI) feedback loop modulating the `TIM1_ARR`
/// reload count around `36,000` cycles ($250\ \mu\text{s}$) to lock the Mainboard MCU
/// step consumption rate to the Allwinner T113-S3 host trajectory emitter within $\pm 1\ \mu\text{s}$.
#[derive(Clone, Copy, Debug)]
pub struct MainboardPllStepSynchronizer {
    /// Current commanded `TIM1_ARR` reload value (`35,640 ..= 36,360`).
    pub current_arr: u32,
    /// MCU virtual clock time in microseconds.
    pub mcu_time_us: f64,
    /// Flag indicating whether the synchronizer has received its first timestamp.
    pub initialized: bool,
    /// Proportional gain $K_p$ (cycles per microsecond of phase error).
    pub kp: f64,
    /// Integral gain $K_i$ (cycles per microsecond $\times$ frame).
    pub ki: f64,
    /// Integral error accumulator in microseconds.
    pub integral_error_us: f64,
    /// Last measured phase error in microseconds ($T_{\text{host}} - T_{\text{mcu}}$).
    pub last_phase_error_us: f32,
    /// Total frames synchronized since startup.
    pub total_sync_frames: u64,
}

impl MainboardPllStepSynchronizer {
    /// Creates a new uninitialized PLL synchronizer.
    pub const fn new() -> Self {
        Self {
            current_arr: NOMINAL_TIM1_ARR,
            mcu_time_us: 0.0,
            initialized: false,
            kp: 18.0,
            ki: 0.5,
            integral_error_us: 0.0,
            last_phase_error_us: 0.0,
            total_sync_frames: 0,
        }
    }

    /// Ingests a new incoming host frame timestamp (`host_timestamp_us`) and computes the
    /// next `TIM1_ARR` period reload value to maintain phase lock within $\pm 1\ \mu\text{s}$.
    pub fn update_pll(&mut self, host_timestamp_us: u64) -> u32 {
        let host_t = host_timestamp_us as f64;

        if !self.initialized {
            self.mcu_time_us = host_t;
            self.initialized = true;
            self.current_arr = NOMINAL_TIM1_ARR;
            self.last_phase_error_us = 0.0;
            return NOMINAL_TIM1_ARR;
        }

        // Advance local MCU clock by the elapsed cycles of the previous frame: dt = arr / 144 us
        let mcu_dt = (self.current_arr as f64) / TICKS_PER_US;
        self.mcu_time_us += mcu_dt;
        self.total_sync_frames += 1;

        // Phase error e_phi = T_host - T_mcu
        // If e_phi > 0, host period is larger (host clock slower), so MCU period must increase (ARR increases)
        // If e_phi < 0, host period is smaller (host clock faster), so MCU period must decrease (ARR decreases)
        let phase_error_us = host_t - self.mcu_time_us;
        self.last_phase_error_us = phase_error_us as f32;

        // PI filter with anti-windup clamping to prevent overshoot
        self.integral_error_us = (self.integral_error_us + phase_error_us).clamp(-50.0, 50.0);
        let correction = self.kp * phase_error_us + self.ki * self.integral_error_us;

        let raw_arr = NOMINAL_TIM1_ARR as f64 + correction;
        let target_arr = if raw_arr >= 0.0 {
            (raw_arr + 0.5) as i64
        } else {
            (raw_arr - 0.5) as i64
        };
        let clamped_arr = target_arr.clamp(MIN_TIM1_ARR as i64, MAX_TIM1_ARR as i64) as u32;

        self.current_arr = clamped_arr;
        clamped_arr
    }

    /// Returns true if the phase error is locked within $\pm 1.0\ \mu\text{s}$ of the host clock.
    #[inline(always)]
    pub fn is_locked(&self) -> bool {
        self.initialized && self.last_phase_error_us.abs() <= 1.0
    }

    /// Returns the most recent phase error in microseconds.
    #[inline(always)]
    pub fn phase_error_us(&self) -> f32 {
        self.last_phase_error_us
    }

    /// Resets the PLL state and integrators.
    pub fn reset(&mut self) {
        self.current_arr = NOMINAL_TIM1_ARR;
        self.mcu_time_us = 0.0;
        self.initialized = false;
        self.integral_error_us = 0.0;
        self.last_phase_error_us = 0.0;
        self.total_sync_frames = 0;
    }
}

impl Default for MainboardPllStepSynchronizer {
    fn default() -> Self {
        Self::new()
    }
}
