//! Bare-metal memory-mapped I/O (MMIO) register abstractions.
//!
//! Provides:
//! - [`VolatileRegister<T>`]: `#[repr(transparent)]` backing register for
//!   `#[repr(C)]` peripheral blocks (supports safe stack-local `Default` mocks
//!   in host unit tests without hardware).
//! - [`MmioReg<T, ADDR, Access>`]: zero-sized owned handle for a single MMIO
//!   register at compile-time physical address `ADDR`, parameterized by access
//!   capability ([`ReadOnly`], [`WriteOnly`], [`ReadWrite`], [`WriteOneToClear`]).
//! - [`MmioBlock<B, BASE>`]: zero-sized owned handle for a `#[repr(C)]`
//!   register block at compile-time physical base `BASE`, constructed exclusively
//!   inside a one-shot `Peripherals::take()` singleton.

use core::cell::UnsafeCell;
use core::marker::PhantomData;
use core::ptr::{read_volatile, write_volatile};

/// Access capability marker: read-only hardware register.
pub struct ReadOnly;
/// Access capability marker: write-only hardware register.
pub struct WriteOnly;
/// Access capability marker: read-write hardware register.
pub struct ReadWrite;
/// Access capability marker: write-1-to-clear status register (no `modify()`).
pub struct WriteOneToClear;

/// A strongly typed memory-mapped register providing volatile read, write,
/// and exclusive read-modify-write operations.
#[repr(transparent)]
pub struct VolatileRegister<T: Copy> {
    value: UnsafeCell<T>,
}

// SAFETY: Reading `T` across threads via `&VolatileRegister<T>` moves `T` by
// value, which requires `T: Send` in addition to `T: Copy`.
unsafe impl<T: Copy + Send> Sync for VolatileRegister<T> {}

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
        // SAFETY: `self.value` is valid and properly aligned for `T`.
        unsafe { read_volatile(self.value.get()) }
    }

    /// Performs a volatile write to the memory-mapped register.
    #[inline(always)]
    pub fn write(&self, val: T) {
        // SAFETY: `self.value` is valid and properly aligned for `T`.
        unsafe { write_volatile(self.value.get(), val) }
    }

    /// Reads the register, applies `f`, and writes the modified value back.
    ///
    /// Requires `&mut self` so non-atomic read-modify-write sequences cannot
    /// race with concurrent callers holding a shared reference.
    #[inline(always)]
    pub fn modify<F: FnOnce(T) -> T>(&mut self, f: F) {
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

// Non-side-effecting Debug: NEVER calls `self.read()` because hardware
// read-to-clear registers (e.g., GICC_IAR, UART RBR) mutate state on read.
impl<T: Copy> core::fmt::Debug for VolatileRegister<T> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("VolatileRegister(..)")
    }
}

/// Zero-sized owned handle proving exclusive ownership of a single MMIO
/// register at compile-time physical address `ADDR`.
#[repr(transparent)]
pub struct MmioReg<T: Copy + Send, const ADDR: usize, Access = ReadWrite>(
    PhantomData<(*mut T, Access)>,
);

// SAFETY: `MmioReg` is a zero-sized ownership token for an exclusive hardware
// register; moving it across threads/cores transfers exclusive ownership.
unsafe impl<T: Copy + Send, const ADDR: usize, A> Send for MmioReg<T, ADDR, A> {}

impl<T: Copy + Send, const ADDR: usize, A> MmioReg<T, ADDR, A> {
    /// Constructs an owned MMIO register token for `ADDR`.
    ///
    /// # Safety
    /// Must only be called once inside a singleton `Peripherals::take()`
    /// constructor for a valid, mapped, hardware register at `ADDR`.
    #[inline(always)]
    pub const unsafe fn from_const_addr() -> Self {
        const {
            assert!(ADDR != 0, "MMIO register address must be non-null");
            assert!(
                ADDR.is_multiple_of(core::mem::align_of::<T>()),
                "MMIO register address must be aligned for T"
            );
        }
        Self(PhantomData)
    }

    /// Returns the compile-time physical address of this register.
    #[inline(always)]
    pub const fn addr(&self) -> usize {
        ADDR
    }
}

impl<T: Copy + Send, const ADDR: usize> MmioReg<T, ADDR, ReadOnly> {
    /// Performs a volatile read of this read-only MMIO register.
    #[inline(always)]
    pub fn read(&self) -> T {
        // SAFETY: `Self` was constructed via `from_const_addr` with verified
        // non-null aligned `ADDR`.
        unsafe { read_volatile(ADDR as *const T) }
    }
}

impl<T: Copy + Send, const ADDR: usize> MmioReg<T, ADDR, WriteOnly> {
    /// Performs a volatile write to this write-only MMIO register.
    #[inline(always)]
    pub fn write(&mut self, val: T) {
        // SAFETY: `Self` uniquely owns the register at `ADDR`.
        unsafe { write_volatile(ADDR as *mut T, val) }
    }
}

