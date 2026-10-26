#![no_std]
#![no_main]

extern crate alloc;

use core::alloc::{GlobalAlloc, Layout};
use core::sync::atomic::{AtomicUsize, Ordering};

use vectra_host::boot::boot_core1;
use vectra_host::executive::{Core1RealTimeExecutive, VectraHostExecutive};
use vectra_host::ipc::SharedTrajectoryQueue;
use vectra_host::interrupts::{
    IRQ_MSGBOX_HIFI4_DSP, IRQ_TCON_LCD_VBLANK, IRQ_UART1_TOOLHEAD, IRQ_UART5_MAINBOARD,
    PRIORITY_MSGBOX_HIFI4_DSP, PRIORITY_TCON_LCD_VBLANK, PRIORITY_UART1_TOOLHEAD,
    PRIORITY_UART5_MAINBOARD,
};
use vectra_host::mmu::init_mmu;
use vectra_host::registers::{GicCpuInterfaceBlock, GicDistributorBlock, T113UartRegisterBlock};

/// Lockless 64-byte cacheline-aligned SPSC trajectory queue shared across Core 0 and Core 1.
static mut SHARED_TRAJECTORY_QUEUE: SharedTrajectoryQueue = SharedTrajectoryQueue::new();

/// Fixed 512 KB static heap bump allocator for Vectra host bare-metal runtime.
struct BumpAllocator<const N: usize> {
    arena: core::cell::UnsafeCell<[u8; N]>,
    offset: AtomicUsize,
}

unsafe impl<const N: usize> Sync for BumpAllocator<N> {}

unsafe impl<const N: usize> GlobalAlloc for BumpAllocator<N> {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let align = layout.align();
        let size = layout.size();
        let mut cur = self.offset.load(Ordering::Relaxed);
        loop {
            let aligned = (cur + align - 1) & !(align - 1);
            let next = aligned + size;
            if next > N {
                return core::ptr::null_mut();
            }
            match self.offset.compare_exchange_weak(cur, next, Ordering::SeqCst, Ordering::Relaxed) {
                Ok(_) => {
                    let base = self.arena.get() as *mut u8;
                    return base.add(aligned);
                }
                Err(actual) => cur = actual,
            }
        }
    }

    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {}
}

#[global_allocator]
static ALLOCATOR: BumpAllocator<524288> = BumpAllocator {
    arena: core::cell::UnsafeCell::new([0u8; 524288]),
    offset: AtomicUsize::new(0),
};

#[cfg(not(test))]
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    loop {
        #[cfg(target_arch = "arm")]
        unsafe {
            core::arch::asm!("wfi");
        }
    }
}

/// 16 KB-aligned ARMv7 Short-Descriptor L1 Translation Tables for Core 0 and Core 1.
#[repr(align(16384))]
struct PageTable([u32; 4096]);

struct PageTableContainer {
    table: core::cell::UnsafeCell<PageTable>,
}

unsafe impl Sync for PageTableContainer {}

static L1_PAGE_TABLE_CORE0: PageTableContainer = PageTableContainer {
    table: core::cell::UnsafeCell::new(PageTable([0u32; 4096])),
};
static L1_PAGE_TABLE_CORE1: PageTableContainer = PageTableContainer {
    table: core::cell::UnsafeCell::new(PageTable([0u32; 4096])),
};

/// Initializes GIC-400 Interrupt Distributor for Allwinner T113-S3 real-time peripherals.
unsafe fn init_gic_distributor() {
    let gicd = GicDistributorBlock::gicd();
    // Disable distributor during configuration
    gicd.ctlr.write(0);

    // Set priority and route real-time IRQs to corresponding CPU interfaces
    let irqs = [
        (IRQ_UART1_TOOLHEAD, PRIORITY_UART1_TOOLHEAD, 0x02),     // Core 1 (Motion Real-Time)
        (IRQ_UART5_MAINBOARD, PRIORITY_UART5_MAINBOARD, 0x02),   // Core 1 (Motion Real-Time)
        (IRQ_MSGBOX_HIFI4_DSP, PRIORITY_MSGBOX_HIFI4_DSP, 0x01), // Core 0 (Slicer/Host App)
        (IRQ_TCON_LCD_VBLANK, PRIORITY_TCON_LCD_VBLANK, 0x01),   // Core 0 (Display Engine UI)
    ];

    for (irq, prio, target_cpu) in irqs {
        let reg_idx = (irq / 32) as usize;
        let bit_mask = 1 << (irq % 32);
        // Enable interrupt
        gicd.isenabler[reg_idx].write(bit_mask);
        // Set priority
        let prio_idx = (irq / 4) as usize;
        let shift = (irq % 4) * 8;
        let cur_prio = gicd.ipriorityr[prio_idx].read();
        gicd.ipriorityr[prio_idx].write((cur_prio & !(0xFF << shift)) | ((prio as u32) << shift));
        // Set target CPU
        let target_idx = (irq / 4) as usize;
        let cur_target = gicd.itargetsr[target_idx].read();
        gicd.itargetsr[target_idx].write((cur_target & !(0xFF << shift)) | ((target_cpu as u32) << shift));
    }

    // Enable distributor Group 0 forwarding
    gicd.ctlr.write(1);
}

