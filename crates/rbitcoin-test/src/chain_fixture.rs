//! Shared regtest chain builders so scenarios mine a mature chain once.

use std::path::Path;
use std::sync::OnceLock;

use bitcoin::hashes::Hash;
use bitcoin::{Amount, Block, BlockHash, Txid};
use rbitcoin_consensus::{ChainParams, Milestone};
use rbitcoin_primitives::Height;
use rbitcoin_query::Query;
use rbitcoin_query::{accept_and_connect_block, pad_empty_from as consensus_pad};

use crate::mine::{mine_regtest_block, regtest_genesis, spend_anyone_can_spend};

/// Empty plain-regtest snapshot heights built by the unified process pad.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmptySnap {
    H11,
    H99,
    H100,
    H101,
}

impl EmptySnap {
    pub fn tip_height(self) -> u32 {
        match self {
            Self::H11 => 11,
            Self::H99 => 99,
            Self::H100 => 100,
            Self::H101 => 101,
        }
    }
}

/// Blocks `0..=tip` accepted into `query`, including a spend of block-1 coinbase
/// at the tip when maturity allows.
#[derive(Clone)]
pub struct MatureRegtestChain {
    pub blocks: Vec<Block>,
    /// Height of the block that spends block-1 coinbase (last block).
    pub spend_height: u32,
    /// Coinbase txid of height-1 (the matured output we spend).
    pub matured_coinbase_txid: Txid,
}

impl MatureRegtestChain {
    pub fn tip_height(&self) -> u32 {
        (self.blocks.len() - 1) as u32
    }

    pub fn tip_hash(&self) -> BlockHash {
        self.blocks.last().unwrap().block_hash()
    }
}

/// One linear plain-regtest build (`0..=102`) per process with saved snapshots.
struct SharedRegtestPad {
    _root: crate::TempDir,
    blocks: Vec<Block>,
    matured_coinbase_txid: Txid,
    spend_height: u32,
}

impl SharedRegtestPad {
    fn snap_dir(&self, name: &str) -> std::path::PathBuf {
        self._root.path().join(name)
    }
}

fn snapshot_store(src: &Path, dst: &Path) {
    std::fs::create_dir_all(dst).unwrap();
    rbitcoin_store::testutil::copy_store_tree(src, dst);
}

fn shared_regtest_pad() -> &'static SharedRegtestPad {
    static PAD: OnceLock<SharedRegtestPad> = OnceLock::new();
    PAD.get_or_init(|| {
        let root = crate::TempDir::labeled("shared-regtest-pad").expect("shared pad dir");
        let live = root.path().join("h102_spend");
        std::fs::create_dir_all(&live).unwrap();
        let params = ChainParams::regtest();
        let ms = Milestone::NONE;
        let maturity = params.coinbase_maturity();
        assert_eq!(maturity, 100);

        let genesis = regtest_genesis();
        let mut blocks = vec![genesis.clone()];
        let mut tip = genesis.block_hash();
        let mut tip_time = genesis.header.time;
        let mut matured_coinbase_txid = Txid::all_zeros();

        let connect_range = |q: &Query,
                             blocks: &mut Vec<Block>,
                             tip: &mut BlockHash,
                             tip_time: &mut u32,
                             matured: &mut Txid,
                             range: std::ops::RangeInclusive<u32>| {
            for h in range {
                let b = mine_regtest_block(*tip, *tip_time + 600, h, vec![]);
                if h == 1 {
                    *matured = b.txdata[0].compute_txid();
                }
                accept_and_connect_block(q, &params, Height(h), &b, ms).unwrap();
                *tip = b.block_hash();
                *tip_time = b.header.time;
                blocks.push(b);
            }
            q.apply_sh_pending().unwrap();
            q.store()
                .sync_spend_durable(q.tip_height().unwrap().0)
                .unwrap();
            q.flush_for_shutdown().expect("flush regtest pad snapshot");
        };

        let q = Query::open_or_create_tiny(&live).unwrap();
        accept_and_connect_block(&q, &params, Height::GENESIS, &genesis, ms).unwrap();
        connect_range(
            &q,
            &mut blocks,
            &mut tip,
            &mut tip_time,
            &mut matured_coinbase_txid,
            1..=11,
        );
        drop(q);
        snapshot_store(&live, &root.path().join("h11"));

        for (end, name) in [(99, "h99"), (100, "h100"), (101, "h101")] {
            let q = Query::open_or_create_tiny(&live).unwrap();
            let start = blocks.len() as u32;
            connect_range(
                &q,
                &mut blocks,
                &mut tip,
                &mut tip_time,
                &mut matured_coinbase_txid,
                start..=end,
            );
            drop(q);
            snapshot_store(&live, &root.path().join(name));
        }

        // Branch H101 with basic filters sealed through height 1 only.
        let filters_dir = root.path().join("h101_filters1");
        snapshot_store(&root.path().join("h101"), &filters_dir);
        let fq = Query::open_or_create_tiny(&filters_dir).unwrap();
        fq.set_block_filter_index(true).unwrap();
        let heights = fq.index_heights(0, 1, None).unwrap();
        let window = fq.read_index_window(&heights).unwrap();
        let built: Vec<_> = (0..heights.len())
            .map(|i| {
                (
                    fq.basic_filter_from_window(&window, i).unwrap(),
                    heights[i].header_fk,
                )
            })
            .collect();
        assert_eq!(fq.commit_window_filters(0, &built).unwrap(), 2);
        assert_eq!(fq.basic_filter_hwm().unwrap(), Some(1));
        fq.store()
            .sync_spend_durable(fq.tip_height().unwrap().0)
            .unwrap();
        fq.flush_for_shutdown()
            .expect("flush h101_filters1 snapshot");
        drop(fq);

        // Advance `live` to H102 spending height-1 coinbase (49 BTC to OP_TRUE).
        let spend_height = maturity + 2;
        let q = Query::open_or_create_tiny(&live).unwrap();
        let spend =
            spend_anyone_can_spend(matured_coinbase_txid, 0, Amount::from_sat(49_0000_0000));
        let b_spend = mine_regtest_block(tip, tip_time + 600, spend_height, vec![spend]);
        accept_and_connect_block(&q, &params, Height(spend_height), &b_spend, ms).unwrap();
        blocks.push(b_spend);
        q.apply_sh_pending().unwrap();
        q.store()
            .sync_spend_durable(q.tip_height().unwrap().0)
            .unwrap();
        q.flush_for_shutdown().expect("flush h102_spend snapshot");
        drop(q);

        SharedRegtestPad {
            _root: root,
            blocks,
            matured_coinbase_txid,
            spend_height,
        }
    })
}

