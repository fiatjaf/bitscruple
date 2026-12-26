use crate::error::ConsensusError;
use crate::params::{check_genesis_hash, ChainParams};
use bitcoin::block::Header;
use bitcoin::hashes::Hash;
use bitcoin::{CompactTarget, Target};
use rbitcoin_primitives::Height;
pub use rbitcoin_primitives::{median_time_past_times, MedianWindow};

/// Parent header facts for [`check_header`]. Copied so a height above zero can
/// use the same parent for linkage and for the work calculation.
#[derive(Clone, Copy)]
pub struct ParentHeader {
    pub hash: [u8; 32],
    pub time: u32,
    pub bits: CompactTarget,
}

/// Header rules from the header bytes plus caller facts. No datadir.
///
/// `mtp_times` ends at the parent (up to 11 timestamps). `grandparent_time` is of
/// the header at [`ChainParams::grandparent_height`].
///
/// On success the value is that parent median, sorted once. Genesis has no
/// parent window and returns `0`.
pub fn check_header(
    params: &ChainParams,
    height: Height,
    header: &Header,
    hash: [u8; 32],
    parent: Option<ParentHeader>,
    mtp_times: &[u32],
    grandparent_time: Option<u32>,
) -> Result<u32, ConsensusError> {
    let hash_bh = bitcoin::BlockHash::from_byte_array(hash);
    if height.0 == 0 {
        if !check_genesis_hash(params, hash_bh) {
            return Err(ConsensusError::BadHeader("genesis hash mismatch"));
        }
        let expected = crate::params::genesis_block(params).header.bits;
        if header.bits != expected {
            return Err(ConsensusError::BadHeader("incorrect proof of work bits"));
        }
        // Bitcoin's own genesis block, which was mined on Bitcoin.
        if !Target::from_compact(header.bits).is_met_by(hash_bh) {
            return Err(ConsensusError::InvalidPow);
        }
        return Ok(0);
    }

    let parent = parent.ok_or(ConsensusError::BadPrev)?;
    if parent.hash != header.prev_blockhash.to_byte_array() {
        return Err(ConsensusError::BadPrev);
    }
    let mtp = match MedianWindow::new(mtp_times) {
        Ok(times) => median_time_past_times(times),
        Err(_) => {
            crate::trust::soften_at(
                Some(height.0),
                ConsensusError::BadHeader("empty median time"),
            )?;
            0
        }
    };
    let mtp_failed = header.time <= mtp;
    if mtp_failed {
        crate::trust::soften_at(
            Some(height.0),
            ConsensusError::BadHeader("timestamp <= median-time-past"),
        )?;
    }
    if let Err(e) = check_header_version_and_future_time(header) {
        crate::trust::soften_at(Some(height.0), e)?;
    }

    let expected = next_work_bits(params, height.0, parent.bits, parent.time, grandparent_time)
        .ok_or(ConsensusError::BadHeader("missing grandparent header"))?;
    if header.bits != expected {
        return Err(ConsensusError::BadHeader("incorrect proof of work bits"));
    }
    pow_hash_meets_target(hash, header.bits, params)?;
    // A waived median comparison still returns the window it checked. `0` is
    // only the empty-window case above. Callers use this as the next cutoff.
    Ok(mtp)
}

/// Validate header linkage, MTP, difficulty bits, and proof-of-work.
pub fn validate_header_on_parent(
    params: &ChainParams,
    height: Height,
    header: &Header,
    parent_mtp: u32,
    expected_bits: CompactTarget,
    hash: [u8; 32],
) -> Result<(), ConsensusError> {
    if header.time <= parent_mtp {
        crate::trust::soften_at(
            Some(height.0),
            ConsensusError::BadHeader("timestamp <= median-time-past"),
        )?;
    }
    if let Err(e) = check_header_version_and_future_time(header) {
        crate::trust::soften_at(Some(height.0), e)?;
    }
    if header.bits != expected_bits {
        return Err(ConsensusError::BadHeader("incorrect proof of work bits"));
    }
    pow_hash_meets_target(hash, header.bits, params)?;
    Ok(())
}

/// POW vs a **caller-computed** header hash (no second SHA256d).
/// The hash itself proves nothing: a merge-mining proof has to back it.
pub fn pow_hash_meets_target(
    hash: [u8; 32],
    bits: CompactTarget,
    params: &ChainParams,
) -> Result<(), ConsensusError> {
    if Target::from_compact(bits) > params.pow_limit {
        return Err(ConsensusError::BadHeader("target above pow limit"));
    }
    let hash = bitcoin::BlockHash::from_byte_array(hash);
    if !params.sidechain.check_pow(&[(hash, bits)]) {
        return Err(ConsensusError::InvalidPow);
    }
    Ok(())
}

/// Core `MAX_FUTURE_BLOCK_TIME`: how far past the node clock a block time may be.
pub const MAX_FUTURE_BLOCK_TIME: u64 = 2 * 60 * 60;

/// Core `time-too-new`: `time` is more than [`MAX_FUTURE_BLOCK_TIME`] past `now`.
pub fn time_too_new(time: u32, now: u64) -> bool {
    u64::from(time) > now.saturating_add(MAX_FUTURE_BLOCK_TIME)
}

/// The lowest `nVersion` that BIP34, BIP66 and BIP65 leave.
pub const MIN_BLOCK_VERSION: i32 = 4;

/// The `nVersion` floor and the 2-hour future-time cap (wall clock).
///
/// Core `ContextualCheckBlockHeader`. Assemble uses this instead of a second
/// `validate_header` (MTP walk + header rehash).
pub fn check_header_version_and_future_time(header: &Header) -> Result<(), ConsensusError> {
    if time_too_new(header.time, crate::clock::current_now()) {
        return Err(ConsensusError::BadHeader("timestamp too far in future"));
    }
    let ver = header.version.to_consensus();
    if ver < MIN_BLOCK_VERSION {
        return Err(ConsensusError::BadVersion(ver));
    }
    Ok(())
}

/// Whether every header has the work that it claims.
pub fn headers_pow_ok(params: &ChainParams, headers: &[Header]) -> bool {
    let claims: Vec<_> = headers.iter().map(|h| (h.block_hash(), h.bits)).collect();
    params.sidechain.check_pow(&claims)
}

/// Expected `nBits` for the header at `height`, from its parent and the time of
/// the header at [`ChainParams::grandparent_height`]. `None` if that is missing.
pub fn next_work_bits(
    params: &ChainParams,
    height: u32,
    prev_bits: CompactTarget,
    prev_time: u32,
    grandparent_time: Option<u32>,
) -> Option<CompactTarget> {
    if height == 0 {
        return None;
    }
    if params.grandparent_height(height).is_none() {
        return Some(params.initial_bits);
    }
    let solve_time = i64::from(prev_time) - i64::from(grandparent_time?);
    Some(crate::sidechain::next_bits(
        params.block_time,
        params.max_bits,
        prev_bits,
        solve_time,
    ))
}
