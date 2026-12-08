//! The `bloomery.views` section, and what each view a bundle lists declares as it is built (ADR-0065, §5).

use super::{Described, described, subscriptions};
use crate::{Subscription, SubscriptionSet, View, ViewName, ViewRun};
use aethereal_data::constant::{count, same_text, schema, text};

/// What one view declares, as its code is built: what its bundle's section is written from, and how it is opened
/// (ADR-0065).
pub struct DeclaredView {
    name: ViewName,
    doc: &'static str,
    subscribes: &'static [Subscription],
    query: Described,
    answer: Described,
    open: fn() -> ViewRun,
}

impl DeclaredView {
    /// What `V` declares.
    #[must_use]
    pub const fn of<V: View + 'static>() -> Self {
        Self {
            name: V::NAME,
            doc: V::DOC,
            subscribes: V::Subscribes::SUBSCRIPTIONS,
            query: Described::of::<V::Query>(),
            answer: Described::of::<V::Answer>(),
            open: ViewRun::new::<V>,
        }
    }

    /// The view's name.
    #[must_use]
    pub const fn name(&self) -> ViewName {
        self.name
    }

    /// The view as it begins, folded through nothing.
    #[must_use]
    pub fn open(&self) -> ViewRun {
        (self.open)()
    }
}

/// Whether no two of `views` share a name: what a bundle checks as it is built.
#[must_use]
pub const fn distinct(views: &[&DeclaredView]) -> bool {
    let mut one = 0;
    while one < views.len() {
        let mut other = one + 1;
        while other < views.len() {
            if same_text(views[one].name.as_str(), views[other].name.as_str()) {
                return false;
            }
            other += 1;
        }
        one += 1;
    }

    true
}

/// How many shapes the largest kind `views` are asked or answer with holds: the room [`len`] and [`bytes`] keep a
/// schema's nodes in as they write it.
#[must_use]
pub const fn room(views: &[&DeclaredView]) -> usize {
    let mut most = 0;
    let mut index = 0;
    while index < views.len() {
        let query = schema::shapes(&views[index].query.shape);
        let answer = schema::shapes(&views[index].answer.shape);
        if query > most {
            most = query;
        }
        if answer > most {
            most = answer;
        }
        index += 1;
    }

    most
}

/// How many bytes the section of `views` takes, its schemas written in the room `ROOM`, which [`room`] says.
///
/// # Panics
///
/// Panics, stopping the build, when `ROOM` is less than [`room`] says.
#[must_use]
pub const fn len<const ROOM: usize>(views: &[&DeclaredView]) -> usize {
    write::<ROOM>(views, &mut [])
}

/// The section of `views`, in `N` bytes, which [`len`] says it takes, its schemas written in the room `ROOM`, which
/// [`room`] says.
///
/// # Panics
///
/// Panics, stopping the build, when `N` is not what [`len`] says, or as [`len`] does.
#[must_use]
pub const fn bytes<const N: usize, const ROOM: usize>(views: &[&DeclaredView]) -> [u8; N] {
    let mut out = [0; N];
    let written = write::<ROOM>(views, &mut out);
    assert!(written == N, "a section is written in the bytes its length says");

    out
}

/// Writes the manifest of `views` into `out` as far as it has room, and answers with how many bytes it takes: their
/// count, then each one's name, doc, subscriptions, query, and answer, as a [`ViewManifest`](crate::ViewManifest) reads
/// them.
const fn write<const ROOM: usize>(views: &[&DeclaredView], out: &mut [u8]) -> usize {
    let mut at = count(out, 0, views.len());
    let mut index = 0;
    while index < views.len() {
        let view = views[index];
        at = text(out, at, view.name.as_str());
        at = text(out, at, view.doc);
        at = subscriptions(out, at, view.subscribes);
        at = described::<ROOM>(out, at, &view.query);
        at = described::<ROOM>(out, at, &view.answer);
        index += 1;
    }

    at
}
