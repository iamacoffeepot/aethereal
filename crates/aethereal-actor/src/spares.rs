//! The buffers an actor keeps to put blobs in again: each the buffer of a blob it put, handed back once the blob was
//! freed, and the buffer a job it runs to fill one is lent (ADR-0042).

use alloc::vec;
use alloc::vec::Vec;

/// How many times the room asked a kept buffer may hold, and still be handed out: a `Vec` grows by doubling, so one
/// grown to hold some bytes holds less than twice them.
const FITS: usize = 2;

/// What a pool of buffers has done since its actor was made (ADR-0042): how often a buffer asked of it was a kept one,
/// and how often it had to make one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PoolStats {
    /// How many buffers it made, as it kept none that fit the room asked. One of a group it kept none for is handed out
    /// empty, and is not counted.
    pub allocated_buffers: u64,
    /// How many kept buffers it handed out again.
    pub reused_buffers: u64,
    /// How many buffers came back to it and were kept: dropped unput, or freed with the blob they were put as. One that
    /// would have taken it past the most it keeps is not counted.
    pub returned_buffers: u64,
}

impl PoolStats {
    /// These and `other` added up.
    #[must_use]
    pub const fn plus(self, other: Self) -> Self {
        Self {
            allocated_buffers: self.allocated_buffers + other.allocated_buffers,
            reused_buffers: self.reused_buffers + other.reused_buffers,
            returned_buffers: self.returned_buffers + other.returned_buffers,
        }
    }
}

/// The buffers an actor keeps, emptied, to hand out again for its next puts, and the bytes they hold between them
/// (ADR-0042). A job that fills buffers holds the one it was lent the same way, and hands it out by the same rule.
///
/// It lives beside the actor in what the engine keeps for it, so only the
/// thread that holds the actor's part reaches it, or with the job it was lent
/// to, which only the thread running the job reaches.
#[derive(Debug, Default)]
pub struct Spares {
    /// Each buffer kept, emptied, smallest capacity first.
    buffers: Vec<Vec<u8>>,
    /// The capacity of every buffer kept, in bytes.
    bytes: usize,
    /// What it has handed out and been handed back.
    stats: PoolStats,
}

