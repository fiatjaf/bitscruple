use rbitcoin_consensus::params::*;

/// Core `CRegTestParams`: a one-day target timespan at ten-minute spacing, so
/// a difficulty period is 144 blocks. It never retargets.
#[test]
fn regtest_difficulty_period_is_144_blocks_like_core() {
    let p = ChainParams::regtest();
    assert_eq!(p.btc.pow_target_timespan, 24 * 60 * 60);
    assert_eq!(p.btc.pow_target_spacing, 10 * 60);
    assert_eq!(p.difficulty_adjustment_interval(), 144);
    assert!(p.no_pow_retargeting());
    assert!(p.allow_min_difficulty_blocks());
}

#[test]
fn regtest_pow_bits_overlay_is_regtest_only_and_bounded() {
    let limit = 0x207f_ffff;
    let mut p = ChainParams::regtest();
    assert_eq!(p.regtest_pow_bits_overlay, None);
    p.apply_regtest_pow_bits(0x200f_ffff).unwrap();
    assert_eq!(
        p.regtest_pow_bits_overlay,
        Some(bitcoin::CompactTarget::from_consensus(0x200f_ffff))
    );
    for bits in [
        limit,       // the pow limit itself is a no-op
        0x2100_ffff, // easier than the limit
        0x207f_ffff + 1,
        0x0000_0000, // zero mantissa
        0x0300_0000,
        0x0100_3456, // shifts to a zero target
        0x2080_0001, // negative
        0x0280_0002, // negative, low bit clear
        0x2300_0001, // overflow
    ] {
        let mut p = ChainParams::regtest();
        assert!(p.apply_regtest_pow_bits(bits).is_err(), "{bits:#x}");
        assert_eq!(p.regtest_pow_bits_overlay, None);
    }
    let mut other = ChainParams::mainnet();
    assert!(other.apply_regtest_pow_bits(0x1d00_ffff).is_err());
    assert_eq!(other.regtest_pow_bits_overlay, None);

    assert_eq!(
        ChainParams::parse_regtest_pow_bits("0x1f7fffff"),
        Ok(0x1f7f_ffff)
    );
    assert_eq!(
        ChainParams::parse_regtest_pow_bits("1F7fffff"),
        Ok(0x1f7f_ffff)
    );
    for bad in ["", "0x", "zz", "0x123456789", "-1"] {
        assert!(ChainParams::parse_regtest_pow_bits(bad).is_err(), "{bad}");
    }
    assert_eq!(ChainParams::parse_regtest_pow_bits("0x1"), Ok(1));
}

/// SetCompact's overflow and sign checks are not the same reject as "easier
/// than the pow limit". The boundary values sit on one side of each compare.
#[test]
fn regtest_pow_bits_names_overflow_separately_from_the_pow_limit() {
    let err = |bits: u32| {
        let mut p = ChainParams::regtest();
        p.apply_regtest_pow_bits(bits).unwrap_err().to_string()
    };
    let not_harder = "regtest_pow_bits is not harder than the regtest pow limit";
    let overflows = "regtest_pow_bits is negative or overflows";
    let ok = |bits: u32| {
        let mut p = ChainParams::regtest();
        p.apply_regtest_pow_bits(bits)
            .expect("harder than the pow limit");
    };
    // Exponent 34, mantissa 1: 2^248, under the regtest limit. `exp > 34`
    // becoming `>=` calls this an overflow.
    ok(0x2200_0001);
    // Exponent 33, mantissa 256: still under the limit. `exp > 33` becoming
    // `==` or `>=` calls this an overflow.
    ok(0x2100_0100);
    // Exponent 33, mantissa 0xffff is above the regtest limit and is not an
    // overflow. `mantissa > u16::MAX` becoming `>=` calls it an overflow.
    assert_eq!(err(0x2100_ffff), not_harder);
    assert_eq!(err(0x2300_0001), overflows);
    assert_eq!(err(0x2200_00ff), not_harder);
    assert_eq!(err(0x2101_0000), overflows);
    assert_eq!(err(0x2200_0100), overflows);
    assert_eq!(err(0x2080_0000), "regtest_pow_bits target is zero");
}

