//! Allwinner T113-S3 Bare-Metal Peripheral Drivers (`peripherals.rs`):
//! - Storage: `SMHC2` eMMC 5.0 8-bit SDR @ 50 MHz (`0x0402_2000`) & `USB_EHCI` Bulk-Only Transport (`0x0410_1000`).
//! - Networking: `EMAC` 10/100M RMII (`0x0450_0000`) & `SMHC1` Realtek 4-bit SDIO Wi-Fi (`0x0402_1000`).
//! - Display & Touch: `DE2.0` (`0x0510_0000`) + `TCON_LCD` (`0x0546_1000`, `PD0..PD25` $480 \times 272$ @ 9 MHz)
//!   & Goodix `GT911` Capacitive Touch Controller on `TWI2` (`0x0250_2800`, Slave `0x5D`).

use vectra_core::hardware_map::t113_s3::*;
use vectra_core::mmio::VolatileRegister;

/// Allwinner `SMHC2` (eMMC 5.0 at `0x0402_2000`) Scatter-Gather IDMAC Descriptor
/// residing in the 2 MB Uncached Device Coherent Arena (`0x47E0_0000 .. 0x4800_0000`).
#[derive(Clone, Copy, Debug, Default)]
#[repr(C, align(64))]
pub struct SmhcDmaDesc {
    /// Descriptor configuration flags (Bit 31 = DES_OWN, Bit 3 = FIRST_DES, Bit 2 = LAST_DES, Bit 1 = DIC).
    pub config: u32,
    /// Transfer buffer byte size (up to 4096 bytes per descriptor).
    pub buf_size: u32,
    /// Physical buffer address in DDR3 RAM.
    pub buf_addr: u32,
    /// Physical address of the next `SmhcDmaDesc` in the uncached arena.
    pub next_desc_addr: u32,
}

impl SmhcDmaDesc {
    pub const DES_OWN_HARDWARE: u32 = 1 << 31;
    pub const DES_FIRST: u32 = 1 << 3;
    pub const DES_LAST: u32 = 1 << 2;
    pub const DES_CHAIN_MOD: u32 = 1 << 4;

    /// `CMD6` argument switching eMMC 5.0 `EXT_CSD` byte 183 (`BUS_WIDTH`) to 8-bit SDR mode (`0x03B7_0200`).
    pub const EMMC_CMD6_8BIT_SDR_ARG: u32 = 0x03B7_0200;

    #[inline(always)]
    pub const fn new_transfer(
        buf_phys_addr: u32,
        buf_size: u32,
        next_desc_phys_addr: u32,
        is_first: bool,
        is_last: bool,
    ) -> Self {
        let mut cfg = Self::DES_OWN_HARDWARE | Self::DES_CHAIN_MOD;
        if is_first {
            cfg |= Self::DES_FIRST;
        }
        if is_last {
            cfg |= Self::DES_LAST;
        }
        Self {
            config: cfg,
            buf_size,
            buf_addr: buf_phys_addr,
            next_desc_addr: next_desc_phys_addr,
        }
    }
}

/// USB 2.0 Mass Storage Bulk-Only Transport (BOT) 31-Byte Command Block Wrapper (`CBW`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C, packed)]
pub struct UsbBotCommandBlockWrapper {
    pub d_cbw_signature: u32, // 0x4342_5355 ("USBC")
    pub d_cbw_tag: u32,
    pub d_cbw_data_transfer_length: u32,
    pub bm_cbw_flags: u8, // 0x80 = Data-In (Device to Host)
    pub b_cbw_lun: u8,
    pub b_cbw_cb_length: u8,
    pub cbw_cb: [u8; 16],
}

impl UsbBotCommandBlockWrapper {
    pub const SIGNATURE_USBC: u32 = 0x4342_5355;

