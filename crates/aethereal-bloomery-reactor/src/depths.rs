//! `Depths`: causal chain depth and per-reactor loop re-entry count, folded purely from the log so acyclic DAG chains
//! run deep while cyclic reactor loops stop at their iteration bound (ADR-0065, §4).
//!
//! Each reaction commits its emitted intents and its [`ReactorAdvanced`] atomically in one contiguous batch sharing
//! `Cause::Entry(through)`. Folding the log attributes every intent in that batch to its producing [`ReactorName`],
//! allowing `reentries(seq, reactor)` to walk the causal chain back to `Cause::Seed` and count how many times `reactor`
//! already appears on it — across restarts with zero extra journal state.

use crate::verify::is_reserved_event;
use crate::{ReactorAdvanced, ReactorFault, ReactorName};
use aethereal_bloomery_journal::{Cause, Entry, FoldError, Seq};
use aethereal_bloomery_program::decode;
use aethereal_data::{Kind, KindId, Plain};
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::mem;

/// Who produced a journal entry on a causal chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Producer {
    /// A seed, program outcome, or non-reactor host record.
    Other,
    /// A reaction of this reactor (either an emitted intent or its fault/advance record).
    Reactor(ReactorName),
}

/// One entry's causal link back to its cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
struct CauseLink {
    parent: Seq,
    depth: u32,
    producer: Producer,
}

/// A contiguous run of non-reserved entries sharing `cause` awaiting their batch's closing [`ReactorAdvanced`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum PendingBatch {
    Empty,
    Open { cause: Seq, entries: Vec<Seq> },
}

/// Causal depth and producing reactor for every caused entry in the log. Only entries with `Cause::Entry` are kept.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct Depths {
    cursor: Seq,
    links: BTreeMap<Seq, CauseLink>,
    pending: PendingBatch,
}

impl Depths {
    /// Nothing folded.
    pub const fn new() -> Self {
        Self { cursor: Seq::ZERO, links: BTreeMap::new(), pending: PendingBatch::Empty }
    }

    /// Folds `entry`, the one after the last folded.
    pub fn apply(&mut self, entry: &Entry) -> Result<(), FoldError> {
        let seq = entry.follows(self.cursor)?;
        let Cause::Entry(parent) = entry.cause else {
            self.pending = PendingBatch::Empty;
            self.cursor = seq;
            return Ok(());
        };

        let depth = self.depth(parent).saturating_add(1);
        let is_advance = entry.kind_key == ReactorAdvanced::KEY && entry.kind_id == KindId::of::<ReactorAdvanced>();
        if is_advance && let Ok(advance) = decode::<ReactorAdvanced>(&entry.payload) {
            self.attribute_pending(advance.through, advance.reactor);
            self.links.insert(seq, CauseLink { parent, depth, producer: Producer::Reactor(advance.reactor) });
            self.cursor = seq;
            return Ok(());
        }

        let is_fault = entry.kind_key == ReactorFault::KEY && entry.kind_id == KindId::of::<ReactorFault>();
        if is_fault && let Ok(fault) = decode::<ReactorFault>(&entry.payload) {
            self.pending = PendingBatch::Empty;
            self.links.insert(seq, CauseLink { parent, depth, producer: Producer::Reactor(fault.reactor) });
            self.cursor = seq;
            return Ok(());
        }

        self.links.insert(seq, CauseLink { parent, depth, producer: Producer::Other });
        if is_reserved_event(entry.kind_key) {
            self.pending = PendingBatch::Empty;
        } else {
            self.record_pending(parent, seq);
        }
        self.cursor = seq;

        Ok(())
    }

    /// How many causes stand behind the entry at `seq`.
    pub fn depth(&self, seq: Seq) -> u32 {
        self.links.get(&seq).map_or(0, |link| link.depth)
    }

    /// How many times `reactor` already produced an entry on the causal chain ending at `seq`.
    pub fn reentries(&self, seq: Seq, reactor: ReactorName) -> u32 {
        let mut current = seq;
        let mut count: u32 = 0;
        while let Some(link) = self.links.get(&current) {
            if link.producer == Producer::Reactor(reactor) {
                count = count.saturating_add(1);
            }
            if link.parent >= current {
                break;
            }
            current = link.parent;
        }

        count
    }

    /// Stamps `reactor` onto all pending entries whose cause matches `through`, then clears the open batch.
    fn attribute_pending(&mut self, through: Seq, reactor: ReactorName) {
        let pending = mem::replace(&mut self.pending, PendingBatch::Empty);
        let PendingBatch::Open { cause, entries } = pending else {
            return;
        };
        if cause != through {
            return;
        }
        for seq in entries {
            if let Some(link) = self.links.get_mut(&seq) {
                link.producer = Producer::Reactor(reactor);
            }
        }
    }

