//! Dedicated Single-Wire UART Driver for Trinamic TMC2209 Stepper ICs (`tmc2209.rs`).
//!
//! Hardware Audit Correction: Instead of multiplexing drivers onto a shared bus with
//! addresses `0..2`, the AD5M mainboard routes dedicated single-wire UART lines to each driver:
//! - X-Axis (CoreXY Motor A): `PC2` (Slave Address `0x00`, $0.90\text{ A}$ RMS, `IHOLD_IRUN = 0x0008_1616`)
//! - Y-Axis (CoreXY Motor B): `PA4` (Slave Address `0x00`, $0.90\text{ A}$ RMS, `IHOLD_IRUN = 0x0008_1616`)
//! - Z-Axis (Lead Screw): `PC5` (Slave Address `0x00`, $0.60\text{ A}$ RMS, `IHOLD_IRUN = 0x0004_0E0E`)
//! - Extruder (Toolhead): `eboard:PB10` (Slave Address `0x00`, $0.80\text{ A}$ RMS, `IHOLD_IRUN = 0x0006_1313`)
//!
//! Supports 64-bit Write Datagrams, 32-bit Read-Request Datagrams, `IFCNT` (`0x02`) write
//! transmission verification, and `DRV_STATUS` (`0x6F`) thermal/short/open-load diagnostics.

use vectra_core::hardware_map::tmc2209_profiles::*;
use vectra_core::math::{crc8_tmc2209, round_f32, sin_f32};

/// TMC2209 Diagnostic & Interface Counter Register Addresses.
pub const REG_IFCNT: u8 = 0x02;
pub const REG_DRV_STATUS: u8 = 0x6F;

/// TMC2209 Microstep Lookup Table (MSLUT) Register Addresses (0x60..=0x69).
pub const REG_MSLUT0: u8 = 0x60;
pub const REG_MSLUT1: u8 = 0x61;
pub const REG_MSLUT2: u8 = 0x62;
pub const REG_MSLUT3: u8 = 0x63;
pub const REG_MSLUT4: u8 = 0x64;
pub const REG_MSLUT5: u8 = 0x65;
pub const REG_MSLUT6: u8 = 0x66;
pub const REG_MSLUT7: u8 = 0x67;
pub const REG_MSLUTSEL: u8 = 0x68;
pub const REG_MSLUTSTART: u8 = 0x69;

/// Identifies one of the 4 dedicated single-wire TMC2209 UART channels in the AD5M.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tmc2209AxisChannel {
    /// Mainboard `PC2`: CoreXY Motor A ($0.90\text{ A}$ RMS).
    XAxisPc2,
    /// Mainboard `PA4`: CoreXY Motor B ($0.90\text{ A}$ RMS).
    YAxisPa4,
    /// Mainboard `PC5`: Z Lead Screw ($0.60\text{ A}$ RMS).
    ZAxisPc5,
    /// Toolhead `eboard:PB10`: Direct-Drive Extruder ($0.80\text{ A}$ RMS).
    ExtruderEboardPb10,
}

/// 8-byte (64-bit) TMC2209 Single-Wire UART Write Datagram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Tmc2209WriteDatagram {
    pub bytes: [u8; 8],
}

impl Tmc2209WriteDatagram {
    /// Sync nibble (`0x05`) required by all TMC2209 UART transactions.
    pub const SYNC_BYTE: u8 = 0x05;

    /// Constructs a CRC-8-ATM authenticated 8-byte write datagram targeting `SLAVE_ADDR = 0x00`.
    #[inline(always)]
    pub const fn new_write(reg_addr: u8, data: u32) -> Self {
        let b0 = Self::SYNC_BYTE;
        let b1 = SLAVE_ADDR; // Always 0x00 on dedicated single-wire AD5M pins
        let b2 = reg_addr | 0x80; // Write bit (Bit 7) asserted
        let d = data.to_be_bytes(); // TMC2209 transmits 32-bit register payload MSB-first (bytes 3..6)
        let header = [b0, b1, b2, d[0], d[1], d[2], d[3]];
        let crc = crc8_tmc2209(&header);
        Self {
            bytes: [b0, b1, b2, d[0], d[1], d[2], d[3], crc],
        }
    }

    /// Verifies the CRC-8-ATM byte and slave address of the datagram.
    #[inline(always)]
    pub const fn verify(&self) -> bool {
        if self.bytes[0] != Self::SYNC_BYTE || self.bytes[1] != SLAVE_ADDR {
            return false;
        }
        let header = [
            self.bytes[0],
            self.bytes[1],
            self.bytes[2],
            self.bytes[3],
            self.bytes[4],
            self.bytes[5],
            self.bytes[6],
        ];
        crc8_tmc2209(&header) == self.bytes[7]
    }
}