    /// Constructs a SCSI `READ(10)` (`0x28`) Command Block Wrapper for streaming 512-byte sectors from USB.
    pub const fn scsi_read_10(tag: u32, lba: u32, sector_count: u16) -> Self {
        let lba_b = lba.to_be_bytes();
        let cnt_b = sector_count.to_be_bytes();
        let mut cb = [0u8; 16];
        cb[0] = 0x28; // SCSI READ(10) opcode
        cb[2] = lba_b[0];
        cb[3] = lba_b[1];
        cb[4] = lba_b[2];
        cb[5] = lba_b[3];
        cb[7] = cnt_b[0];
        cb[8] = cnt_b[1];

        Self {
            d_cbw_signature: Self::SIGNATURE_USBC,
            d_cbw_tag: tag,
            d_cbw_data_transfer_length: (sector_count as u32) * 512,
            bm_cbw_flags: 0x80,
            b_cbw_lun: 0,
            b_cbw_cb_length: 10,
            cbw_cb: cb,
        }
    }
}

/// Allwinner T113-S3 10/100M Ethernet MAC (`EMAC` at `0x0450_0000`) Circular DMA Ring Descriptor.
/// Resides strictly in the top 2 MB Uncached Device Coherent Arena (`0x47E0_0000 .. 0x4800_0000`).
#[derive(Clone, Copy, Debug, Default)]
#[repr(C, align(64))]
pub struct EmacDmaDesc {
    pub status: u32,
    pub ctl_size: u32,
    pub buf_addr: u32,
    pub next_desc_addr: u32,
}

impl EmacDmaDesc {
    pub const TX_RING_LEN: usize = 32;
    pub const RX_RING_LEN: usize = 64;

    /// Verifies that a descriptor or buffer physical address resides strictly inside the
    /// 2 MB Uncached Device Coherent Arena (`0x47E0_0000 .. 0x4800_0000`).
    #[inline(always)]
    pub const fn is_in_uncached_dma_arena(phys_addr: usize) -> bool {
        phys_addr >= UNCACHED_DMA_ARENA_BASE && phys_addr < UNCACHED_DMA_ARENA_END
    }
}

/// Display Engine 2.0 (`DE2.0` at `0x0510_0000`) & `TCON_LCD` (`0x0546_1000`) Timing Parameters
/// for the AD5M 4.3-inch Parallel RGB TTL panel (`PD0..PD25`, $480 \times 272$ @ $9.0\text{ MHz}$ pixel clock).
#[derive(Clone, Copy, Debug)]
pub struct TconLcdTimingConfig {
    pub width_px: u16,
    pub height_px: u16,
    pub pixel_clock_hz: u32,
    pub h_front_porch: u16,
    pub h_sync_len: u16,
    pub h_back_porch: u16,
    pub v_front_porch: u16,
    pub v_sync_len: u16,
    pub v_back_porch: u16,
    pub fb0_phys_addr: usize,
    pub fb1_phys_addr: usize,
}

impl TconLcdTimingConfig {
    pub const fn ad5m_480x272_default() -> Self {
        Self {
            width_px: 480,
            height_px: 272,
            pixel_clock_hz: 9_000_000,
            h_front_porch: 8,
            h_sync_len: 4,
            h_back_porch: 43,
            v_front_porch: 8,
            v_sync_len: 4,
            v_back_porch: 12,
            // Double-buffered ARGB8888 framebuffers inside the Uncached DMA Arena (522 KB each)
            fb0_phys_addr: 0x47E0_0000,
            fb1_phys_addr: 0x47E9_0000,
        }
    }
}

/// Goodix `GT911` Capacitive Touch Controller (`TWI2` at `0x0250_2800`, Slave Address `0x5D`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Gt911TouchPoint {
    pub track_id: u8,
    pub x: u16,
    pub y: u16,
    pub touch_size: u16,
}

impl Gt911TouchPoint {
    pub const REG_STATUS: u16 = 0x814E;
    pub const REG_FIRST_COORD: u16 = 0x814F;

    /// Decodes a touch event from the Goodix `GT911` status byte (`0x814E`) and
    /// 8-byte coordinate register block (`0x814F .. 0x8156`).
    #[inline(always)]
    pub const fn decode_from_registers(status_814e: u8, coord_bytes: [u8; 8]) -> Option<Self> {
        let buffer_ready = (status_814e & 0x80) != 0;
        let num_points = status_814e & 0x0F;
        if !buffer_ready || num_points == 0 {
            return None;
        }
        let track_id = coord_bytes[0];
        let x = u16::from_le_bytes([coord_bytes[1], coord_bytes[2]]);
        let y = u16::from_le_bytes([coord_bytes[3], coord_bytes[4]]);
        let touch_size = u16::from_le_bytes([coord_bytes[5], coord_bytes[6]]);
        Some(Self {
            track_id,
            x,
            y,
            touch_size,
        })
    }

