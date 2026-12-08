//! Pure folds over the journal's log, for its program entries: state computed from `&Entry` alone, one entry at a
//! time, in order, as the journal's own folds are (ADR-0063, ADR-0064, §3).
//!
//! A fold holds the position of the last entry it applied, its cursor, and applies only the entry right after it. An
//! entry it refuses leaves it as it was.

mod memo;
mod pending;

pub use memo::Memo;
pub use pending::Pending;

use aethereal_bloomery_journal::{Entry, Seq};
use aethereal_data::{Budget, DecodeError, Kind, KindId, KindKey, Plain, from_bytes};
use core::error::Error;
use core::fmt;

/// Why a program fold refused an entry, leaving its cursor and state as they were (ADR-0064).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldError {
    /// The entry is not the one after the cursor, or no entry follows it.
    Order(aethereal_bloomery_journal::FoldError),
    /// The entry is a program event written in a layout this fold does not read.
    Layout {
        /// The entry's position.
        seq: Seq,
        /// The key of its kind.
        kind_key: KindKey,
        /// The layout it is written in.
        kind_id: KindId,
    },
    /// The entry is a program event whose bytes do not read as one.
    Malformed {
        /// The entry's position.
        seq: Seq,
        /// The key of its kind.
        kind_key: KindKey,
        /// Why its bytes do not read.
        error: DecodeError,
    },
}

impl fmt::Display for FoldError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Order(error) => error.fmt(f),
            Self::Layout { seq, kind_key, kind_id } => write!(
                f,
                "entry {} is a program event {:02x?} in an unknown layout {:02x?}",
                seq.value(),
                kind_key.plain_bytes(),
                kind_id.plain_bytes()
            ),
            Self::Malformed { seq, kind_key, error } => write!(
                f,
                "entry {} is a program event {:02x?} that does not read: {error}",
                seq.value(),
                kind_key.plain_bytes()
            ),
        }
    }
}

impl Error for FoldError {}

impl From<aethereal_bloomery_journal::FoldError> for FoldError {
    fn from(error: aethereal_bloomery_journal::FoldError) -> Self {
        Self::Order(error)
    }
}

/// The event of kind `K` that `entry`, at `seq` and of `K`'s name, holds: refused when it is written in another layout
/// than `K`'s, or its bytes do not read as one.
fn read<K: Kind + Plain>(seq: Seq, entry: &Entry) -> Result<K, FoldError> {
    if entry.kind_id != KindId::of::<K>() {
        return Err(FoldError::Layout { seq, kind_key: K::KEY, kind_id: entry.kind_id });
    }

    // A request and a transition are fixed in size, their names inline: what reading one charges is at most the event.
    from_bytes::<K>(&entry.payload, &mut Budget::new(size_of::<K>())).map_err(|error| FoldError::Malformed {
        seq,
        kind_key: K::KEY,
        error,
    })
}
