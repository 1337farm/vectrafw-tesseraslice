//! Strongly typed MMIO register blocks for the Toolhead E-Board MCU.
//!
//! Maps GPIO, Hardware `SPI1` (LIS2DW12TR accelerometer @ 3.2 kHz),
//! `USART1` (Host Core 1 serial link @ 230,400 baud), and `IWDG` (20 ms watchdog)
//! peripheral register layouts using `VolatileRegister<u32>`.

use vectra_core::mmio::VolatileRegister;

/// Toolhead E-Board APB2 GPIO Register Block.
#[repr(C)]
pub struct ToolGpioRegisterBlock {
    /// Port Configuration Register Low (Pins 0..7) (`0x00`)
    pub pl_cfg: VolatileRegister<u32>,
    /// Port Configuration Register High (Pins 8..15) (`0x04`)
    pub ph_cfg: VolatileRegister<u32>,
    /// Port Input Data Register (`0x08`)
    pub pid: VolatileRegister<u32>,
    /// Port Output Data Register (`0x0C`)
    pub pod: VolatileRegister<u32>,
    /// Port Bit Set/Clear Register (`0x10`)
    pub pbsc: VolatileRegister<u32>,
    /// Port Bit Clear Register (`0x14`)
    pub pbc: VolatileRegister<u32>,
}

pub const TOOL_GPIOA_BASE: usize = 0x4001_0800;
pub const TOOL_GPIOB_BASE: usize = 0x4001_0C00;

impl ToolGpioRegisterBlock {
    #[inline(always)]
    pub unsafe fn from_base<'a>(base: usize) -> &'a Self {
        &*(base as *const Self)
    }

    #[inline(always)]
    pub unsafe fn gpioa<'a>() -> &'a Self {
        Self::from_base(TOOL_GPIOA_BASE)
    }

    #[inline(always)]
    pub unsafe fn gpiob<'a>() -> &'a Self {
        Self::from_base(TOOL_GPIOB_BASE)
    }
}

