//! Audited `no_std` spinlock and IRQ-safe interior-mutability cells.
//!
//! Single Trusted Computing Base (TCB) primitive replacing ad-hoc `static mut`
//! and hand-rolled `UnsafeCell` spinlocks across `tessera-slicer`,
//! `vectra-emulator-wasm`, and `vectra-host`.
//!
//! Invariants:
//! - Mutual exclusion: `locked` transitions `false -> true` with `Acquire`
//!   before any `&mut T` reference is formed, and `true -> false` with
//!   `Release` in `SpinGuard::drop`.
//! - TTAS backoff: spins on a read-only `Relaxed` load before retrying CAS to
//!   avoid cache-line invalidation storms across Cortex-A7 cores.
//! - `!Send` guards: `SpinGuard` and `IrqGuard` cannot be moved across threads
//!   or execution contexts, guaranteeing LIFO lock/IRQ restoration.
//! - Panic safety: `Drop` always releases the lock during unwind on `std`
//!   hosts (`#[cfg(test)]`).
//! - Non-re-entrant: callers must not re-acquire the same `SpinCell` while
//!   holding its guard (use `try_lock` if re-entrancy is possible).

use core::cell::UnsafeCell;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};

/// A `no_std`, zero-dependency mutual-exclusion cell backed by a TTAS `AtomicBool`.
///
/// Intended for SMP multi-core or host-threaded contexts. For single-core MCU
/// state shared with ISRs, use [`IrqLockCell<T>`].
pub struct SpinCell<T> {
    locked: AtomicBool,
    data: UnsafeCell<T>,
}

// SAFETY: Access to `self.data` is strictly serialized by `self.locked` with
// Acquire/Release ordering; `T: Send` ensures transferring `&mut T` across
// threads is sound.
unsafe impl<T: Send> Sync for SpinCell<T> {}
// SAFETY: `SpinCell<T>` owns `T`, so moving it across threads is sound when `T: Send`.
unsafe impl<T: Send> Send for SpinCell<T> {}

/// RAII lock guard that releases `SpinCell` on drop (including unwind).
///
/// Explicitly `!Send` via `PhantomData<*const ()>` so guards cannot be moved
/// across threads or interrupt contexts.
pub struct SpinGuard<'a, T> {
    cell: &'a SpinCell<T>,
    _not_send: PhantomData<*const ()>,
}

impl<T> SpinCell<T> {
    /// Constructs a new unlocked `SpinCell`.
    pub const fn new(value: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            data: UnsafeCell::new(value),
        }
    }

    /// Acquires exclusive access using TTAS backoff until free.
    #[inline]
    pub fn lock(&self) -> SpinGuard<'_, T> {
        loop {
            while self.locked.load(Ordering::Relaxed) {
                core::hint::spin_loop();
            }
            if self
                .locked
                .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                return SpinGuard {
                    cell: self,
                    _not_send: PhantomData,
                };
            }
        }
    }

    /// Non-blocking lock attempt. Returns `None` if already held.
    #[inline]
    pub fn try_lock(&self) -> Option<SpinGuard<'_, T>> {
        self.locked
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()
            .map(|_| SpinGuard {
                cell: self,
                _not_send: PhantomData,
            })
    }

    /// Executes `f` with exclusive `&mut T` access, releasing the lock on return or unwind.
    #[inline]
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let mut guard = self.lock();
        f(&mut guard)
    }

    /// Returns whether the cell is currently locked (diagnostic snapshot).
    #[inline]
    pub fn is_locked(&self) -> bool {
        self.locked.load(Ordering::Relaxed)
    }
}

impl<T> Deref for SpinGuard<'_, T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &T {
        // SAFETY: `SpinGuard` holds the exclusive `Acquire` lock on `self.cell`.
        unsafe { &*self.cell.data.get() }
    }
}

impl<T> DerefMut for SpinGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: `SpinGuard` holds the exclusive `Acquire` lock on `self.cell`.
        unsafe { &mut *self.cell.data.get() }
    }
}

impl<T> Drop for SpinGuard<'_, T> {
    #[inline]
    fn drop(&mut self) {
        self.cell.locked.store(false, Ordering::Release);
    }
}

