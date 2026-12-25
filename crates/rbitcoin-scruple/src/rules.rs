//! The consensus rules that need scruple's chain.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use bitcoin::hashes::Hash;
use bitcoin::{Block, BlockHash, CompactTarget};
use rbitcoin_consensus::sidechain::{
    deposit_script, withdrawal, MainRef, Sidechain, MAIN_REF_INACTIVE, MAIN_REF_UNKNOWN,
    MAX_PROOF_BYTES,
};
use rbitcoin_consensus::ConsensusError;
use rbitcoin_log::warn;
use redb::{Database, ReadableTable, TableDefinition};
use scruple::mergemine::AuxProof;
use scruple::params::{is_supported_addr_version, NetworkParams, DUST_FLOOR};
use scruple::pow::{genesis_randomx_seed, hash_meets_target, randomx_seed_height, SharedVerifier};

use crate::mirror::{Mirror, Status};
use crate::DbError;

/// Block hash to its valid proof.
const PROOFS: TableDefinition<[u8; 32], &[u8]> = TableDefinition::new("proofs");
/// Block hash to the scruple block it refers to. Only of blocks that passed [`Rules::check_block`].
const REFS: TableDefinition<[u8; 32], (u32, [u8; 32])> = TableDefinition::new("refs");
/// Blocks that are invalid only because of scruple's current best chain.
const INACTIVE: TableDefinition<[u8; 32], (u32, [u8; 32])> = TableDefinition::new("inactive");

/// How long to wait for our scruple node when somebody else's is ahead of it.
const MAIN_WAIT: Duration = Duration::from_secs(10);

/// Proofs that wait for their header to be checked: a few `headers` messages.
const MAX_PENDING: usize = 20_000;

/// Different proofs to remember for one header, so that a bad one can't displace a good one.
const MAX_PENDING_PER_HEADER: usize = 4;

#[derive(Default)]
struct Pending {
    proofs: HashMap<BlockHash, Vec<Vec<u8>>>,
    /// Oldest first. Has hashes that are gone from `proofs`.
    order: VecDeque<BlockHash>,
}

impl Pending {
    fn add(&mut self, hash: BlockHash, proof: &[u8]) {
        let known = self.proofs.entry(hash).or_insert_with(|| {
            self.order.push_back(hash);
            Vec::new()
        });
        if known.iter().any(|p| p == proof) {
            return;
        }
        if known.len() == MAX_PENDING_PER_HEADER {
            known.remove(0);
        }
        known.push(proof.to_vec());
        while self.order.len() > MAX_PENDING {
            if let Some(old) = self.order.pop_front() {
                self.proofs.remove(&old);
            }
        }
    }

    fn remove(&mut self, hash: &BlockHash, proof: &[u8]) {
        if let Some(known) = self.proofs.get_mut(hash) {
            known.retain(|p| p != proof);
        }
    }
}

type BlockSource = Box<dyn Fn(BlockHash) -> Option<Block> + Send + Sync>;

pub struct Rules {
    mirror: Arc<Mirror>,
    db: Arc<Database>,
    chain_id: [u8; 32],
    genesis: BlockHash,
    genesis_seed: [u8; 32],
    verifier: SharedVerifier,
    pending: Mutex<Pending>,
    blocks: OnceLock<BlockSource>,
}

fn invalid(reason: &'static str) -> ConsensusError {
    ConsensusError::BadBlock(reason)
}

/// Whether scruple can pay an output that pegs out.
pub fn withdrawal_ok(version: u8, amount: u64) -> bool {
    is_supported_addr_version(version) && amount >= DUST_FLOOR
}

impl Rules {
    pub fn new(
        mirror: Arc<Mirror>,
        db: Arc<Database>,
        genesis: BlockHash,
    ) -> Result<Self, DbError> {
        let txn = db.begin_write()?;
        txn.open_table(PROOFS)?;
        txn.open_table(REFS)?;
        txn.open_table(INACTIVE)?;
        txn.commit()?;
        let network = NetworkParams::for_network(mirror.config().network);
        Ok(Self {
            chain_id: mirror.config().chain_id(),
            genesis,
            genesis_seed: genesis_randomx_seed(&network),
            verifier: SharedVerifier::new(),
            pending: Mutex::default(),
            blocks: OnceLock::new(),
            mirror,
            db,
        })
    }

    /// Where to find blocks whose reference isn't in our database.
    pub fn set_blocks(&self, blocks: BlockSource) {
        let _ = self.blocks.set(blocks);
    }