impl Spares {
    /// None kept.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            buffers: Vec::new(),
            bytes: 0,
            stats: PoolStats { allocated_buffers: 0, reused_buffers: 0, returned_buffers: 0 },
        }
    }

    /// Whether none is kept.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.buffers.is_empty()
    }

    /// What it has handed out and been handed back since it was made, with that of every one kept into it.
    #[must_use]
    pub const fn stats(&self) -> PoolStats {
        self.stats
    }

    /// A buffer with room for at least `room` bytes: the smallest kept that is big enough and at most twice `room`,
    /// else a new one. A buffer is charged to the budget by its capacity, so a small put is never handed a large one.
    pub fn take(&mut self, room: usize) -> Vec<u8> {
        if let Some(buffer) = self.kept(room) {
            return buffer;
        }
        // No room asks for no memory.
        self.stats.allocated_buffers += u64::from(room > 0);

        Vec::with_capacity(room)
    }

    /// The smallest buffer kept that is big enough for `room` and at most twice it, no longer kept: none when none
    /// fits.
    pub(crate) fn kept(&mut self, room: usize) -> Option<Vec<u8>> {
        let first = self.buffers.partition_point(|buffer| buffer.capacity() < room);
        let most = room.saturating_mul(FITS);
        let fits = self.buffers.get(first).is_some_and(|buffer| buffer.capacity() <= most);
        if !fits {
            return None;
        }
        let buffer = self.buffers.remove(first);
        self.bytes -= buffer.capacity();
        self.stats.reused_buffers += 1;

        Some(buffer)
    }

    /// Lends out the largest buffer kept, to a job that fills buffers, as what that job holds: none when none is kept.
    /// The largest fits the most of what the job may fill, and the job takes it by the rule [`Self::take`] keeps.
    #[must_use]
    pub fn lend(&mut self) -> Self {
        let Some(largest) = self.buffers.pop() else {
            return Self::new();
        };
        let bytes = largest.capacity();
        self.bytes -= bytes;

        Self { buffers: vec![largest], bytes, stats: PoolStats::default() }
    }

    /// Keeps each of `spares`, by the rule [`Self::keep`] keeps one, and counts what it did as this one's: the buffers
    /// a job was lent and did not take, back with the actor that ran it. Each was kept already, so none is counted as
    /// returned again.
    pub fn keep_all(&mut self, spares: Self, most_bytes: usize) {
        self.stats = self.stats.plus(spares.stats);
        for buffer in spares.buffers {
            self.insert(buffer, most_bytes);
        }
    }

    /// Keeps `buffer`, emptied, to hand out again: dropped instead when it holds nothing, or keeping it would take the
    /// buffers kept past `most_bytes`.
    pub fn keep(&mut self, buffer: Vec<u8>, most_bytes: usize) {
        let is_kept = self.insert(buffer, most_bytes);
        self.stats.returned_buffers += u64::from(is_kept);
    }

    /// Puts `buffer` among those kept, emptied, by the rule [`Self::keep`] keeps one: whether it is kept.
    fn insert(&mut self, mut buffer: Vec<u8>, most_bytes: usize) -> bool {
        let capacity = buffer.capacity();
        let holds_nothing = capacity == 0;
        let overflows = self.bytes.saturating_add(capacity) > most_bytes;
        if holds_nothing || overflows {
            return false;
        }
        buffer.clear();
        let at = self.buffers.partition_point(|kept| kept.capacity() < capacity);
        self.buffers.insert(at, buffer);
        self.bytes += capacity;

        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_smallest_buffer_big_enough_is_handed_out() {
        // Catches a buffer handed out that is too small for the room asked, and a larger one handed out where a
        // smaller one kept would do, which leaves the larger one for no later put that needs it.
        let mut spares = Spares::default();
        spares.keep(Vec::with_capacity(8192), usize::MAX);
        spares.keep(Vec::with_capacity(4096), usize::MAX);

        let taken = [spares.take(3000), spares.take(5000)].map(|buffer| buffer.capacity());

        assert_eq!(taken, [4096, 8192]);
    }

    #[test]
    fn a_buffer_more_than_twice_the_room_is_not_handed_out() {
        // Catches a small put handed a large kept buffer, which the budget would charge in full.
        let mut spares = Spares::default();
        spares.keep(Vec::with_capacity(4096), usize::MAX);

        let small = spares.take(100).capacity();
        let kept = spares.take(2048).capacity();

        assert_eq!([small, kept], [100, 4096]);
    }

    #[test]
    fn the_largest_buffer_is_lent_and_no_longer_counted_as_kept() {
        // Catches a job lent a smaller buffer than the actor keeps, which a large read could not fill, and the lent
        // buffer's bytes still counted against what the actor keeps, which would drop the next buffer handed back.
        let mut spares = Spares::default();
        spares.keep(Vec::with_capacity(8192), usize::MAX);
        spares.keep(Vec::with_capacity(4096), usize::MAX);

        let mut lent = spares.lend();
        spares.keep(Vec::with_capacity(4096), 8192);

        let taken = [lent.take(5000), spares.take(3000), spares.take(3000)].map(|buffer| buffer.capacity());
        assert_eq!(taken, [8192, 4096, 4096]);
    }

    #[test]
    fn what_a_lent_buffer_s_borrower_did_is_counted_once_as_its_lender_s() {
        // Catches a job's take of a lent buffer never counted, so its actor seems not to reuse it; a lent buffer handed
        // back untaken counted as returned a second time; and a buffer dropped past the most kept counted as returned.
        let mut spares = Spares::default();
        spares.keep(Vec::with_capacity(4096), 8192);
        spares.keep(Vec::with_capacity(8192), 8192);

        let untaken = spares.lend();
        spares.keep_all(untaken, 8192);
        let mut taken = spares.lend();
        let _ = (taken.take(4096), taken.take(4096));
        spares.keep_all(taken, 8192);

        let expected = PoolStats { allocated_buffers: 1, reused_buffers: 1, returned_buffers: 1 };
        assert_eq!(spares.stats(), expected);
    }
}
