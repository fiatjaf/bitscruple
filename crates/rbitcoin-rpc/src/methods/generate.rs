//! Blocks on demand and a clock that can be set, for tests. They aren't in the
//! real node: its blocks need a merge-mining proof.

use super::mine::*;
use super::*;
use bitcoin::consensus::encode::serialize_hex;
use bitcoin::hashes::Hash;
use bitcoin::key::PublicKey;
use bitcoin::script::Builder;
use bitcoin::{ScriptBuf, Transaction, Txid};
use serde_json::{json, Value};
use std::str::FromStr;
use std::sync::Arc;

pub async fn generate_with_mempool_async(
    ctx: &RpcContext,
    nblocks: u32,
    script: ScriptBuf,
) -> Result<Value, Value> {
    let chain = Arc::clone(&ctx.chain);
    if nblocks == 0 {
        return Ok(hashes_json(&[]));
    }
    let mined = if matches!(ctx.pool_listing(), PoolListing::Downloading) {
        chain
            .generate_to_script_for_rpc_async(nblocks, script, Vec::new(), true)
            .await
    } else {
        chain.generate_pool_for_rpc_async(nblocks, script).await
    };
    let hashes = mined.map_err(|e| generate_error(&submit_reject_reason(&e)))?;
    Ok(hashes_json(&hashes))
}

pub async fn generate_async(ctx: &RpcContext, params: &RpcParams) -> Result<Value, Value> {
    params.reject_unknown(&["nblocks", "maxtries"])?;
    if params.get(0, "nblocks").is_none() {
        return Err(rpc_error(ERR_METHOD_NOT_FOUND, GENERATE_REPLACED));
    }
    let nblocks = generate_count(params, "nblocks")?;
    let _maxtries = params.opt_u64(1, "maxtries")?;
    let script = ScriptBuf::from_bytes(vec![rbitcoin_primitives::OP_TRUE]);
    generate_with_mempool_async(ctx, nblocks, script).await
}

pub async fn generatetoaddress_async(ctx: &RpcContext, params: &RpcParams) -> Result<Value, Value> {
    params.reject_unknown(&["nblocks", "address", "maxtries"])?;
    let nblocks = generate_count(params, "nblocks")?;
    let addr = params.req_str(1, "address")?;
    let _maxtries = params.opt_u64(2, "maxtries")?;
    let script = decode_output_script(addr)?;
    generate_with_mempool_async(ctx, nblocks, script).await
}

pub async fn generatetodescriptor_async(
    ctx: &RpcContext,
    params: &RpcParams,
) -> Result<Value, Value> {
    params.reject_unknown(&["num_blocks", "descriptor", "maxtries"])?;
    let nblocks = generate_count(params, "num_blocks")?;
    let desc = params.req_str(1, "descriptor")?;
    let _maxtries = params.opt_u64(2, "maxtries")?;
    let script = parse_output_descriptor(desc)?;
    generate_with_mempool_async(ctx, nblocks, script).await
}

pub async fn generateblock_async(ctx: &RpcContext, params: &RpcParams) -> Result<Value, Value> {
    params.reject_unknown(&["output", "transactions", "submit"])?;
    let output = params.req_str(0, "output")?.to_string();
    let script = parse_generateblock_output(&output)?;
    let submit = params.opt_bool(2, "submit")?.unwrap_or(true);
    let tx_params = params.get(1, "transactions").cloned();
    let mempool = Arc::clone(&ctx.mempool);
    let chain = Arc::clone(&ctx.chain);
    let extra = rbitcoin_net::off_pool(move || -> Result<Vec<Transaction>, Value> {
        let Some(v) = tx_params else {
            return Err(rpc_error(ERR_INVALID_PARAMS, "transactions required"));
        };
        let Some(arr) = v.as_array() else {
            return Err(rpc_error(ERR_INVALID_PARAMS, "transactions must be an array"));
        };
        let mut extra = Vec::new();
        for v in arr {
            let s = v.as_str().ok_or_else(|| {
                rpc_error(ERR_INVALID_PARAMS, "transactions entries must be hex or txid")
            })?;
            // Core: 64-hex → Txid::FromHex first; miss → not in mempool (-5).
            if s.len() == 64 {
                if let Ok(tid) = parse_hash32_display(s) {
                    let txid = Txid::from_byte_array(tid);
                    if let Some(tx) = mempool.get_tx(&txid) {
                        extra.push(tx);
                        continue;
                    }
                    return Err(rpc_error(
                        ERR_INVALID_ADDRESS_OR_KEY,
                        format!("Transaction {s} not in mempool."),
                    ));
                }
            }
            match decode_tx_hex(s) {
                Some(tx) => extra.push(tx),
                None => {
                    return Err(rpc_error(
                        ERR_DESERIALIZATION,
                        format!(
                            "Transaction decode failed for {s}. Make sure the tx has at least one input."
                        ),
                    ));
                }
            }
        }
        Ok(extra)
    })
    .await?;
    // Core assembles an empty block (`use_mempool = false`) before it adds
    // the given transactions. A rejected list returns above and must not
    // replace the last assembly.
    chain.note_block_assembled(0, 0);
    if !submit {
        let block = rbitcoin_net::off_pool_budgeted(move || {
            chain
                .assemble_block_to_script(script, extra)
                .map_err(|e| generateblock_validity_error(&submit_reject_reason(&e)))
        })
        .await?;
        return Ok(json!({
            "hash": block.block_hash().to_string(),
            "hex": serialize_hex(&block),
        }));
    }
    let extra_for_err = extra.clone();
    let hashes = chain
        .generate_to_script_for_rpc_async(1, script, extra, false)
        .await
        .map_err(|e| {
            generateblock_missing_input_error(&submit_reject_reason(&e), &extra_for_err)
        })?;
    let hash = hashes
        .first()
        .ok_or_else(|| rpc_error(ERR_MISC, "generateblock produced no block"))?;
    Ok(json!({ "hash": hash.to_string() }))
}

