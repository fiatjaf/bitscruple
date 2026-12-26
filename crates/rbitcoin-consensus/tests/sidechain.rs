//! The sidechain rules that need nothing from scruple.

use bitcoin::address::Address;
use bitcoin::{CompactTarget, Network, ScriptBuf, Target};
use rbitcoin_consensus::sidechain::{
    deposit_destination, deposit_script, next_bits, withdrawal, withdrawal_script, MainRef,
    DEFAULT_BLOCK_TIME_SECS as BLOCK_TIME, HALF_LIFE_BLOCKS,
};

const SPACING: i64 = BLOCK_TIME as i64;
const HALF_LIFE_SECS: i64 = HALF_LIFE_BLOCKS * SPACING;

fn initial_bits() -> CompactTarget {
    CompactTarget::from_consensus(0x1e0f_ffff)
}

fn max_bits() -> CompactTarget {
    CompactTarget::from_consensus(0x1f7f_ffff)
}

fn ratio(new: CompactTarget, old: CompactTarget) -> f64 {
    Target::from_compact(old).difficulty_float() / Target::from_compact(new).difficulty_float()
}

#[test]
fn difficulty_follows_the_solve_time() {
    let bits = initial_bits();
    assert_eq!(next_bits(BLOCK_TIME, max_bits(), bits, SPACING), bits);
    for (late, expected) in [
        (HALF_LIFE_SECS, 2.0),
        (-HALF_LIFE_SECS, 0.5),
        (HALF_LIFE_SECS / 2, 2f64.sqrt()),
        (3 * HALF_LIFE_SECS, 8.0),
        (-10 * HALF_LIFE_SECS, 1.0 / 1024.0),
    ] {
        let next = next_bits(BLOCK_TIME, max_bits(), bits, SPACING + late);
        let got = ratio(next, bits);
        assert!((got / expected - 1.0).abs() < 1e-3, "{late}: {got}");
    }
}

#[test]
fn difficulty_stays_in_range() {
    for solve_time in [i64::from(u32::MAX), 1 << 40] {
        let bits = next_bits(BLOCK_TIME, max_bits(), initial_bits(), solve_time);
        assert_eq!(bits, max_bits());
    }
    let mut bits = initial_bits();
    for _ in 0..50 {
        bits = next_bits(BLOCK_TIME, max_bits(), bits, -i64::from(u32::MAX));
        assert_ne!(Target::from_compact(bits), Target::ZERO);
    }
    // And it recovers from there.
    for _ in 0..50 {
        bits = next_bits(BLOCK_TIME, max_bits(), bits, i64::from(u32::MAX));
    }
    assert_eq!(bits, max_bits());
}

/// A block with a false timestamp only borrows from the next one.
#[test]
fn false_timestamps_cancel_out() {
    let honest = (0..20).fold(initial_bits(), |bits, _| {
        next_bits(BLOCK_TIME, max_bits(), bits, SPACING)
    });
    let lying = (0..20).fold(initial_bits(), |bits, i| {
        let lie = if i % 2 == 0 { 7_000 } else { -7_000 };
        next_bits(BLOCK_TIME, max_bits(), bits, SPACING + lie)
    });
    let drift = ratio(lying, honest);
    assert!((drift - 1.0).abs() < 1e-2, "{drift}");
}

#[test]
fn every_depositable_address_fits_in_32_bytes() {
    let address = |s: &str| {
        let address: Address<_> = s.parse().unwrap();
        address
            .require_network(Network::Bitcoin)
            .unwrap()
            .script_pubkey()
    };
    for s in [
        "bc1p5cyxnuxmeuwuvkwfem96lqzszd02n6xdcjrs20cac6yqjjwudpxqkedrcr",
        "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4",
        "1BvBMSEYstWetqTFn5Au4m4GFg7xJaNVN2",
        "3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy",
    ] {
        let script = address(s);
        let destination = deposit_destination(&script).unwrap();
        assert_eq!(deposit_script(&destination), script, "{s}");
    }
    let p2wsh = address("bc1qrp33g0q5c5txsp9arysrx4k6zdkfs4nce4xj0gdcccefvpysxf3qccfmv3");
    assert_eq!(deposit_destination(&p2wsh), None);
    // Whatever somebody writes there, the block has to be able to pay it.
    for destination in [[0u8; 32], [0xff; 32]] {
        assert!(deposit_script(&destination).is_p2tr());
    }
    let mut unknown_kind =
        deposit_destination(&address("3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy")).unwrap();
    unknown_kind[11] = 3;
    let script = deposit_script(&unknown_kind);
    assert!(script.is_p2tr());
    assert_eq!(deposit_destination(&script), Some(unknown_kind));
}

