//! Drives `rbitcoin_rpc::http::serve_http1_connection` over an in-memory pipe
//! and records the requests its handler saw.

use axum::extract::Request;
use axum::Router;
use rbitcoin_rpc::http::serve_http1_connection;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// The clock is paused, so an idle connection ends here without waiting.
const IDLE: Duration = Duration::from_secs(30);
const BODY_WAIT: Duration = Duration::from_secs(10);
const PIPE: usize = 64 * 1024;
const BODY_MAX: usize = 1 << 20;
/// Three recipe bytes can become 2 KiB on the wire, sent a byte at a time.
/// This keeps one fuzz input far below the run timeout.
const RECIPE_REQUESTS: usize = 32;

/// One request as the handler saw it. `body` is `None` when the body broke or
/// never ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub method: String,
    pub target: String,
    pub body: Option<Vec<u8>>,
}

#[derive(Debug)]
pub struct Exchange {
    pub seen: Vec<Seen>,
    pub answer: Vec<u8>,
}

/// Cut `input` into writes of `cuts[i] + 1` bytes, repeating `cuts`. No cuts
/// is one write.
fn segments<'a>(mut input: &'a [u8], cuts: &[u8]) -> Vec<&'a [u8]> {
    let mut out = Vec::new();
    for cut in cuts.iter().cycle() {
        if input.is_empty() {
            break;
        }
        let (head, rest) = input.split_at(input.len().min(usize::from(*cut) + 1));
        out.push(head);
        input = rest;
    }
    if !input.is_empty() {
        out.push(input);
    }
    out
}

/// Send `input` on one connection, cut by `cuts`, and hold the connection open
/// until the server ends it.
pub fn exchange(input: &[u8], cuts: &[u8]) -> Exchange {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("runtime")
        .block_on(async {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let log = Arc::clone(&seen);
            let app = Router::new().fallback(move |req: Request| {
                let log = Arc::clone(&log);
                async move {
                    let (parts, body) = req.into_parts();
                    let body =
                        tokio::time::timeout(BODY_WAIT, axum::body::to_bytes(body, BODY_MAX)).await;
                    log.lock().expect("log").push(Seen {
                        method: parts.method.to_string(),
                        target: parts.uri.to_string(),
                        body: body.ok().and_then(Result::ok).map(|b| b.to_vec()),
                    });
                    "ok"
                }
            });
            let (server, client) = tokio::io::duplex(PIPE);
            let (mut rx, mut tx) = tokio::io::split(client);
            let served = serve_http1_connection(server, app, IDLE, IDLE, 1, None);
            let write = async {
                for segment in segments(input, cuts) {
                    if tx.write_all(segment).await.is_err() {
                        break;
                    }
                    // The server reads this segment before the next one lands.
                    tokio::task::yield_now().await;
                }
            };
            let read = async {
                let mut answer = Vec::new();
                let _ = rx.read_to_end(&mut answer).await;
                answer
            };
            let ((), (), answer) = tokio::join!(served, write, read);
            let seen = std::mem::take(&mut *seen.lock().expect("log"));
            Exchange { seen, answer }
        })
}

/// How the bytes were split across reads must not change which requests the
/// handler sees. Returns the exchange for the unsplit input.
pub fn check_split(input: &[u8], cuts: &[u8]) -> Exchange {
    let whole = exchange(input, &[]);
    let split = exchange(input, cuts);
    assert_eq!(
        whole.seen,
        split.seen,
        "cuts {cuts:?} changed the requests in {:?}",
        String::from_utf8_lossy(input)
    );
    whole
}

/// Turn `recipe` into well-formed pipelined requests: three bytes each choose
/// the framing, the body length, and the chunk size. A body holds bytes that
/// look like another request. Requests past
/// [`RECIPE_REQUESTS`] are ignored.
fn well_formed(recipe: &[u8]) -> (Vec<Seen>, Vec<u8>) {
    const FILL: &[u8] = b"\r\n0\r\n\r\nGET /smuggled HTTP/1.1\r\n\r\n";
    let mut sent = Vec::new();
    let mut wire = Vec::new();
    for (i, r) in recipe
        .as_chunks::<3>()
        .0
        .iter()
        .take(RECIPE_REQUESTS)
        .enumerate()
    {
        let body: Vec<u8> = FILL.iter().copied().cycle().take(r[1].into()).collect();
        let target = format!("/{i}");
        let (method, body) = match r[0] % 3 {
            0 => {
                wire.extend(format!("GET {target} HTTP/1.1\r\nHost: x\r\n\r\n").bytes());
                ("GET", Vec::new())
            }
            1 => {
                let len = body.len();
                wire.extend(
                    format!("POST {target} HTTP/1.1\r\ncontent-length: {len}\r\n\r\n").bytes(),
                );
                wire.extend(&body);
                ("POST", body)
            }
            _ => {
                wire.extend(
                    format!("POST {target} HTTP/1.1\r\nTransfer-Encoding: Chunked\r\n\r\n").bytes(),
                );
                let ext = if r[0] & 0x40 != 0 { ";a=b" } else { "" };
                for chunk in body.chunks(usize::from(r[2]) + 1) {
                    wire.extend(format!("{:X}{ext}\r\n", chunk.len()).bytes());
                    wire.extend(chunk);
                    wire.extend(b"\r\n");
                }
                let trailer = if r[0] & 0x80 != 0 { "T: v\r\n" } else { "" };
                wire.extend(format!("0\r\n{trailer}\r\n").bytes());
                ("POST", body)
            }
        };
        sent.push(Seen {
            method: method.into(),
            target,
            body: Some(body),
        });
    }
    (sent, wire)
}

/// Well-formed pipelined requests reach the handler exactly as sent.
pub fn check_well_formed(recipe: &[u8], cuts: &[u8]) -> Exchange {
    let (sent, wire) = well_formed(recipe);
    let got = exchange(&wire, cuts);
    assert_eq!(sent, got.seen, "recipe {recipe:?} cuts {cuts:?}");
    got
}

/// One fuzz input: the first byte picks the check, the next two the cuts.
pub fn run_input(data: &[u8]) {
    let [mode, a, b, rest @ ..] = data else {
        return;
    };
    if mode % 2 == 0 {
        check_split(rest, &[*a, *b]);
    } else {
        check_well_formed(rest, &[*a, *b]);
    }
}
