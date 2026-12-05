//! The `aethereal.mobius.reactors` section, and what each reactor a bundle lists declares as it is built (ADR-0065, §5).

use super::keys;
use crate::{Reactor, ReactorName, ReactorRun, ReactorStep, ViewName};
use aethereal_data::KindKey;
use aethereal_data::constant::{count, same_text, text};
use aethereal_mobius_journal::Entry;

/// What one reactor declares, as its code is built: what its bundle's section is written from, and how a reaction of
/// it is started (ADR-0065).
pub struct DeclaredReactor {
    name: ReactorName,
    doc: &'static str,
    subscribes: &'static [KindKey],
    reads: &'static [ViewName],
    start: fn(&mut ReactorRun, Entry) -> ReactorStep,
}

impl DeclaredReactor {
    /// What `R` declares.
    #[must_use]
    pub const fn of<R: Reactor + 'static>() -> Self {
        Self { name: R::NAME, doc: R::DOC, subscribes: R::SUBSCRIBES, reads: R::READS, start: ReactorRun::start::<R> }
    }

    /// The reactor's name.
    #[must_use]
    pub const fn name(&self) -> ReactorName {
        self.name
    }

    /// Starts the reactor reacting to `entry` in `run`, and answers with its first step.
    pub fn start(&self, run: &mut ReactorRun, entry: Entry) -> ReactorStep {
        (self.start)(run, entry)
    }
}

/// Whether no two of `reactors` share a name: what a bundle checks as it is built.
#[must_use]
pub const fn distinct(reactors: &[&DeclaredReactor]) -> bool {
    let mut one = 0;
    while one < reactors.len() {
        let mut other = one + 1;
        while other < reactors.len() {
            if same_text(reactors[one].name.as_str(), reactors[other].name.as_str()) {
                return false;
            }
            other += 1;
        }
        one += 1;
    }

    true
}

/// How many bytes the section of `reactors` takes.
#[must_use]
pub const fn len(reactors: &[&DeclaredReactor]) -> usize {
    write(reactors, &mut [])
}

/// The section of `reactors`, in `N` bytes, which [`len`] says it takes.
///
/// # Panics
///
/// Panics, stopping the build, when `N` is not what [`len`] says.
#[must_use]
pub const fn bytes<const N: usize>(reactors: &[&DeclaredReactor]) -> [u8; N] {
    let mut out = [0; N];
    let written = write(reactors, &mut out);
    assert!(written == N, "a section is written in the bytes its length says");

    out
}

/// Writes the manifest of `reactors` into `out` as far as it has room, and answers with how many bytes it takes: their
/// count, then each one's name, doc, subscriptions, and the views it reads, as a
/// [`ReactorManifest`](crate::ReactorManifest) reads them.
const fn write(reactors: &[&DeclaredReactor], out: &mut [u8]) -> usize {
    let mut at = count(out, 0, reactors.len());
    let mut index = 0;
    while index < reactors.len() {
        let reactor = reactors[index];
        at = text(out, at, reactor.name.as_str());
        at = text(out, at, reactor.doc);
        at = keys(out, at, reactor.subscribes);
        at = count(out, at, reactor.reads.len());
        let mut read = 0;
        while read < reactor.reads.len() {
            at = text(out, at, reactor.reads[read].as_str());
            read += 1;
        }
        index += 1;
    }

    at
}
