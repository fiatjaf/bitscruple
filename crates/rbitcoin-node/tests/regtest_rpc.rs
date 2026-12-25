use rbitcoin_net::ChainHub;
use rbitcoin_query::Query;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// One block through the HTTP `generate*` mine.
fn generate_one(hub: &Arc<ChainHub>) -> Vec<bitcoin::BlockHash> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(hub.generate_to_script_for_rpc_async(
            1,
            rbitcoin_consensus::testutil::op_true_script(),
            vec![],
            true,
        ))
        .unwrap()
}

#[test]
fn regtest_generate_one() {
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("rbitcoin-node-gen-{n}"));
    std::fs::create_dir_all(&dir).unwrap();
    let hub = Arc::new(rbitcoin_net::testutil::regtest_hub(
        Query::open_or_create_tiny(dir.join("store")).unwrap(),
    ));
    let hashes = generate_one(&hub);
    assert_eq!(hashes.len(), 1);
    assert_eq!(hub.tip_height(), Some(1));
    let _ = std::fs::remove_dir_all(&dir);
}
