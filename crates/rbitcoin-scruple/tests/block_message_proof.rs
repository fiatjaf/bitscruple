//! A merge-mining proof rides in the `block` P2P message on a sidechain.

use std::sync::Arc;

use bitcoin::blockdata::constants::genesis_block;
use bitcoin::p2p::message::NetworkMessage;
use bitcoin::{Block, Network};
use rbitcoin_consensus::fake_scruple::FakeScruple;
use rbitcoin_consensus::sidechain::MAX_PROOF_BYTES;
use rbitcoin_net::codec::{Wire, MAX_PROTOCOL_MESSAGE_LENGTH};
use rbitcoin_net::peers::outbound_msg_bytes;
use rbitcoin_net::v2::{encode_v2_contents, parse_v2_contents};

/// One maximum-size block is 4,000,000 wire bytes. The proof's compact-size
/// length prefix is 3 bytes at `MAX_PROOF_BYTES` (0xfd + u16).
const MAX_BLOCK_WIRE: usize = 4_000_000;
const MAX_PROOF_PREFIX: usize = 3;

fn block_with_wire_len(n: usize) -> Block {
    let mut block = genesis_block(Network::Regtest);
    let mut len = n;
    for _ in 0..6 {
        block.txdata[0].input[0].script_sig = bitcoin::ScriptBuf::from_bytes(vec![0u8; len]);
        let got = block.total_size();
        if got == n {
            return block;
        }
        if got > n {
            len = len.saturating_sub(got - n);
        } else {
            len = len.saturating_add(n - got);
        }
    }
    panic!("wire len {n} landed on {}", block.total_size());
}

/// Encode a `block` message with `proof` attached to `block`, decode it again,
/// and check the block and the proof offered to the sidechain.
fn round_trip(fake: &Arc<FakeScruple>, block: Block, proof: Vec<u8>) -> usize {
    let hash = block.block_hash();
    let wire = Wire {
        sidechain: fake.clone(),
        ..Wire::fake()
    };
    fake.set_proof(hash, proof.clone());
    fake.take_offered();

    let contents = encode_v2_contents(&wire, NetworkMessage::Block(block.clone())).unwrap();
    let prefix = bitcoin::consensus::encode::VarInt(proof.len() as u64).size();
    let payload_len = block.total_size() + prefix + proof.len();
    // One short-id byte, then the payload.
    assert_eq!(contents.len(), 1 + payload_len);

    let frame = parse_v2_contents(&wire, &contents).unwrap();
    assert_eq!(frame.payload_len(), payload_len);
    let decoded = frame.decode();
    assert!(
        matches!(decoded.payload(), NetworkMessage::Block(decoded_block) if *decoded_block == block),
        "decoded block differs"
    );

    let offered = fake.take_offered();
    if proof.is_empty() {
        assert!(offered.is_empty(), "empty proof must not be offered");
    } else {
        assert_eq!(offered, [(hash, proof)]);
    }
    payload_len
}

#[test]
fn block_message_carries_its_proof() {
    let fake = Arc::new(FakeScruple::default());
    let genesis = genesis_block(Network::Regtest);

    // A proof travels after the block.
    round_trip(&fake, genesis.clone(), vec![0xab; 64]);

    // No known proof: one zero-length compact-size byte, nothing offered.
    assert_eq!(
        round_trip(&fake, genesis.clone(), Vec::new()),
        genesis.total_size() + 1
    );

    // A maximum-size block plus a maximum-size proof fits the message cap.
    assert_eq!(
        MAX_PROTOCOL_MESSAGE_LENGTH,
        MAX_BLOCK_WIRE + MAX_PROOF_PREFIX + MAX_PROOF_BYTES
    );
    let max_block = block_with_wire_len(MAX_BLOCK_WIRE);
    assert_eq!(max_block.total_size(), MAX_BLOCK_WIRE);
    let payload_len = round_trip(&fake, max_block, vec![0xcd; MAX_PROOF_BYTES]);
    assert_eq!(payload_len, MAX_PROTOCOL_MESSAGE_LENGTH);
}

#[test]
fn outbound_size_includes_the_proof() {
    let genesis = genesis_block(Network::Regtest);
    assert_eq!(
        outbound_msg_bytes(&NetworkMessage::Block(genesis.clone())),
        genesis.total_size() + 1_000
    );
}