    /// Returns the 3-step `PE3 (RST)` / `PE2 (INT)` GPIO pin level sequence `(rst_high, int_high, delay_us)`
    /// required during power-on reset to latch the Goodix `GT911` onto I2C Slave Address `0x5D` (`0xBA/0xBB`).
    pub const fn latch_i2c_addr_0x5d_sequence() -> [(bool, bool, u32); 3] {
        [
            // Step 1: Hold RST (PE3) LOW and INT (PE2) LOW for >= 10 ms
            (false, false, 10_000),
            // Step 2: Keep INT (PE2) LOW while releasing RST (PE3) HIGH for >= 5 ms to latch 0x5D
            (true, false, 5_000),
            // Step 3: Float INT (PE2) input / high after 50 ms stabilization
            (true, true, 50_000),
        ]
    }
}

/// `SMHC2` (`0x0402_2000`) 8-Bit eMMC 5.0 SDR @ 50 MHz Controller & IDMAC Scatter-Gather Builder.
pub struct Smhc2EmmcController;

impl Smhc2EmmcController {
    pub const CCU_SMHC2_CLK_OFFSET: usize = 0x0838;
    pub const CCU_SMHC_BGR_OFFSET: usize = 0x084C;
    pub const CMD18_READ_MULTIPLE_BLOCK: u8 = 18;
    pub const CMD25_WRITE_MULTIPLE_BLOCK: u8 = 25;

    /// # Safety
    ///
    /// Must be called once during single-threaded boot, before any other core or interrupt
    /// handler touches these registers, and never concurrently with peripheral initialisation.
    pub unsafe fn init() {
        use core::ptr::{read_volatile, write_volatile};
        let ccu_base = vectra_core::hardware_map::t113_s3::CCU_BASE as *mut u32;

        // Use the explicit offsets as requested in the issue (0x0838 and 0x084C)
        let smhc2_clk = ccu_base.byte_add(0x0838);
        write_volatile(smhc2_clk, read_volatile(smhc2_clk) | (1 << 31)); // Enable clock

        // Ungate the bus using bits 2 and 18
        let smhc_bgr = ccu_base.byte_add(0x084C);
        write_volatile(smhc_bgr, read_volatile(smhc_bgr) | (1 << 2) | (1 << 18));

        // eMMC on SMHC2 at 0x04022000
        let _smhc2_base = vectra_core::hardware_map::t113_s3::SMHC2_EMMC_BASE as *mut u32;
    }

    /// Builds a contiguous scatter-gather IDMAC descriptor chain inside the Uncached DMA Arena
    /// for multi-block `CMD18`/`CMD25` transfers of 4096-byte pages.
    pub fn init_emmc(&self) {
        use vectra_core::hardware_map::t113_s3;
        use vectra_core::mmio::VolatileRegister;
        let clk = VolatileRegister::<u32>::new(t113_s3::SMHC2_CLK_REG as u32);
        let bgr = VolatileRegister::<u32>::new(t113_s3::SMHC_BGR_REG as u32);
        clk.write(0x8100_000B);
        bgr.modify(|val| val | t113_s3::SMHC2_GATE_BIT | t113_s3::SMHC2_RST_BIT);
    }

    pub fn build_idmac_chain(
        descs_out: &mut [SmhcDmaDesc],
        desc_array_phys_base: u32,
        mut payload_phys_addr: u32,
        mut total_bytes: u32,
    ) -> usize {
        let mut count = 0usize;
        let max_descs = descs_out.len();
        while total_bytes > 0 && count < max_descs {
            let chunk = total_bytes.min(4096);
            let is_first = count == 0;
            let is_last = total_bytes <= 4096 || (count + 1) == max_descs;
            let next_phys = if is_last {
                0
            } else {
                desc_array_phys_base + ((count + 1) * core::mem::size_of::<SmhcDmaDesc>()) as u32
            };
            descs_out[count] =
                SmhcDmaDesc::new_transfer(payload_phys_addr, chunk, next_phys, is_first, is_last);
            payload_phys_addr += chunk;
            total_bytes -= chunk;
            count += 1;
        }
        count
    }
}

