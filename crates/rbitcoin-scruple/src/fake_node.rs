//! A scruple node that does what a test tells it, on scruple's devnet.
//!
//! It answers the RPC calls that this crate makes, from a chain that the test extends and reorgs.
//! The merge-mining proofs are real, just easy.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use scruple::crypto::{blake3_domain, format_address_bech32m, merkle_root};
use scruple::mergemine::{aux_leaf, aux_root, commitment_address, AuxProof};
use scruple::params::{Network, NetworkParams};
use scruple::pow::{genesis_randomx_seed, hash_meets_target, SharedVerifier};
use scruple::types::{Block, BlockHeader, Output, Transaction};
use serde_json::{json, Value};

use crate::pegout::scruple_hex;

/// A scruple block, as far as sidechains care.
#[derive(Clone)]
struct MainBlock {
    hash: [u8; 32],
    /// What `drivechain_block` says happened in it.
    events: Vec<Value>,
}

#[derive(Default)]
struct Chain {
    blocks: Vec<MainBlock>,
    /// Makes every block different.
    mined: u64,
}

pub struct FakeScrupleNode {
    /// `host:port` of its RPC server.
    pub rpc_addr: String,
    /// Has the RPC cookie.
    pub data_dir: PathBuf,
    chain: Arc<Mutex<Chain>>,
    stopped: Arc<AtomicBool>,
    verifier: SharedVerifier,
}

fn lock(chain: &Mutex<Chain>) -> MutexGuard<'_, Chain> {
    chain.lock().unwrap_or_else(|e| e.into_inner())
}

/// A scruple coinbase and block that commit to `hash`, with work for `bits`.
pub fn mine_proof(
    verifier: &SharedVerifier,
    chain_id: &[u8; 32],
    hash: [u8; 32],
    bits: u32,
) -> Vec<u8> {
    let seed = genesis_randomx_seed(&NetworkParams::for_network(Network::Devnet));
    let miner_pk = [3; 83];
    let leaves = [aux_leaf(chain_id, &hash)];
    let address = commitment_address(&miner_pk, &aux_root(&leaves));
    let coinbase = Transaction {
        coinbase_height: Some(1),
        inputs: Vec::new(),
        outputs: vec![Output::new(2, address, 1)],
        auth: Vec::new(),
    };
    let mut combined = merkle_root(&[coinbase.txid()]).to_vec();
    combined.extend(merkle_root(&[coinbase.wtxid()]));
    let mut block = Block {
        header: BlockHeader {
            version: 1,
            prev_hash: [0; 32],
            merkle_root: blake3_domain(b"scruple-block-root-v1", &combined),
            timestamp: 0,
            target_bits: bits,
            nonce: 0,
        },
        transactions: vec![coinbase],
    };
    loop {
        let pow = verifier.hash_header(seed, &block.header).unwrap();
        if hash_meets_target(&pow, bits).unwrap() {
            return AuxProof::build(&block, 1, miner_pk, &leaves, 0).to_bytes();
        }
        block.header.nonce += 1;
    }
}

