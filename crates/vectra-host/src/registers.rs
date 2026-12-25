//! Strongly typed MMIO register blocks and one-shot `Peripherals::take()` singleton
//! for the Allwinner T113-S3 Host Application SoC.
//!
//! Maps ARM Generic Interrupt Controller v2 (`GIC-400` Distributor at `0x0302_1000` &
//! CPU Interface at `0x0302_2000`), DesignWare 16550 UART (`UART1` at `0x0250_0400` &
//! `UART5` at `0x0250_1400`), Hardware Watchdog (`0x0205_00B0`), Display/USB/eMMC
//! controllers, CCU clock registers, and HiFi4 `MSGBOX`.

use crate::dsp_msgbox::HardwareMsgBox;
use crate::peripherals::{
    De2RegisterBlock, EhciOperationalRegisters, PortDRegisterBlock, TconLcdRegisterBlock,
    EHCI_OPERATIONAL_BASE, PORTD_BASE,
};
use core::sync::atomic::{AtomicBool, Ordering};
use vectra_core::hardware_map::t113_s3::*;
use vectra_core::mmio::{MmioBlock, MmioReg, ReadOnly, ReadWrite, VolatileRegister};

/// GIC-400 Distributor Register Block (`GICD` at `0x0302_1000`).
#[repr(C)]
pub struct GicDistributorBlock {
    /// Distributor Control Register (`0x000`)
    pub ctlr: VolatileRegister<u32>,
    /// Interrupt Controller Type Register (`0x004`)
    pub typer: VolatileRegister<u32>,
    /// Distributor Implementer Identification Register (`0x008`)
    pub iidr: VolatileRegister<u32>,
    _pad0: [u32; 29],
    /// Interrupt Group Registers (`0x080..0x0FC`)
    pub igroupr: [VolatileRegister<u32>; 32],
    /// Interrupt Set-Enable Registers (`0x100..0x17C`)
    pub isenabler: [VolatileRegister<u32>; 32],
    /// Interrupt Clear-Enable Registers (`0x180..0x1FC`)
    pub icenabler: [VolatileRegister<u32>; 32],
    /// Interrupt Set-Pending Registers (`0x200..0x27C`)
    pub ispendr: [VolatileRegister<u32>; 32],
    /// Interrupt Clear-Pending Registers (`0x280..0x2FC`)
    pub icpendr: [VolatileRegister<u32>; 32],
    /// Interrupt Set-Active Registers (`0x300..0x37C`)
    pub isactiver: [VolatileRegister<u32>; 32],
    /// Interrupt Clear-Active Registers (`0x380..0x3FC`)
    pub icactiver: [VolatileRegister<u32>; 32],
    /// Interrupt Priority Registers (`0x400..0x7FC`)
    pub ipriorityr: [VolatileRegister<u32>; 256],
    /// Interrupt Processor Targets Registers (`0x800..0xBFC`)
    pub itargetsr: [VolatileRegister<u32>; 256],
    /// Interrupt Configuration Registers (`0xC00..0xCFC`)
    pub icfgr: [VolatileRegister<u32>; 64],
}

pub const GICD_BASE: usize = 0x0302_1000;

/// GIC-400 CPU Interface Register Block (`GICC` at `0x0302_2000`).
#[repr(C)]
pub struct GicCpuInterfaceBlock {
    /// CPU Interface Control Register (`0x0000`)
    pub ctlr: VolatileRegister<u32>,
    /// Interrupt Priority Mask Register (`0x0004`)
    pub pmr: VolatileRegister<u32>,
    /// Binary Point Register (`0x0008`)
    pub bpr: VolatileRegister<u32>,
    /// Interrupt Acknowledge Register (`0x000C`, `0x0302_200C`)
    pub iar: VolatileRegister<u32>,
    /// End of Interrupt Register (`0x0010`, `0x0302_2010`)
    pub eoir: VolatileRegister<u32>,
    /// Running Priority Register (`0x0014`)
    pub rpr: VolatileRegister<u32>,
    /// Highest Priority Pending Interrupt Register (`0x0018`)
    pub hppir: VolatileRegister<u32>,
}

pub const GICC_BASE: usize = 0x0302_2000;
pub const GICC_IAR_ADDR: usize = 0x0302_200C;
pub const GICC_EOIR_ADDR: usize = 0x0302_2010;

impl Default for GicCpuInterfaceBlock {
    fn default() -> Self {
        Self {
            ctlr: VolatileRegister::new(0),
            pmr: VolatileRegister::new(0),
            bpr: VolatileRegister::new(0),
            iar: VolatileRegister::new(0),
            eoir: VolatileRegister::new(0),
            rpr: VolatileRegister::new(0),
            hppir: VolatileRegister::new(0),
        }
    }
}

