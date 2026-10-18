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
use vectra_core::math::crc8_tmc2209;

/// TMC2209 Diagnostic & Interface Counter Register Addresses.
pub const REG_IFCNT: u8 = 0x02;
pub const REG_DRV_STATUS: u8 = 0x6F;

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
