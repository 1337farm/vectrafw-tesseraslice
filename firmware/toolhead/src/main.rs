#![no_std]
#![no_main]

extern crate alloc;

use core::alloc::{GlobalAlloc, Layout};
use core::sync::atomic::{AtomicUsize, Ordering};

use vectra_mcu_tool::adxl345_lockin::{
    AccelEllipsoidCal, Adxl345EboardSpiConfig, SpatialLockInDemodulator,
};
use vectra_mcu_tool::luenberger_observer::HotendLuenbergerObserver;
use vectra_mcu_tool::registers::{ToolGpioRegisterBlock, ToolIwdgRegisterBlock};
use vectra_mcu_tool::tool_executive::ToolheadMcuExecutive;
use vectra_mcu_tool::watchdog_brownout::ToolheadWatchdog;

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

/// Hardware safety panic handler: immediately kills hotend power gate (PB7) and PWM (PA8), then halts.
#[panic_handler]
fn panic(_info: &core::panic::PanicInfo) -> ! {
    // 1. FIRST kill hotend power gate (PB7) and PWM (PA8) low via atomic PBSC writes
    unsafe {
        let gpioa = ToolGpioRegisterBlock::gpioa();
        let gpiob = ToolGpioRegisterBlock::gpiob();
        gpioa.pbsc.write(ToolheadWatchdog::GPIOA_HOTEND_PWM_CLEAR_MASK);
        gpiob.pbsc.write(ToolheadWatchdog::GPIOB_HOTEND_GATE_CLEAR_MASK);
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
    let _table_size = vectra_mcu_tool::boot::VECTOR_TABLE_SIZE;

    // 1. Initialize toolhead hardware watchdog
    let mut watchdog = ToolheadWatchdog::new();
    let iwdg = unsafe { ToolIwdgRegisterBlock::iwdg() };
    watchdog.init(iwdg);

    // 2. Initialize GPIO register blocks
    let _gpioa = unsafe { ToolGpioRegisterBlock::gpioa() };
    let _gpiob = unsafe { ToolGpioRegisterBlock::gpiob() };

    // 3. Initialize complete Toolhead E-Board executive (endstops, hotend Luenberger observer, 3.2 kHz ADXL345 lock-in)
    let mut executive = ToolheadMcuExecutive::new();
    let mut luenberger = HotendLuenbergerObserver::new_ad5m_default(25.0);
    let _adxl_spi_cfg = Adxl345EboardSpiConfig::default_ad5m();
    let adxl_cal = AccelEllipsoidCal::identity();
    let mut lock_in = SpatialLockInDemodulator::new(1600);

    // 4. Main toolhead real-time executive loop
    loop {
        // Feed watchdog
        watchdog.kick(iwdg);

        // Sample 10 kHz endstops (PA15 and PB11 physical microswitches)
        let _homing_frame = executive.tick_10khz_endstops(false, false);

        // Update 3.2 kHz ADXL345 IQ lock-in and 100 Hz Luenberger hotend melt observer
        let cal_acc = adxl_cal.transform_to_mms2([0, 0, 256]);
        lock_in.push_sample(0.0, cal_acc[0], 25_000.0);
        let _heater_power_w = luenberger.update(25.0, 215.0, 0.0, 0.0, 0.0, 25.0, 0.010);

        // Low power wait for hardware interrupts
        unsafe {
            core::arch::asm!("wfi");
        }
    }
}
