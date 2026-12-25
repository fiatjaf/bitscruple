//! Focused consensus-rule coverage (rules we implement outside rust-bitcoin).
//!
//! Matrix: see `docs/consensus-tests.md`.

use bitcoin::hashes::Hash;
use bitcoin::{Amount, BlockHash, CompactTarget};
use rbitcoin_consensus::{genesis_block, ChainParams, ConsensusError, Milestone};
use rbitcoin_primitives::Height;
use rbitcoin_query::{
    accept_and_connect_block, confirm_wire_run, expected_next_bits, median_time_past,
    validate_header, ConfirmError, Query,
};
use rbitcoin_test::mine::{mine_regtest_block, regtest_genesis, spend_anyone_can_spend};
use rbitcoin_test::{pad_empty_from, TestDatadir};

fn regtest_q() -> (TestDatadir, Query, ChainParams) {
    let td = TestDatadir::new().unwrap();
    let q = Query::open_or_create_tiny(td.store_path()).unwrap();
    let params = ChainParams::regtest();
    (td, q, params)
}

fn connect_genesis(q: &Query, params: &ChainParams) {
    let g = regtest_genesis();
    accept_and_connect_block(q, params, Height::GENESIS, &g, Milestone::NONE).unwrap();
}

use rbitcoin_test::EmptySnap;

fn open_empty_snap(which: EmptySnap) -> (TestDatadir, Query) {
    let td = TestDatadir::new().unwrap();
    let (q, _) = rbitcoin_test::open_empty_regtest_snap(td.store_path(), which);
    (td, q)
}

fn pin_h6_pow_limit(q: &Query, params: &ChainParams, genesis: &bitcoin::Block) {
    let near = mine_regtest_block(genesis.block_hash(), genesis.header.time + 1, 1, vec![]);
    let mut tight = params.clone();
    tight.pow_limit = ChainParams::mainnet().pow_limit;
    let err = validate_header(q, &tight, Height(1), &near.header).unwrap_err();
    assert!(
        matches!(err, ConfirmError::Rules(ConsensusError::BadHeader(s)) if s.contains("pow limit")),
        "h6: {err:?}"
    );
}

fn pin_bip68_time_lock(
    q: &Query,
    params: &ChainParams,
    child_txid: bitcoin::Txid,
    mut tip: BlockHash,
    mut time: u32,
) {
    use bitcoin::transaction::Version as TxVersion;
    use bitcoin::Sequence;

    let create_h = q.tip_height().expect("tip").0;
    let coin_mtp = median_time_past(q, Height(create_h.saturating_sub(1))).unwrap();
    let type_flag = 1u32 << 22;
    let n = 2u32;
    let min_time = i64::from(coin_mtp) + ((n as i64) << 9) - 1;

    let mut csv_time = spend_anyone_can_spend(child_txid, 0, Amount::from_sat(48_0000_0000));
    csv_time.version = TxVersion::TWO;
    csv_time.input[0].sequence = Sequence::from_consensus(type_flag | n);

    let early_h = create_h + 1;
    let prev_mtp = median_time_past(q, Height(create_h)).unwrap();
    assert!(
        min_time >= i64::from(prev_mtp),
        "fixture: n=2 still locked at {early_h} min_time={min_time} prev_mtp={prev_mtp}"
    );
    let early = mine_regtest_block(tip, time + 600, early_h, vec![csv_time.clone()]);
    let err = accept_and_connect_block(q, params, Height(early_h), &early, Milestone::NONE);
    assert!(
        matches!(err, Err(ConfirmError::Rules(ConsensusError::BadTx(s))) if s.contains("nonfinal")),
        "bip68 time just short: {err:?}"
    );

    let mut next_h = early_h;
    loop {
        let mtp = median_time_past(q, q.tip_height().unwrap()).unwrap();
        if i64::from(mtp) > min_time {
            break;
        }
        if next_h > create_h + 20 {
            panic!("mtp never exceeded bip68 min_time={min_time} mtp={mtp} h={next_h}");
        }
        (tip, time) = pad_empty_from(q, params, tip, time, next_h, next_h);
        next_h += 1;
    }
    let ok_h = q.tip_height().unwrap().0 + 1;
    let ok = mine_regtest_block(tip, time + 600, ok_h, vec![csv_time]);
    accept_and_connect_block(q, params, Height(ok_h), &ok, Milestone::NONE)
        .expect("bip68 time after MTP clears");
}

#[test]
fn h8_rejects_timestamp_too_far_in_future() {
    let (_td, q, params) = regtest_q();
    connect_genesis(&q, &params);
    let g = regtest_genesis();
    // Far beyond 2h network-adjusted (we use wall clock) allowance.
    let far = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as u32)
        .unwrap_or(1_700_000_000)
        .saturating_add(3 * 60 * 60);
    let mut bad = mine_regtest_block(g.block_hash(), far, 1, vec![]);
    let expected = expected_next_bits(&q, &params, Height(1), far).unwrap();
    bad.header.bits = expected;
    let target = bitcoin::Target::from_compact(expected);
    for nonce in 0..u32::MAX {
        bad.header.nonce = nonce;
        if bad.header.validate_pow(target).is_ok() {
            break;
        }
    }
    let err = validate_header(&q, &params, Height(1), &bad.header).unwrap_err();
    assert!(
        matches!(err, ConfirmError::Rules(ConsensusError::BadHeader(s)) if s.contains("future")),
        "{err:?}"
    );
}

