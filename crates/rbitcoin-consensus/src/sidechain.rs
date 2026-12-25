//! What makes this chain a scruple sidechain instead of Bitcoin.
//!
//! Blocks, headers, transactions and scripts are Bitcoin's, byte for byte. These rules differ:
//!
//! - **Proof of work:** a header's own hash proves nothing. A scruple header that commits to it
//!   does (merge-mining). That proof isn't part of the block: it travels and is stored next to
//!   the 80-byte header, so everything that reads Bitcoin blocks keeps working.
//! - **Difficulty:** adjusted at every block ([`next_bits`]).
//! - **No subsidy:** coins only enter by being deposited in our drivechain slot on scruple. A
//!   coinbase starts with the outputs of the deposits made since its parent, and gets the fees.
//! - **Peg-outs:** an output with a [`withdrawal`] script burns its coins here, and scruple pays
//!   them to the address in it.
//!
//! This crate only knows the parts that need nothing from scruple. The rest is behind
//! [`Sidechain`], which `rbitcoin-scruple` implements. It is installed once per process because
//! proofs arrive in the wire codec, far from any chain parameters.

use std::sync::{Arc, OnceLock};

use bitcoin::block::Header;
use bitcoin::hashes::Hash;
use bitcoin::{Block, BlockHash, CompactTarget, ScriptBuf, Target};

use crate::error::ConsensusError;

/// Sidechain constants in [`crate::ChainParams`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidechainParams {
    /// P2P message start, different for each scruple network and slot.
    pub magic: [u8; 4],
    /// Target of the first blocks.
    pub initial_bits: CompactTarget,
    /// Easiest target.
    pub max_bits: CompactTarget,
}

/// Seconds between blocks that the difficulty aims at.
pub const BLOCK_TIME_SECS: u32 = 600;

/// A block that is this much late makes the next one twice as easy. 36 blocks: about as quick as
/// scruple's own 60-block LWMA.
pub const HALF_LIFE_SECS: i64 = 36 * BLOCK_TIME_SECS as i64;

/// Largest merge-mining proof of a header, so that 2,000 of them fit in a `headers` message.
pub const MAX_PROOF_BYTES: usize = 1_900;

/// The block refers to a scruple block that our scruple node doesn't have yet. Not a verdict on
/// the block: it is retried, like one with a time in the future.
pub const MAIN_REF_UNKNOWN: &str = "main-ref-unknown";

/// The block refers to a scruple block that isn't in scruple's best chain. It is marked invalid,
/// and reconsidered if scruple reorgs to it.
pub const MAIN_REF_INACTIVE: &str = "main-ref-inactive";

/// The rules that need a scruple node.
pub trait Sidechain: Send + Sync {
    /// Remember a proof somebody sent for a header. It isn't checked until [`Self::check_pow`].
    fn offer_proof(&self, hash: BlockHash, proof: &[u8]);

    /// The valid proof of a header we accepted.
    fn proof(&self, hash: BlockHash) -> Option<Vec<u8>>;

    /// Whether every header is backed by a proof that meets its own target.
    fn check_pow(&self, headers: &[(BlockHash, CompactTarget)]) -> bool;

    /// Whether scruple can pay an output with a [`withdrawal`] script.
    fn withdrawal_ok(&self, version: u8, sat: u64) -> bool;

    /// Check the deposits and fees that a block's coinbase pays, and its peg-outs. The parent
    /// is in the chain that the block extends.
    fn check_block(&self, block: &Block, fees: i64) -> Result<(), ConsensusError>;
}

static INSTALLED: OnceLock<Arc<dyn Sidechain>> = OnceLock::new();

/// Make this process a sidechain node. False if it was one already.
pub fn install(sidechain: Arc<dyn Sidechain>) -> bool {
    INSTALLED.set(sidechain).is_ok()
}

/// `None` in a plain Bitcoin node, which only the test suites run.
pub fn get() -> Option<&'static dyn Sidechain> {
    INSTALLED.get().map(|s| &**s)
}

/// Whether every header meets the target it claims.
pub fn headers_pow_ok(headers: &[Header]) -> bool {
    match get() {
        Some(sidechain) => {
            let claims: Vec<_> = headers.iter().map(|h| (h.block_hash(), h.bits)).collect();
            sidechain.check_pow(&claims)
        }
        None => headers.iter().all(|h| h.validate_pow(h.target()).is_ok()),
    }
}

/// [`headers_pow_ok`] for a header whose hash is known.
pub fn hash_pow_ok(hash: BlockHash, bits: CompactTarget) -> bool {
    match get() {
        Some(sidechain) => sidechain.check_pow(&[(hash, bits)]),
        None => Target::from_compact(bits).is_met_by(hash),
    }
}

/// The target after a parent with `prev_bits` that took `solve_time` seconds, which may be
/// negative. This is the relative form of ASERT: `target *= 2^((solve_time - 600) / half_life)`.
/// Consecutive steps telescope, so false timestamps cancel out with the next honest one.
pub fn next_bits(
    params: &SidechainParams,
    prev_bits: CompactTarget,
    solve_time: i64,
) -> CompactTarget {
    // Fixed point with 16 fractional bits. More than 2^±64 at once makes no difference.
    let exponent = ((solve_time - i64::from(BLOCK_TIME_SECS)) * 65_536)
        .div_euclid(HALF_LIFE_SECS)
        .clamp(-(64 << 16), 64 << 16);
    let whole = exponent >> 16;
    let frac = (exponent & 0xffff) as u128;
    // 2^frac by the cubic of BCH's aserti3-2d, off by less than 0.013%.
    let factor = 65_536
        + ((195_766_423_245_049 * frac
            + 971_821_376 * frac * frac
            + 5_127 * frac * frac * frac
            + (1 << 47))
            >> 48);

    let max = Target::from_compact(params.max_bits);
    let raw = prev_bits.to_consensus();
    let value = u128::from(raw & 0x007f_ffff) * factor;
    // The target is value * 2^shift.
    let shift = 8 * (i64::from(raw >> 24) - 3) + whole - 16;
    let (value, shift) = if shift < 0 {
        (value.checked_shr((-shift) as u32).unwrap_or(0), 0)
    } else {
        (value, shift as usize)
    };
    let value = value.max(1);
    if 128 - value.leading_zeros() as usize + shift > 256 {
        return params.max_bits;
    }
    let mut target = [0u8; 32];
    for bit in (0..128).filter(|bit| value >> bit & 1 == 1) {
        target[31 - (bit + shift) / 8] |= 1 << ((bit + shift) % 8);
    }
    Target::from_be_bytes(target).min(max).to_compact_lossy()
}

