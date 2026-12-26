//! The reply to a peer's BIP35 `mempool` request.

use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use bitcoin::p2p::message::{NetworkMessage, RawNetworkMessage};
use bitcoin::p2p::message_blockdata::Inventory;
use bitcoin::{ScriptBuf, Transaction, Txid, Wtxid};
use rbitcoin_consensus::testutil::{tx_in_rbf, tx_out, tx_v2};
use rbitcoin_net::chain::ChainHub;
use rbitcoin_net::peer::{handle_decoded_peer_msg, on_heartbeat, PeerFollowState};
use rbitcoin_net::peers::{LivePeer, PeerConnType, PeerHub, PEER_SEND_BUDGET};
use rbitcoin_net::send_queue::{PeerOutRx, PeerOutTx};
use rbitcoin_net::tx_relay::MempoolHub;
use rbitcoin_net::TxOrigin;

use crate::Admit;

const COINBASE: u64 = 50_0000_0000;

fn spend(prev: Txid, value: u64) -> Transaction {
    tx_v2(
        vec![tx_in_rbf(prev, 0)],
        vec![tx_out(value, ScriptBuf::from_bytes(vec![0x51]))],
    )
}

fn coinbase_txid(hub: &ChainHub, height: u32) -> Txid {
    hub.query
        .reconstruct_block_at_height(rbitcoin_primitives::Height(height))
        .unwrap()
        .txdata[0]
        .compute_txid()
}

/// A mature regtest chain out of initial block download, with an empty pool
/// whose relay is still off.
fn fill_chain(hub: &ChainHub, dir: &std::path::Path) -> Arc<MempoolHub> {
    hub.ensure_genesis().unwrap();
    hub.confirm_empty_regtest(106).unwrap();
    open_pool(hub, dir)
}

/// An empty pool on `hub`'s chain, with the clock right after its tip.
fn open_pool(hub: &ChainHub, dir: &std::path::Path) -> Arc<MempoolHub> {
    let now = i64::from(hub.tip_header().unwrap().time) + 1;
    hub.clock.set_mock(now);
    let mp = MempoolHub::open(dir.join("mp"), Arc::clone(&hub.query)).unwrap();
    mp.note_mock_now(now as u64);
    assert!(hub.attach_mempool(Arc::clone(&mp)).is_ok());
    mp
}

struct Asker {
    _hub: Arc<PeerHub>,
    peer: Arc<LivePeer>,
    out: PeerOutTx,
    rx: PeerOutRx,
    follow: PeerFollowState,
}

impl Asker {
    fn new(chain: &ChainHub, permission: Option<&str>, conn: PeerConnType) -> Self {
        let hub = PeerHub::new();
        if let Some(name) = permission {
            let mut t = rbitcoin_net::NetPermTable::default();
            t.whitelist
                .push(rbitcoin_net::parse_whitelist(&format!("{name}@127.0.0.1")).unwrap());
            hub.set_net_perms(t);
        }
        let addr = SocketAddr::from(([127, 0, 0, 1], 9));
        let none = bitcoin::p2p::ServiceFlags::NONE;
        let ver = bitcoin::p2p::message_network::VersionMessage {
            version: 70016,
            services: bitcoin::p2p::ServiceFlags::NETWORK | bitcoin::p2p::ServiceFlags::WITNESS,
            timestamp: 0,
            receiver: bitcoin::p2p::address::Address::new(&addr, none),
            sender: bitcoin::p2p::address::Address::new(&addr, none),
            nonce: 9,
            user_agent: "/rbitcoin:test/".into(),
            start_height: 0,
            relay: true,
        };
        let peer = hub.register(addr, addr, &ver, conn == PeerConnType::Inbound, conn);
        peer.set_wtxid_relay();
        if let Some(mp) = chain.mempool() {
            peer.set_inv_gen_floor(mp.next_accept_gen());
        }
        let (out, rx) = peer.open_out();
        Self {
            _hub: hub,
            peer,
            out,
            rx,
            follow: PeerFollowState::new(),
        }
    }

