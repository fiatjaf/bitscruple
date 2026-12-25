//! A merge-mining proof rides in the `block` P2P message on a sidechain.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use bitcoin::blockdata::constants::genesis_block;
use bitcoin::p2p::message::NetworkMessage;
use bitcoin::p2p::Magic;
use bitcoin::{Block, BlockHash, CompactTarget, Network};
use rbitcoin_consensus::sidechain::{self, Sidechain, MAX_PROOF_BYTES};
use rbitcoin_consensus::ConsensusError;
use rbitcoin_net::codec::MAX_PROTOCOL_MESSAGE_LENGTH;
use rbitcoin_net::peers::outbound_msg_bytes;
use rbitcoin_net::v2::{encode_v2_contents, parse_v2_contents};

/// One maximum-size block is 4,000,000 wire bytes. The proof's compact-size
/// length prefix is 3 bytes at `MAX_PROOF_BYTES` (0xfd + u16).
const MAX_BLOCK_WIRE: usize = 4_000_000;
const MAX_PROOF_PREFIX: usize = 3;

#[derive(Default)]
struct FakeSidechain {
    stored: Mutex<HashMap<BlockHash, Vec<u8>>>,
    offered: Mutex<Vec<(BlockHash, Vec<u8>)>>,
}

impl Sidechain for FakeSidechain {
    fn offer_proof(&self, hash: BlockHash, proof: &[u8]) {
        self.offered.lock().unwrap().push((hash, proof.to_vec()));
    }

    fn proof(&self, hash: BlockHash) -> Option<Vec<u8>> {
        self.stored.lock().unwrap().get(&hash).cloned()
    }

    fn check_pow(&self, _headers: &[(BlockHash, CompactTarget)]) -> bool {
        true
    }

    fn withdrawal_ok(&self, _version: u8, _sat: u64) -> bool {
        true
    }

    fn check_block(&self, _block: &Block, _fees: i64) -> Result<(), ConsensusError> {
        Ok(())
    }
}

fn fake() -> Arc<FakeSidechain> {
    static FAKE: OnceLock<Arc<FakeSidechain>> = OnceLock::new();
    FAKE.get_or_init(|| {
        let fake = Arc::new(FakeSidechain::default());
        let installed: Arc<dyn Sidechain> = fake.clone();
        assert!(sidechain::install(installed));
        fake
    })
    .clone()
}

fn magic() -> Magic {
    Magic::from(Network::Regtest)
}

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
fn round_trip(fake: &FakeSidechain, block: Block, proof: Vec<u8>) -> usize {
    let hash = block.block_hash();
    fake.stored.lock().unwrap().insert(hash, proof.clone());
    fake.offered.lock().unwrap().clear();

    let contents = encode_v2_contents(NetworkMessage::Block(block.clone())).unwrap();
    let prefix = bitcoin::consensus::encode::VarInt(proof.len() as u64).size();
    let payload_len = block.total_size() + prefix + proof.len();
    // One short-id byte, then the payload.
    assert_eq!(contents.len(), 1 + payload_len);

    let frame = parse_v2_contents(magic(), &contents).unwrap();
    assert_eq!(frame.payload_len(), payload_len);
    let decoded = frame.decode();
    assert!(
        matches!(decoded.payload(), NetworkMessage::Block(decoded_block) if *decoded_block == block),
        "decoded block differs"
    );

    let offered = fake.offered.lock().unwrap().clone();
    if proof.is_empty() {
        assert!(offered.is_empty(), "empty proof must not be offered");
    } else {
        assert_eq!(offered, [(hash, proof)]);
    }
    payload_len
}

#[test]
fn block_message_carries_its_proof() {
    let fake = fake();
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
    let _fake = fake();
    let genesis = genesis_block(Network::Regtest);
    assert_eq!(
        outbound_msg_bytes(&NetworkMessage::Block(genesis.clone())),
        genesis.total_size() + 1_000
    );
}
