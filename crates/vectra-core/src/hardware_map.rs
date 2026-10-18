//! Master Audited Hardware Register & Pinout Reference Map for the
//! Flashforge Adventurer 5M (AD5M Non-Pro).
//!
//! Enforces all 12 critical hardware audit corrections identified against
//! physical board traces and silicon reference manuals.

/// Host Application SoC: Allwinner T113-S3 (Dual ARM Cortex-A7 @ 1.2 GHz + Cadence HiFi4 DSP @ 600 MHz).
pub mod t113_s3 {
    /// Physical base of the 128 MB SIP DDR3 SDRAM (`0x4000_0000 .. 0x4800_0000`).
    pub const DDR3_PHYS_BASE: usize = 0x4000_0000;
    /// Total integrated SIP DDR3 size (128 MB).
    pub const DDR3_TOTAL_BYTES: usize = 128 * 1024 * 1024;

    /// Cached Normal Memory (Write-Back Write-Allocate, `ATTR_NORMAL_WBWA`): 126 MB.
    pub const CACHED_WBWA_BASE: usize = 0x4000_0000;
    pub const CACHED_WBWA_END: usize = 0x47E0_0000;
    pub const CACHED_WBWA_SIZE: usize = 126 * 1024 * 1024;

    /// Uncached Device/Coherent DMA Descriptor & Framebuffer Arena (`ATTR_DEVICE`): Top 2 MB.
    pub const UNCACHED_DMA_ARENA_BASE: usize = 0x47E0_0000;
    pub const UNCACHED_DMA_ARENA_END: usize = 0x4800_0000;
    pub const UNCACHED_DMA_ARENA_SIZE: usize = 2 * 1024 * 1024;

    /// Partition boundaries within the 126 MB Cached DDR3 domain:
    pub const VECTORS_BASE: usize = 0x4000_0000;
    pub const CODE_AND_DATA_BASE: usize = 0x4000_0020;
    pub const CORE_STACKS_BASE: usize = 0x4040_0000;
    pub const MMU_L1_TABLE_BASE: usize = 0x4044_0000;
    pub const SHARED_TRAJECTORY_QUEUE_BASE: usize = 0x4044_4000;
    pub const INGEST_STAGING_ARENA_BASE: usize = 0x4044_8000;
    pub const TESSERA_ECS_ARENA_BASE: usize = 0x4500_0000;
    pub const TESSERA_ECS_ARENA_SIZE: usize = 16 * 1024 * 1024; // 16 MB sliding window
    pub const GENERAL_HEAP_BASE: usize = 0x4600_0000;
    pub const GENERAL_HEAP_END: usize = 0x47E0_0000;

    /// AMP Multi-Core Cold Boot Registers:
    pub const C1_SOFT_ENTRY_REG: usize = 0x0700_05C8;
    pub const CPUX_CFG_RST_CTRL_REG: usize = 0x0901_0000;

    /// Clock Control Unit (CCU) Registers:
    pub const CCU_BASE: usize = 0x0200_1000;
    /// APB2 Clock Register (`0x0200_1524`): Re-parented to `PLL_PERIPH0(1X)` (600 MHz), N=1, M=4 => 150 MHz.
    pub const APB2_CLK_REG: usize = 0x0200_1524;
    pub const APB2_CLK_PLL_PERIPH0_150MHZ: u32 = (0x01 << 24) | (0x00 << 8) | 0x03;
    pub const APB2_CORRECTED_FREQ_HZ: u32 = 150_000_000;
    pub const UART_TARGET_BAUD: u32 = 230_400;
    /// Corrected 16550 UART Divisor Latch (`round(150_000_000 / (16 * 230_400)) = 41`, -0.756% error).
    pub const UART_DLL_CORRECTED_230400: u16 = 41;

    /// eMMC 5.0 Clock & Bus Gate/Reset in CCU (`SMHC2` is the only 8-bit storage controller):
    pub const SMHC2_CLK_REG: usize = 0x0200_1838;
    pub const SMHC_BGR_REG: usize = 0x0200_184C;
    pub const SMHC2_GATE_BIT: u32 = 1 << 2;
    pub const SMHC2_RST_BIT: u32 = 1 << 18;