/// 4-byte (32-bit) TMC2209 Single-Wire UART Read-Request Datagram (`[0x05, 0x00, reg & 0x7F, crc8]`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Tmc2209ReadRequestDatagram {
    pub bytes: [u8; 4],
}

impl Tmc2209ReadRequestDatagram {
    #[inline(always)]
    pub const fn new_read_request(reg_addr: u8) -> Self {
        let b0 = Tmc2209WriteDatagram::SYNC_BYTE;
        let b1 = SLAVE_ADDR;
        let b2 = reg_addr & 0x7F; // Bit 7 = 0 for Read Request
        let crc = crc8_tmc2209(&[b0, b1, b2]);
        Self {
            bytes: [b0, b1, b2, crc],
        }
    }

    /// Decodes an 8-byte reply datagram (`[0x05, 0xFF, reg, d3, d2, d1, d0, crc8]`) returned by the TMC2209.
    #[inline(always)]
    pub const fn decode_reply(reply: [u8; 8]) -> Option<(u8, u32)> {
        if reply[0] != Tmc2209WriteDatagram::SYNC_BYTE || reply[1] != 0xFF {
            return None;
        }
        let header = [
            reply[0], reply[1], reply[2], reply[3], reply[4], reply[5], reply[6],
        ];
        if crc8_tmc2209(&header) != reply[7] {
            return None;
        }
        let val = u32::from_be_bytes([reply[3], reply[4], reply[5], reply[6]]);
        Some((reply[2], val))
    }
}

/// Decoded `DRV_STATUS` (`0x6F`) diagnostic flags from a TMC2209 driver IC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tmc2209DrvStatusDiagnostics {
    pub overtemp_prewarning_otpw: bool,
    pub overtemp_fault_ot: bool,
    pub short_to_gnd_a: bool,
    pub short_to_gnd_b: bool,
    pub open_load_a: bool,
    pub open_load_b: bool,
    pub stealthchop_active: bool,
    pub standstill_stst: bool,
    pub cs_actual: u8,
}

impl Tmc2209DrvStatusDiagnostics {
    #[inline(always)]
    pub const fn from_raw(raw: u32) -> Self {
        Self {
            overtemp_prewarning_otpw: (raw & (1 << 0)) != 0,
            overtemp_fault_ot: (raw & (1 << 1)) != 0,
            short_to_gnd_a: (raw & (1 << 2)) != 0,
            short_to_gnd_b: (raw & (1 << 3)) != 0,
            open_load_a: (raw & (1 << 6)) != 0,
            open_load_b: (raw & (1 << 7)) != 0,
            stealthchop_active: (raw & (1 << 30)) != 0,
            standstill_stst: (raw & (1 << 31)) != 0,
            cs_actual: ((raw >> 16) & 0x1F) as u8,
        }
    }

    #[inline(always)]
    pub const fn is_healthy(&self) -> bool {
        !self.overtemp_fault_ot && !self.short_to_gnd_a && !self.short_to_gnd_b
    }
}

/// Complete startup initialization sequence (GCONF, IHOLD_IRUN, CHOPCONF + IFCNT readback) for a TMC2209 channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tmc2209InitSequence {
    pub channel: Tmc2209AxisChannel,
    pub gconf_dgram: Tmc2209WriteDatagram,
    pub ihold_irun_dgram: Tmc2209WriteDatagram,
    pub chopconf_dgram: Tmc2209WriteDatagram,
    pub ifcnt_verify_req: Tmc2209ReadRequestDatagram,
}

impl Tmc2209InitSequence {
    /// Generates the audited initialization sequence for the specified AD5M axis driver.
    pub const fn for_axis(channel: Tmc2209AxisChannel) -> Self {
        let ihold_irun_val = match channel {
            Tmc2209AxisChannel::XAxisPc2 | Tmc2209AxisChannel::YAxisPa4 => IHOLD_IRUN_XY_090A_RMS,
            Tmc2209AxisChannel::ZAxisPc5 => IHOLD_IRUN_Z_060A_RMS,
            Tmc2209AxisChannel::ExtruderEboardPb10 => IHOLD_IRUN_E_080A_RMS,
        };
        Self {
            channel,
            gconf_dgram: Tmc2209WriteDatagram::new_write(REG_GCONF, GCONF_DEFAULT),
            ihold_irun_dgram: Tmc2209WriteDatagram::new_write(REG_IHOLD_IRUN, ihold_irun_val),
            chopconf_dgram: Tmc2209WriteDatagram::new_write(REG_CHOPCONF, CHOPCONF_16MSTEP_INTERP256),
            ifcnt_verify_req: Tmc2209ReadRequestDatagram::new_read_request(REG_IFCNT),
        }
    }
}

