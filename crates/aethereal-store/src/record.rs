//! What the store writes beside its entries, so it is rebuilt as it begins (ADR-0039).

use aethereal_data::Digest;

use crate::StoreName;
use aethereal_data::{Bare, Encode, EncodeError, Plain, Writer};
use std::collections::BTreeMap;

/// The most bytes reading one record may allocate: a record holds no collection, so this is far more than it needs.
pub const RECORD_BUDGET_BYTES: usize = 1 << 10;
/// The most bytes reading the names file may allocate.
pub const NAMES_BUDGET_BYTES: usize = 1 << 26;
/// The most bytes reading the entries a recount found may allocate: each record read within its own budget, and
/// their list within this.
pub const ENTRIES_BUDGET_BYTES: usize = 1 << 26;

/// One entry's record, written beside its bytes as `<hash>.entry`. Uses are counted, not timed: each check-in and
/// each hold takes the store's next count, which a restart carries on from the highest a record holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.record")]
pub struct Record {
    /// How many bytes the entry holds.
    pub bytes: u64,
    /// The count it was last checked in at, which orders the store's listing.
    pub checked_in: u64,
    /// The count it was last checked in or held at, which orders its pruning.
    pub used: u64,
    /// Whether it is pinned.
    pub pinned: bool,
}

impl Record {
    /// The highest count it holds.
    pub fn last_count(&self) -> u64 {
        self.checked_in.max(self.used)
    }
}

/// The names file, `names`: every name, and the hash it points at.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.store.names")]
pub struct Names {
    /// Each name, and its hash.
    pub names: BTreeMap<StoreName, Digest>,
}

impl Names {
    /// The names file holding `names`, appended to `out`: the bytes a `Names` holding them encodes as, its one field,
    /// written from the store's own map rather than a copy of it made to hold.
    pub fn write(names: &BTreeMap<StoreName, Digest>, out: Vec<u8>) -> Result<Vec<u8>, EncodeError> {
        let mut writer = Writer::<Bare>::appending(out, ());
        names.encode(&mut writer)?;

        Ok(writer.into_bytes())
    }

    /// About how many bytes the names file holding `names` takes, to make room for it: a count, then each name as a
    /// count and its text, and its hash.
    pub fn room(names: &BTreeMap<StoreName, Digest>) -> usize {
        let each = |name: &StoreName| size_of::<u32>() + name.as_str().len() + size_of::<Digest>();

        size_of::<u32>() + names.keys().map(each).sum::<usize>()
    }
}

/// An entry and its record, as the store's jobs carry them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct Recorded {
    /// The entry.
    pub hash: Digest,
    /// Its record.
    pub record: Record,
}

#[cfg(test)]
mod tests {
    use super::*;
    use aethereal_data::{Budget, from_bytes, to_bytes};

    #[test]
    fn the_names_file_written_from_the_map_is_that_of_names_holding_it() -> Result<(), EncodeError> {
        // Catches the store's names file written from its map drifting from the `Names` the recount reads it as: a
        // field added to `Names`, or a map written in another layout, which would leave every name unread at the next
        // start. It is appended to what the buffer held, so a reused buffer must come empty.
        let names: BTreeMap<StoreName, Digest> = ["engine", "game", "tools"]
            .into_iter()
            .zip(1_u8..)
            .filter_map(|(text, byte)| StoreName::parse(text).ok().map(|name| (name, Digest::from_bytes([byte; 32]))))
            .collect();
        assert_eq!(names.len(), 3, "every name conforms");

        let written = Names::write(&names, Vec::with_capacity(Names::room(&names)))?;

        assert_eq!(written, to_bytes(&Names { names: names.clone() })?);
        let read = from_bytes::<Names>(&written, &mut Budget::new(NAMES_BUDGET_BYTES)).ok();
        assert_eq!(read, Some(Names { names }));

        Ok(())
    }
}
