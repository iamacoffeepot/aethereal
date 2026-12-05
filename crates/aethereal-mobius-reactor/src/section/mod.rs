//! The `aethereal.mobius.views` and `aethereal.mobius.reactors` sections, written in a constant from the views or reactors a bundle
//! lists: the plain bytes of its [`ViewBundleManifest`](crate::ViewBundleManifest) or
//! [`ReactorBundleManifest`](crate::ReactorBundleManifest), each kind's schema written by `aethereal-data`'s constant
//! writer (ADR-0065, §5).
//!
//! A constant cannot allocate, so a section is written twice: once to learn its length, then into an array of it. The
//! shapes a view's query or answer schema has given nodes so far are kept in an array of the room [`view::room`]
//! sizes for the largest kind its views take or give.

pub mod reactor;
pub mod view;

use aethereal_data::constant::{count, put, schema, text};
use aethereal_data::{Kind, KindId, KindKey, KindName, Shape};

/// A kind a view is asked or answers with, as its code is built.
struct Described {
    key: KindKey,
    id: KindId,
    name: &'static KindName,
    shape: Shape,
}

impl Described {
    /// The kind `K`.
    const fn of<K: Kind>() -> Self {
        Self { key: K::KEY, id: KindId::of::<K>(), name: KindName::of::<K>(), shape: K::SHAPE }
    }
}

/// Writes the kind `kind` at `at` as a [`KindSchema`](aethereal_mobius_journal::KindSchema) reads it: its key, id, name, and
/// flat schema.
const fn described<const ROOM: usize>(out: &mut [u8], at: usize, kind: &Described) -> usize {
    let at = put(out, at, &kind.key.plain_bytes());
    let at = put(out, at, &kind.id.plain_bytes());
    let at = text(out, at, kind.name.as_str());

    schema::write::<ROOM>(out, at, &kind.shape)
}

/// Writes the kind keys `keys` at `at` as a `Vec<KindKey>` reads them: their count, then each one's plain bytes.
const fn keys(out: &mut [u8], at: usize, keys: &[KindKey]) -> usize {
    let mut at = count(out, at, keys.len());
    let mut index = 0;
    while index < keys.len() {
        at = put(out, at, &keys[index].plain_bytes());
        index += 1;
    }

    at
}