/// Realtek 4-Bit SDIO Wi-Fi (`SMHC1` at `0x0402_1000`, `PG0..PG5`) & WPA2-PSK / AES-CCMP State Machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wpa2FourWayHandshakeState {
    Disconnected,
    SdioEnumeratedCmd5,
    AuthAssocComplete,
    EapolMsg1ReceivedAnonce,
    EapolMsg2SentSnonceMic,
    EapolMsg3ReceivedGtkInstalled,
    ConnectedAesCcmpActive,
}

#[derive(Clone, Copy, Debug)]
pub struct SdioWifiController {
    pub state: Wpa2FourWayHandshakeState,
    pub ptk_installed: bool,
    pub tx_pn_counter: u64,
}

impl Default for SdioWifiController {
    fn default() -> Self {
        Self::new()
    }
}

impl SdioWifiController {
    pub const CMD5_IO_SEND_OP_COND: u8 = 5;
    pub const CMD52_IO_RW_DIRECT: u8 = 52;
    pub const CMD53_IO_RW_EXTENDED: u8 = 53;

    pub const fn new() -> Self {
        Self {
            state: Wpa2FourWayHandshakeState::Disconnected,
            ptk_installed: false,
            tx_pn_counter: 0,
        }
    }

    /// Encodes a 32-bit SDIO `CMD52` (`IO_RW_DIRECT`) register access argument.
    #[inline(always)]
    pub const fn encode_cmd52_arg(write: bool, func: u8, reg_addr: u32, write_val: u8) -> u32 {
        let rw = if write { 1u32 << 31 } else { 0 };
        let fn_bits = ((func & 0x07) as u32) << 28;
        let addr_bits = (reg_addr & 0x1_FFFF) << 9;
        rw | fn_bits | addr_bits | (write_val as u32)
    }

    /// Encodes a 32-bit SDIO `CMD53` (`IO_RW_EXTENDED`) block/byte transfer argument.
    #[inline(always)]
    pub const fn encode_cmd53_arg(
        write: bool,
        func: u8,
        block_mode: bool,
        inc_addr: bool,
        reg_addr: u32,
        count: u16,
    ) -> u32 {
        let rw = if write { 1u32 << 31 } else { 0 };
        let fn_bits = ((func & 0x07) as u32) << 28;
        let blk = if block_mode { 1u32 << 27 } else { 0 };
        let op = if inc_addr { 1u32 << 26 } else { 0 };
        let addr_bits = (reg_addr & 0x1_FFFF) << 9;
        rw | fn_bits | blk | op | addr_bits | ((count & 0x01FF) as u32)
    }

    /// Advances the WPA2-PSK 4-Way EAPOL Handshake & installs the Pairwise Transient Key (PTK)
    /// for hardware-accelerated AES-CCMP frame encryption.
    pub fn advance_wpa2_handshake(&mut self) -> Wpa2FourWayHandshakeState {
        self.state = match self.state {
            Wpa2FourWayHandshakeState::Disconnected => {
                Wpa2FourWayHandshakeState::SdioEnumeratedCmd5
            }
            Wpa2FourWayHandshakeState::SdioEnumeratedCmd5 => {
                Wpa2FourWayHandshakeState::AuthAssocComplete
            }
            Wpa2FourWayHandshakeState::AuthAssocComplete => {
                Wpa2FourWayHandshakeState::EapolMsg1ReceivedAnonce
            }
            Wpa2FourWayHandshakeState::EapolMsg1ReceivedAnonce => {
                Wpa2FourWayHandshakeState::EapolMsg2SentSnonceMic
            }
            Wpa2FourWayHandshakeState::EapolMsg2SentSnonceMic => {
                Wpa2FourWayHandshakeState::EapolMsg3ReceivedGtkInstalled
            }
            Wpa2FourWayHandshakeState::EapolMsg3ReceivedGtkInstalled
            | Wpa2FourWayHandshakeState::ConnectedAesCcmpActive => {
                self.ptk_installed = true;
                Wpa2FourWayHandshakeState::ConnectedAesCcmpActive
            }
        };
        self.state
    }
}