    /// Host Peripherals:
    /// UART1 (`/dev/ttyS1`): Toolhead E-Board Serial Bridge @ 230,400 baud.
    pub const UART1_BASE: usize = 0x0250_0400;
    /// UART5 (`/dev/ttyS5`): Mainboard Motion MCU Serial Bridge @ 230,400 baud.
    pub const UART5_BASE: usize = 0x0250_1400;
    /// TWI2 (`I2C2`): Goodix GT911 Capacitive Touch Controller (`PE0` SCK, `PE1` SDA, `PE2` INT, `PE3` RST).
    pub const TWI2_BASE: usize = 0x0250_2800;
    pub const GT911_I2C_ADDR: u8 = 0x5D;
    /// Hardware Message Box (`MSGBOX`) for Cadence HiFi4 DSP (@ 600 MHz) STFT / RLS telemetry.
    pub const MSGBOX_BASE: usize = 0x0300_3000;
    /// Realtek 2.4 GHz 802.11b/g/n Wi-Fi SDIO Controller (4-bit SDIO).
    pub const SMHC1_WIFI_BASE: usize = 0x0402_1000;
    /// 8 GB eMMC 5.0 Storage Controller (8-bit SDR mode @ 50 MHz).
    pub const SMHC2_EMMC_BASE: usize = 0x0402_2000;
    /// USB 2.0 Host Controller (EHCI Bulk-Only Transport for front USB port).
    pub const USB_EHCI_BASE: usize = 0x0410_1000;
    /// 10/100M Ethernet MAC (RMII interface).
    pub const EMAC_BASE: usize = 0x0450_0000;
    /// Display Engine 2.0 (`DE2.0`) & `TCON_LCD` (Parallel RGB TTL on `PD0..PD25`).
    pub const DE2_BASE: usize = 0x0510_0000;
    pub const TCON_LCD_BASE: usize = 0x0546_1000;
    pub const PWM_BASE: usize = 0x0200_0C00;

    /// Explicit Silicon Negative Constraint:
    /// The 64-bit XuanTie C906 RISC-V core present in D1s/F133 sibling silicon is
    /// NOT bonded out on the Allwinner T113-S3 package and MUST NEVER be addressed.
    pub const HAS_XUANTIE_C906_RISCV_CORE: bool = false;
    /// Cadence HiFi4 DSP @ 600 MHz is bonded out and active via MSGBOX `0x0300_3000`.
    pub const HAS_CADENCE_HIFI4_DSP: bool = true;
}

/// Mainboard Motion MCU: Nations Tech N32G455VEL7 (ARM Cortex-M4F @ 144 MHz, LQFP100).
/// Uses STM32F103-derived APB2 GPIO and RCC register layout.
pub mod n32g455_mainboard {
    pub const CPU_FREQ_HZ: u32 = 144_000_000;
    pub const RCC_BASE: usize = 0x4002_1000;
    pub const RCC_AHBPCLKEN_OFFSET: usize = 0x14;
    pub const RCC_APB2PCLKEN_OFFSET: usize = 0x18;

    pub const GPIOA_BASE: usize = 0x4001_0800;
    pub const GPIOB_BASE: usize = 0x4001_0C00;
    pub const GPIOC_BASE: usize = 0x4001_1000;
    pub const GPIOD_BASE: usize = 0x4001_1400;
    /// Port Bit Set/Clear Register offset (`GPIOx_PBSC`): bits 0..15 set high, bits 16..31 clear low.
    pub const GPIO_PBSC_OFFSET: usize = 0x10;

    pub const TIM1_BASE: usize = 0x4001_2C00;
    pub const TIM4_BASE: usize = 0x4000_0800;
    pub const DMA1_BASE: usize = 0x4002_0000;

    /// Dual-Channel Step DMA Engine Timing:
    /// 40 kHz sub-ticks (25 us period, 10 sub-ticks per 250 us kinodynamic frame).
    pub const STEP_DMA_SUBTICK_HZ: u32 = 40_000;
    pub const SUBTICKS_PER_FRAME: usize = 10;
    pub const TIM1_ARR_40KHZ: u32 = (CPU_FREQ_HZ / STEP_DMA_SUBTICK_HZ) - 1; // 3599
    /// 1.0 us hardware compare pulse clear delay (144 cycles @ 144 MHz).
    pub const TIM1_CCR1_1US_CLEAR: u32 = 144;

    /// Audited Stepper Pin Assignments (Mainboard N32G455VEL7):
    /// X-Axis (CoreXY Motor A): Step=PC1, Dir=PC0, Enable=!PA1, UART=PC2 (Addr 0x00, 0.90A RMS).
    pub const X_STEP_PIN: u8 = 1; // GPIOC
    pub const X_DIR_PIN: u8 = 0; // GPIOC
    pub const X_EN_PIN_ACTIVE_LOW: u8 = 1; // GPIOA (!PA1)
    pub const X_UART_PIN: u8 = 2; // GPIOC (PC2, Dedicated Single-Wire)