    fn stored_proof(&self, hash: BlockHash) -> Result<Option<Vec<u8>>, DbError> {
        let table = self.db.begin_read()?.open_table(PROOFS)?;
        let row = table.get(hash.to_byte_array())?;
        Ok(row.map(|row| row.value().to_vec()))
    }

    /// Whether a scruple block that commits to `hash` has enough work for it.
    pub fn verify(&self, hash: BlockHash, bits: CompactTarget, proof: &[u8]) -> Result<(), String> {
        let proof = AuxProof::from_bytes(proof).map_err(|e| e.to_string())?;
        proof.verify_commitment(&self.chain_id, &hash.to_byte_array())?;
        let seed = match randomx_seed_height(proof.height) {
            None => self.genesis_seed,
            Some(height) => {
                let height = u32::try_from(height).map_err(|_| "aux proof: height")?;
                self.mirror
                    .wait_for(height, MAIN_WAIT)
                    .ok_or("aux proof: unknown RandomX seed")?
                    .hash
            }
        };
        let pow = self
            .verifier
            .hash_header(seed, &proof.header)
            .map_err(|e| e.to_string())?;
        match hash_meets_target(&pow, bits.to_consensus()) {
            Ok(true) => Ok(()),
            _ => Err("aux proof: not enough work".into()),
        }
    }

    fn check_pow_inner(&self, headers: &[(BlockHash, CompactTarget)]) -> Result<bool, DbError> {
        let mut unproven = Vec::new();
        {
            let table = self.db.begin_read()?.open_table(PROOFS)?;
            for (hash, bits) in headers {
                if *hash != self.genesis && table.get(hash.to_byte_array())?.is_none() {
                    unproven.push((*hash, *bits));
                }
            }
        }
        if unproven.is_empty() {
            return Ok(true);
        }
        let mut jobs = Vec::with_capacity(unproven.len());
        {
            let pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            for (hash, bits) in &unproven {
                match pending.proofs.get(hash) {
                    Some(proofs) if !proofs.is_empty() => {
                        jobs.push((*hash, *bits, proofs.clone()));
                    }
                    _ => return Ok(false),
                }
            }
        }
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let chunk = jobs.len().div_ceil(threads);
        let results: Vec<_> = std::thread::scope(|scope| {
            let check = |jobs: &[(BlockHash, CompactTarget, Vec<Vec<u8>>)]| -> Vec<_> {
                jobs.iter()
                    .map(|(hash, bits, proofs)| {
                        proofs
                            .iter()
                            .position(|proof| self.verify(*hash, *bits, proof).is_ok())
                    })
                    .collect()
            };
            if jobs.len() == 1 {
                return check(&jobs);
            }
            let threads: Vec<_> = jobs
                .chunks(chunk)
                .map(|jobs| scope.spawn(move || check(jobs)))
                .collect();
            threads
                .into_iter()
                .flat_map(|thread| thread.join().unwrap_or_default())
                .collect()
        });
        let txn = self.db.begin_write()?;
        {
            let mut table = txn.open_table(PROOFS)?;
            for ((hash, _, proofs), valid) in jobs.iter().zip(&results) {
                if let Some(valid) = valid {
                    table.insert(hash.to_byte_array(), proofs[*valid].as_slice())?;
                }
            }
        }
        txn.commit()?;
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        for (hash, _, proofs) in &jobs {
            for proof in proofs {
                pending.remove(hash, proof);
            }
        }
        // A panicked thread leaves `results` short.
        Ok(results.len() == jobs.len() && results.iter().all(Option::is_some))
    }

    /// The scruple block that a block we accepted refers to. Bitcoin's genesis block stands for
    /// scruple's.
    pub fn main_ref(&self, hash: BlockHash) -> Option<MainRef> {
        if hash == self.genesis {
            return self.mirror.at(0);
        }
        let stored = || -> Result<_, DbError> {
            let table = self.db.begin_read()?.open_table(REFS)?;
            let row = table.get(hash.to_byte_array())?;
            Ok(row.map(|row| row.value()))
        };
        match stored() {
            Ok(Some((height, hash))) => Some(MainRef { height, hash }),
            Ok(None) => MainRef::of(&self.blocks.get()?(hash)?),
            Err(e) => {
                warn!("{e}");
                None
            }
        }
    }

    fn insert_ref(
        &self,
        table: TableDefinition<[u8; 32], (u32, [u8; 32])>,
        hash: BlockHash,
        main_ref: MainRef,
    ) {
        let insert = || -> Result<(), DbError> {
            let mut txn = self.db.begin_write()?;
            // Can be read from the block again.
            txn.set_durability(redb::Durability::Eventual);
            txn.open_table(table)?
                .insert(hash.to_byte_array(), (main_ref.height, main_ref.hash))?;
            txn.commit()?;
            Ok(())
        };
        if let Err(e) = insert() {
            warn!("{e}");
        }
    }