impl Default for ToolGpioRegisterBlock {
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

/// Toolhead E-Board `SPI1` Register Block (`0x4001_3000`).
#[repr(C)]
pub struct Spi1RegisterBlock {
    /// Control Register 1 (`0x00`)
    pub ctrl1: VolatileRegister<u32>,
    /// Control Register 2 (`0x04`)
    pub ctrl2: VolatileRegister<u32>,
    /// Status Register (`0x08`)
    pub sts: VolatileRegister<u32>,
    /// Data Register (`0x0C`)
    pub dat: VolatileRegister<u32>,
    /// CRC Polynomial Register (`0x10`)
    pub crcpoly: VolatileRegister<u32>,
    /// RX CRC Register (`0x14`)
    pub rxcrc: VolatileRegister<u32>,
    /// TX CRC Register (`0x18`)
    pub txcrc: VolatileRegister<u32>,
    /// I2S Configuration Register (`0x1C`)
    pub i2scfgr: VolatileRegister<u32>,
    /// I2S Prescaler Register (`0x20`)
    pub i2spr: VolatileRegister<u32>,
}

pub const SPI1_BASE: usize = 0x4001_3000;

impl Spi1RegisterBlock {
    #[inline(always)]
    pub unsafe fn spi1<'a>() -> &'a Self {
        &*(SPI1_BASE as *const Self)
    }
}

impl Default for Spi1RegisterBlock {
    fn default() -> Self {
        Self {
            ctrl1: VolatileRegister::new(0),
            ctrl2: VolatileRegister::new(0),
            sts: VolatileRegister::new(0),
            dat: VolatileRegister::new(0),
            crcpoly: VolatileRegister::new(0),
            rxcrc: VolatileRegister::new(0),
            txcrc: VolatileRegister::new(0),
            i2scfgr: VolatileRegister::new(0),
            i2spr: VolatileRegister::new(0),
        }
    }
}

/// Toolhead E-Board `USART1` Register Block (`0x4001_3800`).
#[repr(C)]
pub struct Usart1RegisterBlock {
    /// Status Register (`0x00`)
    pub sts: VolatileRegister<u32>,
    /// Data Register (`0x04`)
    pub dat: VolatileRegister<u32>,
    /// Baud Rate Register (`0x08`)
    pub baud: VolatileRegister<u32>,
    /// Control Register 1 (`0x0C`)
    pub ctrl1: VolatileRegister<u32>,
    /// Control Register 2 (`0x10`)
    pub ctrl2: VolatileRegister<u32>,
    /// Control Register 3 (`0x14`)
    pub ctrl3: VolatileRegister<u32>,
    /// Guard Time and Prescaler Register (`0x18`)
    pub gtpr: VolatileRegister<u32>,
}

pub const USART1_BASE: usize = 0x4001_3800;

impl Usart1RegisterBlock {
    #[inline(always)]
    pub unsafe fn usart1<'a>() -> &'a Self {
        &*(USART1_BASE as *const Self)
    }
}

impl Default for Usart1RegisterBlock {
    fn default() -> Self {
        Self {
            sts: VolatileRegister::new(0),
            dat: VolatileRegister::new(0),
            baud: VolatileRegister::new(0),
            ctrl1: VolatileRegister::new(0),
            ctrl2: VolatileRegister::new(0),
            ctrl3: VolatileRegister::new(0),
            gtpr: VolatileRegister::new(0),
        }
    }
}

/// Toolhead E-Board Independent Watchdog (`IWDG`) Register Block (`0x4000_3000`).
#[repr(C)]
pub struct ToolIwdgRegisterBlock {
    /// Key Register (`0x00`)
    pub key: VolatileRegister<u32>,
    /// Prescaler Divider Register (`0x04`)
    pub predv: VolatileRegister<u32>,
    /// Reload Value Register (`0x08`)
    pub relv: VolatileRegister<u32>,
    /// Status Register (`0x0C`)
    pub sts: VolatileRegister<u32>,
}

pub const TOOL_IWDG_BASE: usize = 0x4000_3000;

impl ToolIwdgRegisterBlock {
    #[inline(always)]
    pub unsafe fn iwdg<'a>() -> &'a Self {
        &*(TOOL_IWDG_BASE as *const Self)
    }
}

impl Default for ToolIwdgRegisterBlock {
    fn default() -> Self {
        Self {
            key: VolatileRegister::new(0),
            predv: VolatileRegister::new(0),
            relv: VolatileRegister::new(0),
            sts: VolatileRegister::new(0),
        }
    }
}

/// Toolhead E-Board External Interrupt/Event Controller (`EXTI`) Register Block (`0x4001_0400`).
#[repr(C)]
pub struct ExtiRegisterBlock {
    pub imr: VolatileRegister<u32>,
    pub emr: VolatileRegister<u32>,
    pub rtsr: VolatileRegister<u32>,
    pub ftsr: VolatileRegister<u32>,
    pub swier: VolatileRegister<u32>,
    pub pr: VolatileRegister<u32>,
}

pub const TOOL_EXTI_BASE: usize = 0x4001_0400;

impl ExtiRegisterBlock {
    #[inline(always)]
    pub unsafe fn from_base<'a>(base: usize) -> &'a Self {
        &*(base as *const Self)
    }