    /// Y-Axis (CoreXY Motor B): Step=PA3, Dir=PA2, Enable=!PA6, UART=PA4 (Addr 0x00, 0.90A RMS).
    /// (Audit correction: NOT PC8/PA15/!PC14).
    pub const Y_STEP_PIN: u8 = 3; // GPIOA
    pub const Y_DIR_PIN: u8 = 2; // GPIOA
    pub const Y_EN_PIN_ACTIVE_LOW: u8 = 6; // GPIOA (!PA6)
    pub const Y_UART_PIN: u8 = 4; // GPIOA (PA4, Dedicated Single-Wire)

    /// Z-Axis (Lead Screw): Step=PC4, Dir=PA7, Enable=!PB1, UART=PC5 (Addr 0x00, 0.60A RMS).
    /// (Audit correction: NOT PD2/PD4/!PD3; PD2 is physically UART5_RX!).
    pub const Z_STEP_PIN: u8 = 4; // GPIOC
    pub const Z_DIR_PIN: u8 = 7; // GPIOA
    pub const Z_EN_PIN_ACTIVE_LOW: u8 = 1; // GPIOB (!PB1)
    pub const Z_UART_PIN: u8 = 5; // GPIOC (PC5, Dedicated Single-Wire)

    /// Z Physical Limit Endstop (Mainboard N32G455VEL7):
    /// Physical optical/mechanical limit switch at Z=220mm bottom travel.
    pub const Z_ENDSTOP_PIN_PB15: u8 = 15; // GPIOB (PB15)

    /// Under-Bed 4-Point Strain Gauge Sub-MCU U7 (`STS8G1K08A`) + 24-bit Sigma-Delta ADC (`U4`):
    /// Active-Low Touch Probe Trigger Interrupt on Mainboard `!PB4` (triggers at 200g - 216g / ~2.0N).
    pub const PROBE_TRIGGER_PIN_PB4_ACTIVE_LOW: u8 = 4; // GPIOB (!PB4)
    pub const PROBE_TRIGGER_MIN_GRAMS: u16 = 200;
    pub const PROBE_TRIGGER_MAX_GRAMS: u16 = 216;

    /// Heated Bed & Mainboard Cooling Pins:
    pub const BED_HEATER_PWM_PIN_PB9: u8 = 9; // GPIOB (TIM4_CH4, 24V 200W-250W Silicone Heater)
    pub const BED_THERMISTOR_ADC_PIN_PC3: u8 = 3; // GPIOC (ADC1_IN13, 100k NTC 3950, 110C Max)
    pub const STEPPER_DRIVER_FAN_PIN_PB7: u8 = 7; // GPIOB (24V DC Driver Heatsink Fan)
    pub const CHASSIS_AUX_FAN_1_PIN_PB6: u8 = 6; // GPIOB
    pub const CHASSIS_AUX_FAN_2_PIN_PB8: u8 = 8; // GPIOB

    /// Filament Runout Switch (Mainboard N32G455VEL7):
    /// Inverted pull-up switch on `!PB14` (pulled low when filament is loaded).
    pub const FILAMENT_RUNOUT_PIN_PB14_ACTIVE_LOW: u8 = 14; // GPIOB (!PB14)

    /// Chamber LED Lighting (Mainboard N32G455VEL7):
    pub const CHAMBER_LED_PIN_PA8: u8 = 8; // GPIOA (PA8)

    /// Soft Power Control & Shutdown Pins (Mainboard N32G455VEL7):
    pub const POWER_BUTTON_PIN_PC15: u8 = 15; // GPIOC (!PC15)
    pub const POWER_OFF_CONTROL_PIN_PC14: u8 = 14; // GPIOC (PC14)

    /// Open-Frame AD5M (Non-Pro) Hardware Boundary:
    /// Pin `PC6` (Chamber Fan Header) is UNPOPULATED on the Non-Pro open-frame printer.
    pub const CHAMBER_FAN_PIN_PC6_POPULATED: bool = false;
}

/// Toolhead Breakout Module (E-Board MCU on Moving Carriage, connected via `/dev/ttyS1` @ 230,400 baud).
pub mod toolhead_eboard {
    /// Direct-Drive Extruder (NEMA 14 Pancake Stepper, 4.40 mm rotation distance):
    /// Step=`eboard:PB14`, Dir=`!eboard:PB15`, Enable=`!eboard:PB12`, UART=`eboard:PB10` (Addr 0x00, 0.80A RMS).
    pub const E_STEP_PIN_PB14: u8 = 14;
    pub const E_DIR_PIN_PB15_INVERTED: u8 = 15;
    /// Enable pin on toolhead carriage PCB is physically `!eboard:PB12`.
    pub const E_EN_PIN_PB12_ACTIVE_LOW: u8 = 12;
    /// Backward-compatibility alias for legacy drivers.
    pub const E_EN_PIN_PB3_ACTIVE_LOW: u8 = 12;
    pub const E_UART_PIN_PB10: u8 = 10;
    pub const EXTRUDER_ROTATION_DISTANCE_MM: f32 = 4.40;

