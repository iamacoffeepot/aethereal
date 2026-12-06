//! The `mobius.reactors` section, and what each reactor a bundle lists declares as it is built (ADR-0065, §5).

use super::{Described, described, subscriptions};
use crate::{
    ConfigForm, Emission, EmissionSet, Reactor, ReactorName, ReactorRun, ReactorStep, Subscription, SubscriptionSet,
    ViewName, ViewSet,
};
use aethereal_data::IntoKinds;
use aethereal_data::constant::{count, put, same_text, schema, text};
use aethereal_mobius_journal::Entry;
use alloc::string::String;

/// How a declared reactor is configured and started.
enum ReactorEntry {
    /// Declares no static config; starts directly from the triggering entry.
    Unconfigured(fn(&mut ReactorRun, Entry) -> ReactorStep),
    /// Declares a static config artifact of `schema`; starts with its pre-fetched plain bytes.
    Configured { schema: Described, start: fn(&mut ReactorRun, Entry, &[u8]) -> ReactorStep },
}

/// What one reactor declares, as its code is built: what its bundle's section is written from, and how a reaction of
/// it is started (ADR-0065).
pub struct DeclaredReactor {
    name: ReactorName,
    doc: &'static str,
    subscribes: &'static [Subscription],
    reads: &'static [ViewName],
    emits: &'static [Emission],
    entry: ReactorEntry,
}

impl DeclaredReactor {
    /// What `R` declares.
    #[must_use]
    pub const fn of<R: Reactor + 'static>() -> Self {
        let entry = match <<R::Config as IntoKinds>::Kinds as ConfigForm>::DESCRIBED {
            None => ReactorEntry::Unconfigured(ReactorRun::start_unconfigured_erased::<R>),
            Some(schema) => ReactorEntry::Configured { schema, start: ReactorRun::start_configured_erased::<R> },
        };

