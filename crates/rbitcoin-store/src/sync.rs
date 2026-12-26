//! `std::sync` behind one import.

pub use std::sync::{atomic, Mutex, MutexGuard, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// Pause a reader while a writer is in the odd section.
pub fn spin() {
    std::hint::spin_loop();
}