fn grind_pow(block: &mut bitcoin::Block) {
    let target = bitcoin::Target::from_compact(block.header.bits);
    for nonce in 0..u32::MAX {
        block.header.nonce = nonce;
        if block.header.validate_pow(target).is_ok() {
            return;
        }
    }
    panic!("failed to grind regtest pow");
}

fn pin_subsidy_interval_two_overlay() {
    let (_td, q, mut params) = regtest_q();
    params.overlay_subsidy_halving_interval(2);
    let g = regtest_genesis();
    accept_and_connect_block(&q, &params, Height::GENESIS, &g, Milestone::NONE).unwrap();
    let h1 = mine_regtest_block(g.block_hash(), g.header.time + 600, 1, vec![]);
    accept_and_connect_block(&q, &params, Height(1), &h1, Milestone::NONE)
        .expect("interval-1 empty still 50 BTC");
    assert_eq!(q.tip_height(), Some(Height(1)));

    let old_floor = mine_regtest_block(h1.block_hash(), h1.header.time + 599, 2, vec![]);
    let err = accept_and_connect_block(&q, &params, Height(2), &old_floor, Milestone::NONE);
    assert!(
        matches!(err, Err(ConfirmError::Rules(ConsensusError::BadBlock(s))) if s.contains("coinbase excess")),
        "50 BTC at interval must exceed the new 25 BTC floor: {err:?}"
    );

    let mut excess = mine_regtest_block(h1.block_hash(), h1.header.time + 601, 2, vec![]);
    excess.txdata[0].output[0].value = Amount::from_sat(25_0000_0000 + 1);
    rbitcoin_consensus::testutil::seal_merkle(&mut excess);
    grind_pow(&mut excess);
    let err = accept_and_connect_block(&q, &params, Height(2), &excess, Milestone::NONE);
    assert!(
        matches!(err, Err(ConfirmError::Rules(ConsensusError::BadBlock(s))) if s.contains("coinbase excess")),
        "subsidy+1 at new floor: {err:?}"
    );

    let mut h2 = mine_regtest_block(h1.block_hash(), h1.header.time + 600, 2, vec![]);
    h2.txdata[0].output[0].value = Amount::from_sat(25_0000_0000);
    rbitcoin_consensus::testutil::seal_merkle(&mut h2);
    grind_pow(&mut h2);
    accept_and_connect_block(&q, &params, Height(2), &h2, Milestone::NONE)
        .expect("first halving empty is 25 BTC");
    assert_eq!(q.tip_height(), Some(Height(2)));
}

#[test]
fn h7_rejects_header_hash_above_target() {
    let (_td, q, params) = {
        let td = TestDatadir::new().unwrap();
        let q = Query::open_or_create_tiny(td.store_path()).unwrap();
        let params = ChainParams::mainnet();
        (td, q, params)
    };
    let g = genesis_block(&params);
    accept_and_connect_block(&q, &params, Height::GENESIS, &g, Milestone::NONE).unwrap();
    let mut h = g.header;
    h.prev_blockhash = g.block_hash();
    h.time = g.header.time + 600;
    h.version = bitcoin::block::Version::from_consensus(4);
    h.nonce = 0;
    let expected = expected_next_bits(&q, &params, Height(1), h.time).unwrap();
    h.bits = expected;
    if h.validate_pow(bitcoin::Target::from_compact(h.bits))
        .is_ok()
    {
        h.nonce = h.nonce.wrapping_add(1);
    }
    let err = validate_header(&q, &params, Height(1), &h).unwrap_err();
    assert!(
        matches!(err, ConfirmError::Rules(ConsensusError::InvalidPow)),
        "expected InvalidPow, got {err:?}"
    );
}

/// Blocks `1..=spend_h` on regtest genesis; block `spend_h` spends block 1's coinbase.
fn run_spending_first_coinbase_at(spend_h: u32) -> Vec<(Height, bitcoin::Block)> {
    let g = regtest_genesis();
    let mut prev = g.block_hash();
    let mut time = g.header.time;
    let mut cb_txid = None;
    let mut run = Vec::with_capacity(spend_h as usize);
    for h in 1..=spend_h {
        time += 600;
        let txs = match cb_txid {
            Some(txid) if h == spend_h => {
                vec![spend_anyone_can_spend(
                    txid,
                    0,
                    Amount::from_sat(49_0000_0000),
                )]
            }
            _ => Vec::new(),
        };
        let b = mine_regtest_block(prev, time, h, txs);
        cb_txid.get_or_insert(b.txdata[0].compute_txid());
        prev = b.block_hash();
        run.push((Height(h), b));
    }
    run
}