    async fn send(&mut self, chain: &ChainHub, msg: NetworkMessage) {
        let raw = RawNetworkMessage::new(rbitcoin_net::codec::Wire::fake().magic, msg);
        handle_decoded_peer_msg(raw, chain, &self.out, &mut self.follow, Some(&self.peer))
            .await
            .unwrap();
    }

    async fn heartbeat(&mut self, chain: &ChainHub) -> Vec<NetworkMessage> {
        on_heartbeat(
            chain,
            &self.out,
            &mut self.follow,
            Some(&self.peer),
            &mut None,
            &mut None,
            &mut None,
            false,
            false,
        )
        .await
        .unwrap();
        self.sent()
    }

    fn sent(&mut self) -> Vec<NetworkMessage> {
        let mut out = Vec::new();
        while let Ok(m) = self.rx.try_recv() {
            out.push(m.expect_msg());
        }
        out
    }

    fn told_to_stop(&self) -> bool {
        self.peer.stop.load(Ordering::SeqCst)
    }
}

fn announced(msgs: &[NetworkMessage]) -> Vec<Wtxid> {
    msgs.iter()
        .filter_map(|m| match m {
            NetworkMessage::Inv(v) => Some(v),
            _ => None,
        })
        .flatten()
        .map(|i| match i {
            Inventory::WTx(w) => *w,
            other => panic!("expected MSG_WTX, got {other:?}"),
        })
        .collect()
}

/// One chain and pool for the reply's whole contract. The steps run in order.
#[tokio::test]
async fn mempool_reply_journey() {
    let (dir, hub) = rbitcoin_net::chain::tiny_regtest_hub_labeled("mempool-reply");
    let mp = fill_chain(&hub, dir.path());
    let cheap = spend(coinbase_txid(&hub, 1), COINBASE - 2_000);
    mp.admit(&cheap).unwrap();
    waits_for_the_pool_purge_and_for_send_room(&hub, &mp, &cheap).await;
    refuses_a_peer_without_the_permission(&hub).await;
    sends_the_pool_best_chunk_first_and_serves_it(&hub, &mp, &cheap).await;
    hides_an_isolated_tx_that_leaves_during_the_reply(&hub, &mp).await;
    hides_an_isolated_tx_that_leaves_during_a_getdata(&hub, &mp).await;
}

async fn waits_for_the_pool_purge_and_for_send_room(
    hub: &ChainHub,
    mp: &MempoolHub,
    tx: &Transaction,
) {
    let mut p = Asker::new(hub, Some("mempool"), PeerConnType::Inbound);
    p.out
        .send(NetworkMessage::Alert(vec![0; PEER_SEND_BUDGET + 1]))
        .unwrap();
    p.send(hub, NetworkMessage::MemPool).await;
    let _ = p.sent();
    let msgs = p.heartbeat(hub).await;
    assert_eq!(announced(&msgs), Vec::<Wtxid>::new(), "pool not purged yet");

    mp.set_relay_enabled(true);
    p.out
        .send(NetworkMessage::Alert(vec![0; PEER_SEND_BUDGET + 1]))
        .unwrap();
    let msgs = p.heartbeat(hub).await;
    assert_eq!(announced(&msgs), Vec::<Wtxid>::new(), "writer over budget");
    let msgs = p.heartbeat(hub).await;
    assert_eq!(announced(&msgs), vec![tx.compute_wtxid()]);
}

async fn refuses_a_peer_without_the_permission(hub: &ChainHub) {
    for (permission, stops) in [(None, true), (Some("relay"), true), (Some("noban"), false)] {
        let mut p = Asker::new(hub, permission, PeerConnType::Inbound);
        p.send(hub, NetworkMessage::MemPool).await;
        assert_eq!(p.told_to_stop(), stops, "{permission:?}");
        let msgs = p.heartbeat(hub).await;
        assert_eq!(announced(&msgs), Vec::<Wtxid>::new(), "{permission:?}");
    }
    let mut p = Asker::new(hub, Some("mempool,out"), PeerConnType::BlockRelay);
    p.send(hub, NetworkMessage::MemPool).await;
    assert!(p.told_to_stop(), "no grant reaches an automatic peer");
    let msgs = p.heartbeat(hub).await;
    assert_eq!(announced(&msgs), Vec::<Wtxid>::new(), "block-relay-only");
}

