//! BIP9 version bits. No deployment uses them here: every soft fork is active
//! from the first block. They still tell when others signal for a new one.

/// The version of new blocks, which signals for nothing.
pub const VERSIONBITS_TOP_BITS: i32 = 0x2000_0000;
pub const VERSIONBITS_TOP_MASK: i32 = 0xE000_0000_u32 as i32;

/// Whether a block of this version signals for `bit`.
#[must_use]
pub const fn signals(version: i32, bit: u8) -> bool {
    version & VERSIONBITS_TOP_MASK == VERSIONBITS_TOP_BITS && (version >> bit) & 1 == 1
}