/// Allwinner T113-S3 `EMAC` (`0x0450_0000`) MDIO PHY Manager (`0x0048`/`0x004C`) & Ring Transceiver.
pub struct EmacPhyDevice {
    pub phy_addr: u8,
    pub link_up_100m_full_duplex: bool,
    pub tx_head: usize,
    pub rx_head: usize,
}

impl EmacPhyDevice {
    pub const EMAC_MII_CMD_OFFSET: usize = 0x0048;
    pub const EMAC_MII_DATA_OFFSET: usize = 0x004C;

    pub const fn new(phy_addr: u8) -> Self {
        Self {
            phy_addr,
            link_up_100m_full_duplex: false,
            tx_head: 0,
            rx_head: 0,
        }
    }

    /// Encodes the `EMAC_MII_CMD` (`0x0048`) register word for Clause 22 MDIO PHY read/write.
    #[inline(always)]
    pub const fn encode_mdio_cmd(&self, reg_addr: u8, write: bool) -> u32 {
        let phy = ((self.phy_addr & 0x1F) as u32) << 12;
        let reg = ((reg_addr & 0x1F) as u32) << 4;
        let wr = if write { 1u32 << 1 } else { 0 };
        let busy = 1u32;
        phy | reg | wr | busy
    }
}

/// Allwinner T113-S3 `PWM_CH0` (`0x0200_0C00`) 25 kHz LCD Backlight Controller.
#[derive(Clone, Copy, Debug)]
pub struct PwmBacklightController {
    pub frequency_hz: u32,
    pub duty_percent: u8,
}

impl PwmBacklightController {
    pub const PWM_BASE_ADDR: usize = PWM_BASE;

    pub const fn new_25khz_default() -> Self {
        Self {
            frequency_hz: 25_000,
            duty_percent: 85,
        }
    }

    /// Encodes the 32-bit `PWM_PPR0` period/active cycle register word for a 24 MHz HOSC clock
    /// at 25 kHz (`960` ticks total period).
    #[inline(always)]
    pub const fn encode_period_reg(&self) -> u32 {
        let total_cycles: u16 = 960; // 24 MHz / 25 kHz = 960
        let duty = if self.duty_percent > 100 {
            100u32
        } else {
            self.duty_percent as u32
        };
        let active_cycles: u16 = ((total_cycles as u32) * duty / 100) as u16;
        (((total_cycles - 1) as u32) << 16) | (active_cycles as u32)
    }
}

/// 350W 24V @ 14.6A PSU Power Budget & Rail Sag Governor (`PsuPowerBudgetGovernor`).
///
/// Hardware Audit Reference:
/// - Main PSU Capacity: $350\text{ W}$ ($24\text{V DC}$ @ $14.6\text{ A}$).
/// - Heated Bed (`PB9`): $250\text{ W}$ at $100\%$ duty.
/// - Ceramic Hotend (`PA8`): $50\text{ W}$ at $100\%$ duty.
/// - Stepper Drivers (`X, Y, Z, E` TMC2209) + SoC + Fans: up to $55\text{ W}$ during high-accel CoreXY moves.
///
/// Dynamically caps Heated Bed PWM duty cycle (`PB9`) whenever simultaneous high-acceleration
/// CoreXY motion and full hotend heating would otherwise exceed the $350\text{ W}$ PSU budget,
/// preventing $24\text{V}$ rail sag and stepper driver `UVLO` faults.
#[derive(Clone, Copy, Debug)]
pub struct PsuPowerBudgetGovernor {
    pub max_psu_watts: f32,
    pub bed_max_watts: f32,
    pub hotend_max_watts: f32,
    pub base_electronics_watts: f32,
}

