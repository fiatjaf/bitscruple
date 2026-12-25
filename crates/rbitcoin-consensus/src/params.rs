use bitcoin::blockdata::constants;
use bitcoin::consensus::Params as BtcParams;
use bitcoin::hashes::Hash;
use bitcoin::{BlockHash, CompactTarget, Network, Target};

/// Mainnet-style retargeting on regtest at a chosen block time and period.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[doc(hidden)]
pub struct RegtestRetarget {
    /// Bits for heights 1 through the first retarget height, whose period
    /// timespan would otherwise start at the 2011 genesis timestamp.
    pub start_bits: CompactTarget,
    /// Easiest target a retarget may reach. A retarget multiplies the target
    /// by up to four period timespans; this keeps that product in 256 bits.
    pub ceiling: Target,
    /// Hardest target a retarget may reach: the smallest whose hardest step,
    /// `timespan / 4` over `timespan` in integers, is above zero. Below it a
    /// retarget can reach the zero target, which no hash meets.
    pub floor: Target,
}

/// Static chain parameters for validation.
#[derive(Debug, Clone)]
pub struct ChainParams {
    pub network: Network,
    pub genesis_hash: BlockHash,
    /// Core's `ConnectBlock` returns before adding the genesis block's
    /// coinbase to the coin view, so its outputs are never spendable.
    pub genesis_coinbase_txid: [u8; 32],
    pub pow_limit: Target,
    /// rust-bitcoin consensus params (retarget spacing, no_pow_retargeting, …).
    pub btc: BtcParams,
    /// Subsidy halving interval overlay (`None` = network default).
    pub subsidy_halving_overlay: Option<u32>,
    /// Regtest fixed difficulty for every block at height >= 1 (`None` = the
    /// network `pow_limit` bits). `header::apply_regtest_pow_overlay` applies
    /// it on regtest only, from `next_work_bits` and the off-tip header check.
    /// With `regtest_retarget` set it is the start bits of the first period.
    pub regtest_pow_bits_overlay: Option<CompactTarget>,
    /// Regtest retargeting (`None` = Core regtest, which never retargets). Set
    /// by [`ChainParams::apply_regtest_retarget`].
    #[doc(hidden)]
    pub regtest_retarget: Option<RegtestRetarget>,
    /// BIP 54 consensus cleanup. A proposal that Bitcoin hasn't activated, so no
    /// network has it.
    pub enforce_bip54: bool,
    /// Hashstone: the P2MR (BIP 360) and leaf version 0xc2 (bip-tapscript-c2)
    /// drafts. Only plain regtest has them.
    pub hashstone: bool,
    /// Scruple sidechain rules instead of Bitcoin's proof of work and subsidy
    /// (`None` = plain Bitcoin). Set by [`ChainParams::into_sidechain`].
    pub sidechain: Option<crate::sidechain::SidechainParams>,
}

impl ChainParams {
    pub fn for_network(network: rbitcoin_primitives::Network) -> Self {
        match network {
            rbitcoin_primitives::Network::Mainnet => Self::mainnet(),
            rbitcoin_primitives::Network::Regtest => Self::regtest(),
        }
    }

    /// This network's genesis block, with the sidechain's rules.
    pub fn into_sidechain(mut self, sidechain: crate::sidechain::SidechainParams) -> Self {
        self.pow_limit = Target::from_compact(sidechain.max_bits);
        self.btc.max_attainable_target = self.pow_limit;
        self.btc.pow_target_spacing = u64::from(crate::sidechain::BLOCK_TIME_SECS);
        self.btc.no_pow_retargeting = false;
        self.btc.allow_min_difficulty_blocks = false;
        self.hashstone = false;
        self.sidechain = Some(sidechain);
        self
    }

    pub fn regtest() -> Self {
        let mut btc = BtcParams::new(Network::Regtest);
        // rust-bitcoin gives regtest the mainnet two weeks. Core's one day
        // makes the period 144 blocks, where the min-difficulty walk stops
        // and the period-edge time floors apply.
        btc.pow_target_timespan = 24 * 60 * 60;
        Self {
            pow_limit: Target::MAX_ATTAINABLE_REGTEST,
            btc,
            hashstone: true,
            ..Self::mainnet_rules(Network::Regtest)
        }
    }