fn plain_regtest(params: &ChainParams) -> bool {
    let base = ChainParams::regtest();
    params.network == base.network
        && params.genesis_hash == base.genesis_hash
        && params.pow_limit == base.pow_limit
        && params.subsidy_halving_interval() == base.subsidy_halving_interval()
        && params.no_pow_retargeting() == base.no_pow_retargeting()
        && params.allow_min_difficulty_blocks() == base.allow_min_difficulty_blocks()
        && params.difficulty_adjustment_interval() == base.difficulty_adjustment_interval()
}

fn dir_occupied(path: &Path) -> bool {
    std::fs::read_dir(path)
        .ok()
        .is_some_and(|mut d| d.next().is_some())
}

fn open_snap_copy(src: &Path, dst: &Path, want_tip: u32, want_hash: BlockHash) -> Query {
    snapshot_store(src, dst);
    let q = Query::open_or_create_tiny(dst).unwrap();
    q.flush().expect("flush snapshot copy");
    assert_eq!(q.tip_height().map(|h| h.0), Some(want_tip));
    let (_, rec) = q.header_at_height(Height(want_tip)).unwrap().unwrap();
    assert_eq!(rec.hash, *want_hash.as_byte_array());
    q
}

/// Copy an empty plain-regtest snapshot (`H11`, `H99`, `H100`, or `H101`) into `store`.
pub fn open_empty_regtest_snap(store: impl AsRef<Path>, snap: EmptySnap) -> (Query, Vec<Block>) {
    let pad = shared_regtest_pad();
    let tip_h = snap.tip_height();
    let name = match snap {
        EmptySnap::H11 => "h11",
        EmptySnap::H99 => "h99",
        EmptySnap::H100 => "h100",
        EmptySnap::H101 => "h101",
    };
    let blocks = pad.blocks[..=tip_h as usize].to_vec();
    let q = open_snap_copy(
        &pad.snap_dir(name),
        store.as_ref(),
        tip_h,
        blocks.last().unwrap().block_hash(),
    );
    (q, blocks)
}

/// Copy the plain-regtest H101 snapshot with basic filters sealed through height 1 only.
pub fn open_padded_regtest_with_filters1(store: impl AsRef<Path>) -> (Query, Vec<Block>) {
    let pad = shared_regtest_pad();
    let blocks = pad.blocks[..=101].to_vec();
    let q = open_snap_copy(
        &pad.snap_dir("h101_filters1"),
        store.as_ref(),
        101,
        blocks.last().unwrap().block_hash(),
    );
    q.set_block_filter_index(true).unwrap();
    assert_eq!(q.basic_filter_hwm().unwrap(), Some(1));
    (q, blocks)
}