    /// Remember a block that would be valid if scruple's best chain were another one.
    pub fn note_inactive(&self, hash: BlockHash, main_ref: MainRef) {
        self.insert_ref(INACTIVE, hash, main_ref);
    }

    /// Forget and return the blocks of [`Self::note_inactive`] that scruple's best chain has now.
    pub fn take_reactivated(&self) -> Result<Vec<BlockHash>, DbError> {
        let mut active = Vec::new();
        for row in self.db.begin_read()?.open_table(INACTIVE)?.iter()? {
            let (hash, main_ref) = row?;
            let (height, main_hash) = main_ref.value();
            let main_ref = MainRef {
                height,
                hash: main_hash,
            };
            if self.mirror.status(main_ref) == Status::Active {
                active.push((height, hash.value()));
            }
        }
        if !active.is_empty() {
            let txn = self.db.begin_write()?;
            {
                let mut table = txn.open_table(INACTIVE)?;
                for (_, hash) in &active {
                    table.remove(hash)?;
                }
            }
            txn.commit()?;
        }
        // Parents first.
        active.sort_unstable();
        Ok(active
            .into_iter()
            .map(|(_, hash)| BlockHash::from_byte_array(hash))
            .collect())
    }
}

impl Sidechain for Rules {
    fn offer_proof(&self, hash: BlockHash, proof: &[u8]) {
        if proof.is_empty() || proof.len() > MAX_PROOF_BYTES || hash == self.genesis {
            return;
        }
        if matches!(self.stored_proof(hash), Ok(Some(_))) {
            return;
        }
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        pending.add(hash, proof);
    }

    fn proof(&self, hash: BlockHash) -> Option<Vec<u8>> {
        self.stored_proof(hash).unwrap_or_else(|e| {
            warn!("{e}");
            None
        })
    }

    fn check_pow(&self, headers: &[(BlockHash, CompactTarget)]) -> bool {
        self.check_pow_inner(headers).unwrap_or_else(|e| {
            warn!("{e}");
            false
        })
    }

    fn withdrawal_ok(&self, version: u8, sat: u64) -> bool {
        withdrawal_ok(version, sat)
    }

