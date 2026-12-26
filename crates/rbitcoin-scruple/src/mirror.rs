//! Scruple's best chain as our slot sees it.
//!
//! Consensus asks about old scruple blocks all the time, so they are copied from the scruple node
//! once and kept in our own database.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use rbitcoin_consensus::sidechain::MainRef;
use rbitcoin_log::{info, warn};
use redb::{Database, ReadableTable, TableDefinition};
use scruple::drivechain_history::SlotBlock;
use scruple::types::Output;
use serde_json::json;

use crate::{Config, DbError};

/// Scruple height to [`encode`]d block.
const BLOCKS: TableDefinition<u32, &[u8]> = TableDefinition::new("scruple_blocks");

const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// Blocks per database transaction while catching up.
const BATCH: usize = 500;

/// What a scruple block did to our slot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Events {
    /// Destination here and amount, in order.
    pub deposits: Vec<([u8; 32], u64)>,
    /// Peg-outs that were paid.
    pub payouts: Vec<Output>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Active,
    /// Another scruple block is active at that height.
    Inactive,
    /// Above the tip.
    Unknown,
}

#[derive(Default)]
struct State {
    /// Hash by height.
    hashes: Vec<[u8; 32]>,
    /// Only the blocks that did something.
    events: BTreeMap<u32, Events>,
    /// Whether the last poll reached the scruple node's tip.
    synced: bool,
    /// Changes with the tip.
    generation: u64,
}

pub struct Mirror {
    config: Config,
    db: Arc<Database>,
    state: Mutex<State>,
    changed: Condvar,
}

fn encode(hash: &[u8; 32], events: &Events) -> Vec<u8> {
    let mut out = hash.to_vec();
    out.extend((events.deposits.len() as u32).to_le_bytes());
    for (destination, amount) in &events.deposits {
        out.extend(destination);
        out.extend(amount.to_le_bytes());
    }
    for output in &events.payouts {
        out.push(output.addr_version);
        out.extend(output.addr_hash);
        out.extend(output.amount.to_le_bytes());
    }
    out
}

fn decode(mut bytes: &[u8]) -> Option<([u8; 32], Events)> {
    fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
        let (head, rest) = bytes.split_first_chunk::<N>()?;
        *bytes = rest;
        Some(*head)
    }
    let hash = take(&mut bytes)?;
    let mut events = Events::default();
    for _ in 0..u32::from_le_bytes(take(&mut bytes)?) {
        let destination = take(&mut bytes)?;
        let amount = u64::from_le_bytes(take(&mut bytes)?);
        events.deposits.push((destination, amount));
    }
    while !bytes.is_empty() {
        let [version] = take(&mut bytes)?;
        let hash = take(&mut bytes)?;
        let amount = u64::from_le_bytes(take(&mut bytes)?);
        events.payouts.push(Output::new(version, hash, amount));
    }
    Some((hash, events))
}

fn parse_header(header: &serde_json::Value) -> Option<(u32, [u8; 32])> {
    let bytes = rbitcoin_primitives::hex_decode(header["hash"].as_str()?).ok()?;
    let height = u32::try_from(header["height"].as_u64()?).ok()?;
    Some((height, bytes.try_into().ok()?))
}

