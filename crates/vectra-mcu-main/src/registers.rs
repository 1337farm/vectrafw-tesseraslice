//! Strongly typed MMIO register blocks for the Nations Tech `N32G455VEL7` Mainboard MCU.
//!
//! Maps GPIO, Advanced Timer 1 (`TIM1`), Independent Watchdog (`IWDG`),
//! and Power Controller (`PWR`) peripheral register layouts using `VolatileRegister<u32>`.

use vectra_core::mmio::VolatileRegister;

/// Nations Tech N32G455 / STM32F1 APB2 GPIO Register Block.
#[repr(C)]
pub struct GpioRegisterBlock {
    /// Port Configuration Register Low (Pins 0..7) (`0x00`)
    pub pl_cfg: VolatileRegister<u32>,
    /// Port Configuration Register High (Pins 8..15) (`0x04`)
    pub ph_cfg: VolatileRegister<u32>,
    /// Port Input Data Register (`0x08`)
    pub pid: VolatileRegister<u32>,
    /// Port Output Data Register (`0x0C`)
    pub pod: VolatileRegister<u32>,
    /// Port Bit Set/Clear Register (`0x10`): Bits 0..15 set pin high, bits 16..31 reset low
    pub pbsc: VolatileRegister<u32>,
    /// Port Bit Clear Register (`0x14`): Bits 0..15 reset pin low
    pub pbc: VolatileRegister<u32>,
}

pub const GPIOA_BASE: usize = 0x4001_0800;
pub const GPIOB_BASE: usize = 0x4001_0C00;
pub const GPIOC_BASE: usize = 0x4001_1000;
pub const GPIOD_BASE: usize = 0x4001_1400;

impl GpioRegisterBlock {
    #[inline(always)]
    pub unsafe fn from_base<'a>(base: usize) -> &'a Self {
        &*(base as *const Self)
    }

    #[inline(always)]
    pub unsafe fn from_base_mut<'a>(base: usize) -> &'a mut Self {
        &mut *(base as *mut Self)
    }

    #[inline(always)]
    pub unsafe fn gpioa<'a>() -> &'a Self {
        Self::from_base(GPIOA_BASE)
    }

    #[inline(always)]
    pub unsafe fn gpiob<'a>() -> &'a Self {
        Self::from_base(GPIOB_BASE)
    }

    #[inline(always)]
    pub unsafe fn gpioc<'a>() -> &'a Self {
        Self::from_base(GPIOC_BASE)
    }
}

impl Default for GpioRegisterBlock {
    fn default() -> Self {
        Self {
            pl_cfg: VolatileRegister::new(0),
            ph_cfg: VolatileRegister::new(0),
            pid: VolatileRegister::new(0),
            pod: VolatileRegister::new(0),
            pbsc: VolatileRegister::new(0),
            pbc: VolatileRegister::new(0),
        }
    }
}