/// Allwinner T113-S3 Synopsys 16550 UART Register Block (`UART1` / `UART5`).
#[repr(C)]
pub struct T113UartRegisterBlock {
    /// Receive Buffer / Transmit Holding / Divisor Latch Low (`0x00`)
    pub rbr_thr_dll: VolatileRegister<u32>,
    /// Interrupt Enable Register / Divisor Latch High (`0x04`)
    pub ier_dlh: VolatileRegister<u32>,
    /// Interrupt Identification / FIFO Control Register (`0x08`)
    pub iir_fcr: VolatileRegister<u32>,
    /// Line Control Register (`0x0C`)
    pub lcr: VolatileRegister<u32>,
    /// Modem Control Register (`0x10`)
    pub mcr: VolatileRegister<u32>,
    /// Line Status Register (`0x14`)
    pub lsr: VolatileRegister<u32>,
    /// Modem Status Register (`0x18`)
    pub msr: VolatileRegister<u32>,
    /// Scratchpad Register (`0x1C`)
    pub sch: VolatileRegister<u32>,
}

impl Default for T113UartRegisterBlock {
    fn default() -> Self {
        Self {
            rbr_thr_dll: VolatileRegister::new(0),
            ier_dlh: VolatileRegister::new(0),
            iir_fcr: VolatileRegister::new(0),
            lcr: VolatileRegister::new(0),
            mcr: VolatileRegister::new(0),
            lsr: VolatileRegister::new(0),
            msr: VolatileRegister::new(0),
            sch: VolatileRegister::new(0),
        }
    }
}

/// Allwinner T113-S3 Hardware Watchdog Register Block (`0x0205_00B0`).
#[repr(C)]
pub struct T113WatchdogBlock {
    /// Watchdog Interrupt Enable Register (`0x00`, `WDOG_IRQ_EN_REG`)
    pub irq_en: VolatileRegister<u32>,
    /// Watchdog Interrupt Status Register (`0x04`, `WDOG_IRQ_STA_REG`)
    pub irq_sta: VolatileRegister<u32>,
    /// Watchdog Control Register (`0x08`, `WDOG_CTRL_REG` with restart key `0x0A57`)
    pub ctrl: VolatileRegister<u32>,
    /// Watchdog Configuration Register (`0x0C`, `WDOG_CFG_REG`)
    pub cfg: VolatileRegister<u32>,
    /// Watchdog Mode Register (`0x10`, `WDOG_MODE_REG`)
    pub mode: VolatileRegister<u32>,
}

pub const T113_WATCHDOG_BASE: usize = 0x0205_00B0;

impl T113WatchdogBlock {
    /// Key for watchdog counter restart (`0x0A57`).
    pub const KEY_MAGIC: u16 = 0x0A57;
    /// Value to write to `WDOG_CTRL_REG` to kick the watchdog: `(0x0A57 << 1) | 0x01`.
    pub const CTRL_RESTART: u32 = ((Self::KEY_MAGIC as u32) << 1) | 0x01;
    /// 500 ms timeout code (`0x00` in interval field, bits [7:4]).
    pub const MODE_TIMEOUT_500MS: u32 = 0x00 << 4;
    /// Watchdog enable bit (Bit 0).
    pub const MODE_ENABLE: u32 = 1 << 0;
    /// Watchdog IRQ enable bit (Bit 0).
    pub const IRQ_ENABLE: u32 = 1 << 0;
}

impl Default for T113WatchdogBlock {
    fn default() -> Self {
        Self {
            irq_en: VolatileRegister::new(0),
            irq_sta: VolatileRegister::new(0),
            ctrl: VolatileRegister::new(0),
            cfg: VolatileRegister::new(0),
            mode: VolatileRegister::new(0),
        }
    }
}

static PERIPHERALS_TAKEN: AtomicBool = AtomicBool::new(false);

/// One-shot owned singleton of all Allwinner T113-S3 Host SoC MMIO peripherals.
pub struct Peripherals {
    pub gicd: MmioBlock<GicDistributorBlock, GICD_BASE>,
    pub gicc_core0: MmioBlock<GicCpuInterfaceBlock, GICC_BASE>,
    pub gicc_core1: MmioBlock<GicCpuInterfaceBlock, GICC_BASE>,
    pub uart1: MmioBlock<T113UartRegisterBlock, UART1_BASE>,
    pub uart5: MmioBlock<T113UartRegisterBlock, UART5_BASE>,
    pub watchdog: MmioBlock<T113WatchdogBlock, T113_WATCHDOG_BASE>,
    pub portd: MmioBlock<PortDRegisterBlock, PORTD_BASE>,
    pub tcon_lcd: MmioBlock<TconLcdRegisterBlock, TCON_LCD_BASE>,
    pub de2: MmioBlock<De2RegisterBlock, DE2_BASE>,
    pub ehci: MmioBlock<EhciOperationalRegisters, EHCI_OPERATIONAL_BASE>,
    pub ccu_apb2: MmioReg<u32, APB2_CLK_REG, ReadWrite>,
    pub ccu_smhc2_clk: MmioReg<u32, SMHC2_CLK_REG, ReadWrite>,
    pub ccu_smhc_bgr: MmioReg<u32, SMHC_BGR_REG, ReadWrite>,
    pub msgbox: HardwareMsgBox,
}