#[test]
fn coinbase_maturity_holds_inside_one_confirm_batch() {
    let maturity = ChainParams::regtest().coinbase_maturity();
    for (spend_h, mature) in [(maturity, false), (maturity + 1, true)] {
        let (_td, q, params) = regtest_q();
        connect_genesis(&q, &params);
        let run = run_spending_first_coinbase_at(spend_h);
        let res = confirm_wire_run(&q, &params, Milestone::NONE, &run);
        if mature {
            res.expect("coinbase spent at created+100 in the same batch");
            assert_eq!(q.tip_height(), Some(Height(spend_h)));
        } else {
            assert!(
                matches!(res, Err(ConfirmError::Rules(ConsensusError::BadTx(s))) if s.contains("immature")),
                "coinbase spent at created+99 in the same batch: {res:?}"
            );
            assert_eq!(q.tip_height(), Some(Height::GENESIS));
        }
    }
}

/// A batch b0 (valid), b1 (spends a create of b2), b2 is rejected at write
/// after its Class A append and `tx.head` insert. b0 retried alone from the
/// archive connects without a second append, and b1 retried alone after it
/// is still a missing input with the tip at b0.
#[test]
fn archived_retry_after_a_rejected_write_still_rejects_the_forward_spend() {
    let (_td, q) = open_empty_snap(EmptySnap::H100);
    let params = ChainParams::regtest();
    let tip_blk = q.reconstruct_block_at_height(Height(100)).unwrap();
    let (tip, time) = (tip_blk.block_hash(), tip_blk.header.time);
    let b1 = q.reconstruct_block_at_height(Height(1)).unwrap();
    let parent = spend_anyone_can_spend(
        b1.txdata[0].compute_txid(),
        0,
        Amount::from_sat(49_0000_0000),
    );
    let child = spend_anyone_can_spend(parent.compute_txid(), 0, Amount::from_sat(48_0000_0000));
    let b0 = mine_regtest_block(tip, time + 600, 101, vec![]);
    let child_first = mine_regtest_block(b0.block_hash(), time + 1200, 102, vec![child]);
    let parent_second =
        mine_regtest_block(child_first.block_hash(), time + 1800, 103, vec![parent]);
    let creates = q.store().txs.count();
    let err = confirm_wire_run(
        &q,
        &params,
        Milestone::NONE,
        &[
            (Height(101), b0.clone()),
            (Height(102), child_first.clone()),
            (Height(103), parent_second),
        ],
    );
    assert!(
        matches!(
            err,
            Err(ConfirmError::Rules(ConsensusError::MissingPrevout))
        ),
        "{err:?}"
    );
    assert_eq!(q.tip_height(), Some(Height(100)));
    assert_eq!(
        q.store().txs.count(),
        creates + 5,
        "precondition: the reject came after the Class A append"
    );
    confirm_wire_run(&q, &params, Milestone::NONE, &[(Height(101), b0)])
        .expect("b0 alone from the archive");
    assert_eq!(q.tip_height(), Some(Height(101)));
    assert_eq!(
        q.store().txs.count(),
        creates + 5,
        "b0 was not appended again"
    );
    let err = confirm_wire_run(&q, &params, Milestone::NONE, &[(Height(102), child_first)]);
    assert!(
        matches!(
            err,
            Err(ConfirmError::Rules(ConsensusError::MissingPrevout))
        ),
        "b1 alone after the retry: {err:?}"
    );
    assert_eq!(q.tip_height(), Some(Height(101)));
}

/// Core connects a run one block at a time, so a parent created in a later
/// block of the same confirm batch is a missing input
/// (`bad-txns-inputs-missingorspent`), not a batch pin hit.
#[test]
fn same_batch_spend_of_a_later_block_is_missing() {
    let (_td, q) = open_empty_snap(EmptySnap::H100);
    let params = ChainParams::regtest();
    assert_eq!(q.tip_height(), Some(Height(100)));
    let tip_blk = q.reconstruct_block_at_height(Height(100)).unwrap();
    let (tip, time) = (tip_blk.block_hash(), tip_blk.header.time);
    let b1 = q.reconstruct_block_at_height(Height(1)).unwrap();

    let parent = spend_anyone_can_spend(
        b1.txdata[0].compute_txid(),
        0,
        Amount::from_sat(49_0000_0000),
    );
    let parent_txid = parent.compute_txid();
    let child = spend_anyone_can_spend(parent_txid, 0, Amount::from_sat(48_0000_0000));

    let child_first = mine_regtest_block(tip, time + 600, 101, vec![child.clone()]);
    let parent_second = mine_regtest_block(
        child_first.block_hash(),
        time + 1200,
        102,
        vec![parent.clone()],
    );
    let err = confirm_wire_run(
        &q,
        &params,
        Milestone::NONE,
        &[
            (Height(101), child_first.clone()),
            (Height(102), parent_second),
        ],
    );
    assert!(
        matches!(
            err,
            Err(ConfirmError::Rules(ConsensusError::MissingPrevout))
        ),
        "spend of an output created one block later in the batch: {err:?}"
    );
    assert_eq!(q.tip_height(), Some(Height(100)));

    // Both bodies are archived now, and the parent is not connected.
    let err = confirm_wire_run(&q, &params, Milestone::NONE, &[(Height(101), child_first)]);
    assert!(
        matches!(
            err,
            Err(ConfirmError::Rules(ConsensusError::MissingPrevout))
        ),
        "the spending block retried alone: {err:?}"
    );
    assert_eq!(q.tip_height(), Some(Height(100)));

    let b101 = mine_regtest_block(tip, time + 600, 101, vec![parent]);
    let b102 = mine_regtest_block(b101.block_hash(), time + 1200, 102, vec![child]);
    let b102_hash = b102.block_hash();
    confirm_wire_run(
        &q,
        &params,
        Milestone::NONE,
        &[(Height(101), b101), (Height(102), b102)],
    )
    .expect("parent block before child block in one batch");
    assert_eq!(q.tip_height(), Some(Height(102)));

    let again = spend_anyone_can_spend(parent_txid, 0, Amount::from_sat(1));
    let b103 = mine_regtest_block(b102_hash, time + 1800, 103, vec![again]);
    let err = confirm_wire_run(&q, &params, Milestone::NONE, &[(Height(103), b103)]);
    assert!(
        matches!(err, Err(ConfirmError::Rules(ConsensusError::PrevoutSpent))),
        "second spend of the parent output: {err:?}"
    );
    assert_eq!(q.tip_height(), Some(Height(102)));
}

