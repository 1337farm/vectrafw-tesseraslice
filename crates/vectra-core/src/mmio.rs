//! Bare-metal memory-mapped I/O (MMIO) register abstractions.
//!
//! Provides `VolatileRegister<T>` which wraps `core::cell::UnsafeCell<T>` and guarantees
//! volatile reads, writes, and read-modify-write operations with `Sync` semantics
//! for peripheral register mapping in `#![no_std]` environments.

use core::cell::UnsafeCell;
use core::ptr::{read_volatile, write_volatile};

/// A strongly typed memory-mapped register providing volatile read, write, and modify operations.
#[repr(transparent)]
pub struct VolatileRegister<T: Copy> {
    value: UnsafeCell<T>,
}

unsafe impl<T: Copy> Sync for VolatileRegister<T> {}

impl<T: Copy> VolatileRegister<T> {
    /// Creates a new volatile register wrapping the given initial value.
    #[inline(always)]
    pub const fn new(val: T) -> Self {
        Self {
            value: UnsafeCell::new(val),
        }
    }

    /// Performs a volatile read of the memory-mapped register.
    #[inline(always)]
    pub fn read(&self) -> T {
        unsafe { read_volatile(self.value.get()) }
    }

    /// Performs a volatile write to the memory-mapped register.
    #[inline(always)]
    pub fn write(&self, val: T) {
        unsafe { write_volatile(self.value.get(), val) }
    }

    /// Reads the register, applies the mutation closure `f`, and writes the modified value back.
    #[inline(always)]
    pub fn modify<F: FnOnce(T) -> T>(&self, f: F) {
        let current = self.read();
        self.write(f(current));
    }
}

impl<T: Copy + Default> Default for VolatileRegister<T> {
    #[inline(always)]
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: Copy + core::fmt::Debug> core::fmt::Debug for VolatileRegister<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "VolatileRegister({:?})", self.read())
    }
}
