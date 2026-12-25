//! A Bitcoin sidechain of scruple, pegged to one of its drivechain slots.
//!
//! `rbitcoin_consensus::sidechain` has the rules that only need the block. This crate has those
//! that need scruple's chain, which it follows over the RPC of a scruple node:
//!
//! - [`mirror`]: scruple's best chain, reduced to block hashes and what happened to our slot.
//! - [`rules`]: merge-mining proofs, and the deposits a coinbase has to pay.
//! - [`pegout`]: which burned coins scruple still has to pay, and in which bundle.
//! - [`node`]: what the RPC serves, and following scruple's reorgs.

pub mod mirror;
pub mod node;
pub mod pegout;
pub mod rules;

use std::path::PathBuf;

use bitcoin::CompactTarget;
use rbitcoin_consensus::sidechain::SidechainParams;
use rbitcoin_consensus::ChainParams;
use rbitcoin_primitives::Network;
use scruple::crypto::blake3_domain;
use scruple::params::{Network as ScrupleNetwork, NetworkParams};

pub use node::Node;

/// Drivechain slots on scruple.
pub const SLOTS: u8 = scruple::drivechain::SLOTS as u8;

/// Where the scruple node is, and which of its slots is ours.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub network: ScrupleNetwork,
    pub slot: u8,
    /// `host:port` of the scruple node's RPC server.
    pub rpc_addr: String,
    /// The scruple node's data directory, which has the RPC cookie.
    pub data_dir: PathBuf,
}

impl Config {
    /// Defaults are those of a scruple node on this machine.
    pub fn new(
        network: Network,
        slot: u8,
        rpc_addr: Option<String>,
        data_dir: Option<PathBuf>,
    ) -> Result<Self, String> {
        let network = scruple_network(network);
        if slot >= SLOTS {
            return Err(format!("slot must be 0 to {}", SLOTS - 1));
        }
        let port = NetworkParams::for_network(network).default_rpc_port;
        Ok(Self {
            network,
            slot,
            rpc_addr: rpc_addr.unwrap_or_else(|| format!("127.0.0.1:{port}")),
            data_dir: data_dir.unwrap_or_else(|| scruple::paths::default_data_dir(network)),
        })
    }

    pub fn call(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        // The cookie changes whenever the scruple node restarts.
        let cookie = scruple::rpc::read_rpc_cookie(&self.data_dir)?;
        let timeout = Some(std::time::Duration::from_secs(60));
        scruple::rpc::call_rpc_with_timeout(&self.rpc_addr, method, params, Some(&cookie), timeout)
            .map_err(|e| format!("scruple node: {method}: {e}"))
    }

    pub fn chain_id(&self) -> [u8; 32] {
        id(b"bitscruple-chain-id-v1", self.network, self.slot)
    }
}

/// The scruple network whose coins our network has.
pub fn scruple_network(network: Network) -> ScrupleNetwork {
    match network {
        Network::Mainnet => ScrupleNetwork::Mainnet,
        Network::Regtest => ScrupleNetwork::Devnet,
    }
}

fn id(domain: &[u8], network: ScrupleNetwork, slot: u8) -> [u8; 32] {
    blake3_domain(domain, format!("{}/{slot}", network.as_str()).as_bytes())
}

/// Consensus parameters of the sidechain in a slot.
pub fn chain_params(base: ChainParams, network: ScrupleNetwork, slot: u8) -> ChainParams {
    let scruple = NetworkParams::for_network(network);
    let magic = id(b"bitscruple-magic-v1", network, slot);
    base.into_sidechain(SidechainParams {
        magic: [magic[0], magic[1], magic[2], magic[3]],
        initial_bits: CompactTarget::from_consensus(scruple.initial_target_bits),
        max_bits: CompactTarget::from_consensus(scruple.max_target_bits),
    })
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
