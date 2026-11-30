//! A guest module's `aethereal.kinds` section: the key and id of every kind it was built with (ADR-0054).
//!
//! Each kind with no parameters built for a guest writes its key and then its id, 8 bytes each, little-endian, into the
//! section from a static of its own, and the linker joins them in the order it takes its inputs: no count, no order,
//! and a kind two types declare is written twice. A host reads it as a set. It cannot share `aethereal.declared`, which
//! is one counted list, read to its end.

use super::Made;
use crate::Unfit;
use aethereal_data::{Budget, KindId, KindKey, LISTED_BYTES, from_bytes};
use alloc::collections::BTreeSet;

/// The name of the section.
pub const NAME: &str = "aethereal.kinds";

/// The kinds a module was built with, as its section lists them and what it makes names them (ADR-0054).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltWith {
    /// Each key and id pair its section lists, each once: the layout it was built with under each named kind's name,
    /// which a host checks against the program's (ADR-0006).
    pub(super) listed: BTreeSet<(KindKey, KindId)>,
    /// The id of each pair, with every kind what it makes names, each once.
    pub(super) kinds: BTreeSet<KindId>,
}

impl BuiltWith {
    /// Whether the module was built with the kind `kind`.
    #[must_use]
    pub fn contains(&self, kind: KindId) -> bool {
        self.kinds.contains(&kind)
    }

    /// Each key and id pair its section lists, each once, by key.
    pub fn listed(&self) -> impl Iterator<Item = (KindKey, KindId)> + '_ {
        self.listed.iter().copied()
    }
}

/// The kinds a module was built with: each pair its section `section` lists, a kind's key and its id, and the id of
/// each with every kind what it makes, `made`, names, which covers a generic kind it handles or answers, as no generic
/// kind writes a pair. Refused, as its module is where it is put, when the section is not a whole number of pairs.
///
/// # Errors
///
/// [`Unfit::Unlisted`] when `section` is not a whole number of pairs.
pub fn read(section: &[u8], made: &[Made]) -> Result<BuiltWith, Unfit> {
    let pairs = section.chunks_exact(LISTED_BYTES);
    if !pairs.remainder().is_empty() {
        return Err(Unfit::Unlisted);
    }
    let listed: BTreeSet<(KindKey, KindId)> = pairs.map(pair).collect::<Result<_, _>>()?;
    let kinds = listed.iter().map(|&(_, id)| id).chain(made.iter().flat_map(Made::kinds)).collect();

    Ok(BuiltWith { listed, kinds })
}

/// The key and the id one whole pair of the section, `pair`, lists.
fn pair(pair: &[u8]) -> Result<(KindKey, KindId), Unfit> {
    let (key, id) = pair.split_at(LISTED_BYTES / 2);
    let key = from_bytes::<KindKey>(key, &mut Budget::new(key.len())).map_err(|_| Unfit::Unlisted)?;
    let id = from_bytes::<KindId>(id, &mut Budget::new(id.len())).map_err(|_| Unfit::Unlisted)?;

    Ok((key, id))
}
