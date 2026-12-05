//! `Depths`: how deep in causes each entry is, folded from every entry's cause, so a reactor reacting to what reactors
//! made is stopped once the chain runs past its bound (ADR-0065, §4).
//!
//! The journal's [`Causes`](aethereal_mobius_journal::Causes) indexes each entry by its cause, the way forward; a depth is the
//! way back, so it is folded here as each entry is read.

use aethereal_data::Plain;
use aethereal_mobius_journal::{Cause, Entry, FoldError, Seq};
use alloc::collections::BTreeMap;

/// How many causes stand behind each entry: none behind a seed, and one more than behind its cause behind any other.
/// Only entries with a cause are kept.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct Depths {
    cursor: Seq,
    caused: BTreeMap<Seq, u32>,
}

impl Depths {
    /// Nothing folded.
    pub const fn new() -> Self {
        Self { cursor: Seq::ZERO, caused: BTreeMap::new() }
    }

    /// Folds `entry`, the one after the last folded.
    pub fn apply(&mut self, entry: &Entry) -> Result<(), FoldError> {
        let seq = entry.follows(self.cursor)?;
        if let Cause::Entry(cause) = entry.cause {
            self.caused.insert(seq, self.depth(cause).saturating_add(1));
        }
        self.cursor = seq;

        Ok(())
    }

    /// How many causes stand behind the entry at `seq`.
    pub fn depth(&self, seq: Seq) -> u32 {
        self.caused.get(&seq).copied().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Note, entry};

    #[test]
    fn an_entry_is_one_deeper_than_its_cause_and_a_seed_is_at_the_top() {
        // Catches a depth counted from the entry before rather than the cause, or a seed counted as caused, which would
        // stop a reactor reacting to entries no reactor made.
        let mut depths = Depths::new();
        for (seq, cause) in
            [(1, Cause::Seed), (2, Cause::Entry(Seq::new(1))), (3, Cause::Seed), (4, Cause::Entry(Seq::new(2)))]
        {
            assert_eq!(depths.apply(&entry(seq, &Note { text: 0 }, cause)), Ok(()));
        }
        assert_eq!([1, 2, 3, 4].map(|seq| depths.depth(Seq::new(seq))), [0, 1, 0, 2]);
    }
}
