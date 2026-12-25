use bitcoin::block::{Header, Version};
use bitcoin::hashes::Hash;
use bitcoin::{BlockHash, CompactTarget, Target, TxMerkleNode};
use rbitcoin_consensus::error::ConsensusError;
use rbitcoin_consensus::header::*;
use rbitcoin_consensus::params::ChainParams;
use rbitcoin_primitives::Height;

const PARENT_TIME: u32 = 1_714_800_000;
const PARENT_HASH: [u8; 32] = [7; 32];

/// Mainnet's rules with the regtest pow limit, so a header grinds in a few
/// hashes. The rules under test do not read the pow limit.
fn cheap(enforce_bip54: bool) -> ChainParams {
    ChainParams {
        pow_limit: Target::MAX_ATTAINABLE_REGTEST,
        enforce_bip54,
        ..ChainParams::mainnet()
    }
}

fn header_at(time: u32) -> Header {
    let mut h = Header {
        version: Version::from_consensus(4),
        prev_blockhash: BlockHash::from_byte_array(PARENT_HASH),
        merkle_root: TxMerkleNode::from_byte_array([9; 32]),
        time,
        bits: CompactTarget::from_consensus(rbitcoin_consensus::REGTEST_POW_BITS),
        nonce: 0,
    };
    rbitcoin_consensus::grind_regtest_pow(&mut h);
    h
}

/// The off-tip check for a header at `time` on a parent at [`PARENT_TIME`].
fn on_parent(
    params: &ChainParams,
    height: u32,
    time: u32,
    period_first: Option<PeriodFirst>,
) -> Result<(), ConsensusError> {
    let h = header_at(time);
    rbitcoin_consensus::clock::with_now(u64::from(PARENT_TIME), || {
        validate_header_on_parent(
            params,
            Height(height),
            &h,
            0,
            PARENT_TIME,
            period_first,
            h.bits,
            h.block_hash().to_byte_array(),
        )
    })
}

fn is_timewarp(err: &ConsensusError) -> bool {
    matches!(err, ConsensusError::BadHeader("time-timewarp-attack"))
        && rbitcoin_consensus::block_reject_reason(err) == "time-timewarp-attack"
}

fn first_at(time: u32) -> Option<PeriodFirst> {
    Some(PeriodFirst { time })
}

fn is_negative_interval(err: &ConsensusError) -> bool {
    matches!(err, ConsensusError::BadHeader("time-negative-interval"))
        && rbitcoin_consensus::block_reject_reason(err) == "time-negative-interval"
}

/// The header a period-edge rule reads. Every retargeting network reads the
/// ended period's first header at a retarget height. With BIP 54 the last
/// height of a period reads the first header of its own period.
#[test]
fn period_first_height_names_the_header_each_rule_reads() {
    let mainnet = ChainParams::mainnet();
    assert_eq!(mainnet.period_first_height(2016), Some(0));
    assert_eq!(mainnet.period_first_height(4032), Some(2016));
    for height in [0, 1, 2015, 2017, 4031] {
        assert_eq!(mainnet.period_first_height(height), None, "{height}");
    }
    let cleanup = cheap(true);
    assert_eq!(cleanup.period_first_height(2015), Some(0));
    assert_eq!(cleanup.period_first_height(2016), Some(0));
    assert_eq!(cleanup.period_first_height(4031), Some(2016));
    assert_eq!(cleanup.period_first_height(4032), Some(2016));
    for height in [0, 1, 2014, 2017, 4030] {
        assert_eq!(cleanup.period_first_height(height), None, "{height}");
    }
    let regtest = ChainParams::regtest();
    assert_eq!(
        regtest.period_first_height(144),
        None,
        "no retargeting, no BIP 54"
    );
    assert_eq!(regtest.period_first_height(143), None);
}

/// Core `MAX_TIMEWARP_BIP54`: a period's first header is at most two hours
/// before its parent.
#[test]
fn timewarp_floor_is_two_hours_before_the_parent_with_bip54() {
    let cleanup = cheap(true);
    on_parent(&cleanup, 2016, PARENT_TIME - 7200, None).expect("two hours before the parent");
    let err = on_parent(&cleanup, 4032, PARENT_TIME - 7201, None).unwrap_err();
    assert!(is_timewarp(&err), "{err:?}");
    on_parent(&cleanup, 2017, PARENT_TIME - 7201, first_at(0))
        .expect("only a period's first header");
    on_parent(&cheap(false), 2016, PARENT_TIME - 7201, None).expect("no floor without it");
}

/// BIP 54: the last header of a period is not before the period's first
/// header (`time-negative-interval`). Other heights have no such rule.
#[test]
fn period_last_header_is_not_before_the_period_first_with_bip54() {
    let cleanup = cheap(true);
    let first_time = PARENT_TIME + 100;
    let first = first_at(first_time);
    on_parent(&cleanup, 2015, first_time, first).expect("the first header's own time");
    for height in [2015, 4031] {
        let err = on_parent(&cleanup, height, first_time - 1, first).unwrap_err();
        assert!(is_negative_interval(&err), "{height}: {err:?}");
    }
    on_parent(&cleanup, 2014, first_time - 1, first).expect("only a period's last header");
    let err = on_parent(&cleanup, 2015, first_time, None).unwrap_err();
    assert!(
        matches!(
            err,
            ConsensusError::BadHeader("missing retarget first header")
        ),
        "{err:?}"
    );
    let plain = cheap(false);
    on_parent(&plain, 2015, first_time - 1, first).expect("no such rule without it");
    on_parent(&plain, 2015, first_time - 1, None).expect("and reads no first header");
}

/// The confirm path (`check_header`) applies both period-edge rules.
#[test]
fn check_header_applies_both_bip54_time_rules() {
    let cleanup = cheap(true);
    let limit = cleanup.pow_limit.to_compact_lossy();
    let check = |height: u32, time: u32, first_time: u32| {
        let h = header_at(time);
        rbitcoin_consensus::clock::with_now(u64::from(PARENT_TIME), || {
            check_header(
                &cleanup,
                Height(height),
                &h,
                h.block_hash().to_byte_array(),
                Some(ParentHeader {
                    hash: PARENT_HASH,
                    time: PARENT_TIME,
                    bits: limit,
                }),
                &[PARENT_TIME - 10_000; 11],
                first_at(first_time),
                |_| Some(limit),
            )
        })
    };
    let two_weeks_ago = PARENT_TIME - 1_209_600;
    let err = check(2016, PARENT_TIME - 7201, two_weeks_ago).unwrap_err();
    assert!(is_timewarp(&err), "{err:?}");
    let err = check(2015, PARENT_TIME - 1, PARENT_TIME).unwrap_err();
    assert!(is_negative_interval(&err), "{err:?}");
    check(2015, PARENT_TIME, PARENT_TIME).expect("the first header's own time");
}