#[allow(clippy::cognitive_complexity)] // one fixture, many boundary arms
#[test]
fn header_and_spending_boundaries() {
    use bitcoin::absolute::LockTime;
    use bitcoin::transaction::Version as TxVersion;
    use bitcoin::Sequence;

    let (_td, q, params) = regtest_q();
    let g = regtest_genesis();
    let mut bad_g = g.clone();
    bad_g.header.nonce = g.header.nonce.wrapping_add(1);
    let err = validate_header(&q, &params, Height::GENESIS, &bad_g.header).unwrap_err();
    assert!(
        matches!(err, ConfirmError::Rules(ConsensusError::BadHeader(s)) if s.contains("genesis")),
        "h1: {err:?}"
    );
    accept_and_connect_block(&q, &params, Height::GENESIS, &g, Milestone::NONE).unwrap();

    let mut bad_prev = mine_regtest_block(g.block_hash(), g.header.time + 1, 1, vec![]);
    bad_prev.header.prev_blockhash = BlockHash::from_byte_array([0xee; 32]);
    grind_pow(&mut bad_prev);
    let err = validate_header(&q, &params, Height(1), &bad_prev.header).unwrap_err();
    assert!(
        matches!(err, ConfirmError::Rules(ConsensusError::BadPrev)),
        "h2: {err:?}"
    );

    let mut bad_bits = mine_regtest_block(g.block_hash(), g.header.time + 600, 1, vec![]);
    bad_bits.header.bits = CompactTarget::from_consensus(0x207f_fffe);
    grind_pow(&mut bad_bits);
    let err = validate_header(&q, &params, Height(1), &bad_bits.header).unwrap_err();
    assert!(
        matches!(err, ConfirmError::Rules(ConsensusError::BadHeader(s)) if s.contains("bits") || s.contains("proof")),
        "h5: {err:?}"
    );

    let b1 = mine_regtest_block(g.block_hash(), g.header.time + 600, 1, vec![]);
    pin_h6_pow_limit(&q, &params, &g);
    validate_header(&q, &params, Height(1), &b1.header).expect("valid parent, pow, bits");
    accept_and_connect_block(&q, &params, Height(1), &b1, Milestone::NONE).unwrap();
    let cb_txid = b1.txdata[0].compute_txid();

    let (_d11, q11) = open_empty_snap(EmptySnap::H11);
    assert_eq!(q11.tip_height(), Some(Height(11)));
    let tip11 = q11.reconstruct_block_at_height(Height(11)).unwrap();
    assert_eq!(
        q11.reconstruct_block_at_height(Height(1)).unwrap().txdata[0].compute_txid(),
        cb_txid
    );
    let tip = tip11.block_hash();
    let mtp = median_time_past(&q11, Height(11)).unwrap();
    let mut eq = mine_regtest_block(tip, mtp, 12, vec![]);
    let expected = expected_next_bits(&q11, &params, Height(12), eq.header.time).unwrap();
    eq.header.bits = expected;
    grind_pow(&mut eq);
    let err = validate_header(&q11, &params, Height(12), &eq.header).unwrap_err();
    assert!(
        matches!(err, ConfirmError::Rules(ConsensusError::BadHeader(s)) if s.contains("median-time")),
        "time==mtp: {err:?}"
    );

    let mut after = mine_regtest_block(tip, mtp + 1, 12, vec![]);
    after.header.bits = expected_next_bits(&q11, &params, Height(12), after.header.time).unwrap();
    grind_pow(&mut after);
    validate_header(&q11, &params, Height(12), &after.header).expect("time==mtp+1");

    let (_d99, q99) = open_empty_snap(EmptySnap::H99);
    assert_eq!(q99.tip_height(), Some(Height(99)));
    let tip99 = q99.reconstruct_block_at_height(Height(99)).unwrap();
    let immature = spend_anyone_can_spend(cb_txid, 0, Amount::from_sat(49_0000_0000));
    let bad100 = mine_regtest_block(
        tip99.block_hash(),
        tip99.header.time + 600,
        100,
        vec![immature],
    );
    let err = accept_and_connect_block(&q99, &params, Height(100), &bad100, Milestone::NONE);
    assert!(
        matches!(err, Err(ConfirmError::Rules(ConsensusError::BadTx(s))) if s.contains("immature")),
        "immature at created+99: {err:?}"
    );
    assert_eq!(q99.tip_height(), Some(Height(99)));

    let (_d100, q) = open_empty_snap(EmptySnap::H100);
    assert_eq!(q.tip_height(), Some(Height(100)));
    let tip100 = q.reconstruct_block_at_height(Height(100)).unwrap();
    let tip = tip100.block_hash();
    let mut time = tip100.header.time;
    time += 600;

    for (prev_txid, case) in [
        ([0xabu8; 32], "unknown txid"),
        ([0u8; 32], "zero txid/vout 0"),
    ] {
        let missing = spend_anyone_can_spend(
            bitcoin::Txid::from_byte_array(prev_txid),
            0,
            Amount::from_sat(1),
        );
        let miss_block = mine_regtest_block(tip, time, 101, vec![missing]);
        let err = accept_and_connect_block(&q, &params, Height(101), &miss_block, Milestone::NONE);
        assert!(
            matches!(
                err,
                Err(ConfirmError::Rules(ConsensusError::MissingPrevout))
            ),
            "{case} must reject as MissingPrevout: {err:?}"
        );
    }

    // Core CheckTxInputs: a confirmed txid with no output at `vout` is
    // bad-txns-inputs-missingorspent, not a store fault.
    let past_end = u32::try_from(b1.txdata[0].output.len()).unwrap();
    for vout in [past_end, past_end + 1, u32::MAX - 1, u32::MAX] {
        let oob = spend_anyone_can_spend(cb_txid, vout, Amount::from_sat(1));
        let oob_block = mine_regtest_block(tip, time, 101, vec![oob]);
        let err = accept_and_connect_block(&q, &params, Height(101), &oob_block, Milestone::NONE);
        assert!(
            matches!(
                err,
                Err(ConfirmError::Rules(ConsensusError::MissingPrevout))
            ),
            "confirmed txid vout {vout} past n_out must reject as MissingPrevout: {err:?}"
        );
        assert_eq!(q.tip_height(), Some(Height(100)));
    }

    // IBD batch: the parent is created one block earlier in the same confirm run.
    let parent = spend_anyone_can_spend(cb_txid, 0, Amount::from_sat(49_0000_0000));
    let b101 = mine_regtest_block(tip, time, 101, vec![parent.clone()]);
    for vout in [1, u32::MAX] {
        let oob_child = spend_anyone_can_spend(parent.compute_txid(), vout, Amount::from_sat(1));
        let b102 = mine_regtest_block(b101.block_hash(), time + 600, 102, vec![oob_child]);
        let err = confirm_wire_run(
            &q,
            &params,
            Milestone::NONE,
            &[(Height(101), b101.clone()), (Height(102), b102)],
        );
        assert!(
            matches!(
                err,
                Err(ConfirmError::Rules(ConsensusError::MissingPrevout))
            ),
            "same-batch parent vout {vout} past n_out must reject as MissingPrevout: {err:?}"
        );
        assert_eq!(q.tip_height(), Some(Height(100)));
    }

    // The parent and the bad spend are in the same block.
    for vout in [1, u32::MAX] {
        let oob_child = spend_anyone_can_spend(parent.compute_txid(), vout, Amount::from_sat(1));
        let both = mine_regtest_block(tip, time, 101, vec![parent.clone(), oob_child]);
        let err = accept_and_connect_block(&q, &params, Height(101), &both, Milestone::NONE);
        assert!(
            matches!(
                err,
                Err(ConfirmError::Rules(ConsensusError::MissingPrevout))
            ),
            "same-block parent vout {vout} past n_out must reject as MissingPrevout: {err:?}"
        );
        assert_eq!(q.tip_height(), Some(Height(100)));
    }

    let mut nonfinal = spend_anyone_can_spend(cb_txid, 0, Amount::from_sat(49_0000_0000));
    nonfinal.lock_time = LockTime::from_height(101).unwrap();
    nonfinal.input[0].sequence = Sequence::ZERO;
    let nf_block = mine_regtest_block(tip, time, 101, vec![nonfinal]);
    let err = accept_and_connect_block(&q, &params, Height(101), &nf_block, Milestone::NONE);
    assert!(
        matches!(err, Err(ConfirmError::Rules(ConsensusError::BadTx(s))) if s.contains("nonfinal") || s.contains("not final")),
        "locktime==height: {err:?}"
    );

    let mut csv_early = spend_anyone_can_spend(cb_txid, 0, Amount::from_sat(49_0000_0000));
    csv_early.version = TxVersion::TWO;
    csv_early.input[0].sequence = Sequence::from_consensus(200);
    let csv_block = mine_regtest_block(tip, time, 101, vec![csv_early]);
    let err = accept_and_connect_block(&q, &params, Height(101), &csv_block, Milestone::NONE);
    assert!(
        matches!(
            err,
            Err(ConfirmError::Rules(ConsensusError::BadTx(
                "bad-txns-nonfinal"
            )))
        ),
        "relative lock 200 at height 101 must reject, got {err:?}"
    );

    let over = spend_anyone_can_spend(cb_txid, 0, Amount::from_sat(50_0000_0000 + 1));
    let over_block = mine_regtest_block(tip, time, 101, vec![over]);
    let err = accept_and_connect_block(&q, &params, Height(101), &over_block, Milestone::NONE);
    assert!(
        matches!(err, Err(ConfirmError::Rules(ConsensusError::BadTx(s))) if s.contains("in < out")),
        "in < out: {err:?}"
    );

    let mut excess = mine_regtest_block(tip, time, 101, vec![]);
    excess.txdata[0].output[0].value = Amount::from_sat(50_0000_0000 + 1);
    rbitcoin_consensus::testutil::seal_merkle(&mut excess);
    grind_pow(&mut excess);
    let err = accept_and_connect_block(&q, &params, Height(101), &excess, Milestone::NONE);
    assert!(
        matches!(err, Err(ConfirmError::Rules(ConsensusError::BadBlock(s))) if s.contains("coinbase excess")),
        "subsidy+1: {err:?}"
    );

    let s1 = spend_anyone_can_spend(cb_txid, 0, Amount::from_sat(25_0000_0000));
    let s2 = spend_anyone_can_spend(cb_txid, 0, Amount::from_sat(24_0000_0000));
    let dup = mine_regtest_block(tip, time, 101, vec![s1, s2]);
    let err = accept_and_connect_block(&q, &params, Height(101), &dup, Milestone::NONE);
    assert!(
        matches!(err, Err(ConfirmError::Rules(ConsensusError::BadTx(s))) if s.contains("double spend")),
        "same-block double spend: {err:?}"
    );
    assert_eq!(q.tip_height(), Some(Height(100)));

    let parent = spend_anyone_can_spend(cb_txid, 0, Amount::from_sat(49_0000_0000));
    let child = spend_anyone_can_spend(parent.compute_txid(), 0, Amount::from_sat(48_0000_0000));
    let bad_order = mine_regtest_block(tip, time, 101, vec![child, parent]);
    let err = accept_and_connect_block(&q, &params, Height(101), &bad_order, Milestone::NONE);
    assert!(
        matches!(
            err,
            Err(ConfirmError::Rules(ConsensusError::MissingPrevout))
        ),
        "child-before-parent must not become tip: {err:?}"
    );
    assert_eq!(q.tip_height(), Some(Height(100)));

    let mut empty_out = spend_anyone_can_spend(cb_txid, 0, Amount::from_sat(1));
    empty_out.output.clear();
    let empty_block = mine_regtest_block(tip, time, 101, vec![empty_out]);
    let err = accept_and_connect_block(&q, &params, Height(101), &empty_block, Milestone::NONE);
    assert!(
        matches!(err, Err(ConfirmError::Rules(ConsensusError::BadTx(s))) if s.contains("no outputs")),
        "non-coinbase empty vout: {err:?}"
    );
    assert_eq!(q.tip_height(), Some(Height(100)));

    let mut parent = spend_anyone_can_spend(cb_txid, 0, Amount::from_sat(50_0000_0000));
    parent.version = TxVersion::TWO;
    parent.lock_time = LockTime::from_height(100).unwrap();
    parent.input[0].sequence = Sequence::from_consensus(10);
    let child = spend_anyone_can_spend(parent.compute_txid(), 0, Amount::from_sat(49_0000_0000));
    let child_txid = child.compute_txid();
    let good = mine_regtest_block(tip, time, 101, vec![parent, child]);
    accept_and_connect_block(&q, &params, Height(101), &good, Milestone::NONE).expect(
        "parent-before-child, exact subsidy, in==out, OP_TRUE, seq=10, mature, locktime 100",
    );
    assert_eq!(q.tip_height(), Some(Height(101)));

    let spent_again = spend_anyone_can_spend(cb_txid, 0, Amount::from_sat(1));
    let again = mine_regtest_block(good.block_hash(), time + 600, 102, vec![spent_again]);
    let err = accept_and_connect_block(&q, &params, Height(102), &again, Milestone::NONE);
    assert!(
        matches!(err, Err(ConfirmError::Rules(ConsensusError::PrevoutSpent)))
            || matches!(
                err,
                Err(ConfirmError::Rules(ConsensusError::BadTx(s))) if s.contains("double spend") || s.contains("spent")
            ),
        "already spent: {err:?}"
    );
    pin_bip68_time_lock(&q, &params, child_txid, good.block_hash(), time);
    pin_subsidy_interval_two_overlay();
}

