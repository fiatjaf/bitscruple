//! The real program against a fake scruple node: deposits, merge-mining, scruple's reorgs and
//! peg-outs go through the same code as with a real one.

use bitcoin::{Amount, ScriptBuf, Transaction, TxOut};
use rbitcoin_scruple::fake_node::FakeScrupleNode;
use rbitcoin_test::journey_node::JourneyNode;
use rbitcoin_test::jsonrpc::{jsonrpc, write_rpc_token};
use rbitcoin_test::listeners::published_listener_within;
use rbitcoin_test::mine::spend_anyone_can_spend;
use rbitcoin_test::{llvm_cov_wall, poll_until, TestDatadir};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SLOT: u8 = 1;
const COIN: u64 = 1_0000_0000;

struct Sidechain {
    dir: TestDatadir,
    rpc: SocketAddr,
    p2p: SocketAddr,
    process: JourneyNode,
    clock: AtomicU64,
}

impl Sidechain {
    async fn start(scruple: &FakeScrupleNode, connect: Option<SocketAddr>) -> Self {
        let dir = TestDatadir::new().unwrap();
        write_rpc_token(&dir.path());
        Self::start_in(dir, scruple, connect).await
    }

    async fn start_in(
        dir: TestDatadir,
        scruple: &FakeScrupleNode,
        connect: Option<SocketAddr>,
    ) -> Self {
        let conf = dir.path().join("node.conf");
        std::fs::write(&conf, "head_scale=tiny\n").unwrap();
        let _ = std::fs::remove_dir_all(dir.path().join("run"));
        // Cargo 1.99 keeps the hyphen in `CARGO_BIN_EXE_journey-node`.
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_journey-node"));
        cmd.arg("--datadir")
            .arg(dir.path())
            .arg("--conf")
            .arg(conf)
            .args(["--slot", &SLOT.to_string(), "--block-time", "1s"])
            .args(["--scruple-rpc", &scruple.rpc_addr, "--scruple-dir"])
            .arg(&scruple.data_dir)
            .args(["--listen", "127.0.0.1:0", "--rpc-listen", "127.0.0.1:0"]);
        if let Some(connect) = connect {
            cmd.args(["--connect", &connect.to_string()]);
        }
        let process = JourneyNode::spawn(cmd);
        let wait = llvm_cov_wall(60, 180);
        let rpc = published_listener_within(&dir.path(), "rpc", wait).await;
        let p2p = published_listener_within(&dir.path(), "p2p", wait).await;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
        Self {
            dir,
            rpc,
            p2p,
            process,
            clock: AtomicU64::new(now.as_secs()),
        }
    }

    async fn stop(self) -> TestDatadir {
        self.process.stop(self.rpc, llvm_cov_wall(30, 90)).await;
        self.dir
    }

    async fn call(&self, method: &str, params: Value) -> Value {
        let reply = jsonrpc(self.rpc, method, params).await;
        assert!(reply["error"].is_null(), "{method}: {reply}");
        reply["result"].clone()
    }

    async fn error(&self, method: &str, params: Value) -> String {
        let reply = jsonrpc(self.rpc, method, params).await;
        reply["error"]["message"]
            .as_str()
            .unwrap_or_else(|| panic!("{method} worked: {reply}"))
            .to_string()
    }

    async fn until(&self, what: &str, method: &str, done: impl Fn(&Value) -> bool) -> Value {
        poll_until(llvm_cov_wall(30, 90), Duration::from_millis(50), || async {
            let value = self.call(method, json!([])).await;
            if done(&value) {
                Ok(value)
            } else {
                Err(format!("{what}: {method} is {value}"))
            }
        })
        .await
    }

    /// Until it knows all of scruple's blocks.
    async fn follow(&self, scruple: &FakeScrupleNode) {
        let height = scruple.height();
        self.until("follow scruple", "getpeginfo", |info| {
            info["scruple_height"] == height && info["scruple_synced"] == true
        })
        .await;
    }

    /// Mines a block 10 seconds after the last one, so that they stay easy.
    async fn mine(&self, scruple: &FakeScrupleNode, address: &str) -> String {
        let now = self.clock.fetch_add(10, Ordering::Relaxed);
        self.call("setmocktime", json!([now])).await;
        let block = self.call("createauxblock", json!([address])).await;
        let params = json!([block["block_hash"], scruple.prove(&block)]);
        let answer = self.call("submitauxblock", params).await;
        assert!(answer.is_null(), "{answer}");
        block["hash"].as_str().unwrap().to_string()
    }

    async fn coinbase(&self, hash: &str) -> Transaction {
        let hex = self.call("getblock", json!([hash, 0])).await;
        let bytes = rbitcoin_primitives::hex_decode(hex.as_str().unwrap()).unwrap();
        let block: bitcoin::Block = bitcoin::consensus::deserialize(&bytes).unwrap();
        block.txdata[0].clone()
    }
}