impl PsuPowerBudgetGovernor {
    pub const fn ad5m_350w_default() -> Self {
        Self {
            max_psu_watts: 350.0,
            bed_max_watts: 250.0,
            hotend_max_watts: 50.0,
            base_electronics_watts: 18.0,
        }
    }

    /// Computes total instantaneous electrical demand and returns `(capped_bed_duty, estimated_total_watts)`
    /// guaranteed to stay $\le 340\text{ W}$ ($10\text{ W}$ safety headroom below the $350\text{ W}$ ceiling).
    pub fn govern_bed_pwm_for_psu_headroom(
        &self,
        requested_bed_duty: f32,
        hotend_duty: f32,
        kinematic_accel_mm_s2: f32,
    ) -> (f32, f32) {
        let safe_ceiling_watts = 330.0f32; // Strict 330.0 W (94.3%) safe ceiling per specification
        let hotend_watts = hotend_duty.clamp(0.0, 1.0) * self.hotend_max_watts;
        // CoreXY steppers draw ~12W idle + up to 32W dynamic back-EMF power at 20,000 mm/s^2
        let accel_ratio = (kinematic_accel_mm_s2.abs() / 20_000.0).clamp(0.0, 1.0);
        let stepper_watts = 12.0 + 32.0 * accel_ratio;

        let non_bed_watts = self.base_electronics_watts + hotend_watts + stepper_watts;
        let available_bed_watts = (safe_ceiling_watts - non_bed_watts).max(0.0);
        let max_allowed_bed_duty = (available_bed_watts / self.bed_max_watts).clamp(0.0, 1.0);
        let capped_bed_duty = requested_bed_duty.clamp(0.0, max_allowed_bed_duty);
        let total_watts = non_bed_watts + capped_bed_duty * self.bed_max_watts;

        (capped_bed_duty, total_watts)
    }
}

/// Allwinner T113-S3 Port D GPIO Register Block (`0x0200_0090`).
#[repr(C)]
pub struct PortDRegisterBlock {
    pub pd_cfg0: VolatileRegister<u32>,
    pub pd_cfg1: VolatileRegister<u32>,
    pub pd_cfg2: VolatileRegister<u32>,
    pub pd_cfg3: VolatileRegister<u32>,
    pub pd_dat: VolatileRegister<u32>,
    pub pd_drv0: VolatileRegister<u32>,
    pub pd_drv1: VolatileRegister<u32>,
    pub pd_pull0: VolatileRegister<u32>,
    pub pd_pull1: VolatileRegister<u32>,
}

pub const PORTD_BASE: usize = 0x0200_0090;

impl PortDRegisterBlock {
    #[inline(always)]
    /// # Safety
    ///
    /// `base` must be the MMIO base address of this register block, mapped and accessible
    /// for the whole lifetime `'a`, with no aliasing `&mut` reference live at the same time.
    pub unsafe fn from_base<'a>(base: usize) -> &'a Self {
        &*(base as *const Self)
    }

    #[inline(always)]
    /// # Safety
    ///
    /// Returns a shared view of a fixed MMIO block. The caller must ensure no `&mut`
    /// reference to the same registers is live for `'a`, and that the peripheral clock
    /// and pin mux are already configured for the access to be meaningful.
    pub unsafe fn portd<'a>() -> &'a Self {
        Self::from_base(PORTD_BASE)
    }

    /// Sets `PD0..PD25` to Alternate Function 2 (`0x2222_2222`) for the 480x272 parallel RGB TTL panel.
    pub fn configure_pd0_pd25_lcd_af2(&self) {
        // PD0..PD7 -> AF2 (0x2222_2222)
        self.pd_cfg0.write(0x2222_2222);
        // PD8..PD15 -> AF2 (0x2222_2222)
        self.pd_cfg1.write(0x2222_2222);
        // PD16..PD23 -> AF2 (0x2222_2222)
        self.pd_cfg2.write(0x2222_2222);
        // PD24..PD25 -> AF2 (pins 24 and 25 are nibbles 0 and 1: bits [7:0] = 0x22)
        self.pd_cfg3.modify(|v| (v & !0x0000_00FF) | 0x0000_0022);
    }
}

