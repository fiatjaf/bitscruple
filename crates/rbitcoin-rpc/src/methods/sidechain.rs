//! Methods that only a scruple sidechain has.

use super::*;
use bitcoin::hashes::Hash;
use rbitcoin_scruple::Node;

fn node(ctx: &RpcContext) -> Result<&Arc<Node>, Value> {
    ctx.scruple
        .as_ref()
        .ok_or_else(|| rpc_error(ERR_MISC, "this node does not follow a scruple node"))
}

fn failed(e: String) -> Value {
    rpc_error(ERR_MISC, e)
}

/// Mining needs a merge-mining proof, so Bitcoin's own ways to do it can't work.
pub fn refuse_bitcoin_mining(ctx: &RpcContext) -> Result<(), Value> {
    if ctx.scruple.is_none() {
        return Ok(());
    }
    Err(rpc_error(
        ERR_MISC,
        "this chain is merge-mined with scruple: use createauxblock or bitscruple-miner",
    ))
}

pub fn createauxblock(ctx: &RpcContext, params: &RpcParams) -> Result<Value, Value> {
    params.reject_unknown(&["address"])?;
    let node = node(ctx)?;
    let script = mine::decode_output_script(params.req_str(0, "address")?)?;
    node.create_aux_block(script).map_err(failed)
}

pub async fn submitauxblock_async(ctx: &RpcContext, params: &RpcParams) -> Result<Value, Value> {
    params.reject_unknown(&["block_hash", "proof"])?;
    let node = Arc::clone(node(ctx)?);
    let hash = params.req_str(0, "block_hash")?.to_string();
    let proof = params.req_str(1, "proof")?.to_string();
    let block = rbitcoin_net::off_pool(move || node.complete_aux_block(&hash, &proof))
        .await
        .map_err(failed)?;
    let hex = bitcoin::consensus::encode::serialize_hex(&block);
    mine::submit_block_hex(ctx, hex).await
}

pub fn getauxproof(ctx: &RpcContext, params: &RpcParams) -> Result<Value, Value> {
    params.reject_unknown(&["blockhash"])?;
    let hash = parse_hash32_display(params.req_str(0, "blockhash")?)?;
    node(ctx)?
        .aux_proof(bitcoin::BlockHash::from_byte_array(hash))
        .map(Value::from)
        .ok_or_else(|| rpc_error(ERR_INVALID_ADDRESS_OR_KEY, "No proof for this block"))
}

pub fn getpeginfo(ctx: &RpcContext, params: &RpcParams) -> Result<Value, Value> {
    params.reject_unknown(&[])?;
    node(ctx)?.peg_info().map_err(failed)
}

pub fn getdepositaddress(ctx: &RpcContext, params: &RpcParams) -> Result<Value, Value> {
    params.reject_unknown(&["address"])?;
    let node = node(ctx)?;
    let script = mine::decode_output_script(params.req_str(0, "address")?)?;
    node.deposit_address(&script).map_err(failed)
}

pub fn getpegoutscript(ctx: &RpcContext, params: &RpcParams) -> Result<Value, Value> {
    params.reject_unknown(&["scruple_address"])?;
    node(ctx)?
        .pegout_script(params.req_str(0, "scruple_address")?)
        .map_err(failed)
}
