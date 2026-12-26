use rbitcoin_consensus::params::*;

/// Every script flag is monotone: turning it on can only add checks, so a
/// checker with any single required flag missing does not cover it.
#[test]
fn script_verify_flags_covers_requires_every_flag() {
    use rbitcoin_consensus::block::ScriptVerifyFlags;

    let none = ScriptVerifyFlags {
        bip65_active: false,
        bip112_active: false,
        bip66_active: false,
        bip16_active: false,
        taproot_active: false,
        minimal_if: false,
        nullfail: false,
        low_s: false,
        strictenc: false,
        null_dummy: false,
        minimal_data: false,
        witness_pubkeytype: false,
        witness_active: false,
        discourage_upgradable_witness: false,
        const_scriptcode: false,
        cleanstack: false,
    };
    let one_of = [
        ScriptVerifyFlags {
            bip65_active: true,
            ..none
        },
        ScriptVerifyFlags {
            bip112_active: true,
            ..none
        },
        ScriptVerifyFlags {
            bip66_active: true,
            ..none
        },
        ScriptVerifyFlags {
            bip16_active: true,
            ..none
        },
        ScriptVerifyFlags {
            taproot_active: true,
            ..none
        },
        ScriptVerifyFlags {
            minimal_if: true,
            ..none
        },
        ScriptVerifyFlags {
            nullfail: true,
            ..none
        },
        ScriptVerifyFlags {
            low_s: true,
            ..none
        },
        ScriptVerifyFlags {
            strictenc: true,
            ..none
        },
        ScriptVerifyFlags {
            null_dummy: true,
            ..none
        },
        ScriptVerifyFlags {
            minimal_data: true,
            ..none
        },
        ScriptVerifyFlags {
            witness_pubkeytype: true,
            ..none
        },
        ScriptVerifyFlags {
            witness_active: true,
            ..none
        },
        ScriptVerifyFlags {
            discourage_upgradable_witness: true,
            ..none
        },
        ScriptVerifyFlags {
            const_scriptcode: true,
            ..none
        },
        ScriptVerifyFlags {
            cleanstack: true,
            ..none
        },
    ];
    for (i, req) in one_of.iter().enumerate() {
        assert!(!none.covers(req), "flag {i} must be covered");
        assert!(req.covers(&none), "extra flag {i} is monotone");
        assert!(req.covers(req), "reflexive flag {i}");
    }
    assert!(none.covers(&none));
}

/// Mempool admission's unconfirmed rule set is a superset of a block's, so
/// evidence captured once covers it. A flag turned off that a block needs is
/// not covered, and the same holds for non-script consensus tx rules such as
/// BIP 54.
#[test]
fn tx_rules_unconfirmed_covers_block_rules() {
    use rbitcoin_consensus::TxRules;

    for enforce_bip54 in [false, true] {
        let mut params = ChainParams::fake();
        params.enforce_bip54 = enforce_bip54;
        assert!(TxRules::from_chain(&params).covers(&TxRules::for_block(&params)));
    }

    let on = TxRules::unconfirmed(false);
    let bip54 = TxRules::unconfirmed(true);
    assert!(
        !on.covers(&bip54),
        "unchecked BIP 54 evidence is not covered"
    );
    assert!(bip54.covers(&on), "BIP 54 checks imply the plain rules");
}

#[test]
fn chains_start_from_bitcoins_genesis_block() {
    let fake = ChainParams::fake();
    let params = ChainParams::new(
        fake.magic,
        fake.initial_bits,
        fake.max_bits,
        fake.block_time,
        fake.sidechain.clone(),
    );
    let bitcoin = bitcoin::constants::genesis_block(bitcoin::Network::Bitcoin);
    assert_eq!(genesis_block(&params), bitcoin);
    assert!(check_genesis_hash(&params, bitcoin.block_hash()));
    assert!(!check_genesis_hash(&params, bitcoin.header.prev_blockhash));
    assert_eq!(params.coinbase_maturity(), 100);
    assert!(!params.enforce_bip54);
}

/// Nothing activates: every block has the same rules, and those are all that
/// Bitcoin's mainnet has.
#[test]
fn every_soft_fork_is_on() {
    let flags = rbitcoin_consensus::block::ScriptVerifyFlags::consensus();
    for (name, on) in [
        ("bip16", flags.bip16_active),
        ("bip65", flags.bip65_active),
        ("bip66", flags.bip66_active),
        ("bip112", flags.bip112_active),
        ("bip147", flags.null_dummy),
        ("segwit", flags.witness_active),
        ("taproot", flags.taproot_active),
    ] {
        assert!(on, "{name}");
    }
}
