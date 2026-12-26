//! One-shot isolated SOCKS broadcast of locally submitted transactions.

use crate::codec::Wire;
use crate::error::NetError;
use crate::i2p_sam::{I2pSam, SAM_REPLY_TIMEOUT};
use crate::msg_decode::decode_framed_offload;
use crate::net_totals::NetTotals;
use crate::peer::{
    connect_and_handshake_timed, rand_nonce, HandshakePolicy, HANDSHAKE_TIMEOUT,
    PRIVATE_BROADCAST_USER_AGENT,
};
use crate::peers::PeerHub;
use crate::seeds::AddrMan;
use crate::socks::NetProxies;
use crate::tx_relay::{IsolatedLap, IsolatedTake, MempoolHub};
use crate::v2::{read_v2_frame, write_v2_msg, V2Reader, V2Writer};
use crate::{NetAddr, OnlyNet};
use bitcoin::p2p::message::NetworkMessage;
use bitcoin::p2p::message_blockdata::Inventory;
use bitcoin::{Transaction, Txid};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::task::JoinHandle;

pub const ISOLATED_BROADCAST_PEERS: usize = 2;

/// The book's rows that `proxies` reaches privately: onion, IPv4 and IPv6 only
/// through `--proxy`, I2P through `--i2p-sam`.
pub fn isolated_broadcast_rows(am: &AddrMan, proxies: &NetProxies) -> Vec<NetAddr> {
    let private = |a: &NetAddr| proxies.proxy_for(OnlyNet::of(*a)).is_some();
    am.order.iter().copied().filter(private).collect()
}

/// Core `PrivateBroadcast::PickNetwork` then `AddrMan::Select`, once per target:
/// draw a network uniformly among those with a row left in `rows`, then a row
/// uniformly within it. So one tx's targets say nothing about another's.
/// `draw(n)` is an index below `n`.
pub fn isolated_broadcast_targets(
    rows: &[NetAddr],
    max: usize,
    mut draw: impl FnMut(usize) -> usize,
) -> Vec<NetAddr> {
    let mut out: Vec<NetAddr> = Vec::with_capacity(max);
    for _ in 0..max {
        let left = || rows.iter().copied().filter(|a| !out.contains(a));
        let mut nets: Vec<(OnlyNet, usize)> = Vec::new();
        for a in left() {
            let net = OnlyNet::of(a);
            match nets.iter_mut().find(|(n, _)| *n == net) {
                Some((_, rows)) => *rows += 1,
                None => nets.push((net, 1)),
            }
        }
        if nets.is_empty() {
            break;
        }
        let (net, rows) = nets[draw(nets.len())];
        let pick = left().filter(|a| OnlyNet::of(*a) == net).nth(draw(rows));
        out.extend(pick);
    }
    out
}

/// Sends `tx` to `target` over an ephemeral connection.
pub async fn send_tx_isolated(
    proxies: &NetProxies,
    net_totals: &NetTotals,
    target: NetAddr,
    wire: &Wire,
    tx: Transaction,
) -> Result<(), NetError> {
    send_tx_isolated_timed(proxies, net_totals, target, wire, tx, HANDSHAKE_TIMEOUT).await
}

pub async fn send_tx_isolated_timed(
    proxies: &NetProxies,
    net_totals: &NetTotals,
    target: NetAddr,
    wire: &Wire,
    tx: Transaction,
    limit: Duration,
) -> Result<(), NetError> {
    send_tx_isolated_bounded(
        proxies,
        net_totals,
        target,
        wire,
        tx,
        limit,
        SAM_REPLY_TIMEOUT,
    )
    .await
}

