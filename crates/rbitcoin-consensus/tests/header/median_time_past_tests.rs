use bitcoin::block::Version;
use bitcoin::hashes::Hash;
use bitcoin::{CompactTarget, Target};
use rbitcoin_consensus::error::ConsensusError;
use rbitcoin_consensus::header::*;
use rbitcoin_consensus::params::ChainParams;
use rbitcoin_primitives::Height;

fn difficulty_float(bits: u32) -> f64 {
    Target::from_compact(CompactTarget::from_consensus(bits)).difficulty_float()
}

#[test]
fn max_target_bits_are_difficulty_one() {
    assert_eq!(difficulty_float(0x1d00_ffff), 1.0);
}

/// Bitcoin block 32256's `nBits`.
#[test]
fn mainnet_32256_difficulty_is_frozen() {
    assert_eq!(difficulty_float(0x1d00_d86a), 1.1828995343128408);
}

#[test]
fn validate_header_on_parent_uses_the_caller_digest() {
    let params = ChainParams::fake();
    let mut header = rbitcoin_consensus::params::genesis_block(&params).header;
    header.version = Version::from_consensus(4);
    header.time = 1_700_000_000;
    header.bits = CompactTarget::from_consensus(rbitcoin_consensus::REGTEST_POW_BITS);
    header.nonce = 0;
    rbitcoin_consensus::grind_regtest_pow(&mut header);
    let hash = header.block_hash().to_byte_array();
    rbitcoin_consensus::clock::with_now(1_700_000_000, || {
        validate_header_on_parent(&params, Height(1), &header, 0, header.bits, hash).unwrap();
        let err =
            validate_header_on_parent(&params, Height(1), &header, 0, header.bits, [0xff; 32])
                .unwrap_err();
        assert!(matches!(err, ConsensusError::InvalidPow), "{err:?}");
        let err = validate_header_on_parent(
            &params,
            Height(1),
            &header,
            0,
            CompactTarget::from_consensus(0x1d00_ffff),
            hash,
        )
        .unwrap_err();
        assert!(
            matches!(err, ConsensusError::BadHeader(s) if s.contains("proof of work bits")),
            "{err:?}"
        );
    });
}

#[test]
fn pow_hash_meets_target_meet_miss_and_limit() {
    let rt = ChainParams::fake();
    let easy = CompactTarget::from_consensus(rbitcoin_consensus::REGTEST_POW_BITS);
    pow_hash_meets_target([0u8; 32], easy, &rt).unwrap();
    let hard = CompactTarget::from_consensus(0x1d00_ffff);
    let miss = pow_hash_meets_target([0xff; 32], hard, &rt).unwrap_err();
    assert!(matches!(miss, ConsensusError::InvalidPow), "{miss:?}");
    let harder = ChainParams::new(rt.magic, hard, hard, rt.block_time, rt.sidechain.clone());
    let err = pow_hash_meets_target([0u8; 32], easy, &harder).unwrap_err();
    assert!(
        matches!(err, ConsensusError::BadHeader(s) if s.contains("pow limit")),
        "{err:?}"
    );
}

#[test]
fn mtp_times_picks_middle_of_sorted() {
    assert_eq!(
        median_time_past_times(MedianWindow::new(&[3, 1, 2]).unwrap()),
        2
    );
    assert_eq!(
        median_time_past_times(MedianWindow::new(&[10]).unwrap()),
        10
    );
    // Even length: Core takes sorted[len/2] (upper middle).
    assert_eq!(
        median_time_past_times(MedianWindow::new(&[1, 2, 3, 4]).unwrap()),
        3
    );
}

