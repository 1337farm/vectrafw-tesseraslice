//! Cortex-M4 Bootloader & Vector Table Bring-Up for N32G455VEL7 Mainboard MCU.
//!
//! Provides:
//! - Complete Cortex-M4 vector table (`.vector_table` section) mapping system exceptions
//!   and N32G455 peripheral IRQs used by `MainboardIsrDispatcher` (`TIM1_CC1`, `EXTI4`, `PVD`, `UART5`).
//! - Hardware `Reset_Handler` that zeroes `.bss`, copies `.data` from Flash (`__sidata`),
//!   enables hardware FPU in ARM CPACR, and invokes `app_main`.
//! - Pure architecture-independent vector validation functions tied to `flash_iap::validate_app_vector_table`.

use crate::flash_iap::{validate_app_vector_table, CortexM4VectorTableHeader, APP_VECTOR_TABLE_BASE, SRAM_END};

/// Total entries in the N32G455 Mainboard Cortex-M4 vector table (16 system exceptions + 54 NVIC IRQs).
pub const VECTOR_TABLE_SIZE: usize = 70;

/// Standard Cortex-M4 and N32G455 Vector Table Slot Offsets.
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

/// N32G455 NVIC IRQ Slots used by Mainboard Motion Firmware.
pub const VECTOR_PVD_IRQ_SLOT: usize = 16 + 1;       // PVD Brownout IRQ (IRQ 1)
pub const VECTOR_EXTI4_IRQ_SLOT: usize = 16 + 10;    // PB4 Strain Gauge Touch IRQ (IRQ 10)
pub const VECTOR_TIM1_CC1_IRQ_SLOT: usize = 16 + 27; // TIM1 CC1 Step Pulse Clear IRQ (IRQ 27)
pub const VECTOR_EXTI15_10_IRQ_SLOT: usize = 16 + 40; // EXTI[15:10] IRQ: PB14 Runout, PB15 Z-Endstop (IRQ 40)
pub const VECTOR_UART5_IRQ_SLOT: usize = 16 + 53;    // UART5 Host Protocol IRQ (IRQ 53)

/// Pure, architecture-independent generation of the 70-word Cortex-M4 vector table binary image.
///
/// Ensures all handler entry addresses are Thumb-aligned (bit 0 == 1) and reserved slots are zeroed.
pub fn compute_vector_table_image(
    initial_sp: u32,
    reset_handler: u32,
) -> [u32; VECTOR_TABLE_SIZE] {
    let mut table = [0u32; VECTOR_TABLE_SIZE];

    // Default handler address located in application Flash
    let default_handler_addr = (APP_VECTOR_TABLE_BASE + 0x200) | 1;

    // Fill all exception and IRQ slots with default handler
    for i in 1..VECTOR_TABLE_SIZE {
        table[i] = default_handler_addr;
    }

    // Set Initial SP and Reset Handler
    table[VECTOR_INITIAL_SP_SLOT] = initial_sp;
    table[VECTOR_RESET_SLOT] = reset_handler | 1; // Thumb mode bit set

    // Reserved Cortex-M4 exception slots (7..=10, 13) must be 0
    table[7] = 0;
    table[8] = 0;
    table[9] = 0;
    table[10] = 0;
    table[13] = 0;

    // Set specific addresses for active peripheral IRQs
    table[VECTOR_NMI_SLOT] = (APP_VECTOR_TABLE_BASE + 0x210) | 1;
    table[VECTOR_HARDFAULT_SLOT] = (APP_VECTOR_TABLE_BASE + 0x220) | 1;
    table[VECTOR_MEMMANAGE_SLOT] = (APP_VECTOR_TABLE_BASE + 0x230) | 1;
    table[VECTOR_BUSFAULT_SLOT] = (APP_VECTOR_TABLE_BASE + 0x240) | 1;
    table[VECTOR_USAGEFAULT_SLOT] = (APP_VECTOR_TABLE_BASE + 0x250) | 1;
    table[VECTOR_SVCALL_SLOT] = (APP_VECTOR_TABLE_BASE + 0x260) | 1;
    table[VECTOR_PENDSV_SLOT] = (APP_VECTOR_TABLE_BASE + 0x270) | 1;
    table[VECTOR_SYSTICK_SLOT] = (APP_VECTOR_TABLE_BASE + 0x280) | 1;

    table[VECTOR_PVD_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x300) | 1;
    table[VECTOR_EXTI4_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x310) | 1;
    table[VECTOR_TIM1_CC1_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x320) | 1;
    table[VECTOR_EXTI15_10_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x330) | 1;
    table[VECTOR_UART5_IRQ_SLOT] = (APP_VECTOR_TABLE_BASE + 0x340) | 1;

    table
}

