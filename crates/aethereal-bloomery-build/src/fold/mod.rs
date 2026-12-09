//! Pure folds of the journal's entries into what builds have done, read from `&Entry` alone: never the store, a clock,
//! or `recorded_at_millis` (ADR-0063).

mod memo;
mod progress;

pub use memo::{BuildMemo, CachedStep, StepKey};
pub use progress::{BuildProgress, BuildRecord, BuildStatus, FailedStep};

use crate::unpack;
use aethereal_bloomery_journal::Entry;
use aethereal_data::{DecodeError, Kind, KindId, Plain};

/// The event `entry` records, when it is a `K` in its current layout: none for an entry of another kind.
///
/// # Errors
///
/// The decode's error when the entry claims `K`'s layout and its payload is not one.
fn event<K: Kind + Plain>(entry: &Entry) -> Result<Option<K>, DecodeError> {
    if entry.kind_id != KindId::of::<K>() {
        return Ok(None);
    }

    unpack::<K>(&entry.payload).map(Some)
}