/// Nations Tech N32G455 Advanced Control Timer 1 (`TIM1`) Register Block (`0x4001_2C00`).
#[repr(C)]
pub struct Tim1RegisterBlock {
    /// Control Register 1 (`0x00`)
    pub ctrl1: VolatileRegister<u32>,
    /// Control Register 2 (`0x04`)
    pub ctrl2: VolatileRegister<u32>,
    /// Slave Mode Control Register (`0x08`)
    pub smctrl: VolatileRegister<u32>,
    /// DMA / Interrupt Enable Register (`0x0C`)
    pub dier: VolatileRegister<u32>,
    /// Status Register (`0x10`)
    pub sts: VolatileRegister<u32>,
    /// Event Generation Register (`0x14`)
    pub evtgen: VolatileRegister<u32>,
    /// Capture/Compare Mode Register 1 (`0x18`)
    pub ccmod1: VolatileRegister<u32>,
    /// Capture/Compare Mode Register 2 (`0x1C`)
    pub ccmod2: VolatileRegister<u32>,
    /// Capture/Compare Enable Register (`0x20`)
    pub ccen: VolatileRegister<u32>,
    /// Counter Register (`0x24`)
    pub cnt: VolatileRegister<u32>,
    /// Prescaler Register (`0x28`)
    pub psc: VolatileRegister<u32>,
    /// Auto-Reload Register (`0x2C`)
    pub ar: VolatileRegister<u32>,
    /// Repetition Counter Register (`0x30`)
    pub rep: VolatileRegister<u32>,
    /// Capture/Compare Data Register 1 (`0x34`)
    pub ccdat1: VolatileRegister<u32>,
    /// Capture/Compare Data Register 2 (`0x38`)
    pub ccdat2: VolatileRegister<u32>,
    /// Capture/Compare Data Register 3 (`0x3C`)
    pub ccdat3: VolatileRegister<u32>,
    /// Capture/Compare Data Register 4 (`0x40`)
    pub ccdat4: VolatileRegister<u32>,
    /// Break and Dead-Time Register (`0x44`)
    pub bkdt: VolatileRegister<u32>,
    /// DMA Control Register (`0x48`)
    pub dctrl: VolatileRegister<u32>,
    /// DMA Address for Full Transfer Register (`0x4C`)
    pub daddr: VolatileRegister<u32>,
}

pub const TIM1_BASE: usize = 0x4001_2C00;

impl Tim1RegisterBlock {
    #[inline(always)]
    pub unsafe fn tim1<'a>() -> &'a Self {
        &*(TIM1_BASE as *const Self)
    }
}

impl Default for Tim1RegisterBlock {
    fn default() -> Self {
        Self {
            ctrl1: VolatileRegister::new(0),
            ctrl2: VolatileRegister::new(0),
            smctrl: VolatileRegister::new(0),
            dier: VolatileRegister::new(0),
            sts: VolatileRegister::new(0),
            evtgen: VolatileRegister::new(0),
            ccmod1: VolatileRegister::new(0),
            ccmod2: VolatileRegister::new(0),
            ccen: VolatileRegister::new(0),
            cnt: VolatileRegister::new(0),
            psc: VolatileRegister::new(0),
            ar: VolatileRegister::new(0),
            rep: VolatileRegister::new(0),
            ccdat1: VolatileRegister::new(0),
            ccdat2: VolatileRegister::new(0),
            ccdat3: VolatileRegister::new(0),
            ccdat4: VolatileRegister::new(0),
            bkdt: VolatileRegister::new(0),
            dctrl: VolatileRegister::new(0),
            daddr: VolatileRegister::new(0),
        }
    }
}

/// Nations Tech N32G455 Independent Watchdog (`IWDG`) Register Block (`0x4000_3000`).
#[repr(C)]
pub struct IwdgRegisterBlock {
    /// Key Register (`0x00`)
    pub key: VolatileRegister<u32>,
    /// Prescaler Divider Register (`0x04`)
    pub predv: VolatileRegister<u32>,
    /// Reload Value Register (`0x08`)
    pub relv: VolatileRegister<u32>,
    /// Status Register (`0x0C`)
    pub sts: VolatileRegister<u32>,
}

pub const IWDG_BASE: usize = 0x4000_3000;

impl IwdgRegisterBlock {
    #[inline(always)]
    pub unsafe fn iwdg<'a>() -> &'a Self {
        &*(IWDG_BASE as *const Self)
    }
}

impl Default for IwdgRegisterBlock {
    fn default() -> Self {
        Self {
            key: VolatileRegister::new(0),
            predv: VolatileRegister::new(0),
            relv: VolatileRegister::new(0),
            sts: VolatileRegister::new(0),
        }
    }
}

/// Nations Tech N32G455 Power Controller (`PWR`) Register Block (`0x4000_7000`).
#[repr(C)]
pub struct PwrRegisterBlock {
    /// Power Control Register (`0x00`)
    pub ctrl: VolatileRegister<u32>,
    /// Power Control / Status Register (`0x04`)
    pub ctrlsts: VolatileRegister<u32>,
}

pub const PWR_BASE: usize = 0x4000_7000;