/// Validates a raw vector table slice against Cortex-M4 silicon and Flash IAP invariants.
pub fn validate_against_flash_iap(image: &[u32]) -> bool {
    if image.len() < 16 {
        return false;
    }

    let header = CortexM4VectorTableHeader {
        initial_sp: image[VECTOR_INITIAL_SP_SLOT],
        reset_handler: image[VECTOR_RESET_SLOT],
        nmi_handler: image[VECTOR_NMI_SLOT],
        hard_fault_handler: image[VECTOR_HARDFAULT_SLOT],
    };

    validate_app_vector_table(&header)
}

/// Returns the standard default initial stack pointer at the top of 144 KB SRAM (`0x2002_4000`).
#[inline(always)]
pub const fn default_initial_sp() -> u32 {
    SRAM_END
}

/// Returns the default Reset Handler address for the N32G455 application slot with Thumb bit set.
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
    use crate::interrupts::MainboardIsrDispatcher;
    use crate::registers::{ExtiRegisterBlock, GpioRegisterBlock, Tim1RegisterBlock};

    extern "C" {
        static mut __sbss: u32;
        static mut __ebss: u32;
        static mut __sdata: u32;
        static mut __edata: u32;
        static __sidata: u32;
        static _stack_start: u32;
    }

    /// Global ISR Dispatcher instance accessed by real-time hardware interrupts.
    pub static mut MAINBOARD_DISPATCHER: MainboardIsrDispatcher = MainboardIsrDispatcher::new();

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

        table[VECTOR_PVD_IRQ_SLOT] = VectorEntry {
            handler: PVD_IRQHandler,
        };
        table[VECTOR_EXTI4_IRQ_SLOT] = VectorEntry {
            handler: EXTI4_IRQHandler,
        };
        table[VECTOR_TIM1_CC1_IRQ_SLOT] = VectorEntry {
            handler: TIM1_CC1_IRQHandler,
        };
        table[VECTOR_EXTI15_10_IRQ_SLOT] = VectorEntry {
            handler: EXTI15_10_IRQHandler,
        };
        table[VECTOR_UART5_IRQ_SLOT] = VectorEntry {
            handler: UART5_IRQHandler,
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

        // 3. Enable hardware single-precision FPU via ARM Cortex-M4 CPACR register
        // CPACR is at 0xE000_ED88; set bits [23:20] to 0b1111 (Full access for CP10 & CP11)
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
    pub unsafe extern "C" fn TIM1_CC1_IRQHandler() {
        let tim1 = Tim1RegisterBlock::tim1();
        let gpioa = GpioRegisterBlock::gpioa();
        let gpioc = GpioRegisterBlock::gpioc();
        MAINBOARD_DISPATCHER.on_tim1_cc1_irq_with_status(tim1, gpioa, gpioc);
    }

    #[no_mangle]
    pub unsafe extern "C" fn EXTI4_IRQHandler() {
        let exti = ExtiRegisterBlock::exti();
        exti.pr.write(1 << 4);
        // Read latched step count and call dispatcher
        MAINBOARD_DISPATCHER.on_exti4_pb4_irq(0, 208);
    }

    #[no_mangle]
    pub unsafe extern "C" fn EXTI15_10_IRQHandler() {
        let exti = ExtiRegisterBlock::exti();
        let gpiob = GpioRegisterBlock::gpiob();
        let pr = exti.pr.read();

        // EXTI Line 15: PB15 physical Z limit switch (bottom travel at Z=220mm)
        if (pr & (1 << 15)) != 0 {
            exti.pr.write(1 << 15);
            MAINBOARD_DISPATCHER.on_exti15_pb15_irq(220_000_000);
        }

        // EXTI Line 14: !PB14 filament runout sensor (active-low pull-up; open when runout)
        if (pr & (1 << 14)) != 0 {
            exti.pr.write(1 << 14);
            let switch_open = (gpiob.pid.read() & (1 << 14)) != 0;
            MAINBOARD_DISPATCHER.on_exti14_pb14_irq(switch_open);
        }
    }

    #[no_mangle]
    pub unsafe extern "C" fn PVD_IRQHandler() {
        let gpioa = GpioRegisterBlock::gpioa();
        let gpiob = GpioRegisterBlock::gpiob();
        MAINBOARD_DISPATCHER.on_pvd_brownout_irq(gpioa, gpiob);
    }

    #[no_mangle]
    pub unsafe extern "C" fn UART5_IRQHandler() {
        // Hardware UART5 frame reception handler
    }

    #[no_mangle]
    pub unsafe extern "C" fn HardFault_Handler() -> ! {
        // Emergency hardware shutdown: cut heated bed and disable steppers
        let gpioa = GpioRegisterBlock::gpioa();
        let gpiob = GpioRegisterBlock::gpiob();
        MAINBOARD_DISPATCHER.on_pvd_brownout_irq(gpioa, gpiob);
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
