//! Coins burned here that scruple still has to pay.
//!
//! This isn't consensus: every node derives it from the blocks, to know which bundle to propose
//! and vote for on scruple. Scruple pays bundles of up to `MAX_BUNDLE` distinct receivers. The
//! chain has one bundle at a time: when it has none, the block that finds withdrawals pending
//! freezes the oldest that fit into one. It doesn't change until scruple pays it, so that miners
//! vote for the same bundle for as long as it takes.

use std::collections::VecDeque;

use bitcoin::{Block, BlockHash, OutPoint};
use rbitcoin_consensus::sidechain::{withdrawal, MainRef};
use scruple::drivechain::{Bundle, MAX_BUNDLE};
use scruple::types::Output;
use serde_json::{json, Value};

/// States to keep, and so the deepest reorg that doesn't start over from genesis.
const MAX_STATES: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Withdrawal {
    pub outpoint: OutPoint,
    /// Our block that has it.
    pub height: u32,
    pub output: Output,
}

/// What is owed after a block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub height: u32,
    pub block: BlockHash,
    pub main_ref: MainRef,
    /// Oldest first.
    pub pending: Vec<Withdrawal>,
    /// How many of them are in the current bundle.
    pub bundled: usize,
}

impl State {
    pub fn genesis(block: BlockHash, main_ref: MainRef) -> Self {
        Self {
            height: 0,
            block,
            main_ref,
            pending: Vec::new(),
            bundled: 0,
        }
    }

    /// The state after the next block. `payouts` are those between the two main references.
    pub fn next(&self, block: &Block, main_ref: MainRef, payouts: &[Output]) -> Self {
        let mut next = self.clone();
        next.height += 1;
        next.block = block.block_hash();
        next.main_ref = main_ref;
        for paid in payouts {
            // Not ours if scruple's miners approved a bundle that isn't.
            if let Some(index) = next.pending.iter().position(|w| w.output == *paid) {
                next.pending.remove(index);
                if index < next.bundled {
                    next.bundled -= 1;
                }
            }
        }
        for tx in block.txdata.iter().skip(1) {
            for (vout, output) in (0..).zip(&tx.output) {
                if let Some((version, hash)) = withdrawal(output.script_pubkey.as_bytes()) {
                    next.pending.push(Withdrawal {
                        outpoint: OutPoint::new(tx.compute_txid(), vout),
                        height: next.height,
                        output: Output::new(version, hash, output.value.to_sat()),
                    });
                }
            }
        }
        if next.bundled == 0 {
            next.bundled = next.bundle_len();
        }
        next
    }

    /// Withdrawals that can share a bundle, which ends before one identical to an earlier one.
    fn bundle_len(&self) -> usize {
        let candidates = &self.pending[..self.pending.len().min(MAX_BUNDLE)];
        (0..candidates.len())
            .find(|i| {
                let output = &candidates[*i].output;
                candidates[..*i].iter().any(|w| w.output == *output)
            })
            .unwrap_or(candidates.len())
    }

    /// The bundle to propose and vote for.
    pub fn bundle(&self) -> Option<Bundle> {
        let bundled = self.pending[..self.bundled].iter();
        Bundle::new(bundled.map(|w| w.output.clone()).collect())
    }
}

/// The states after the last blocks, oldest first.
#[derive(Default)]
pub struct History(VecDeque<State>);

impl History {
    pub fn last(&self) -> Option<&State> {
        self.0.back()
    }

    pub fn push(&mut self, state: State) {
        self.0.push_back(state);
        if self.0.len() > MAX_STATES {
            self.0.pop_front();
        }
    }

    /// Drop the states of blocks that aren't active any more.
    pub fn rewind(&mut self, is_active: impl Fn(&State) -> bool) {
        while self.0.back().is_some_and(|state| !is_active(state)) {
            self.0.pop_back();
        }
    }
}

/// Our vote for a scruple block, given scruple's `drivechain_info`: up on our bundle if it is a
/// candidate or an announced proposal, else down if there are candidates.
pub fn vote(info: &Value, slot: u8, bundle: Option<&Bundle>) -> Value {
    let in_slot = |v: &&Value| v["slot"].as_u64() == Some(u64::from(slot));
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    // Scruple shows an approved bundle here until it pays it. Approving any of it again would
    // pay it twice.
    let is_owed = |bundle: &Bundle| {
        list(&info["owed"])
            .iter()
            .filter(in_slot)
            .flat_map(|owed| list(&owed["receivers"]))
            .filter_map(|r| {
                let (version, hash) =
                    scruple::crypto::parse_address(r["receiver"].as_str()?).ok()?;
                Some(Output::new(version, hash, r["amount"].as_u64()?))
            })
            .any(|output| bundle.receivers().contains(&output))
    };
    let candidates = list(&info["slots"][usize::from(slot)]["candidates"]);
    let ours = bundle
        .filter(|bundle| !is_owed(bundle))
        .map(|bundle| scruple_hex(&bundle.id()))
        .filter(|id| {
            let is_it = |v: &Value| v["bundle"].as_str() == Some(id);
            candidates.iter().any(is_it)
                || list(&info["proposals"]).iter().filter(in_slot).any(is_it)
        });
    match ours {
        Some(id) => json!({ "slot": slot, "vote": "up", "bundle": id }),
        None if !candidates.is_empty() => json!({ "slot": slot, "vote": "down" }),
        None => json!({ "slot": slot, "vote": "abstain" }),
    }
}