/// 256-entry quarter-wave Microstep Look-Up Table (MSLUT) for TMC2209 driver ICs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tmc2209MslutTable {
    /// 256 differential delta bits across eight 32-bit registers (`MSLUT[0..7]`, `0x60..=0x67`)
    pub mslut: [u32; 8],
    /// Segment boundaries and slope width selectors (`0x68`)
    pub mslutsel: u32,
    /// Absolute current offsets `START_SIN` (bits 7..0) and `START_SIN90` (bits 23..16) (`0x69`)
    pub mslutstart: u32,
}

impl Tmc2209MslutTable {
    /// Reconstructs the 257 discrete quarter-wave microstep current values $I(0..=256)$
    /// using the Trinamic hardware delta decoding algorithm.
    pub fn reconstruct_quarter_wave(&self) -> [u8; 257] {
        let mut currents = [0u8; 257];
        let start_sin = (self.mslutstart & 0xFF) as u8;
        currents[0] = start_sin;

        let w0 = (self.mslutsel & 0x03) as i32;
        let w1 = ((self.mslutsel >> 2) & 0x03) as i32;
        let w2 = ((self.mslutsel >> 4) & 0x03) as i32;
        let w3 = ((self.mslutsel >> 6) & 0x03) as i32;

        let x1 = ((self.mslutsel >> 8) & 0xFF) as usize;
        let x2 = ((self.mslutsel >> 16) & 0xFF) as usize;
        let x3 = ((self.mslutsel >> 24) & 0xFF) as usize;

        let mut cur = start_sin as i32;
        for idx in 0..256 {
            let reg = idx / 32;
            let bit_pos = idx % 32;
            let bit = ((self.mslut[reg] >> bit_pos) & 1) as i32;

            let w = if idx < x1 {
                w0
            } else if idx < x2 {
                w1
            } else if idx < x3 {
                w2
            } else {
                w3
            };

            let delta = w - 1 + bit;
            cur += delta;
            currents[idx + 1] = if cur < 0 {
                0
            } else if cur > 255 {
                255
            } else {
                cur as u8
            };
        }

        currents
    }

    /// Verifies whether the reconstructed current waveform is strictly monotonic non-decreasing.
    pub fn is_monotonic(&self) -> bool {
        let currents = self.reconstruct_quarter_wave();
        for i in 0..256 {
            if currents[i + 1] < currents[i] {
                return false;
            }
        }
        true
    }
}

/// Dedicated single-wire UART executive driver for a TMC2209 channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tmc2209Driver {
    pub channel: Tmc2209AxisChannel,
}

impl Tmc2209Driver {
    pub const fn new(channel: Tmc2209AxisChannel) -> Self {
        Self { channel }
    }

    /// Synthesizes custom microstep lookup table (MSLUT) for 3rd and 5th harmonic cancellation:
    /// $$I(idx) = 247 \cdot \text{clamp}\left(\sin(\theta) + A_3 \sin(3\theta + \phi_3) + A_5 \sin(5\theta + \phi_5), 0.0, 1.0\right)$$
    pub fn synthesize_mslut_harmonic_cancellation(
        h3_rel_amp: f32,
        h3_phase_rad: f32,
        h5_rel_amp: f32,
        h5_phase_rad: f32,
    ) -> Tmc2209MslutTable {
        let mut target_i = [0i32; 257];
        for idx in 0..=256 {
            let theta = (core::f32::consts::FRAC_PI_2) * (idx as f32 / 256.0);
            let s1 = sin_f32(theta);
            let s3 = sin_f32(3.0 * theta + h3_phase_rad);
            let s5 = sin_f32(5.0 * theta + h5_phase_rad);
            let val = s1 + h3_rel_amp * s3 + h5_rel_amp * s5;
            let clamped = if val < 0.0 {
                0.0
            } else if val > 1.0 {
                1.0
            } else {
                val
            };
            target_i[idx] = round_f32(247.0 * clamped) as i32;
        }
        target_i[0] = 0;
        target_i[256] = 247;

        // Standard Trinamic segment configuration:
        // W0 = 2 (deltas 1 or 2), W1 = 1 (deltas 0 or 1), W2 = 1, W3 = 1
        // X1 = 128, X2 = 255, X3 = 255
        let w0: u32 = 2;
        let w1: u32 = 1;
        let w2: u32 = 1;
        let w3: u32 = 1;
        let x1: u32 = 128;
        let x2: u32 = 255;
        let x3: u32 = 255;

        let mslutsel = w0
            | (w1 << 2)
            | (w2 << 4)
            | (w3 << 6)
            | (x1 << 8)
            | (x2 << 16)
            | (x3 << 24);

        let mslutstart: u32 = 0x00F70000; // START_SIN = 0, START_SIN90 = 247

        let mut mslut = [0u32; 8];
        let mut cur_val = 0i32;

        for idx in 0..256 {
            let is_seg0 = idx < 128;
            let rem_seg0 = if idx < 128 { 127 - idx } else { 0 } as i32;
            let rem_seg1 = if idx < 128 { 128 } else { 255 - idx } as i32;

            let min_rem = rem_seg0 * 1 + rem_seg1 * 0;
            let max_rem = rem_seg0 * 2 + rem_seg1 * 1;

            let (d0, d1) = if is_seg0 { (1, 2) } else { (0, 1) };
            let targ = target_i[idx + 1];

            let need0 = 247 - (cur_val + d0);
            let feasible0 = need0 >= min_rem && need0 <= max_rem;

            let need1 = 247 - (cur_val + d1);
            let feasible1 = need1 >= min_rem && need1 <= max_rem;

            let chosen_bit = if feasible0 && feasible1 {
                let err0 = ((cur_val + d0) - targ).abs();
                let err1 = ((cur_val + d1) - targ).abs();
                if err1 < err0 {
                    1
                } else {
                    0
                }
            } else if feasible1 {
                1
            } else {
                0
            };

            let delta = if chosen_bit == 1 { d1 } else { d0 };
            cur_val += delta;

            let reg = idx / 32;
            let bit_pos = idx % 32;
            if chosen_bit == 1 {
                mslut[reg] |= 1 << bit_pos;
            }
        }

        Tmc2209MslutTable {
            mslut,
            mslutsel,
            mslutstart,
        }
    }