#[test]
fn check_header_rejects_without_a_store() {
    let params = ChainParams::fake();
    let genesis = rbitcoin_consensus::params::genesis_block(&params);
    let mut bad = genesis.header;
    bad.nonce = bad.nonce.wrapping_add(1);
    let err = check_header(
        &params,
        Height(0),
        &bad,
        bad.block_hash().to_byte_array(),
        None,
        &[],
        None,
    )
    .unwrap_err();
    assert!(
        matches!(err, ConsensusError::BadHeader(s) if s.contains("genesis")),
        "{err:?}"
    );

    let parent = ParentHeader {
        hash: [1u8; 32],
        time: genesis.header.time,
        bits: genesis.header.bits,
    };
    let mut child = genesis.header;
    child.version = Version::from_consensus(4);
    child.time = parent.time + 1;
    let missing = check_header(
        &params,
        Height(1),
        &child,
        [0xff; 32],
        None,
        &[parent.time],
        None,
    )
    .unwrap_err();
    assert!(matches!(missing, ConsensusError::BadPrev), "{missing:?}");

    child.prev_blockhash = bitcoin::BlockHash::from_byte_array([2u8; 32]);
    let bad_prev = check_header(
        &params,
        Height(1),
        &child,
        [0xff; 32],
        Some(parent),
        &[parent.time],
        None,
    )
    .unwrap_err();
    assert!(matches!(bad_prev, ConsensusError::BadPrev), "{bad_prev:?}");

    child.prev_blockhash = bitcoin::BlockHash::from_byte_array(parent.hash);
    child.time = parent.time;
    let mtp = check_header(
        &params,
        Height(1),
        &child,
        [0xff; 32],
        Some(parent),
        &[parent.time],
        None,
    )
    .unwrap_err();
    assert!(
        matches!(mtp, ConsensusError::BadHeader(s) if s.contains("median-time-past")),
        "{mtp:?}"
    );

    child.time = parent.time + 1;
    child.bits = CompactTarget::from_consensus(0x1d00_eeee);
    let bits = check_header(
        &params,
        Height(1),
        &child,
        [0xff; 32],
        Some(parent),
        &[parent.time],
        None,
    )
    .unwrap_err();
    assert!(
        matches!(bits, ConsensusError::BadHeader(s) if s.contains("proof of work bits")),
        "{bits:?}"
    );

    child.bits = params.initial_bits;
    let pow = check_header(
        &params,
        Height(1),
        &child,
        [0xff; 32],
        Some(parent),
        &[parent.time],
        None,
    )
    .unwrap_err();
    assert!(matches!(pow, ConsensusError::InvalidPow), "{pow:?}");

    let retarget = check_header(
        &params,
        Height(3),
        &child,
        [0xff; 32],
        Some(parent),
        &[parent.time],
        None,
    )
    .unwrap_err();
    assert!(
        matches!(retarget, ConsensusError::BadHeader(s) if s.contains("missing grandparent")),
        "{retarget:?}"
    );
}

#[test]
fn check_header_returns_the_median_it_checked() {
    let params = ChainParams::fake();
    let genesis = rbitcoin_consensus::params::genesis_block(&params);
    let genesis_mtp = check_header(
        &params,
        Height(0),
        &genesis.header,
        genesis.block_hash().to_byte_array(),
        None,
        &[],
        None,
    )
    .unwrap();
    assert_eq!(genesis_mtp, 0);

    let parent_time = genesis.header.time;
    let block = rbitcoin_consensus::fake_scruple::mine_empty_regtest(
        genesis.block_hash(),
        parent_time + 1,
        1,
    );
    let times = [parent_time, parent_time - 1, parent_time + 2];
    let mtp = check_header(
        &params,
        Height(1),
        &block.header,
        block.block_hash().to_byte_array(),
        Some(ParentHeader {
            hash: genesis.block_hash().to_byte_array(),
            time: parent_time,
            bits: genesis.header.bits,
        }),
        &times,
        None,
    )
    .unwrap();
    assert_eq!(
        mtp,
        median_time_past_times(MedianWindow::new(&times).unwrap())
    );
    assert_eq!(mtp, parent_time);
}

/// A waived median check still returns the window. `0` would make a later
/// locktime look non-final.
#[test]
fn waived_median_keeps_the_window() {
    let params = ChainParams::fake();
    let genesis = rbitcoin_consensus::params::genesis_block(&params);
    let parent_time = genesis.header.time;
    let mut block = rbitcoin_consensus::fake_scruple::mine_empty_regtest(
        genesis.block_hash(),
        parent_time + 1,
        1,
    );
    block.header.time = parent_time;
    // The timestamp is in the header hash. Meet the target again so the only
    // fault under the collector is the median comparison.
    for _ in 0..10_000 {
        if block.header.validate_pow(block.header.target()).is_ok() {
            break;
        }
        block.header.nonce = block.header.nonce.wrapping_add(1);
    }
    assert!(
        block.header.validate_pow(block.header.target()).is_ok(),
        "fixture must meet proof-of-work"
    );
    let _guard = rbitcoin_consensus::TrustCollect::enter();
    let mtp = check_header(
        &params,
        Height(1),
        &block.header,
        block.block_hash().to_byte_array(),
        Some(ParentHeader {
            hash: genesis.block_hash().to_byte_array(),
            time: parent_time,
            bits: genesis.header.bits,
        }),
        &[parent_time],
        None,
    )
    .expect("waived median still returns");
    assert_eq!(mtp, parent_time);
    let warns = rbitcoin_consensus::drain_warnings();
    assert!(
        warns.iter().any(|(_, e)| matches!(
            e,
            ConsensusError::BadHeader(s) if *s == "timestamp <= median-time-past"
        )),
        "{warns:?}"
    );
}

