//! `VectraIR` Binary Spline Protocol & Inter-MCU Wire Framing.
//!
//! Replaces legacy ASCII G-code (`G1 X... Y... E...`) chord discretization with binary
//! $C^4$-continuous Quintic B-Spline polynomials:
//! $$\mathbf{P}(u) = \sum_{i=0}^{5} \mathbf{c}_i u^i, \quad u \in [0, 1]$$
//! Also defines the Split-MCU 4-byte high-priority homing interrupt packet and
//! the Under-Bed Strain Gauge Sub-MCU U7 (`STS8G1K08A`) serial command protocol.

use crate::math::{crc32c, crc32c_fast, crc8_tmc2209};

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
pub type VectraIrSplineSegment = VectraIrQuinticSplinePacket;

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

    /// Evaluates third parametric derivative $\frac{d^3\mathbf{P}}{du^3}(u)$ for $u \in [0, 1]$.
    #[inline(always)]
    pub fn eval_derivative3(&self, u: f32) -> [f32; 3] {
        [
            Self::horner6_d3(&self.poly_x, u),
            Self::horner6_d3(&self.poly_y, u),
            Self::horner6_d3(&self.poly_z, u),
        ]
    }

    /// Evaluates fourth parametric derivative $\frac{d^4\mathbf{P}}{du^4}(u)$ for $u \in [0, 1]$.
    #[inline(always)]
    pub fn eval_derivative4(&self, u: f32) -> [f32; 3] {
        [
            Self::horner6_d4(&self.poly_x, u),
            Self::horner6_d4(&self.poly_y, u),
            Self::horner6_d4(&self.poly_z, u),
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

    #[inline(always)]
    fn horner6_d3(c: &[f32; 6], u: f32) -> f32 {
        (60.0 * c[5] * u + 24.0 * c[4]) * u + 6.0 * c[3]
    }

    #[inline(always)]
    fn horner6_d4(c: &[f32; 6], u: f32) -> f32 {
        120.0 * c[5] * u + 24.0 * c[4]
    }

    /// Computes the Castagnoli CRC-32C digest over the spline payload bytes.
    #[inline]
    pub fn compute_crc32c(&self) -> u32 {
        #[cfg(target_endian = "little")]
        {
            const _: () = {
                assert!(core::mem::size_of::<VectraIrQuinticSplinePacket>() == 108);
                assert!(core::mem::offset_of!(VectraIrQuinticSplinePacket, crc32c) == 104);
            };
            // SAFETY: `VectraIrQuinticSplinePacket` is `#[repr(C)]` with 104 tightly
            // packed little-endian payload bytes (zero padding) preceding `crc32c`.
            let bytes = unsafe { core::slice::from_raw_parts((self as *const Self).cast::<u8>(), 104) };
            crc32c_fast(bytes)
        }
        #[cfg(not(target_endian = "little"))]
        {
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
    }

    /// Seals the packet by writing the computed `crc32c` field.
    pub fn seal(&mut self) {
        self.crc32c = self.compute_crc32c();
    }

    /// Verifies the packet's `crc32c` digest.
    pub fn verify(&self) -> bool {
        self.crc32c == self.compute_crc32c()
    }

    /// Computes Quintic polynomial coefficients satisfying boundary conditions
    /// for C^4 continuous junction matching.
    pub fn from_bead_chord_continuous(spec: BeadChordSpec) -> Self {
        let BeadChordSpec {
            p0,
            p1,
            v0,
            v1,
            a0,
            a1,
            duration_ticks,
            area_0,
            area_1,
            target_extruder_mm,
            target_hotend_temp_c,
            part_fan_pwm,
            reserved_pad,
            feedforward_flags,
        } = spec;
        let mut poly_x = [0.0; 6];
        let mut poly_y = [0.0; 6];
        let mut poly_z = [0.0; 6];

        for i in 0..3 {
            let p_diff = p1[i] - p0[i];
            let c0 = p0[i];
            let c1 = v0[i];
            let c2 = 0.5 * a0[i];
            let c3 = 10.0 * p_diff - 6.0 * v0[i] - 4.0 * v1[i] - 1.5 * a0[i] + 0.5 * a1[i];
            let c4 = -15.0 * p_diff + 8.0 * v0[i] + 7.0 * v1[i] + 1.5 * a0[i] - a1[i];
            let c5 = 6.0 * p_diff - 3.0 * (v0[i] + v1[i]) - 0.5 * a0[i] + 0.5 * a1[i];

            if i == 0 {
                poly_x = [c0, c1, c2, c3, c4, c5];
            } else if i == 1 {
                poly_y = [c0, c1, c2, c3, c4, c5];
            } else {
                poly_z = [c0, c1, c2, c3, c4, c5];
            }
        }

        let mut pkt = Self {
            poly_x,
            poly_y,
            poly_z,
            area_poly: [area_0, area_1 - area_0, 0.0, 0.0],
            duration_ticks,
            target_extruder_mm,
            target_hotend_temp_c,
            part_fan_pwm,
            reserved_pad,
            feedforward_flags,
            crc32c: 0,
        };
        pkt.seal();
        pkt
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

// ---------------------------------------------------------------------------
// Pillar 5: Cache-Aligned 64-Byte & 128-Byte `.vir` Binary Spline Stream
// ---------------------------------------------------------------------------

/// Magic tag identifying a single `.vir` packet stream element (`0x56` = 'V').
pub const VIR_PACKET_MAGIC_BYTE: u8 = 0x56;

/// Packet type identifier for 128-byte full 3D quintic trajectory packets.
pub const VIR_PACKET_TYPE_SEGMENT_128: u8 = 0x01;

/// Packet type identifier for 64-byte compact planar delta-quantized packets.
pub const VIR_PACKET_TYPE_COMPACT_64: u8 = 0x02;

/// Bitfield flags for `.vir` packets.
pub const VIR_FLAG_SYNC_EXT: u16 = 1 << 0;
pub const VIR_FLAG_SKYHOOK: u16 = 1 << 1;
pub const VIR_FLAG_LAYER_START: u16 = 1 << 2;
pub const VIR_FLAG_PLR_SYNC: u16 = 1 << 3;

/// 128-byte cache-aligned (spanning two 64-byte ARM Cortex-A7 L1/L2 cache lines)
/// full 3D quintic trajectory packet.
#[repr(C, align(64))]
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct VirSegmentPacket128 {
    pub magic_tag: u8,           // [0..1] 0x56 ('V')
    pub packet_type: u8,         // [1..2] 0x01 = Full 3D Quintic Segment (128B)
    pub flags: u16,              // [2..4] Bitfield: SYNC_EXT | SKYHOOK | LAYER_START | PLR_SYNC
    pub segment_id: u32,         // [4..8] Monotonic global segment index
    pub knot_span_h: f32,        // [8..12] Parametric chord/time span h_k
    pub v_start_q10_6: u16,      // [12..14] Entry speed [mm/s] in Q10.6 (0..1024 mm/s)
    pub v_cruise_q10_6: u16,     // [14..16] Cruise speed ceiling [mm/s] in Q10.6
    pub v_end_q10_6: u16,        // [16..18] Exit speed [mm/s] in Q10.6
    pub accel_scale_q8_8: u16,   // [18..20] Segment acceleration scale factor in Q8.8
    pub x_c: [f32; 6],           // [20..44] Quintic coefficients c_{x,0}..c_{x,5} [mm] (24B)
    pub y_c: [f32; 6],           // [44..68] Quintic coefficients c_{y,0}..c_{y,5} [mm] (24B)
    pub z_c: [f32; 6],           // [68..92] Quintic coefficients c_{z,0}..c_{z,5} [mm] (24B)
    pub area_c: [f32; 6],        // [92..116] Bead area polynomial A(u) = sum a_i u^i [mm^2] (24B)
    pub temp_nozzle_deci_c: u16, // [116..118] Commanded nozzle temp in 0.1 C (e.g. 2100 = 210.0 C)
    pub temp_bed_deci_c: u16,    // [118..120] Commanded bed temp in 0.1 C (e.g. 600 = 60.0 C)
    pub fan_part_pwm: u8,        // [120..121] Part cooling fan PWM (0..255, eboard:PB5)
    pub fan_aux_pwm: u8,         // [121..122] Auxiliary chamber fan PWM (0..255, PC6)
    pub rheology_profile_id: u8, // [122..123] Active rheology table index
    pub skyhook_gain_q0_8: u8,   // [123..124] Active Skyhook damping gain in Q0.8
    pub crc32c: u32,             // [124..128] Castagnoli CRC-32C over bytes [0..124]
}

impl Default for VirSegmentPacket128 {
    fn default() -> Self {
        Self {
            magic_tag: VIR_PACKET_MAGIC_BYTE,
            packet_type: VIR_PACKET_TYPE_SEGMENT_128,
            flags: 0,
            segment_id: 0,
            knot_span_h: 1.0,
            v_start_q10_6: 0,
            v_cruise_q10_6: 0,
            v_end_q10_6: 0,
            accel_scale_q8_8: 256, // 1.0 in Q8.8
            x_c: [0.0; 6],
            y_c: [0.0; 6],
            z_c: [0.0; 6],
            area_c: [0.0; 6],
            temp_nozzle_deci_c: 2150, // 215.0 C
            temp_bed_deci_c: 600,     // 60.0 C
            fan_part_pwm: 0,
            fan_aux_pwm: 0,
            rheology_profile_id: 0,
            skyhook_gain_q0_8: 0,
            crc32c: 0,
        }
    }
}

/// Boundary conditions and bead metadata for a C^4-continuous quintic segment.
#[derive(Clone, Copy, Debug)]
pub struct BeadChordSpec {
    pub p0: [f32; 3],
    pub p1: [f32; 3],
    pub v0: [f32; 3],
    pub v1: [f32; 3],
    pub a0: [f32; 3],
    pub a1: [f32; 3],
    pub duration_ticks: u32,
    pub area_0: f32,
    pub area_1: f32,
    pub target_extruder_mm: f32,
    pub target_hotend_temp_c: f32,
    pub part_fan_pwm: u8,
    pub reserved_pad: u8,
    pub feedforward_flags: FeedforwardEventFlags,
}

impl VirSegmentPacket128 {
    /// Serializes the packet into a 128-byte array.
    pub fn to_bytes(&self) -> [u8; 128] {
        let mut buf = [0u8; 128];
        buf[0] = self.magic_tag;
        buf[1] = self.packet_type;
        buf[2..4].copy_from_slice(&self.flags.to_le_bytes());
        buf[4..8].copy_from_slice(&self.segment_id.to_le_bytes());
        buf[8..12].copy_from_slice(&self.knot_span_h.to_le_bytes());
        buf[12..14].copy_from_slice(&self.v_start_q10_6.to_le_bytes());
        buf[14..16].copy_from_slice(&self.v_cruise_q10_6.to_le_bytes());
        buf[16..18].copy_from_slice(&self.v_end_q10_6.to_le_bytes());
        buf[18..20].copy_from_slice(&self.accel_scale_q8_8.to_le_bytes());

        for i in 0..6 {
            buf[20 + i * 4..24 + i * 4].copy_from_slice(&self.x_c[i].to_le_bytes());
            buf[44 + i * 4..48 + i * 4].copy_from_slice(&self.y_c[i].to_le_bytes());
            buf[68 + i * 4..72 + i * 4].copy_from_slice(&self.z_c[i].to_le_bytes());
            buf[92 + i * 4..96 + i * 4].copy_from_slice(&self.area_c[i].to_le_bytes());
        }

        buf[116..118].copy_from_slice(&self.temp_nozzle_deci_c.to_le_bytes());
        buf[118..120].copy_from_slice(&self.temp_bed_deci_c.to_le_bytes());
        buf[120] = self.fan_part_pwm;
        buf[121] = self.fan_aux_pwm;
        buf[122] = self.rheology_profile_id;
        buf[123] = self.skyhook_gain_q0_8;
        buf[124..128].copy_from_slice(&self.crc32c.to_le_bytes());
        buf
    }

    /// Deserializes a packet from a 128-byte array.
    pub fn from_bytes(bytes: &[u8; 128]) -> Self {
        let mut x_c = [0.0f32; 6];
        let mut y_c = [0.0f32; 6];
        let mut z_c = [0.0f32; 6];
        let mut area_c = [0.0f32; 6];

        for i in 0..6 {
            x_c[i] = f32::from_le_bytes([
                bytes[20 + i * 4],
                bytes[21 + i * 4],
                bytes[22 + i * 4],
                bytes[23 + i * 4],
            ]);
            y_c[i] = f32::from_le_bytes([
                bytes[44 + i * 4],
                bytes[45 + i * 4],
                bytes[46 + i * 4],
                bytes[47 + i * 4],
            ]);
            z_c[i] = f32::from_le_bytes([
                bytes[68 + i * 4],
                bytes[69 + i * 4],
                bytes[70 + i * 4],
                bytes[71 + i * 4],
            ]);
            area_c[i] = f32::from_le_bytes([
                bytes[92 + i * 4],
                bytes[93 + i * 4],
                bytes[94 + i * 4],
                bytes[95 + i * 4],
            ]);
        }

        Self {
            magic_tag: bytes[0],
            packet_type: bytes[1],
            flags: u16::from_le_bytes([bytes[2], bytes[3]]),
            segment_id: u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
            knot_span_h: f32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
            v_start_q10_6: u16::from_le_bytes([bytes[12], bytes[13]]),
            v_cruise_q10_6: u16::from_le_bytes([bytes[14], bytes[15]]),
            v_end_q10_6: u16::from_le_bytes([bytes[16], bytes[17]]),
            accel_scale_q8_8: u16::from_le_bytes([bytes[18], bytes[19]]),
            x_c,
            y_c,
            z_c,
            area_c,
            temp_nozzle_deci_c: u16::from_le_bytes([bytes[116], bytes[117]]),
            temp_bed_deci_c: u16::from_le_bytes([bytes[118], bytes[119]]),
            fan_part_pwm: bytes[120],
            fan_aux_pwm: bytes[121],
            rheology_profile_id: bytes[122],
            skyhook_gain_q0_8: bytes[123],
            crc32c: u32::from_le_bytes([bytes[124], bytes[125], bytes[126], bytes[127]]),
        }
    }

    /// Computes Castagnoli CRC-32C over the first 124 payload bytes.
    pub fn compute_crc32c(&self) -> u32 {
        let buf = self.to_bytes();
        crc32c(&buf[..124])
    }

    /// Seals the packet by computing and updating its CRC-32C digest.
    pub fn seal(&mut self) {
        self.crc32c = self.compute_crc32c();
    }

    /// Verifies the Castagnoli CRC-32C integrity checksum of the packet.
    pub fn verify(&self) -> bool {
        self.crc32c == self.compute_crc32c()
    }

    /// Evaluates 3D position $\mathbf{P}(u) = [x(u), y(u), z(u)]$ for $u \in [0, 1]$ via Horner's method.
    #[inline(always)]
    pub fn eval_position(&self, u: f32) -> [f32; 3] {
        [
            VectraIrQuinticSplinePacket::horner6(&self.x_c, u),
            VectraIrQuinticSplinePacket::horner6(&self.y_c, u),
            VectraIrQuinticSplinePacket::horner6(&self.z_c, u),
        ]
    }
}

/// 64-byte single cache-line delta-quantized planar quintic packet.
#[repr(C, align(64))]
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct VirCompactPacket64 {
    pub magic_tag: u8,            // [0..1] 0x56 ('V')
    pub packet_type: u8,          // [1..2] 0x02 = Compact Planar Quintic Segment (64B)
    pub flags: u16,               // [2..4] Bitfield flags
    pub segment_id: u32,          // [4..8] Monotonic global segment index
    pub xyz_start_mm: [f32; 3],   // [8..20] Exact IEEE-754 c_{x,0}, c_{y,0}, c_{z,0} [mm]
    pub scale_xy_f16: u16,        // [20..22] IEEE-754 fp16 scale for dx_c1..5, dy_c1..5
    pub scale_area_f16: u16,      // [22..24] IEEE-754 fp16 scale for area_c0..3
    pub dx_c1_5_q14: [i16; 5],    // [24..34] Normalized Q1.14 quintic deltas c_{x,1}..c_{x,5}
    pub dy_c1_5_q14: [i16; 5],    // [34..44] Normalized Q1.14 quintic deltas c_{y,1}..c_{y,5}
    pub area_c0_3_q12: [u16; 4],  // [44..52] Cubic cross-sectional area A(u) in Q4.12 [mm^2]
    pub v_start_q10_6: u16,       // [52..54] Entry speed [mm/s] in Q10.6
    pub v_cruise_q10_6: u16,      // [54..56] Cruise speed [mm/s] in Q10.6
    pub v_end_q10_6: u16,         // [56..58] Exit speed [mm/s] in Q10.6
    pub temp_nozzle_offset_c: u8, // [58..59] Nozzle temp offset above 120 C [1 C steps]
    pub fan_part_pwm: u8,         // [59..60] Part cooling fan PWM (0..255)
    pub crc32c: u32,              // [60..64] Castagnoli CRC-32C over bytes [0..60]
}

impl Default for VirCompactPacket64 {
    fn default() -> Self {
        Self {
            magic_tag: VIR_PACKET_MAGIC_BYTE,
            packet_type: VIR_PACKET_TYPE_COMPACT_64,
            flags: 0,
            segment_id: 0,
            xyz_start_mm: [0.0; 3],
            scale_xy_f16: 0x3C00, // 1.0 in fp16
            scale_area_f16: 0x3C00,
            dx_c1_5_q14: [0; 5],
            dy_c1_5_q14: [0; 5],
            area_c0_3_q12: [0; 4],
            v_start_q10_6: 0,
            v_cruise_q10_6: 0,
            v_end_q10_6: 0,
            temp_nozzle_offset_c: 95, // 120 + 95 = 215 C
            fan_part_pwm: 0,
            crc32c: 0,
        }
    }
}

impl VirCompactPacket64 {
    /// Serializes the compact packet into a 64-byte array.
    pub fn to_bytes(&self) -> [u8; 64] {
        let mut buf = [0u8; 64];
        buf[0] = self.magic_tag;
        buf[1] = self.packet_type;
        buf[2..4].copy_from_slice(&self.flags.to_le_bytes());
        buf[4..8].copy_from_slice(&self.segment_id.to_le_bytes());
        buf[8..12].copy_from_slice(&self.xyz_start_mm[0].to_le_bytes());
        buf[12..16].copy_from_slice(&self.xyz_start_mm[1].to_le_bytes());
        buf[16..20].copy_from_slice(&self.xyz_start_mm[2].to_le_bytes());
        buf[20..22].copy_from_slice(&self.scale_xy_f16.to_le_bytes());
        buf[22..24].copy_from_slice(&self.scale_area_f16.to_le_bytes());

        for i in 0..5 {
            buf[24 + i * 2..26 + i * 2].copy_from_slice(&self.dx_c1_5_q14[i].to_le_bytes());
            buf[34 + i * 2..36 + i * 2].copy_from_slice(&self.dy_c1_5_q14[i].to_le_bytes());
        }

        for i in 0..4 {
            buf[44 + i * 2..46 + i * 2].copy_from_slice(&self.area_c0_3_q12[i].to_le_bytes());
        }

        buf[52..54].copy_from_slice(&self.v_start_q10_6.to_le_bytes());
        buf[54..56].copy_from_slice(&self.v_cruise_q10_6.to_le_bytes());
        buf[56..58].copy_from_slice(&self.v_end_q10_6.to_le_bytes());
        buf[58] = self.temp_nozzle_offset_c;
        buf[59] = self.fan_part_pwm;
        buf[60..64].copy_from_slice(&self.crc32c.to_le_bytes());
        buf
    }

    /// Deserializes a compact packet from a 64-byte array.
    pub fn from_bytes(bytes: &[u8; 64]) -> Self {
        let mut dx_c1_5_q14 = [0i16; 5];
        let mut dy_c1_5_q14 = [0i16; 5];
        let mut area_c0_3_q12 = [0u16; 4];

        for i in 0..5 {
            dx_c1_5_q14[i] = i16::from_le_bytes([bytes[24 + i * 2], bytes[25 + i * 2]]);
            dy_c1_5_q14[i] = i16::from_le_bytes([bytes[34 + i * 2], bytes[35 + i * 2]]);
        }

        for i in 0..4 {
            area_c0_3_q12[i] = u16::from_le_bytes([bytes[44 + i * 2], bytes[45 + i * 2]]);
        }

        Self {
            magic_tag: bytes[0],
            packet_type: bytes[1],
            flags: u16::from_le_bytes([bytes[2], bytes[3]]),
            segment_id: u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
            xyz_start_mm: [
                f32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
                f32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
                f32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]),
            ],
            scale_xy_f16: u16::from_le_bytes([bytes[20], bytes[21]]),
            scale_area_f16: u16::from_le_bytes([bytes[22], bytes[23]]),
            dx_c1_5_q14,
            dy_c1_5_q14,
            area_c0_3_q12,
            v_start_q10_6: u16::from_le_bytes([bytes[52], bytes[53]]),
            v_cruise_q10_6: u16::from_le_bytes([bytes[54], bytes[55]]),
            v_end_q10_6: u16::from_le_bytes([bytes[56], bytes[57]]),
            temp_nozzle_offset_c: bytes[58],
            fan_part_pwm: bytes[59],
            crc32c: u32::from_le_bytes([bytes[60], bytes[61], bytes[62], bytes[63]]),
        }
    }

    /// Computes Castagnoli CRC-32C over the first 60 bytes.
    pub fn compute_crc32c(&self) -> u32 {
        let buf = self.to_bytes();
        crc32c(&buf[..60])
    }

    /// Seals the packet by computing and updating its CRC-32C digest.
    pub fn seal(&mut self) {
        self.crc32c = self.compute_crc32c();
    }

    /// Verifies the Castagnoli CRC-32C integrity checksum of the packet.
    pub fn verify(&self) -> bool {
        self.crc32c == self.compute_crc32c()
    }
}

/// 64-byte layer directory payload with 4-byte packed alignment matching audited AAPCS layouts.
#[repr(C, packed(4))]
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct VirLayerIndexEntry64Data {
    pub layer_index: u32,       // [0..4] 0-based layer number L
    pub first_segment_id: u32,  // [4..8] First segment_id on layer L
    pub segment_count: u32,     // [8..12] Number of packets in layer L
    pub byte_offset: u64,       // [12..20] Exact 64-bit file offset to first packet of layer L
    pub z_min_mm: f32,          // [20..24] Minimum Z coordinate on layer L [mm]
    pub z_max_mm: f32,          // [24..28] Maximum Z coordinate on layer L [mm]
    pub cum_extrusion_mm3: f64, // [28..36] Exact cumulative extruded volume at layer start [mm^3]
    pub cum_time_sec: f64,      // [36..44] Exact cumulative print time at layer start [s]
    pub bbox_xy_mm: [f32; 4],   // [44..60] Layer bounding box [xmin, ymin, xmax, ymax]
    pub crc32c: u32,            // [60..64] Castagnoli CRC-32C over bytes [0..60]
}

/// 64-byte cache-aligned O(1) indexed layer directory entry for Power-Loss Recovery (PLR) seeks.
#[repr(C, align(64))]
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct VirLayerIndexEntry64 {
    pub data: VirLayerIndexEntry64Data,
}

impl core::ops::Deref for VirLayerIndexEntry64 {
    type Target = VirLayerIndexEntry64Data;
    #[inline(always)]
    fn deref(&self) -> &Self::Target {
        &self.data
    }
}

impl core::ops::DerefMut for VirLayerIndexEntry64 {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.data
    }
}

impl Default for VirLayerIndexEntry64 {
    fn default() -> Self {
        Self {
            data: VirLayerIndexEntry64Data {
                layer_index: 0,
                first_segment_id: 0,
                segment_count: 0,
                byte_offset: 0,
                z_min_mm: 0.0,
                z_max_mm: 0.0,
                cum_extrusion_mm3: 0.0,
                cum_time_sec: 0.0,
                bbox_xy_mm: [0.0, 0.0, 220.0, 220.0],
                crc32c: 0,
            },
        }
    }
}

/// Fields describing one layer in the `.vir` layer index.
#[derive(Clone, Copy, Debug)]
pub struct LayerIndexSpec {
    pub layer_index: u32,
    pub first_segment_id: u32,
    pub segment_count: u32,
    pub byte_offset: u64,
    pub z_min_mm: f32,
    pub z_max_mm: f32,
    pub cum_extrusion_mm3: f64,
    pub cum_time_sec: f64,
    pub bbox_xy_mm: [f32; 4],
}

impl VirLayerIndexEntry64 {
    /// Creates a new layer index entry.
    pub const fn new(spec: LayerIndexSpec) -> Self {
        let LayerIndexSpec {
            layer_index,
            first_segment_id,
            segment_count,
            byte_offset,
            z_min_mm,
            z_max_mm,
            cum_extrusion_mm3,
            cum_time_sec,
            bbox_xy_mm,
        } = spec;
        Self {
            data: VirLayerIndexEntry64Data {
                layer_index,
                first_segment_id,
                segment_count,
                byte_offset,
                z_min_mm,
                z_max_mm,
                cum_extrusion_mm3,
                cum_time_sec,
                bbox_xy_mm,
                crc32c: 0,
            },
        }
    }

    /// Serializes the layer entry into a 64-byte array.
    pub fn to_bytes(&self) -> [u8; 64] {
        let mut buf = [0u8; 64];
        buf[0..4].copy_from_slice(&self.layer_index.to_le_bytes());
        buf[4..8].copy_from_slice(&self.first_segment_id.to_le_bytes());
        buf[8..12].copy_from_slice(&self.segment_count.to_le_bytes());
        buf[12..20].copy_from_slice(&self.byte_offset.to_le_bytes());
        buf[20..24].copy_from_slice(&self.z_min_mm.to_le_bytes());
        buf[24..28].copy_from_slice(&self.z_max_mm.to_le_bytes());
        buf[28..36].copy_from_slice(&self.cum_extrusion_mm3.to_le_bytes());
        buf[36..44].copy_from_slice(&self.cum_time_sec.to_le_bytes());
        for i in 0..4 {
            buf[44 + i * 4..48 + i * 4].copy_from_slice(&self.bbox_xy_mm[i].to_le_bytes());
        }
        buf[60..64].copy_from_slice(&self.crc32c.to_le_bytes());
        buf
    }

    /// Deserializes a layer entry from a 64-byte array.
    pub fn from_bytes(bytes: &[u8; 64]) -> Self {
        let mut bbox_xy_mm = [0.0f32; 4];
        for i in 0..4 {
            bbox_xy_mm[i] = f32::from_le_bytes([
                bytes[44 + i * 4],
                bytes[45 + i * 4],
                bytes[46 + i * 4],
                bytes[47 + i * 4],
            ]);
        }
        Self {
            data: VirLayerIndexEntry64Data {
                layer_index: u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
                first_segment_id: u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
                segment_count: u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
                byte_offset: u64::from_le_bytes([
                    bytes[12], bytes[13], bytes[14], bytes[15], bytes[16], bytes[17], bytes[18],
                    bytes[19],
                ]),
                z_min_mm: f32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]),
                z_max_mm: f32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]),
                cum_extrusion_mm3: f64::from_le_bytes([
                    bytes[28], bytes[29], bytes[30], bytes[31], bytes[32], bytes[33], bytes[34],
                    bytes[35],
                ]),
                cum_time_sec: f64::from_le_bytes([
                    bytes[36], bytes[37], bytes[38], bytes[39], bytes[40], bytes[41], bytes[42],
                    bytes[43],
                ]),
                bbox_xy_mm,
                crc32c: u32::from_le_bytes([bytes[60], bytes[61], bytes[62], bytes[63]]),
            },
        }
    }

    /// Computes Castagnoli CRC-32C over the first 60 bytes.
    pub fn compute_crc32c(&self) -> u32 {
        let buf = self.to_bytes();
        crc32c(&buf[..60])
    }

    /// Seals the layer entry by computing and updating its CRC-32C digest.
    pub fn seal(&mut self) {
        self.crc32c = self.compute_crc32c();
    }

    /// Verifies the Castagnoli CRC-32C integrity checksum of the layer entry.
    pub fn verify(&self) -> bool {
        self.crc32c == self.compute_crc32c()
    }

    /// Computes the exact file byte offset for a segment in $O(1)$ time:
    /// `byte_offset + (segment_id - first_segment_id) * packet_stride`
    #[inline(always)]
    pub fn seek_segment_offset(&self, segment_id: u32, packet_stride: u64) -> u64 {
        self.data.byte_offset
            + ((segment_id.saturating_sub(self.data.first_segment_id)) as u64) * packet_stride
    }

    #[inline(always)]
    pub fn layer_index(&self) -> u32 {
        self.data.layer_index
    }

    #[inline(always)]
    pub fn first_segment_id(&self) -> u32 {
        self.data.first_segment_id
    }

    #[inline(always)]
    pub fn segment_count(&self) -> u32 {
        self.data.segment_count
    }

    #[inline(always)]
    pub fn byte_offset(&self) -> u64 {
        self.data.byte_offset
    }

    #[inline(always)]
    pub fn z_min_mm(&self) -> f32 {
        self.data.z_min_mm
    }

    #[inline(always)]
    pub fn z_max_mm(&self) -> f32 {
        self.data.z_max_mm
    }

    #[inline(always)]
    pub fn cum_extrusion_mm3(&self) -> f64 {
        self.data.cum_extrusion_mm3
    }

    #[inline(always)]
    pub fn cum_time_sec(&self) -> f64 {
        self.data.cum_time_sec
    }

    #[inline(always)]
    pub fn bbox_xy_mm(&self) -> [f32; 4] {
        self.data.bbox_xy_mm
    }

    #[inline(always)]
    pub fn crc32c(&self) -> u32 {
        self.data.crc32c
    }
}

