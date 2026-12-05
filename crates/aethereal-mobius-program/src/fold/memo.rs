//! `Memo`: the result each program's run on each input made, folded from its transitions (ADR-0064, §3).

use super::{FoldError, read};
use crate::{ProgramRef, Transition};
use aethereal_data::{Kind, Plain};
use aethereal_mobius_journal::{Entry, ErasedRef, Seq};
use alloc::collections::BTreeMap;

/// The result of the first [`Transition`] of each program on each input, and its position, as of the cursor
/// (ADR-0064).
///
/// The first is kept, and a later transition of the same program and input leaves it: a pure run makes the same result
/// each time, so the first stands for every later one, and the position a [`Memoized`](crate::Memoized) names it by
/// stays the same however many run after it. A program's reference is its bundle's digest and an input's its kind and
/// digest, so a change to either is another key. A [`Fault`](crate::Fault) is never kept, so a failed run is run again.
///
/// Every transition is folded, of any program: whether its program is pure, which its bundle's manifest says, is the
/// asker's to check before it reuses a result.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct Memo {
    cursor: Seq,
    /// Each program's results, by its input.
    results: BTreeMap<ProgramRef, BTreeMap<ErasedRef, (Seq, ErasedRef)>>,
}

impl Memo {
    /// Nothing run, before the first entry.
    #[must_use]
    pub const fn new() -> Self {
        Self { cursor: Seq::ZERO, results: BTreeMap::new() }
    }

    /// The position of the last entry applied.
    #[must_use]
    pub const fn cursor(&self) -> Seq {
        self.cursor
    }

    /// Applies `entry`, the one after the cursor: a transition keeps its result, unless one of its program and input is
    /// kept, and any other entry only moves the cursor. A refused entry leaves the fold as it was.
    pub fn apply(&mut self, entry: &Entry) -> Result<(), FoldError> {
        let seq = entry.follows(self.cursor)?;

        if entry.kind_key == Transition::KEY {
            let Transition { program, input, result } = read::<Transition>(seq, entry)?;
            self.results.entry(program).or_default().entry(input).or_insert((seq, result));
        }

        self.cursor = seq;
        Ok(())
    }

    /// The position of the transition that ran `program` on `input`, and the result it made.
    #[must_use]
    pub fn get(&self, program: &ProgramRef, input: ErasedRef) -> Option<(Seq, ErasedRef)> {
        self.results.get(program).and_then(|results| results.get(&input)).copied()
    }
}

impl Default for Memo {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Doubled, entry, number, program};
    use crate::{Fault, FaultReason, Memoized, Requested};
    use aethereal_mobius_journal::Cause;
    use alloc::string::String;

    /// A request of `program` on `input` at `seq`, then what answered it.
    fn requested(seq: u64, program: ProgramRef, input: ErasedRef) -> Entry {
        entry(seq, &Requested { program, input }, Cause::Seed)
    }

    /// A transition at `seq` of `program` on `input`, caused by `request`.
    fn transition(seq: u64, request: u64, program: ProgramRef, input: ErasedRef, result: ErasedRef) -> Entry {
        entry(seq, &Transition { program, input, result }, Cause::Entry(Seq::new(request)))
    }

    /// The fold of `entries`, in order.
    fn folded(entries: &[Entry]) -> Memo {
        let mut memo = Memo::new();
        for entry in entries {
            assert_eq!(memo.apply(entry), Ok(()), "{entry:?}");
        }
        memo
    }

    #[test]
    fn the_first_transition_of_a_program_and_input_is_kept() {
        // Catches a memo keyed by the program alone or the input alone, so another input reuses a result, and one that
        // keeps the latest transition, so the position a `Memoized` named moves under it.
        let (doubling, halving) = (program("double"), program("halve"));
        let (two, three) = (number(2), number(3));
        let (four, six, other) = (number(4), number(6), number(99));
        let memo = folded(&[
            requested(1, doubling, two),
            transition(2, 1, doubling, two, four),
            requested(3, doubling, three),
            transition(4, 3, doubling, three, six),
            requested(5, doubling, two),
            transition(6, 5, doubling, two, other),
        ]);
        assert_eq!(memo.get(&doubling, two), Some((Seq::new(2), four)));
        assert_eq!(memo.get(&doubling, three), Some((Seq::new(4), six)));
        assert_eq!(memo.get(&halving, two), None);
        assert_eq!(memo.cursor(), Seq::new(6));
    }

    #[test]
    fn faults_and_memoized_answers_keep_nothing() {
        // Catches a memo that keeps a failed run, so it is never run again, or a reuse as a run of its own.
        let doubling = program("double");
        let two = number(2);
        let fault =
            Fault { program: doubling, input: two, reason: FaultReason::OutOfFuel, detail: String::from("fuel") };
        let memoized = Memoized { program: doubling, input: two, result: number(4), of: Seq::new(1) };
        let memo = folded(&[
            requested(1, doubling, two),
            entry(2, &fault, Cause::Entry(Seq::new(1))),
            requested(3, doubling, two),
            entry(4, &memoized, Cause::Entry(Seq::new(3))),
        ]);
        assert_eq!(memo.get(&doubling, two), None);
    }

    #[test]
    fn a_transition_in_another_layout_changes_nothing() {
        // Catches a fold that reads a transition of another layout as this one, keeping a result it misread.
        let memo = folded(&[requested(1, program("double"), number(2))]);
        let mut refused = memo.clone();
        let mut wide = entry(2, &Doubled { value: 4 }, Cause::Seed);
        wide.kind_key = Transition::KEY;
        assert_eq!(
            refused.apply(&wide),
            Err(FoldError::Layout { seq: Seq::new(2), kind_key: Transition::KEY, kind_id: wide.kind_id })
        );
        assert_eq!(refused, memo);
    }
}
