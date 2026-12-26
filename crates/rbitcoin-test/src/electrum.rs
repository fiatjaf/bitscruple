//! Shared Electrum JSON-RPC line framing helpers for `rbitcoin-test` journeys.

use rbitcoin_electrum::{run_electrum, ElectrumConfig, ElectrumHandle, TipNotify};
use rbitcoin_net::MempoolHub;
use rbitcoin_query::Query;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::broadcast;

/// One JSON line, read a byte at a time so pipelined lines remain unread.
pub async fn read_json_line<R: AsyncRead + Unpin>(stream: &mut R, label: &str) -> Value {
    let mut line = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match stream.read_u8().await? {
                b'\n' => return Ok::<_, std::io::Error>(()),
                b => line.push(b),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("electrum {label}: read_line timed out"))
    .unwrap_or_else(|e| panic!("electrum {label}: io {e}"));
    serde_json::from_slice(&line).unwrap_or_else(|e| panic!("electrum {label}: {e}"))
}

/// Write one JSON-RPC 2.0 request line on `stream`.
pub async fn send_rpc(stream: &mut TcpStream, id: impl Into<Value>, method: &str, params: Value) {
    let req = json!({"jsonrpc":"2.0","id": id.into(), "method": method, "params": params});
    let mut line = serde_json::to_string(&req).unwrap();
    line.push('\n');
    stream.write_all(line.as_bytes()).await.unwrap();
}

/// Send one JSON-RPC 2.0 request on `stream` and read one JSON response line.
pub async fn electrum_rpc(
    stream: &mut TcpStream,
    id: impl Into<Value>,
    method: &str,
    params: Value,
) -> Value {
    send_rpc(stream, id, method, params).await;
    read_json_line(stream, &format!("rpc {method}")).await
}

/// Connect to `addr`, send one JSON-RPC 2.0 request, and return the response JSON.
/// Returns `Err` only when the TCP connect fails so polling callers can retry.
pub async fn try_electrum_rpc_once(
    addr: SocketAddr,
    method: &str,
    params: Value,
) -> std::io::Result<Value> {
    let mut stream = TcpStream::connect(addr).await?;
    Ok(electrum_rpc(&mut stream, 1, method, params).await)
}

/// Connect to `addr`, send one JSON-RPC 2.0 request, and return the response JSON.
pub async fn electrum_rpc_once(addr: SocketAddr, method: &str, params: Value) -> Value {
    try_electrum_rpc_once(addr, method, params)
        .await
        .expect("electrum connect")
}

/// Start an ephemeral Electrum listener for `q` and return a connected client stream.
pub async fn start_electrum(
    q: Arc<Query>,
    mp: Option<Arc<MempoolHub>>,
    configure: impl FnOnce(&mut ElectrumConfig),
) -> (ElectrumHandle, broadcast::Sender<TipNotify>, TcpStream) {
    let (tip_tx, _) = broadcast::channel(8);
    let mut cfg = ElectrumConfig::new(crate::listeners::any_port());
    configure(&mut cfg);
    let handle = run_electrum(cfg, q, tip_tx.clone(), mp)
        .await
        .expect("electrum listen");
    let stream = TcpStream::connect(handle.local_addr)
        .await
        .expect("electrum connect");
    (handle, tip_tx, stream)
}