/// The CLI, and wallets that want to peg out by themselves, build this script.
#[test]
fn withdrawal_is_an_op_return_with_the_scruple_address() {
    let script = withdrawal_script(1, &[7; 32]);
    let expected = [&[0x6a, 40], &b"scruple"[..], &[1], &[7; 32]].concat();
    assert_eq!(script.as_bytes(), expected);
    assert!(script.is_op_return());
    assert_eq!(withdrawal(script.as_bytes()), Some((1, [7; 32])));

    let mut long = expected.clone();
    long.push(0);
    let mut other_tag = expected.clone();
    other_tag[2] = b'S';
    let mut other_push = expected.clone();
    other_push[1] = 39;
    let mut pushdata1 = expected.clone();
    pushdata1.insert(1, 0x4c);
    for script in [
        long,
        other_tag,
        other_push,
        pushdata1,
        expected[..41].to_vec(),
    ] {
        assert_eq!(withdrawal(&script), None, "{script:02x?}");
    }
}

#[test]
fn segwit_addresses_have_their_own_prefix() {
    use rbitcoin_consensus::address::{decode, encode, AddressError};
    for address in [
        "bs1qw508d6qejxtdg4y5r3zarvary0c5xw7k6ahq9u",
        "1BvBMSEYstWetqTFn5Au4m4GFg7xJaNVN2",
        "3J98t1WpEZ73CNmQviecrnyiWrnqRhWNLy",
    ] {
        let script = decode(address).unwrap();
        assert_eq!(encode(&script).unwrap(), address);
    }
    let taproot = ScriptBuf::from_bytes([&[0x51, 0x20], &[7u8; 32][..]].concat());
    let address = encode(&taproot).unwrap();
    assert!(address.starts_with("bs1p"), "{address}");
    assert_eq!(decode(&address), Ok(taproot.clone()));
    assert_eq!(decode(&address.to_uppercase()), Ok(taproot));
    // The same script on Bitcoin, and an address of its test networks.
    for other in [
        "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4",
        "mipcBbFg9gMiCh81Kj8tqqdgoZub1ZJRfn",
    ] {
        assert_eq!(decode(other), Err(AddressError::WrongNetwork), "{other}");
    }
    for invalid in [
        "",
        "bs1",
        "bs1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4",
        "hello",
    ] {
        assert_eq!(decode(invalid), Err(AddressError::Invalid));
    }
    assert_eq!(encode(&withdrawal_script(1, &[7; 32])), None);
}

#[test]
fn main_ref_follows_the_height_in_the_coinbase() {
    use bitcoin::blockdata::constants::genesis_block;
    let mut block = genesis_block(Network::Bitcoin);
    assert_eq!(MainRef::of(&block), None);
    let main_ref = MainRef {
        height: 123_456,
        hash: [5; 32],
    };
    for height in [1, 16, 17, 127, 128, 255, 256, 65_535, 8_388_608] {
        let mut script = main_ref.coinbase_script(height).into_bytes();
        // The miner's own bytes.
        script.extend([9; 20]);
        block.txdata[0].input[0].script_sig = ScriptBuf::from_bytes(script);
        assert_eq!(MainRef::of(&block), Some(main_ref), "{height}");
    }
}

#[test]
fn the_block_time_scales_the_difficulty_rule() {
    let bits = initial_bits();
    for block_time in [1, 30, BLOCK_TIME] {
        let time = i64::from(block_time);
        let next = |solve_time| next_bits(block_time, max_bits(), bits, solve_time);
        assert_eq!(next(time), bits, "{block_time}");
        // As late as 36 blocks take: twice as easy, however long that is.
        assert_eq!(
            next(time + HALF_LIFE_BLOCKS * time),
            next_bits(BLOCK_TIME, max_bits(), bits, SPACING + HALF_LIFE_SECS),
            "{block_time}"
        );
        assert_ne!(next(0), bits, "{block_time}");
    }
}
