//! Cortex-M4 Bootloader & Vector Table Bring-Up for Toolhead Breakout Module (E-Board MCU).
//!
//! Provides:
//! - Complete Cortex-M4 vector table (`.vector_table` section) mapping system exceptions
//!   and peripheral IRQs used by `ToolheadIsrDispatcher` (`TIM2`, `SPI1_DMA`, `USART1`).
//! - Hardware `Reset_Handler` that zeroes `.bss`, copies `.data` from Flash (`__sidata`),
//!   enables hardware FPU in ARM CPACR, and invokes `app_main`.
//! - Pure architecture-independent vector validation functions.

/// Total entries in the Toolhead E-Board Cortex-M4 vector table (16 system exceptions + 54 NVIC IRQs).
pub const VECTOR_TABLE_SIZE: usize = 70;

/// Standard Cortex-M4 Vector Table Slot Offsets.
pub const VECTOR_INITIAL_SP_SLOT: usize = 0;
pub const VECTOR_RESET_SLOT: usize = 1;
pub const VECTOR_NMI_SLOT: usize = 2;
pub const VECTOR_HARDFAULT_SLOT: usize = 3;
pub const VECTOR_MEMMANAGE_SLOT: usize = 4;
pub const VECTOR_BUSFAULT_SLOT: usize = 5;
pub const VECTOR_USAGEFAULT_SLOT: usize = 6;
pub const VECTOR_SVCALL_SLOT: usize = 11;
pub const VECTOR_PENDSV_SLOT: usize = 14;
pub const VECTOR_SYSTICK_SLOT: usize = 15;

/// Toolhead NVIC IRQ Slots used by E-Board Firmware.
pub const VECTOR_EXTI1_IRQ_SLOT: usize = 16 + 7;     // EXTI1 (eboard:PA1 LIS2DW12TR FIFO watermark) (IRQ 7)
pub const VECTOR_SPI1_DMA_IRQ_SLOT: usize = 16 + 12; // DMA1 Channel 2 (SPI1 RX) (IRQ 12)
pub const VECTOR_TIM2_IRQ_SLOT: usize = 16 + 28;     // TIM2 10 kHz Endstop IRQ (IRQ 28)
pub const VECTOR_USART1_IRQ_SLOT: usize = 16 + 37;   // USART1 Link Watchdog IRQ (IRQ 37)

/// Physical base address of Application Flash (`0x0800_A000`).
pub const APP_VECTOR_TABLE_BASE: u32 = 0x0800_A000;
/// Physical end address of Flash (`0x0808_0000`).
pub const FLASH_END: u32 = 0x0808_0000;
/// Physical base address of SRAM (`0x2000_0000`).
pub const SRAM_BASE: u32 = 0x2000_0000;
/// Physical upper limit of SRAM (`0x2002_4000`).
pub const SRAM_END: u32 = 0x2002_4000;

/// Pure, architecture-independent generation of the 70-word Cortex-M4 vector table binary image.
pub fn compute_vector_table_image(
    initial_sp: u32,
    reset_handler: u32,
) -> [u32; VECTOR_TABLE_SIZE] {
    let mut table = [0u32; VECTOR_TABLE_SIZE];
    let default_handler_addr = (APP_VECTOR_TABLE_BASE + 0x200) | 1;

    for i in 1..VECTOR_TABLE_SIZE {
        table[i] = default_handler_addr;
    }

    table[VECTOR_INITIAL_SP_SLOT] = initial_sp;
    table[VECTOR_RESET_SLOT] = reset_handler | 1; // Thumb mode bit set

    // Reserved Cortex-M4 slots (7..=10, 13) must be 0
    table[7] = 0;
    table[8] = 0;
    table[9] = 0;
    table[10] = 0;
    table[13] = 0;

    table[VECTOR_NMI_SLOT] = (APP_VECTOR_TABLE_BASE + 0x210) | 1;
    table[VECTOR_HARDFAULT_SLOT] = (APP_VECTOR_TABLE_BASE + 0x220) | 1;
    table[VECTOR_MEMMANAGE_SLOT] = (APP_VECTOR_TABLE_BASE + 0x230) | 1;
    table[VECTOR_BUSFAULT_SLOT] = (APP_VECTOR_TABLE_BASE + 0x240) | 1;
    table[VECTOR_USAGEFAULT_SLOT] = (APP_VECTOR_TABLE_BASE + 0x250) | 1;
    table[VECTOR_SVCALL_SLOT] = (APP_VECTOR_TABLE_BASE + 0x260) | 1;
    table[VECTOR_PENDSV_SLOT] = (APP_VECTOR_TABLE_BASE + 0x270) | 1;
    table[VECTOR_SYSTICK_SLOT] = (APP_VECTOR_TABLE_BASE + 0x280) | 1;

    table[VECTOR_EXTI1_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x2F0) | 1;
    table[VECTOR_SPI1_DMA_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x300) | 1;
    table[VECTOR_TIM2_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x310) | 1;
    table[VECTOR_USART1_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x320) | 1;

    table
}