/// Hex in scruple's byte order, which is the plain one.
pub fn scruple_hex(bytes: &[u8]) -> String {
    rbitcoin_primitives::hex_encode(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitcoin::absolute::LockTime;
    use bitcoin::block::{Header, Version};
    use bitcoin::hashes::Hash;
    use bitcoin::{transaction, Amount, CompactTarget, Transaction, TxMerkleNode, TxOut};
    use rbitcoin_consensus::sidechain::withdrawal_script;

    const REF: MainRef = MainRef {
        height: 0,
        hash: [0; 32],
    };

    fn block(withdrawals: &[(u8, u64)]) -> Block {
        let tx = |output| Transaction {
            version: transaction::Version::TWO,
            lock_time: LockTime::ZERO,
            input: Vec::new(),
            output,
        };
        let outputs = withdrawals.iter().map(|(receiver, amount)| TxOut {
            value: Amount::from_sat(*amount),
            script_pubkey: withdrawal_script(1, &[*receiver; 32]),
        });
        Block {
            header: Header {
                version: Version::ONE,
                prev_blockhash: BlockHash::all_zeros(),
                merkle_root: TxMerkleNode::all_zeros(),
                time: 0,
                bits: CompactTarget::from_consensus(0),
                nonce: 0,
            },
            txdata: vec![tx(Vec::new()), tx(outputs.collect())],
        }
    }

    fn paid(receiver: u8, amount: u64) -> Output {
        Output::new(1, [receiver; 32], amount)
    }

    #[test]
    fn bundle_is_frozen_until_scruple_pays_it() {
        let start = State::genesis(BlockHash::all_zeros(), REF);
        assert!(start.bundle().is_none());
        let first = start.next(&block(&[(1, 9_000), (2, 9_000), (1, 9_000)]), REF, &[]);
        // The third is identical to the first.
        assert_eq!((first.pending.len(), first.bundled), (3, 2));
        let second = first.next(&block(&[(3, 9_000)]), REF, &[]);
        assert_eq!(second.bundle().unwrap().id(), first.bundle().unwrap().id());
        assert_eq!(second.pending.len(), 4);

        // Somebody else's payout changes nothing.
        let same = second.next(&block(&[]), REF, &[paid(1, 8_000)]);
        assert_eq!((same.pending.len(), same.bundled), (4, 2));

        let settled = second.next(&block(&[]), REF, &[paid(1, 9_000), paid(2, 9_000)]);
        assert_eq!((settled.pending.len(), settled.bundled), (2, 2));
        let receivers = settled.bundle().unwrap();
        assert!(receivers.receivers().contains(&paid(3, 9_000)));
    }

    #[test]
    fn bundle_has_a_maximum_size() {
        let many: Vec<_> = (0..20).map(|n| (n, 9_000)).collect();
        let state = State::genesis(BlockHash::all_zeros(), REF).next(&block(&many), REF, &[]);
        assert_eq!((state.pending.len(), state.bundled), (20, MAX_BUNDLE));
    }

    #[test]
    fn votes_only_for_our_unpaid_bundle() {
        let start = State::genesis(BlockHash::all_zeros(), REF);
        let bundle = start
            .next(&block(&[(1, 9_000)]), REF, &[])
            .bundle()
            .unwrap();
        let id = scruple_hex(&bundle.id());
        let info = |candidates: Value, proposals: Value, owed: Value| {
            json!({
                "slots": [{}, { "candidates": candidates }],
                "proposals": proposals,
                "owed": owed,
            })
        };
        let ours = json!([{ "slot": 1, "bundle": id }]);
        let other = json!([{ "slot": 1, "bundle": "aa" }]);
        let none = json!([]);
        let vote = |info: Value| vote(&info, 1, Some(&bundle))["vote"].clone();
        assert_eq!(vote(info(ours.clone(), none.clone(), none.clone())), "up");
        assert_eq!(vote(info(other.clone(), ours.clone(), none.clone())), "up");
        assert_eq!(
            vote(info(none.clone(), none.clone(), none.clone())),
            "abstain"
        );
        assert_eq!(vote(info(other, none.clone(), none.clone())), "down");
        let address =
            scruple::crypto::format_address_bech32m(scruple::params::Network::Devnet, 1, &[1; 32]);
        let owed = json!([{ "slot": 1, "receivers": [{ "receiver": address, "amount": 9_000 }] }]);
        assert_eq!(vote(info(ours, none, owed)), "down");
    }
}