type Chain = Vec<(Height, bitcoin::Block)>;

/// Connect `chain` split into confirm batches at `cuts`; the first error ends it.
fn connect_in_batches(
    chain: &[(Height, bitcoin::Block)],
    cuts: &[usize],
) -> Result<Option<Height>, String> {
    let (_td, q, params) = regtest_q();
    connect_genesis(&q, &params);
    let mut lo = 0usize;
    for hi in cuts
        .iter()
        .copied()
        .filter(|&c| c < chain.len())
        .chain([chain.len()])
    {
        confirm_wire_run(&q, &params, Milestone::NONE, &chain[lo..hi])
            .map_err(|e| format!("heights {}..={}: {e:?}", lo + 1, hi))?;
        lo = hi;
    }
    Ok(q.tip_height())
}

/// Chain to `tip` with coinbase `x` at each `x_at` height and `txs(h)` in block h.
fn repeat_chain(
    tip: u32,
    x: &bitcoin::Transaction,
    x_at: &[u32],
    txs: impl Fn(u32) -> Vec<bitcoin::Transaction>,
) -> Chain {
    let op_true = bitcoin::ScriptBuf::from_bytes(vec![0x51]);
    let g = regtest_genesis();
    let mut run: Chain = Vec::new();
    for h in 1..=tip {
        let (prev, time) = run
            .last()
            .map(|(_, b)| (b.block_hash(), b.header.time + 600))
            .unwrap_or((g.block_hash(), g.header.time + 600));
        let mut b = rbitcoin_consensus::mine_regtest_paying(prev, time, h, op_true.clone(), txs(h));
        if x_at.contains(&h) {
            b.txdata[0] = x.clone();
            rbitcoin_consensus::testutil::seal_merkle(&mut b);
            rbitcoin_consensus::grind_regtest_pow(&mut b.header);
        }
        run.push((Height(h), b));
    }
    run
}

