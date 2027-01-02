//! One actor's appends to the journal, one at a time and in order, each sent again at the head it moved to while
//! another actor appended beside it (ADR-0063).
//!
//! An actor that appends keeps a [`Lane`] in its state, generic over what each append is for, which it goes on with
//! once the append lands. The lane does no I/O: its actor puts each batch as a blob and queues it, sends each
//! [`Append`] the lane hands out to the [`Journal`](crate::Journal), and hands it back what the journal answered.

use crate::{Append, Appended, Seq};
use aethereal_actor::Bytes;
use aethereal_data::Bound;
use alloc::collections::VecDeque;
use core::mem;

/// An append waiting its turn: its batch, packed as plain data, and what it is for.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
struct Pending<C> {
    batch: Bytes,
    commit: C,
}

/// Whether an append is out.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
enum Out<C> {
    Idle,
    /// This append is out, and the next waits for its answer.
    Appending(Pending<C>),
}

/// What became of the append that was out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Landed<C> {
    /// It committed, its first entry at `first`.
    Committed {
        /// What it was for.
        commit: C,
        /// The position of its first entry.
        first: Seq,
    },
    /// The head had moved: it is sent again, ahead of the rest, at the head it moved to.
    Retried,
    /// The journal refused it, as `appended` says.
    Refused {
        /// What it was for.
        commit: C,
        /// Why the journal refused it.
        appended: Appended,
    },
    /// Nothing was out.
    Unasked,
}

/// One actor's appends, each for a `C`: queued in order, one out at a time, and each sent at the highest head the
/// journal has said, so an append the head moved under is sent again rather than refused forever. An actor that goes
/// on with nothing once its appends land keeps a `Lane` of `()`.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
pub struct Lane<C = ()> {
    /// The head the next append is sent at: the highest the journal has said.
    head: Seq,
    queue: VecDeque<Pending<C>>,
    out: Out<C>,
}

impl<C> Default for Lane<C> {
    fn default() -> Self {
        Self { head: Seq::ZERO, queue: VecDeque::new(), out: Out::Idle }
    }
}

impl<C> Lane<C> {
    /// Queues the batch `batch`, packed as plain data, for `commit`.
    pub fn push(&mut self, batch: Bytes, commit: C) {
        self.queue.push_back(Pending { batch, commit });
    }

    /// The journal's head is at least `head`.
    pub fn advanced(&mut self, head: Seq) {
        self.head = self.head.max(head);
    }

    /// The highest head the journal has said.
    #[must_use]
    pub const fn head(&self) -> Seq {
        self.head
    }

    /// Whether nothing is out or waiting.
    #[must_use]
    pub fn is_idle(&self) -> bool {
        let is_out = matches!(self.out, Out::Appending(_));
        !is_out && self.queue.is_empty()
    }

    /// What each append the journal has not answered is for, in order: the one out, then those that wait for it.
    pub fn commits(&self) -> impl Iterator<Item = &C> {
        let out = match &self.out {
            Out::Idle => None,
            Out::Appending(pending) => Some(pending),
        };

        out.into_iter().chain(&self.queue).map(|pending| &pending.commit)
    }

    /// The next append to send, when one waits and none is out: it is then out until it [`landed`](Self::landed).
    pub fn next_append(&mut self) -> Option<Append> {
        if let Out::Appending(_) = self.out {
            return None;
        }
        let pending = self.queue.pop_front()?;
        let append = Append { expect_head: self.head, batch: pending.batch.clone() };
        self.out = Out::Appending(pending);

        Some(append)
    }

    /// The journal answered the append that was out with `appended`.
    pub fn landed(&mut self, appended: Appended) -> Landed<C> {
        let Out::Appending(pending) = mem::replace(&mut self.out, Out::Idle) else {
            return Landed::Unasked;
        };
        match appended {
            Appended::Committed { first, head } => {
                self.advanced(head);
                Landed::Committed { commit: pending.commit, first }
            }
            Appended::HeadMoved { actual } => {
                self.advanced(actual);
                self.queue.push_front(pending);
                Landed::Retried
            }
            refused => Landed::Refused { commit: pending.commit, appended: refused },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_substrate::Engine;
    use core::num::NonZeroUsize;
    use std::vec;

    /// What a test's append is for.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum For {
        First,
        Second,
    }

    /// Two batches put on an engine of their own, told apart by their blobs.
    fn batches() -> (Bytes, Bytes) {
        let mut setup = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 16, 0);
        let (Ok(first), Ok(second)) = (setup.put_blob(vec![1]), setup.put_blob(vec![2])) else {
            panic!("an empty engine has room for two bytes");
        };

        (first, second)
    }

    /// The expected head and blob of the append `lane` hands out next, if any.
    fn sent(lane: &mut Lane<For>) -> Option<(Seq, Bytes)> {
        lane.next_append().map(|Append { expect_head, batch }| (expect_head, batch))
    }

    #[test]
    fn appends_go_one_at_a_time_in_order_and_a_moved_head_sends_the_same_again_at_it() {
        // Catches a second append sent before the first is answered, which could commit a settlement before its
        // request; a batch lost or reordered when the head moved; a retry sent at the stale head, forever refused; and
        // the append that is out left out of what the lane still holds.
        let (first, second) = batches();
        let mut lane = Lane::default();
        lane.push(first.clone(), For::First);
        lane.push(second.clone(), For::Second);

        assert_eq!(sent(&mut lane), Some((Seq::ZERO, first.clone())));
        assert_eq!(sent(&mut lane), None);
        assert!(lane.commits().eq(&[For::First, For::Second]));
        assert_eq!(lane.landed(Appended::HeadMoved { actual: Seq::new(4) }), Landed::Retried);
        assert_eq!(sent(&mut lane), Some((Seq::new(4), first)));
        let committed = lane.landed(Appended::Committed { first: Seq::new(5), head: Seq::new(6) });
        assert_eq!(committed, Landed::Committed { commit: For::First, first: Seq::new(5) });
        assert_eq!(sent(&mut lane), Some((Seq::new(6), second)));
        assert!(!lane.is_idle());
        let refused = lane.landed(Appended::TooLarge);
        assert_eq!(refused, Landed::Refused { commit: For::Second, appended: Appended::TooLarge });
        assert_eq!(sent(&mut lane), None);
        assert!(lane.is_idle());
    }

    #[test]
    fn the_head_only_moves_forward() {
        // Catches an older head, from a late page or advance, sending the next append behind the log, forever
        // refused as moved.
        let (first, _) = batches();
        let mut lane = Lane::default();
        lane.advanced(Seq::new(7));
        lane.advanced(Seq::new(3));
        lane.push(first, For::First);
        let Some(append) = lane.next_append() else {
            panic!("a queued append is handed out");
        };
        assert_eq!(append.expect_head, Seq::new(7));
        lane.landed(Appended::HeadMoved { actual: Seq::new(5) });

        assert_eq!(lane.head(), Seq::new(7));
    }

    #[test]
    fn an_answer_with_nothing_out_is_unasked() {
        // Catches a stray answer taken as the next append's, which would land it before it was sent.
        let (first, _) = batches();
        let mut lane = Lane::default();
        lane.push(first, For::First);

        assert_eq!(lane.landed(Appended::Committed { first: Seq::new(1), head: Seq::new(1) }), Landed::Unasked);
        assert_eq!(lane.head(), Seq::ZERO);
        assert!(lane.next_append().is_some());
    }
}
