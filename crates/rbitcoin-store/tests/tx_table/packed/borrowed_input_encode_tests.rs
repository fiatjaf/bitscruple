use rbitcoin_primitives::Fk;
use rbitcoin_store::compact::input_flags;
use rbitcoin_store::tx_table::packed::*;
use rbitcoin_store::tx_table::{OutputRecord, TxRecord};
use rbitcoin_store::StoreError;

fn witness_refs(items: &[Vec<u8>]) -> Vec<&[u8]> {
    items.iter().map(|i| i.as_slice()).collect()
}

fn assert_matches(rec: &InputRecord, secret: Option<&rbitcoin_store::store_secret::StoreSecret>) {
    let wit = witness_refs(&rec.witness);
    let mut owned = Vec::new();
    encode_seqsigwit_with_secret(std::slice::from_ref(rec), &mut owned, secret);
    let mut from_wire = Vec::new();
    encode_wire_seqsigwit_input(
        rec.sequence,
        rec.script_sig.as_slice(),
        wit.iter().copied(),
        &mut from_wire,
        secret,
    );
    assert_eq!(owned, from_wire);
    let upper = seqsigwit_input_len_upper(rec.script_sig.len(), wit.iter().map(|i| i.len()));
    let mut plain = Vec::new();
    rec.encode_into(&mut plain);
    assert!(upper >= plain.len());
    assert_eq!(upper, rec.encoded_len());
}

#[test]
fn borrowed_input_encode_matches_record() {
    let secret = rbitcoin_store::store_secret::StoreSecret::from_bytes([0x5au8; 32]);
    let cases = [
        InputRecord::coinbase(u32::MAX, vec![0x01, 0x02], vec![]),
        InputRecord::coinbase(1, vec![], vec![vec![0x00; 32]]),
        InputRecord {
            prev_txid: [0u8; 32],
            parent: InputParent::Prevout {
                create_fk: Fk(9),
                vout: 3,
            },
            sequence: 0xffff_fffe,
            script_sig: vec![0xab; 40],
            witness: vec![],
        },
        InputRecord {
            prev_txid: [0u8; 32],
            parent: InputParent::Prevout {
                create_fk: Fk(9),
                vout: 1,
            },
            sequence: u32::MAX,
            script_sig: vec![],
            witness: vec![vec![0x30; 70], vec![0x21; 33]],
        },
        InputRecord {
            prev_txid: [0u8; 32],
            parent: InputParent::Prevout {
                create_fk: Fk(4),
                vout: 0,
            },
            sequence: 7,
            script_sig: vec![0x16, 0x00, 0x14],
            witness: vec![vec![0x30; 71], vec![0x21; 33], vec![0x51]],
        },
    ];
    for rec in &cases {
        assert_matches(rec, None);
        assert_matches(rec, Some(&secret));
    }
}

/// One scripted output makes both adds in the estimate a different total.
#[test]
fn packed_len_pins_outs_estimate() {
    let tx = TxRecord {
        txid: [0x11; 32],
        version: 1,
        locktime: 0,
        input_count: 0,
        output_count: 1,
    };
    let outs = vec![OutputRecord::unspent(50_000, vec![0x51])];
    let expect = 16 + TxRecord::BODY_META_LEN + outs[0].encoded_len();
    let pin = std::sync::Arc::new((tx, outs));
    assert_eq!(pin.packed_outs_est(), expect);
}

/// Script 3 and witness items 71, 33, and 1. The bound is not the encoded size.
#[test]
fn packed_len_pins_seqsigwit_upper() {
    let upper = seqsigwit_input_len_upper(3, [71usize, 33, 1].into_iter());
    assert_eq!(upper, 175);
}

/// Four bytes stops one short of a sequence.
#[test]
fn packed_len_pins_short_sequence() {
    let short = vec![
        input_flags::PREV_ON_INPUTS | input_flags::EMPTY_SCRIPT | input_flags::EMPTY_WITNESS,
        1,
        2,
        3,
    ];
    match InputRecord::decode_at(&short) {
        Err(StoreError::Corrupt("input sequence truncated")) => {}
        other => panic!("{other:?}"),
    }
}