pub async fn send_tx_isolated_bounded(
    proxies: &NetProxies,
    net_totals: &NetTotals,
    target: NetAddr,
    wire: &Wire,
    tx: Transaction,
    limit: Duration,
    sam_reply: Duration,
) -> Result<(), NetError> {
    let (stream, _session) = dial_isolated(proxies, target, limit, sam_reply).await?;
    let our = stream
        .local_addr()
        .unwrap_or_else(|_| SocketAddr::from(([127, 0, 0, 1], 0)));
    let their = target
        .socket_addr()
        .unwrap_or_else(|| SocketAddr::from(([0, 0, 0, 0], target.port())));
    let deadline = tokio::time::Instant::now() + limit;
    let (_ver, mut reader, mut writer, _wire, tcp_shutdown) = connect_and_handshake_timed(
        limit,
        stream,
        wire,
        our,
        their,
        0,
        false,
        PRIVATE_BROADCAST_USER_AGENT,
        HandshakePolicy::private_broadcast(),
        net_totals.open_socket(),
    )
    .await?;
    let handed_over =
        tokio::time::timeout_at(deadline, hand_over_tx(&mut reader, &mut writer, wire, tx)).await;
    let _ = tcp_shutdown.shutdown(std::net::Shutdown::Both);
    handed_over.map_err(|_| NetError::Timeout)?
}

/// A proxy or SAM bridge can accept and never answer. `limit` bounds the SOCKS
/// dial, unless the dialer's own floor is longer.
async fn dial_isolated(
    proxies: &NetProxies,
    target: NetAddr,
    limit: Duration,
    sam_reply: Duration,
) -> Result<(TcpStream, Option<I2pSam>), NetError> {
    match (target, proxies.i2p_sam) {
        (NetAddr::I2p { .. }, Some(sam)) => {
            let session = tokio::time::timeout(sam_reply, I2pSam::connect_transient(sam))
                .await
                .map_err(|_| NetError::Timeout)??;
            let stream =
                tokio::time::timeout(sam_reply, session.stream_connect(&target.host_str()))
                    .await
                    .map_err(|_| NetError::Timeout)??;
            Ok((stream, Some(session)))
        }
        _ => {
            let dial = proxies.dialer.connect_isolated_net(target);
            let stream = tokio::time::timeout(proxies.dialer.connect_timeout(target, limit), dial)
                .await
                .map_err(|_| NetError::Timeout)??;
            Ok((stream, None))
        }
    }
}

async fn hand_over_tx(
    reader: &mut V2Reader,
    writer: &mut V2Writer,
    wire: &Wire,
    tx: Transaction,
) -> Result<(), NetError> {
    let txid = tx.compute_txid();
    write_v2_msg(
        wire,
        writer,
        NetworkMessage::Inv(vec![Inventory::Transaction(txid)]),
    )
    .await?;
    loop {
        if let NetworkMessage::GetData(asked) = next_message(reader, wire).await? {
            if asked.iter().any(|inv| asks_for(inv, txid)) {
                break;
            }
        }
    }
    write_v2_msg(wire, writer, NetworkMessage::Tx(tx)).await?;
    let nonce = rand_nonce();
    write_v2_msg(wire, writer, NetworkMessage::Ping(nonce)).await?;
    while next_message(reader, wire).await? != NetworkMessage::Pong(nonce) {}
    Ok(())
}

/// What one pass of [`isolated_broadcast_known_tx`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IsolatedBroadcast {
    /// AddrMan had no onion, IP or I2P peer to dial.
    NoTargets,
    /// Each target was attempted, or the tx left the mempool between dials.
    Finished,
}

fn asks_for(inv: &Inventory, txid: bitcoin::Txid) -> bool {
    matches!(inv, Inventory::Transaction(t) | Inventory::WitnessTransaction(t) if *t == txid)
}

async fn next_message(reader: &mut V2Reader, wire: &Wire) -> Result<NetworkMessage, NetError> {
    let frame = read_v2_frame(reader, wire).await?;
    Ok(decode_framed_offload(frame).await?.into_payload())
}