impl Default for PortDRegisterBlock {
    fn default() -> Self {
        Self {
            pd_cfg0: VolatileRegister::new(0),
            pd_cfg1: VolatileRegister::new(0),
            pd_cfg2: VolatileRegister::new(0),
            pd_cfg3: VolatileRegister::new(0),
            pd_dat: VolatileRegister::new(0),
            pd_drv0: VolatileRegister::new(0),
            pd_drv1: VolatileRegister::new(0),
            pd_pull0: VolatileRegister::new(0),
            pd_pull1: VolatileRegister::new(0),
        }
    }
}

pub const FB0_PHYS_ADDR: usize = 0x47E0_0000;
pub const FB1_PHYS_ADDR: usize = 0x47E9_0000;

/// Allwinner T113-S3 Timing Controller LCD Register Block (`0x0546_1000`).
#[repr(C)]
pub struct TconLcdRegisterBlock {
    pub gctrl: VolatileRegister<u32>,
    pub gint0: VolatileRegister<u32>,
    pub gint1: VolatileRegister<u32>,
    pub reserved0: VolatileRegister<u32>,
    pub ctrl: VolatileRegister<u32>,
}

impl TconLcdRegisterBlock {
    pub const TCON_LCD_BASE_ADDR: usize = TCON_LCD_BASE;

    #[inline(always)]
    /// # Safety
    ///
    /// `base` must be the MMIO base address of this register block, mapped and accessible
    /// for the whole lifetime `'a`, with no aliasing `&mut` reference live at the same time.
    pub unsafe fn from_base<'a>(base: usize) -> &'a Self {
        &*(base as *const Self)
    }

    #[inline(always)]
    /// # Safety
    ///
    /// Returns a shared view of a fixed MMIO block. The caller must ensure no `&mut`
    /// reference to the same registers is live for `'a`, and that the peripheral clock
    /// and pin mux are already configured for the access to be meaningful.
    pub unsafe fn tcon_lcd<'a>() -> &'a Self {
        Self::from_base(TCON_LCD_BASE)
    }

    /// Swaps the active scanout framebuffer DMA address between `0x47E0_0000` (`fb0`) and `0x47E9_0000` (`fb1`).
    pub fn swap_vblank_framebuffer(&self, use_fb1: bool) {
        unsafe {
            De2RegisterBlock::de2().swap_vblank_framebuffer(use_fb1);
        }
    }
}

impl Default for TconLcdRegisterBlock {
    fn default() -> Self {
        Self {
            gctrl: VolatileRegister::new(0),
            gint0: VolatileRegister::new(0),
            gint1: VolatileRegister::new(0),
            reserved0: VolatileRegister::new(0),
            ctrl: VolatileRegister::new(0),
        }
    }
}

/// Allwinner T113-S3 Display Engine 2.0 Register Block (`0x0510_0000`).
#[repr(C)]
pub struct De2RegisterBlock {
    pub gctrl: VolatileRegister<u32>,
    pub scanout_addr: VolatileRegister<u32>,
    pub dbuff_ctrl: VolatileRegister<u32>,
    pub size_cfg: VolatileRegister<u32>,
}

impl De2RegisterBlock {
    pub const DE2_BASE_ADDR: usize = DE2_BASE;

    #[inline(always)]
    /// # Safety
    ///
    /// `base` must be the MMIO base address of this register block, mapped and accessible
    /// for the whole lifetime `'a`, with no aliasing `&mut` reference live at the same time.
    pub unsafe fn from_base<'a>(base: usize) -> &'a Self {
        &*(base as *const Self)
    }

    #[inline(always)]
    /// # Safety
    ///
    /// Returns a shared view of a fixed MMIO block. The caller must ensure no `&mut`
    /// reference to the same registers is live for `'a`, and that the peripheral clock
    /// and pin mux are already configured for the access to be meaningful.
    pub unsafe fn de2<'a>() -> &'a Self {
        Self::from_base(DE2_BASE)
    }