/// Height-1 coinbase X paying 25 BTC, and `spend(prev, sat)`.
fn coinbase_x() -> bitcoin::Transaction {
    let op_true = bitcoin::ScriptBuf::from_bytes(vec![0x51]);
    rbitcoin_consensus::regtest_coinbase(1, Amount::from_sat(25_0000_0000), op_true)
}

fn spend_of(prev: &bitcoin::Transaction, sat: u64) -> bitcoin::Transaction {
    spend_anyone_can_spend(prev.compute_txid(), 0, Amount::from_sat(sat))
}

/// h102 creates P and spends P:0 in the same block; h103 spends P:0 again.
/// Core 31.1 rejects h103 (`bad-txns-inputs-missingorspent`), including when
/// IBD merges the two load batches into one write.
#[test]
fn respend_of_a_same_block_spend_rejects_in_any_split() {
    let x = coinbase_x();
    let p = spend_of(&x, 24_0000_0000);
    let chain = repeat_chain(103, &x, &[1], |h| match h {
        102 => vec![p.clone(), spend_of(&p, 23_0000_0000)],
        103 => vec![spend_of(&p, 22_0000_0000)],
        _ => vec![],
    });
    let spent = |got: &Result<Option<Height>, String>| matches!(got, Err(e) if ["PrevoutSpent", "double spend"].iter().any(|w| e.contains(w)));
    for cuts in [&[][..], &[102], &[54]] {
        let got = connect_in_batches(&chain, cuts);
        assert!(spent(&got), "cuts {cuts:?}: got {got:?}");
    }
    for cuts in [&[102][..], &[54, 102]] {
        let got = connect_merged(&chain, cuts);
        assert!(spent(&got), "merged, cuts {cuts:?}: got {got:?}");
    }
}