    pub fn mainnet() -> Self {
        Self::mainnet_rules(Network::Bitcoin)
    }

    fn mainnet_rules(network: Network) -> Self {
        let genesis = constants::genesis_block(network);
        Self {
            network,
            genesis_hash: genesis.block_hash(),
            genesis_coinbase_txid: genesis.txdata[0].compute_txid().to_byte_array(),
            pow_limit: Target::MAX_ATTAINABLE_MAINNET,
            btc: BtcParams::new(network),
            subsidy_halving_overlay: None,
            regtest_pow_bits_overlay: None,
            regtest_retarget: None,
            enforce_bip54: false,
            hashstone: false,
            sidechain: None,
        }
    }

    /// True for the genesis coinbase txid, which is never a coin.
    #[inline]
    pub fn is_genesis_coinbase(&self, txid: &[u8; 32]) -> bool {
        *txid == self.genesis_coinbase_txid
    }

    pub fn difficulty_adjustment_interval(&self) -> u32 {
        self.btc.difficulty_adjustment_interval() as u32
    }

    pub fn no_pow_retargeting(&self) -> bool {
        self.btc.no_pow_retargeting
    }

    /// BIP 54: `height` is the last block of a difficulty period, whose
    /// timestamp is not before the period's first block.
    pub fn bip54_period_last(&self, height: u32) -> bool {
        let interval = self.difficulty_adjustment_interval();
        self.enforce_bip54 && interval > 1 && height % interval == interval - 1
    }

    /// Height of the difficulty period's first header that the header at
    /// `height` is checked against: the period that just ended at a retarget
    /// height, and with BIP 54 the current period at its last height. `None`
    /// is a height that reads no such header.
    pub fn period_first_height(&self, height: u32) -> Option<u32> {
        if self.sidechain.is_some() {
            // Every block retargets, from the time between its parent and
            // its grandparent. Block 1's parent is Bitcoin's old genesis.
            return (height > 2).then(|| height - 2);
        }
        let interval = self.difficulty_adjustment_interval();
        if self.bip54_period_last(height) {
            return Some(height + 1 - interval);
        }
        if interval == 0 || !height.is_multiple_of(interval) || self.no_pow_retargeting() {
            return None;
        }
        height.checked_sub(interval)
    }

    pub fn allow_min_difficulty_blocks(&self) -> bool {
        self.btc.allow_min_difficulty_blocks
    }

    pub fn subsidy_halving_interval(&self) -> u32 {
        if let Some(n) = self.subsidy_halving_overlay {
            return n.max(1);
        }
        if self.network == Network::Regtest {
            150
        } else {
            210_000
        }
    }

    /// Override the network subsidy halving interval.
    pub fn overlay_subsidy_halving_interval(&mut self, interval: u32) {
        self.subsidy_halving_overlay = Some(interval.max(1));
    }

    /// Coinbase maturity in blocks (Core default).
    pub fn coinbase_maturity(&self) -> u32 {
        100
    }

