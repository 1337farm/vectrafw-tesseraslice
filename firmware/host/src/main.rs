#![no_std]
#![no_main]

use core::panic::PanicInfo;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {}
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    // Assert ACTLR.SMP Bit 6 before MMU enable on Cortex-A7 Core 0 & Core 1
    // Initialize GIC-400 interrupt distributor, UART1, UART5, and MSGBOX
    loop {}
}