/// Three single txs, a parent whose child pays for both, a tx below the
/// peer's `feefilter`, and a local tx in isolated broadcast.
async fn sends_the_pool_best_chunk_first_and_serves_it(
    hub: &ChainHub,
    mp: &Arc<MempoolHub>,
    cheap: &Transaction,
) {
    let parent = spend(coinbase_txid(hub, 2), COINBASE - 1_000);
    let child = spend(parent.compute_txid(), COINBASE - 1_000 - 50_000);
    let below = spend(coinbase_txid(hub, 3), COINBASE - 100);
    let own = spend(coinbase_txid(hub, 4), COINBASE - 90_000);
    let mid = spend(coinbase_txid(hub, 5), COINBASE - 4_000);
    let high = spend(coinbase_txid(hub, 6), COINBASE - 80_000);
    for tx in [&mid, &parent, &child, &below, &high] {
        mp.admit(tx).unwrap();
    }
    mp.set_isolated_broadcast(true);
    mp.admit_from(&own, TxOrigin::Local).unwrap();
    assert!(mp.skip_standing_inv(&own.compute_txid()));

    let mut p = Asker::new(hub, Some("mempool"), PeerConnType::Inbound);
    p.peer.note_minfeefilter_sat_kvb(5_000);
    let msgs = p.heartbeat(hub).await;
    assert_eq!(announced(&msgs), Vec::<Wtxid>::new(), "not asked yet");

    p.send(hub, NetworkMessage::MemPool).await;
    let msgs = p.heartbeat(hub).await;
    let listed = [&high, &parent, &child, &mid, cheap];
    let wtxids = listed.map(|tx| tx.compute_wtxid());
    assert_eq!(announced(&msgs), wtxids);
    assert!(!p.told_to_stop());
    let msgs = p.heartbeat(hub).await;
    assert_eq!(announced(&msgs), Vec::<Wtxid>::new(), "one reply a request");

    // The announced set keeps 50,000 hashes. A larger pool is served by the
    // session's INV sequence, so that covers every listed tx.
    let last_inv = p.peer.last_inv_sequence();
    assert!(wtxids.iter().all(|w| mp.is_relay_servable(w, last_inv)));

    let want = wtxids.map(Inventory::WTx).to_vec();
    p.send(hub, NetworkMessage::GetData(want)).await;
    let served: Vec<Txid> = p
        .sent()
        .into_iter()
        .map(|m| match m {
            NetworkMessage::Tx(tx) => tx.compute_txid(),
            other => panic!("expected tx, got {other:?}"),
        })
        .collect();
    assert_eq!(served, listed.map(|tx| tx.compute_txid()));

    // The sequence is past the tx in isolated broadcast. A peer that knows
    // its hash still does not get it.
    let own = vec![
        Inventory::WTx(own.compute_wtxid()),
        Inventory::WitnessTransaction(own.compute_txid()),
    ];
    p.send(hub, NetworkMessage::GetData(own.clone())).await;
    match p.sent().as_slice() {
        [NetworkMessage::NotFound(items)] => assert_eq!(items, &own),
        other => panic!("expected notfound, got {other:?}"),
    }
}