/// Send `tx` one-shot to each target while `in_pool()` holds. A row that
/// `peers` bans or discourages is no target. `in_pool` is asked
/// before every dial: one send can take [`HANDSHAKE_TIMEOUT`] twice, and a tx that
/// left the mempool meanwhile must not reach the next peer.
pub async fn isolated_broadcast_known_tx(
    proxies: &NetProxies,
    peers: &PeerHub,
    addrman: &Mutex<AddrMan>,
    wire: &Wire,
    txid: bitcoin::Txid,
    tx: Transaction,
    in_pool: impl Fn() -> bool,
) -> IsolatedBroadcast {
    let mut rows = {
        let am = addrman.lock().unwrap_or_else(|e| e.into_inner());
        isolated_broadcast_rows(&am, proxies)
    };
    peers.retain_unrefused(&mut rows);
    let targets = isolated_broadcast_targets(&rows, ISOLATED_BROADCAST_PEERS, |n| {
        (crate::peer::rand_nonce() % n as u64) as usize
    });
    if targets.is_empty() {
        rbitcoin_log::warn!(
            "isolated broadcast {txid}: no AddrMan peer reachable through the proxy"
        );
        return IsolatedBroadcast::NoTargets;
    }
    for t in targets {
        if !in_pool() {
            rbitcoin_log::info!("isolated broadcast {txid}: left the mempool, not sent to {t}");
            return IsolatedBroadcast::Finished;
        }
        match send_tx_isolated(proxies, peers.net_totals(), t, wire, tx.clone()).await {
            Ok(()) => rbitcoin_log::info!("isolated broadcast {txid} to {t}: sent"),
            // A failed dial is this target's attempt. The next target, or the
            // next queued tx, runs immediately. There is no poll interval.
            Err(e) => rbitcoin_log::warn!("isolated broadcast {txid} to {t}: {e}"),
        }
    }
    IsolatedBroadcast::Finished
}

pub const ISOLATED_RESEND_SWEEP: Duration = Duration::from_secs(30);

// Backlog warn and its lap counter. Sends wait on the dial, not this counter.
fn note_isolated_backlog(mp: &MempoolHub, behind: usize, txid: Txid, warned: &mut bool) {
    // Each send can spend minutes per peer, so a queue this deep
    // waits minutes.
    const BACKLOG_WARN: usize = 32;
    if behind < BACKLOG_WARN {
        *warned = false;
        return;
    }
    mp.note_isolated_lap(IsolatedLap::Lagged);
    if !*warned {
        *warned = true;
        rbitcoin_log::warn!("isolated broadcast is behind: {behind} local txs wait after {txid}");
    }
}

pub fn spawn_isolated_broadcast_loop(
    mp: Arc<MempoolHub>,
    proxies: NetProxies,
    peers: Arc<PeerHub>,
    addrman: Arc<Mutex<AddrMan>>,
    wire: Wire,
    resend_sweep: Duration,
) -> JoinHandle<()> {
    if !mp.isolated_broadcast() {
        return tokio::spawn(async {});
    }
    tokio::spawn(async move {
        let mut warned = false;
        let mut sweep = tokio::time::interval(resend_sweep);
        sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            let (txid, behind) = tokio::select! {
                next = mp.next_isolated() => next,
                _ = sweep.tick() => {
                    mp.requeue_unreturned();
                    continue;
                }
            };
            note_isolated_backlog(&mp, behind, txid, &mut warned);
            // A real read: `try_read` cannot tell a held write from a tx that
            // left, and `take` already marked this txid taken. A failed try
            // is the lagged lap; the read then waits on the same guard.
            let hub = Arc::clone(&mp);
            let take = tokio::task::spawn_blocking(move || {
                let _g = crate::reactor::BlockingRegion::enter();
                hub.isolated_tx_to_send(&txid)
            })
            .await
            .expect("isolated broadcast get_tx join");
            let tx = match take {
                IsolatedTake::Send(tx) => tx,
                IsolatedTake::Gone => {
                    rbitcoin_log::debug!(
                        Txrelay,
                        "isolated broadcast {txid}: left the mempool before its turn"
                    );
                    mp.note_isolated_lap(IsolatedLap::SkippedUnknown);
                    continue;
                }
                IsolatedTake::InBlock => {
                    rbitcoin_log::debug!(
                        Txrelay,
                        "isolated broadcast {txid}: already in a block, not sent"
                    );
                    continue;
                }
            };
            // `unindex_txid` drops the local-origin entry on every removal,
            // and this check never waits on the mempool lock.
            let in_pool = || mp.is_local_origin(&txid);
            let outcome =
                isolated_broadcast_known_tx(&proxies, &peers, &addrman, &wire, txid, tx, in_pool)
                    .await;
            mp.isolated_sent(&txid);
            if outcome == IsolatedBroadcast::NoTargets {
                mp.note_isolated_lap(IsolatedLap::NoTargets);
            }
        }
    })
}