impl PwrRegisterBlock {
    #[inline(always)]
    pub unsafe fn pwr<'a>() -> &'a Self {
        &*(PWR_BASE as *const Self)
    }
}

impl Default for PwrRegisterBlock {
    fn default() -> Self {
        Self {
            ctrl: VolatileRegister::new(0),
            ctrlsts: VolatileRegister::new(0),
        }
    }
}

/// Nations Tech N32G455 DMA1 Channel Register Block (20 bytes per channel).
#[repr(C)]
pub struct Dma1ChannelBlock {
    /// Channel Configuration Register (`0x00`)
    pub chcfg: VolatileRegister<u32>,
    /// Number of Data Transfer Register (`0x04`)
    pub txnum: VolatileRegister<u32>,
    /// Peripheral Address Register (`0x08`)
    pub paddr: VolatileRegister<u32>,
    /// Memory Address Register (`0x0C`)
    pub maddr: VolatileRegister<u32>,
    /// Reserved (`0x10`)
    pub reserved: VolatileRegister<u32>,
}

impl Default for Dma1ChannelBlock {
    fn default() -> Self {
        Self {
            chcfg: VolatileRegister::new(0),
            txnum: VolatileRegister::new(0),
            paddr: VolatileRegister::new(0),
            maddr: VolatileRegister::new(0),
            reserved: VolatileRegister::new(0),
        }
    }
}

/// Nations Tech N32G455 DMA1 Register Block (`0x4002_0000`).
///
/// Drives the 40 kHz TIM1 dual-channel step engine:
/// - `channels[1]` (`DMA1_CH2`): `TIM1_CH1` -> `GPIOA->PBSC` (`0x4001_0810`)
/// - `channels[2]` (`DMA1_CH3`): `TIM1_CH2` -> `GPIOC->PBSC` (`0x4001_1010`)
#[repr(C)]
pub struct Dma1RegisterBlock {
    /// Interrupt Status Register (`0x00`)
    pub intsts: VolatileRegister<u32>,
    /// Interrupt Flag Clear Register (`0x04`)
    pub intclr: VolatileRegister<u32>,
    /// DMA Channels 1 to 7 (`0x08..0x94`)
    pub channels: [Dma1ChannelBlock; 7],
}

pub const DMA1_BASE: usize = 0x4002_0000;

impl Dma1RegisterBlock {
    #[inline(always)]
    pub unsafe fn from_base<'a>(base: usize) -> &'a Self {
        &*(base as *const Self)
    }

    #[inline(always)]
    pub unsafe fn dma1<'a>() -> &'a Self {
        Self::from_base(DMA1_BASE)
    }

    /// Accesses `DMA1_CH2` (`channels[1]`) used for `GPIOA->PBSC`.
    #[inline(always)]
    pub fn ch2_gpioa(&self) -> &Dma1ChannelBlock {
        &self.channels[1]
    }

    /// Accesses `DMA1_CH3` (`channels[2]`) used for `GPIOC->PBSC`.
    #[inline(always)]
    pub fn ch3_gpioc(&self) -> &Dma1ChannelBlock {
        &self.channels[2]
    }
}

impl Default for Dma1RegisterBlock {
    fn default() -> Self {
        Self {
            intsts: VolatileRegister::new(0),
            intclr: VolatileRegister::new(0),
            channels: [
                Dma1ChannelBlock::default(),
                Dma1ChannelBlock::default(),
                Dma1ChannelBlock::default(),
                Dma1ChannelBlock::default(),
                Dma1ChannelBlock::default(),
                Dma1ChannelBlock::default(),
                Dma1ChannelBlock::default(),
            ],
        }
    }
}