    /// Builds the 10 CRC8-protected 64-bit UART write datagrams for `REG_MSLUT0..=REG_MSLUT7`,
    /// `REG_MSLUTSEL`, and `REG_MSLUTSTART` targeting this driver channel.
    pub fn build_mslut_uart_datagrams(&self, table: &Tmc2209MslutTable) -> [[u8; 8]; 10] {
        let regs = [
            (REG_MSLUT0, table.mslut[0]),
            (REG_MSLUT1, table.mslut[1]),
            (REG_MSLUT2, table.mslut[2]),
            (REG_MSLUT3, table.mslut[3]),
            (REG_MSLUT4, table.mslut[4]),
            (REG_MSLUT5, table.mslut[5]),
            (REG_MSLUT6, table.mslut[6]),
            (REG_MSLUT7, table.mslut[7]),
            (REG_MSLUTSEL, table.mslutsel),
            (REG_MSLUTSTART, table.mslutstart),
        ];

        let mut out = [[0u8; 8]; 10];
        for (i, &(reg, val)) in regs.iter().enumerate() {
            out[i] = Tmc2209WriteDatagram::new_write(reg, val).bytes;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tmc2209_mslut_synthesis_monotonicity_and_uart_datagrams() {
        // Synthesize harmonic cancellation table with 3rd and 5th harmonics
        let table = Tmc2209Driver::synthesize_mslut_harmonic_cancellation(0.06, 0.35, 0.02, -0.25);

        // Verify quarter-wave monotonicity
        assert!(table.is_monotonic(), "Reconstructed microstep table must be monotonic non-decreasing");

        let currents = table.reconstruct_quarter_wave();
        assert_eq!(currents[0], 0, "Quarter wave start must be 0");
        assert_eq!(currents[256], 247, "Quarter wave peak must be 247");

        for i in 0..256 {
            assert!(
                currents[i + 1] >= currents[i],
                "Currents must be non-decreasing: step {} has {} followed by {}",
                i,
                currents[i],
                currents[i + 1]
            );
        }

        // Build UART datagrams targeting Motor A (PC2)
        let driver = Tmc2209Driver::new(Tmc2209AxisChannel::XAxisPc2);
        let dgrams = driver.build_mslut_uart_datagrams(&table);
        assert_eq!(dgrams.len(), 10);

        for (idx, dgram_bytes) in dgrams.iter().enumerate() {
            let dgram = Tmc2209WriteDatagram { bytes: *dgram_bytes };
            assert!(dgram.verify(), "Datagram {} failed CRC8 or format check", idx);
            assert_eq!(dgram.bytes[0], 0x05, "Datagram sync byte mismatch");
            assert_eq!(dgram.bytes[1], 0x00, "Slave address mismatch");

            let target_reg = if idx < 8 {
                0x60 + idx as u8
            } else if idx == 8 {
                0x68
            } else {
                0x69
            };
            assert_eq!(dgram.bytes[2], target_reg | 0x80, "Register address mismatch");
        }
    }
}
