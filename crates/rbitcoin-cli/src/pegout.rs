//! `pegout`: move coins to scruple from any wallet.
//!
//! Pegging out takes an `OP_RETURN` output, which most wallets can't make. So this makes a key,
//! and shows its address. Whatever is paid there goes to scruple, minus the fee. The key is saved
//! before its address is shown, so an interrupted peg-out can always be continued.

use crate::{connect, rpc_call, CliConfig};
use bitcoin::absolute::LockTime;
use bitcoin::ecdsa::Signature;
use bitcoin::hashes::Hash;
use bitcoin::key::{CompressedPublicKey, PublicKey};
use bitcoin::secp256k1::{Message, Secp256k1, SecretKey};
use bitcoin::sighash::{EcdsaSighashType, SighashCache};
use bitcoin::transaction::Version;
use bitcoin::{
    Amount, OutPoint, ScriptBuf, Sequence, Transaction, TxIn, TxOut, Txid, Weight, Witness,
};
use serde_json::{json, Value};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

const POLL: Duration = Duration::from_secs(3);
/// Blocks that are read again in case they changed.
const REORG_BLOCKS: u64 = 10;
/// Deposits from scruple can be paid here too. They are coinbase outputs.
const COINBASE_MATURITY: u64 = 100;
const FEE_TARGET_BLOCKS: u32 = 6;

/// A peg-out as it is saved.
struct Pegout {
    file: PathBuf,
    /// Where any wallet can pay to.
    address: String,
    key: SecretKey,
    /// The scruple address.
    receiver: String,
    /// The script that pegs out to it.
    script: ScriptBuf,
    min_sat: u64,
    /// The first block that wasn't searched for payments.
    next_height: u64,
    payments: Vec<OutPoint>,
}

/// A payment that can be spent.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct Coin {
    pub outpoint: OutPoint,
    pub value: Amount,
}

fn call(cfg: &CliConfig, method: &str, params: &Value) -> Result<Value, String> {
    rpc_call(connect(cfg)?, cfg, method, params)
}

fn text<'a>(value: &'a Value, field: &str) -> Result<&'a str, String> {
    value[field]
        .as_str()
        .ok_or_else(|| format!("missing {field}"))
}

fn number(value: &Value) -> Result<u64, String> {
    value.as_u64().ok_or_else(|| "not a number".to_string())
}

fn spend_script(key: &SecretKey) -> (PublicKey, ScriptBuf) {
    let key = PublicKey::new(key.public_key(&Secp256k1::new()));
    let hash = CompressedPublicKey(key.inner).wpubkey_hash();
    (key, ScriptBuf::new_p2wpkh(&hash))
}

/// The transaction that moves every coin to `script`, at `fee_rate` sat per 1,000 vbytes.
/// `None` when less than `min_sat` would be left.
#[doc(hidden)]
pub fn build(
    coins: &[Coin],
    key: &SecretKey,
    script: &ScriptBuf,
    min_sat: u64,
    fee_rate: u64,
) -> Result<Option<Transaction>, String> {
    let secp = Secp256k1::new();
    let (public_key, spent_script) = spend_script(key);
    let mut tx = Transaction {
        version: Version::TWO,
        lock_time: LockTime::ZERO,
        input: coins
            .iter()
            .map(|coin| TxIn {
                previous_output: coin.outpoint,
                script_sig: ScriptBuf::new(),
                sequence: Sequence::ENABLE_RBF_NO_LOCKTIME,
                witness: Witness::new(),
            })
            .collect(),
        output: vec![TxOut {
            value: Amount::ZERO,
            script_pubkey: script.clone(),
        }],
    };
    // The size of a signature with its sighash byte, and of the key.
    let witness = 1 + 1 + 72 + 1 + 33;
    // An empty witness is counted already once there is any other, so this is a bit too much.
    let weight = tx.weight() + Weight::from_wu(2 + coins.len() as u64 * witness);
    let fee = (weight.to_vbytes_ceil() * fee_rate).div_ceil(1_000);
    let total: u64 = coins.iter().map(|coin| coin.value.to_sat()).sum();
    let Some(left) = total.checked_sub(fee).filter(|left| *left >= min_sat) else {
        return Ok(None);
    };
    tx.output[0].value = Amount::from_sat(left);

    let mut cache = SighashCache::new(tx);
    for (index, coin) in coins.iter().enumerate() {
        let sighash_type = EcdsaSighashType::All;
        let hash = cache
            .p2wpkh_signature_hash(index, &spent_script, coin.value, sighash_type)
            .map_err(|e| e.to_string())?;
        let signature = Signature {
            signature: secp.sign_ecdsa(&Message::from_digest(hash.to_byte_array()), key),
            sighash_type,
        };
        *cache.witness_mut(index).ok_or("missing input")? =
            Witness::p2wpkh(&signature, &public_key.inner);
    }
    Ok(Some(cache.into_transaction()))
}