    fn check_block(&self, block: &Block, fees: i64) -> Result<(), ConsensusError> {
        for (index, tx) in block.txdata.iter().enumerate() {
            for output in &tx.output {
                let Some((version, _)) = withdrawal(output.script_pubkey.as_bytes()) else {
                    continue;
                };
                if index == 0 || !withdrawal_ok(version, output.value.to_sat()) {
                    return Err(invalid("bad-txns-pegout"));
                }
            }
        }

        let main_ref = MainRef::of(block).ok_or_else(|| invalid("bad-cb-main-ref"))?;
        let parent = self
            .main_ref(block.header.prev_blockhash)
            .ok_or_else(|| invalid(MAIN_REF_UNKNOWN))?;
        if main_ref.height < parent.height {
            return Err(invalid("bad-cb-main-ref-order"));
        }
        // Between these two, scruple may reorg. Then the watcher invalidates the block.
        self.mirror.wait_for(main_ref.height, MAIN_WAIT);
        match self.mirror.status(main_ref) {
            Status::Active => {}
            Status::Unknown => return Err(invalid(MAIN_REF_UNKNOWN)),
            Status::Inactive => {
                self.note_inactive(block.block_hash(), main_ref);
                return Err(invalid(MAIN_REF_INACTIVE));
            }
        }

        let deposits = self.mirror.deposits(parent.height + 1..main_ref.height + 1);
        let outputs = &block.txdata[0].output;
        let paid = outputs.get(..deposits.len()).is_some_and(|outputs| {
            outputs.iter().zip(&deposits).all(|(output, deposit)| {
                output.value.to_sat() == deposit.1
                    && output.script_pubkey == deposit_script(&deposit.0)
            })
        });
        if !paid {
            return Err(invalid("bad-cb-deposits"));
        }
        let rest = outputs[deposits.len()..]
            .iter()
            .try_fold(0u64, |sum, output| sum.checked_add(output.value.to_sat()));
        if rest.is_none_or(|rest| i64::try_from(rest).map_or(true, |rest| rest > fees)) {
            return Err(invalid("bad-cb-amount"));
        }
        self.insert_ref(REFS, block.block_hash(), main_ref);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mirror::tests::{hash, with_events};
    use crate::mirror::Events;
    use bitcoin::blockdata::constants::genesis_block;
    use bitcoin::{Amount, ScriptBuf, TxOut};
    use rbitcoin_consensus::sidechain::withdrawal_script;
    use scruple::crypto::merkle_root;
    use scruple::mergemine::{aux_leaf, aux_root, commitment_address};
    use scruple::types::{Block as ScrupleBlock, BlockHeader, Output, Transaction};

    const FEE: i64 = 1_000;

    fn deposit(n: u8) -> Events {
        Events {
            deposits: vec![([n; 32], u64::from(n))],
            payouts: Vec::new(),
        }
    }

    /// Scruple blocks 0 to 4, with deposits in 1, 2 and 4.
    fn rules() -> Rules {
        let events = vec![
            Events::default(),
            deposit(1),
            deposit(2),
            Events::default(),
            deposit(4),
        ];
        let mirror = Arc::new(with_events(events));
        let db = Database::builder()
            .create_with_backend(redb::backends::InMemoryBackend::new())
            .unwrap();
        let genesis = genesis_block(bitcoin::Network::Regtest).block_hash();
        Rules::new(mirror, Arc::new(db), genesis).unwrap()
    }

    fn output(value: u64, script_pubkey: ScriptBuf) -> TxOut {
        TxOut {
            value: Amount::from_sat(value),
            script_pubkey,
        }
    }

    fn deposit_output(n: u8) -> TxOut {
        output(u64::from(n), deposit_script(&[n; 32]))
    }

    fn block(parent: BlockHash, main_ref: MainRef, outputs: Vec<TxOut>) -> Block {
        let mut block = genesis_block(bitcoin::Network::Regtest);
        block.header.prev_blockhash = parent;
        block.txdata[0].input[0].script_sig = main_ref.coinbase_script(1);
        block.txdata[0].output = outputs;
        block.header.merkle_root = block.compute_merkle_root().unwrap();
        block
    }

    fn at(height: u32) -> MainRef {
        MainRef {
            height,
            hash: hash(height),
        }
    }

    fn reason(result: Result<(), ConsensusError>) -> &'static str {
        match result {
            Ok(()) => "ok",
            Err(ConsensusError::BadBlock(reason)) => reason,
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn coinbase_pays_exactly_the_new_deposits() {
        let rules = rules();
        let check = |outputs| reason(rules.check_block(&block(rules.genesis, at(3), outputs), FEE));
        let fee = |value| output(value, ScriptBuf::new());
        let (one, two) = (deposit_output(1), deposit_output(2));
        assert_eq!(check(vec![one.clone(), two.clone(), fee(1_000)]), "ok");
        assert_eq!(check(vec![one.clone(), two.clone()]), "ok");
        for bad in [
            vec![],
            vec![one.clone()],
            vec![two.clone(), one.clone()],
            vec![one.clone(), output(3, two.script_pubkey.clone())],
            vec![one.clone(), output(2, one.script_pubkey.clone())],
        ] {
            assert_eq!(check(bad), "bad-cb-deposits");
        }
        let excess = vec![one.clone(), two.clone(), fee(1_000), fee(1)];
        assert_eq!(check(excess), "bad-cb-amount");
        let overflow = vec![one.clone(), two.clone(), fee(u64::MAX), fee(u64::MAX)];
        assert_eq!(check(overflow), "bad-cb-amount");
        // Paid twice.
        let twice = vec![one.clone(), two.clone(), one];
        assert_eq!(
            reason(rules.check_block(&block(rules.genesis, at(3), twice), 0)),
            "bad-cb-amount"
        );
    }

    #[test]
    fn child_goes_on_from_the_reference_of_its_parent() {
        let rules = rules();
        let parent = block(
            rules.genesis,
            at(2),
            vec![deposit_output(1), deposit_output(2)],
        );
        assert_eq!(reason(rules.check_block(&parent, 0)), "ok");
        let hash = parent.block_hash();
        let check =
            |height, outputs| reason(rules.check_block(&block(hash, at(height), outputs), 0));
        assert_eq!(check(2, vec![]), "ok");
        assert_eq!(check(4, vec![deposit_output(4)]), "ok");
        assert_eq!(
            check(4, vec![deposit_output(2), deposit_output(4)]),
            "bad-cb-deposits"
        );
        assert_eq!(check(1, vec![]), "bad-cb-main-ref-order");
        let no_ref = genesis_block(bitcoin::Network::Regtest);
        assert_eq!(reason(rules.check_block(&no_ref, 0)), "bad-cb-main-ref");
    }

    #[test]
    fn block_of_another_scruple_chain_gets_another_chance() {
        let rules = rules();
        let other = MainRef {
            height: 2,
            hash: [9; 32],
        };
        let orphan = block(rules.genesis, other, vec![]);
        assert_eq!(reason(rules.check_block(&orphan, 0)), MAIN_REF_INACTIVE);
        assert!(rules.take_reactivated().unwrap().is_empty());
        rules.note_inactive(orphan.block_hash(), at(2));
        assert_eq!(rules.take_reactivated().unwrap(), [orphan.block_hash()]);
        assert!(rules.take_reactivated().unwrap().is_empty());
    }

    #[test]
    fn withdrawals_that_scruple_cannot_pay_are_invalid() {
        let rules = rules();
        let check = |version, value| {
            let mut block = block(rules.genesis, at(0), vec![]);
            let mut tx = block.txdata[0].clone();
            tx.output = vec![output(value, withdrawal_script(version, &[1; 32]))];
            block.txdata.push(tx);
            reason(rules.check_block(&block, 0))
        };
        assert_eq!(check(1, 5_000), "ok");
        assert_eq!(check(1, 4_999), "bad-txns-pegout");
        assert_eq!(check(99, 5_000), "bad-txns-pegout");
        let coinbase = vec![output(5_000, withdrawal_script(1, &[1; 32]))];
        let coinbase = block(rules.genesis, at(0), coinbase);
        assert_eq!(
            reason(rules.check_block(&coinbase, 9_000)),
            "bad-txns-pegout"
        );
    }

    /// A scruple block that commits to `hash`, whose work meets `bits`.
    fn mine(rules: &Rules, chain_id: &[u8; 32], hash: BlockHash, bits: CompactTarget) -> Vec<u8> {
        let miner_pk = [3; 83];
        let leaves = [aux_leaf(chain_id, &hash.to_byte_array())];
        let address = commitment_address(&miner_pk, &aux_root(&leaves));
        let coinbase = Transaction {
            coinbase_height: Some(1),
            inputs: Vec::new(),
            outputs: vec![Output::new(2, address, 1)],
            auth: Vec::new(),
        };
        let transactions = vec![coinbase];
        let mut combined = merkle_root(&[transactions[0].txid()]).to_vec();
        combined.extend(merkle_root(&[transactions[0].wtxid()]));
        let mut block = ScrupleBlock {
            header: BlockHeader {
                version: 1,
                prev_hash: [0; 32],
                merkle_root: scruple::crypto::blake3_domain(b"scruple-block-root-v1", &combined),
                timestamp: 0,
                target_bits: 0x207f_ffff,
                nonce: 0,
            },
            transactions,
        };
        loop {
            let pow = rules
                .verifier
                .hash_header(rules.genesis_seed, &block.header);
            if hash_meets_target(&pow.unwrap(), bits.to_consensus()).unwrap() {
                return AuxProof::build(&block, 1, miner_pk, &leaves, 0).to_bytes();
            }
            block.header.nonce += 1;
        }
    }

    #[test]
    fn only_a_proof_for_this_block_and_chain_counts() {
        let rules = rules();
        let bits = CompactTarget::from_consensus(0x207f_ffff);
        let hard = CompactTarget::from_consensus(0x0300_0001);
        let block = BlockHash::from_byte_array([1; 32]);
        let other = BlockHash::from_byte_array([2; 32]);
        let good = mine(&rules, &rules.chain_id, block, bits);
        assert!(good.len() <= MAX_PROOF_BYTES);

        assert!(rules.check_pow(&[(rules.genesis, hard)]));
        assert!(!rules.check_pow(&[(block, bits)]));
        for (hash, bits, proof) in [
            (other, bits, good.clone()),
            (block, hard, good.clone()),
            (block, bits, good[..good.len() - 1].to_vec()),
            (block, bits, mine(&rules, &[8; 32], block, bits)),
        ] {
            rules.offer_proof(hash, &proof);
            assert!(!rules.check_pow(&[(hash, bits)]));
            assert_eq!(rules.proof(hash), None);
        }
        // Bad ones from somebody else don't get in the way.
        for n in 0..3 {
            rules.offer_proof(block, &[n; 100]);
        }
        rules.offer_proof(block, &good);
        assert!(!rules.check_pow(&[(block, bits), (other, bits)]));
        rules.offer_proof(block, &good);
        assert!(rules.check_pow(&[(block, bits)]));
        assert_eq!(rules.proof(block), Some(good));
    }
}
