#![no_std]
#![no_main]

extern crate alloc;

use core::alloc::{GlobalAlloc, Layout};
use core::sync::atomic::{AtomicUsize, Ordering};

use vectra_mcu_main::protocol_executive::MainboardMcuExecutive;
use vectra_mcu_main::registers::{
    Adc1RegisterBlock, GpioRegisterBlock, IwdgRegisterBlock, Tim1RegisterBlock,
};
use vectra_mcu_main::thermal_fans::MainboardThermalFanController;
use vectra_mcu_main::watchdog_brownout::{IwdgSafetyManager, PvdBrownoutDetector};

/// Fixed 32 KB static heap bump allocator.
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
static ALLOCATOR: BumpAllocator<32768> = BumpAllocator {
    arena: core::cell::UnsafeCell::new([0u8; 32768]),
    offset: AtomicUsize::new(0),
};

/// Hardware safety panic handler: immediately kills heated bed and steppers, then halts.
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    // 1. FIRST kill heated bed (PB9 low) and pull stepper enables HIGH (active-low steppers disabled)
    unsafe {
        let gpioa = GpioRegisterBlock::gpioa();
        let gpiob = GpioRegisterBlock::gpiob();
        gpioa.pbsc.write(PvdBrownoutDetector::GPIOA_DISABLE_STEPPERS_MASK);
        gpiob.pbsc.write(PvdBrownoutDetector::GPIOB_DISABLE_Z_CUT_BED_MASK);
    }

    // 2. Safe low-power infinite spin
    loop {
        unsafe {
            core::arch::asm!("wfi");
        }
    }
}

/// Bare-metal application entry point branched to by `Reset_Handler` in `boot.rs`.
#[no_mangle]
pub extern "C" fn app_main() -> ! {
    // Reference boot module symbol to guarantee the linker includes the vector table
    let _table_size = vectra_mcu_main::boot::VECTOR_TABLE_SIZE;

    // 1. Initialize hardware IWDG watchdog (20 ms safety timeout)
    let mut iwdg = IwdgSafetyManager::new();
    let iwdg_block = unsafe { IwdgRegisterBlock::iwdg() };
    iwdg.init(iwdg_block);

    // 2. Initialize N32G455 register blocks
    let _gpioa = unsafe { GpioRegisterBlock::gpioa() };
    let _gpiob = unsafe { GpioRegisterBlock::gpiob() };
    let _gpioc = unsafe { GpioRegisterBlock::gpioc() };
    let _tim1 = unsafe { Tim1RegisterBlock::tim1() };
    let _adc1 = unsafe { Adc1RegisterBlock::adc1() };

    // 3. Initialize TMC2209 single-wire UART driver sequences
    let executive = MainboardMcuExecutive::new();
    let [_x_seq, _y_seq, _z_seq] = executive.startup_tmc2209_sequences();

    // 4. Initialize thermal fan controller
    let mut thermal = MainboardThermalFanController::new();

    // 5. Main motion firmware executive loop
    loop {
        // Feed hardware watchdog
        iwdg.kick(iwdg_block);

        // Update thermal management at 10 Hz
        let _bed_pwm = thermal.update_10hz(23.0, false, 0.1);

        // Low power wait for hardware interrupts
        unsafe {
            core::arch::asm!("wfi");
        }
    }
}
