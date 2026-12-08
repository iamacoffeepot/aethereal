//! `Cursors`: how far each reactor has reacted, folded from its [`ReactorAdvanced`] entries (ADR-0065, §2).
//!
//! As the journal's and the programs' folds are, it is computed from `&Entry` alone, one entry at a time, in order: it
//! holds the position of the last entry it applied, and applies only the entry right after it. An entry it refuses
//! leaves it as it was.

use crate::{ReactorAdvanced, ReactorName};
use aethereal_bloomery_journal::{Entry, Seq};
use aethereal_data::{Budget, DecodeError, Kind, KindId, KindKey, Plain, from_bytes};
use alloc::collections::BTreeMap;
use core::error::Error;
use core::fmt;

/// The position of the last entry each reactor reacted to, as of the cursor (ADR-0065).
///
/// A reaction commits its [`ReactorAdvanced`] with its intents, so what is folded here is exactly what was reacted to:
/// after a restart, an entry at or before a reactor's position is not reacted to again. A position only moves forward:
/// a later entry naming an earlier one leaves it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct Cursors {
    cursor: Seq,
    reached: BTreeMap<ReactorName, Seq>,
}

impl Cursors {
    /// Nothing reacted to, before the first entry.
    #[must_use]
    pub const fn new() -> Self {
        Self { cursor: Seq::ZERO, reached: BTreeMap::new() }
    }

    /// The position of the last entry applied.
    #[must_use]
    pub const fn cursor(&self) -> Seq {
        self.cursor
    }

    /// Applies `entry`, the one after the cursor: a [`ReactorAdvanced`] moves its reactor's position forward, and any
    /// other entry only moves the cursor. A refused entry leaves the fold as it was.
    pub fn apply(&mut self, entry: &Entry) -> Result<(), FoldError> {
        let seq = entry.follows(self.cursor)?;

        if entry.kind_key == ReactorAdvanced::KEY {
            let ReactorAdvanced { reactor, through } = read::<ReactorAdvanced>(seq, entry)?;
            let reached = self.reached.entry(reactor).or_insert(through);
            *reached = (*reached).max(through);
        }

        self.cursor = seq;
        Ok(())
    }

    /// The position of the last entry `reactor` reacted to: none when it has reacted to none.
    #[must_use]
    pub fn get(&self, reactor: &ReactorName) -> Option<Seq> {
        self.reached.get(reactor).copied()
    }
}

impl Default for Cursors {
    fn default() -> Self {
        Self::new()
    }
}

/// The event of kind `K` that `entry`, at `seq` and of `K`'s name, holds: refused when it is written in another layout
/// than `K`'s, or its bytes do not read as one.
fn read<K: Kind + Plain>(seq: Seq, entry: &Entry) -> Result<K, FoldError> {
    if entry.kind_id != KindId::of::<K>() {
        return Err(FoldError::Layout { seq, kind_key: K::KEY, kind_id: entry.kind_id });
    }

    // An advance is fixed in size, its name inline: what reading one charges is at most the event.
    from_bytes::<K>(&entry.payload, &mut Budget::new(size_of::<K>())).map_err(|error| FoldError::Malformed {
        seq,
        kind_key: K::KEY,
        error,
    })
}

/// Why [`Cursors`] refused an entry, leaving its cursor and state as they were (ADR-0065).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldError {
    /// The entry is not the one after the cursor, or no entry follows it.
    Order(aethereal_bloomery_journal::FoldError),
    /// The entry is a reactor event written in a layout this fold does not read.
    Layout {
        /// The entry's position.
        seq: Seq,
        /// The key of its kind.
        kind_key: KindKey,
        /// The layout it is written in.
        kind_id: KindId,
    },
    /// The entry is a reactor event whose bytes do not read as one.
    Malformed {
        /// The entry's position.
        seq: Seq,
        /// The key of its kind.
        kind_key: KindKey,
        /// Why its bytes do not read.
        error: DecodeError,
    },
}

impl fmt::Display for FoldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Order(error) => error.fmt(f),
            Self::Layout { seq, kind_key, kind_id } => write!(
                f,
                "entry {} is a reactor event {:02x?} in an unknown layout {:02x?}",
                seq.value(),
                kind_key.plain_bytes(),
                kind_id.plain_bytes()
            ),
            Self::Malformed { seq, kind_key, error } => write!(
                f,
                "entry {} is a reactor event {:02x?} that does not read: {error}",
                seq.value(),
                kind_key.plain_bytes()
            ),
        }
    }
}

impl Error for FoldError {}

impl From<aethereal_bloomery_journal::FoldError> for FoldError {
    fn from(error: aethereal_bloomery_journal::FoldError) -> Self {
        Self::Order(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Note, entry};
    use aethereal_bloomery_journal::Cause;

    const REVIEW: ReactorName = ReactorName::new("review");
    const MERGE: ReactorName = ReactorName::new("merge");

    /// The advance of `reactor` through `through`, at `seq`.
    fn advanced(seq: u64, reactor: ReactorName, through: u64) -> Entry {
        entry(seq, &ReactorAdvanced { reactor, through: Seq::new(through) }, Cause::Entry(Seq::new(through)))
    }

    /// The fold of `entries`, in order.
    fn folded(entries: &[Entry]) -> Cursors {
        let mut cursors = Cursors::new();
        for entry in entries {
            assert_eq!(cursors.apply(entry), Ok(()), "{entry:?}");
        }
        cursors
    }

    #[test]
    fn each_reactor_keeps_the_furthest_entry_it_advanced_through() {
        // Catches a fold that keys positions by anything but the reactor, so one reactor's advance skips another's
        // entries, or one that takes the last advance read, so an advance named out of order moves a reactor back and
        // it reacts twice.
        let cursors = folded(&[
            entry(1, &Note { text: 1 }, Cause::Seed),
            advanced(2, REVIEW, 1),
            entry(3, &Note { text: 3 }, Cause::Seed),
            advanced(4, REVIEW, 3),
            advanced(5, MERGE, 1),
            advanced(6, REVIEW, 1),
        ]);
        assert_eq!(cursors.get(&REVIEW), Some(Seq::new(3)));
        assert_eq!(cursors.get(&MERGE), Some(Seq::new(1)));
        assert_eq!(cursors.get(&ReactorName::new("absent")), None);
        assert_eq!(cursors.cursor(), Seq::new(6));
    }

    #[test]
    fn an_advance_in_another_layout_or_out_of_order_changes_nothing() {
        // Catches a fold that reads an advance of another layout as this one, moving a reactor it misread, or applies
        // an entry that does not follow its cursor.
        let cursors = folded(&[entry(1, &Note { text: 1 }, Cause::Seed)]);
        let mut refused = cursors.clone();
        let mut wide = entry(2, &Note { text: 2 }, Cause::Seed);
        wide.kind_key = ReactorAdvanced::KEY;
        assert_eq!(
            refused.apply(&wide),
            Err(FoldError::Layout { seq: Seq::new(2), kind_key: ReactorAdvanced::KEY, kind_id: wide.kind_id })
        );
        assert!(matches!(refused.apply(&advanced(3, REVIEW, 1)), Err(FoldError::Order(_))));
        assert_eq!(refused, cursors);
    }
}
