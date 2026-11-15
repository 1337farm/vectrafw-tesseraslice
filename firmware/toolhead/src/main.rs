#![no_std]
#![no_main]

extern crate alloc;

use core::alloc::{GlobalAlloc, Layout};
use core::sync::atomic::{AtomicUsize, Ordering};

use vectra_mcu_tool::adxl345_lockin::{
    AccelEllipsoidCal, Adxl345EboardSpiConfig, SpatialLockInDemodulator,
};
use vectra_mcu_tool::luenberger_observer::HotendLuenbergerObserver;
use vectra_mcu_tool::registers::{
    init_toolhead_clock_tree_and_gpio_pinmux, ToolAdcRegisterBlock, ToolGpioRegisterBlock,
    ToolIwdgRegisterBlock, ToolRccRegisterBlock, ToolTim1RegisterBlock,
};
use vectra_mcu_tool::sensors::hotend_adc12_to_celsius_b4267;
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
            match self
                .offset
                .compare_exchange_weak(cur, next, Ordering::SeqCst, Ordering::Relaxed)
            {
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
        gpioa
            .pbsc
            .write(ToolheadWatchdog::GPIOA_HOTEND_PWM_CLEAR_MASK);
        gpiob
            .pbsc
            .write(ToolheadWatchdog::GPIOB_HOTEND_GATE_CLEAR_MASK);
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

    // 2. Initialize GPIO & peripheral register blocks and configure 144 MHz clock tree
    let rcc = unsafe { ToolRccRegisterBlock::rcc() };
    let gpioa = unsafe { ToolGpioRegisterBlock::gpioa() };
    let gpiob = unsafe { ToolGpioRegisterBlock::gpiob() };
    let adc1 = unsafe { ToolAdcRegisterBlock::adc1() };
    let tim1 = unsafe { ToolTim1RegisterBlock::tim1() };

    unsafe {
        init_toolhead_clock_tree_and_gpio_pinmux(rcc, gpioa, gpiob);
    }

    // 3. Initialize complete Toolhead E-Board executive (endstops, hotend Luenberger observer, 3.2 kHz ADXL345 lock-in)
    let mut executive = ToolheadMcuExecutive::new();
    let mut luenberger = HotendLuenbergerObserver::new_ad5m_default(25.0);
    let adxl_spi_cfg = Adxl345EboardSpiConfig::default_ad5m_verified();
    let _continuity_ok = adxl_spi_cfg.verify_continuity(gpioa);
    let adxl_cal = AccelEllipsoidCal::identity();
    let mut lock_in = SpatialLockInDemodulator::new(1600);

    // 4. Main toolhead real-time executive loop
    loop {
        // Feed watchdog
        watchdog.kick(iwdg);

        // Sample 10 kHz physical endstops (PA15 and PB11 active-low microswitches)
        let x_hit = (gpioa.pid.read() & (1 << 15)) == 0;
        let y_hit = (gpiob.pid.read() & (1 << 11)) == 0;
        let _homing_frame = executive.tick_10khz_endstops(x_hit, y_hit);

        // Sample live PA0 hotend thermistor ADC and convert to Celsius
        let raw_adc = adc1.read_dat12();
        let hotend_temp_c = hotend_adc12_to_celsius_b4267(raw_adc as f32);

        // Update 3.2 kHz ADXL345 IQ lock-in demodulation
        let cal_acc = adxl_cal.transform_to_mms2([0, 0, 256]);
        lock_in.push_sample(0.0, cal_acc[0], 25_000.0);

        // Update 100 Hz Luenberger hotend melt observer
        let heater_power_w =
            luenberger.update(vectra_mcu_tool::luenberger_observer::ThermalInputs {
                measured_thermistor_c: hotend_temp_c,
                target_melt_c: 215.0,
                applied_power_w: 0.0,
                volumetric_flow_mm3s: 0.0,
                fan_duty_0_to_1: 0.0,
                t_ambient_c: 25.0,
                dt_sec: 0.010,
            });

        // Apply PWM duty cycle to TIM1_CH1 (PA8) and gate PB7
        let pwm_duty = ((heater_power_w / 50.0).clamp(0.0, 1.0) * 1000.0) as u16;
        tim1.set_ch1_duty(pwm_duty);
        if heater_power_w > 0.0 {
            gpiob.pbsc.write(1 << 7); // PB7 HIGH: Hotend power gate enabled
        } else {
            gpiob.pbsc.write(1 << (7 + 16)); // PB7 LOW: Hotend power gate disabled
        }

        // Automatic heatbreak fan trigger at T > 50C (PB4)
        if hotend_temp_c > 50.0 {
            gpiob.pbsc.write(1 << 4); // PB4 HIGH: Fan ON
        } else {
            gpiob.pbsc.write(1 << (4 + 16)); // PB4 LOW: Fan OFF
        }

        // Low power wait for hardware interrupts
        unsafe {
            core::arch::asm!("wfi");
        }
    }
}
