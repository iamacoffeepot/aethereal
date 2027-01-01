//! Mutable heads: named pointers to artifacts, moved by events (ADR-0063).

mod symbol;

pub use symbol::{Symbol, SymbolError};

use crate::{ErasedRef, Ref};
use aethereal_data::{Kind, Migrate, Plain};
use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::marker::PhantomData;

/// The typed identity of a mutable head: a [`Symbol`] that points at an artifact of kind `K` (ADR-0063).
///
/// A head is not stored or registered: it comes into being with its first [`HeadMoved`], and heads of different kinds
/// may share a symbol without meeting. It moves only to a reference of its own kind:
///
/// ```
/// use aethereal_data::text;
/// use aethereal_bloomery_journal::{Batch, Head, Symbol, Text};
///
/// let mut batch = Batch::new();
/// let Ok(text) = batch.stage(&Text(text!("notes"))) else {
///     panic!("text is staged");
/// };
/// let moved = Head::<Text>::new(Symbol::new("notes")).move_to(text).into_event();
/// assert_eq!(moved.to, text.erase());
/// ```
///
/// ```compile_fail,E0308
/// use aethereal_bloomery_journal::{Batch, Blob, Head, Symbol, Text};
///
/// let mut batch = Batch::new();
/// let Ok(blob) = batch.stage(&Blob(vec![1, 2, 3])) else {
///     panic!("a blob is staged");
/// };
/// let moved = Head::<Text>::new(Symbol::new("x")).move_to(blob);
/// ```
pub struct Head<K> {
    symbol: Symbol,
    kind: PhantomData<fn() -> K>,
}

impl<K> Head<K> {
    /// The head named `symbol` that points at artifacts of kind `K`.
    #[must_use]
    pub const fn new(symbol: Symbol) -> Self {
        Self { symbol, kind: PhantomData }
    }

    /// The head's name.
    #[must_use]
    pub const fn symbol(&self) -> Symbol {
        self.symbol
    }

    /// The intent to move the head to `target`, made an event by [`Move::into_event`].
    pub const fn move_to(&self, target: Ref<K>) -> Move<K> {
        Move { symbol: self.symbol, target }
    }
}

impl<K> Clone for Head<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for Head<K> {}

impl<K> fmt::Debug for Head<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Head").field(&self.symbol).finish()
    }
}

impl<K> PartialEq for Head<K> {
    fn eq(&self, other: &Self) -> bool {
        self.symbol == other.symbol
    }
}

impl<K> Eq for Head<K> {}

impl<K> PartialOrd for Head<K> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<K> Ord for Head<K> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.symbol.cmp(&other.symbol)
    }
}

impl<K> Hash for Head<K> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.symbol.hash(state);
    }
}

/// The intent, not yet appended, to move a [`Head<K>`] to a [`Ref<K>`] (ADR-0063).
#[must_use = "a move is appended only once it is made an event"]
pub struct Move<K> {
    symbol: Symbol,
    target: Ref<K>,
}

impl<K: Kind> Move<K> {
    /// The event that moves the head: the only typed way one is made.
    #[must_use]
    pub const fn into_event(self) -> HeadMoved {
        HeadMoved { symbol: self.symbol, to: self.target.erase() }
    }
}

/// A head moved: the head of `to`'s kind named `symbol` points at `to` from this entry on (ADR-0063).
///
/// It is an event like any other: its `to` cites the artifact as it is written, so appending it needs nothing the
/// journal does not do for every event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.journal.head_moved")]
pub struct HeadMoved {
    /// The head's name.
    pub symbol: Symbol,
    /// The artifact it points at, and its kind.
    pub to: ErasedRef,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::Count;
    use aethereal_data::{Digest, KindId, to_bytes};
    use alloc::vec::Vec;

    #[test]
    fn head_moved_bytes_are_pinned() {
        // Catches a change to the event's fields, their order, or the layout of a symbol or an erased reference: every
        // head in every journal on disk is read back from these bytes.
        // Tripwire: `HeadMoved`'s canonical bytes (ADR-0063).
        let digest = Digest::from_bytes([0xab; 32]);
        let moved = Head::<Count>::new(Symbol::new("main")).move_to(Ref::from_digest(digest)).into_event();
        let mut expected = Vec::new();
        expected.extend_from_slice(&[4, 0, 0, 0]);
        expected.extend_from_slice(b"main");
        expected.extend_from_slice(&Count::KEY.plain_bytes());
        expected.extend_from_slice(&KindId::of::<Count>().plain_bytes());
        expected.extend_from_slice(&[0xab; 32]);
        assert_eq!(to_bytes(&moved), Ok(expected));
    }

    #[test]
    fn head_moved_kind_is_pinned() {
        // Catches a change to the event's name or layout, which orphans every head already recorded.
        // Tripwire: `HeadMoved`'s kind id, which every recorded head move is stored under, its erased reference laid
        // out as a link that names no kind (ADR-0006, ADR-0063), computed from ADR-0006's text by a separate program.
        assert_eq!(KindId::of::<HeadMoved>().plain_bytes(), [25, 110, 194, 123, 170, 226, 47, 80]);
    }
}