#[test]
fn check_header_version_and_future_time_regtest() {
    let params = ChainParams::fake();
    let mut h = rbitcoin_consensus::params::genesis_block(&params).header;
    h.version = Version::from_consensus(1);
    rbitcoin_consensus::clock::with_now(1_700_000_000, || {
        h.time = 1_700_000_000;
        let err = check_header_version_and_future_time(&h).unwrap_err();
        assert!(matches!(err, ConsensusError::BadVersion(1)), "{err:?}");
        h.version = Version::from_consensus(4);
        h.time = 1_700_000_000 + 3 * 60 * 60;
        let err = check_header_version_and_future_time(&h).unwrap_err();
        assert!(
            matches!(err, ConsensusError::BadHeader(s) if s.contains("future")),
            "{err:?}"
        );
        h.time = 1_700_000_000 + 60 * 60;
        check_header_version_and_future_time(&h).unwrap();
    });
}

#[test]
fn h8_timestamp_exactly_two_hours_accepts_plus_one_rejects() {
    let params = ChainParams::fake();
    let mut h = rbitcoin_consensus::params::genesis_block(&params).header;
    h.version = Version::from_consensus(4);
    rbitcoin_consensus::clock::with_now(1_700_000_000, || {
        h.time = 1_700_000_000 + 2 * 60 * 60;
        check_header_version_and_future_time(&h).unwrap();
        h.time = 1_700_000_000 + 2 * 60 * 60 + 1;
        let err = check_header_version_and_future_time(&h).unwrap_err();
        assert!(
            matches!(err, ConsensusError::BadHeader(s) if s.contains("future")),
            "{err:?}"
        );
    });
}

#[test]
fn h9_version_is_at_least_4_from_the_start() {
    let mut h = rbitcoin_consensus::params::genesis_block(&ChainParams::fake()).header;
    rbitcoin_consensus::clock::with_now(1_700_000_000, || {
        h.time = 1_700_000_000;
        h.version = Version::from_consensus(3);
        let err = check_header_version_and_future_time(&h).unwrap_err();
        assert!(matches!(err, ConsensusError::BadVersion(3)), "{err:?}");
        h.version = Version::from_consensus(4);
        check_header_version_and_future_time(&h).unwrap();
    });
}

/// The first two blocks have the initial bits. Then the time between the
/// parent and its own parent decides.
#[test]
fn next_work_follows_the_parents_solve_time() {
    let fake = ChainParams::fake();
    let initial = CompactTarget::from_consensus(0x1e0f_ffff);
    let max = CompactTarget::from_consensus(0x1f7f_ffff);
    let params = ChainParams::new(fake.magic, initial, max, 600, fake.sidechain);
    let t = 1_000_000;
    let next = |height, prev, solve_time: u32| {
        let grandparent = params.grandparent_height(height).map(|_| t - solve_time);
        next_work_bits(&params, height, prev, t, grandparent)
    };
    assert_eq!(next(0, initial, 600), None);
    for height in [1, 2] {
        assert_eq!(next(height, max, 1), Some(initial));
    }
    assert_eq!(next(3, initial, 600), Some(initial));
    let (fast, slow) = (
        next(3, initial, 1).unwrap(),
        next(3, initial, 6_000).unwrap(),
    );
    assert!(Target::from_compact(fast) < Target::from_compact(initial));
    assert!(Target::from_compact(slow) > Target::from_compact(initial));
    assert_eq!(next(3, max, 6_000), Some(max));
    assert_eq!(next_work_bits(&params, 3, initial, t, None), None);
}
