//! `VectraIR` Binary Spline Protocol & Inter-MCU Wire Framing.
//!
//! Replaces legacy ASCII G-code (`G1 X... Y... E...`) chord discretization with binary
//! $C^4$-continuous Quintic B-Spline polynomials:
//! $$\mathbf{P}(u) = \sum_{i=0}^{5} \mathbf{c}_i u^i, \quad u \in [0, 1]$$
//! Also defines the Split-MCU 4-byte high-priority homing interrupt packet and
//! the Under-Bed Strain Gauge Sub-MCU U7 (`STS8G1K08A`) serial command protocol.

use crate::math::{crc32c, crc8_tmc2209};

/// Magic header bytes (`"VCIR"`) identifying a binary `VectraIR` spline packet.
pub const VECTRA_IR_MAGIC: [u8; 4] = *b"VCIR";

/// Non-causal feedforward event flags embedded in a `VectraIR` spline segment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub struct FeedforwardEventFlags(pub u16);

impl FeedforwardEventFlags {
    pub const NONE: Self = Self(0);
    /// Pre-boost part cooling blower (`eboard:PB5`) ahead of an overhang or bridge.
    pub const PRE_BOOST_PART_COOLING_FAN: Self = Self(1 << 0);
    /// Pre-energize 50W ceramic heater (`eboard:PA8`) ahead of a high volumetric flow spike.
    pub const PRE_HEAT_VOLUMETRIC_SPIKE: Self = Self(1 << 1);
    /// Execute zero-lift tangential guillotine shear wipe at loop closure.
    pub const GUILLOTINE_SHEAR_WIPE: Self = Self(1 << 2);
    /// Brick-stacked staggered perimeter segment (`+0.5 * h_layer` Z elevation shift).
    pub const BRICK_STACKED_PERIMETER: Self = Self(1 << 3);
    /// Sacrificial open-frame aerodynamic windbreak fin segment.
    pub const AERO_WINDBREAK_FIN: Self = Self(1 << 4);

    #[inline(always)]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[inline(always)]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// Binary $C^4$-continuous Quintic Polynomial Segment in `VectraIR`:
/// $\mathbf{P}(u) = \mathbf{c}_0 + \mathbf{c}_1 u + \mathbf{c}_2 u^2 + \mathbf{c}_3 u^3 + \mathbf{c}_4 u^4 + \mathbf{c}_5 u^5, \quad u \in [0, 1]$
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct VectraIrQuinticSplinePacket {
    /// Quintic polynomial coefficients $c_0 \dots c_5$ for X axis (mm).
    pub poly_x: [f32; 6],
    /// Quintic polynomial coefficients $c_0 \dots c_5$ for Y axis (mm).
    pub poly_y: [f32; 6],
    /// Quintic polynomial coefficients $c_0 \dots c_5$ for Z axis (mm).
    pub poly_z: [f32; 6],
    /// Volumetric cross-sectional flow polynomial $A(u) = a_0 + a_1 u + a_2 u^2 + a_3 u^3$ ($\text{mm}^2$).
    pub area_poly: [f32; 4],
    /// Duration of this spline segment in $4\text{ kHz}$ ($250\ \mu\text{s}$) real-time control ticks.
    pub duration_ticks: u32,
    /// Target cumulative extruder filament position at $u = 1$ (mm).
    pub target_extruder_mm: f32,
    /// Commanded hotend temperature ($^\circ\text{C}$) and part fan duty ($0..=255$).
    pub target_hotend_temp_c: f32,
    pub part_fan_pwm: u8,
    pub reserved_pad: u8,
    /// Non-causal thermal/aerodynamic feedforward flags.
    pub feedforward_flags: FeedforwardEventFlags,
    /// Castagnoli CRC-32C checksum over the preceding fields.
    pub crc32c: u32,
}

impl VectraIrQuinticSplinePacket {
    /// Evaluates 3D position $\mathbf{P}(u) = [x(u), y(u), z(u)]$ for $u \in [0, 1]$ via Horner's method.
    #[inline(always)]
    pub fn eval_position(&self, u: f32) -> [f32; 3] {
        [
            Self::horner6(&self.poly_x, u),
            Self::horner6(&self.poly_y, u),
            Self::horner6(&self.poly_z, u),
        ]
    }

