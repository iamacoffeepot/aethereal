//! The entry envelope: one event at its place in the log, with what caused it (ADR-0063).

use crate::ErasedRef;
use aethereal_data::{Key, KindId, KindKey, KindName, Plain, SchemaNodes};
use alloc::vec::Vec;

/// A dense, 1-based position in the log: entry `n` is the `n`th appended, and `Seq::ZERO` is the empty log's head
/// (ADR-0063).
#[derive(Debug, Clone, Copy, Hash, Plain, Key)]
pub struct Seq(u64);

impl Seq {
    /// The head of an empty log, before the first entry.
    pub const ZERO: Self = Self(0);

    /// The position `value`.
    #[must_use]
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// The position's number.
    #[must_use]
    pub const fn value(self) -> u64 {
        self.0
    }

    /// The position after this one: none past the last a `u64` counts.
    #[must_use]
    pub const fn next(self) -> Option<Self> {
        match self.0.checked_add(1) {
            Some(next) => Some(Self(next)),
            None => None,
        }
    }
}

/// What caused an entry (ADR-0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
pub enum Cause {
    /// It entered from outside the ledger: an operator, an engine, or an external trigger.
    Seed,
    /// An entry already committed caused it, at a position before its own.
    Entry(Seq),
}

/// Causes in a set, or keying a map, are written seeds first, then by the position of the entry that caused them.
impl Key for Cause {}

/// One event in the log (ADR-0063).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct Entry {
    /// Its position.
    pub seq: Seq,
    /// The key of the event's kind: its name's, for a named kind.
    pub kind_key: KindKey,
    /// The id of the event's kind: its name and the layout `payload` is written in.
    pub kind_id: KindId,
    /// What caused it.
    pub cause: Cause,
    /// When the journal recorded it, by the host's wall clock: a fold never reads it.
    pub recorded_at_millis: u64,
    /// The event's plain bytes.
    pub payload: Vec<u8>,
    /// The artifacts the event refers to, in the order its bytes hold them.
    pub citations: Vec<ErasedRef>,
}

/// The description of a kind an event or artifact is written as: what keeps its bytes readable once the Rust type is
/// reshaped or gone (ADR-0063).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct KindSchema {
    /// The kind's key.
    pub kind_key: KindKey,
    /// The kind's id.
    pub kind_id: KindId,
    /// The kind's name.
    pub name: KindName,
    /// The kind's schema, flat.
    pub schema: SchemaNodes,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_stops_at_the_last_position() {
        // Catches a successor that wraps to zero, an empty log's head, past the last position.
        assert_eq!(Seq::ZERO.next(), Some(Seq::new(1)));
        assert_eq!(Seq::new(u64::MAX).next(), None);
    }
}