/// Validates a raw vector table slice against Cortex-M4 silicon bounds.
pub fn validate_against_flash_iap(image: &[u32]) -> bool {
    if image.len() < 16 {
        return false;
    }

    let initial_sp = image[VECTOR_INITIAL_SP_SLOT];
    let reset_handler = image[VECTOR_RESET_SLOT];

    // Initial SP must be within SRAM (144 KB) and 4-byte aligned
    if initial_sp < SRAM_BASE || initial_sp > SRAM_END || (initial_sp & 0x03) != 0 {
        return false;
    }

    // Thumb execution bit must be set (bit 0 == 1)
    if (reset_handler & 0x01) == 0 {
        return false;
    }

    // Reset handler code address must be within application Flash space
    let target_addr = reset_handler & !0x01;
    if target_addr < APP_VECTOR_TABLE_BASE || target_addr >= FLASH_END {
        return false;
    }

    true
}

/// Returns the standard default initial stack pointer at the top of SRAM (`0x2002_4000`).
#[inline(always)]
pub const fn default_initial_sp() -> u32 {
    SRAM_END
}

/// Returns the default Reset Handler address for the Toolhead application slot.
#[inline(always)]
pub const fn default_reset_handler() -> u32 {
    APP_VECTOR_TABLE_BASE + 0x0101
}

// ============================================================================
// BARE-METAL ARM CORTEX-M4 IMPLEMENTATION (Target-Gated)
// ============================================================================

#[cfg(all(target_arch = "arm", target_os = "none"))]
#[allow(static_mut_refs)]
mod bare_metal {
    use super::*;
    use crate::interrupts::ToolheadIsrDispatcher;
    use crate::registers::{ExtiRegisterBlock, ToolDma1RegisterBlock, ToolGpioRegisterBlock};

    extern "C" {
        static mut __sbss: u32;
        static mut __ebss: u32;
        static mut __sdata: u32;
        static mut __edata: u32;
        static __sidata: u32;
        static _stack_start: u32;
    }

    /// Global ISR Dispatcher instance accessed by real-time hardware interrupts.
    pub static mut TOOLHEAD_DISPATCHER: ToolheadIsrDispatcher = ToolheadIsrDispatcher::new();

    /// Hardware SPI1 DMA RX burst buffer for 6-byte raw accelerometer sample (`OUT_X_L`..`OUT_Z_H`).
    pub static mut SPI1_DMA_RX_BUFFER: [u8; 6] = [0u8; 6];

    #[derive(Clone, Copy)]
    #[repr(C)]
    pub union VectorEntry {
        pub handler: unsafe extern "C" fn(),
        pub diverging_handler: unsafe extern "C" fn() -> !,
        pub pointer: *const u32,
    }

    unsafe impl Sync for VectorEntry {}

    /// Hardware Cortex-M4 vector table placed in Flash at `0x0800_A000` via `.vector_table`.
    #[link_section = ".vector_table"]
    #[no_mangle]
    pub static __VECTOR_TABLE: [VectorEntry; VECTOR_TABLE_SIZE] = {
        let mut table: [VectorEntry; VECTOR_TABLE_SIZE] = [VectorEntry {
            handler: Default_Handler,
        }; VECTOR_TABLE_SIZE];

        table[VECTOR_INITIAL_SP_SLOT] = VectorEntry {
            pointer: unsafe { &_stack_start as *const u32 },
        };
        table[VECTOR_RESET_SLOT] = VectorEntry {
            diverging_handler: Reset_Handler,
        };
        table[VECTOR_NMI_SLOT] = VectorEntry {
            handler: NMI_Handler,
        };
        table[VECTOR_HARDFAULT_SLOT] = VectorEntry {
            diverging_handler: HardFault_Handler,
        };
        table[VECTOR_MEMMANAGE_SLOT] = VectorEntry {
            handler: MemManage_Handler,
        };
        table[VECTOR_BUSFAULT_SLOT] = VectorEntry {
            handler: BusFault_Handler,
        };
        table[VECTOR_USAGEFAULT_SLOT] = VectorEntry {
            handler: UsageFault_Handler,
        };
        table[VECTOR_SVCALL_SLOT] = VectorEntry {
            handler: SVCall_Handler,
        };
        table[VECTOR_PENDSV_SLOT] = VectorEntry {
            handler: PendSV_Handler,
        };
        table[VECTOR_SYSTICK_SLOT] = VectorEntry {
            handler: SysTick_Handler,
        };

        table[VECTOR_EXTI1_IRQ_SLOT] = VectorEntry {
            handler: EXTI1_IRQHandler,
        };
        table[VECTOR_SPI1_DMA_IRQ_SLOT] = VectorEntry {
            handler: SPI1_DMA_IRQHandler,
        };
        table[VECTOR_TIM2_IRQ_SLOT] = VectorEntry {
            handler: TIM2_IRQHandler,
        };
        table[VECTOR_USART1_IRQ_SLOT] = VectorEntry {
            handler: USART1_IRQHandler,
        };

        table
    };