        Self {
            name: R::NAME,
            doc: R::DOC,
            subscribes: R::Subscribes::SUBSCRIPTIONS,
            reads: R::Reads::VIEWS,
            emits: R::Emits::EMISSIONS,
            entry,
        }
    }

    /// The reactor's name.
    #[must_use]
    pub const fn name(&self) -> ReactorName {
        self.name
    }

    /// Starts an unconfigured reactor reacting to `entry` in `run`, and answers with its first step.
    pub fn start(&self, run: &mut ReactorRun, entry: Entry) -> ReactorStep {
        match self.entry {
            ReactorEntry::Unconfigured(start) => start(run, entry),
            ReactorEntry::Configured { .. } => ReactorStep::Fault(String::from("reactor config artifact is missing")),
        }
    }

    /// Starts a configured reactor reacting to `entry` with its pre-fetched `config` bytes in `run`, and answers with
    /// its first step.
    pub fn start_configured(&self, run: &mut ReactorRun, entry: Entry, config: &[u8]) -> ReactorStep {
        match self.entry {
            ReactorEntry::Unconfigured(_) => ReactorStep::Fault(String::from("this reactor declares no config")),
            ReactorEntry::Configured { start, .. } => start(run, entry, config),
        }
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

/// How many shapes the largest static config kind `reactors` declare holds: the room [`len`] and [`bytes`] keep a
/// schema's nodes in as they write it.
#[must_use]
pub const fn room(reactors: &[&DeclaredReactor]) -> usize {
    let mut most = 0;
    let mut index = 0;
    while index < reactors.len() {
        if let ReactorEntry::Configured { schema: config, .. } = &reactors[index].entry {
            let shapes = schema::shapes(&config.shape);
            if shapes > most {
                most = shapes;
            }
        }
        index += 1;
    }

    most
}

/// How many bytes the section of `reactors` takes, its config schemas written in the room `ROOM`, which [`room`] says.
///
/// # Panics
///
/// Panics, stopping the build, when `ROOM` is less than [`room`] says.
#[must_use]
pub const fn len<const ROOM: usize>(reactors: &[&DeclaredReactor]) -> usize {
    write::<ROOM>(reactors, &mut [])
}

/// The section of `reactors`, in `N` bytes, which [`len`] says it takes, its config schemas written in the room
/// `ROOM`, which [`room`] says.
///
/// # Panics
///
/// Panics, stopping the build, when `N` is not what [`len`] says, or as [`len`] does.
#[must_use]
pub const fn bytes<const N: usize, const ROOM: usize>(reactors: &[&DeclaredReactor]) -> [u8; N] {
    let mut out = [0; N];
    let written = write::<ROOM>(reactors, &mut out);
    assert!(written == N, "a section is written in the bytes its length says");

    out
}

/// Writes the manifest of `reactors` into `out` as far as it has room, and answers with how many bytes it takes: their
/// count, then each one's name, doc, subscriptions, reads, emits, and optional config schema, as a
/// [`ReactorManifest`](crate::ReactorManifest) reads them.
const fn write<const ROOM: usize>(reactors: &[&DeclaredReactor], out: &mut [u8]) -> usize {
    let mut at = count(out, 0, reactors.len());
    let mut index = 0;
    while index < reactors.len() {
        let reactor = reactors[index];
        at = text(out, at, reactor.name.as_str());
        at = text(out, at, reactor.doc);
        at = subscriptions(out, at, reactor.subscribes);
        at = write_reads(out, at, reactor.reads);
        at = write_emissions(out, at, reactor.emits);
        at = match &reactor.entry {
            ReactorEntry::Unconfigured(_) => put(out, at, &[0]),
            ReactorEntry::Configured { schema: config, .. } => {
                let at = put(out, at, &[1]);
                described::<ROOM>(out, at, config)
            }
        };
        index += 1;
    }

    at
}

/// Whether `target` appears in `reads[..end]`.
const fn has_view_before(reads: &[ViewName], end: usize, target: ViewName) -> bool {
    let mut index = 0;
    while index < end {
        if same_text(reads[index].as_str(), target.as_str()) {
            return true;
        }
        index += 1;
    }

    false
}

/// Writes deduplicated `reads` at `at` as a `Vec<ViewName>` reads them.
const fn write_reads(out: &mut [u8], at: usize, reads: &[ViewName]) -> usize {
    let mut unique = 0;
    let mut index = 0;
    while index < reads.len() {
        if !has_view_before(reads, index, reads[index]) {
            unique += 1;
        }
        index += 1;
    }

    let mut at = count(out, at, unique);
    let mut index = 0;
    while index < reads.len() {
        if !has_view_before(reads, index, reads[index]) {
            at = text(out, at, reads[index].as_str());
        }
        index += 1;
    }

    at
}

/// Whether `target` appears in `emits[..end]`.
const fn has_emission_before(emits: &[Emission], end: usize, target: Emission) -> bool {
    let mut index = 0;
    while index < end {
        if emits[index].same(target) {
            return true;
        }
        index += 1;
    }

    false
}

/// Writes deduplicated `emits` at `at` as a `Vec<Emission>` reads them.
const fn write_emissions(out: &mut [u8], at: usize, emits: &[Emission]) -> usize {
    let mut unique = 0;
    let mut index = 0;
    while index < emits.len() {
        if !has_emission_before(emits, index, emits[index]) {
            unique += 1;
        }
        index += 1;
    }

    let mut at = count(out, at, unique);
    let mut index = 0;
    while index < emits.len() {
        if !has_emission_before(emits, index, emits[index]) {
            at = match emits[index] {
                Emission::Event(key) => {
                    let at = count(out, at, 0);
                    put(out, at, &key.plain_bytes())
                }
                Emission::Request { program, input, result } => {
                    let at = count(out, at, 1);
                    let at = text(out, at, program.as_str());
                    let at = put(out, at, &input.plain_bytes());
                    put(out, at, &result.plain_bytes())
                }
                Emission::AnyRequest => count(out, at, 2),
                Emission::Head(key) => {
                    let at = count(out, at, 3);
                    put(out, at, &key.plain_bytes())
                }
            };
        }
        index += 1;
    }

    at
}
