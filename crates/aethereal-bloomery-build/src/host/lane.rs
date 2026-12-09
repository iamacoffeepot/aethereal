//! The driver's appends to the journal, one at a time and in order, each sent again at the head it moved to while
//! another actor appended beside it (ADR-0063). It does no I/O: the driver sends each append it hands out, and hands
//! it back what the journal answered.

use crate::StepCompleted;
use aethereal_bloomery_journal::{Appended, Seq};
use aethereal_data::{Plain, Str};
use core::mem;
use std::boxed::Box;
use std::collections::VecDeque;
use std::vec::Vec;

/// What an append records, which the driver goes on with once it commits.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.build.commit")]
pub enum Commit {
    /// A step's answer, which the memo keeps once it is committed.
    Step(StepCompleted),
    /// A build's end: when the journal refuses it, the build is recorded failed in its place.
    Ended {
        /// The build.
        build: Seq,
        /// Its target.
        target: Str,
    },
    /// A step's failure, or a build's: nothing waits on it.
    Recorded,
}

/// An append waiting its turn: its batch's plain bytes, and what it records.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct Pending {
    batch: Vec<u8>,
    commit: Commit,
}

/// Whether an append is out.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Out {
    Idle,
    /// This append is out, and the next waits for its answer.
    Appending(Box<Pending>),
}

/// What became of the append that was out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Landed {
    /// It committed.
    Committed(Commit),
    /// The head had moved: it is sent again at the head it moved to.
    Retried,
    /// The journal refused it, as `appended` says.
    Refused { commit: Commit, appended: Appended },
    /// Nothing was out.
    Unasked,
}

/// The driver's appends.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct Lane {
    /// The head the next append is sent at: the highest the journal has said.
    head: Seq,
    queue: VecDeque<Pending>,
    out: Out,
}

impl Default for Lane {
    fn default() -> Self {
        Self { head: Seq::ZERO, queue: VecDeque::new(), out: Out::Idle }
    }
}

impl Lane {
    /// Queues the batch of plain bytes `batch`, recording `commit`.
    pub fn push(&mut self, batch: Vec<u8>, commit: Commit) {
        self.queue.push_back(Pending { batch, commit });
    }

    /// The journal's head is at least `head`.
    pub fn advanced(&mut self, head: Seq) {
        self.head = self.head.max(head);
    }

    /// The next append to send, its expected head and its batch's bytes, when none is out: it is then out.
    pub fn next(&mut self) -> Option<(Seq, Vec<u8>)> {
        if let Out::Appending(_) = self.out {
            return None;
        }
        let pending = self.queue.pop_front()?;
        let batch = pending.batch.clone();
        self.out = Out::Appending(Box::new(pending));

        Some((self.head, batch))
    }

    /// The journal answered the append that was out with `appended`.
    pub fn landed(&mut self, appended: Appended) -> Landed {
        let Out::Appending(pending) = mem::replace(&mut self.out, Out::Idle) else {
            return Landed::Unasked;
        };
        match appended {
            Appended::Committed { head, .. } => {
                self.advanced(head);
                Landed::Committed(pending.commit)
            }
            Appended::HeadMoved { actual } => {
                self.advanced(actual);
                self.queue.push_front(*pending);
                Landed::Retried
            }
            refused => Landed::Refused { commit: pending.commit, appended: refused },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;

    #[test]
    fn appends_go_one_at_a_time_in_order_and_a_moved_head_sends_the_same_again() {
        // Catches a build's end sent before its steps' answers commit, a batch lost or reordered when the head moved,
        // and a retry sent at the stale head, forever refused.
        let mut lane = Lane::default();
        lane.push(vec![1], Commit::Recorded);
        lane.push(vec![2], Commit::Ended { build: Seq::new(1), target: Str::from_static("app") });

        assert_eq!(lane.next(), Some((Seq::ZERO, vec![1])));
        assert_eq!(lane.next(), None);
        assert_eq!(lane.landed(Appended::HeadMoved { actual: Seq::new(4) }), Landed::Retried);
        assert_eq!(lane.next(), Some((Seq::new(4), vec![1])));
        let committed = lane.landed(Appended::Committed { first: Seq::new(5), head: Seq::new(5) });
        assert_eq!(committed, Landed::Committed(Commit::Recorded));
        assert_eq!(lane.next(), Some((Seq::new(5), vec![2])));
        let refused = lane.landed(Appended::TooLarge);
        let ended = Commit::Ended { build: Seq::new(1), target: Str::from_static("app") };
        assert_eq!(refused, Landed::Refused { commit: ended, appended: Appended::TooLarge });
        assert_eq!(lane.next(), None);
    }
}
