use bitcoin::script::Script;
use bitcoin::{Amount, OutPoint};
use rbitcoin_consensus::script::interpreter::*;
use rbitcoin_consensus::script::stack_item::StackItem;

/// Every opcode that copies or moves an item leaves the pushed bytes where
/// the script has them: the stack holds the address of the push, not a copy.
#[test]
fn stack_opcodes_do_not_copy_pushed_bytes() {
    const PUSH: usize = 520;
    let tx = rbitcoin_consensus::testutil::tx_v2(
        vec![rbitcoin_consensus::testutil::tx_in_out_max(OutPoint::null())],
        vec![rbitcoin_consensus::testutil::op_true_out(1)],
    );
    let cases: [(&str, &[u8], usize); 15] = [
        ("push", &[], 6),
        ("TOALT FROMALT", &[0x6b, 0x6c], 6),
        ("2DUP", &[0x6e], 8),
        ("3DUP", &[0x6f], 9),
        ("2OVER", &[0x70], 8),
        ("2ROT", &[0x71], 6),
        ("2SWAP", &[0x72], 6),
        ("IFDUP", &[0x73], 7),
        ("DUP", &[0x76], 7),
        ("NIP", &[0x77], 5),
        ("OVER", &[0x78], 7),
        ("PICK", &[0x55, 0x79], 7),
        ("ROLL", &[0x55, 0x7a], 6),
        ("ROT SWAP", &[0x7b, 0x7c], 6),
        ("TUCK", &[0x7d], 7),
    ];
    for (name, ops, depth) in cases {
        let mut bytes = Vec::new();
        for fill in 1..=6u8 {
            bytes.extend([0x4d, 0x08, 0x02]);
            bytes.extend([fill; PUSH]);
        }
        bytes.extend(ops);
        let script = Script::from_bytes(&bytes);
        let ctx = EvalContext::new(&tx, 0, Amount::from_sat(1), script, SigVersion::TapScript);
        let mut stack = Vec::new();
        eval_script(script, &mut stack, &ctx).expect(name);
        assert_eq!(stack.len(), depth, "{name}");
        for item in &stack {
            let push = (usize::from(item[0]) - 1) * (3 + PUSH) + 3;
            assert_eq!(item.len(), PUSH, "{name}");
            assert_eq!(item.as_ptr(), bytes[push..].as_ptr(), "{name}: copied");
        }
    }
}

/// Each hash of an item, first and repeated, equals the digest of its bytes.
#[test]
fn item_hashes_match_their_digests() {
    use bitcoin::hashes::{hash160, ripemd160, sha1, sha256, sha256d, Hash};
    let tx = rbitcoin_consensus::testutil::tx_v2(
        vec![rbitcoin_consensus::testutil::tx_in_out_max(OutPoint::null())],
        vec![rbitcoin_consensus::testutil::op_true_out(1)],
    );
    type Digest = fn(&[u8]) -> Vec<u8>;
    let ops: [(u8, Digest); 5] = [
        (0xa6, |b| ripemd160::Hash::hash(b).to_byte_array().to_vec()),
        (0xa7, |b| sha1::Hash::hash(b).to_byte_array().to_vec()),
        (0xa8, |b| sha256::Hash::hash(b).to_byte_array().to_vec()),
        (0xa9, |b| hash160::Hash::hash(b).to_byte_array().to_vec()),
        (0xaa, |b| sha256d::Hash::hash(b).to_byte_array().to_vec()),
    ];
    for len in [1usize, 520] {
        let items = [vec![1u8; len], vec![2u8; len]];
        // Hash both items with every opcode, twice, onto the altstack.
        let mut bytes = Vec::new();
        let mut expected = Vec::new();
        for _ in 0..2 {
            for (op, digest) in ops {
                // 2DUP H TOALT H TOALT
                bytes.extend([0x6e, op, 0x6b, op, 0x6b]);
                expected.extend([digest(&items[1]), digest(&items[0])]);
            }
        }
        bytes.extend([0x6d]);
        bytes.extend([0x6c; 20]);
        expected.reverse();
        let script = Script::from_bytes(&bytes);
        let ctx = EvalContext::new(&tx, 0, Amount::from_sat(1), script, SigVersion::TapScript);
        let mut stack = items.iter().map(|i| StackItem::borrowed(i)).collect();
        eval_script(script, &mut stack, &ctx).expect("hashes");
        let got: Vec<Vec<u8>> = stack.iter().map(|item| item.to_vec()).collect();
        assert_eq!(got, expected, "{len}-byte items");
    }
}
