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

/// TMC2209 Register Addresses (Section 5, TMC2209 Datasheet)
pub const REG_GCONF: u8 = 0x00;
pub const REG_IHOLD_IRUN: u8 = 0x10;
pub const REG_TPWMTHRS: u8 = 0x13;
pub const REG_MSCNT: u8 = 0x6A; // Read-Only 10-bit microstep phase counter (0..1023)
pub const REG_MSCURACT: u8 = 0x6B; // Read-Only actual sin/cos current (CUR_A, CUR_B)
pub const REG_CHOPCONF: u8 = 0x6C; // Chopper configuration register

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
            chopconf_dgram: Tmc2209WriteDatagram::new_write(
                REG_CHOPCONF,
                CHOPCONF_16MSTEP_INTERP256,
            ),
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
        for (idx, slot) in target_i.iter_mut().enumerate() {
            let theta = (core::f32::consts::FRAC_PI_2) * (idx as f32 / 256.0);
            let s1 = sin_f32(theta);
            let s3 = sin_f32(3.0 * theta + h3_phase_rad);
            let s5 = sin_f32(5.0 * theta + h5_phase_rad);
            let val = s1 + h3_rel_amp * s3 + h5_rel_amp * s5;
            let clamped = val.clamp(0.0, 1.0);
            *slot = round_f32(247.0 * clamped) as i32;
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

        let mslutsel = w0 | (w1 << 2) | (w2 << 4) | (w3 << 6) | (x1 << 8) | (x2 << 16) | (x3 << 24);

        let mslutstart: u32 = 0x00F70000; // START_SIN = 0, START_SIN90 = 247

        let mut mslut = [0u32; 8];
        let mut cur_val = 0i32;

        for idx in 0..256 {
            let is_seg0 = idx < 128;
            let rem_seg0 = if idx < 128 { 127 - idx } else { 0 } as i32;
            let rem_seg1 = if idx < 128 { 128 } else { 255 - idx } as i32;

            let min_rem = rem_seg0;
            let max_rem = rem_seg0 * 2 + rem_seg1;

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

/// Failure modes for a TMC2209 single-wire UART transaction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tmc2209Error {
    /// The transport rejected or could not transmit the datagram.
    WriteFailed,
    /// The reply did not arrive within the requested timeout.
    Timeout,
    /// The reply was shorter than the echoed request plus the 8-byte response.
    ShortReply,
    /// The reply sync nibble, broadcast address or register echo was wrong.
    InvalidReply,
    /// The reply CRC-8 did not match the datagram contents.
    ChecksumMismatch,
}

/// Abstract single-wire UART trait for mainboard (PC2, PA4, PC5) and eboard (PB10)
pub trait SingleWireUart {
    fn write_bytes(&mut self, buf: &[u8]) -> Result<(), Tmc2209Error>;
    fn read_exact(&mut self, buf: &mut [u8], timeout_us: u32) -> Result<(), Tmc2209Error>;
}

/// Computes the Trinamic UART CRC-8 (polynomial x^8 + x^2 + x^1 + 1 = 0x07, LSB-first shift)
#[inline(always)]
pub fn tmc2209_crc8(data: &[u8]) -> u8 {
    vectra_core::math::crc8_tmc2209(data)
}

/// Builds an 8-byte Write Datagram for the TMC2209 (Addr | 0x80)
pub fn encode_write_datagram(slave_addr: u8, reg_addr: u8, value: u32) -> [u8; 8] {
    let mut frame = [
        0x05, // Sync nibble (0b0101)
        slave_addr & 0x03,
        reg_addr | 0x80,
        ((value >> 24) & 0xFF) as u8,
        ((value >> 16) & 0xFF) as u8,
        ((value >> 8) & 0xFF) as u8,
        (value & 0xFF) as u8,
        0x00,
    ];
    frame[7] = tmc2209_crc8(&frame[0..7]);
    frame
}

/// Reads a 32-bit register (such as MSCNT 0x6A or MSCURACT 0x6B) over single-wire UART
pub fn read_register<U: SingleWireUart>(
    uart: &mut U,
    slave_addr: u8,
    reg_addr: u8,
) -> Result<u32, Tmc2209Error> {
    let mut req = [0x05, slave_addr & 0x03, reg_addr & 0x7F, 0x00];
    req[3] = tmc2209_crc8(&req[0..3]);
    uart.write_bytes(&req)?;
    // Single-wire UART echoes the 4-byte request followed by the 8-byte reply
    let mut rx_buf = [0u8; 12];
    uart.read_exact(&mut rx_buf, 2000)?;
    let reply = &rx_buf[4..12];
    if reply[0] != 0x05 || reply[1] != 0xFF || reply[2] != (reg_addr & 0x7F) {
        return Err(Tmc2209Error::InvalidReply);
    }
    if tmc2209_crc8(&reply[0..7]) != reply[7] {
        return Err(Tmc2209Error::ChecksumMismatch);
    }
    let val = ((reply[3] as u32) << 24)
        | ((reply[4] as u32) << 16)
        | ((reply[5] as u32) << 8)
        | (reply[6] as u32);
    Ok(val)
}

/// Reads the exact 10-bit electrical microstep phase (0..1023) from MSCNT (0x6A)
pub fn read_mscnt_phase<U: SingleWireUart>(
    uart: &mut U,
    slave_addr: u8,
) -> Result<u16, Tmc2209Error> {
    let raw = read_register(uart, slave_addr, REG_MSCNT)?;
    Ok((raw & 0x03FF) as u16)
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ChopConfParams {
    pub toff: u8,     // 1..15 (typically 1..8 for SpreadCycle)
    pub hstrt: u8,    // 0..7 (Hysteresis start = hstrt + 1)
    pub hend: u8,     // 0..15 (Hysteresis end = hend - 3)
    pub tbl: u8,      // 0..3 (16, 24, 36, 54 clocks)
    pub vsense: bool, // false: V_FS = 0.325V, true: V_FS = 0.180V
    pub mres: u8,     // 0: 256, 1: 128, 2: 64, 3: 32, 4: 16, 5: 8, 6: 4, 7: 2, 8: 1
    pub intpol: bool, // false recommended for VFA phase-stepping precision
    pub dedge: bool,  // Double-edge step pulses
}

impl ChopConfParams {
    /// Packs parameters into the 32-bit CHOPCONF (0x6C) register word
    #[inline]
    pub const fn pack(&self) -> u32 {
        ((self.toff as u32) & 0x0F)
            | (((self.hstrt as u32) & 0x07) << 4)
            | (((self.hend as u32) & 0x0F) << 7)
            | (((self.tbl as u32) & 0x03) << 15)
            | ((self.vsense as u32) << 17)
            | (((self.mres as u32) & 0x0F) << 24)
            | ((self.intpol as u32) << 28)
            | ((self.dedge as u32) << 29)
    }

    /// Estimates the upper-bound SpreadCycle chopper frequency (in Hz) at f_clk = 12 MHz
    #[inline]
    pub const fn max_chopper_freq_hz(&self, f_clk_hz: u32) -> u32 {
        let tbl_clks: u32 = match self.tbl & 0x03 {
            0 => 16,
            1 => 24,
            2 => 36,
            _ => 54,
        };
        let slow_decay_clks: u32 = 24 + 32 * (self.toff as u32);
        let total_cycle_clks: u32 = 2 * slow_decay_clks + 2 * tbl_clks;
        f_clk_hz / total_cycle_clks
    }

    /// Validates hardware constraints: HSTRT + HEND <= 16 and not (TOFF == 1 && TBL == 0)
    #[inline]
    pub const fn is_valid(&self) -> bool {
        if self.toff == 0 || self.toff > 8 {
            return false;
        }
        if self.toff == 1 && self.tbl == 0 {
            return false; // 16-clock blanking invalid with TOFF=1
        }
        if (self.hstrt as u16 + self.hend as u16) > 16 {
            return false;
        }
        true
    }
}

/// Analytical seed generator for AD5M 0.9A RMS steppers on 24V supply with 0.10 Ohm Rsense
pub fn analytical_ad5m_chopper_seed(
    v_supply: f32,
    i_rms: f32,
    l_henry: f32,
    r_ohm: f32,
) -> ChopConfParams {
    let f_clk = 12_000_000.0_f32;
    let tbl: u8 = 1; // 24 clocks (2.0 us) optimal for <1.5A RMS at 24V
    let toff: u8 = 3; // 41.67 kHz upper bound (>30 kHz ultrasonic threshold)

    // Compute coil current ripple during slow decay and convert to hysteresis LSBs
    let i_peak = i_rms * core::f32::consts::SQRT_2;
    let t_sd = (24.0 + 32.0 * (toff as f32)) / f_clk;
    let di_decay = (i_peak * r_ohm + 0.7) * t_sd / l_henry;
    let h_ratio = (di_decay / i_peak) * 64.0 * (v_supply / 24.0);
    let h_total = (h_ratio as i32).clamp(-2, 12);

    // Split rule: maximize HSTRT first, assign remainder to HEND (where H_eff = HSTRT + 1 + HEND - 3)
    let target_sum = (h_total + 2).clamp(0, 16) as u8;
    let hstrt = if target_sum > 7 { 7 } else { target_sum };
    let hend = (target_sum - hstrt).min(15);

    ChopConfParams {
        toff,
        hstrt,
        hend,
        tbl,
        vsense: true, // At 0.10 Ohm & 0.9A RMS (1.27A peak), vsense=1 (180mV FS) gives finer DAC resolution
        mres: 4,      // 16 native microsteps (matches AD5M stock microsteps: 16)
        intpol: false, // Disable MicroPlyer delay for deterministic step-phase pre-distortion
        dedge: false,
    }
}

/// Coordinate-Descent Optimizer following Trinamic AN-001 tuning order:
/// Phase 1: Joint (TBL, TOFF) -> Phase 2: HSTRT -> Phase 3: HEND
pub fn coordinate_descent_chopper_tune<F>(
    initial: ChopConfParams,
    skip_audible_below_hz: u32,
    mut measure_vibration_score: F,
) -> (ChopConfParams, f32)
where
    F: FnMut(ChopConfParams) -> f32, // Returns mean(fwd, rev) RMS accel + click penalty
{
    let mut best_cfg = initial;
    let mut best_score = f32::MAX;

    // Evaluate candidate with ultrasonic penalty / exclusion
    let mut eval = |cfg: ChopConfParams| -> f32 {
        if !cfg.is_valid() {
            return f32::MAX;
        }
        let f_chop = cfg.max_chopper_freq_hz(12_000_000);
        if f_chop < skip_audible_below_hz {
            return f32::MAX;
        }
        let raw_score = measure_vibration_score(cfg);
        // Apply 25% penalty if below 30 kHz audible ceiling
        if f_chop < 30_000 {
            raw_score * 1.25
        } else {
            raw_score
        }
    };

    // Step 1: Joint sweep over (TBL in 1..=2, TOFF in 2..=5) at seed HSTRT/HEND
    for tbl in 1..=2 {
        for toff in 2..=5 {
            let mut cand = best_cfg;
            cand.tbl = tbl;
            cand.toff = toff;
            let score = eval(cand);
            if score < best_score {
                best_score = score;
                best_cfg = cand;
            }
        }
    }

    // Step 2: Sweep HSTRT in 0..=7 holding optimal (TBL, TOFF)
    for hstrt in 0..=7 {
        let mut cand = best_cfg;
        cand.hstrt = hstrt;
        let score = eval(cand);
        if score < best_score {
            best_score = score;
            best_cfg = cand;
        }
    }

    // Step 3: Sweep HEND in 0..=12 holding optimal (TBL, TOFF, HSTRT)
    for hend in 0..=12 {
        let mut cand = best_cfg;
        cand.hend = hend;
        let score = eval(cand);
        if score < best_score {
            best_score = score;
            best_cfg = cand;
        }
    }

    (best_cfg, best_score)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tmc2209_mslut_synthesis_monotonicity_and_uart_datagrams() {
        // Synthesize harmonic cancellation table with 3rd and 5th harmonics
        let table = Tmc2209Driver::synthesize_mslut_harmonic_cancellation(0.06, 0.35, 0.02, -0.25);

        // Verify quarter-wave monotonicity
        assert!(
            table.is_monotonic(),
            "Reconstructed microstep table must be monotonic non-decreasing"
        );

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
            let dgram = Tmc2209WriteDatagram {
                bytes: *dgram_bytes,
            };
            assert!(
                dgram.verify(),
                "Datagram {} failed CRC8 or format check",
                idx
            );
            assert_eq!(dgram.bytes[0], 0x05, "Datagram sync byte mismatch");
            assert_eq!(dgram.bytes[1], 0x00, "Slave address mismatch");

            let target_reg = if idx < 8 {
                0x60 + idx as u8
            } else if idx == 8 {
                0x68
            } else {
                0x69
            };
            assert_eq!(
                dgram.bytes[2],
                target_reg | 0x80,
                "Register address mismatch"
            );
        }
    }

    #[test]
    fn test_analytical_ad5m_chopper_seed_frequency() {
        let seed = analytical_ad5m_chopper_seed(24.0, 0.9, 0.003, 3.5);
        assert!(
            seed.is_valid(),
            "Analytical seed must be a valid ChopConfParams"
        );
        assert_eq!(seed.toff, 3);
        assert_eq!(seed.tbl, 1);
        let freq = seed.max_chopper_freq_hz(12_000_000);
        assert_eq!(
            freq, 41666,
            "Analytical seed SpreadCycle upper bound must be exactly 41,666 Hz, got {}",
            freq
        );
        let packed = seed.pack();
        assert_eq!(packed & 0x0F, 3); // toff
        assert_eq!((packed >> 15) & 0x03, 1); // tbl
        assert_ne!((packed >> 17) & 0x01, 0); // vsense = true
        assert_eq!((packed >> 24) & 0x0F, 4); // mres = 4 (16 microsteps)
    }

    struct MockSingleWireUart {
        last_tx: [u8; 4],
        reply_val: u32,
    }

    impl SingleWireUart for MockSingleWireUart {
        fn write_bytes(&mut self, buf: &[u8]) -> Result<(), Tmc2209Error> {
            if buf.len() == 4 {
                self.last_tx.copy_from_slice(buf);
                Ok(())
            } else {
                Err(Tmc2209Error::WriteFailed)
            }
        }

        fn read_exact(&mut self, buf: &mut [u8], _timeout_us: u32) -> Result<(), Tmc2209Error> {
            if buf.len() != 12 {
                return Err(Tmc2209Error::ShortReply);
            }
            // Echo back the 4-byte request
            buf[0..4].copy_from_slice(&self.last_tx);
            // Append the 8-byte reply: [0x05, 0xFF, reg_addr, d3, d2, d1, d0, crc8]
            let reg = self.last_tx[2] & 0x7F;
            buf[4] = 0x05;
            buf[5] = 0xFF;
            buf[6] = reg;
            buf[7] = ((self.reply_val >> 24) & 0xFF) as u8;
            buf[8] = ((self.reply_val >> 16) & 0xFF) as u8;
            buf[9] = ((self.reply_val >> 8) & 0xFF) as u8;
            buf[10] = (self.reply_val & 0xFF) as u8;
            buf[11] = tmc2209_crc8(&buf[4..11]);
            Ok(())
        }
    }

    #[test]
    fn test_read_mscnt_phase_and_read_register() {
        let mut mock = MockSingleWireUart {
            last_tx: [0u8; 4],
            reply_val: 0x0000_02AB, // Phase 683 (out of 1023)
        };

        let phase = read_mscnt_phase(&mut mock, 0x00).expect("read_mscnt_phase must succeed");
        assert_eq!(phase, 683);
        assert_eq!(mock.last_tx[0], 0x05);
        assert_eq!(mock.last_tx[1], 0x00);
        assert_eq!(mock.last_tx[2], REG_MSCNT);

        // Verify write datagram encoding
        let dgram = encode_write_datagram(0x00, REG_CHOPCONF, 0x1234_5678);
        assert_eq!(dgram[0], 0x05);
        assert_eq!(dgram[1], 0x00);
        assert_eq!(dgram[2], REG_CHOPCONF | 0x80);
        assert_eq!(dgram[7], tmc2209_crc8(&dgram[0..7]));
    }

    #[test]
    fn test_coordinate_descent_chopper_tune() {
        let seed = analytical_ad5m_chopper_seed(24.0, 0.9, 0.003, 3.5);

        // Synthetic vibration score: convex quadratic around optimal params (tbl=2, toff=3, hstrt=4, hend=2)
        let eval_score = |cfg: ChopConfParams| -> f32 {
            let dtbl = (cfg.tbl as f32) - 2.0;
            let dtoff = (cfg.toff as f32) - 3.0;
            let dhstrt = (cfg.hstrt as f32) - 4.0;
            let dhend = (cfg.hend as f32) - 2.0;
            10.0 + dtbl * dtbl * 5.0
                + dtoff * dtoff * 3.0
                + dhstrt * dhstrt * 2.0
                + dhend * dhend * 1.5
        };

        let (best_cfg, best_score) = coordinate_descent_chopper_tune(seed, 25_000, eval_score);
        assert!(best_cfg.is_valid());
        assert_eq!(best_cfg.tbl, 2);
        assert_eq!(best_cfg.toff, 3);
        assert_eq!(best_cfg.hstrt, 4);
        assert_eq!(best_cfg.hend, 2);
        assert!((best_score - 10.0).abs() < 1e-4);
    }
}