impl<T: Copy + Send, const ADDR: usize> MmioReg<T, ADDR, ReadWrite> {
    /// Performs a volatile read of this read-write MMIO register.
    #[inline(always)]
    pub fn read(&self) -> T {
        // SAFETY: `Self` uniquely owns the register at `ADDR`.
        unsafe { read_volatile(ADDR as *const T) }
    }

    /// Performs a volatile write to this read-write MMIO register.
    #[inline(always)]
    pub fn write(&mut self, val: T) {
        // SAFETY: `Self` uniquely owns the register at `ADDR`.
        unsafe { write_volatile(ADDR as *mut T, val) }
    }

    /// Exclusive read-modify-write on this read-write MMIO register.
    #[inline(always)]
    pub fn modify<F: FnOnce(T) -> T>(&mut self, f: F) {
        let cur = self.read();
        self.write(f(cur));
    }
}

impl<T: Copy + Send, const ADDR: usize> MmioReg<T, ADDR, WriteOneToClear> {
    /// Reads the current status bits of this W1C register.
    #[inline(always)]
    pub fn read(&self) -> T {
        // SAFETY: `Self` uniquely owns the register at `ADDR`.
        unsafe { read_volatile(ADDR as *const T) }
    }

    /// Clears only the bits set in `mask` (never performs RMW).
    #[inline(always)]
    pub fn clear_bits(&mut self, mask: T) {
        // SAFETY: `Self` uniquely owns the W1C register at `ADDR`.
        unsafe { write_volatile(ADDR as *mut T, mask) }
    }
}

/// Zero-sized owned handle proving exclusive ownership of a `#[repr(C)]`
/// peripheral register block at compile-time physical base `BASE`.
#[repr(transparent)]
pub struct MmioBlock<B: Send, const BASE: usize>(PhantomData<*mut B>);

// SAFETY: Moving `MmioBlock` transfers exclusive ownership of the peripheral
// register block at `BASE` across threads/cores (e.g. AMP `split_for_amp`).
unsafe impl<B: Send, const BASE: usize> Send for MmioBlock<B, BASE> {}

impl<B: Send, const BASE: usize> MmioBlock<B, BASE> {
    /// Constructs an owned MMIO register-block token for `BASE`.
    ///
    /// # Safety
    /// Must only be called once inside a singleton `Peripherals::take()`
    /// constructor for a valid, mapped peripheral block at `BASE`.
    #[inline(always)]
    pub const unsafe fn from_const_base() -> Self {
        const {
            assert!(BASE != 0, "MMIO block base address must be non-null");
            assert!(
                BASE.is_multiple_of(core::mem::align_of::<B>()),
                "MMIO block base address must be aligned for B"
            );
        }
        Self(PhantomData)
    }

    /// Returns the compile-time physical base address of this register block.
    #[inline(always)]
    pub const fn base_addr(&self) -> usize {
        BASE
    }

    /// Borrows the underlying hardware register block immutably.
    #[inline(always)]
    pub fn as_ref(&self) -> &B {
        // SAFETY: `BASE` is verified non-null/aligned and `self` uniquely owns it.
        unsafe { &*(BASE as *const B) }
    }

    /// Borrows the underlying hardware register block exclusively.
    #[inline(always)]
    pub fn as_mut(&mut self) -> &mut B {
        // SAFETY: `BASE` is verified non-null/aligned and `&mut self` guarantees exclusivity.
        unsafe { &mut *(BASE as *mut B) }
    }
}

#[cfg(test)]
mod tests {
    use super::{MmioBlock, MmioReg, ReadOnly, ReadWrite, VolatileRegister, WriteOneToClear, WriteOnly};
    use core::mem::{align_of, size_of};

    #[repr(C)]
    struct DummyBlock {
        ctrl: VolatileRegister<u32>,
        status: VolatileRegister<u32>,
    }

    #[test]
    fn contract_mmio_tokens_are_zero_sized_and_transparent() {
        assert_eq!(size_of::<VolatileRegister<u32>>(), size_of::<u32>());
        assert_eq!(align_of::<VolatileRegister<u32>>(), align_of::<u32>());
        assert_eq!(size_of::<MmioReg<u32, 0x0200_0000, ReadOnly>>(), 0);
        assert_eq!(size_of::<MmioReg<u32, 0x0200_0004, WriteOnly>>(), 0);
        assert_eq!(size_of::<MmioReg<u32, 0x0200_0008, ReadWrite>>(), 0);
        assert_eq!(size_of::<MmioReg<u32, 0x0200_000C, WriteOneToClear>>(), 0);
        assert_eq!(size_of::<MmioBlock<DummyBlock, 0x0200_0000>>(), 0);
    }

    #[test]
    fn contract_volatile_register_exclusive_modify_and_side_effect_free_debug() {
        let mut reg = VolatileRegister::new(0x00FF_0000u32);
        assert_eq!(reg.read(), 0x00FF_0000);
        reg.modify(|v| v | 0x0000_00AA);
        assert_eq!(reg.read(), 0x00FF_00AA);
        let dbg = std::format!("{:?}", reg);
        assert_eq!(dbg, "VolatileRegister(..)");
    }
}