/// IRQ-safe critical-section cell for single-core MCU mainline/ISR sharing.
///
/// On bare-metal Cortex-M (`target_arch = "arm"`, `target_os = "none"`,
/// `target_abi = "eabihf"`), saves and masks `PRIMASK` around the critical
/// section so an ISR can never deadlock against a held mainline lock. On host
/// / SMP targets, delegates to [`SpinCell<T>`].
pub struct IrqLockCell<T> {
    inner: SpinCell<T>,
}

impl<T> IrqLockCell<T> {
    /// Constructs a new `IrqLockCell`.
    pub const fn new(value: T) -> Self {
        Self {
            inner: SpinCell::new(value),
        }
    }

    /// Executes `f` inside an IRQ-safe critical section.
    #[inline]
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        #[cfg(all(target_arch = "arm", target_os = "none", target_abi = "eabihf"))]
        {
            let primask: u32;
            // SAFETY: Saving PRIMASK and masking interrupts on Cortex-M4 prevents
            // ISR preemption while the inner lock is held; restored before return.
            unsafe {
                core::arch::asm!("mrs {}, primask", "cpsid i", out(reg) primask, options(nomem, nostack));
            }
            let out = self.inner.with(f);
            if (primask & 1) == 0 {
                // SAFETY: Restores previous unmasked interrupt state in LIFO order.
                unsafe {
                    core::arch::asm!("cpsie i", options(nomem, nostack));
                }
            }
            out
        }
        #[cfg(not(all(target_arch = "arm", target_os = "none", target_abi = "eabihf")))]
        {
            self.inner.with(f)
        }
    }

    /// Non-blocking attempt inside the current context.
    #[inline]
    pub fn try_with<R>(&self, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        let mut guard = self.inner.try_lock()?;
        Some(f(&mut guard))
    }
}

#[cfg(test)]
mod tests {
    use super::{IrqLockCell, SpinCell};

    #[test]
    fn contract_try_lock_enforces_mutual_exclusion() {
        let cell = SpinCell::new(10u32);
        assert!(!cell.is_locked());
        {
            let mut g = cell.lock();
            assert!(cell.is_locked());
            assert!(cell.try_lock().is_none(), "second lock while held must fail");
            *g += 5;
        }
        assert!(!cell.is_locked());
        assert_eq!(cell.with(|v| *v), 15);
    }

    #[test]
    fn contract_non_reentrant_try_lock_inside_with_fails_without_releasing() {
        let cell = SpinCell::new(7u32);
        let observed = cell.with(|v| {
            assert!(cell.is_locked());
            let nested = cell.try_lock();
            assert!(nested.is_none(), "re-entrant try_lock inside with() must return None");
            *v += 3;
            *v
        });
        assert_eq!(observed, 10);
        assert!(!cell.is_locked());
    }

    #[test]
    fn contract_irq_lock_cell_mutual_exclusion() {
        let cell = IrqLockCell::new(1u32);
        cell.with(|v| {
            assert!(cell.try_with(|_| ()).is_none());
            *v = 99;
        });
        assert_eq!(cell.try_with(|v| *v), Some(99));
    }

    #[test]
    fn contract_drop_releases_lock_on_panic_unwind() {
        let cell = SpinCell::new(0u32);
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            cell.with(|v| {
                *v = 42;
                panic!("simulated critical-section fault");
            });
        }));
        assert!(res.is_err());
        assert!(!cell.is_locked(), "lock must be released after panic unwind");
        assert_eq!(cell.with(|v| *v), 42);
    }

    #[test]
    fn contract_concurrent_contention_loses_zero_updates() {
        static SHARED: SpinCell<u64> = SpinCell::new(0);
        SHARED.with(|v| *v = 0);
        let threads: std::vec::Vec<_> = (0..4)
            .map(|_| {
                std::thread::spawn(|| {
                    for _ in 0..2_000 {
                        SHARED.with(|v| *v += 1);
                    }
                })
            })
            .collect();
        for t in threads {
            assert!(t.join().is_ok());
        }
        assert_eq!(SHARED.with(|v| *v), 8_000);
    }
}