/// A local tx in isolated broadcast leaves the pool while the reply is built.
/// Its hash stays private.
async fn hides_an_isolated_tx_that_leaves_during_the_reply(hub: &ChainHub, mp: &Arc<MempoolHub>) {
    assert!(mp.isolated_broadcast());
    let own = spend(coinbase_txid(hub, 7), COINBASE - 90_000);
    let id = own.compute_txid();
    mp.admit_from(&own, TxOrigin::Local).unwrap();
    let mut p = Asker::new(hub, Some("mempool"), PeerConnType::Inbound);
    p.send(hub, NetworkMessage::MemPool).await;
    let pool = Arc::clone(mp);
    mp.set_between_relay_reads(move || {
        pool.remove_for_block(&[id]);
    });
    let sent = announced(&p.heartbeat(hub).await);
    assert!(!mp.contains(&id), "the removal ran during the reply");
    assert_eq!(sent.len(), 6, "the rest of the pool");
    assert!(!sent.contains(&own.compute_wtxid()));
}

/// The peer knows the hash of a local tx in isolated broadcast, and its INV
/// sequence is past it. The tx leaves the pool while the `getdata` is answered.
async fn hides_an_isolated_tx_that_leaves_during_a_getdata(hub: &ChainHub, mp: &Arc<MempoolHub>) {
    let own = spend(coinbase_txid(hub, 7), COINBASE - 91_000);
    let id = own.compute_txid();
    mp.admit_from(&own, TxOrigin::Local).unwrap();
    let mut p = Asker::new(hub, Some("mempool"), PeerConnType::Inbound);
    p.peer.note_tx_inv_seq_at_least(u64::MAX);
    let pool = Arc::clone(mp);
    mp.set_between_relay_reads(move || {
        pool.remove_for_block(&[id]);
    });
    let own = Inventory::WTx(own.compute_wtxid());
    p.send(hub, NetworkMessage::GetData(vec![own])).await;
    match p.sent().as_slice() {
        [NetworkMessage::NotFound(items)] => assert_eq!(items, &[own]),
        other => panic!("expected notfound, got {other:?}"),
    }
    assert!(!mp.contains(&id), "the removal ran during the getdata");
}

/// A node on its own copy of the process's mature chain, with an empty pool.
async fn start_node() -> (
    rbitcoin_query::testutil::TempDir,
    rbitcoin_net::P2PNode,
    Arc<MempoolHub>,
) {
    let (dir, q, _) = crate::tx_relay::copy_maturity_pad(3);
    let q = Arc::into_inner(q).expect("the copy has one owner");
    let node = rbitcoin_net::P2PNode::start(
        "127.0.0.1:0".parse().unwrap(),
        q,
        rbitcoin_consensus::ChainParams::fake(),
        rbitcoin_consensus::Milestone::NONE,
        rbitcoin_net::REDIAL_INTERVAL_TEST,
    )
    .await
    .expect("listen");
    let mp = open_pool(&node.hub, dir.path());
    (dir, node, mp)
}

/// Two rbitcoin nodes: one restarts with an empty pool and fetches what its
/// `--connect` peer holds, over the real session.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_node_fills_its_pool_from_another_rbitcoin() {
    let (_server_dir, server, have) = start_node().await;
    let (_client_dir, client, want) = start_node().await;
    have.set_relay_enabled(true);
    let parent = spend(coinbase_txid(&server.hub, 1), COINBASE - 1_000);
    let child = spend(parent.compute_txid(), COINBASE - 3_000);
    let other = spend(coinbase_txid(&server.hub, 2), COINBASE - 2_000);
    for tx in [&parent, &child, &other] {
        have.admit(tx).unwrap();
    }
    let mut t = rbitcoin_net::NetPermTable::default();
    t.whitelist
        .push(rbitcoin_net::parse_whitelist("mempool@127.0.0.1").unwrap());
    server.peers.set_net_perms(t);

    want.set_relay_enabled(true);
    client.hub.set_peer_mempool_sync(true);
    let port = server.local_addr.port();
    client
        .peers
        .set_connect_hosts(vec![format!("127.0.0.1:{port}")], port);

    let deadline = Instant::now() + Duration::from_secs(30);
    let missing = || {
        [&parent, &child, &other]
            .into_iter()
            .filter(|tx| !want.try_contains(&tx.compute_txid()))
            .count()
    };
    while missing() > 0 {
        assert!(Instant::now() < deadline, "{} txs missing", missing());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
