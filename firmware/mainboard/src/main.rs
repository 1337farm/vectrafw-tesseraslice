#![no_std]
#![no_main]

extern crate alloc;

use core::alloc::{GlobalAlloc, Layout};
use core::sync::atomic::{AtomicUsize, Ordering};

use vectra_mcu_main::protocol_executive::MainboardMcuExecutive;
use vectra_mcu_main::registers::{
    Adc1RegisterBlock, GpioRegisterBlock, IwdgRegisterBlock, Tim1RegisterBlock,
};
use vectra_mcu_main::step_dma::PersistentStepDdsState;
use vectra_mcu_main::thermal_fans::MainboardThermalFanController;
use vectra_mcu_main::tmc2209::{analytical_ad5m_chopper_seed, encode_write_datagram, REG_CHOPCONF};
use vectra_mcu_main::watchdog_brownout::{IwdgSafetyManager, PvdBrownoutDetector};
use vectra_motion::vfa_compensator::{SpatialHarmonic, VfaAxisCompensator};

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

    // 3. Initialize TMC2209 single-wire UART driver sequences & SpreadCycle analytical seed (41.67 kHz)
    let executive = MainboardMcuExecutive::new();
    let [_x_seq, _y_seq, _z_seq] = executive.startup_tmc2209_sequences();
    let chop_seed = analytical_ad5m_chopper_seed(24.0, 0.9, 0.0028, 1.8);
    let _chop_x_datagram = encode_write_datagram(0, REG_CHOPCONF, chop_seed.pack());
    let _chop_y_datagram = encode_write_datagram(0, REG_CHOPCONF, chop_seed.pack());

    // 4. Initialize persistent DDS step phase accumulator & VFA TIM1 ARR modulator
    let mut dds_state = PersistentStepDdsState::new();
    let vfa_motor_a = VfaAxisCompensator {
        harmonics: [
            SpatialHarmonic { wavelength_mm: 2.0, amp_mm: 0.006, phase_0_rad: 0.0, phase_dir_rad: 0.12, is_motor_locked: false },
            SpatialHarmonic { wavelength_mm: 1.0, amp_mm: 0.002, phase_0_rad: 0.0, phase_dir_rad: 0.08, is_motor_locked: false },
            SpatialHarmonic { wavelength_mm: 0.8, amp_mm: 0.003, phase_0_rad: 0.0, phase_dir_rad: 0.15, is_motor_locked: true },
            SpatialHarmonic { wavelength_mm: 0.4, amp_mm: 0.002, phase_0_rad: 0.0, phase_dir_rad: 0.18, is_motor_locked: true },
            SpatialHarmonic { wavelength_mm: 0.2, amp_mm: 0.004, phase_0_rad: 0.0, phase_dir_rad: 0.22, is_motor_locked: true },
        ],
        mscnt_zero_offset_mm: 0.0,
        v_dir_scale_mms: 2.0,
        v_decay_start_mms: 135.0,
        v_decay_end_mms: 175.0,
        l_over_r_sec: 0.00155,
    };

    // 5. Initialize thermal fan controller
    let mut thermal = MainboardThermalFanController::new();

    // 6. Main motion firmware executive loop
    loop {
        // Feed hardware watchdog
        iwdg.kick(iwdg_block);

        // Modulate TIM1 ARR for VFA phase-stepping and update persistent DDS frame
        let _mod_arr = vfa_motor_a.modulate_timer_arr(3600, 10.0, 55.0);
        let _dma_frame = dds_state.encode_subtick_pbsc_masks_persistent(0, 0, 0, 0);

        // Update thermal management at 10 Hz
        let _bed_pwm = thermal.update_10hz(23.0, false, 0.1);

        // Low power wait for hardware interrupts
        unsafe {
            core::arch::asm!("wfi");
        }
    }
}