    /// Fix regtest difficulty at `bits` for every block at height >= 1.
    ///
    /// Refuses other networks, a zero, negative or overflowing target, and a
    /// target not harder than `pow_limit` (a no-op). Not a Bitcoin Core option.
    pub fn apply_regtest_pow_bits(&mut self, bits: u32) -> Result<(), &'static str> {
        if self.network != Network::Regtest {
            return Err("regtest_pow_bits is regtest only");
        }
        let bits = CompactTarget::from_consensus(bits);
        let raw = bits.to_consensus();
        // Core `SetCompact`: 8-bit exponent, then a sign bit and a 23-bit mantissa.
        let exp = raw >> 24;
        let sign = 1u32 << 23;
        let mantissa = raw & (sign - 1);
        let negative = mantissa != 0 && (raw & sign) != 0;
        let overflows = mantissa != 0
            && (exp > 34
                || (mantissa > u32::from(u8::MAX) && exp > 33)
                || (mantissa > u32::from(u16::MAX) && exp > 32));
        if negative || overflows {
            return Err("regtest_pow_bits is negative or overflows");
        }
        let target = Target::from_compact(bits);
        if target == Target::ZERO {
            return Err("regtest_pow_bits target is zero");
        }
        if target >= self.pow_limit {
            return Err("regtest_pow_bits is not harder than the regtest pow limit");
        }
        self.regtest_pow_bits_overlay = Some(bits);
        Ok(())
    }

    /// Retarget regtest difficulty as mainnet does, toward one block per
    /// `block_time` seconds, every `interval` blocks.
    ///
    /// Clears Core regtest's no-retarget and min-difficulty rules. Heights 1
    /// through `interval` carry the [`ChainParams::apply_regtest_pow_bits`]
    /// overlay, or the ceiling bits when it is unset, so apply that first.
    /// Refuses other networks, a zero block time, an interval below 2, a
    /// timespan under 4 seconds or past `u32::MAX`, and an overlay easier
    /// than the ceiling or harder than the floor. Not a Bitcoin Core option.
    pub fn apply_regtest_retarget(
        &mut self,
        block_time: u64,
        interval: u32,
    ) -> Result<(), &'static str> {
        if self.network != Network::Regtest {
            return Err("regtest retargeting is regtest only");
        }
        if block_time == 0 {
            return Err("regtest block time must be greater than zero");
        }
        if interval < 2 {
            return Err("regtest retarget interval must be at least 2");
        }
        let timespan = block_time
            .checked_mul(u64::from(interval))
            .filter(|t| *t <= u64::from(u32::MAX))
            .ok_or("regtest block time times retarget interval is too long")?;
        // Core floors the lower clamp at timespan / 4. At zero, a period with
        // no elapsed time retargets to a zero target that no hash meets.
        if timespan < 4 {
            return Err("regtest block time times retarget interval must be at least 4 seconds");
        }
        let ceiling = retarget_ceiling(timespan);
        let floor = retarget_floor(timespan);
        let start_bits = match self.regtest_pow_bits_overlay {
            Some(bits) if Target::from_compact(bits) >= ceiling => {
                return Err("regtest_pow_bits is easier than the regtest retarget ceiling");
            }
            Some(bits) if Target::from_compact(bits) < floor => {
                return Err("regtest_pow_bits is harder than the regtest retarget floor");
            }
            Some(bits) => bits,
            None => ceiling.to_compact_lossy(),
        };
        self.btc.pow_target_spacing = block_time;
        self.btc.pow_target_timespan = timespan;
        self.btc.no_pow_retargeting = false;
        self.btc.allow_min_difficulty_blocks = false;
        self.btc.max_attainable_target = ceiling;
        self.regtest_retarget = Some(RegtestRetarget {
            start_bits,
            ceiling,
            floor,
        });
        Ok(())
    }

    /// Parse compact bits as hex, `0x` optional (`0x1e0fffff`).
    pub fn parse_regtest_pow_bits(spec: &str) -> Result<u32, &'static str> {
        let hex = spec
            .strip_prefix("0x")
            .or_else(|| spec.strip_prefix("0X"))
            .unwrap_or(spec);
        u32::from_str_radix(hex, 16).map_err(|_| "invalid compact bits (hex, up to 8 digits)")
    }
}

/// Verify height-0 block hash matches params genesis.
pub fn check_genesis_hash(params: &ChainParams, hash: BlockHash) -> bool {
    hash == params.genesis_hash
}

pub fn genesis_block(params: &ChainParams) -> bitcoin::block::Block {
    constants::genesis_block(params.network)
}

/// Largest target `t` with `t * 4 * timespan` at most `2^256 - 1`: that
/// all-ones value divided by `4 * timespan`, one byte of long division at a time.
fn retarget_ceiling(timespan: u64) -> Target {
    let divisor = u128::from(timespan.saturating_mul(4).max(1));
    let mut bytes = [0u8; 32];
    let mut rem = 0u128;
    for byte in &mut bytes {
        rem = (rem << 8) + u128::from(u8::MAX);
        // rem < divisor * 256 here, so the quotient fits a byte.
        *byte = u8::try_from(rem / divisor).unwrap_or(u8::MAX);
        rem %= divisor;
    }
    Target::from_be_bytes(bytes)
}

/// Smallest target whose hardest retarget step, `timespan / 4` over
/// `timespan` in Core's integer arithmetic, is still above zero.
fn retarget_floor(timespan: u64) -> Target {
    let floor = timespan.div_ceil(timespan >> 2);
    let mut bytes = [0u8; 32];
    bytes[24..].copy_from_slice(&floor.to_be_bytes());
    Target::from_be_bytes(bytes)
}