/// What a peg-out pushes after `OP_RETURN`: this tag, then the scruple address as its version
/// and hash. The output's value is what scruple pays, and an `OP_RETURN` already burns it.
const WITHDRAWAL_TAG: &[u8; 7] = b"scruple";
const WITHDRAWAL_LEN: u8 = 7 + 1 + 32;

/// The script that pegs out to a scruple address.
pub fn withdrawal_script(version: u8, hash: &[u8; 32]) -> ScriptBuf {
    let opcodes = [rbitcoin_primitives::OP_RETURN, WITHDRAWAL_LEN];
    ScriptBuf::from_bytes([&opcodes, WITHDRAWAL_TAG.as_slice(), &[version], hash].concat())
}

/// The scruple address (version and hash) that a script pegs out to.
pub fn withdrawal(script: &[u8]) -> Option<(u8, [u8; 32])> {
    let address = script
        .strip_prefix(&[rbitcoin_primitives::OP_RETURN, WITHDRAWAL_LEN])?
        .strip_prefix(WITHDRAWAL_TAG)?;
    let (version, hash) = address.split_first()?;
    Some((*version, hash.try_into().ok()?))
}

/// Marks a deposit destination that isn't a taproot key. The next byte is the kind.
const DESTINATION_TAG: &[u8; 11] = b"bitscruple\0";

/// The script that a deposit pays here. Its 32-byte destination on scruple is a taproot output
/// key, or a tagged 20-byte hash for the older kinds of address.
pub fn deposit_script(destination: &[u8; 32]) -> ScriptBuf {
    let (tag, rest) = destination.split_at(DESTINATION_TAG.len());
    let hash = &rest[1..];
    let parts: [&[u8]; 3] = match (tag == DESTINATION_TAG, rest[0]) {
        (true, 0) => [&rbitcoin_primitives::P2WPKH_PREFIX, hash, &[]],
        (true, 1) => [
            &rbitcoin_primitives::P2PKH_PREFIX,
            hash,
            &rbitcoin_primitives::P2PKH_SUFFIX,
        ],
        (true, 2) => [&rbitcoin_primitives::P2SH_PREFIX, hash, &[0x87]],
        _ => [&rbitcoin_primitives::P2TR_PREFIX, destination, &[]],
    };
    ScriptBuf::from_bytes(parts.concat())
}

/// The destination on scruple that deposits to a script. `None` for the kinds that don't fit in
/// 32 bytes, such as P2WSH.
pub fn deposit_destination(script: &ScriptBuf) -> Option<[u8; 32]> {
    let bytes = script.as_bytes();
    let tagged = |kind: u8, hash: &[u8]| {
        let mut destination = [0u8; 32];
        destination[..11].copy_from_slice(DESTINATION_TAG);
        destination[11] = kind;
        destination[12..].copy_from_slice(hash);
        destination
    };
    let destination = if script.is_p2tr() {
        bytes[2..].try_into().ok()?
    } else if script.is_p2wpkh() {
        tagged(0, &bytes[2..])
    } else if script.is_p2pkh() {
        tagged(1, &bytes[3..23])
    } else if script.is_p2sh() {
        tagged(2, &bytes[2..22])
    } else {
        return None;
    };
    // A taproot key could look like a tagged hash.
    (deposit_script(&destination) == *script).then_some(destination)
}

/// A block's reference to the scruple block up to which it includes deposits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MainRef {
    pub height: u32,
    pub hash: [u8; 32],
}

impl MainRef {
    /// The coinbase script: BIP34's block height, then the reference as a single push.
    pub fn coinbase_script(&self, block_height: u32) -> ScriptBuf {
        let mut script = crate::bip34_height_script(block_height);
        script.push(36);
        script.extend_from_slice(&self.height.to_le_bytes());
        script.extend_from_slice(&self.hash);
        ScriptBuf::from_bytes(script)
    }

    /// The reference in a block's coinbase. Whatever comes after it is up to the miner.
    pub fn of(block: &Block) -> Option<Self> {
        let script = block.txdata.first()?.input.first()?.script_sig.as_bytes();
        let height_push = match *script.first()? {
            // Heights up to 16 are a single opcode.
            0x51..=0x60 => 1,
            n @ 1..=5 => 1 + usize::from(n),
            _ => return None,
        };
        let rest = script.get(height_push..)?.strip_prefix(&[36])?.get(..36)?;
        let (height, hash) = rest.split_at(4);
        Some(Self {
            height: u32::from_le_bytes(height.try_into().ok()?),
            hash: hash.try_into().ok()?,
        })
    }
}

/// `hash` as the store has it.
pub fn block_hash(hash: [u8; 32]) -> BlockHash {
    BlockHash::from_byte_array(hash)
}