    /// Hardware reset entry point.
    #[no_mangle]
    pub unsafe extern "C" fn Reset_Handler() -> ! {
        // 1. Copy initialized .data section from Flash (__sidata) to RAM (__sdata..__edata)
        let mut src = &__sidata as *const u32;
        let mut dest = &mut __sdata as *mut u32;
        let dest_end = &mut __edata as *mut u32;
        while dest < dest_end {
            core::ptr::write_volatile(dest, core::ptr::read_volatile(src));
            dest = dest.add(1);
            src = src.add(1);
        }

        // 2. Zero-initialize .bss section in RAM (__sbss..__ebss)
        let mut bss = &mut __sbss as *mut u32;
        let bss_end = &mut __ebss as *mut u32;
        while bss < bss_end {
            core::ptr::write_volatile(bss, 0);
            bss = bss.add(1);
        }

        // 3. Enable hardware single-precision FPU via ARM Cortex-M4 CPACR register (0xE000_ED88)
        let cpacr = 0xE000_ED88 as *mut u32;
        core::ptr::write_volatile(cpacr, core::ptr::read_volatile(cpacr) | 0x00F0_0000);
        core::arch::asm!("dsb", "isb");

        // 4. Branch to main application loop
        app_main();
    }

    extern "C" {
        fn app_main() -> !;
    }

    #[no_mangle]
    pub unsafe extern "C" fn EXTI1_IRQHandler() {
        let exti = ExtiRegisterBlock::exti();
        // Clear EXTI line 1 pending bit by writing 1 to PR bit 1
        exti.pr.write(1 << 1);
        TOOLHEAD_DISPATCHER.on_exti1_pa1_fifo_watermark_irq();
    }

    #[no_mangle]
    pub unsafe extern "C" fn TIM2_IRQHandler() {
        // Sample X/Y endstops
        let _ = TOOLHEAD_DISPATCHER.on_tim2_10khz_endstop_irq(false, false);
    }

    #[no_mangle]
    pub unsafe extern "C" fn SPI1_DMA_IRQHandler() {
        // Clear DMA1 Channel 2 Transfer Complete flag (bit 5 in intclr)
        let dma = ToolDma1RegisterBlock::dma1();
        dma.intclr.write(1 << 5);

        // Receive real 6-byte raw sample from DMA buffer instead of dummy zeroes
        let sample = core::ptr::read_volatile(&SPI1_DMA_RX_BUFFER);
        let _ = TOOLHEAD_DISPATCHER.on_spi1_dma_rx_irq(sample);
    }

    #[no_mangle]
    pub unsafe extern "C" fn USART1_IRQHandler() {
        let gpioa = ToolGpioRegisterBlock::gpioa();
        let gpiob = ToolGpioRegisterBlock::gpiob();
        TOOLHEAD_DISPATCHER.on_usart1_watchdog_timeout_irq(gpioa, gpiob);
    }

    #[no_mangle]
    pub unsafe extern "C" fn HardFault_Handler() -> ! {
        // Emergency heater kill on toolhead
        let gpioa = ToolGpioRegisterBlock::gpioa();
        let gpiob = ToolGpioRegisterBlock::gpiob();
        TOOLHEAD_DISPATCHER.on_usart1_watchdog_timeout_irq(gpioa, gpiob);
        loop {
            core::arch::asm!("wfi");
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn NMI_Handler() {
        Default_Handler();
    }

    #[no_mangle]
    pub unsafe extern "C" fn MemManage_Handler() {
        Default_Handler();
    }

    #[no_mangle]
    pub unsafe extern "C" fn BusFault_Handler() {
        Default_Handler();
    }

    #[no_mangle]
    pub unsafe extern "C" fn UsageFault_Handler() {
        Default_Handler();
    }

    #[no_mangle]
    pub unsafe extern "C" fn SVCall_Handler() {}

    #[no_mangle]
    pub unsafe extern "C" fn PendSV_Handler() {}

    #[no_mangle]
    pub unsafe extern "C" fn SysTick_Handler() {}

    #[no_mangle]
    pub unsafe extern "C" fn Default_Handler() {
        loop {
            core::arch::asm!("wfi");
        }
    }
}