/// Nations Tech N32G455 Analog-to-Digital Converter 1 (`ADC1`) Register Block (`0x4001_2400`).
///
/// Used for sampling the Heated Bed $100\text{ k}\Omega$ NTC 3950 thermistor on `PC3` (`ADC1_IN13`).
#[repr(C)]
pub struct Adc1RegisterBlock {
    /// Status Register (`0x00`)
    pub sts: VolatileRegister<u32>,
    /// Control Register 1 (`0x04`)
    pub ctrl1: VolatileRegister<u32>,
    /// Control Register 2 (`0x08`)
    pub ctrl2: VolatileRegister<u32>,
    /// Sample Time Register 1 (`0x0C`)
    pub sampt1: VolatileRegister<u32>,
    /// Sample Time Register 2 (`0x10`)
    pub sampt2: VolatileRegister<u32>,
    /// Injected Channel Data Offset 1 (`0x14`)
    pub joffset1: VolatileRegister<u32>,
    /// Injected Channel Data Offset 2 (`0x18`)
    pub joffset2: VolatileRegister<u32>,
    /// Injected Channel Data Offset 3 (`0x1C`)
    pub joffset3: VolatileRegister<u32>,
    /// Injected Channel Data Offset 4 (`0x20`)
    pub joffset4: VolatileRegister<u32>,
    /// Watchdog High Threshold Register (`0x24`)
    pub wdhigh: VolatileRegister<u32>,
    /// Watchdog Low Threshold Register (`0x28`)
    pub wdlow: VolatileRegister<u32>,
    /// Regular Sequence Register 1 (`0x2C`)
    pub rseq1: VolatileRegister<u32>,
    /// Regular Sequence Register 2 (`0x30`)
    pub rseq2: VolatileRegister<u32>,
    /// Regular Sequence Register 3 (`0x34`)
    pub rseq3: VolatileRegister<u32>,
    /// Injected Sequence Register (`0x38`)
    pub jseq: VolatileRegister<u32>,
    /// Injected Data Register 1 (`0x3C`)
    pub jdat1: VolatileRegister<u32>,
    /// Injected Data Register 2 (`0x40`)
    pub jdat2: VolatileRegister<u32>,
    /// Injected Data Register 3 (`0x44`)
    pub jdat3: VolatileRegister<u32>,
    /// Injected Data Register 4 (`0x48`)
    pub jdat4: VolatileRegister<u32>,
    /// Regular Data Register (`0x4C`)
    pub dat: VolatileRegister<u32>,
}

pub const ADC1_BASE: usize = 0x4001_2400;

impl Adc1RegisterBlock {
    #[inline(always)]
    pub unsafe fn from_base<'a>(base: usize) -> &'a Self {
        &*(base as *const Self)
    }

    #[inline(always)]
    pub unsafe fn adc1<'a>() -> &'a Self {
        Self::from_base(ADC1_BASE)
    }

    /// Reads the 12-bit regular ADC conversion value (bits [11:0]).
    #[inline(always)]
    pub fn read_dat12(&self) -> u16 {
        (self.dat.read() & 0x0FFF) as u16
    }
}

impl Default for Adc1RegisterBlock {
    fn default() -> Self {
        Self {
            sts: VolatileRegister::new(0),
            ctrl1: VolatileRegister::new(0),
            ctrl2: VolatileRegister::new(0),
            sampt1: VolatileRegister::new(0),
            sampt2: VolatileRegister::new(0),
            joffset1: VolatileRegister::new(0),
            joffset2: VolatileRegister::new(0),
            joffset3: VolatileRegister::new(0),
            joffset4: VolatileRegister::new(0),
            wdhigh: VolatileRegister::new(0),
            wdlow: VolatileRegister::new(0),
            rseq1: VolatileRegister::new(0),
            rseq2: VolatileRegister::new(0),
            rseq3: VolatileRegister::new(0),
            jseq: VolatileRegister::new(0),
            jdat1: VolatileRegister::new(0),
            jdat2: VolatileRegister::new(0),
            jdat3: VolatileRegister::new(0),
            jdat4: VolatileRegister::new(0),
            dat: VolatileRegister::new(0),
        }
    }
}

