//! Blocks on demand, for tests. They need no scruple, only a
//! [`rbitcoin_consensus::fake_scruple`].

use super::*;
use rbitcoin_consensus::try_mine_regtest_paying_bits;

/// Transactions for the first block of one `generate` call.
///
/// `Pool` is resolved only while `generate_lock` is held, so the next call
/// sees removals from the call that just confirmed.
enum GenerateFirst {
    Chosen(Vec<Transaction>),
    Pool,
}

impl ChainHub {
    /// Core `UpdateTime`: the clock, raised to
    /// [`rbitcoin_query::next_block_mintime`]. Past the future limit no block
    /// on the tip is valid yet, and Core's `CreateNewBlock` refuses
    /// (bitcoin/bitcoin#36192).
    #[doc(hidden)]
    pub fn generate_block_time(&self, tip_h: u32) -> Result<u32, NetError> {
        let mintime = rbitcoin_query::next_block_mintime(self.query.as_ref(), Height(tip_h))
            .map_err(NetError::from_confirm)?;
        let now = self.clock.now_secs();
        let time = mintime.max(now as u32);
        if rbitcoin_consensus::time_too_new(time, now) {
            return Err(NetError::Rules(
                rbitcoin_consensus::ConsensusError::BadHeader("timestamp too far in future"),
            ));
        }
        Ok(time)
    }

    /// Mine one block paying `script_pubkey` without connecting it.
    ///
    /// `generateblock` with `submit=false` returns the hex for `submitheader`.
    pub fn assemble_block_to_script(
        &self,
        script_pubkey: ScriptBuf,
        extra_txs: Vec<Transaction>,
    ) -> Result<bitcoin::Block, NetError> {
        self.ensure_genesis()?;
        let tip_h = self
            .tip_height()
            .ok_or(NetError::Protocol("generate: no tip"))?;
        let prev = self
            .tip_hash()
            .ok_or(NetError::Protocol("generate: no tip hash"))?;
        let time = self.generate_block_time(tip_h)?;
        self.mine_paying_block(
            prev,
            time,
            tip_h.saturating_add(1),
            script_pubkey,
            extra_txs,
        )
    }

    /// Regtest mines at the next-work bits. The header version is
    /// [`Self::gbt_block_version`].
    #[doc(hidden)]
    pub fn mine_paying_block(
        &self,
        prev: BlockHash,
        time: u32,
        height: u32,
        script_pubkey: ScriptBuf,
        extra_txs: Vec<Transaction>,
    ) -> Result<bitcoin::Block, NetError> {
        let version = self.gbt_block_version();
        let bits =
            rbitcoin_query::expected_next_bits(self.query.as_ref(), &self.params, Height(height))
                .map_err(NetError::from_confirm)?;
        try_mine_regtest_paying_bits(prev, time, height, script_pubkey, extra_txs, bits, version)
            .map_err(|e| NetError::Consensus(e.into()))
    }

    /// One `generate` call refuses more than this many blocks.
    #[doc(hidden)]
    pub const GENERATE_MAX_BLOCKS: u32 = 10_000;

    #[doc(hidden)]
    pub fn refuse_over_cap(nblocks: u32, cap: u32) -> Result<(), NetError> {
        if nblocks > cap {
            return Err(NetError::Consensus(format!(
                "nblocks too large (max {cap})"
            )));
        }
        Ok(())
    }

    /// When the next of `left` blocks is mined, so that the last one is mined now. They are the
    /// time after each other that blocks should take, or a second if there is no room for that, or
    /// they would soon be hard to mine.
    fn spread(&self, prev_time: u32, left: u32) -> u32 {
        let now = self.clock.now_secs() as u32;
        let step = (now.saturating_sub(prev_time) / left).min(self.params.block_time);
        if step == 0 {
            prev_time + 1
        } else {
            now - step * (left - 1)
        }
    }

    #[cfg(debug_assertions)]
    fn generate_stopped(stop: u32, index: u32) -> bool {
        stop != 0 && index == stop
    }

