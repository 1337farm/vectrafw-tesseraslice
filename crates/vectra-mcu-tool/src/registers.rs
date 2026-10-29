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
    pub unsafe fn gpioa<'a>() -> &'a Self {
        Self::from_base(TOOL_GPIOA_BASE)
    }

    #[inline(always)]
    /// # Safety
    ///
    /// Returns a shared view of a fixed MMIO block. The caller must ensure no `&mut`
    /// reference to the same registers is live for `'a`, and that the peripheral clock
    /// and pin mux are already configured for the access to be meaningful.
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
    /// # Safety
    ///
    /// Returns a shared view of a fixed MMIO block. The caller must ensure no `&mut`
    /// reference to the same registers is live for `'a`, and that the peripheral clock
    /// and pin mux are already configured for the access to be meaningful.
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
    /// # Safety
    ///
    /// Returns a shared view of a fixed MMIO block. The caller must ensure no `&mut`
    /// reference to the same registers is live for `'a`, and that the peripheral clock
    /// and pin mux are already configured for the access to be meaningful.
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
    /// # Safety
    ///
    /// Returns a shared view of a fixed MMIO block. The caller must ensure no `&mut`
    /// reference to the same registers is live for `'a`, and that the peripheral clock
    /// and pin mux are already configured for the access to be meaningful.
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

/// Reset and Clock Controller (`RCC`) Register Block for Toolhead E-Board MCU (`0x4002_1000`).
#[repr(C)]
pub struct ToolRccRegisterBlock {
    pub ctrl: VolatileRegister<u32>,    // 0x00
    pub cfg: VolatileRegister<u32>,     // 0x04
    pub cir: VolatileRegister<u32>,     // 0x08
    pub apb2rst: VolatileRegister<u32>, // 0x0C
    pub apb1rst: VolatileRegister<u32>, // 0x10
    pub ahben: VolatileRegister<u32>,   // 0x14
    pub apb2en: VolatileRegister<u32>,  // 0x18
    pub apb1en: VolatileRegister<u32>,  // 0x1C
}

pub const TOOL_RCC_BASE: usize = 0x4002_1000;

impl ToolRccRegisterBlock {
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
    pub unsafe fn rcc<'a>() -> &'a Self {
        Self::from_base(TOOL_RCC_BASE)
    }
}

impl Default for ToolRccRegisterBlock {
    fn default() -> Self {
        Self {
            ctrl: VolatileRegister::new(0),
            cfg: VolatileRegister::new(0),
            cir: VolatileRegister::new(0),
            apb2rst: VolatileRegister::new(0),
            apb1rst: VolatileRegister::new(0),
            ahben: VolatileRegister::new(0),
            apb2en: VolatileRegister::new(0),
            apb1en: VolatileRegister::new(0),
        }
    }
}

/// Configures Toolhead E-Board clock tree and GPIO pinmux for extruder, hotend, fans, endstops, and ADXL345 SPI.
/// # Safety
///
/// Reprograms the PLL and clock tree and remaps GPIO pins. Must be called exactly once at
/// boot before any peripheral is initialised, and never while other code depends on the
/// current clock configuration.
pub unsafe fn init_toolhead_clock_tree_and_gpio_pinmux(
    rcc: &ToolRccRegisterBlock,
    gpioa: &ToolGpioRegisterBlock,
    gpiob: &ToolGpioRegisterBlock,
) {
    // 1. Enable HSE and switch SYSCLK to 144 MHz PLL (or 72 MHz)
    rcc.ctrl.write(rcc.ctrl.read() | (1 << 16));
    let mut timeout = 100_000;
    while (rcc.ctrl.read() & (1 << 17)) == 0 && timeout > 0 {
        timeout -= 1;
    }

    let cfg_val = (1 << 16) | (16 << 18) | (4 << 8); // HSE, PLLMUL=18, APB1=HCLK/2
    rcc.cfg.write(cfg_val);
    rcc.ctrl.write(rcc.ctrl.read() | (1 << 24));
    timeout = 100_000;
    while (rcc.ctrl.read() & (1 << 25)) == 0 && timeout > 0 {
        timeout -= 1;
    }
    rcc.cfg.write((rcc.cfg.read() & !0x03) | 0x02);

    // 2. Enable peripheral clocks on Toolhead:
    // AHB: DMA1EN (bit 0)
    rcc.ahben.write(rcc.ahben.read() | 0x0000_0001);
    // APB2: AFIOEN (bit 0), GPIOAEN (bit 2), GPIOBEN (bit 3), ADC1EN (bit 9), TIM1EN (bit 11), SPI1EN (bit 12), USART1EN (bit 14)
    rcc.apb2en.write(rcc.apb2en.read() | 0x0000_5A0D);

    // 3. Configure GPIOA pins:
    // PA0 (HOTEND_THERMISTOR): Analog Input (0x00)
    gpioa.pl_cfg.write(gpioa.pl_cfg.read() & !0x0000_000F);
    // PA4 (ADXL_CS): Output Push-Pull 50 MHz (0x03), set high
    // PA5 (ADXL_SCK), PA7 (ADXL_MOSI): AF Push-Pull (0x0B)
    // PA6 (ADXL_MISO): Input Pull-Up (0x08)
    gpioa
        .pl_cfg
        .write((gpioa.pl_cfg.read() & !0xFFF0_0000) | 0xB8B3_0000);
    gpioa.pbsc.write(1 << 4); // Deselect ADXL345 CS
                              // PA8 (HOTEND_PWM): AF Push-Pull (0x0B) for TIM1_CH1
    gpioa
        .ph_cfg
        .write((gpioa.ph_cfg.read() & !0x0000_000F) | 0x0000_000B);
    // PA15 (X_ENDSTOP): Input with Pull-Up (0x08)
    gpioa
        .ph_cfg
        .write((gpioa.ph_cfg.read() & !0xF000_0000) | 0x8000_0000);
    gpioa.pod.write(gpioa.pod.read() | (1 << 15));

    // 4. Configure GPIOB pins:
    // PB4 (HEATBREAK_FAN), PB5 (PART_COOLING), PB7 (POWER_GATE): Output Push-Pull (0x03)
    gpiob
        .pl_cfg
        .write((gpiob.pl_cfg.read() & !0xF0FF_0000) | 0x3033_0000);
    // PB11 (Y_ENDSTOP): Input with Pull-Up (0x08)
    // PB12 (!E_EN), PB14 (E_STEP), PB15 (E_DIR): Output Push-Pull (0x03)
    gpiob
        .ph_cfg
        .write((gpiob.ph_cfg.read() & !0xFF0F_F000) | 0x3308_3000);
    gpiob.pod.write(gpiob.pod.read() | (1 << 11)); // Pull-up for Y endstop
}
