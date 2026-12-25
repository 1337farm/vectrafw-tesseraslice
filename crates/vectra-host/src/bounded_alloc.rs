//! Bounded bump + free-list static allocator for the bare-metal host runtime
//! (`firmware/host`). Delegates directly to the single audited, overflow-safe
//! TCB implementation in `vectra_core::bump_alloc::FreeListBumpAllocator`.

pub use vectra_core::bump_alloc::FreeListBumpAllocator as BumpAllocator;

pub const FREE_LIST_CAP: usize = 64;