/// 64-byte cache-aligned file header for `.vir` binary streams.
#[repr(C, align(64))]
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct VirFileHeader64 {
    pub magic: [u8; 4],             // [0..4] "VIR\x01"
    pub version: u16,               // [4..6] Format version (1)
    pub flags: u16,                 // [6..8] Header flags
    pub layer_count: u32,           // [8..12] Total layer count
    pub total_segment_count: u32,   // [12..16] Monotonic total segment count
    pub layer_index_offset: u64,    // [16..24] 64-bit file offset to layer index table
    pub bed_temp_target_c: f32,     // [24..28] Target bed temperature (C)
    pub nozzle_temp_target_c: f32,  // [28..32] Target nozzle temperature (C)
    pub build_volume_min: [f32; 3], // [32..44] Min bed coordinates [0.0, 0.0, 0.0]
    pub build_volume_max: [f32; 3], // [44..56] Max bed coordinates [220.0, 220.0, 220.0]
    pub reserved: [u8; 4],          // [56..60] Alignment padding
    pub crc32c: u32,                // [60..64] Castagnoli CRC-32C over bytes [0..60]
}

impl Default for VirFileHeader64 {
    fn default() -> Self {
        Self {
            magic: *b"VIR\x01",
            version: 1,
            flags: 0,
            layer_count: 0,
            total_segment_count: 0,
            layer_index_offset: 64,
            bed_temp_target_c: 60.0,
            nozzle_temp_target_c: 215.0,
            build_volume_min: [0.0, 0.0, 0.0],
            build_volume_max: [220.0, 220.0, 220.0],
            reserved: [0; 4],
            crc32c: 0,
        }
    }
}

