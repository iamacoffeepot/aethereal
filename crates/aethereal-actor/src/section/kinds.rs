//! A guest module's `aethereal.kinds` section: the key and id of every kind it was built with (ADR-0054).
//!
//! Each kind with no parameters built for a guest writes its key and then its id, 8 bytes each, little-endian, into the
//! section from a static of its own, and the linker joins them in the order it takes its inputs: no count, no order,
//! and a kind two types declare is written twice. A host reads it as a set. It cannot share `aethereal.declared`, which
//! is one counted list, read to its end.

use super::Made;
use crate::Unfit;
use aethereal_data::{Budget, KindId, LISTED_BYTES, from_bytes};
use alloc::collections::BTreeSet;

/// The name of the section.
pub const NAME: &str = "aethereal.kinds";

/// The kinds a module was built with: the id of each pair its section `section` lists, the half after its key, with
/// every kind what it makes, `made`, names, which covers a generic kind it handles or answers, as no generic kind
/// writes a pair. Refused, as its module is where it is put, when the section is not a whole number of pairs.
///
/// # Errors
///
/// [`Unfit::Unlisted`] when `section` is not a whole number of pairs.
pub fn read(section: &[u8], made: &[Made]) -> Result<BTreeSet<KindId>, Unfit> {
    let pairs = section.chunks_exact(LISTED_BYTES);
    if !pairs.remainder().is_empty() {
        return Err(Unfit::Unlisted);
    }
    let listed = pairs.map(|pair| {
        let (_, id) = pair.split_at(LISTED_BYTES / 2);

        from_bytes::<KindId>(id, &mut Budget::new(id.len())).map_err(|_| Unfit::Unlisted)
    });

    listed.chain(made.iter().flat_map(Made::kinds).map(Ok)).collect()
}