/// Core reads the count with `getInt<int>`, and `generateBlocks` mines
/// nothing for a count at or below zero.
fn generate_count(params: &RpcParams, name: &str) -> Result<u32, Value> {
    Ok(params.req_core_int::<i32>(0, name)?.max(0) as u32)
}

/// Core `generateblock` after `TestBlockValidity`: `-25 TestBlockValidity failed: <reason>`.
///
/// A single submitted transaction whose inputs are not coins names that
/// transaction. Core's `CheckTxInputs` clause is the functional proxy's,
/// not this message.
#[doc(hidden)]
fn generateblock_missing_input_error(e: &str, extra: &[Transaction]) -> Value {
    let s = e.strip_prefix("consensus: ").unwrap_or(e);
    if extra.len() == 1 && s.contains("bad-txns-inputs-missingorspent") {
        let txid = extra[0].compute_txid();
        return rpc_error(
            ERR_VERIFY_ERROR,
            format!(
                "TestBlockValidity failed: bad-txns-inputs-missingorspent in transaction {txid}"
            ),
        );
    }
    generateblock_validity_error(e)
}

/// A `generate*` failure: `-1` with the reject reason, or with Core's
/// `CreateNewBlock` text when the next block's time is past the future limit.
fn generate_error(reason: &str) -> Value {
    if reason == "time-too-new" {
        return rpc_error(ERR_MISC, CREATE_TIME_TOO_NEW);
    }
    rpc_error(ERR_MISC, reason)
}

/// Core `generateblock` after `TestBlockValidity`: `-25 TestBlockValidity failed: <reason>`.
/// A time past the future limit fails earlier, in `CreateNewBlock`.
pub fn generateblock_validity_error(e: &str) -> Value {
    let s = e.strip_prefix("consensus: ").unwrap_or(e);
    let s = s.strip_prefix("protocol: ").unwrap_or(s);
    if s.contains("time-too-new") {
        return generate_error("time-too-new");
    }
    for needle in [
        "bad-txns-inputs-missingorspent",
        "bad-txns-duplicate",
        "bad-txns-nonfinal",
        "bad-txns-in-belowout",
        "bad-cb-missing",
        "bad-blk-length",
        "bad-diffbits",
        "time-too-old",
        "bad-txnmrklroot",
    ] {
        if s.contains(needle) {
            return rpc_error(
                ERR_VERIFY_ERROR,
                format!("TestBlockValidity failed: {needle}"),
            );
        }
    }
    rpc_error(ERR_VERIFY_ERROR, format!("TestBlockValidity failed: {s}"))
}

/// Core `generateblock` output: descriptor first, then address (not bare hex).
pub fn parse_generateblock_output(output: &str) -> Result<ScriptBuf, Value> {
    let invalid = || {
        rpc_error(
            ERR_INVALID_ADDRESS_OR_KEY,
            "Error: Invalid address or descriptor",
        )
    };
    if output.contains('(') {
        if output.contains("/*") {
            return Err(rpc_error(
                ERR_INVALID_PARAMETER,
                "Ranged descriptor not accepted. Maybe pass through deriveaddresses first?",
            ));
        }
        if let Some(s) = parse_raw_descriptor(output) {
            return Ok(s);
        }
        if let Some(s) = parse_addr_descriptor(output) {
            return Ok(s);
        }
        if let Some(s) = parse_combo_descriptor(output) {
            return Ok(s);
        }
        if let Some(s) = parse_wrapped_multi(output) {
            return Ok(s);
        }
        let has_xpub = output.contains("tpub")
            || output.contains("xpub")
            || output.contains("tprv")
            || output.contains("xprv");
        if has_xpub && (output.contains('\'') || output.contains("h/") || output.contains("h)")) {
            return Err(rpc_error(
                ERR_INVALID_ADDRESS_OR_KEY,
                "Cannot derive script without private keys",
            ));
        }
        return Err(invalid());
    }
    parse_address(output).map_err(|_| invalid())
}

#[doc(hidden)]
pub const GENERATE_REPLACED: &str =
    "generate\n\nhas been replaced by the -generate cli option. Refer to -help for more information.\n";