#[test]
fn regtest_retarget_ceiling_is_all_ones_over_four_timespans() {
    let mut params = ChainParams::regtest();
    params.apply_regtest_retarget(1, 4).unwrap();
    let mut ceiling = [0xffu8; 32];
    ceiling[0] = 0x0f;
    assert_eq!(
        params.regtest_retarget.unwrap().ceiling.to_be_bytes(),
        ceiling
    );
}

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
        p2mr_active: false,
        tapscript_c2_active: false,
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
            p2mr_active: true,
            ..none
        },
        ScriptVerifyFlags {
            tapscript_c2_active: true,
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

#[test]
fn networks_are_mainnet_and_regtest() {
    use rbitcoin_primitives::Network;
    for (network, expected) in [
        (Network::Mainnet, bitcoin::Network::Bitcoin),
        (Network::Regtest, bitcoin::Network::Regtest),
    ] {
        let params = ChainParams::for_network(network);
        assert_eq!(params.network, expected);
        assert!(check_genesis_hash(&params, params.genesis_hash));
        assert_eq!(genesis_block(&params).block_hash(), params.genesis_hash);
        assert_eq!(params.coinbase_maturity(), 100);
        assert!(!params.enforce_bip54);
    }
    assert!(!ChainParams::mainnet().no_pow_retargeting());
    assert!(!ChainParams::mainnet().allow_min_difficulty_blocks());
}

/// Nothing activates: every block has the same rules, and those are all that
/// Bitcoin's mainnet has. The drafts it doesn't have are on plain regtest only.
#[test]
fn every_soft_fork_is_on_and_drafts_are_not() {
    use rbitcoin_consensus::block::ScriptVerifyFlags;
    use rbitcoin_consensus::sidechain::SidechainParams;

    let sidechain = |params: ChainParams| {
        params.into_sidechain(SidechainParams {
            magic: *b"test",
            initial_bits: bitcoin::CompactTarget::from_consensus(0x1e0f_ffff),
            max_bits: bitcoin::CompactTarget::from_consensus(0x1f7f_ffff),
        })
    };
    for (params, drafts) in [
        (ChainParams::mainnet(), false),
        (ChainParams::regtest(), true),
        (sidechain(ChainParams::mainnet()), false),
        (sidechain(ChainParams::regtest()), false),
    ] {
        let flags = ScriptVerifyFlags::consensus(&params);
        for (name, on) in [
            ("bip16", flags.bip16_active),
            ("bip65", flags.bip65_active),
            ("bip66", flags.bip66_active),
            ("bip112", flags.bip112_active),
            ("bip147", flags.null_dummy),
            ("segwit", flags.witness_active),
            ("taproot", flags.taproot_active),
        ] {
            assert!(on, "{name} on {:?}", params.network);
        }
        assert_eq!(flags.p2mr_active, drafts);
        assert_eq!(flags.tapscript_c2_active, drafts);
    }
}

/// Mempool admission's unconfirmed rule set is a superset of a block's, so
/// evidence captured once covers it. A flag turned off that a block needs is
/// not covered, and the same holds for non-script consensus tx rules such as
/// BIP 54.
#[test]
fn tx_rules_unconfirmed_covers_block_rules() {
    use rbitcoin_consensus::TxRules;

    for params in [ChainParams::mainnet(), ChainParams::regtest()] {
        for enforce_bip54 in [false, true] {
            let params = ChainParams {
                enforce_bip54,
                ..params.clone()
            };
            assert!(TxRules::from_chain(&params).covers(&TxRules::for_block(&params)));
        }
    }

    let off = TxRules::unconfirmed(false, false);
    let on = TxRules::unconfirmed(true, false);
    assert!(on.covers(&off), "drafts-on checks imply drafts-off rules");
    assert!(
        !off.covers(&on),
        "drafts-off evidence cannot cover drafts-on"
    );
    let bip54 = TxRules::unconfirmed(true, true);
    assert!(
        !on.covers(&bip54),
        "unchecked BIP 54 evidence is not covered"
    );
    assert!(bip54.covers(&on), "BIP 54 checks imply the plain rules");
}
