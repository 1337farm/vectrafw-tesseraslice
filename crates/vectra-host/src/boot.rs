//! Allwinner T113-S3 Dual-Core ARM Cortex-A7 Assembly Bootstrap & AMP Cold Boot (`boot.rs`).
//!
//! Enforces hardware Snoop Control Unit (SCU) cache coherency across Core 0 and Core 1
//! by asserting `ACTLR.SMP` (Bit 6) on both cores prior to MMU activation, enables
//! hardware VFPv4/NEON SIMD (`CPACR` bits 20–23, `FPEXC.EN` bit 30), and implements the
//! hardware Core 1 cold-boot handshake via `C1_SOFT_ENTRY` (`0x0700_05C8`) and `CPUX_CFG` (`0x0901_0000`).

use core::ptr::{read_volatile, write_volatile};
use vectra_core::hardware_map::t113_s3::{C1_SOFT_ENTRY_REG, CPUX_CFG_RST_CTRL_REG};

/// Auxiliary Control Register (`ACTLR`) Bit 6: Enables Snoop Control Unit (SCU)
/// L1/L2 hardware cache coherency across Cortex-A7 Core 0 and Core 1.
pub const ACTLR_SMP_BIT: u32 = 1 << 6;
/// Coprocessor Access Control Register (`CPACR`) bits 20–23: Full access to CP10 & CP11 (NEON/VFPv4).
pub const CPACR_NEON_VFP_ENABLE: u32 = 0xF << 20;
/// Floating-Point Exception Control Register (`FPEXC`) Bit 30: Global VFPv4/NEON enable.
pub const FPEXC_EN_BIT: u32 = 1 << 30;

/// Wakes Cortex-A7 Core 1 from hardware reset and vectors it to `entry_fn`.
///
/// 1. Writes `entry_fn` physical address to `C1_SOFT_ENTRY_REG` (`0x0700_05C8`).
/// 2. Executes a Data Synchronization Barrier (`dsb sy`).
/// 3. Asserts and then deasserts Core 1 reset (Bit 1) in `CPUX_CFG` (`0x0901_0000`).
/// 4. Signals Core 1 via `dsb sy` + `sev`.
///
/// # Safety
/// Writes directly to Allwinner T113-S3 CPU configuration registers.
pub unsafe fn boot_core1(entry_fn: unsafe extern "C" fn() -> !) {
    let c1_soft_entry = C1_SOFT_ENTRY_REG as *mut u32;
    let cpu_rst_ctrl = CPUX_CFG_RST_CTRL_REG as *mut u32;

    write_volatile(c1_soft_entry, entry_fn as usize as u32);
    memory_barrier_dsb();

    let rst = read_volatile(cpu_rst_ctrl);
    write_volatile(cpu_rst_ctrl, rst & !(1 << 1));
    write_volatile(cpu_rst_ctrl, rst | (1 << 1));
    memory_barrier_dsb_sev();
}

#[inline(always)]
pub fn memory_barrier_dsb() {
    #[cfg(any(target_arch = "arm", target_arch = "aarch64"))]
    unsafe {
        core::arch::asm!("dsb sy", options(nostack, preserves_flags));
    }
    #[cfg(not(any(target_arch = "arm", target_arch = "aarch64")))]
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
}

#[inline(always)]
pub fn memory_barrier_dmb() {
    #[cfg(any(target_arch = "arm", target_arch = "aarch64"))]
    unsafe {
        core::arch::asm!("dmb sy", options(nostack, preserves_flags));
    }
    #[cfg(not(any(target_arch = "arm", target_arch = "aarch64")))]
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
}

#[inline(always)]
pub fn memory_barrier_dsb_sev() {
    #[cfg(any(target_arch = "arm", target_arch = "aarch64"))]
    unsafe {
        core::arch::asm!("dsb sy", "sev", options(nostack, preserves_flags));
    }
    #[cfg(not(any(target_arch = "arm", target_arch = "aarch64")))]
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
}

#[cfg(target_arch = "arm")]
pub mod armv7a_vectors {
    use core::arch::global_asm;

    global_asm!(
        ".section .vectors, \"ax\"",
        ".global _vectors",
        "_vectors:",
        "b _start",       // 0x00: Reset
        "b _hang",        // 0x04: Undefined Instruction
        "b _svc_handler", // 0x08: Supervisor Call (SVC)
        "b _hang",        // 0x0C: Prefetch Abort
        "b _hang",        // 0x10: Data Abort
        "b _hang",        // 0x14: Hyp Trap
        "b _irq_entry",   // 0x18: Hardware IRQ
        "b _hang",        // 0x1C: Fast Interrupt (FIQ)
        ".section .text.boot, \"ax\"",
        ".global _start",
        "_start:",
        "cpsid if",
        "mrc p15, 0, r0, c0, c0, 5",
        "ands r0, r0, #0x03",
        "cmp r0, #0",
        "bne _core1_boot",
        "cps #0x12",
        "ldr sp, =__core0_irq_stack_top",
        "cps #0x13",
        "ldr sp, =__core0_stack_top",
        "ldr r0, =_vectors",
        "mcr p15, 0, r0, c12, c0, 0",
        "mrc p15, 0, r0, c1, c0, 1",
        "orr r0, r0, #(1 << 6)",
        "mcr p15, 0, r0, c1, c0, 1",
        "isb",
        "ldr r0, =__bss_start",
        "ldr r1, =__bss_end",
        "mov r2, #0",
        "1:",
        "cmp r0, r1",
        "bge 2f",
        "str r2, [r0], #4",
        "b 1b",
        "2:",
        "mrc p15, 0, r0, c1, c0, 2",
        "orr r0, r0, #(0xF << 20)",
        "mcr p15, 0, r0, c1, c0, 2",
        "isb",
        "mov r0, #(1 << 30)",
        "vmsr fpexc, r0",
        "bl rust_core0_entry",
        "b _hang",
        "_core1_boot:",
        "cps #0x12",
        "ldr sp, =__core1_irq_stack_top",
        "cps #0x13",
        "ldr sp, =__core1_stack_top",
        "ldr r0, =_vectors",
        "mcr p15, 0, r0, c12, c0, 0",
        "mrc p15, 0, r0, c1, c0, 1",
        "orr r0, r0, #(1 << 6)",
        "mcr p15, 0, r0, c1, c0, 1",
        "isb",
        "mrc p15, 0, r0, c1, c0, 2",
        "orr r0, r0, #(0xF << 20)",
        "mcr p15, 0, r0, c1, c0, 2",
        "isb",
        "mov r0, #(1 << 30)",
        "vmsr fpexc, r0",
        "bl rust_core1_entry",
        "_hang:",
        "wfi",
        "b _hang",
        "_svc_handler:",
        "movs pc, lr",
        "_irq_entry:",
        "sub lr, lr, #4",
        "push {{r0, r1, r2, r3, r12, lr}}",
        "ldr r0, =0x0302200C", // GICC_IAR (0x0302_200C): Acknowledge interrupt
        "ldr r1, [r0]",        // Read Interrupt ID
        "ldr r2, =1023",       // Spurious IRQ check (0x3FF = 1023)
        "cmp r1, r2",
        "beq 1f",
        "push {{r1}}",
        "mov r0, r1",
        "bl rust_gic_irq_dispatch",
        "pop {{r1}}",
        "ldr r0, =0x03022010", // GICC_EOIR (0x0302_2010): End of interrupt
        "str r1, [r0]",        // Write acknowledge word to complete interrupt
        "1:",
        "pop {{r0, r1, r2, r3, r12, lr}}",
        "movs pc, lr",
    );
}