    /// Confirm `nblocks` empty regtest blocks through [`rbitcoin_query::confirm_wire_run`].
    ///
    /// IBD packs at most 144 blocks into one confirm wave. A long fixture uses
    /// that wave. [`Self::generate_to_script_for_rpc_async`] still accepts one block at a time
    /// on `tip-accept` when the test needs chosen txs or the lane.
    #[doc(hidden)]
    pub fn confirm_empty_regtest(&self, nblocks: u32) -> Result<Vec<BlockHash>, NetError> {
        if nblocks == 0 {
            return Ok(Vec::new());
        }
        Self::refuse_over_cap(nblocks, Self::GENERATE_MAX_BLOCKS)?;
        self.ensure_genesis()?;
        // Same hard cap as `CONFIRM_RUN_MAX_BLOCKS` in the IBD packer.
        const WAVE: u32 = 144;
        let mut hashes = Vec::with_capacity(nblocks as usize);
        let mut left = nblocks;
        while left > 0 {
            let n = left.min(WAVE);
            let tip_h = self
                .tip_height()
                .ok_or(NetError::Protocol("confirm: no tip"))?;
            let mut prev = self
                .tip_hash()
                .ok_or(NetError::Protocol("confirm: no tip hash"))?;
            let mut prev_time = self
                .tip_header()
                .ok_or(NetError::Protocol("confirm: no tip"))?
                .time;
            let mut blocks = Vec::with_capacity(n as usize);
            for i in 0..n {
                let height = tip_h.saturating_add(1).saturating_add(i);
                let time = self.spread(prev_time, left - i);
                let block = rbitcoin_consensus::mine_empty_regtest(prev, time, height);
                prev_time = time;
                prev = block.block_hash();
                hashes.push(prev);
                blocks.push((Height(height), block));
            }
            rbitcoin_query::confirm_wire_run(&self.query, &self.params, self.milestone, &blocks)
                .map_err(NetError::from_confirm)?;
            left = left.saturating_sub(n);
        }
        self.ensure_chain_work_prefix()?;
        // `generate_to_script_for_rpc_async` seals write-behind indexes before it returns.
        // A fixture that turned the filter index on needs that same watermark.
        self.drain_generate_indexes();
        Ok(hashes)
    }

    /// HTTP `generate*`. Mines off the blocking pool and awaits each connect
    /// on `tip-accept`, so a pool thread is not held across the block.
    pub async fn generate_to_script_for_rpc_async(
        self: &std::sync::Arc<Self>,
        nblocks: u32,
        script_pubkey: ScriptBuf,
        extra_txs: Vec<Transaction>,
        record_assembly: bool,
    ) -> Result<Vec<BlockHash>, NetError> {
        self.generate_paying_async(
            nblocks,
            script_pubkey,
            GenerateFirst::Chosen(extra_txs),
            record_assembly,
        )
        .await
    }

    /// RPC `generate` / `generatetoaddress` / `generatetodescriptor`.
    ///
    /// The pool is read after [`Self::generate_lock`] is held. A second call
    /// waits, then selects what the first call left.
    #[doc(hidden)]
    pub async fn generate_pool_for_rpc_async(
        self: &std::sync::Arc<Self>,
        nblocks: u32,
        script_pubkey: ScriptBuf,
    ) -> Result<Vec<BlockHash>, NetError> {
        self.generate_paying_async(nblocks, script_pubkey, GenerateFirst::Pool, true)
            .await
    }

    async fn generate_paying_async(
        self: &std::sync::Arc<Self>,
        nblocks: u32,
        script_pubkey: ScriptBuf,
        first: GenerateFirst,
        record_assembly: bool,
    ) -> Result<Vec<BlockHash>, NetError> {
        if nblocks == 0 {
            return Ok(Vec::new());
        }
        Self::refuse_over_cap(nblocks, Self::GENERATE_MAX_BLOCKS)?;
        // Accept and the blocksonly pool removal share this task. Dropping
        // the request must not leave a connected block's txs in the pool.
        let hub = std::sync::Arc::clone(self);
        crate::reactor::spawn_with_store_budget(async move {
            if hub.tip_height().is_none() {
                let hub_g = std::sync::Arc::clone(&hub);
                crate::tip_accept::run_on_tip_accept_async(move || hub_g.ensure_genesis_inner())
                    .await?;
            }
            let _guard = hub.generate_lock.lock().await;
            let mut hashes = Vec::with_capacity(nblocks as usize);
            let mut extras = match first {
                GenerateFirst::Chosen(txs) => txs,
                GenerateFirst::Pool => {
                    let hub = std::sync::Arc::clone(&hub);
                    crate::reactor::off_pool(move || hub.pool_txs_for_generate()).await
                }
            };
            for i in 0..nblocks {
                #[cfg(debug_assertions)]
                if Self::generate_stopped(hub.generate_fail_before.load(Ordering::Relaxed), i) {
                    return Err(NetError::Consensus(
                        "generate lost the tip during proof-of-work".into(),
                    ));
                }
                let txs = if i == 0 {
                    std::mem::take(&mut extras)
                } else {
                    Vec::new()
                };
                let ids: Vec<Txid> = txs.iter().map(|tx| tx.compute_txid()).collect();
                if record_assembly {
                    let weight = txs.iter().map(|tx| tx.weight().to_wu()).sum();
                    hub.note_block_assembled(weight, txs.len());
                }
                hashes.push(
                    hub.mine_and_accept_paying_async(&script_pubkey, txs, nblocks - i)
                        .await?,
                );
                if !ids.is_empty() {
                    Self::park_before_generate_commit(&hub).await;
                    if let Some(mp) = hub.mempool().cloned() {
                        crate::reactor::off_pool(move || mp.commit_generated_txids(&ids))
                            .await
                            .map_err(|e| NetError::Consensus(e.to_string()))?;
                    }
                }
            }
            let hub_d = std::sync::Arc::clone(&hub);
            crate::reactor::off_pool(move || hub_d.drain_generate_indexes()).await;
            Ok(hashes)
        })
        .await
        .expect("generate")
    }

