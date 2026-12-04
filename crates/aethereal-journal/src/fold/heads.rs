//! `Heads`: where each head points, folded from its moves (ADR-0063).

use super::{FoldError, next_after};
use crate::{Entry, ErasedRef, Head, HeadMoved, Ref, Seq, Symbol};
use aethereal_data::{Budget, Kind, KindId, KindKey, from_bytes};
use alloc::collections::BTreeMap;
use core::fmt;

/// Where each head points, as of the cursor: folded from every [`HeadMoved`] in the log (ADR-0063).
///
/// A head is keyed by its kind's key and its symbol, so heads of two kinds that share a symbol are two heads, and a
/// head stays bound when its kind's layout changes under the same name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heads {
    cursor: Seq,
    bindings: BTreeMap<(KindKey, Symbol), ErasedRef>,
}

impl Heads {
    /// No head bound, before the first entry.
    #[must_use]
    pub const fn new() -> Self {
        Self { cursor: Seq::ZERO, bindings: BTreeMap::new() }
    }

    /// The position of the last entry applied.
    #[must_use]
    pub const fn cursor(&self) -> Seq {
        self.cursor
    }

    /// Applies `entry`, the one after the cursor: a head move binds its head, and any other entry only moves the
    /// cursor. A refused entry leaves the fold as it was.
    pub fn apply(&mut self, entry: &Entry) -> Result<(), FoldError> {
        let seq = next_after(self.cursor, entry)?;

        if entry.kind_key == HeadMoved::KEY {
            let moved = read_move(seq, entry)?;
            self.bindings.insert((moved.to.kind_key(), moved.symbol), moved.to);
        }

        self.cursor = seq;
        Ok(())
    }

    /// Where `head` points.
    #[must_use]
    pub fn get<K: Kind>(&self, head: &Head<K>) -> HeadBinding<K> {
        let Some(&bound) = self.bindings.get(&(K::KEY, head.symbol())) else {
            return HeadBinding::Unset;
        };

        if bound.kind_id() == KindId::of::<K>() {
            HeadBinding::Current(Ref::from_digest(bound.digest()))
        } else {
            HeadBinding::PriorLayout(bound)
        }
    }
}

impl Default for Heads {
    fn default() -> Self {
        Self::new()
    }
}

/// The head move `entry`, at `seq`, holds: refused when it is written in another layout than this one or its bytes do
/// not read as one.
fn read_move(seq: Seq, entry: &Entry) -> Result<HeadMoved, FoldError> {
    if entry.kind_id != KindId::of::<HeadMoved>() {
        return Err(FoldError::HeadMovedLayout { seq, kind_id: entry.kind_id });
    }

    // A head move is fixed in size, its symbol inline: what reading one charges is at most the move itself.
    from_bytes::<HeadMoved>(&entry.payload, &mut Budget::new(size_of::<HeadMoved>()))
        .map_err(|error| FoldError::MalformedHeadMoved { seq, error })
}

/// Where a head points (ADR-0063).
pub enum HeadBinding<K> {
    /// No move of the head is recorded up to the fold's cursor.
    Unset,
    /// It points at an artifact in `K`'s layout, read directly as a `K`.
    Current(Ref<K>),
    /// It points at an artifact of `K`'s name in an older layout, read by its recorded schema and its fields' names.
    PriorLayout(ErasedRef),
}

impl<K> Clone for HeadBinding<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> Copy for HeadBinding<K> {}

impl<K> fmt::Debug for HeadBinding<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unset => f.write_str("Unset"),
            Self::Current(reference) => f.debug_tuple("Current").field(reference).finish(),
            Self::PriorLayout(reference) => f.debug_tuple("PriorLayout").field(reference).finish(),
        }
    }
}

impl<K> PartialEq for HeadBinding<K> {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Unset, Self::Unset) => true,
            (Self::Current(one), Self::Current(other)) => one == other,
            (Self::PriorLayout(one), Self::PriorLayout(other)) => one == other,
            _ => false,
        }
    }
}