    /// Evaluates first parametric derivative $\frac{d\mathbf{P}}{du}(u)$ for $u \in [0, 1]$.
    #[inline(always)]
    pub fn eval_derivative1(&self, u: f32) -> [f32; 3] {
        [
            Self::horner6_d1(&self.poly_x, u),
            Self::horner6_d1(&self.poly_y, u),
            Self::horner6_d1(&self.poly_z, u),
        ]
    }

    /// Evaluates second parametric derivative $\frac{d^2\mathbf{P}}{du^2}(u)$ for $u \in [0, 1]$.
    #[inline(always)]
    pub fn eval_derivative2(&self, u: f32) -> [f32; 3] {
        [
            Self::horner6_d2(&self.poly_x, u),
            Self::horner6_d2(&self.poly_y, u),
            Self::horner6_d2(&self.poly_z, u),
        ]
    }

    /// Evaluates cross-sectional bead area $A(u)$ ($\text{mm}^2$) at parameter $u \in [0, 1]$.
    #[inline(always)]
    pub fn eval_area(&self, u: f32) -> f32 {
        let a = &self.area_poly;
        ((a[3] * u + a[2]) * u + a[1]) * u + a[0]
    }

    #[inline(always)]
    fn horner6(c: &[f32; 6], u: f32) -> f32 {
        ((((c[5] * u + c[4]) * u + c[3]) * u + c[2]) * u + c[1]) * u + c[0]
    }

    #[inline(always)]
    fn horner6_d1(c: &[f32; 6], u: f32) -> f32 {
        (((5.0 * c[5] * u + 4.0 * c[4]) * u + 3.0 * c[3]) * u + 2.0 * c[2]) * u + c[1]
    }

    #[inline(always)]
    fn horner6_d2(c: &[f32; 6], u: f32) -> f32 {
        ((20.0 * c[5] * u + 12.0 * c[4]) * u + 6.0 * c[3]) * u + 2.0 * c[2]
    }

    /// Computes the Castagnoli CRC-32C digest over the spline payload bytes.
    pub fn compute_crc32c(&self) -> u32 {
        let mut buf = [0u8; 104];
        let mut offset = 0;
        for &v in &self.poly_x {
            buf[offset..offset + 4].copy_from_slice(&v.to_le_bytes());
            offset += 4;
        }
        for &v in &self.poly_y {
            buf[offset..offset + 4].copy_from_slice(&v.to_le_bytes());
            offset += 4;
        }
        for &v in &self.poly_z {
            buf[offset..offset + 4].copy_from_slice(&v.to_le_bytes());
            offset += 4;
        }
        for &v in &self.area_poly {
            buf[offset..offset + 4].copy_from_slice(&v.to_le_bytes());
            offset += 4;
        }
        buf[offset..offset + 4].copy_from_slice(&self.duration_ticks.to_le_bytes());
        offset += 4;
        buf[offset..offset + 4].copy_from_slice(&self.target_extruder_mm.to_le_bytes());
        offset += 4;
        buf[offset..offset + 4].copy_from_slice(&self.target_hotend_temp_c.to_le_bytes());
        offset += 4;
        buf[offset] = self.part_fan_pwm;
        buf[offset + 1] = self.reserved_pad;
        offset += 2;
        buf[offset..offset + 2].copy_from_slice(&self.feedforward_flags.0.to_le_bytes());
        offset += 2;
        crc32c(&buf[..offset])
    }

    /// Seals the packet by writing the computed `crc32c` field.
    pub fn seal(&mut self) {
        self.crc32c = self.compute_crc32c();
    }

    /// Verifies the packet's `crc32c` digest.
    pub fn verify(&self) -> bool {
        self.crc32c == self.compute_crc32c()
    }
}

/// Physical Endstop Switch identifier for the Split-MCU Homing Loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum HomingSwitchId {
    /// X-Axis physical limit switch on `!eboard:PA15` (110 mm origin).
    XAxisPa15 = 0x01,
    /// Y-Axis physical limit switch on `!eboard:PB11` (110 mm origin).
    YAxisPb11 = 0x02,
    /// Simultaneous X + Y switch contact.
    BothXY = 0x03,
}

