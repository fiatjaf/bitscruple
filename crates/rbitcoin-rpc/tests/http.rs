//! HTTP/1 framing on the connection code RPC, Esplora, and health share.

mod http_wire;

use http_wire::{check_split, check_well_formed, run_input};

/// Status codes in the order the connection answered them.
fn statuses(answer: &[u8]) -> Vec<u16> {
    String::from_utf8_lossy(answer)
        .split("HTTP/1.")
        .skip(1)
        .map(|r| r[2..5].parse().expect("status"))
        .collect()
}

/// A request, the body the handler saw (`None`: refused, `Some(None)`: broken),
/// and the statuses on the connection.
type Row = (String, Option<Option<&'static str>>, &'static [u16]);

/// A proxy reuses one connection for many clients. If it and this server
/// disagree about where a request ends, one client's body becomes another
/// client's request. Each row sends a request and then `GET /next`. The
/// lenient rows pin where this server ends a request that stricter parsers
/// refuse. The conflicting and malformed rows must not reach `/next`.
/// Every row runs once in a single write and once a byte at a time.
#[test]
fn malformed_framing_ends_the_connection() {
    const CHUNKED: &str = "Transfer-Encoding: chunked\r\n";
    const CHUNKED_A: &str = "1\r\na\r\n0\r\n\r\n";
    let post = |headers: &str, body: &str| format!("POST / HTTP/1.1\r\n{headers}\r\n{body}");
    let get = |headers: &str| format!("GET / HTTP/1.1\r\n{headers}\r\n");
    let served = |body: &'static str| Some(Some(body));
    let broken = Some(None);
    let refused = None;

    let rows: Vec<Row> = vec![
        // One reading: `/next` is served.
        (get("Host: x\r\n"), served(""), &[200, 200]),
        ("HEAD / HTTP/1.1\r\n\r\n".into(), served(""), &[200, 200]),
        (
            "\r\n\r\nGET / HTTP/1.1\r\n\r\n".into(),
            served(""),
            &[200, 200],
        ),
        (
            post("Content-Length: 1\r\nContent-Length: 1\r\n", "a"),
            served("a"),
            &[200, 200],
        ),
        (
            post(CHUNKED, "1;x=y\r\na\r\n0\r\nT: v\r\n\r\n"),
            served("a"),
            &[200, 200],
        ),
        (
            post("Expect: 100-continue\r\nContent-Length: 1\r\n", "a"),
            served("a"),
            &[100, 200, 200],
        ),
        (
            "GET / HTTP/1.0\r\nConnection: keep-alive\r\n\r\n".into(),
            served(""),
            &[200, 200],
        ),
        // Lenient: accepted here, refused by stricter parsers. In the
        // transfer-coding rows chunked is the framing, and the handler sees the
        // chunk data with no other coding undone.
        (
            post("Transfer-Encoding: gzip, chunked\r\n", CHUNKED_A),
            served("a"),
            &[200, 200],
        ),
        (
            post(
                &format!("Transfer-Encoding: identity\r\n{CHUNKED}"),
                CHUNKED_A,
            ),
            served("a"),
            &[200, 200],
        ),
        (
            post(&format!("{CHUNKED}{CHUNKED}"), CHUNKED_A),
            served("a"),
            &[200, 200],
        ),
        (
            "POST / HTTP/1.1\nContent-Length: 1\n\na".into(),
            served("a"),
            &[200, 200],
        ),
        // The client asked for one answer.
        (get("Connection: close\r\n"), served(""), &[200]),
        ("GET / HTTP/1.0\r\n\r\n".into(), served(""), &[200]),
        // Both lengths: chunked wins and the connection closes.
        (
            post(&format!("Content-Length: 4\r\n{CHUNKED}"), "0\r\n\r\n"),
            served(""),
            &[200],
        ),
        (
            post(&format!("{CHUNKED}Content-Length: 4\r\n"), "0\r\n\r\n"),
            served(""),
            &[200],
        ),
        // A length that is not one plain number.
        (
            post("Content-Length: 1\r\nContent-Length: 2\r\n", "aa"),
            refused,
            &[400],
        ),
        (post("Content-Length: 1, 1\r\n", "a"), refused, &[400]),
        (post("Content-Length: +1\r\n", "a"), refused, &[400]),
        (post("Content-Length: -1\r\n", "a"), refused, &[400]),
        (post("Content-Length: \r\n", ""), refused, &[400]),
        (
            post("Content-Length: 18446744073709551616\r\n", "a"),
            refused,
            &[400],
        ),
        // A transfer coding that does not end in chunked.
        (
            post("Transfer-Encoding: chunked, gzip\r\n", "0\r\n\r\n"),
            refused,
            &[400],
        ),
        (
            post("Transfer-Encoding: xchunked\r\n", "0\r\n\r\n"),
            refused,
            &[400],
        ),
        (
            post("Transfer-Encoding: \x0bchunked\r\n", "0\r\n\r\n"),
            refused,
            &[400],
        ),
        (
            post(
                &format!("{CHUNKED}Transfer-Encoding: identity\r\n"),
                "0\r\n\r\n",
            ),
            refused,
            &[400],
        ),
        (
            format!("POST / HTTP/1.0\r\n{CHUNKED}\r\n0\r\n\r\n"),
            refused,
            &[400],
        ),
        // Header lines two parsers split differently.
        (
            post("Transfer-Encoding : chunked\r\n", "0\r\n\r\n"),
            refused,
            &[400],
        ),
        (get("a: b\r\n c\r\n"), refused, &[400]),
        (get("a: b\0c\r\n"), refused, &[400]),
        (get("a: b\rc\r\n"), refused, &[400]),
        (get(&"a: b\r\n".repeat(101)), refused, &[431]),
        // A broken body reaches the handler as an error, then the connection closes.
        (post(CHUNKED, "0x1\r\na\r\n0\r\n\r\n"), broken, &[200]),
        (
            post(CHUNKED, "10000000000000001\r\na\r\n0\r\n\r\n"),
            broken,
            &[200],
        ),
        (post(CHUNKED, "1\r\nab\r\n0\r\n\r\n"), broken, &[200]),
        (post(CHUNKED, "1\na\r\n0\r\n\r\n"), broken, &[200]),
        (post(CHUNKED, "1;x\ny\r\na\r\n0\r\n\r\n"), broken, &[200]),
    ];
    for (request, first, codes) in rows {
        let input = format!("{request}GET /next HTTP/1.1\r\nHost: x\r\n\r\n");
        let got = check_split(input.as_bytes(), &[0]);
        assert_eq!(statuses(&got.answer), codes, "{request:?}");
        let next = codes.iter().filter(|c| **c == 200).count() == 2;
        let mut targets = Vec::new();
        if first.is_some() {
            targets.push("/");
        }
        if next {
            targets.push("/next");
        }
        let seen: Vec<&str> = got.seen.iter().map(|s| s.target.as_str()).collect();
        assert_eq!(seen, targets, "{request:?}");
        if let Some(body) = first {
            assert_eq!(
                got.seen[0].body.as_deref(),
                body.map(str::as_bytes),
                "{request:?}"
            );
        }
    }
}

/// Pipelined requests with every framing, whose bodies hold another request's
/// bytes, reach the handler as sent for several read boundaries. The raw arm
/// takes bytes that are not HTTP.
#[test]
fn pipelined_requests_reach_the_handler_as_sent() {
    let recipe = [
        0, 0, 0, 1, 200, 0, 2, 200, 6, 0x42, 70, 0, 0x81, 0, 0, 0xc2, 40, 255,
    ];
    for cuts in [&[][..], &[0], &[1, 4], &[30], &[255, 2]] {
        let got = check_well_formed(&recipe, cuts);
        assert_eq!(statuses(&got.answer), [200; 6]);
    }
    let raw = check_split(b"\x16\x03\x01\x02\x00\x01\r\n\r\n", &[0]);
    assert!(raw.seen.is_empty());
    assert_eq!(statuses(&raw.answer), [400]);
    run_input(&[&[1, 3, 0][..], &recipe].concat());
    run_input(b"\0\0\0GET / HTTP/1.1\r\n\r\n");
}
