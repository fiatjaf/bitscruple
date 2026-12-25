//! The running sidechain node: blocks to merge-mine, peg-out state, and scruple's reorgs.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use bitcoin::absolute::LockTime;
use bitcoin::block::{Header, Version};
use bitcoin::hashes::Hash;
use bitcoin::{
    transaction, Amount, Block, BlockHash, OutPoint, ScriptBuf, Sequence, Transaction, TxIn,
    TxMerkleNode, TxOut, Witness, WitnessCommitment, WitnessMerkleNode,
};
use rbitcoin_consensus::sidechain::{
    self, deposit_destination, deposit_script, withdrawal_script, MainRef, Sidechain,
};
use rbitcoin_consensus::ChainParams;
use rbitcoin_log::{info, warn};
use rbitcoin_net::{ChainHub, MempoolHub, SelectBudget};
use rbitcoin_primitives::{hex_encode, Height};
use redb::Database;
use scruple::crypto::{format_address_bech32m, parse_address_for_network};
use scruple::params::DUST_FLOOR;
use serde_json::{json, Value};

use crate::mirror::{Mirror, Status};
use crate::pegout::{scruple_hex, vote, History, State};
use crate::rules::{withdrawal_ok, Rules};
use crate::Config;

/// Scruple blocks on top of the one that our blocks refer to. A deposit takes this much longer,
/// and scruple's usual one-block reorgs don't invalidate our blocks.
const MAIN_REF_DEPTH: u32 = 2;

/// Deposits per block, unless a single scruple block has more.
const MAX_DEPOSITS: usize = 5_000;

/// How long to hand out the same block while only the mempool changes.
const TEMPLATE_REFRESH: Duration = Duration::from_secs(5);

/// How long a proof may take to come back for a block we handed out.
const TEMPLATE_TTL: Duration = Duration::from_secs(300);

struct Template {
    script: ScriptBuf,
    block: Block,
    height: u32,
    main_ref: MainRef,
    mempool: u64,
    created: Instant,
    last_used: Instant,
}

struct Hubs {
    chain: Arc<ChainHub>,
    mempool: Arc<MempoolHub>,
}

pub struct Node {
    params: ChainParams,
    mirror: Arc<Mirror>,
    rules: Arc<Rules>,
    hubs: OnceLock<Hubs>,
    templates: Mutex<Vec<Template>>,
    history: Mutex<History>,
}

static NODE: OnceLock<Arc<Node>> = OnceLock::new();

/// The sidechain node of this process, if it is one.
pub fn get() -> Option<&'static Arc<Node>> {
    NODE.get()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn witness_commitment(txdata: &[Transaction]) -> ScriptBuf {
    let hashes = std::iter::once(WitnessMerkleNode::all_zeros()).chain(
        txdata
            .iter()
            .skip(1)
            .map(|tx| WitnessMerkleNode::from_raw_hash(tx.compute_wtxid().to_raw_hash())),
    );
    let root =
        bitcoin::merkle_tree::calculate_root(hashes).unwrap_or_else(WitnessMerkleNode::all_zeros);
    let commitment: WitnessCommitment = Block::compute_witness_commitment(&root, &[0; 32]);
    let mut script = vec![0x6a, 0x24, 0xaa, 0x21, 0xa9, 0xed];
    script.extend_from_slice(commitment.as_byte_array());
    ScriptBuf::from_bytes(script)
}