    #[inline(always)]
    pub unsafe fn exti<'a>() -> &'a Self {
        Self::from_base(TOOL_EXTI_BASE)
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

/// Toolhead E-Board DMA1 Channel Register Block (20 bytes per channel).
#[repr(C)]
pub struct Dma1ChannelBlock {
    pub chcfg: VolatileRegister<u32>,
    pub txnum: VolatileRegister<u32>,
    pub paddr: VolatileRegister<u32>,
    pub maddr: VolatileRegister<u32>,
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

/// Toolhead E-Board DMA1 Register Block (`0x4002_0000`).
#[repr(C)]
pub struct ToolDma1RegisterBlock {
    pub intsts: VolatileRegister<u32>,
    pub intclr: VolatileRegister<u32>,
    pub channels: [Dma1ChannelBlock; 7],
}

pub const TOOL_DMA1_BASE: usize = 0x4002_0000;

impl ToolDma1RegisterBlock {
    #[inline(always)]
    pub unsafe fn from_base<'a>(base: usize) -> &'a Self {
        &*(base as *const Self)
    }

    #[inline(always)]
    pub unsafe fn dma1<'a>() -> &'a Self {
        Self::from_base(TOOL_DMA1_BASE)
    }
}

impl Default for ToolDma1RegisterBlock {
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

/// Toolhead E-Board Analog-to-Digital Converter (`ADC1` at `0x4001_2400`).
///
/// Samples the 100k NTC 3950 hotend thermistor on `eboard:PA0`.
#[repr(C)]
pub struct ToolAdcRegisterBlock {
    pub sts: VolatileRegister<u32>,
    pub ctrl1: VolatileRegister<u32>,
    pub ctrl2: VolatileRegister<u32>,
    pub sampt1: VolatileRegister<u32>,
    pub sampt2: VolatileRegister<u32>,
    pub dat: VolatileRegister<u32>,
}

pub const TOOL_ADC1_BASE: usize = 0x4001_2400;

impl ToolAdcRegisterBlock {
    #[inline(always)]
    pub unsafe fn from_base<'a>(base: usize) -> &'a Self {
        &*(base as *const Self)
    }

    #[inline(always)]
    pub unsafe fn adc1<'a>() -> &'a Self {
        Self::from_base(TOOL_ADC1_BASE)
    }

    #[inline(always)]
    pub fn read_dat12(&self) -> u16 {
        (self.dat.read() & 0x0FFF) as u16
    }
}

impl Default for ToolAdcRegisterBlock {
    fn default() -> Self {
        Self {
            sts: VolatileRegister::new(0),
            ctrl1: VolatileRegister::new(0),
            ctrl2: VolatileRegister::new(0),
            sampt1: VolatileRegister::new(0),
            sampt2: VolatileRegister::new(0),
            dat: VolatileRegister::new(0),
        }
    }
}

/// Toolhead E-Board Advanced Timer 1 (`TIM1` at `0x4001_2C00`).
///
/// Drives the 50W ceramic heater PWM on `PA8` (`TIM1_CH1`).
#[repr(C)]
pub struct ToolTim1RegisterBlock {
    pub ctrl1: VolatileRegister<u32>,
    pub ctrl2: VolatileRegister<u32>,
    pub smctrl: VolatileRegister<u32>,
    pub dintent: VolatileRegister<u32>,
    pub sts: VolatileRegister<u32>,
    pub evtgen: VolatileRegister<u32>,
    pub ccmod1: VolatileRegister<u32>,
    pub ccmod2: VolatileRegister<u32>,
    pub cctl: VolatileRegister<u32>,
    pub cnt: VolatileRegister<u32>,
    pub psc: VolatileRegister<u32>,
    pub ar: VolatileRegister<u32>,
    pub repcnt: VolatileRegister<u32>,
    pub ccdat1: VolatileRegister<u32>,
    pub ccdat2: VolatileRegister<u32>,
    pub ccdat3: VolatileRegister<u32>,
    pub ccdat4: VolatileRegister<u32>,
}

pub const TOOL_TIM1_BASE: usize = 0x4001_2C00;

impl ToolTim1RegisterBlock {
    #[inline(always)]
    pub unsafe fn from_base<'a>(base: usize) -> &'a Self {
        &*(base as *const Self)
    }

    #[inline(always)]
    pub unsafe fn tim1<'a>() -> &'a Self {
        Self::from_base(TOOL_TIM1_BASE)
    }

    #[inline(always)]
    pub fn set_ch1_duty(&self, duty: u16) {
        self.ccdat1.write(duty as u32);
    }
}

impl Default for ToolTim1RegisterBlock {
    fn default() -> Self {
        Self {
            ctrl1: VolatileRegister::new(0),
            ctrl2: VolatileRegister::new(0),
            smctrl: VolatileRegister::new(0),
            dintent: VolatileRegister::new(0),
            sts: VolatileRegister::new(0),
            evtgen: VolatileRegister::new(0),
            ccmod1: VolatileRegister::new(0),
            ccmod2: VolatileRegister::new(0),
            cctl: VolatileRegister::new(0),
            cnt: VolatileRegister::new(0),
            psc: VolatileRegister::new(0),
            ar: VolatileRegister::new(0),
            repcnt: VolatileRegister::new(0),
            ccdat1: VolatileRegister::new(0),
            ccdat2: VolatileRegister::new(0),
            ccdat3: VolatileRegister::new(0),
            ccdat4: VolatileRegister::new(0),
        }
    }
}