impl FakeScrupleNode {
    /// Starts with a genesis block. Stops when dropped.
    pub fn start(data_dir: &Path) -> Self {
        std::fs::create_dir_all(data_dir).unwrap();
        std::fs::write(data_dir.join(".cookie"), "ab".repeat(32)).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let node = Self {
            rpc_addr: listener.local_addr().unwrap().to_string(),
            data_dir: data_dir.to_path_buf(),
            chain: Arc::default(),
            stopped: Arc::default(),
            verifier: SharedVerifier::new(),
        };
        node.mine(1);
        let (chain, stopped) = (Arc::clone(&node.chain), Arc::clone(&node.stopped));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                if stopped.load(Ordering::SeqCst) {
                    return;
                }
                // The caller sees a broken reply if this fails.
                let _ = serve(&chain, stream);
            }
        });
        node
    }

    fn push(&self, events: Vec<Value>) {
        let mut chain = lock(&self.chain);
        chain.mined += 1;
        let prev = chain.blocks.last().map_or([0; 32], |block| block.hash);
        let data = [&prev[..], &chain.mined.to_le_bytes()].concat();
        let hash = blake3_domain(b"fake-scruple-block", &data);
        chain.blocks.push(MainBlock { hash, events });
    }

    /// Blocks in which nothing happens to any sidechain.
    pub fn mine(&self, blocks: u32) {
        for _ in 0..blocks {
            self.push(Vec::new());
        }
    }

    pub fn height(&self) -> u32 {
        lock(&self.chain).blocks.len() as u32 - 1
    }

    /// A block with a deposit to the `dest` that `getdepositaddress` gave.
    pub fn deposit(&self, slot: u8, dest: &str, amount: u64) {
        let deposit = json!({ "kind": "deposit", "slot": slot, "dest": dest, "amount": amount });
        self.push(vec![deposit]);
    }

    /// A block that pays a bundle of peg-outs, with the `receivers` of `getpeginfo`.
    pub fn pay(&self, slot: u8, receivers: &Value) {
        let paid = json!({ "kind": "paid", "slot": slot, "receivers": receivers });
        self.push(vec![paid]);
    }

    /// Take back the last blocks, and mine one more empty block than that. Returns the old chain
    /// for [`Self::reorg_to`].
    pub fn reorg(&self, depth: u32) -> OldChain {
        let old = {
            let mut chain = lock(&self.chain);
            let old = chain.blocks.clone();
            let kept = old.len() - depth as usize;
            chain.blocks.truncate(kept);
            old
        };
        self.mine(depth + 1);
        OldChain(old)
    }

    /// Reorg to an old chain, which gets longer than the current one.
    pub fn reorg_to(&self, old: OldChain) {
        let missing = {
            let mut chain = lock(&self.chain);
            let missing = (chain.blocks.len() + 1).saturating_sub(old.0.len());
            chain.blocks = old.0;
            missing
        };
        self.mine(missing as u32);
    }

    /// The proof that `submitauxblock` wants for a reply of `createauxblock`.
    pub fn prove(&self, block: &Value) -> String {
        let hash = |key: &str| -> [u8; 32] {
            let bytes = rbitcoin_primitives::hex_decode(block[key].as_str().unwrap()).unwrap();
            bytes.try_into().unwrap()
        };
        let bits = block["target_bits"].as_u64().unwrap() as u32;
        let proof = mine_proof(&self.verifier, &hash("chain_id"), hash("block_hash"), bits);
        scruple_hex(&proof)
    }

    /// An address on scruple.
    pub fn address(n: u8) -> String {
        format_address_bech32m(Network::Devnet, 1, &[n; 32])
    }
}

impl Drop for FakeScrupleNode {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(&self.rpc_addr);
    }
}

pub struct OldChain(Vec<MainBlock>);

fn serve(chain: &Mutex<Chain>, stream: TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut length = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        if line.trim().is_empty() {
            break;
        }
        if let Some(value) = line.strip_prefix("Content-Length: ") {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    let request: Value = serde_json::from_slice(&body)?;
    let method = request["method"].as_str().unwrap_or_default();
    let reply = match answer(&lock(chain), method, &request["params"]) {
        Some(result) => json!({ "ok": true, "result": result }),
        None => json!({ "ok": false, "error": format!("fake scruple: cannot {method}") }),
    };
    let reply = reply.to_string();
    write!(
        reader.into_inner(),
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
        reply.len()
    )
}

fn answer(chain: &Chain, method: &str, params: &Value) -> Option<Value> {
    let tip = chain.blocks.len() - 1;
    let height_of = |key: &str| Some(params[key].as_u64()? as usize);
    Some(match method {
        "info" => json!({ "network": Network::Devnet.as_str(), "height": tip }),
        "get_headers" => {
            let height = height_of("from_height").unwrap_or(tip);
            let header =
                |block: &MainBlock| json!({ "height": height, "hash": scruple_hex(&block.hash) });
            json!({ "headers": chain.blocks.get(height).map(header).into_iter().collect::<Vec<_>>() })
        }
        "drivechain_block" => {
            let height = height_of("height")?;
            let block = chain.blocks.get(height)?;
            let prev = height
                .checked_sub(1)
                .map_or([0; 32], |h| chain.blocks[h].hash);
            json!({
                "height": height,
                "hash": scruple_hex(&block.hash),
                "prev_hash": scruple_hex(&prev),
                "timestamp": height,
                "events": block.events,
            })
        }
        "drivechain_info" => json!({ "slots": [], "proposals": [], "owed": [] }),
        "drivechain_deposit" => json!({ "address": FakeScrupleNode::address(7) }),
        _ => return None,
    })
}
