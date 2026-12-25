//! Merge-mines the sidechain with scruple, and votes for its peg-outs.
//!
//! Every hash counts for both chains: the scruple coinbase commits to our block, so a hash that
//! meets our target proves work for it, and one that meets scruple's is a scruple block. The work
//! is done here, by one thread, or by the miners of a pool that speaks `scruple-mm-hook-v1`.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rbitcoin_log::{info, warn, Level};
use rbitcoin_primitives::{hex_decode, hex_encode, Network};
use rbitcoin_scruple::Config as Scruple;
use scruple::crypto::{format_address_bech32m, generate_keypair_from_seed};
use scruple::mergemine::{aux_leaf, aux_root, commitment_address, AuxProof};
use scruple::params::{
    Network as ScrupleNetwork, NetworkParams, DUST_FLOOR, MAX_FUTURE_BLOCK_TIME,
};
use scruple::pow::{hash_meets_target, RandomXEngine};
use serde_json::{json, Value};

/// How long to work on a block before asking for a newer one.
const ROUND: Duration = Duration::from_secs(3);
const RETRY: Duration = Duration::from_secs(2);
/// The pool forgets work that isn't refreshed for 30 s.
const HEARTBEAT: Duration = Duration::from_secs(10);
/// How long the pool should wait for a proof before it answers.
const LONG_POLL_SECS: u64 = 30;

const USAGE: &str = "bitscruple-miner --address ADDR [options]\n\n\
  --address ADDR        gets the fees of the sidechain's blocks\n\
  --network NET         mainnet or regtest (default mainnet)\n\
  --rpc HOST:PORT       the rbitcoin-node to mine for (default: this computer)\n\
  --rpc-token-file PATH its token (default ./datadir/rpc.token)\n\
  --no-vote             don't vote on peg-out bundles\n\n\
Mining here:\n\
  --scruple-rpc HOST:PORT, --scruple-dir PATH   the scruple node (default: this computer's)\n\
  --scruple-payout ADDR   gets the scruple block rewards (default: the key in --key-file)\n\
  --key-file PATH       seed of the key that the merge-mining commitment is paid to; made if\n\
                        missing (default ./bitscruple-miner.key)\n\
  --hashes-per-sec N    limit the hash rate\n\n\
Mining in a pool that speaks scruple-mm-hook-v1:\n\
  --pool URL\n\
  --pool-token-file PATH   the token of our slot, from the pool's operator\n";

#[derive(Clone)]
struct Args {
    address: String,
    network: Network,
    rpc: String,
    token_file: PathBuf,
    vote: bool,
    scruple_rpc: Option<String>,
    scruple_dir: Option<PathBuf>,
    scruple_payout: Option<String>,
    key_file: PathBuf,
    hashes_per_sec: Option<u64>,
    pool: Option<(String, String)>,
}

fn parse_args() -> Result<Args, String> {
    let mut options: HashMap<String, String> = HashMap::new();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let name = arg
            .strip_prefix("--")
            .ok_or_else(|| format!("unexpected argument {arg}"))?;
        let value = match name {
            "help" => return Err(String::new()),
            "no-vote" => String::new(),
            _ => args.next().ok_or_else(|| format!("{arg} needs a value"))?,
        };
        options.insert(name.to_string(), value);
    }
    let network = match options.remove("network") {
        Some(network) => Network::parse(&network).map_err(|e| e.to_string())?,
        None => Network::Mainnet,
    };
    let pool = match (options.remove("pool"), options.remove("pool-token-file")) {
        (Some(url), Some(path)) => {
            let token = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
            Some((
                url.trim_end_matches('/').to_string(),
                token.trim().to_string(),
            ))
        }
        (None, None) => None,
        _ => return Err("--pool and --pool-token-file go together".into()),
    };
    let args = Args {
        address: options.remove("address").ok_or("--address is missing")?,
        network,
        rpc: options
            .remove("rpc")
            .unwrap_or_else(|| format!("127.0.0.1:{}", network.default_rpc_port())),
        token_file: options
            .remove("rpc-token-file")
            .map_or_else(|| "datadir/rpc.token".into(), PathBuf::from),
        vote: options.remove("no-vote").is_none(),
        scruple_rpc: options.remove("scruple-rpc"),
        scruple_dir: options.remove("scruple-dir").map(PathBuf::from),
        scruple_payout: options.remove("scruple-payout"),
        key_file: options
            .remove("key-file")
            .map_or_else(|| "bitscruple-miner.key".into(), PathBuf::from),
        hashes_per_sec: options
            .remove("hashes-per-sec")
            .map(|n| n.parse().map_err(|_| "bad --hashes-per-sec"))
            .transpose()?,
        pool,
    };
    match options.keys().next() {
        Some(unknown) => Err(format!("unknown option --{unknown}")),
        None => Ok(args),
    }
}