    /// Appends `seq` to the open pending batch when it shares `cause`, or starts a new one.
    fn record_pending(&mut self, cause: Seq, seq: Seq) {
        match &mut self.pending {
            PendingBatch::Open { cause: open_cause, entries } if *open_cause == cause => {
                entries.push(seq);
            }
            PendingBatch::Empty | PendingBatch::Open { .. } => {
                self.pending = PendingBatch::Open { cause, entries: Vec::from([seq]) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Note, entry, staged};
    use crate::{ReactorFaultReason, ReactorName};
    use aethereal_bloomery_journal::Blob;
    use aethereal_bloomery_program::{ProgramName, ProgramRef, Transition};

    use aethereal_data::text;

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

    #[test]
    fn reentries_counts_only_the_given_reactor_across_programs_and_concurrent_reactors() {
        // Catches misattributing concurrent reactors' batches on the same cause, losing reactor attribution across a
        // program Transition hop, counting other reactors' stages as re-entries, or failing to attribute ReactorFault
        // to the faulting reactor.
        let alpha = ReactorName::new("alpha");
        let beta = ReactorName::new("beta");
        let gamma = ReactorName::new("gamma");
        let note_ref = staged(&Note { text: 1 }).erase();
        let program = ProgramRef { bundle: staged(&Blob(Vec::from(*b"p"))), name: ProgramName::new("work") };
        let transition = Transition { program, input: note_ref, result: note_ref };

        let mut depths = Depths::new();
        // 1: seed
        assert_eq!(depths.apply(&entry(1, &Note { text: 0 }, Cause::Seed)), Ok(()));
        // 2-3: alpha reacts to 1 (emits intent at 2 + ReactorAdvanced at 3)
        assert_eq!(depths.apply(&entry(2, &Note { text: 1 }, Cause::Entry(Seq::new(1)))), Ok(()));
        assert_eq!(
            depths.apply(&entry(
                3,
                &ReactorAdvanced { reactor: alpha, through: Seq::new(1) },
                Cause::Entry(Seq::new(1))
            )),
            Ok(())
        );
        // 4-5: beta also reacts to 1 (emits intent at 4 + ReactorAdvanced at 5)
        assert_eq!(depths.apply(&entry(4, &Note { text: 2 }, Cause::Entry(Seq::new(1)))), Ok(()));
        assert_eq!(
            depths.apply(&entry(
                5,
                &ReactorAdvanced { reactor: beta, through: Seq::new(1) },
                Cause::Entry(Seq::new(1))
            )),
            Ok(())
        );
        // 6: program Transition caused by alpha's intent at 2
        assert_eq!(depths.apply(&entry(6, &transition, Cause::Entry(Seq::new(2)))), Ok(()));
        // 7-8: beta reacts to Transition at 6
        assert_eq!(depths.apply(&entry(7, &Note { text: 3 }, Cause::Entry(Seq::new(6)))), Ok(()));
        assert_eq!(
            depths.apply(&entry(
                8,
                &ReactorAdvanced { reactor: beta, through: Seq::new(6) },
                Cause::Entry(Seq::new(6))
            )),
            Ok(())
        );
        // 9-10: gamma faults on 7
        assert_eq!(
            depths.apply(&entry(
                9,
                &ReactorFault {
                    reactor: gamma,
                    entry: Seq::new(7),
                    reason: ReactorFaultReason::Failed,
                    detail: text!("boom"),
                },
                Cause::Entry(Seq::new(7)),
            )),
            Ok(())
        );
        assert_eq!(
            depths.apply(&entry(
                10,
                &ReactorAdvanced { reactor: gamma, through: Seq::new(7) },
                Cause::Entry(Seq::new(7)),
            )),
            Ok(())
        );

        // On beta's branch from 1 (seq 4): beta ran once, alpha ran zero times.
        assert_eq!(depths.depth(Seq::new(4)), 1);
        assert_eq!(depths.reentries(Seq::new(4), beta), 1);
        assert_eq!(depths.reentries(Seq::new(4), alpha), 0);

        // On Transition at 6 (1 -> 2[alpha] -> 6[program]): depth 2, alpha=1, beta=0, gamma=0.
        assert_eq!(depths.depth(Seq::new(6)), 2);
        assert_eq!(depths.reentries(Seq::new(6), alpha), 1);
        assert_eq!(depths.reentries(Seq::new(6), beta), 0);
        assert_eq!(depths.reentries(Seq::new(6), gamma), 0);

        // On 7 (1 -> 2[alpha] -> 6[program] -> 7[beta]): depth 3, alpha=1, beta=1, gamma=0.
        assert_eq!(depths.depth(Seq::new(7)), 3);
        assert_eq!(depths.reentries(Seq::new(7), alpha), 1);
        assert_eq!(depths.reentries(Seq::new(7), beta), 1);
        assert_eq!(depths.reentries(Seq::new(7), gamma), 0);

        // On 9 (ReactorFault by gamma caused by 7): depth 4, gamma=1, beta=1, alpha=1.
        assert_eq!(depths.depth(Seq::new(9)), 4);
        assert_eq!(depths.reentries(Seq::new(9), gamma), 1);
        assert_eq!(depths.reentries(Seq::new(9), beta), 1);
        assert_eq!(depths.reentries(Seq::new(9), alpha), 1);
    }
}
