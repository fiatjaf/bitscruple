use rbitcoin_consensus::versionbits::{signals, VERSIONBITS_TOP_BITS};

/// Core `VersionBitsConditionChecker::Condition`: the bit counts only under
/// the BIP9 top bits, so a pre-BIP9 version with the bit set does not signal.
#[test]
fn a_bit_signals_only_under_the_top_bits() {
    let v = VERSIONBITS_TOP_BITS | (1 << 27);
    assert!(signals(v, 27));
    assert!(!signals(v, 26));
    assert!(!signals(VERSIONBITS_TOP_BITS, 27));
    assert!(!signals(0x6000_0000 | (1 << 27), 27));
    assert!(!signals(1 << 27, 27));
}
