//! Each slot's single writer, as tool calls arrive over MCP (ADR-0069 §5, ADR-0070): `plan_waves`'s rule, applied to
//! calls one at a time as an agent makes them rather than to a turn's list of calls.
//!
//! Calls that only read a slot run together. A call that writes a slot waits for every call before it that reads or
//! writes the slot to settle, and every call after it that reads or writes the slot waits for it, so a reader sees the
//! writer's reference and two writers never both start from the same one. Calls on disjoint slots never wait on each
//! other, and a call waits only on calls that arrived before it, so no writer is starved by readers that keep coming.

use aethereal_bloomery_llm::{SlotName, ToolOffer};
use aethereal_data::Plain;
use core::mem;

/// The slots a call reads and writes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
pub struct Footprint {
    reads: Vec<SlotName>,
    writes: Vec<SlotName>,
}

impl Footprint {
    /// The footprint of a call of `offer`: the slots its input reads, and those its result writes.
    #[must_use]
    pub fn of(offer: &ToolOffer) -> Self {
        Self {
            reads: offer.read_slots().into_iter().cloned().collect(),
            writes: offer.write_slots().into_iter().cloned().collect(),
        }
    }

    /// Whether a call of this footprint and one of `other` may not run together: one writes a slot the other reads or
    /// writes.
    fn conflicts(&self, other: &Self) -> bool {
        let writes_what_other_touches = self.writes.iter().any(|slot| other.touches(slot));
        let other_writes_what_this_touches = other.writes.iter().any(|slot| self.touches(slot));

        writes_what_other_touches || other_writes_what_this_touches
    }

    /// Whether it reads or writes `slot`.
    fn touches(&self, slot: &SlotName) -> bool {
        self.reads.contains(slot) || self.writes.contains(slot)
    }
}

#[cfg(test)]
impl Footprint {
    /// The footprint reading `reads` and writing `writes`, for a test.
    pub fn new(reads: &[&SlotName], writes: &[&SlotName]) -> Self {
        Self { reads: reads.iter().copied().cloned().collect(), writes: writes.iter().copied().cloned().collect() }
    }
}

/// A call admitted, by its number, with its footprint.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct Held {
    call: u64,
    footprint: Footprint,
}

/// Whether an admitted call runs now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    /// It runs now.
    Runs,
    /// It waits for an earlier call it conflicts with to settle.
    Waits,
}

/// The calls of one session running and waiting, by their slots.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
pub struct SlotLocks {
    running: Vec<Held>,
    /// In the order they arrived.
    waiting: Vec<Held>,
}

impl SlotLocks {
    /// Admits the call `call` of `footprint`: it runs now when it conflicts with no call running and no call waiting
    /// before it, and waits otherwise.
    pub fn admit(&mut self, call: u64, footprint: Footprint) -> Admission {
        let blocked = self.running.iter().chain(&self.waiting).any(|held| held.footprint.conflicts(&footprint));
        let held = Held { call, footprint };
        if blocked {
            self.waiting.push(held);
            return Admission::Waits;
        }
        self.running.push(held);

        Admission::Runs
    }

    /// Settles the call `call`, running or waiting, and answers with every waiting call that runs now, in the order
    /// they arrived.
    pub fn release(&mut self, call: u64) -> Vec<u64> {
        self.running.retain(|held| held.call != call);
        self.waiting.retain(|held| held.call != call);

        let mut started = Vec::new();
        let mut still: Vec<Held> = Vec::new();
        for held in mem::take(&mut self.waiting) {
            let blocked = self.running.iter().chain(&still).any(|other| other.footprint.conflicts(&held.footprint));
            if blocked {
                still.push(held);
                continue;
            }
            started.push(held.call);
            self.running.push(held);
        }
        self.waiting = still;

        started
    }

    /// Whether no call runs or waits.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.running.is_empty() && self.waiting.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The slot `name`.
    fn slot(name: &str) -> SlotName {
        let Ok(slot) = SlotName::parse(name) else {
            panic!("{name} is a slot's name");
        };
        slot
    }

    #[test]
    fn readers_of_one_slot_run_together_and_a_writer_waits_for_them() {
        // Catches readers serialized as writers are, which would make an agent's parallel reads wait in line, and a
        // writer let in beside readers of its slot, which would hand them a reference it is about to replace.
        let workspace = slot("workspace");
        let read = || Footprint::new(&[&workspace], &[]);
        let edit = Footprint::new(&[&workspace], &[&workspace]);
        let mut locks = SlotLocks::default();

        assert_eq!(locks.admit(1, read()), Admission::Runs);
        assert_eq!(locks.admit(2, read()), Admission::Runs);
        assert_eq!(locks.admit(3, edit), Admission::Waits);
        assert_eq!(locks.release(1), Vec::<u64>::new());
        assert_eq!(locks.release(2), [3]);
        assert!(!locks.is_idle());
        assert_eq!(locks.release(3), Vec::<u64>::new());
        assert!(locks.is_idle());
    }

    #[test]
    fn writers_of_one_slot_run_one_at_a_time_in_the_order_they_came() {
        // Catches two writers started from the same reference, which would lose the first's edit, and a later reader
        // let in ahead of a writer that came before it, which would read the slot the writer has yet to change.
        let workspace = slot("workspace");
        let edit = || Footprint::new(&[&workspace], &[&workspace]);
        let mut locks = SlotLocks::default();

        assert_eq!(locks.admit(1, edit()), Admission::Runs);
        assert_eq!(locks.admit(2, edit()), Admission::Waits);
        assert_eq!(locks.admit(3, Footprint::new(&[&workspace], &[])), Admission::Waits);
        assert_eq!(locks.release(1), [2]);
        assert_eq!(locks.release(2), [3]);
    }

    #[test]
    fn calls_on_disjoint_slots_never_wait_on_each_other() {
        // Catches a lock taken on the session as a whole, which would hold an agent's work on one slot behind its work
        // on another, and a call of no slot held behind a writer.
        let (left, right) = (slot("left"), slot("right"));
        let mut locks = SlotLocks::default();

        assert_eq!(locks.admit(1, Footprint::new(&[&left], &[&left])), Admission::Runs);
        assert_eq!(locks.admit(2, Footprint::new(&[&right], &[&right])), Admission::Runs);
        assert_eq!(locks.admit(3, Footprint::default()), Admission::Runs);
        assert_eq!(locks.admit(4, Footprint::new(&[&left], &[])), Admission::Waits);
        assert_eq!(locks.release(2), Vec::<u64>::new());
        assert_eq!(locks.release(1), [4]);
    }
}
