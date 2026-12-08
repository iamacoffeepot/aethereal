//! The `bloomery.views` and `bloomery.reactors` sections, written in a constant from the views or reactors a bundle
//! lists: the plain bytes of its [`ViewBundleManifest`](crate::ViewBundleManifest) or
//! [`ReactorBundleManifest`](crate::ReactorBundleManifest), each kind's schema written by `aethereal-data`'s constant
//! writer (ADR-0065, §5).
//!
//! A constant cannot allocate, so a section is written twice: once to learn its length, then into an array of it. The
//! shapes a view's query or answer schema (or a reactor's config schema) has given nodes so far are kept in an array of
//! the room [`view::room`] or [`reactor::room`] sizes for the largest kind its entries describe.

pub mod reactor;
pub mod view;

use crate::Subscription;
use aethereal_data::constant::{count, put, schema, text};
use aethereal_data::{Kind, KindId, KindKey, KindName, Shape};

/// A kind a view is asked or answers with, or a reactor takes as static config, as its code is built.
#[derive(Clone, Copy)]
#[doc(hidden)]
pub struct Described {
    pub(crate) key: KindKey,
    pub(crate) id: KindId,
    pub(crate) name: &'static KindName,
    pub(crate) shape: Shape,
}

impl Described {
    /// The kind `K`.
    pub(crate) const fn of<K: Kind>() -> Self {
        Self { key: K::KEY, id: KindId::of::<K>(), name: KindName::of::<K>(), shape: K::SHAPE }
    }
}

/// Writes the kind `kind` at `at` as a [`KindSchema`](aethereal_bloomery_journal::KindSchema) reads it: its key, id, name,
/// and flat schema.
const fn described<const ROOM: usize>(out: &mut [u8], at: usize, kind: &Described) -> usize {
    let at = put(out, at, &kind.key.plain_bytes());
    let at = put(out, at, &kind.id.plain_bytes());
    let at = text(out, at, kind.name.as_str());

    schema::write::<ROOM>(out, at, &kind.shape)
}

/// Whether `target` appears in `subs[..end]`.
const fn has_subscription_before(subs: &[Subscription], end: usize, target: Subscription) -> bool {
    let mut index = 0;
    while index < end {
        if subs[index].same(target) {
            return true;
        }
        index += 1;
    }

    false
}

/// Writes deduplicated `subs` at `at` as a `Vec<Subscription>` reads them.
const fn subscriptions(out: &mut [u8], at: usize, subs: &[Subscription]) -> usize {
    let mut unique = 0;
    let mut index = 0;
    while index < subs.len() {
        if !has_subscription_before(subs, index, subs[index]) {
            unique += 1;
        }
        index += 1;
    }

    let mut at = count(out, at, unique);
    let mut index = 0;
    while index < subs.len() {
        if !has_subscription_before(subs, index, subs[index]) {
            at = match subs[index] {
                Subscription::Event(key) => {
                    let at = count(out, at, 0);
                    put(out, at, &key.plain_bytes())
                }
                Subscription::Artifact(key) => {
                    let at = count(out, at, 1);
                    put(out, at, &key.plain_bytes())
                }
            };
        }
        index += 1;
    }

    at
}