/// IBD merges load batches into one write. When that write rejects h103,
/// Class A for 1..=103 stays and IBD retries one block at a time on that
/// store. Core 31.1 still rejects h103 (`bad-txns-inputs-missingorspent`), and
/// any later re-spend of P:0. `fill` same-block txs between P and S1 move the
/// spender fks, so either spender can be the last note for P:0.
#[test]
fn respend_of_a_same_block_spend_rejects_on_single_block_retry() {
    let x = coinbase_x();
    let spent = |e: &str| {
        ["PrevoutSpent", "double spend"]
            .iter()
            .any(|w| e.contains(w))
    };
    let op_true = bitcoin::ScriptBuf::from_bytes(vec![0x51]);
    // (prefix connected before the merged write, load cuts, fill)
    let runs: &[(usize, &[usize], u64)] = &[
        (0, &[102], 0),
        (0, &[54, 102], 0),
        (0, &[1, 102], 0),
        (0, &[101, 102], 0),
        (101, &[102], 0),
        (101, &[102], 5),
        (101, &[102], 7),
        (101, &[102], 21),
    ];
    for &(prefix, cuts, fill) in runs {
        let p = rbitcoin_test::mine::split_anyone_can_spend(
            x.compute_txid(),
            0,
            &[
                Amount::from_sat(12_0000_0000),
                Amount::from_sat(11_0000_0000),
            ],
        );
        let mut filler = Vec::new();
        let mut prev = (p.compute_txid(), 1u32);
        for i in 0..fill {
            let t = spend_anyone_can_spend(prev.0, prev.1, Amount::from_sat(10_0000_0000 - i));
            prev = (t.compute_txid(), 0);
            filler.push(t);
        }
        let chain = repeat_chain(103, &x, &[1], |h| match h {
            102 => [
                vec![p.clone()],
                filler.clone(),
                vec![spend_of(&p, 1_0000_0000)],
            ]
            .concat(),
            103 => vec![spend_of(&p, 2_0000_0000)],
            _ => vec![],
        });
        let b102 = &chain[101].1;
        let other103 = rbitcoin_consensus::mine_regtest_paying(
            b102.block_hash(),
            b102.header.time + 700,
            103,
            op_true.clone(),
            vec![spend_of(&p, 3_0000_0000)],
        );
        for last in [&chain[102].1, &other103] {
            let run = format!(
                "prefix {prefix}, cuts {cuts:?}, fill {fill}, h103 {}",
                last.block_hash()
            );
            let (_td, q, params) = regtest_q();
            connect_genesis(&q, &params);
            if prefix > 0 {
                confirm_wire_run(&q, &params, Milestone::NONE, &chain[..prefix]).unwrap();
            }
            let rel: Vec<usize> = cuts.iter().map(|c| c - prefix).collect();
            let merged = merged_write(&q, &params, &chain[prefix..], &rel);
            assert!(
                matches!(&merged, Err(e) if spent(e)),
                "{run}: merged {merged:?}"
            );
            // Blocks below h102 have no spend of P; h102 and h103 retry alone.
            for part in [&chain[prefix..101], &chain[101..102]] {
                if part.is_empty() {
                    continue;
                }
                let got = confirm_wire_run(&q, &params, Milestone::NONE, part);
                assert!(
                    got.is_ok(),
                    "{run}: retry to h{}: {got:?}",
                    part[part.len() - 1].0 .0
                );
            }
            // The retry does not annotate S1 (a same-block spend), so P:0
            // keeps the spender the rejected write appended. The assert pins
            // what Esplora's outspend shows: S1 alone, not h103's spender.
            // `spenders_at` keeps only strong spenders, so it does not show
            // whether the slot also lists h103's.
            let s1 = chain[101].1.txdata.last().expect("h102 S1").compute_txid();
            let spent_by: Vec<_> = q
                .spenders_at(&p.compute_txid().to_byte_array(), 0, Some(102))
                .unwrap()
                .into_iter()
                .map(|r| {
                    (
                        q.store().txs.body_txid(r.spending_tx_fk).unwrap(),
                        r.spending_vin,
                    )
                })
                .collect();
            assert_eq!(
                spent_by,
                vec![(s1.to_byte_array(), 0)],
                "{run}: P:0 outspend after the h102 retry"
            );
            let got =
                confirm_wire_run(&q, &params, Milestone::NONE, &[(Height(103), last.clone())]);
            assert!(
                matches!(&got, Err(e) if spent(&format!("{e:?}"))),
                "{run}: retry h103 got {got:?}"
            );
            assert_eq!(q.tip_height(), Some(Height(102)), "{run}");
        }
    }
}