/// Copy the process-lifetime plain-regtest mature chain into `store` and open it.
///
/// A non-empty directory, or params that are not plain regtest, is mined into
/// that store and does not read or write the shared pad. The copy path keeps
/// the pad's header timestamps.
pub fn open_mature_regtest_with_spend(
    store: impl AsRef<Path>,
    params: &ChainParams,
) -> (Query, MatureRegtestChain) {
    let store = store.as_ref();
    if !plain_regtest(params) || dir_occupied(store) {
        let q = Query::open_or_create_tiny(store).unwrap();
        let chain = mine_mature_regtest_with_spend(&q, params);
        return (q, chain);
    }
    let pad = shared_regtest_pad();
    let chain = MatureRegtestChain {
        blocks: pad.blocks.clone(),
        spend_height: pad.spend_height,
        matured_coinbase_txid: pad.matured_coinbase_txid,
    };
    let q = open_snap_copy(
        &pad.snap_dir("h102_spend"),
        store,
        chain.tip_height(),
        chain.tip_hash(),
    );
    (q, chain)
}

fn mine_mature_regtest_with_spend(query: &Query, params: &ChainParams) -> MatureRegtestChain {
    let ms = Milestone::NONE;
    let maturity = params.coinbase_maturity();

    let genesis = regtest_genesis();
    accept_and_connect_block(query, params, Height::GENESIS, &genesis, ms).unwrap();

    let mut blocks = vec![genesis.clone()];
    let mut tip = genesis.block_hash();
    let mut tip_time = genesis.header.time;

    let b1 = mine_regtest_block(tip, tip_time + 600, 1, vec![]);
    let matured_coinbase_txid = b1.txdata[0].compute_txid();
    accept_and_connect_block(query, params, Height(1), &b1, ms).unwrap();
    tip = b1.block_hash();
    tip_time = b1.header.time;
    blocks.push(b1);

    let last_pad = maturity + 1;
    for h in 2..=last_pad {
        let b = mine_regtest_block(tip, tip_time + 600, h, vec![]);
        accept_and_connect_block(query, params, Height(h), &b, ms).unwrap();
        tip = b.block_hash();
        tip_time = b.header.time;
        blocks.push(b);
    }

    let spend_height = last_pad + 1;
    let spend = spend_anyone_can_spend(matured_coinbase_txid, 0, Amount::from_sat(49_0000_0000));
    let b_spend = mine_regtest_block(tip, tip_time + 600, spend_height, vec![spend]);
    accept_and_connect_block(query, params, Height(spend_height), &b_spend, ms).unwrap();
    blocks.push(b_spend);
    query.apply_sh_pending().unwrap();

    MatureRegtestChain {
        blocks,
        spend_height,
        matured_coinbase_txid,
    }
}

/// Fast empty pad via [`rbitcoin_query::pad_empty_from`].
///
/// Mines heights `from_h..=last` on top of `tip` / `tip_time`. Prefer this for
/// coinbase-maturity padding instead of looping `confirm_wire_run`.
///
/// Returns `(new_tip_hash, new_tip_time)`.
pub fn pad_empty_from(
    query: &Query,
    params: &ChainParams,
    tip: BlockHash,
    tip_time: u32,
    from_h: u32,
    last: u32,
) -> (BlockHash, u32) {
    let (tip, tip_time, _) = consensus_pad(query, params, tip, tip_time, from_h, last, 0);
    (tip, tip_time)
}

/// Assert reconstructed wire matches `original` at `height`.
pub fn assert_reconstruct_eq(query: &Query, height: u32, original: &Block) {
    use bitcoin::consensus::Encodable;

    let recon = query
        .reconstruct_block_at_height(Height(height))
        .unwrap_or_else(|e| panic!("reconstruct height {height}: {e}"));
    assert_eq!(
        recon.block_hash(),
        original.block_hash(),
        "hash height {height}"
    );
    assert_eq!(recon.header, original.header, "header height {height}");
    assert_eq!(recon.txdata.len(), original.txdata.len());
    for (i, (a, b)) in recon.txdata.iter().zip(original.txdata.iter()).enumerate() {
        let mut ra = Vec::new();
        let mut rb = Vec::new();
        a.consensus_encode(&mut ra).unwrap();
        b.consensus_encode(&mut rb).unwrap();
        assert_eq!(ra, rb, "tx wire height {height} index {i}");
    }
    let by_hash = query
        .reconstruct_block_by_hash(&original.block_hash().to_byte_array())
        .unwrap()
        .expect("by hash");
    assert_eq!(by_hash.block_hash(), original.block_hash());
    let via_ast = bitcoin::consensus::encode::serialize(&recon);
    let via_direct = query
        .witness_block_bytes_by_hash(&original.block_hash().to_byte_array())
        .unwrap()
        .expect("witness_block_bytes");
    assert_eq!(via_direct, via_ast, "witness_block_bytes height {height}");
}