/// Anybody can spend what is sent here.
fn anyone() -> (ScriptBuf, String) {
    let redeem = ScriptBuf::from_bytes(vec![0x51]);
    let script = redeem.to_p2sh();
    let address = bitcoin::Address::from_script(&script, bitcoin::Network::Bitcoin).unwrap();
    (script, address.to_string())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deposits_reorgs_and_pegouts_against_a_scruple_node() {
    let home = TestDatadir::new().unwrap();
    let scruple = FakeScrupleNode::start(&home.path());
    scruple.mine(3);
    let node = Sidechain::start(&scruple, None).await;
    let (script, address) = anyone();

    // Bitcoin's own way to mine can't work here.
    let rules = json!([{ "rules": ["segwit"] }]);
    let error = node.error("getblocktemplate", rules).await;
    assert!(error.contains("merge-mined"), "{error}");

    // A deposit on scruple is in the next block here, once it is buried there.
    let deposit = node.call("getdepositaddress", json!([address])).await;
    scruple.deposit(SLOT, deposit["dest"].as_str().unwrap(), 5 * COIN);
    node.follow(&scruple).await;
    let block = node.call("createauxblock", json!([address])).await;
    assert_eq!(block["deposits"], 0);
    let empty = node.mine(&scruple, &address).await;
    assert_eq!(node.coinbase(&empty).await.output.len(), 1, "too early");
    scruple.mine(2);
    node.follow(&scruple).await;
    // Pools may skip blocks that neither pay fees nor credit deposits.
    let block = node.call("createauxblock", json!([address])).await;
    assert_eq!(block["deposits"], 1);
    assert_eq!(block["coinbasevalue"], 0, "a deposit is no fee");
    let hash = node.mine(&scruple, &address).await;
    let coinbase = node.coinbase(&hash).await;
    let paid = TxOut {
        value: Amount::from_sat(5 * COIN),
        script_pubkey: script.clone(),
    };
    assert_eq!(coinbase.output[0], paid);

    // A proof counts only for its own block.
    let block = node.call("createauxblock", json!([address])).await;
    let mut other = block.clone();
    other["block_hash"] = json!("11".repeat(32));
    let params = json!([block["block_hash"], scruple.prove(&other)]);
    let error = node.error("submitauxblock", params).await;
    assert!(error.contains("aux proof"), "{error}");

    // Another node gets the blocks, their proofs, and then the new ones too. The first one has
    // restarted, so all it serves is from its disk.
    let node = Sidechain::start_in(node.stop().await, &scruple, None).await;
    let second = Sidechain::start(&scruple, Some(node.p2p)).await;
    let is_tip = |hash: &str| {
        let hash = json!(hash);
        move |tip: &Value| *tip == hash
    };
    second
        .until("catch up", "getbestblockhash", is_tip(&hash))
        .await;
    let proof = node.call("getauxproof", json!([hash])).await;
    assert_eq!(second.call("getauxproof", json!([hash])).await, proof);
    let next = node.mine(&scruple, &address).await;
    second
        .until("relay", "getbestblockhash", is_tip(&next))
        .await;

    // Scruple takes the deposit back, and with it goes every block from there on. When it changes
    // its mind once more, they are back.
    let old = scruple.reorg(3);
    for node in [&node, &second] {
        node.until("scruple's reorg", "getbestblockhash", is_tip(&empty))
            .await;
    }
    scruple.reorg_to(old);
    for node in [&node, &second] {
        node.until("scruple's reorg back", "getbestblockhash", is_tip(&next))
            .await;
    }
    second.stop().await;

    // Peg out, as soon as the deposit can be spent.
    for _ in 0..100 {
        node.mine(&scruple, &address).await;
    }
    let receiver = FakeScrupleNode::address(9);
    let pegout = node.call("getpegoutscript", json!([receiver])).await;
    let mut tx = spend_anyone_can_spend(coinbase.compute_txid(), 0, Amount::from_sat(COIN));
    tx.input[0].script_sig = ScriptBuf::from_bytes(vec![0x01, 0x51]);
    tx.output[0].script_pubkey = ScriptBuf::from_hex(pegout["script"].as_str().unwrap()).unwrap();
    tx.output.push(TxOut {
        value: Amount::from_sat(4 * COIN - 10_000),
        script_pubkey: script,
    });
    let hex = bitcoin::consensus::encode::serialize_hex(&tx);
    let params = json!([hex, 0, 2]);
    let txid = node.call("sendrawtransaction", params).await;
    assert_eq!(txid, tx.compute_txid().to_string());
    let hash = node.mine(&scruple, &address).await;
    let fees = node.coinbase(&hash).await.output[0].value;
    assert_eq!(fees, Amount::from_sat(10_000));

    let info = node.call("getpeginfo", json!([])).await;
    let receivers = json!([{ "receiver": receiver, "amount": COIN }]);
    assert_eq!(info["bundle"]["receivers"], receivers, "{info}");
    assert_eq!(info["pending"][0]["txid"], txid);
    scruple.pay(SLOT, &receivers);
    scruple.mine(2);
    node.follow(&scruple).await;
    node.mine(&scruple, &address).await;
    let info = node.call("getpeginfo", json!([])).await;
    assert_eq!(info["pending"], json!([]), "{info}");
    assert!(info["bundle"].is_null(), "{info}");
    node.stop().await;
}