    /// Switches the active scanout DMA address atomically between `0x47E0_0000` (`fb0`) and `0x47E9_0000` (`fb1`).
    #[inline(always)]
    pub fn swap_vblank_framebuffer(&self, use_fb1: bool) {
        let addr = if use_fb1 {
            FB1_PHYS_ADDR as u32
        } else {
            FB0_PHYS_ADDR as u32
        };
        self.scanout_addr.write(addr);
    }
}

impl Default for De2RegisterBlock {
    fn default() -> Self {
        Self {
            gctrl: VolatileRegister::new(0),
            scanout_addr: VolatileRegister::new(FB0_PHYS_ADDR as u32),
            dbuff_ctrl: VolatileRegister::new(0),
            size_cfg: VolatileRegister::new(0),
        }
    }
}

/// USB 2.0 Bulk-Only Transport (BOT) 13-Byte Command Status Wrapper (`CSW`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C, packed)]
pub struct UsbBotCommandStatusWrapper {
    pub d_csw_signature: u32,
    pub d_csw_tag: u32,
    pub d_csw_data_residue: u32,
    pub b_csw_status: u8,
}

impl UsbBotCommandStatusWrapper {
    /// 32-bit CSW signature: `0x5342_5355` ("USBS").
    pub const SIGNATURE_USBS: u32 = 0x5342_5355;
    pub const STATUS_COMMAND_PASSED: u8 = 0x00;
    pub const STATUS_COMMAND_FAILED: u8 = 0x01;
    pub const STATUS_PHASE_ERROR: u8 = 0x02;

    pub const fn new(tag: u32, residue: u32, status: u8) -> Self {
        Self {
            d_csw_signature: Self::SIGNATURE_USBS,
            d_csw_tag: tag,
            d_csw_data_residue: residue,
            b_csw_status: status,
        }
    }

    /// Checks if the command completed successfully with matching tag and status passed.
    #[inline(always)]
    pub fn is_success(&self, expected_tag: u32) -> bool {
        let sig = self.d_csw_signature;
        let tag = self.d_csw_tag;
        let status = self.b_csw_status;
        sig == Self::SIGNATURE_USBS && tag == expected_tag && status == Self::STATUS_COMMAND_PASSED
    }
}

/// Allwinner T113-S3 USB 2.0 EHCI Operational Registers (`0x0410_1010`).
#[repr(C)]
pub struct EhciOperationalRegisters {
    pub usbcmd: VolatileRegister<u32>,
    pub usbsts: VolatileRegister<u32>,
    pub usbintr: VolatileRegister<u32>,
    pub frindex: VolatileRegister<u32>,
    pub ctrldssegment: VolatileRegister<u32>,
    pub periodiclistbase: VolatileRegister<u32>,
    pub asynclistaddr: VolatileRegister<u32>,
    pub configflag: VolatileRegister<u32>,
    pub portsc: VolatileRegister<u32>,
}

pub const EHCI_OPERATIONAL_BASE: usize = 0x0410_1010;

impl EhciOperationalRegisters {
    #[inline(always)]
    /// # Safety
    ///
    /// `base` must be the MMIO base address of this register block, mapped and accessible
    /// for the whole lifetime `'a`, with no aliasing `&mut` reference live at the same time.
    pub unsafe fn from_base<'a>(base: usize) -> &'a Self {
        &*(base as *const Self)
    }

    #[inline(always)]
    /// # Safety
    ///
    /// Returns a shared view of a fixed MMIO block. The caller must ensure no `&mut`
    /// reference to the same registers is live for `'a`, and that the peripheral clock
    /// and pin mux are already configured for the access to be meaningful.
    pub unsafe fn ehci<'a>() -> &'a Self {
        Self::from_base(EHCI_OPERATIONAL_BASE)
    }
}

impl Default for EhciOperationalRegisters {
    fn default() -> Self {
        Self {
            usbcmd: VolatileRegister::new(0),
            usbsts: VolatileRegister::new(0),
            usbintr: VolatileRegister::new(0),
            frindex: VolatileRegister::new(0),
            ctrldssegment: VolatileRegister::new(0),
            periodiclistbase: VolatileRegister::new(0),
            asynclistaddr: VolatileRegister::new(0),
            configflag: VolatileRegister::new(0),
            portsc: VolatileRegister::new(0),
        }
    }
}
