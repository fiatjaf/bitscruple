rbitcoin_store::skip_flushes_before_main!();

mod asmap_journey;
mod consensus_rules;
mod core_analogs;
mod cross_surface;
mod electrum_protocol;
mod end_of_ibd;
mod integration_multinode;
mod outbound_refill_journey;
mod scenarios;
mod sidechain_journey;
mod trust_peer_waiver_journey;

/// Admit as an unattributed relay through
/// [`rbitcoin_net::MempoolHub::accept_tx_from_async`].
pub(crate) trait Admit {
    fn admit(
        &self,
        tx: &bitcoin::Transaction,
    ) -> Result<rbitcoin_net::AcceptResult, rbitcoin_net::AcceptError>;
}

impl Admit for std::sync::Arc<rbitcoin_net::MempoolHub> {
    fn admit(
        &self,
        tx: &bitcoin::Transaction,
    ) -> Result<rbitcoin_net::AcceptResult, rbitcoin_net::AcceptError> {
        let hub = std::sync::Arc::clone(self);
        let tx = tx.clone();
        let run = move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("admit runtime")
                .block_on(hub.accept_tx_from_async(tx, rbitcoin_net::TxOrigin::Relay(None)))
        };
        if tokio::runtime::Handle::try_current().is_ok() {
            std::thread::spawn(run).join().expect("admit thread")
        } else {
            run()
        }
    }
}

/// Mine through [`rbitcoin_net::chain::ChainHub::generate_to_script_for_rpc_async`],
/// the path RPC `generate*` ships. The task runs on a suite runtime and the
/// caller blocks until it returns, so a plain test thread can call it.
pub(crate) trait Mine {
    fn mine(
        &self,
        nblocks: u32,
        script_pubkey: bitcoin::ScriptBuf,
        txs: Vec<bitcoin::Transaction>,
    ) -> Result<Vec<bitcoin::BlockHash>, rbitcoin_net::error::NetError>;
}

impl Mine for std::sync::Arc<rbitcoin_net::chain::ChainHub> {
    fn mine(
        &self,
        nblocks: u32,
        script_pubkey: bitcoin::ScriptBuf,
        txs: Vec<bitcoin::Transaction>,
    ) -> Result<Vec<bitcoin::BlockHash>, rbitcoin_net::error::NetError> {
        static RT: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
        let rt = RT.get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("mine runtime")
        });
        let hub = std::sync::Arc::clone(self);
        let (tx, rx) = std::sync::mpsc::channel();
        rt.spawn(async move {
            let mined = hub
                .generate_to_script_for_rpc_async(nblocks, script_pubkey, txs, false)
                .await;
            // Release the clone before the caller wakes, so it can unwrap.
            drop(hub);
            let _ = tx.send(mined);
        });
        rx.recv().expect("mine task")
    }
}
