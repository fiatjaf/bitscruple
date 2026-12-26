use std::sync::Arc;

use bitcoin::blockdata::constants;
use bitcoin::hashes::Hash;
use bitcoin::{Block, BlockHash, CompactTarget, Network, Target};

use crate::sidechain::Sidechain;

/// Static chain parameters for validation.
///
/// Which chain this is depends only on the scruple network and drivechain slot
/// it is pegged to. Those decide the fields here, and `sidechain` has the rules
/// that need scruple's chain.
#[derive(Debug, Clone)]
pub struct ChainParams {
    genesis: Arc<Block>,
    pub genesis_hash: BlockHash,
    /// Core's `ConnectBlock` returns before adding the genesis block's
    /// coinbase to the coin view, so its outputs are never spendable.
    pub genesis_coinbase_txid: [u8; 32],
    /// P2P message start, different for each scruple network and slot.
    pub magic: [u8; 4],
    /// Bits of the first two blocks.
    pub initial_bits: CompactTarget,
    /// Bits of the easiest target.
    pub max_bits: CompactTarget,
    /// Seconds between blocks that the difficulty aims at. Not 0.
    pub block_time: u32,
    /// The easiest target.
    pub pow_limit: Target,
    /// BIP 54 consensus cleanup, without its rules on the times of a difficulty
    /// period, which this chain doesn't have. A proposal that Bitcoin hasn't
    /// activated, so no chain has it.
    pub enforce_bip54: bool,
    /// The rules that need scruple.
    pub sidechain: Arc<dyn Sidechain>,
}

impl ChainParams {
    pub fn new(
        magic: [u8; 4],
        initial_bits: CompactTarget,
        max_bits: CompactTarget,
        block_time: u32,
        sidechain: Arc<dyn Sidechain>,
    ) -> Self {
        let genesis = constants::genesis_block(Network::Bitcoin);
        Self {
            genesis_hash: genesis.block_hash(),
            genesis_coinbase_txid: genesis.txdata[0].compute_txid().to_byte_array(),
            genesis: Arc::new(genesis),
            magic,
            initial_bits,
            max_bits,
            block_time,
            pow_limit: Target::from_compact(max_bits),
            enforce_bip54: false,
            sidechain,
        }
    }

    /// Start from another block than Bitcoin's genesis block. For comparisons with
    /// Bitcoin Core on its regtest.
    #[cfg(feature = "testutil")]
    pub fn with_genesis(mut self, genesis: Block) -> Self {
        self.genesis_hash = genesis.block_hash();
        self.genesis_coinbase_txid = genesis.txdata[0].compute_txid().to_byte_array();
        self.genesis = Arc::new(genesis);
        self
    }

    /// True for the genesis coinbase txid, which is never a coin.
    #[inline]
    pub fn is_genesis_coinbase(&self, txid: &[u8; 32]) -> bool {
        *txid == self.genesis_coinbase_txid
    }

    /// Height of the parent's parent of the block at `height`, whose time its
    /// difficulty depends on. `None` for the blocks that have the initial one.
    pub fn grandparent_height(&self, height: u32) -> Option<u32> {
        (height > 2).then(|| height - 2)
    }

    /// Coinbase maturity in blocks (Core default).
    pub fn coinbase_maturity(&self) -> u32 {
        100
    }
}

/// Verify height-0 block hash matches params genesis.
pub fn check_genesis_hash(params: &ChainParams, hash: BlockHash) -> bool {
    hash == params.genesis_hash
}

pub fn genesis_block(params: &ChainParams) -> Block {
    Block::clone(&params.genesis)
}