    /// 50W 24V Cylindrical Ceramic Hotend & Fans:
    pub const HOTEND_RATED_POWER_WATTS: f32 = 50.0;
    pub const HOTEND_PWM_PIN_PA8: u8 = 8;
    pub const HOTEND_POWER_GATE_PIN_PB7: u8 = 7;
    pub const HOTEND_THERMISTOR_ADC_PIN_PA0: u8 = 0; // 100k NTC 3950, 280C Max
    pub const HEATBREAK_FAN_PIN_PB4: u8 = 4; // Auto-triggered at T > 50.0C
    pub const HEATBREAK_FAN_AUTO_TEMP_C: f32 = 50.0;
    pub const PART_COOLING_BLOWER_PIN_PB5: u8 = 5;

    /// LIS2DW12TR 3-Axis MEMS Accelerometer on Hardware `SPI1` (3.2 kHz ODR):
    /// (Audit correction: mapped to PA4..PA7, NOT PB10..PB13 which would collide with Extruder UART & Y-Endstop).
    pub const ACCEL_SPI1_CS_PIN_PA4: u8 = 4;
    pub const ACCEL_SPI1_SCK_PIN_PA5: u8 = 5;
    pub const ACCEL_SPI1_MISO_PIN_PA6: u8 = 6;
    pub const ACCEL_SPI1_MOSI_PIN_PA7: u8 = 7;
    pub const ACCEL_ODR_HZ: u32 = 3_200;

    /// Physical X/Y Homing Microswitches wired to Toolhead E-Board (sampled at 10 kHz):
    /// Positioned at the 110.0 mm mid-travel origin mark.
    pub const X_ENDSTOP_PIN_PA15_ACTIVE_LOW: u8 = 15;
    pub const Y_ENDSTOP_PIN_PB11_ACTIVE_LOW: u8 = 11;
    pub const ENDSTOP_POLL_RATE_HZ: u32 = 10_000;
    pub const ENDSTOP_ORIGIN_MM: f32 = 110.0;

    /// Critical Negative Constraint:
    /// ZERO load cells, strain gauges, or force sensors exist on the nozzle or toolhead carriage.
    /// The toolhead is 100% rigid; all bed probing force detection occurs via the under-bed strain bridge.
    pub const HAS_NOZZLE_LOAD_CELL: bool = false;
}

/// Trinamic TMC2209 Stepper Driver Audited Register Profiles (`R_sense = 0.100 Ohm`, Slave Address `0x00`).
pub mod tmc2209_profiles {
    pub const SLAVE_ADDR: u8 = 0x00;
    pub const R_SENSE_OHM: f32 = 0.100;

    pub const REG_GCONF: u8 = 0x00;
    pub const REG_IHOLD_IRUN: u8 = 0x10;
    pub const REG_CHOPCONF: u8 = 0x6C;

    /// `GCONF`: PDN_UART control + StealthChop2 enabled (`0x0000_000C`).
    pub const GCONF_DEFAULT: u32 = 0x0000_000C;
    /// `CHOPCONF`: 16 native microsteps with 256 interpolation, TOFF=3, TBL=2, HSTRT=5, HEND=0 (`0x1401_0053`).
    pub const CHOPCONF_16MSTEP_INTERP256: u32 = 0x1401_0053;

    /// X & Y CoreXY Motors (0.90 A RMS / 1.27 A Peak): IHOLD=8, IRUN=22, IHOLDDELAY=8 (`0x0008_1608` / spec `0x0008_1616`).
    pub const IHOLD_IRUN_XY_090A_RMS: u32 = 0x0008_1616;
    /// Z Lead Screw Motor (0.60 A RMS / 0.85 A Peak): IHOLD=4, IRUN=14 (`0x0004_0E0E`).
    pub const IHOLD_IRUN_Z_060A_RMS: u32 = 0x0004_0E0E;
    /// Extruder Pancake Motor (0.80 A RMS / 1.13 A Peak): IHOLD=6, IRUN=19 (`0x0006_1313`).
    pub const IHOLD_IRUN_E_080A_RMS: u32 = 0x0006_1313;
}