impl Pegout {
    fn new(cfg: &CliConfig, receiver: &str) -> Result<Self, String> {
        let reply = call(cfg, "getpegoutscript", &json!([receiver]))?;
        let script = ScriptBuf::from_hex(text(&reply, "script")?).map_err(|e| e.to_string())?;
        let mut secret = [0u8; 32];
        getrandom::fill(&mut secret).map_err(|e| format!("random key: {e}"))?;
        let key = SecretKey::from_slice(&secret).map_err(|e| e.to_string())?;
        let decoded = call(
            cfg,
            "decodescript",
            &json!([spend_script(&key).1.to_hex_string()]),
        )?;
        let address = text(&decoded, "address")?.to_string();
        let pegout = Self {
            file: dir(cfg).join(format!("{address}.json")),
            address,
            key,
            receiver: receiver.to_string(),
            script,
            min_sat: number(&reply["min_sat"])?,
            next_height: number(&call(cfg, "getblockcount", &json!([]))?)? + 1,
            payments: Vec::new(),
        };
        pegout.save()?;
        Ok(pegout)
    }

    fn load(file: PathBuf) -> Result<Self, String> {
        let parse = || -> Result<Self, String> {
            let saved = std::fs::read(&file).map_err(|e| e.to_string())?;
            let saved: Value = serde_json::from_slice(&saved).map_err(|e| e.to_string())?;
            let payments = saved["payments"].as_array().ok_or("missing payments")?;
            Ok(Self {
                file: file.clone(),
                address: text(&saved, "address")?.to_string(),
                key: text(&saved, "key")?
                    .parse()
                    .map_err(|_| "bad key".to_string())?,
                receiver: text(&saved, "receiver")?.to_string(),
                script: ScriptBuf::from_hex(text(&saved, "script")?).map_err(|e| e.to_string())?,
                min_sat: number(&saved["min_sat"])?,
                next_height: number(&saved["next_height"])?,
                payments: payments
                    .iter()
                    .map(|p| p.as_str()?.parse().ok())
                    .collect::<Option<_>>()
                    .ok_or("bad payment")?,
            })
        };
        parse().map_err(|e| format!("{}: {e}", file.display()))
    }

    /// Replaces the file at once, readable by its owner only.
    fn save(&self) -> Result<(), String> {
        let payments: Vec<_> = self.payments.iter().map(ToString::to_string).collect();
        let saved = json!({
            "address": self.address,
            "key": self.key.display_secret().to_string(),
            "receiver": self.receiver,
            "script": self.script.to_hex_string(),
            "min_sat": self.min_sat,
            "next_height": self.next_height,
            "payments": payments,
        });
        let write = || -> std::io::Result<()> {
            let dir = self.file.parent().ok_or(std::io::ErrorKind::NotFound)?;
            std::fs::create_dir_all(dir)?;
            let new = self.file.with_extension("new");
            match std::fs::remove_file(&new) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let mut file = options.open(&new)?;
            file.write_all(saved.to_string().as_bytes())?;
            file.sync_all()?;
            std::fs::rename(&new, &self.file)?;
            #[cfg(unix)]
            std::fs::File::open(dir)?.sync_all()?;
            Ok(())
        };
        write().map_err(|e| format!("{}: {e}", self.file.display()))
    }

    /// Search new blocks for payments.
    fn scan(&mut self, cfg: &CliConfig) -> Result<(), String> {
        let tip = number(&call(cfg, "getblockcount", &json!([]))?)?;
        let ours = spend_script(&self.key).1.to_hex_string();
        let from = self.next_height.min(tip + 1).saturating_sub(REORG_BLOCKS);
        for height in from.max(1)..=tip {
            let hash = call(cfg, "getblockhash", &json!([height]))?;
            let block = call(cfg, "getblock", &json!([hash, 2]))?;
            for tx in block["tx"].as_array().ok_or("missing transactions")? {
                for output in tx["vout"].as_array().ok_or("missing outputs")? {
                    if output["scriptPubKey"]["hex"] != ours.as_str() {
                        continue;
                    }
                    let txid: Txid = text(tx, "txid")?.parse().map_err(|_| "bad txid")?;
                    let vout = u32::try_from(number(&output["n"])?).map_err(|e| e.to_string())?;
                    let payment = OutPoint { txid, vout };
                    if !self.payments.contains(&payment) {
                        self.payments.push(payment);
                    }
                }
            }
        }
        self.next_height = tip + 1;
        self.save()
    }