impl VirFileHeader64 {
    pub fn to_bytes(&self) -> [u8; 64] {
        let mut buf = [0u8; 64];
        buf[0..4].copy_from_slice(&self.magic);
        buf[4..6].copy_from_slice(&self.version.to_le_bytes());
        buf[6..8].copy_from_slice(&self.flags.to_le_bytes());
        buf[8..12].copy_from_slice(&self.layer_count.to_le_bytes());
        buf[12..16].copy_from_slice(&self.total_segment_count.to_le_bytes());
        buf[16..24].copy_from_slice(&self.layer_index_offset.to_le_bytes());
        buf[24..28].copy_from_slice(&self.bed_temp_target_c.to_le_bytes());
        buf[28..32].copy_from_slice(&self.nozzle_temp_target_c.to_le_bytes());
        for i in 0..3 {
            buf[32 + i * 4..36 + i * 4].copy_from_slice(&self.build_volume_min[i].to_le_bytes());
            buf[44 + i * 4..48 + i * 4].copy_from_slice(&self.build_volume_max[i].to_le_bytes());
        }
        buf[56..60].copy_from_slice(&self.reserved);
        buf[60..64].copy_from_slice(&self.crc32c.to_le_bytes());
        buf
    }

    pub fn compute_crc32c(&self) -> u32 {
        let buf = self.to_bytes();
        crc32c(&buf[..60])
    }

    pub fn seal(&mut self) {
        self.crc32c = self.compute_crc32c();
    }

    pub fn verify(&self) -> bool {
        self.crc32c == self.compute_crc32c()
    }
}
