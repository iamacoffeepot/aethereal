//! Pure folds over the log: state computed from `&Entry` alone, one entry at a time, in order (ADR-0063).
//!
//! A fold holds the position of the last entry it applied, its cursor, and applies only the entry right after it. It
//! reads neither the store, the clock, nor an entry's time, so the same entries fold to the same state anywhere. An
//! entry it refuses leaves it as it was.

mod causes;
mod heads;

pub use causes::{Caused, Causes};
pub use heads::{HeadBinding, Heads};

use crate::{Entry, Seq};
use aethereal_data::{DecodeError, KindId};
use core::error::Error;
use core::fmt;

/// Why a fold refused an entry, leaving its cursor and state as they were (ADR-0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldError {
    /// The entry is not the one after the cursor: a gap, a repeat, or one from before.
    OutOfOrder {
        /// The position the fold applies next.
        expected: Seq,
        /// The entry's position.
        actual: Seq,
    },
    /// The cursor is at the last position a `u64` counts, so no entry follows it.
    Exhausted,
    /// The entry is a head move whose bytes do not read as one.
    MalformedHeadMoved {
        /// The entry's position.
        seq: Seq,
        /// Why its bytes do not read.
        error: DecodeError,
    },
    /// The entry is a head move written in a layout this fold does not read.
    HeadMovedLayout {
        /// The entry's position.
        seq: Seq,
        /// The layout it is written in.
        kind_id: KindId,
    },
    /// The entry names as its cause an entry that is not before it.
    InvalidCause {
        /// The entry's position.
        seq: Seq,
        /// The position it names as its cause.
        cause: Seq,
    },
}

impl fmt::Display for FoldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfOrder { expected, actual } => {
                write!(f, "entry {} is out of order, expected {}", actual.value(), expected.value())
            }
            Self::Exhausted => f.write_str("the fold is at the last position, and no entry follows"),
            Self::MalformedHeadMoved { seq, error } => {
                write!(f, "entry {} is a head move that does not read: {error}", seq.value())
            }
            Self::HeadMovedLayout { seq, kind_id } => {
                write!(f, "entry {} is a head move in an unknown layout {:02x?}", seq.value(), kind_id.plain_bytes())
            }
            Self::InvalidCause { seq, cause } => {
                write!(f, "entry {} names entry {} as its cause, which is not before it", seq.value(), cause.value())
            }
        }
    }
}

impl Error for FoldError {}

impl Entry {
    /// Its position, once it is the entry right after `cursor`: what a fold checks before it applies an entry, its own
    /// or another crate's (ADR-0063, ADR-0064).
    pub fn follows(&self, cursor: Seq) -> Result<Seq, FoldError> {
        let expected = cursor.next().ok_or(FoldError::Exhausted)?;
        if self.seq != expected {
            return Err(FoldError::OutOfOrder { expected, actual: self.seq });
        }

        Ok(expected)
    }
}
