//! `Causes`: what each entry caused, folded from every entry's cause (ADR-0063).

use super::{FoldError, next_after};
use crate::{Cause, Entry, Seq};
use aethereal_data::{KindId, KindKey};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// An entry, as what caused it sees it: its position and its kind (ADR-0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Caused {
    /// Its position.
    pub seq: Seq,
    /// The key of its kind.
    pub kind_key: KindKey,
    /// The id of its kind.
    pub kind_id: KindId,
}

/// What each entry caused, and the seeds that nothing in the log did, as of the cursor (ADR-0063).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Causes {
    cursor: Seq,
    seeds: Vec<Caused>,
    caused: BTreeMap<Seq, Vec<Caused>>,
}

impl Causes {
    /// Nothing caused, before the first entry.
    #[must_use]
    pub const fn new() -> Self {
        Self { cursor: Seq::ZERO, seeds: Vec::new(), caused: BTreeMap::new() }
    }

    /// The position of the last entry applied.
    #[must_use]
    pub const fn cursor(&self) -> Seq {
        self.cursor
    }

    /// Applies `entry`, the one after the cursor, under what caused it. An entry caused by one that is not before it is
    /// refused, and a refused entry leaves the fold as it was.
    pub fn apply(&mut self, entry: &Entry) -> Result<(), FoldError> {
        let seq = next_after(self.cursor, entry)?;
        let caused = Caused { seq, kind_key: entry.kind_key, kind_id: entry.kind_id };
        match entry.cause {
            Cause::Seed => self.seeds.push(caused),
            Cause::Entry(cause) => {
                // An entry is caused only by one already in the log, so its cause is from 1 up to the cursor.
                let is_entry = cause != Seq::ZERO;
                let is_before = cause < seq;
                if !(is_entry && is_before) {
                    return Err(FoldError::InvalidCause { seq, cause });
                }

                self.caused.entry(cause).or_default().push(caused);
            }
        }

        self.cursor = seq;
        Ok(())
    }

    /// The entries `cause` caused, in order.
    #[must_use]
    pub fn caused_by(&self, cause: Seq) -> &[Caused] {
        self.caused.get(&cause).map_or(&[], Vec::as_slice)
    }

    /// The entries nothing in the log caused, in order.
    #[must_use]
    pub fn seeds(&self) -> &[Caused] {
        &self.seeds
    }
}

impl Default for Causes {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Count, Tally, entry};
    use aethereal_data::Kind;

    /// The `Caused` of a `K` at `seq`.
    fn caused<K: Kind>(seq: u64) -> Caused {
        Caused { seq: Seq::new(seq), kind_key: K::KEY, kind_id: KindId::of::<K>() }
    }

    /// A log of two seeds, the first causing two entries and the second one, which causes another.
    fn log() -> [Entry; 6] {
        [
            entry(1, &Count { value: 1 }, Cause::Seed),
            entry(2, &Tally { value: 2 }, Cause::Entry(Seq::new(1))),
            entry(3, &Count { value: 3 }, Cause::Seed),
            entry(4, &Tally { value: 4 }, Cause::Entry(Seq::new(1))),
            entry(5, &Count { value: 5 }, Cause::Entry(Seq::new(3))),
            entry(6, &Tally { value: 6 }, Cause::Entry(Seq::new(5))),
        ]
    }

    /// The fold of `entries`, in order.
    fn folded(entries: &[Entry]) -> Causes {
        let mut causes = Causes::new();
        for entry in entries {
            assert_eq!(causes.apply(entry), Ok(()), "{entry:?}");
        }
        causes
    }

    #[test]
    fn seeds_and_chains_are_indexed_apart() {
        // Catches a seed filed under entry 0, an entry filed under its own position rather than its cause's, and
        // caused entries out of order.
        let causes = folded(&log());
        assert_eq!(causes.seeds(), [caused::<Count>(1), caused::<Count>(3)]);
        assert_eq!(causes.caused_by(Seq::new(1)), [caused::<Tally>(2), caused::<Tally>(4)]);
        assert_eq!(causes.caused_by(Seq::new(3)), [caused::<Count>(5)]);
        assert_eq!(causes.caused_by(Seq::new(5)), [caused::<Tally>(6)]);
        assert_eq!(causes.caused_by(Seq::new(6)), []);
        assert_eq!(causes.caused_by(Seq::ZERO), []);
        assert_eq!(causes.cursor(), Seq::new(6));
    }

    #[test]
    fn an_entry_out_of_order_changes_nothing() {
        // Catches a fold that applies a gap or a repeat, or files the entry before refusing it.
        let causes = folded(&log()[..3]);
        for seq in [2, 3, 5] {
            let mut refused = causes.clone();
            assert_eq!(
                refused.apply(&entry(seq, &Count { value: 0 }, Cause::Entry(Seq::new(1)))),
                Err(FoldError::OutOfOrder { expected: Seq::new(4), actual: Seq::new(seq) })
            );
            assert_eq!(refused, causes);
        }
    }

    #[test]
    fn a_cause_not_before_the_entry_changes_nothing() {
        // Catches a fold that files an entry under itself, an entry yet to come, or the empty log's position.
        let causes = folded(&log()[..3]);
        for cause in [0, 4, 5] {
            let mut refused = causes.clone();
            assert_eq!(
                refused.apply(&entry(4, &Count { value: 0 }, Cause::Entry(Seq::new(cause)))),
                Err(FoldError::InvalidCause { seq: Seq::new(4), cause: Seq::new(cause) })
            );
            assert_eq!(refused, causes);
        }
    }
}