impl<K> Eq for HeadBinding<K> {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Count, CountWide, Tally, entry, reference};
    use crate::{Cause, Symbol};
    use aethereal_data::{DecodeError, to_bytes};
    use alloc::string::String;

    /// The entry at `seq` that moves `head` to `target`.
    fn moved<K: Kind>(seq: u64, head: Head<K>, target: Ref<K>) -> Entry {
        entry(seq, &head.move_to(target).into_event(), Cause::Seed)
    }

    /// The fold of `entries`, in order.
    fn folded(entries: &[Entry]) -> Heads {
        let mut heads = Heads::new();
        for entry in entries {
            assert_eq!(heads.apply(entry), Ok(()), "{entry:?}");
        }
        heads
    }

    const MAIN: Symbol = Symbol::new("main");

    #[test]
    fn heads_of_two_kinds_sharing_a_symbol_are_two_heads() {
        // Catches heads keyed by their symbol alone, so moving one moves the other.
        let count = reference::<Count>(b"count");
        let tally = reference::<Tally>(b"tally");
        let heads = folded(&[moved(1, Head::new(MAIN), count), moved(2, Head::new(MAIN), tally)]);
        assert_eq!(heads.get(&Head::<Count>::new(MAIN)), HeadBinding::Current(count));
        assert_eq!(heads.get(&Head::<Tally>::new(MAIN)), HeadBinding::Current(tally));
    }

    #[test]
    fn the_last_move_wins_including_back_to_an_earlier_artifact() {
        // Catches a fold that keeps the first move, or refuses a move back to an artifact the head pointed at before.
        let first = reference::<Count>(b"first");
        let second = reference::<Count>(b"second");
        let head = Head::<Count>::new(MAIN);
        let heads = folded(&[moved(1, head, first), moved(2, head, second)]);
        assert_eq!(heads.get(&head), HeadBinding::Current(second));
        let mut rolled_back = heads;
        assert_eq!(rolled_back.apply(&moved(3, head, first)), Ok(()));
        assert_eq!(rolled_back.get(&head), HeadBinding::Current(first));
    }

    #[test]
    fn a_head_is_unset_until_moved() {
        // Catches a lookup that answers a head of another symbol, or of the same symbol and another kind.
        let heads = folded(&[moved(1, Head::new(MAIN), reference::<Count>(b"count"))]);
        assert_eq!(heads.get(&Head::<Count>::new(Symbol::new("other"))), HeadBinding::Unset);
        assert_eq!(heads.get(&Head::<Tally>::new(MAIN)), HeadBinding::Unset);
    }

    #[test]
    fn a_head_survives_its_kinds_layout_changing() {
        // Catches heads keyed by kind id, which orphans them when a field is added, and a binding in an old layout
        // handed back typed as the new one.
        let old = reference::<Count>(b"old");
        let new = reference::<CountWide>(b"new");
        let mut heads = folded(&[moved(1, Head::new(MAIN), old)]);
        assert_eq!(heads.get(&Head::<CountWide>::new(MAIN)), HeadBinding::PriorLayout(old.erase()));
        assert_eq!(heads.apply(&moved(2, Head::new(MAIN), new)), Ok(()));
        assert_eq!(heads.get(&Head::<CountWide>::new(MAIN)), HeadBinding::Current(new));
        assert_eq!(heads.get(&Head::<Count>::new(MAIN)), HeadBinding::PriorLayout(new.erase()));
    }

    #[test]
    fn other_entries_move_the_cursor_and_nothing_else() {
        // Catches a fold that reads every entry as a head move, or skips the cursor past entries it does not read.
        let count = reference::<Count>(b"count");
        let heads = folded(&[moved(1, Head::new(MAIN), count), entry(2, &Count { value: 9 }, Cause::Seed)]);
        assert_eq!(heads.cursor(), Seq::new(2));
        assert_eq!(heads.get(&Head::<Count>::new(MAIN)), HeadBinding::Current(count));
    }

    #[test]
    fn an_entry_out_of_order_changes_nothing() {
        // Catches a fold that applies a gap, a repeat, or an entry from before, or moves its cursor or a head before
        // refusing one.
        let head = Head::<Count>::new(MAIN);
        let first = reference::<Count>(b"first");
        let other = reference::<Count>(b"other");
        let heads = folded(&[moved(1, head, first)]);
        for seq in [0, 1, 3] {
            let mut refused = heads.clone();
            assert_eq!(
                refused.apply(&moved(seq, head, other)),
                Err(FoldError::OutOfOrder { expected: Seq::new(2), actual: Seq::new(seq) })
            );
            assert_eq!(refused, heads);
        }
    }

    #[test]
    fn a_malformed_move_changes_nothing() {
        // Catches a fold that moves its cursor past a head move it cannot read, or binds a head from part of one.
        let head = Head::<Count>::new(MAIN);
        let heads = folded(&[moved(1, head, reference::<Count>(b"first"))]);
        let mut truncated = moved(2, head, reference::<Count>(b"second"));
        truncated.payload.pop();
        let mut refused = heads.clone();
        assert_eq!(
            refused.apply(&truncated),
            Err(FoldError::MalformedHeadMoved { seq: Seq::new(2), error: DecodeError::UnexpectedEnd })
        );
        assert_eq!(refused, heads);
    }

    #[test]
    fn a_move_with_a_bad_symbol_changes_nothing() {
        // Catches a fold that reads a head move's symbol without the symbol's own rule.
        let head = Head::<Count>::new(MAIN);
        let heads = folded(&[moved(1, head, reference::<Count>(b"first"))]);
        let mut spaced = moved(2, head, reference::<Count>(b"second"));
        let bad = to_bytes(&String::from("ma n")).unwrap_or_default();
        spaced.payload.splice(..bad.len(), bad);
        let mut refused = heads.clone();
        assert!(matches!(refused.apply(&spaced), Err(FoldError::MalformedHeadMoved { .. })));
        assert_eq!(refused, heads);
    }

    #[test]
    fn a_move_in_another_layout_changes_nothing() {
        // Catches a fold that reads a head move of another layout as this one's bytes.
        let head = Head::<Count>::new(MAIN);
        let heads = folded(&[moved(1, head, reference::<Count>(b"first"))]);
        let mut reshaped = moved(2, head, reference::<Count>(b"second"));
        reshaped.kind_id = KindId::of::<Count>();
        let mut refused = heads.clone();
        assert_eq!(
            refused.apply(&reshaped),
            Err(FoldError::HeadMovedLayout { seq: Seq::new(2), kind_id: KindId::of::<Count>() })
        );
        assert_eq!(refused, heads);
    }
}