/// Nations Tech N32G455 / STM32 External Interrupt/Event Controller (`EXTI`) Register Block (`0x4001_0400`).
#[repr(C)]
pub struct ExtiRegisterBlock {
    /// Interrupt Mask Register (`0x00`)
    pub imr: VolatileRegister<u32>,
    /// Event Mask Register (`0x04`)
    pub emr: VolatileRegister<u32>,
    /// Rising Trigger Selection Register (`0x08`)
    pub rtsr: VolatileRegister<u32>,
    /// Falling Trigger Selection Register (`0x0C`)
    pub ftsr: VolatileRegister<u32>,
    /// Software Interrupt Event Register (`0x10`)
    pub swier: VolatileRegister<u32>,
    /// Pending Register (`0x14`): Read to check interrupt lines; write 1 to clear pending bit
    pub pr: VolatileRegister<u32>,
}

pub const EXTI_BASE: usize = 0x4001_0400;

impl ExtiRegisterBlock {
    #[inline(always)]
    pub unsafe fn from_base<'a>(base: usize) -> &'a Self {
        &*(base as *const Self)
    }

    #[inline(always)]
    pub unsafe fn exti<'a>() -> &'a Self {
        Self::from_base(EXTI_BASE)
    }
}

impl Default for ExtiRegisterBlock {
    fn default() -> Self {
        Self {
            imr: VolatileRegister::new(0),
            emr: VolatileRegister::new(0),
            rtsr: VolatileRegister::new(0),
            ftsr: VolatileRegister::new(0),
            swier: VolatileRegister::new(0),
            pr: VolatileRegister::new(0),
        }
    }
}

/// Nations Tech N32G455 Universal Asynchronous Receiver Transmitter (`UART5` / `UART4`).
///
/// `UART5` is memory-mapped at `0x4000_5000` and serves as the real-time kinematic
/// serial interface to the Allwinner T113-S3 host on `PD2` (`UART5_RX`).
#[repr(C)]
pub struct UartRegisterBlock {
    /// Status Register (`0x00`, `STS` with RXNE bit 5, TXE bit 7)
    pub sts: VolatileRegister<u32>,
    /// Data Register (`0x04`, `DAT`)
    pub dat: VolatileRegister<u32>,
    /// Baud Rate Register (`0x08`, `BAUD`)
    pub baud: VolatileRegister<u32>,
    /// Control Register 1 (`0x0C`, `CTRL1`)
    pub ctrl1: VolatileRegister<u32>,
    /// Control Register 2 (`0x10`, `CTRL2`)
    pub ctrl2: VolatileRegister<u32>,
    /// Control Register 3 (`0x14`, `CTRL3`)
    pub ctrl3: VolatileRegister<u32>,
}

pub const UART5_BASE: usize = 0x4000_5000;

impl UartRegisterBlock {
    #[inline(always)]
    pub unsafe fn from_base<'a>(base: usize) -> &'a Self {
        &*(base as *const Self)
    }

    #[inline(always)]
    pub unsafe fn uart5<'a>() -> &'a Self {
        Self::from_base(UART5_BASE)
    }

    /// Reads a received byte from the UART RX buffer if RXNE (Bit 5) is asserted.
    #[inline(always)]
    pub fn read_rx_byte(&self) -> Option<u8> {
        if (self.sts.read() & (1 << 5)) != 0 {
            Some((self.dat.read() & 0xFF) as u8)
        } else {
            None
        }
    }

    /// Transmits a byte over UART, blocking until TXE (Bit 7) is empty.
    #[inline(always)]
    pub fn write_tx_byte(&self, byte: u8) {
        while (self.sts.read() & (1 << 7)) == 0 {
            core::hint::spin_loop();
        }
        self.dat.write(byte as u32);
    }
}

impl Default for UartRegisterBlock {
    fn default() -> Self {
        Self {
            sts: VolatileRegister::new(0),
            dat: VolatileRegister::new(0),
            baud: VolatileRegister::new(0),
            ctrl1: VolatileRegister::new(0),
            ctrl2: VolatileRegister::new(0),
            ctrl3: VolatileRegister::new(0),
        }
    }
}
