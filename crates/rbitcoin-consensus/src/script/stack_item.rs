//! One element of the script stack.

use std::ops::Deref;
use std::rc::Rc;

use bitcoin::hashes::{ripemd160, Hash};
use rbitcoin_primitives::{scriptnum_encode_array, SCRIPTNUM_ENCODE_MAX};

use super::crypto;

/// Holds every opcode result but a 32-byte digest.
const INLINE_MAX: usize = 22;
const _: () = assert!(SCRIPTNUM_ENCODE_MAX <= INLINE_MAX);
/// `OP_ROLL` shifts up to 999 of these, so an item stays as small as a `Vec`.
const _: () = assert!(size_of::<StackItem<'_>>() == size_of::<Vec<u8>>());

/// An immutable script stack element.
///
/// No opcode edits an element or builds one longer than 32 bytes. A longer
/// element is therefore always a witness item or a script push, and borrows
/// the transaction for `'a`. A clone copies at most 24 bytes, never a
/// long item's bytes.
#[derive(Clone, Debug)]
pub struct StackItem<'a>(Repr<'a>);

#[derive(Clone, Debug)]
enum Repr<'a> {
    Borrowed(&'a [u8]),
    Inline { len: u8, bytes: [u8; INLINE_MAX] },
    Digest32(Rc<[u8; 32]>),
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum HashOp {
    Ripemd160,
    Sha1,
    Sha256,
    Hash160,
    Hash256,
}

/// The three hashes that read an item. Every hash opcode is built from them.
trait BaseHashes {
    fn ripemd160(&self) -> [u8; 20];
    fn sha1(&self) -> [u8; 20];
    fn sha256(&self) -> [u8; 32];

    fn digest(&self, op: HashOp) -> StackItem<'static> {
        match op {
            HashOp::Ripemd160 => StackItem::digest20(self.ripemd160()),
            HashOp::Sha1 => StackItem::digest20(self.sha1()),
            HashOp::Sha256 => StackItem::digest32(self.sha256()),
            HashOp::Hash160 => StackItem::digest20(self.sha256().ripemd160()),
            HashOp::Hash256 => StackItem::digest32(self.sha256().sha256()),
        }
    }
}

impl BaseHashes for [u8] {
    fn ripemd160(&self) -> [u8; 20] {
        ripemd160::Hash::hash(self).to_byte_array()
    }

    fn sha1(&self) -> [u8; 20] {
        crypto::sha1(self)
    }

    fn sha256(&self) -> [u8; 32] {
        crypto::sha256(self)
    }
}

impl<'a> StackItem<'a> {
    pub(crate) const EMPTY: Self = Self(Repr::Borrowed(&[]));
    pub(crate) const ONE: Self = Self(Repr::Borrowed(&[1]));

    /// A witness item or a script push.
    #[inline]
    #[doc(hidden)]
    pub fn borrowed(bytes: &'a [u8]) -> Self {
        Self(Repr::Borrowed(bytes))
    }

    #[inline]
    pub(crate) fn boolean(value: bool) -> Self {
        if value {
            Self::ONE
        } else {
            Self::EMPTY
        }
    }

    #[inline]
    pub(crate) fn number(value: i64) -> Self {
        let (encoded, len) = scriptnum_encode_array(value);
        Self::inline(encoded, len)
    }

    pub(crate) fn hash(&self, op: HashOp) -> Self {
        self.deref().digest(op)
    }

    /// Core `CastToBool`.
    pub(crate) fn is_true(&self) -> bool {
        bitcoin::script::read_scriptbool(self)
    }

    fn digest20(digest: [u8; 20]) -> Self {
        Self::inline(digest, 20)
    }

    fn digest32(digest: [u8; 32]) -> Self {
        Self(Repr::Digest32(Rc::new(digest)))
    }

    /// The first `len` bytes of `src`. The copy is `N` bytes, a constant.
    #[inline]
    fn inline<const N: usize>(src: [u8; N], len: usize) -> Self {
        let mut bytes = [0; INLINE_MAX];
        bytes[..N].copy_from_slice(&src);
        Self(Repr::Inline {
            len: len as u8,
            bytes,
        })
    }
}

impl PartialEq for StackItem<'_> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Deref for StackItem<'_> {
    type Target = [u8];

    #[inline]
    fn deref(&self) -> &[u8] {
        match &self.0 {
            Repr::Borrowed(bytes) => bytes,
            Repr::Inline { len, bytes } => &bytes[..usize::from(*len)],
            Repr::Digest32(digest) => digest.as_slice(),
        }
    }
}
