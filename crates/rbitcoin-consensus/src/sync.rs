//! `std` synchronization behind one import.

pub use std::{
    sync::{atomic, Mutex},
    thread,
};

/// `lock` returns the guard. A poisoned mutex yields the guard.
pub fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}