/// Core 0 (Non-RT Host / UI / Storage / DSP) disjoint peripheral partition.
pub struct Core0Peripherals {
    pub gicd: MmioBlock<GicDistributorBlock, GICD_BASE>,
    pub gicc: MmioBlock<GicCpuInterfaceBlock, GICC_BASE>,
    pub portd: MmioBlock<PortDRegisterBlock, PORTD_BASE>,
    pub tcon_lcd: MmioBlock<TconLcdRegisterBlock, TCON_LCD_BASE>,
    pub de2: MmioBlock<De2RegisterBlock, DE2_BASE>,
    pub ehci: MmioBlock<EhciOperationalRegisters, EHCI_OPERATIONAL_BASE>,
    pub ccu_apb2: MmioReg<u32, APB2_CLK_REG, ReadWrite>,
    pub ccu_smhc2_clk: MmioReg<u32, SMHC2_CLK_REG, ReadWrite>,
    pub ccu_smhc_bgr: MmioReg<u32, SMHC_BGR_REG, ReadWrite>,
    pub msgbox: HardwareMsgBox,
}

/// Core 1 (Hard-RT 4 kHz Motion / UART Links / Watchdog) disjoint peripheral partition.
pub struct Core1Peripherals {
    pub gicc: MmioBlock<GicCpuInterfaceBlock, GICC_BASE>,
    pub uart1: MmioBlock<T113UartRegisterBlock, UART1_BASE>,
    pub uart5: MmioBlock<T113UartRegisterBlock, UART5_BASE>,
    pub watchdog: MmioBlock<T113WatchdogBlock, T113_WATCHDOG_BASE>,
}

impl Peripherals {
    /// Atomically claims the T113-S3 peripheral singleton at most once per boot.
    ///
    /// Note: `GICC` (`0x0302_2000`) is banked per-CPU by the ARM GIC-400 hardware,
    /// so `gicc_core0` and `gicc_core1` refer to distinct hardware banks on Core 0
    /// and Core 1 respectively.
    pub fn take() -> Option<Self> {
        if PERIPHERALS_TAKEN
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return None;
        }
        // SAFETY: `PERIPHERALS_TAKEN` transitioned `false -> true` atomically, so
        // this constructor runs at most once per program execution; every base
        // address is compile-time verified non-null and aligned by `MmioBlock`/`MmioReg`.
        unsafe {
            Some(Self {
                gicd: MmioBlock::from_const_base(),
                gicc_core0: MmioBlock::from_const_base(),
                gicc_core1: MmioBlock::from_const_base(),
                uart1: MmioBlock::from_const_base(),
                uart5: MmioBlock::from_const_base(),
                watchdog: MmioBlock::from_const_base(),
                portd: MmioBlock::from_const_base(),
                tcon_lcd: MmioBlock::from_const_base(),
                de2: MmioBlock::from_const_base(),
                ehci: MmioBlock::from_const_base(),
                ccu_apb2: MmioReg::from_const_addr(),
                ccu_smhc2_clk: MmioReg::from_const_addr(),
                ccu_smhc_bgr: MmioReg::from_const_addr(),
                msgbox: HardwareMsgBox {
                    fifo_status: MmioReg::<u32, { MSGBOX_BASE + crate::dsp_msgbox::MSGBOX_FIFO_STATUS_OFFSET }, ReadOnly>::from_const_addr(),
                    msg_status: MmioReg::<u32, { MSGBOX_BASE + crate::dsp_msgbox::MSGBOX_MSG_STATUS_OFFSET }, ReadOnly>::from_const_addr(),
                    msg_reg: MmioReg::<u32, { MSGBOX_BASE + crate::dsp_msgbox::MSGBOX_MSG_REG_OFFSET }, ReadWrite>::from_const_addr(),
                },
            })
        }
    }

    /// Statically partitions peripherals into disjoint Core 0 and Core 1 sets for AMP boot.
    pub fn split_for_amp(self) -> (Core0Peripherals, Core1Peripherals) {
        (
            Core0Peripherals {
                gicd: self.gicd,
                gicc: self.gicc_core0,
                portd: self.portd,
                tcon_lcd: self.tcon_lcd,
                de2: self.de2,
                ehci: self.ehci,
                ccu_apb2: self.ccu_apb2,
                ccu_smhc2_clk: self.ccu_smhc2_clk,
                ccu_smhc_bgr: self.ccu_smhc_bgr,
                msgbox: self.msgbox,
            },
            Core1Peripherals {
                gicc: self.gicc_core1,
                uart1: self.uart1,
                uart5: self.uart5,
                watchdog: self.watchdog,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::Peripherals;

    #[test]
    fn contract_peripherals_take_is_one_shot_and_splits_disjoint_amp() {
        let p = Peripherals::take();
        assert!(p.is_some(), "first Peripherals::take() must succeed");
        assert!(
            Peripherals::take().is_none(),
            "second Peripherals::take() must return None"
        );
        if let Some(p) = p {
            let (c0, c1) = p.split_for_amp();
            assert_ne!(c0.gicd.base_addr(), c1.uart1.base_addr());
            assert_ne!(c1.uart1.base_addr(), c1.uart5.base_addr());
            assert_ne!(c0.portd.base_addr(), c0.de2.base_addr());
        }
    }
}
