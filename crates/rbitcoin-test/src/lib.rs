//! Shared helpers for high-level scenarios.
//!
//! Prefer writing scenarios in `tests/` that exercise public crate APIs.

pub mod chain_fixture;
pub mod electrum;
pub mod http;
pub mod i2p_dest;
pub mod journey_node;
pub mod jsonrpc;
pub mod listeners;
pub mod mine;
pub mod node;

pub use i2p_dest::i2p_b32_from_dest;

pub use chain_fixture::{
    assert_reconstruct_eq, open_empty_regtest_snap, open_mature_regtest_with_spend,
    open_padded_regtest_with_filters1, pad_empty_from, EmptySnap, MatureRegtestChain,
};

use std::path::PathBuf;
use std::time::Duration;

/// Poll `step` every `interval` until it returns `Ok(T)` or `timeout` elapses.
///
/// Uses `tokio::time::Instant` so it also works under paused clocks.
pub async fn poll_until<T, E: std::fmt::Display, Fut>(
    timeout: Duration,
    interval: Duration,
    mut step: impl FnMut() -> Fut,
) -> T
where
    Fut: std::future::Future<Output = Result<T, E>>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        match tokio::time::timeout_at(deadline, step()).await {
            Ok(Ok(v)) => return v,
            Ok(Err(e)) => {
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    panic!("timed out after {timeout:?}: {e}");
                }
                tokio::time::sleep(interval.min(deadline - now)).await;
            }
            Err(_) => panic!("timed out after {timeout:?} while waiting on poll step"),
        }
    }
}

/// `default_secs`, or `llvm_secs` when `CARGO_LLVM_COV` is set.
pub fn llvm_cov_wall(default_secs: u64, llvm_secs: u64) -> Duration {
    if std::env::var_os("CARGO_LLVM_COV").is_some() {
        Duration::from_secs(llvm_secs)
    } else {
        Duration::from_secs(default_secs)
    }
}

pub use rbitcoin_store::testutil::TempDir;

/// Temporary datadir that is removed when dropped.
pub struct TestDatadir {
    pub dir: TempDir,
}

impl TestDatadir {
    pub fn new() -> std::io::Result<Self> {
        Ok(Self {
            dir: TempDir::new()?,
        })
    }

    pub fn path(&self) -> PathBuf {
        self.dir.path().to_path_buf()
    }

    pub fn store_path(&self) -> PathBuf {
        self.path().join("store")
    }
}
