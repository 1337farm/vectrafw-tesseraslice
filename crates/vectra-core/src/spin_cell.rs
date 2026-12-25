//! Audited `no_std` spinlock interior-mutability cell (`SpinCell<T>`).
//!
//! Single Trusted Computing Base (TCB) primitive replacing ad-hoc `static mut`
//! and hand-rolled `UnsafeCell` spinlocks across `tessera-slicer`,
//! `vectra-emulator-wasm`, and `vectra-host`.
//!
//! Invariants:
//! - Mutual exclusion: `locked` transitions `false -> true` with `Acquire`
//!   before any `&mut T` reference is formed, and `true -> false` with
//!   `Release` in `SpinGuard::drop`.
//! - Panic safety: `Drop` always releases the lock during unwind on `std`
//!   hosts (`#[cfg(test)]`).
//! - Non-re-entrant: callers must not re-acquire the same `SpinCell` while
//!   holding its guard (use `try_lock` if re-entrancy is possible).

use core::cell::UnsafeCell;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicBool, Ordering};

/// A `no_std`, zero-dependency mutual-exclusion cell backed by an `AtomicBool`.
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
pub struct SpinGuard<'a, T> {
    cell: &'a SpinCell<T>,
}

impl<T> SpinCell<T> {
    /// Constructs a new unlocked `SpinCell`.
    pub const fn new(value: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            data: UnsafeCell::new(value),
        }
    }

    /// Acquires exclusive access, spinning with `core::hint::spin_loop()` until free.
    #[inline]
    pub fn lock(&self) -> SpinGuard<'_, T> {
        while self
            .locked
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            core::hint::spin_loop();
        }
        SpinGuard { cell: self }
    }

    /// Non-blocking lock attempt. Returns `None` if already held.
    #[inline]
    pub fn try_lock(&self) -> Option<SpinGuard<'_, T>> {
        self.locked
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()
            .map(|_| SpinGuard { cell: self })
    }

    /// Executes `f` with exclusive `&mut T` access, releasing the lock on return or unwind.
    #[inline]
    pub fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        let mut guard = self.lock();
        f(&mut guard)
    }

    /// Returns whether the cell is currently locked (for contract testing / diagnostics).
    #[inline]
    pub fn is_locked(&self) -> bool {
        self.locked.load(Ordering::Acquire)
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

#[cfg(test)]
mod tests {
    use super::SpinCell;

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