/// The JSON-RPC server of our node.
struct Node {
    http: ureq::Agent,
    args: Args,
}

impl Node {
    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let path = &self.args.token_file;
        let token = std::fs::read_to_string(path)
            .map_err(|e| format!("node: token {}: {e}", path.display()))?;
        let request = self
            .http
            .post(&format!("http://{}/", self.args.rpc))
            .timeout(Duration::from_secs(60))
            .set("Authorization", &format!("Bearer {}", token.trim()));
        let body = json!({ "jsonrpc": "1.0", "id": 0, "method": method, "params": params });
        let reply: Value = match request.send_json(body) {
            // Bitcoin's servers answer errors with status 500.
            Ok(response) | Err(ureq::Error::Status(500, response)) => {
                response.into_json().map_err(|e| format!("node: {e}"))?
            }
            Err(e) => return Err(format!("node: {e}")),
        };
        match &reply["error"] {
            Value::Null => Ok(reply["result"].clone()),
            e => Err(format!(
                "node: {method}: {}",
                e["message"].as_str().unwrap_or("failed")
            )),
        }
    }

    fn work(&self) -> Result<Work, String> {
        let reply = self.call("createauxblock", json!([self.args.address]))?;
        let work = || {
            Some(Work {
                hash: array(&reply["block_hash"])?,
                chain_id: array(&reply["chain_id"])?,
                target_bits: u32::try_from(reply["target_bits"].as_u64()?).ok()?,
                height: reply["height"].as_u64()?,
            })
        };
        work().ok_or_else(|| "node: bad reply to createauxblock".into())
    }

    fn votes(&self) -> Result<Vec<Value>, String> {
        if !self.args.vote {
            return Ok(Vec::new());
        }
        let vote = self.call("getpeginfo", json!([]))?["vote"].clone();
        Ok(if vote.is_null() {
            Vec::new()
        } else {
            vec![vote]
        })
    }

    /// What became of the block, or why it isn't valid.
    fn submit(&self, hash: &str, proof: &str) -> Result<String, String> {
        match self.call("submitauxblock", json!([hash, proof]))? {
            Value::Null => Ok("new tip".into()),
            // Valid, but not the best chain.
            Value::String(s) if s == "inconclusive" || s == "duplicate" => Ok(s),
            other => Err(format!("node: rejected block: {other}")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Work {
    hash: [u8; 32],
    chain_id: [u8; 32],
    target_bits: u32,
    height: u64,
}

fn array<const N: usize>(value: &Value) -> Option<[u8; N]> {
    hex_decode(value.as_str()?).ok()?.try_into().ok()
}

fn unix_time() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Logs errors, but not the same one again and again.
#[derive(Default)]
struct Errors(Option<String>);

impl Errors {
    fn log(&mut self, e: String) {
        if self.0.as_ref() != Some(&e) {
            warn!("{e}");
            self.0 = Some(e);
        }
    }
}

fn read_or_create_seed(path: &Path) -> Result<[u8; 32], String> {
    let error = |e: std::io::Error| format!("{}: {e}", path.display());
    match std::fs::read_to_string(path) {
        Ok(seed) => hex_decode(seed.trim())
            .ok()
            .and_then(|seed| seed.try_into().ok())
            .ok_or_else(|| format!("{}: not a key seed", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut seed = [0u8; 32];
            getrandom::fill(&mut seed).map_err(|e| e.to_string())?;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut file = options.open(path).map_err(error)?;
            file.write_all(hex_encode(seed).as_bytes()).map_err(error)?;
            file.sync_all().map_err(error)?;
            Ok(seed)
        }
        Err(e) => Err(error(e)),
    }
}

struct Solo {
    node: Node,
    scruple: Scruple,
    engine: RandomXEngine,
    miner_pk: [u8; 83],
}

impl Solo {
    /// Work on one block until it is found or there may be a better one.
    fn round(&mut self) -> Result<(), String> {
        let work = self.node.work()?;
        let leaves = [aux_leaf(&work.chain_id, &work.hash)];
        let root = aux_root(&leaves);
        let (address, amount) = match &self.node.args.scruple_payout {
            Some(address) => (address.clone(), Some(DUST_FLOOR)),
            None => {
                let commitment = commitment_address(&self.miner_pk, &root);
                let address = format_address_bech32m(self.scruple.network, 2, &commitment);
                (address, None)
            }
        };
        let template = self.scruple.call(
            "get_block_template",
            json!({
                "address": address,
                "votes": self.node.votes()?,
                "merge_mine": {
                    "miner_pk": hex_encode(self.miner_pk),
                    "aux_root": hex_encode(root),
                    "amount": amount,
                },
            }),
        )?;
        let parse = || {
            let block = hex_decode(template["block_hex"].as_str()?).ok()?;
            Some((
                scruple::types::Block::from_bytes(&block).ok()?,
                template["height"].as_u64()?,
                array(&template["seed_hash"])?,
            ))
        };
        let (mut block, height, seed) = parse().ok_or("scruple node: bad block template")?;
        if self.scruple.network == ScrupleNetwork::Devnet {
            // Devnet blocks come much faster than every 5 minutes. Pretend that they don't, or
            // the difficulty would rise.
            let spacing = NetworkParams::for_network(self.scruple.network).target_block_time_secs;
            let tip = self.scruple.call("get_headers", json!({ "count": 1 }))?;
            let time = tip["headers"][0]["timestamp"].as_u64().unwrap_or(0) + spacing;
            if time + 60 <= unix_time() + MAX_FUTURE_BLOCK_TIME {
                block.header.timestamp = time;
            }
        }
        let pause = self
            .node
            .args
            .hashes_per_sec
            .map(|rate| Duration::from_micros(1_000_000 / rate.max(1)));
        let start = Instant::now();
        while start.elapsed() < ROUND {
            if let Some(pause) = pause {
                std::thread::sleep(pause);
            }
            block.header.nonce = block.header.nonce.wrapping_add(1);
            let hash = self
                .engine
                .hash_header(seed, &block.header)
                .map_err(|e| e.to_string())?;
            let meets = |bits| hash_meets_target(&hash, bits).map_err(|e| e.to_string());
            let is_scruple_block = meets(block.header.target_bits)?;
            if is_scruple_block {
                let params = json!({ "block_hex": hex_encode(block.to_bytes()) });
                match self.scruple.call("submit_block", params) {
                    Ok(_) => info!("found scruple block {height}"),
                    // Our own block is still good.
                    Err(e) => warn!("{e}"),
                }
            }
            if meets(work.target_bits)? {
                let proof = AuxProof::build(&block, height, self.miner_pk, &leaves, 0);
                let proof = hex_encode(proof.to_bytes());
                let result = self.node.submit(&hex_encode(work.hash), &proof)?;
                info!("found block {}: {result}", work.height);
                return Ok(());
            }
            if is_scruple_block {
                return Ok(());
            }
        }
        Ok(())
    }
}

struct Pool {
    node: Node,
    http: ureq::Agent,
    url: String,
    token: String,
    /// A proof was handled, so there is something new to mine.
    refresh: Mutex<bool>,
}

impl Pool {
    fn request(&self, method: &str, path: &str) -> ureq::Request {
        self.http
            .request(method, &format!("{}/mm/v1/{path}", self.url))
            .timeout(Duration::from_secs(10))
            .set("Authorization", &format!("Bearer {}", self.token))
    }

    /// Tell the pool what to mine and vote, whenever that changes.
    fn push_work(&self) {
        let mut errors = Errors::default();
        let mut last: Option<(Value, Instant)> = None;
        let mut last_reply = Value::Null;
        loop {
            let mut push = || -> Result<Option<Value>, String> {
                let work = self.node.work()?;
                let body = json!({
                    "protocol": "scruple-mm-hook-v1",
                    "chain_id": hex_encode(work.chain_id),
                    "name": "bitscruple",
                    "block_hash": hex_encode(work.hash),
                    "target_bits": work.target_bits,
                    "votes": self.node.votes()?,
                });
                let same = |(old, at): &(Value, Instant)| *old == body && at.elapsed() < HEARTBEAT;
                if last.as_ref().is_some_and(same) {
                    return Ok(None);
                }
                let reply = self.request("POST", "work").send_json(&body);
                let reply = reply.map_err(|e| format!("pool: {}", describe(e)))?;
                let reply: Value = reply.into_json().map_err(|e| format!("pool: {e}"))?;
                if last_reply["merge_mine"] != reply["merge_mine"] {
                    match reply["merge_mine"].as_bool() {
                        Some(true) => info!("the pool mines our blocks"),
                        _ => warn!("the pool only votes: its operator turned off mining"),
                    }
                    last_reply = reply;
                }
                Ok(Some(body))
            };
            match push() {
                Ok(Some(body)) => {
                    last = Some((body, Instant::now()));
                    errors.0 = None;
                }
                Ok(None) => {}
                Err(e) => errors.log(e),
            }
            for _ in 0..10 {
                std::thread::sleep(Duration::from_millis(100));
                let mut refresh = self.refresh.lock().unwrap_or_else(|e| e.into_inner());
                if std::mem::take(&mut *refresh) {
                    break;
                }
            }
        }
    }

    /// Complete blocks with the proofs that the pool finds.
    fn collect_proofs(&self) {
        let mut errors = Errors::default();
        // Proofs from before this start are for blocks that the node may not have any more, but
        // trying costs nothing.
        let mut after = 0;
        loop {
            let reply = self
                .request(
                    "GET",
                    &format!("proofs?after={after}&wait={LONG_POLL_SECS}"),
                )
                .timeout(Duration::from_secs(LONG_POLL_SECS + 10))
                .call()
                .map_err(|e| format!("pool: {}", describe(e)))
                .and_then(|r| r.into_json::<Value>().map_err(|e| format!("pool: {e}")));
            let reply = match reply {
                Ok(reply) => reply,
                Err(e) => {
                    errors.log(e);
                    std::thread::sleep(RETRY);
                    continue;
                }
            };
            errors.0 = None;
            for proof in reply["proofs"].as_array().into_iter().flatten() {
                let (Some(id), Some(hash), Some(aux_proof)) = (
                    proof["id"].as_u64(),
                    proof["block_hash"].as_str(),
                    proof["aux_proof"].as_str(),
                ) else {
                    continue;
                };
                after = after.max(id);
                let result = self.node.submit(hash, aux_proof);
                *self.refresh.lock().unwrap_or_else(|e| e.into_inner()) = true;
                let (accepted, reason) = match result {
                    Ok(reason) => {
                        info!("the pool found a block: {reason}");
                        (true, reason)
                    }
                    Err(e) => {
                        warn!("proof {id} from the pool: {e}");
                        (false, e)
                    }
                };
                let result = json!({ "accepted": accepted, "reason": reason });
                // Only tells the pool whether to pay its miners.
                let _ = self
                    .request("POST", &format!("proofs/{id}/result"))
                    .send_json(result);
            }
        }
    }
}

fn describe(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(status, response) => {
            format!("{status}: {}", response.into_string().unwrap_or_default())
        }
        e => e.to_string(),
    }
}

fn run() -> Result<(), String> {
    let args = parse_args()?;
    let http = ureq::Agent::new();
    let node = Node {
        http: http.clone(),
        args: args.clone(),
    };
    if let Some((url, token)) = args.pool {
        let pool = Arc::new(Pool {
            node,
            http,
            url,
            token,
            refresh: Mutex::new(false),
        });
        let proofs = Arc::clone(&pool);
        std::thread::spawn(move || proofs.collect_proofs());
        pool.push_work();
        return Ok(());
    }
    // The slot only matters to the node.
    let scruple = Scruple::new(args.network, 0, args.scruple_rpc, args.scruple_dir)?;
    let (miner_pk, _) = generate_keypair_from_seed(read_or_create_seed(&args.key_file)?);
    let mut solo = Solo {
        node,
        scruple,
        engine: RandomXEngine::new(),
        miner_pk,
    };
    let mut errors = Errors::default();
    loop {
        match solo.round() {
            Ok(()) => errors.0 = None,
            Err(e) => {
                errors.log(e);
                std::thread::sleep(RETRY);
            }
        }
    }
}

fn main() -> ExitCode {
    rbitcoin_log::init(Level::Info);
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) if e.is_empty() => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}