impl Node {
    /// Open the database, catch up with scruple, and make this process a sidechain node.
    /// Blocks until the scruple node has been read to its tip, unless `cancelled`.
    pub fn start(
        config: Config,
        params: ChainParams,
        datadir: &Path,
        cancelled: impl Fn() -> bool,
    ) -> Result<Arc<Self>, String> {
        let db = Database::create(datadir.join("sidechain.redb")).map_err(|e| e.to_string())?;
        let db = Arc::new(db);
        info!(
            "scruple: slot {} of {}, node at {}",
            config.slot,
            config.network.as_str(),
            config.rpc_addr
        );
        let mirror = Mirror::open(config, Arc::clone(&db)).map_err(|e| e.to_string())?;
        let mirror = Arc::new(mirror);
        let genesis = rbitcoin_consensus::genesis_block(&params).block_hash();
        let rules = Rules::new(Arc::clone(&mirror), db, genesis).map_err(|e| e.to_string())?;
        let mut last_error = None;
        while let Err(e) = mirror.poll() {
            if cancelled() {
                return Err(e);
            }
            if last_error.as_ref() != Some(&e) {
                warn!("scruple: waiting for the scruple node: {e}");
                last_error = Some(e);
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        let node = Arc::new(Self {
            params,
            mirror,
            rules: Arc::new(rules),
            hubs: OnceLock::new(),
            templates: Mutex::default(),
            history: Mutex::default(),
        });
        let rules: Arc<dyn Sidechain> = Arc::clone(&node.rules) as _;
        if !sidechain::install(rules) || NODE.set(Arc::clone(&node)).is_err() {
            return Err("only one sidechain node can run in a process".into());
        }
        Ok(node)
    }

    /// Connect to the running node, and follow scruple from now on.
    pub fn attach(self: &Arc<Self>, chain: Arc<ChainHub>, mempool: Arc<MempoolHub>) {
        let blocks = Arc::clone(&chain);
        self.rules.set_blocks(Box::new(move |hash| {
            let height = blocks.header_height(&hash)?;
            let block = blocks.block_at_height(height).ok().flatten()?;
            (block.block_hash() == hash).then_some(block)
        }));
        let _ = self.hubs.set(Hubs { chain, mempool });
        let node = Arc::clone(self);
        std::thread::Builder::new()
            .name("scruple".into())
            .spawn(move || {
                let mirror = Arc::clone(&node.mirror);
                mirror.run(|| {
                    if let Err(e) = node.follow_scruple() {
                        warn!("scruple: could not follow a reorg: {e}");
                    }
                });
            })
            .map(drop)
            .unwrap_or_else(|e| warn!("scruple: {e}"));
    }

    fn hubs(&self) -> Result<&Hubs, String> {
        self.hubs.get().ok_or_else(|| "still starting".into())
    }

    fn slot(&self) -> u8 {
        self.mirror.config().slot
    }

    fn active_hash(&self, height: u32) -> Option<BlockHash> {
        let row = self
            .hubs
            .get()?
            .chain
            .query
            .header_at_height(Height(height));
        Some(BlockHash::from_byte_array(row.ok()??.1.hash))
    }

    /// Take back our blocks that refer to scruple blocks which aren't in its best chain any more,
    /// and give those that do now another chance.
    fn follow_scruple(&self) -> Result<(), String> {
        let hub = &self.hubs()?.chain;
        let tip = hub.tip_height().unwrap_or(0);
        // References never decrease along the chain, so the bad ones are at its end.
        let mut lowest = None;
        for height in (1..=tip).rev() {
            let Some(hash) = self.active_hash(height) else {
                break;
            };
            let Some(main_ref) = self.rules.main_ref(hash) else {
                break;
            };
            match self.mirror.status(main_ref) {
                Status::Active => break,
                Status::Inactive => {
                    self.rules.note_inactive(hash, main_ref);
                    lowest = Some((height, hash));
                }
                // Scruple's new chain has yet to grow to that height.
                Status::Unknown => {}
            }
        }
        if let Some((height, hash)) = lowest {
            warn!("scruple: reorg took back our blocks from {height} ({hash}) to {tip}");
            let hub = Arc::clone(hub);
            rbitcoin_net::tip_accept::run_on_tip_accept(move || hub.invalidate_block_inner(hash))
                .map_err(|e| e.to_string())?;
        }
        for hash in self.rules.take_reactivated().map_err(|e| e.to_string())? {
            info!("scruple: block {hash} refers to scruple's best chain again");
            let hub = Arc::clone(hub);
            // Unknown if we only ever saw its hash.
            if let Err(e) = rbitcoin_net::tip_accept::run_on_tip_accept(move || {
                hub.reconsider_block_inner(hash)
            }) {
                warn!("scruple: {hash}: {e}");
            }
        }
        Ok(())
    }

    /// The scruple block that our next block should refer to.
    fn next_main_ref(&self, parent: MainRef) -> Result<MainRef, String> {
        let tip = self.mirror.tip().ok_or("no scruple blocks")?;
        let mut height = tip.height.saturating_sub(MAIN_REF_DEPTH).max(parent.height);
        while height > parent.height + 1
            && self.mirror.deposits(parent.height + 1..height + 1).len() > MAX_DEPOSITS
        {
            height = parent.height + (height - parent.height) / 2;
        }
        self.mirror.at(height).ok_or_else(|| "scruple reorg".into())
    }

    fn build(&self, script: &ScriptBuf) -> Result<Template, String> {
        let Hubs { chain, mempool } = self.hubs()?;
        loop {
            let mark = mempool.template_mark_gen();
            let generation = mempool.generation();
            let tip = chain.tip_header().ok_or("no tip")?;
            let tip_hash = tip.block_hash();
            let tip_height = chain.header_height(&tip_hash).ok_or("no tip")?;
            let height = tip_height + 1;
            let parent = self
                .rules
                .main_ref(tip_hash)
                .ok_or("the tip's reference to scruple is missing")?;
            if self.mirror.status(parent) != Status::Active {
                return Err("scruple reorg: the tip refers to an inactive scruple block".into());
            }
            let main_ref = self.next_main_ref(parent)?;
            let mut output: Vec<_> = self
                .mirror
                .deposits(parent.height + 1..main_ref.height + 1)
                .iter()
                .map(|(destination, amount)| TxOut {
                    value: Amount::from_sat(*amount),
                    script_pubkey: deposit_script(destination),
                })
                .collect();
            let deposits_weight = output.iter().map(|o| o.weight().to_wu()).sum::<u64>();
            let deposits_sigops = output
                .iter()
                .map(|o| o.script_pubkey.count_sigops_legacy() as u64 * 4)
                .sum::<u64>();

            let budget = mempool.template_budget(chain.block_min_tx_fee_sat_kvb());
            let selected = mempool.select_block_template(SelectBudget {
                max_weight_wu: budget.max_weight_wu.saturating_sub(deposits_weight),
                reserved_sigops: budget.reserved_sigops + deposits_sigops,
                ..budget
            });
            if !mempool.template_still_on(mark, &tip_hash.to_byte_array()) {
                continue;
            }
            let fees = selected.iter().map(|(_, s)| s.fee_sat).sum();
            if fees > 0 {
                output.push(TxOut {
                    value: Amount::from_sat(fees),
                    script_pubkey: script.clone(),
                });
            }
            let mut txdata = vec![Transaction {
                version: transaction::Version::TWO,
                lock_time: LockTime::ZERO,
                input: vec![TxIn {
                    previous_output: OutPoint::null(),
                    script_sig: main_ref.coinbase_script(height),
                    sequence: Sequence::MAX,
                    witness: Witness::from_slice(&[[0u8; 32]]),
                }],
                output,
            }];
            txdata.extend(selected.iter().map(|(tx, _)| (**tx).clone()));
            let commitment = witness_commitment(&txdata);
            txdata[0].output.push(TxOut {
                value: Amount::ZERO,
                script_pubkey: commitment,
            });

            let query = &chain.query;
            let now = u32::try_from(chain.clock.now_secs()).unwrap_or(u32::MAX);
            let time = rbitcoin_query::next_block_mintime(query, &self.params, Height(tip_height))
                .map_err(|e| e.to_string())?
                .max(now);
            let bits =
                rbitcoin_query::expected_next_bits(query, &self.params, Height(height), time)
                    .map_err(|e| e.to_string())?;
            let mut block = Block {
                header: Header {
                    version: Version::from_consensus(0x2000_0000),
                    prev_blockhash: tip_hash,
                    merkle_root: TxMerkleNode::all_zeros(),
                    time,
                    bits,
                    nonce: 0,
                },
                txdata,
            };
            block.header.merkle_root = block.compute_merkle_root().ok_or("empty block")?;
            let now = Instant::now();
            return Ok(Template {
                script: script.clone(),
                block,
                height,
                main_ref,
                mempool: generation,
                created: now,
                last_used: now,
            });
        }
    }

    /// `createauxblock`: a block to merge-mine whose fees go to a script.
    pub fn create_aux_block(&self, script: ScriptBuf) -> Result<Value, String> {
        let Hubs { chain, mempool } = self.hubs()?;
        let tip = chain.tip_hash().ok_or("no tip")?;
        let parent = self.rules.main_ref(tip).ok_or("scruple reorg")?;
        let main_ref = self.next_main_ref(parent)?;
        let mut templates = lock(&self.templates);
        templates.retain(|t| t.last_used.elapsed() < TEMPLATE_TTL);
        let fresh = templates.iter().rposition(|t| {
            t.script == script
                && t.block.header.prev_blockhash == tip
                && t.main_ref == main_ref
                && (t.mempool == mempool.generation() || t.created.elapsed() < TEMPLATE_REFRESH)
                // The time in the header shouldn't fall behind.
                && t.created.elapsed() < Duration::from_secs(60)
        });
        let index = match fresh {
            Some(index) => index,
            None => {
                templates.push(self.build(&script)?);
                templates.len() - 1
            }
        };
        let template = &mut templates[index];
        template.last_used = Instant::now();
        let block = &template.block;
        let hash = block.block_hash();
        let fees = block.txdata[0]
            .output
            .iter()
            .filter(|o| o.script_pubkey == template.script)
            .map(|o| o.value.to_sat())
            .sum::<u64>();
        Ok(json!({
            // As in the aux leaf, unlike `hash`.
            "block_hash": hex_encode(hash.to_byte_array()),
            "hash": hash.to_string(),
            "chain_id": scruple_hex(&self.mirror.config().chain_id()),
            "slot": self.slot(),
            "height": template.height,
            "previousblockhash": block.header.prev_blockhash.to_string(),
            "target_bits": block.header.bits.to_consensus(),
            "tx": block.txdata.len(),
            "coinbasevalue": fees,
            "main_ref": {
                "height": template.main_ref.height,
                "hash": scruple_hex(&template.main_ref.hash),
            },
        }))
    }

    /// The block of [`Self::create_aux_block`] that a proof completes. `hash` is the
    /// `block_hash` there. The proof is checked and stored.
    pub fn complete_aux_block(&self, hash: &str, proof: &str) -> Result<Block, String> {
        let bytes = rbitcoin_primitives::hex_decode(hash).map_err(|e| e.to_string())?;
        let hash: [u8; 32] = bytes.try_into().map_err(|_| "bad block hash")?;
        let hash = BlockHash::from_byte_array(hash);
        let proof = rbitcoin_primitives::hex_decode(proof).map_err(|e| e.to_string())?;
        if proof.len() > sidechain::MAX_PROOF_BYTES {
            return Err("the proof is too large".into());
        }
        let block = lock(&self.templates)
            .iter()
            .find(|t| t.block.block_hash() == hash)
            .map(|t| t.block.clone())
            .ok_or("unknown or expired block")?;
        self.rules.verify(hash, block.header.bits, &proof)?;
        self.rules.offer_proof(hash, &proof);
        Ok(block)
    }

    /// `getauxproof`.
    pub fn aux_proof(&self, hash: BlockHash) -> Option<String> {
        self.rules.proof(hash).map(|proof| hex_encode(&proof))
    }

    /// What scruple owes after our tip.
    fn peg_state(&self) -> Result<State, String> {
        let chain = &self.hubs()?.chain;
        let mut history = lock(&self.history);
        history.rewind(|state| {
            self.active_hash(state.height) == Some(state.block)
                && self.mirror.status(state.main_ref) == Status::Active
        });
        if history.last().is_none() {
            let genesis = self.active_hash(0).ok_or("no genesis block")?;
            let main_ref = self.mirror.at(0).ok_or("no scruple blocks")?;
            history.push(State::genesis(genesis, main_ref));
        }
        loop {
            let state = history.last().ok_or("no state")?;
            if chain.tip_height().unwrap_or(0) <= state.height {
                return Ok(state.clone());
            }
            let block = chain
                .block_at_height(state.height + 1)
                .map_err(|e| e.to_string())?
                .ok_or("missing block")?;
            if block.header.prev_blockhash != state.block {
                return Err("reorg, try again".into());
            }
            let main_ref = MainRef::of(&block).ok_or("missing main reference")?;
            if self.mirror.status(main_ref) != Status::Active {
                return Err("scruple reorg, try again".into());
            }
            let payouts = self
                .mirror
                .payouts(state.main_ref.height + 1..main_ref.height + 1);
            let next = state.next(&block, main_ref, &payouts);
            history.push(next);
        }
    }

    /// `getpeginfo`.
    pub fn peg_info(&self) -> Result<Value, String> {
        let state = self.peg_state()?;
        let config = self.mirror.config();
        let bundle = state.bundle();
        let output_json = |output: &scruple::types::Output| {
            json!({
                "receiver":
                    format_address_bech32m(config.network, output.addr_version, &output.addr_hash),
                "amount": output.amount,
            })
        };
        let pending: Vec<_> = state
            .pending
            .iter()
            .enumerate()
            .map(|(index, w)| {
                let mut row = output_json(&w.output);
                row["txid"] = json!(w.outpoint.txid.to_string());
                row["vout"] = json!(w.outpoint.vout);
                row["height"] = json!(w.height);
                row["bundled"] = json!(index < state.bundled);
                row
            })
            .collect();
        let drivechain = config.call("drivechain_info", json!({}));
        let vote = drivechain
            .as_ref()
            .map_or(Value::Null, |info| vote(info, config.slot, bundle.as_ref()));
        Ok(json!({
            "network": config.network.as_str(),
            "slot": config.slot,
            "chain_id": scruple_hex(&config.chain_id()),
            "height": state.height,
            "bestblockhash": state.block.to_string(),
            "main_ref": {
                "height": state.main_ref.height,
                "hash": scruple_hex(&state.main_ref.hash),
            },
            "scruple_height": self.mirror.tip().map(|tip| tip.height),
            "scruple_synced": self.mirror.is_synced(),
            "pending": pending,
            "bundle": bundle.map(|bundle| json!({
                "id": scruple_hex(&bundle.id()),
                "amount": bundle.total(),
                "receivers": bundle.receivers().iter().map(output_json).collect::<Vec<_>>(),
            })),
            "vote": vote,
        }))
    }

    /// `getdepositaddress`: where to pay on scruple to get coins at an address here.
    pub fn deposit_address(&self, script: &ScriptBuf) -> Result<Value, String> {
        let destination = deposit_destination(script)
            .ok_or("deposits can go to P2TR, P2WPKH, P2SH and P2PKH addresses only")?;
        let params = json!({ "slot": self.slot(), "dest": scruple_hex(&destination) });
        let config = self.mirror.config();
        let mut reply = config.call("drivechain_deposit", params.clone())?;
        // For `scruple drivechain deposit`, which can make the deposit refundable.
        reply["slot"] = params["slot"].clone();
        reply["dest"] = params["dest"].clone();
        Ok(reply)
    }

    /// `getpegoutscript`: what to pay to here to get coins at an address on scruple.
    pub fn pegout_script(&self, receiver: &str) -> Result<Value, String> {
        let (version, hash, _) = parse_address_for_network(receiver, self.mirror.config().network)?;
        if !withdrawal_ok(version, u64::MAX) {
            return Err("scruple does not support this address version".into());
        }
        Ok(json!({
            "script": hex_encode(withdrawal_script(version, &hash).as_bytes()),
            "min_sat": DUST_FLOOR,
        }))
    }
}