impl Mirror {
    pub fn open(config: Config, db: Arc<Database>) -> Result<Self, DbError> {
        let mut state = State::default();
        let txn = db.begin_write()?;
        {
            let mut table = txn.open_table(BLOCKS)?;
            let mut bad = None;
            for row in table.iter()? {
                let (height, bytes) = row?;
                let height = height.value();
                match decode(bytes.value()) {
                    Some((hash, events)) if height as usize == state.hashes.len() => {
                        state.hashes.push(hash);
                        if events != Events::default() {
                            state.events.insert(height, events);
                        }
                    }
                    _ => {
                        bad = Some(height);
                        break;
                    }
                }
            }
            if let Some(height) = bad {
                table.retain_in(height.., |_, _| false)?;
            }
        }
        txn.commit()?;
        Ok(Self {
            config,
            db,
            state: Mutex::new(state),
            changed: Condvar::new(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn tip(&self) -> Option<MainRef> {
        let state = self.lock();
        let hash = *state.hashes.last()?;
        Some(MainRef {
            height: state.hashes.len() as u32 - 1,
            hash,
        })
    }

    pub fn is_synced(&self) -> bool {
        self.lock().synced
    }

    pub fn generation(&self) -> u64 {
        self.lock().generation
    }

    pub fn at(&self, height: u32) -> Option<MainRef> {
        let hash = *self.lock().hashes.get(height as usize)?;
        Some(MainRef { height, hash })
    }

    /// The block at a height, for which a node that lags behind may have to wait.
    pub fn wait_for(&self, height: u32, timeout: Duration) -> Option<MainRef> {
        let deadline = Instant::now() + timeout;
        let mut state = self.lock();
        loop {
            if let Some(hash) = state.hashes.get(height as usize) {
                return Some(MainRef {
                    height,
                    hash: *hash,
                });
            }
            let left = deadline.checked_duration_since(Instant::now())?;
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    pub fn status(&self, main_ref: MainRef) -> Status {
        match self.at(main_ref.height) {
            Some(active) if active == main_ref => Status::Active,
            Some(_) => Status::Inactive,
            None => Status::Unknown,
        }
    }

    /// Deposits of a range of blocks, in order.
    pub fn deposits(&self, heights: Range<u32>) -> Vec<([u8; 32], u64)> {
        let state = self.lock();
        let events = state.events.range(heights);
        events
            .flat_map(|(_, events)| events.deposits.iter().copied())
            .collect()
    }

    /// Payouts of a range of blocks, in order.
    pub fn payouts(&self, heights: Range<u32>) -> Vec<Output> {
        let state = self.lock();
        let events = state.events.range(heights);
        events
            .flat_map(|(_, events)| events.payouts.iter().cloned())
            .collect()
    }

    fn header(&self, params: serde_json::Value) -> Result<Option<(u32, [u8; 32])>, String> {
        let reply = self.config.node.call("get_headers", params)?;
        let headers = reply["headers"]
            .as_array()
            .ok_or("scruple node: bad reply to get_headers")?;
        let Some(header) = headers.first() else {
            return Ok(None);
        };
        parse_header(header)
            .map(Some)
            .ok_or_else(|| "scruple node: bad reply to get_headers".into())
    }

    fn block(&self, height: u32) -> Result<SlotBlock, String> {
        let reply = self
            .config
            .node
            .call("drivechain_block", json!({ "height": height }))?;
        SlotBlock::from_json(&reply, self.config.slot)
            .filter(|block| block.height == u64::from(height))
            .ok_or_else(|| "scruple node: bad reply to drivechain_block".into())
    }

    /// Replace everything from `from` on.
    fn write(&self, from: u32, blocks: Vec<([u8; 32], Events)>) -> Result<(), DbError> {
        let txn = self.db.begin_write()?;
        {
            let mut table = txn.open_table(BLOCKS)?;
            table.retain_in(from.., |_, _| false)?;
            for (height, (hash, events)) in (from..).zip(&blocks) {
                table.insert(height, encode(hash, events).as_slice())?;
            }
        }
        txn.commit()?;
        let mut state = self.lock();
        state.hashes.truncate(from as usize);
        let _ = state.events.split_off(&from);
        for (height, (hash, events)) in (from..).zip(blocks) {
            state.hashes.push(hash);
            if events != Events::default() {
                state.events.insert(height, events);
            }
        }
        state.generation += 1;
        self.changed.notify_all();
        Ok(())
    }

    /// Follow the scruple node to its tip. True if anything changed.
    pub fn poll(&self) -> Result<bool, String> {
        let result = self.poll_inner();
        self.lock().synced = result.is_ok();
        result
    }

    fn poll_inner(&self) -> Result<bool, String> {
        let mut changed = false;
        loop {
            let (tip_height, tip_hash) = self
                .header(json!({ "count": 1 }))?
                .ok_or("scruple node: no headers")?;
            let tip = MainRef {
                height: tip_height,
                hash: tip_hash,
            };
            if self.tip() == Some(tip) {
                return Ok(changed);
            }
            // Where our copy leaves scruple's best chain.
            let ours = self.lock().hashes.len() as u32;
            let mut from = ours.min(tip_height + 1);
            while from > 0 {
                let theirs = self.header(json!({ "from_height": from - 1, "count": 1 }))?;
                if theirs
                    .is_some_and(|(height, hash)| self.at(height).is_some_and(|m| m.hash == hash))
                {
                    break;
                }
                from -= 1;
            }
            let mut prev = from.checked_sub(1).and_then(|h| self.at(h)).map(|m| m.hash);
            let mut blocks = Vec::new();
            for height in from..=tip_height {
                let block = self.block(height)?;
                if prev.is_some_and(|prev| prev != block.prev_hash) {
                    // It reorged meanwhile. The next round finds the fork.
                    break;
                }
                prev = Some(block.hash);
                let events = Events {
                    deposits: block.deposits,
                    payouts: block.payouts,
                };
                blocks.push((block.hash, events));
                if blocks.len() == BATCH {
                    break;
                }
            }
            if blocks.is_empty() {
                continue;
            }
            let reached = from + blocks.len() as u32 - 1;
            if from < ours {
                info!("scruple: reorg from height {from} to {reached}");
            }
            self.write(from, blocks).map_err(|e| e.to_string())?;
            changed = true;
            if tip_height - reached > 0 {
                info!("scruple: read block {reached} of {tip_height}");
            }
        }
    }

    /// Poll forever. `on_change` runs after every change and once at the start.
    pub fn run(&self, mut on_change: impl FnMut()) {
        let mut last_error = None;
        on_change();
        loop {
            match self.poll() {
                Ok(changed) => {
                    if last_error.take().is_some() {
                        info!("scruple: the scruple node answers again");
                    }
                    if changed {
                        on_change();
                    }
                }
                Err(e) => {
                    if last_error.as_ref() != Some(&e) {
                        warn!("scruple: {e}");
                        last_error = Some(e);
                    }
                }
            }
            std::thread::sleep(POLL_INTERVAL);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn hash(height: u32) -> [u8; 32] {
        let mut hash = [0xab; 32];
        hash[..4].copy_from_slice(&height.to_le_bytes());
        hash
    }

    pub(crate) fn with_events(events: Vec<Events>) -> Mirror {
        let db = Database::builder()
            .create_with_backend(redb::backends::InMemoryBackend::new())
            .unwrap();
        let config = Config {
            node: crate::ScrupleNode::new(None, Some("/nonexistent".into())),
            network: scruple::params::Network::Devnet,
            slot: 1,
            block_time: 600,
        };
        let mirror = Mirror::open(config, Arc::new(db)).unwrap();
        let blocks = (0..).zip(events).map(|(h, e)| (hash(h), e)).collect();
        mirror.write(0, blocks).unwrap();
        mirror
    }

    #[test]
    fn survives_a_restart_and_a_reorg() {
        let deposit = |n: u8| Events {
            deposits: vec![([n; 32], u64::from(n))],
            payouts: vec![Output::new(1, [n; 32], 7)],
        };
        let mirror = with_events(vec![Events::default(), deposit(1), deposit(2)]);
        assert_eq!(mirror.deposits(1..3), [([1; 32], 1), ([2; 32], 2)]);

        let old = mirror.at(2).unwrap();
        mirror.write(2, vec![([9; 32], deposit(3))]).unwrap();
        assert_eq!(mirror.status(old), Status::Inactive);
        assert_eq!(mirror.status(mirror.at(1).unwrap()), Status::Active);
        let ahead = MainRef {
            height: 3,
            hash: [9; 32],
        };
        assert_eq!(mirror.status(ahead), Status::Unknown);

        let again = Mirror::open(mirror.config.clone(), mirror.db.clone()).unwrap();
        assert_eq!(again.tip(), mirror.tip());
        assert_eq!(again.deposits(0..9), [([1; 32], 1), ([3; 32], 3)]);
        assert_eq!(again.payouts(2..3), deposit(3).payouts);
    }
}