/// MiniWallet uses `raw(HEX)#checksum`. Not a full descriptor language.
pub fn parse_raw_descriptor(desc: &str) -> Option<ScriptBuf> {
    let bare = desc.split('#').next()?.trim();
    let inner = bare.strip_prefix("raw(")?.strip_suffix(")")?;
    let bytes = rbitcoin_primitives::hex_decode(inner).ok()?;
    Some(ScriptBuf::from_bytes(bytes))
}

/// `addr(bech32)#checksum` — same script as the bare address.
pub fn parse_addr_descriptor(desc: &str) -> Option<ScriptBuf> {
    let bare = desc.split('#').next()?.trim();
    let inner = bare.strip_prefix("addr(")?.strip_suffix(")")?;
    decode_output_script(inner).ok()
}

/// Core `combo(pubkey)` for `generateblock`: compressed → P2WPKH, else P2PKH.
pub fn parse_combo_descriptor(desc: &str) -> Option<ScriptBuf> {
    let bare = desc.split('#').next()?.trim();
    let inner = bare.strip_prefix("combo(")?.strip_suffix(")")?;
    let pk = PublicKey::from_str(inner).ok()?;
    Some(match pk.wpubkey_hash() {
        Ok(hash) => ScriptBuf::new_p2wpkh(&hash),
        Err(_) => ScriptBuf::new_p2pkh(&pk.pubkey_hash()),
    })
}

/// `sh(multi(...))` / `wsh(multi(...))` / `sh(wsh(multi(...)))` → scriptPubKey.
pub fn parse_wrapped_multi(desc: &str) -> Option<ScriptBuf> {
    let bare = desc.split('#').next()?.trim();
    let (wrap_sh, wrap_wsh, inner) = if let Some(rest) = bare.strip_prefix("sh(wsh(") {
        (true, true, rest.strip_suffix("))")?)
    } else if let Some(rest) = bare.strip_prefix("sh(") {
        (true, false, rest.strip_suffix(")")?)
    } else {
        let rest = bare.strip_prefix("wsh(")?;
        (false, true, rest.strip_suffix(")")?)
    };
    let multi = inner.strip_prefix("multi(")?.strip_suffix(")")?;
    let mut parts = multi.split(',');
    let nrequired: usize = parts.next()?.parse().ok()?;
    let mut pks = Vec::new();
    for p in parts {
        pks.push(PublicKey::from_str(p).ok()?);
    }
    let mut b = Builder::new().push_int(nrequired as i64);
    for pk in &pks {
        b = b.push_key(pk);
    }
    let redeem = b
        .push_int(pks.len() as i64)
        .push_opcode(bitcoin::opcodes::all::OP_CHECKMULTISIG)
        .into_script();
    let spk = if wrap_sh && wrap_wsh {
        redeem.as_script().to_p2wsh().as_script().to_p2sh()
    } else if wrap_sh {
        redeem.as_script().to_p2sh()
    } else {
        redeem.as_script().to_p2wsh()
    };
    Some(spk)
}

pub fn parse_output_descriptor(desc: &str) -> Result<ScriptBuf, Value> {
    if let Some(s) = parse_raw_descriptor(desc) {
        return Ok(s);
    }
    if let Some(s) = parse_addr_descriptor(desc) {
        return Ok(s);
    }
    if let Some(s) = parse_combo_descriptor(desc) {
        return Ok(s);
    }
    if let Some(s) = parse_wrapped_multi(desc) {
        return Ok(s);
    }
    decode_output_script(desc)
}

pub fn mockscheduler(ctx: &RpcContext, params: &RpcParams) -> Result<Value, Value> {
    params.reject_unknown(&["delta_seconds"])?;
    let delta = params.req_u64(0, "delta_seconds")?;
    if delta > 0 {
        ctx.mempool.rebroadcast_unbroadcast();
    }
    Ok(Value::Null)
}

pub fn setmocktime(ctx: &RpcContext, params: &RpcParams) -> Result<Value, Value> {
    params.reject_unknown(&["timestamp"])?;
    let raw = params.req(0, "timestamp")?;
    let ts = mocktime_i64(raw)?;
    ctx.chain.clock.set_mock(ts);
    ctx.peers.set_mock_clocks(&ctx.mempool, ts as u64);
    Ok(Value::Null)
}

pub fn mocktime_i64(v: &Value) -> Result<i64, Value> {
    let n = match v {
        Value::Number(n) => n,
        _ => {
            return Err(rpc_error(
                ERR_INVALID_PARAMETER,
                "timestamp must be an integer",
            ));
        }
    };
    let i = n
        .as_i64()
        .or_else(|| n.as_u64().and_then(|u| i64::try_from(u).ok()));
    let Some(i) = i else {
        return Err(rpc_error(
            ERR_INVALID_PARAMETER,
            "timestamp must be an integer",
        ));
    };
    if !(0..=9_223_372_036).contains(&i) {
        return Err(rpc_error(
            ERR_INVALID_PARAMETER,
            format!("Mocktime must be in the range [0, 9223372036], not {i}."),
        ));
    }
    Ok(i)
}
