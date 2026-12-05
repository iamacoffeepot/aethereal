//! `Pending`: the requests no terminal entry has answered yet, folded from requests and what they caused (ADR-0064,
//! §3).

use super::{FoldError, read};
use crate::{Fault, Memoized, Requested, Transition};
use aethereal_data::{Kind, Plain};
use aethereal_mobius_journal::{Cause, Entry, Seq};
use alloc::collections::BTreeMap;

/// Each [`Requested`] entry that no [`Transition`], [`Memoized`], or [`Fault`] it caused has answered, by its
/// position, as of the cursor (ADR-0064).
///
/// What is left once a driver has caught up to the log's head is the work a stop or a restart cut off. A terminal entry
/// is matched to its request by its cause alone, and one that names no open request, as a second answer to one does,
/// changes nothing.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct Pending {
    cursor: Seq,
    open: BTreeMap<Seq, Requested>,
}

impl Pending {
    /// Nothing requested, before the first entry.
    #[must_use]
    pub const fn new() -> Self {
        Self { cursor: Seq::ZERO, open: BTreeMap::new() }
    }

    /// The position of the last entry applied.
    #[must_use]
    pub const fn cursor(&self) -> Seq {
        self.cursor
    }

    /// Applies `entry`, the one after the cursor: a request opens, a terminal entry closes the request it was caused
    /// by, and any other entry only moves the cursor. A refused entry leaves the fold as it was.
    pub fn apply(&mut self, entry: &Entry) -> Result<(), FoldError> {
        let seq = entry.follows(self.cursor)?;
        let is_terminal = [Transition::KEY, Memoized::KEY, Fault::KEY].contains(&entry.kind_key);

        if entry.kind_key == Requested::KEY {
            let requested = read::<Requested>(seq, entry)?;
            self.open.insert(seq, requested);
        } else if let (true, Cause::Entry(request)) = (is_terminal, entry.cause) {
            self.open.remove(&request);
        }

        self.cursor = seq;
        Ok(())
    }

    /// The request at `seq`, while it is open.
    #[must_use]
    pub fn get(&self, seq: Seq) -> Option<&Requested> {
        self.open.get(&seq)
    }

    /// The open requests, by position.
    pub fn iter(&self) -> impl Iterator<Item = (Seq, &Requested)> {
        self.open.iter().map(|(&seq, requested)| (seq, requested))
    }

    /// How many requests are open.
    #[must_use]
    pub fn len(&self) -> usize {
        self.open.len()
    }

    /// Whether no request is open.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.open.is_empty()
    }
}

impl Default for Pending {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FaultReason;
    use crate::samples::{Number, entry, number, program};
    use alloc::string::String;
    use alloc::vec::Vec;

    /// The fold of `entries`, in order.
    fn folded(entries: &[Entry]) -> Pending {
        let mut pending = Pending::new();
        for entry in entries {
            assert_eq!(pending.apply(entry), Ok(()), "{entry:?}");
        }
        pending
    }

    /// The request to run the program `double` on `value`.
    fn request(value: u32) -> Requested {
        Requested { program: program("double"), input: number(value) }
    }

    #[test]
    fn each_kind_of_answer_closes_the_request_it_was_caused_by() {
        // Catches a terminal kind left out of the set that closes, and an answer that closes the latest request rather
        // than the one its cause names.
        let Requested { program, input } = request(1);
        let result = number(2);
        let pending = folded(&[
            entry(1, &request(1), Cause::Seed),
            entry(2, &request(2), Cause::Seed),
            entry(3, &request(3), Cause::Seed),
            entry(4, &request(4), Cause::Seed),
            entry(5, &Transition { program, input, result }, Cause::Entry(Seq::new(2))),
            entry(6, &Memoized { program, input, result, of: Seq::new(5) }, Cause::Entry(Seq::new(1))),
            entry(
                7,
                &Fault { program, input, reason: FaultReason::Trapped, detail: String::from("trap") },
                Cause::Entry(Seq::new(4)),
            ),
        ]);
        assert_eq!(pending.iter().collect::<Vec<_>>(), [(Seq::new(3), &request(3))]);
        assert_eq!(pending.cursor(), Seq::new(7));
    }

    #[test]
    fn only_a_terminal_entry_closes_a_request() {
        // Catches a fold that closes a request on any entry it caused, or on a seeded terminal entry, so a request
        // still running is taken for answered.
        let Requested { program, input } = request(1);
        let pending = folded(&[
            entry(1, &request(1), Cause::Seed),
            entry(2, &Number { value: 9 }, Cause::Entry(Seq::new(1))),
            entry(3, &request(2), Cause::Entry(Seq::new(1))),
            entry(4, &Transition { program, input, result: number(2) }, Cause::Seed),
        ]);
        assert_eq!(pending.len(), 2);
        assert_eq!(pending.get(Seq::new(1)), Some(&request(1)));
    }

    #[test]
    fn an_entry_out_of_order_changes_nothing() {
        // Catches a fold that applies a gap or a repeat, opening a request the log does not hold where it says.
        let pending = folded(&[entry(1, &request(1), Cause::Seed)]);
        let mut refused = pending.clone();
        assert_eq!(
            refused.apply(&entry(3, &request(3), Cause::Seed)),
            Err(FoldError::Order(aethereal_mobius_journal::FoldError::OutOfOrder {
                expected: Seq::new(2),
                actual: Seq::new(3)
            }))
        );
        assert_eq!(refused, pending);
    }
}