/// Initializes GIC-400 CPU Interface on the current core.
unsafe fn init_gic_cpu_interface() {
    let gicc = GicCpuInterfaceBlock::gicc();
    // Unmask all priority levels
    gicc.pmr.write(0xFF);
    // Binary point register = 0 (all 8 priority bits compared)
    gicc.bpr.write(0);
    // Enable signaling of Group 0 interrupts
    gicc.ctlr.write(1);
}

/// Core 0 entry point branched to by `_start` bootstrap assembly in `boot.rs`.
#[no_mangle]
pub extern "C" fn rust_core0_entry() -> ! {
    // Reference ACTLR_SMP_BIT from boot module to ensure linker pulls vector table
    let _smp_bit = vectra_host::boot::ACTLR_SMP_BIT;

    // 1. Initialize ARMv7-A Short-Descriptor L1 Page Table & Carve-Out MMU
    unsafe {
        let pt0 = &mut (*L1_PAGE_TABLE_CORE0.table.get()).0;
        init_mmu(pt0);
        // 2. Configure GIC-400 Distributor & Core 0 CPU interface
        init_gic_distributor();
        init_gic_cpu_interface();
        // 3. Release Core 1 from reset and vector to rust_core1_entry
        boot_core1(rust_core1_entry);
    }

    // 4. Instantiate Dual-Core AMP VectraHostExecutive
    let mut host_executive = VectraHostExecutive::new();

    // 5. Core 0 Application & UI loop
    loop {
        // Each IRQ wake advances the thermal safety observer by one 1 ms housekeeping tick.
        let _ = host_executive.core0.step_thermal_safety_observer(0, 0.001);
        #[cfg(target_arch = "arm")]
        unsafe {
            core::arch::asm!("wfi");
        }
    }
}

/// Core 1 entry point branched to by `boot_core1` cold-boot handshake in `boot.rs`.
#[no_mangle]
pub extern "C" fn rust_core1_entry() -> ! {
    // 1. Initialize MMU for Core 1
    unsafe {
        let pt1 = &mut (*L1_PAGE_TABLE_CORE1.table.get()).0;
        init_mmu(pt1);
        // 2. Enable GIC-400 CPU Interface for Core 1
        init_gic_cpu_interface();
    }

    // 3. Initialize Core 1 Motion Executive & Hardware UARTs
    let mut core1 = Core1RealTimeExecutive::new();
    let uart1 = unsafe { T113UartRegisterBlock::uart1() };
    let uart5 = unsafe { T113UartRegisterBlock::uart5() };

    // 4. Core 1 Hard Real-Time 4 kHz Kinodynamic Control Loop
    loop {
        // Ingest incoming UART1 toolhead telemetry frames
        unsafe {
            if (uart1.lsr.read() & 0x01) != 0 {
                let rx_byte = (uart1.rbr_thr_dll.read() & 0xFF) as u8;
                // Dispatch byte to telemetry decoder
                let _ = rx_byte;
            }

            // Step 4 kHz kinodynamics (250 us cycle)
            let queue = &mut *core::ptr::addr_of_mut!(SHARED_TRAJECTORY_QUEUE);
            let (_motor_cmd, uart5_frame) = core1.step_4khz_tick(queue);

            // Transmit 5-byte delta-step actuation frame to Mainboard over UART5 TX FIFO
            for &byte in &uart5_frame {
                while (uart5.lsr.read() & 0x20) == 0 {
                    core::hint::spin_loop();
                }
                uart5.rbr_thr_dll.write(byte as u32);
            }
        }

        #[cfg(target_arch = "arm")]
        unsafe {
            core::arch::asm!("wfi");
        }
    }
}

/// Entry point when compiling or checking for non-ARM host architectures.
#[cfg(not(target_arch = "arm"))]
#[no_mangle]
pub extern "C" fn _start() -> ! {
    rust_core0_entry();
}