/// High-priority 4-byte interrupt frame `[0xFF, 0xEE, SwitchID, CRC]` transmitted over
/// `/dev/ttyS1` (230,400 baud, $173.6\ \mu\text{s}$ wire time) from the Toolhead E-Board MCU
/// to Host Core 1 upon physical endstop contact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct SplitMcuHomingInterruptFrame {
    pub sync0: u8,
    pub sync1: u8,
    pub switch_id: u8,
    pub crc8: u8,
}

impl SplitMcuHomingInterruptFrame {
    pub const SYNC_BYTE_0: u8 = 0xFF;
    pub const SYNC_BYTE_1: u8 = 0xEE;

    #[inline(always)]
    pub const fn new(switch: HomingSwitchId) -> Self {
        let sid = switch as u8;
        let header = [Self::SYNC_BYTE_0, Self::SYNC_BYTE_1, sid];
        let crc8 = crc8_tmc2209(&header);
        Self {
            sync0: Self::SYNC_BYTE_0,
            sync1: Self::SYNC_BYTE_1,
            switch_id: sid,
            crc8,
        }
    }

    #[inline(always)]
    pub const fn to_bytes(self) -> [u8; 4] {
        [self.sync0, self.sync1, self.switch_id, self.crc8]
    }

    #[inline(always)]
    pub const fn from_bytes(bytes: [u8; 4]) -> Option<HomingSwitchId> {
        if bytes[0] != Self::SYNC_BYTE_0 || bytes[1] != Self::SYNC_BYTE_1 {
            return None;
        }
        let expected_crc = crc8_tmc2209(&[bytes[0], bytes[1], bytes[2]]);
        if bytes[3] != expected_crc {
            return None;
        }
        match bytes[2] {
            0x01 => Some(HomingSwitchId::XAxisPa15),
            0x02 => Some(HomingSwitchId::YAxisPb11),
            0x03 => Some(HomingSwitchId::BothXY),
            _ => None,
        }
    }
}

/// Under-Bed 4-Point Strain Gauge Sub-MCU U7 (`STS8G1K08A`) + 24-Bit $\Sigma-\Delta$ ADC (`U4`)
/// discrete serial command frames managed by the Mainboard MCU (`N32G455VEL7`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnderBedLoadCellCommand {
    /// `H1` Command: Tare / Zero-Point Reset prior to probing each mesh point.
    /// Negates thermal expansion strain and custom build plate static weight.
    H1TareZeroReset,
    /// `H2` Command: Gain & Scale Factor Calibration against reference load (e.g., 500 g).
    H2CalibrateGain { reference_grams: u16 },
    /// `H3` Command: Store non-volatile scale calibration factor.
    H3CommitCalibration,
    /// `H7` Command: Initiate 100 Hz real-time weight telemetry polling for snag/collision detection.
    H7StreamTelemetry { enable: bool },
}

impl UnderBedLoadCellCommand {
    /// Encodes the command into the Sub-MCU U7 wire frame (`*b"H1\r\n"`, etc.).
    pub fn encode_frame(&self, out_buf: &mut [u8; 8]) -> usize {
        match *self {
            Self::H1TareZeroReset => {
                out_buf[..4].copy_from_slice(b"H1\r\n");
                4
            }
            Self::H2CalibrateGain { reference_grams } => {
                out_buf[0] = b'H';
                out_buf[1] = b'2';
                let g_bytes = reference_grams.to_le_bytes();
                out_buf[2] = g_bytes[0];
                out_buf[3] = g_bytes[1];
                out_buf[4] = b'\r';
                out_buf[5] = b'\n';
                6
            }
            Self::H3CommitCalibration => {
                out_buf[..4].copy_from_slice(b"H3\r\n");
                4
            }
            Self::H7StreamTelemetry { enable } => {
                out_buf[0] = b'H';
                out_buf[1] = b'7';
                out_buf[2] = if enable { 1 } else { 0 };
                out_buf[3] = b'\r';
                out_buf[4] = b'\n';
                5
            }
        }
    }
}
