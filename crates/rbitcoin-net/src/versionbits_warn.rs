//! Unknown-versionbits activation warnings (Core `WarningBitsConditionChecker`).
//!
//! Period 2016, threshold 1815 (90%). This node assigns no bit itself. When a completed
//! period has ≥threshold blocks signalling a bit with BIP9 top bits,
//! the next tip reports `Unknown new rules activated (versionbit N)`.

use rbitcoin_consensus::versionbits::signals;
use rbitcoin_primitives::Height;
use rbitcoin_query::Query;
use std::sync::Mutex;

#[doc(hidden)]
/// BIP 323: only bits 0–4 can warn. Bits 5–28 are reserved and stay quiet.
pub const VERSIONBITS_NUM_BITS: i32 = 5;

/// Blocks per period, and how many of them have to signal a bit.
pub const WARN_PERIOD: u32 = 2016;
pub const WARN_THRESHOLD: u32 = 1815;

/// Format Core's unknown-rules warning for `bit`.
pub fn unknown_rules_warning(bit: i32) -> String {
    format!("Unknown new rules activated (versionbit {bit})")
}

/// Unknown bits that reached ACTIVE on the best chain, kept across calls.
///
/// A bit locked in during period `p` is ACTIVE from period `p + 2`, and
/// ACTIVE is final, so each completed period is read once and only periods
/// completed since the last call are read. RAM is a few words; the trade is
/// one header pass per new period instead of 5 passes from genesis per RPC
/// call (≈4.7 s per `getnetworkinfo` at mainnet height 968k).
pub struct UnknownBitsScan {
    /// Periods `0..scanned_periods` are counted.
    pub scanned_periods: u32,
    /// Hash of the last header of the last counted period (reorg check).
    pub boundary: [u8; 32],
    /// Bits that reached the threshold in a counted period.
    pub locked: u32,
}

impl UnknownBitsScan {
    #[doc(hidden)]
    pub const fn new() -> Self {
        Self {
            scanned_periods: 0,
            boundary: [0; 32],
            locked: 0,
        }
    }

    pub fn active_bits(&mut self, query: &Query) -> Vec<i32> {
        let Some(tip) = query.tip_height() else {
            return Vec::new();
        };
        self.advance(query, tip.0, WARN_PERIOD, WARN_THRESHOLD)
    }

    #[doc(hidden)]
    pub fn advance(&mut self, query: &Query, tip: u32, period: u32, threshold: u32) -> Vec<i32> {
        // The most recent completed period is at most LOCKED_IN, not ACTIVE.
        let target = (tip / period).saturating_sub(1);
        if target < self.scanned_periods || !self.boundary_matches(query, period) {
            self.scanned_periods = 0;
            self.boundary = [0; 32];
            self.locked = 0;
        }
        for p in self.scanned_periods..target {
            let mut counts = [0u32; VERSIONBITS_NUM_BITS as usize];
            let first = (p * period).max(1);
            for h in first..(p + 1) * period {
                if let Ok(Some((_, rec))) = query.header_at_height(Height(h)) {
                    for (bit, count) in counts.iter_mut().enumerate() {
                        if signals(rec.version, bit as u8) {
                            *count += 1;
                        }
                    }
                }
            }
            for (bit, count) in counts.iter().enumerate() {
                if *count >= threshold {
                    self.locked |= 1 << bit;
                }
            }
        }
        if target > self.scanned_periods {
            self.scanned_periods = target;
            self.boundary = query
                .header_at_height(Height(period_boundary_height(target, period)))
                .ok()
                .flatten()
                .map_or([0; 32], |(_, rec)| rec.hash);
        }
        (0..VERSIONBITS_NUM_BITS)
            .filter(|bit| (self.locked >> bit) & 1 == 1)
            .collect()
    }

    #[doc(hidden)]
    pub fn boundary_matches(&self, query: &Query, period: u32) -> bool {
        if self.scanned_periods == 0 {
            return true;
        }
        let h = period_boundary_height(self.scanned_periods, period);
        matches!(query.header_at_height(Height(h)), Ok(Some((_, rec))) if rec.hash == self.boundary)
    }
}

/// Last header of a prefix of `periods` counted periods (`periods * period - 1`).
#[doc(hidden)]
pub fn period_boundary_height(periods: u32, period: u32) -> u32 {
    periods * period - 1
}

/// Unknown-version-bit warnings. This is the list `-alertnotify` watches.
pub fn versionbit_warning_strings(query: &Query) -> Vec<String> {
    static SCAN: Mutex<UnknownBitsScan> = Mutex::new(UnknownBitsScan::new());
    SCAN.lock()
        .unwrap_or_else(|e| e.into_inner())
        .active_bits(query)
        .into_iter()
        .map(unknown_rules_warning)
        .collect()
}

/// The standing trust-peer line. Absent when the mode is off, including when
/// a label is passed. It is not a version-bit alert.
pub fn trust_warning_line(query: &Query, trust_who: Option<&str>) -> Option<String> {
    if !query.trust_peer() {
        return None;
    }
    trust_who.map(|who| format!("disagreements from trust-peer {who} are warnings"))
}