    /// Test latch between accept and `commit_generated_txids`. Release builds
    /// return at once. The wait is on the generate task: aborting the request
    /// does not cancel it.
    async fn park_before_generate_commit(hub: &ChainHub) {
        #[cfg(not(debug_assertions))]
        let _ = hub;
        #[cfg(debug_assertions)]
        if hub.pause_before_generate_commit.load(Ordering::Acquire) {
            hub.generate_commit_parked.store(true, Ordering::Release);
            while hub.pause_before_generate_commit.load(Ordering::Acquire) {
                tokio::task::yield_now().await;
            }
            hub.generate_commit_parked.store(false, Ordering::Release);
        }
    }

    fn drain_generate_indexes(&self) {
        if let Err(e) = self.query.apply_sh_pending() {
            rbitcoin_log::warn!("generate: SH write-behind drain: {e}");
        }
        if let Err(e) = rbitcoin_query::build_indexes_released(&self.query) {
            rbitcoin_log::warn!("generate: index write-behind drain: {e}");
        }
    }

    /// Live pool transactions for the first block of `generate`.
    ///
    /// Caller holds `generate_lock`. The copy does not remove them;
    /// `commit_generated_txids` does that after the block is accepted.
    fn pool_txs_for_generate(&self) -> Vec<Transaction> {
        self.mempool()
            .map(|mp| mp.select_generate_txs(self.block_min_tx_fee_sat_kvb()))
            .unwrap_or_default()
    }

    fn prepare_mined_block(
        &self,
        script_pubkey: &ScriptBuf,
        txs: Vec<Transaction>,
        left: u32,
    ) -> Result<(Block, BlockHash), NetError> {
        let tip_h = self
            .tip_height()
            .ok_or(NetError::Protocol("generate: no tip"))?;
        let prev = self
            .tip_hash()
            .ok_or(NetError::Protocol("generate: no tip hash"))?;
        let mut time = self.generate_block_time(tip_h)?;
        // Unless a test put the clock far behind the tip, to see what happens then.
        let tip = self
            .tip_header()
            .filter(|tip| u64::from(tip.time) < self.clock.now_secs() + 1_000);
        if let Some(tip) = tip {
            time = rbitcoin_query::next_block_mintime(self.query.as_ref(), Height(tip_h))
                .map_err(NetError::from_confirm)?
                .max(self.spread(tip.time, left));
        }
        let block = self.mine_paying_block(
            prev,
            time,
            tip_h.saturating_add(1),
            script_pubkey.clone(),
            txs,
        )?;
        Ok((block, prev))
    }

    fn accept_mined_block(&self, block: Block, prev: BlockHash) -> Result<bool, NetError> {
        if self.tip_hash() != Some(prev) {
            return Ok(false);
        }
        match self.accept_block_inner(std::sync::Arc::new(block))? {
            AcceptOutcome::Accepted { .. } => Ok(true),
            other => Err(NetError::Consensus(format!(
                "generate did not extend tip: {other:?}"
            ))),
        }
    }

    async fn mine_and_accept_paying_async(
        self: &std::sync::Arc<Self>,
        script_pubkey: &ScriptBuf,
        txs: Vec<Transaction>,
        left: u32,
    ) -> Result<BlockHash, NetError> {
        for _attempt in 0..4 {
            let hub = std::sync::Arc::clone(self);
            let script_pubkey = script_pubkey.clone();
            let txs = txs.clone();
            let (block, prev) = crate::reactor::off_pool(move || {
                hub.prepare_mined_block(&script_pubkey, txs, left)
            })
            .await?;
            let hash = block.block_hash();
            let hub = std::sync::Arc::clone(self);
            let accepted = crate::tip_accept::run_on_tip_accept_async(move || {
                hub.accept_mined_block(block, prev)
            })
            .await?;
            if accepted {
                return Ok(hash);
            }
        }
        Err(NetError::Consensus(
            "generate lost the tip during proof-of-work".into(),
        ))
    }
}