    /// The payments that nothing has spent, not even in the mempool.
    fn coins(&self, cfg: &CliConfig) -> Result<Vec<Coin>, String> {
        let mut coins = Vec::new();
        for &outpoint in &self.payments {
            let params = json!([outpoint.txid.to_string(), outpoint.vout, true]);
            let coin = call(cfg, "gettxout", &params)?;
            if coin.is_null()
                || coin["coinbase"] == true && number(&coin["confirmations"])? < COINBASE_MATURITY
            {
                continue;
            }
            let value = coin["value"].as_f64().ok_or("missing value")?;
            let value = Amount::from_btc(value).map_err(|e| e.to_string())?;
            coins.push(Coin { outpoint, value });
        }
        Ok(coins)
    }

    /// Peg out what was paid. `Err` is how much there is, when that's not enough.
    fn finish(&mut self, cfg: &CliConfig) -> Result<Result<String, Amount>, String> {
        self.scan(cfg)?;
        let coins = self.coins(cfg)?;
        let paid = coins.iter().map(|coin| coin.value).sum();
        if coins.is_empty() {
            return Ok(Err(paid));
        }
        let estimate = call(cfg, "estimatesmartfee", &json!([FEE_TARGET_BLOCKS]))?;
        let fee_rate = estimate["feerate"]
            .as_f64()
            .and_then(|rate| Amount::from_btc(rate).ok())
            .map_or(0, Amount::to_sat)
            .max(1_000);
        let Some(tx) = build(&coins, &self.key, &self.script, self.min_sat, fee_rate)? else {
            return Ok(Err(paid));
        };
        let hex = bitcoin::consensus::encode::serialize_hex(&tx);
        call(cfg, "sendrawtransaction", &json!([hex]))?;
        eprintln!(
            "pegging out {} to {}. Miners pay it on scruple once enough of them voted for it: see \
             getpeginfo.",
            tx.output[0].value, self.receiver
        );
        Ok(Ok(tx.compute_txid().to_string()))
    }
}

fn dir(cfg: &CliConfig) -> PathBuf {
    cfg.datadir.join("pegouts")
}

/// The `pegout` command. Its result is the transaction ids, one per line.
pub(crate) fn run(cfg: &CliConfig) -> Result<String, String> {
    match cfg.params.as_slice() {
        [] => resume(cfg),
        [receiver] => {
            let mut pegout = Pegout::new(cfg, receiver)?;
            eprintln!(
                "Pay to this address from any wallet. What it gets, minus the fee, goes to {} on \
                 scruple. It has to be at least {} sat, and the fee.",
                pegout.receiver, pegout.min_sat
            );
            println!("{}", pegout.address);
            eprintln!(
                "Waiting for the payment to be confirmed. If you stop this, `pegout` without an \
                 address continues it."
            );
            loop {
                let best = call(cfg, "getbestblockhash", &json!([]))?;
                match pegout.finish(cfg)? {
                    Ok(txid) => return Ok(txid),
                    Err(paid) if paid > Amount::ZERO => {
                        eprintln!("got {paid}, which is not enough: pay more to the same address");
                    }
                    Err(_) => {}
                }
                while call(cfg, "getbestblockhash", &json!([]))? == best {
                    std::thread::sleep(POLL);
                }
            }
        }
        _ => Err("usage: pegout [SCRUPLE_ADDRESS]".into()),
    }
}

/// Continue every saved peg-out that got a payment.
fn resume(cfg: &CliConfig) -> Result<String, String> {
    let dir = dir(cfg);
    let files = std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut txids = Vec::new();
    for file in files {
        let path = file.map_err(|e| e.to_string())?.path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let mut pegout = Pegout::load(path)?;
        match pegout.finish(cfg)? {
            Ok(txid) => txids.push(txid),
            Err(paid) => eprintln!(
                "{} to {}: nothing to peg out ({paid} left)",
                pegout.address, pegout.receiver
            ),
        }
    }
    Ok(txids.join("\n"))
}