/// IBD's write path: load each slice ahead of the write (in-flight parents,
/// reserved fks), run scripts, merge the slices into one write batch, write once.
fn connect_merged(
    chain: &[(Height, bitcoin::Block)],
    load_cuts: &[usize],
) -> Result<Option<Height>, String> {
    let (_td, q, params) = regtest_q();
    connect_genesis(&q, &params);
    merged_write(&q, &params, chain, load_cuts)?;
    Ok(q.tip_height())
}

/// [`connect_merged`]'s load, scripts, merge, and one write, on a caller's store.
fn merged_write(
    q: &Query,
    params: &ChainParams,
    chain: &[(Height, bitcoin::Block)],
    load_cuts: &[usize],
) -> Result<(), String> {
    use rbitcoin_query::{
        confirm_scripts_phase, confirm_wire_load_phase_pipelined, confirm_write_phase, InFlight,
        ScriptPreverified, WireLoadPipeline,
    };
    q.enter_direct_index_mode().unwrap();
    let none = ScriptPreverified::new();
    let mut inflight = InFlight::new();
    let mut next_tx_start = q.tx_body_count().saturating_add(1).max(1);
    let mut merged: Option<rbitcoin_query::ScriptOkBatch> = None;
    let mut lo = 0usize;
    for hi in load_cuts
        .iter()
        .copied()
        .filter(|&c| c < chain.len())
        .chain([chain.len()])
    {
        let slice = &chain[lo..hi];
        let pipe = WireLoadPipeline {
            path_lo: slice[0].0 .0,
            parent_hash: lo
                .checked_sub(1)
                .map(|i| chain[i].1.block_hash().to_byte_array()),
            next_tx_start,
            in_flight: &inflight,
            skeleton: None,
            carried_need: Vec::new(),
            carried_header_fks: Vec::new(),
            carried_header_hashes: Vec::new(),
        };
        let mat = confirm_wire_load_phase_pipelined(
            q,
            params,
            Milestone::NONE,
            slice,
            &none,
            Some(&pipe),
        )
        .map_err(|e| format!("load {}..={hi}: {e:?}", lo + 1))?;
        let plan = mat.batch.archive_plan.as_ref().expect("wire plan");
        inflight.note_pins(
            plan.planned_fks.iter().copied().zip(plan.batch_pin.iter()),
            Some(slice[slice.len() - 1].0 .0),
        );
        if let Some(last) = plan.planned_fks.last().and_then(|f| f.get()) {
            next_tx_start = last + 1;
        }
        let ok = confirm_scripts_phase(mat.batch)
            .map_err(|e| format!("scripts {}..={hi}: {e:?}", lo + 1))?;
        merged = Some(match merged.take() {
            None => ok.batch,
            Some(mut m) => {
                if m.append_contiguous(ok.batch).is_err() {
                    return Err(format!("merge at {}", lo + 1));
                }
                m
            }
        });
        lo = hi;
    }
    confirm_write_phase(q, params, Milestone::NONE, merged.expect("one slice"))
        .map_err(|e| format!("write: {e:?}"))?;
    Ok(())
}
