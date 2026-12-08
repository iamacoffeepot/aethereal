//! The `bloomery.programs` section, written in a constant from the programs a bundle lists: the plain bytes of its
//! [`BundleManifest`](crate::BundleManifest), each kind's schema written by `aethereal-data`'s constant writer
//! (ADR-0064, §5).
//!
//! A constant cannot allocate, so the shapes a kind's schema has given nodes so far are kept in an array of the room
//! [`room`] sizes for the largest kind a bundle's programs take or make, and the section is written twice: once to
//! learn its length, then into an array of it.

use crate::{Mode, Program, ProgramMode, ProgramName, Run, Step};
use aethereal_bloomery_journal::ErasedRef;
use aethereal_data::constant::{count, put, same_text, schema, text};
use aethereal_data::{Kind, KindId, KindKey, KindName, Shape};

/// What one program declares, as its code is built: what its bundle's section is written from, and how its run is
/// started (ADR-0064).
pub struct Declared {
    name: ProgramName,
    mode: Mode,
    doc: &'static str,
    input: Described,
    result: Described,
    effects: &'static [KindKey],
    start: fn(&mut Run, ErasedRef, &[u8]) -> Step,
}

/// A kind a program takes or makes, as its code is built.
struct Described {
    key: KindKey,
    id: KindId,
    name: &'static KindName,
    shape: Shape,
}

impl Declared {
    /// What `P` declares.
    #[must_use]
    pub const fn of<P>() -> Self
    where
        P: Program + 'static,
        P::Input: 'static,
        P::Result: 'static,
    {
        Self {
            name: P::NAME,
            mode: <P::Mode as ProgramMode>::MODE,
            doc: P::DOC,
            input: Described::of::<P::Input>(),
            result: Described::of::<P::Result>(),
            effects: <P::Mode as ProgramMode>::EFFECTS,
            start: Run::start::<P>,
        }
    }

    /// The program's name.
    #[must_use]
    pub const fn name(&self) -> ProgramName {
        self.name
    }

    /// Starts a run of the program in `run`, on the input `input_ref` names, whose plain bytes are `input`, and
    /// answers with its first step.
    pub fn start(&self, run: &mut Run, input_ref: ErasedRef, input: &[u8]) -> Step {
        (self.start)(run, input_ref, input)
    }
}

impl Described {
    /// The kind `K`.
    const fn of<K: Kind>() -> Self {
        Self { key: K::KEY, id: KindId::of::<K>(), name: KindName::of::<K>(), shape: K::SHAPE }
    }
}

/// Whether no two of `programs` share a name: what a bundle checks as it is built.
#[must_use]
pub const fn distinct(programs: &[&Declared]) -> bool {
    let mut one = 0;
    while one < programs.len() {
        let mut other = one + 1;
        while other < programs.len() {
            if same_text(programs[one].name.as_str(), programs[other].name.as_str()) {
                return false;
            }
            other += 1;
        }
        one += 1;
    }

    true
}

/// How many shapes the largest kind `programs` take or make holds: the room [`len`] and [`bytes`] keep a schema's
/// nodes in as they write it.
#[must_use]
pub const fn room(programs: &[&Declared]) -> usize {
    let mut most = 0;
    let mut index = 0;
    while index < programs.len() {
        let input = schema::shapes(&programs[index].input.shape);
        let result = schema::shapes(&programs[index].result.shape);
        if input > most {
            most = input;
        }
        if result > most {
            most = result;
        }
        index += 1;
    }

    most
}

/// How many bytes the section of `programs` takes, its schemas written in the room `ROOM`, which [`room`] says.
///
/// # Panics
///
/// Panics, stopping the build, when `ROOM` is less than [`room`] says.
#[must_use]
pub const fn len<const ROOM: usize>(programs: &[&Declared]) -> usize {
    write::<ROOM>(programs, &mut [])
}

/// The section of `programs`, in `N` bytes, which [`len`] says it takes, its schemas written in the room `ROOM`, which
/// [`room`] says.
///
/// # Panics
///
/// Panics, stopping the build, when `N` is not what [`len`] says, or as [`len`] does.
#[must_use]
pub const fn bytes<const N: usize, const ROOM: usize>(programs: &[&Declared]) -> [u8; N] {
    let mut out = [0; N];
    let written = write::<ROOM>(programs, &mut out);
    assert!(written == N, "a section is written in the bytes its length says");

    out
}

/// Writes the manifest of `programs` into `out` as far as it has room, and answers with how many bytes it takes: their
/// count, then each one's name, mode, doc, input, result, and deduplicated declared effect keys, as a
/// [`ProgramManifest`](crate::ProgramManifest) reads them.
const fn write<const ROOM: usize>(programs: &[&Declared], out: &mut [u8]) -> usize {
    let mut at = count(out, 0, programs.len());
    let mut index = 0;
    while index < programs.len() {
        let program = programs[index];
        at = text(out, at, program.name.as_str());
        let mode = match program.mode {
            Mode::Pure => 0,
            Mode::Sampled => 1,
        };
        at = count(out, at, mode);
        at = text(out, at, program.doc);
        at = described::<ROOM>(out, at, &program.input);
        at = described::<ROOM>(out, at, &program.result);
        at = write_effects(out, at, program.effects);
        index += 1;
    }

    at
}

/// Whether `target` appears in `effects[..end]`.
const fn has_effect_before(effects: &[KindKey], end: usize, target: KindKey) -> bool {
    let mut index = 0;
    while index < end {
        if effects[index].same(target) {
            return true;
        }
        index += 1;
    }

    false
}

/// Writes the deduplicated request [`KindKey`]s of `effects` at `at` as a `Vec<KindKey>` reads them.
const fn write_effects(out: &mut [u8], at: usize, effects: &[KindKey]) -> usize {
    let mut unique = 0;
    let mut index = 0;
    while index < effects.len() {
        if !has_effect_before(effects, index, effects[index]) {
            unique += 1;
        }
        index += 1;
    }

    let mut at = count(out, at, unique);
    let mut index = 0;
    while index < effects.len() {
        if !has_effect_before(effects, index, effects[index]) {
            at = put(out, at, &effects[index].plain_bytes());
        }
        index += 1;
    }

    at
}

/// Writes the kind `kind` at `at` as a [`KindSchema`](aethereal_bloomery_journal::KindSchema) reads it: its key, id, name, and
/// flat schema.
const fn described<const ROOM: usize>(out: &mut [u8], at: usize, kind: &Described) -> usize {
    let at = put(out, at, &kind.key.plain_bytes());
    let at = put(out, at, &kind.id.plain_bytes());
    let at = text(out, at, kind.name.as_str());

    schema::write::<ROOM>(out, at, &kind.shape)
}
