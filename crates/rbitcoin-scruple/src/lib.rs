//! A Bitcoin sidechain of scruple, pegged to one of its drivechain slots.
//!
//! `rbitcoin_consensus::sidechain` has the rules that only need the block. This crate has those
//! that need scruple's chain, which it follows over the RPC of a scruple node:
//!
//! - [`mirror`]: scruple's best chain, reduced to block hashes and what happened to our slot.
//! - [`rules`]: merge-mining proofs, and the deposits a coinbase has to pay.
//! - [`pegout`]: which burned coins scruple still has to pay, and in which bundle.
//! - [`node`]: what the RPC serves, and following scruple's reorgs.

#[cfg(any(test, feature = "testutil"))]
pub mod fake_node;
pub mod mirror;
pub mod node;
pub mod pegout;
pub mod rules;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bitcoin::CompactTarget;
use rbitcoin_consensus::sidechain::{Sidechain, DEFAULT_BLOCK_TIME_SECS};
use rbitcoin_consensus::ChainParams;
use rbitcoin_log::warn;
use scruple::crypto::blake3_domain;
use scruple::params::{Network, NetworkParams};

pub use node::Node;

/// Drivechain slots on scruple.
pub const SLOTS: u8 = scruple::drivechain::SLOTS as u8;

/// Where a scruple node is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrupleNode {
    /// `host:port` of its RPC server.
    pub rpc_addr: String,
    /// Its data directory, which has the RPC cookie.
    pub data_dir: PathBuf,
}

impl ScrupleNode {
    /// Defaults are those of a scruple node on this machine that is on scruple's mainnet.
    pub fn new(rpc_addr: Option<String>, data_dir: Option<PathBuf>) -> Self {
        let network = Network::Mainnet;
        let port = NetworkParams::for_network(network).default_rpc_port;
        Self {
            rpc_addr: rpc_addr.unwrap_or_else(|| format!("127.0.0.1:{port}")),
            data_dir: data_dir.unwrap_or_else(|| scruple::paths::default_data_dir(network)),
        }
    }

    pub fn call(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        // The cookie changes whenever the scruple node restarts.
        let cookie = scruple::rpc::read_rpc_cookie(&self.data_dir)?;
        let timeout = Some(Duration::from_secs(60));
        scruple::rpc::call_rpc_with_timeout(&self.rpc_addr, method, params, Some(&cookie), timeout)
            .map_err(|e| format!("scruple node: {method}: {e}"))
    }

    /// The scruple network that the node is on.
    pub fn network(&self) -> Result<Network, String> {
        let info = self.call("info", serde_json::json!({}))?;
        [Network::Mainnet, Network::Testnet, Network::Devnet]
            .into_iter()
            .find(|network| info["network"] == network.as_str())
            .ok_or_else(|| format!("scruple node: unknown network {}", info["network"]))
    }
}

/// Repeat until it works, or until `cancelled`.
pub(crate) fn wait_for_scruple<T>(
    cancelled: impl Fn() -> bool,
    mut attempt: impl FnMut() -> Result<T, String>,
) -> Result<T, String> {
    let mut last_error = None;
    loop {
        match attempt() {
            Ok(done) => return Ok(done),
            Err(e) if cancelled() => return Err(e),
            Err(e) => {
                if last_error.as_ref() != Some(&e) {
                    warn!("scruple: waiting for the scruple node: {e}");
                    last_error = Some(e);
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

/// The scruple node, and which chain it and a slot make.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub node: ScrupleNode,
    pub network: Network,
    pub slot: u8,
    /// Seconds between blocks that the difficulty aims at. Part of what makes the chain.
    pub block_time: u32,
}

impl Config {
    /// Ask the scruple node for its network, again and again until it answers or `cancelled`.
    pub fn connect(
        node: ScrupleNode,
        slot: u8,
        block_time: u32,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self, String> {
        let network = wait_for_scruple(cancelled, || node.network())?;
        Ok(Self {
            node,
            network,
            slot,
            block_time,
        })
    }

    pub fn chain_id(&self) -> [u8; 32] {
        self.id(b"bitscruple-chain-id-v1")
    }

    /// The P2P message start.
    pub fn magic(&self) -> [u8; 4] {
        let id = self.id(b"bitscruple-magic-v1");
        [id[0], id[1], id[2], id[3]]
    }

    fn id(&self, domain: &[u8]) -> [u8; 32] {
        let mut chain = format!("{}/{}", self.network.as_str(), self.slot);
        // Nodes that disagree on the block time have to be on different chains.
        if self.block_time != DEFAULT_BLOCK_TIME_SECS {
            chain += &format!("/{}s", self.block_time);
        }
        blake3_domain(domain, chain.as_bytes())
    }

    /// Consensus parameters of the sidechain.
    pub fn chain_params(&self, sidechain: Arc<dyn Sidechain>) -> ChainParams {
        let scruple = NetworkParams::for_network(self.network);
        ChainParams::new(
            self.magic(),
            CompactTarget::from_consensus(scruple.initial_target_bits),
            CompactTarget::from_consensus(scruple.max_target_bits),
            self.block_time,
            sidechain,
        )
    }
}

/// The sidechain database failed.
#[derive(Debug)]
pub struct DbError(Box<redb::Error>);

impl<E: Into<redb::Error>> From<E> for DbError {
    fn from(e: E) -> Self {
        Self(Box::new(e.into()))
    }
}

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "sidechain database: {}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_block_time_is_another_chain() {
        let chain = |block_time| Config {
            node: ScrupleNode::new(None, Some("/nonexistent".into())),
            network: Network::Devnet,
            slot: 1,
            block_time,
        };
        let ten_minutes = chain(DEFAULT_BLOCK_TIME_SECS);
        assert_eq!(
            ten_minutes.chain_id(),
            blake3_domain(b"bitscruple-chain-id-v1", b"devnet/1"),
            "the default is not part of the id"
        );
        assert_ne!(chain(10).chain_id(), ten_minutes.chain_id());
        assert_ne!(chain(10).chain_id(), chain(11).chain_id());
        assert_ne!(chain(10).magic(), ten_minutes.magic());
    }
}
