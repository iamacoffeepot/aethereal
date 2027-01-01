//! A guest module's `aethereal.declared` section: what each actor type its code makes declares, and the schema of its
//! state, as plain data (ADR-0004, ADR-0013, ADR-0015, ADR-0054).
//!
//! A guest writes it when it is built, from the same [`Declared`] a native
//! program reads, by a writer that runs in a constant. A host reads it back as
//! the plain types here, without making an instance, and checks it there.

mod state;
#[cfg(test)]
mod tests;

use crate::{
    AnsweredWith, Beneath, Declared, DeclaredRef, Handler, Relying, RelyingSlice, Spawner, StateSchema, TypeSegment,
    Unfit,
};
use aethereal_data::constant::{count, put, text};
use aethereal_data::{Budget, Keyed, KindId, KindKey, KindName, Plain, SchemaNodes, Shape, from_bytes};
use alloc::boxed::Box;
use alloc::vec::Vec;

/// The name of the section.
pub const NAME: &str = "aethereal.declared";

/// One actor type a guest makes, as its section holds it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct Made {
    pub name: KindName,
    pub id: KindId,
    /// The type's key: name-based for named non-generic actors, id-based for generic actors (ADR-0006, ADR-0022).
    pub key: KindKey,
    /// The kind an actor of it is configured by (ADR-0059).
    pub config: KindId,
    pub keyed: Key,
    pub replaceable: bool,
    pub spawner: Spawned,
    /// The typed path to each type it depends on (ADR-0059).
    pub depends: Vec<Depended>,
    /// The kind of each type it spawns (ADR-0059).
    pub spawns: Vec<KindId>,
    pub handlers: Vec<Handled>,
    /// Where an actor of it runs its turns: inside the steps, or apart from them, as a blocking actor (ADR-0072).
    pub turns: Turns,
    /// The schema of an actor's state, its names included, which must be of the layout `id` is made from (ADR-0006,
    /// ADR-0054).
    pub state: SchemaNodes,
    /// The schema of an actor's config kind, its names included: what dynamic raw-bytes spawn validates config bytes
    /// against (ADR-0059, ADR-0075).
    pub config_schema: SchemaNodes,
}

/// Whether a type has one actor or many, as a section holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Key {
    Singleton,
    Instanced,
}

/// Where an actor of a type runs its turns, as a section holds it (ADR-0072).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Turns {
    /// Inside the steps: a sync actor.
    InSteps,
    /// Apart from the steps, one at a time, each ended past `deadline_nanos` when the type sets one: a blocking actor.
    Apart { deadline_nanos: Option<u64> },
}

/// Who may spawn an actor of a type, as a section holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Spawned {
    Nobody,
    Anyone,
    Own,
    Type { id: KindId },
}

/// The typed path to a type a type depends on, as a section holds it: its last segment, those above it to its
/// root, and the frozen protocol reliances expected of the actor at `last` (ADR-0022, ADR-0059).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct Depended {
    pub last: Segment,
    pub above: Vec<Segment>,
    pub relying: Vec<Expected>,
}

/// One segment of a typed path, as a section holds it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct Segment {
    pub name: KindName,
    pub key: KindKey,
    pub keyed: Key,
    pub replaceable: bool,
}

/// One protocol reliance frozen onto a dependency in a guest section: a message kind and its optional answer kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct Expected {
    pub kind: KindId,
    pub answers: Answers,
}

/// What a handler handles, as a section holds it: for mail of a kind, with what it answers with (ADR-0059), and for
/// what became of a request, with the kind of the context it is handed (ADR-0054).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum Handled {
    Kind { kind: KindId, name: KindName, answers: Answers },
    Ended,
    Others,
    Answer { kind: KindId, name: KindName, context: KindId },
    Stage { kind: KindId, name: KindName },
}

/// What a handler of mail of a kind answers with, as a section holds it: one kind or nothing (ADR-0059).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Answers {
    Nothing,
    Kind { id: KindId },
}

/// How many shapes the largest state of `types` holds: the room [`len`] and [`bytes`] keep the nodes of a state in as
/// they write it, as a constant cannot allocate.
///
/// # Panics
///
/// Panics, as [`len`] does, when a type's state is one a host read.
#[must_use]
pub const fn room(types: &[&Declared]) -> usize {
    let mut most = 0;
    let mut index = 0;
    while index < types.len() {
        let state_shapes = state::shapes(built(types[index]));
        if state_shapes > most {
            most = state_shapes;
        }
        let config_shapes = state::shapes(built_config(types[index]));
        if config_shapes > most {
            most = config_shapes;
        }
        index += 1;
    }

    most
}

/// How many bytes the section of `types` takes, its states written in the room `ROOM`, which [`room`] says.
///
/// # Panics
///
/// Panics, stopping the build, when a type's state is one a host read, which is not written again, or `ROOM` is less
/// than [`room`] says.
#[must_use]
pub const fn len<const ROOM: usize>(types: &[&Declared]) -> usize {
    write::<ROOM>(types, &mut [])
}

/// The section of `types`, in `N` bytes, which [`len`] says it takes, its states written in the room `ROOM`, which
/// [`room`] says.
///
/// # Panics
///
/// Panics, stopping the build, when `N` is not what [`len`] says, or as [`len`] does.
#[must_use]
pub const fn bytes<const N: usize, const ROOM: usize>(types: &[&Declared]) -> [u8; N] {
    let mut out = [0; N];
    let written = write::<ROOM>(types, &mut out);
    assert!(written == N, "a section is written in the bytes its length says");

    out
}

/// What the section says of the one type `declared`, but for its state's schema: what a guest's host compares what a
/// guest holds of a type with, as each writes it the same way (ADR-0015). A spawn does not read a state's names, and
/// the id holds its layout (ADR-0006).
#[must_use]
pub fn of(declared: &Declared) -> Vec<u8> {
    let len = declared_type_any(&mut [], count(&mut [], 0, 1), declared);
    let mut out = alloc::vec![0; len];
    let at = count(&mut out, 0, 1);
    declared_type_any(&mut out, at, declared);

    out
}

/// The types the section `section` says its module makes, read within `budget`: refused, as its module is where it
/// is put, when it does not read back, its states' schemas among it, or a type's state is not of the layout its id is
/// made from (ADR-0006, ADR-0015).
///
/// # Errors
///
/// [`Unfit::Undeclared`] when it does not read back, and [`Unfit::Misstated`] for the first type whose state is of
/// another layout than its id's.
pub fn read(section: &[u8], budget: &mut Budget) -> Result<Vec<Made>, Unfit> {
    let made = from_bytes::<Vec<Made>>(section, budget).map_err(|_| Unfit::Undeclared)?;
    if made.iter().any(|entry| !entry.has_valid_answers()) {
        return Err(Unfit::Undeclared);
    }
    let misstated = made.iter().find(|entry| !entry.states_its_layout() || !entry.states_its_key());
    if let Some(misstated) = misstated {
        return Err(Unfit::Misstated(misstated.name.clone()));
    }

    Ok(made)
}

/// Writes the section of `types` into `out` as far as it has room, its states in the room `ROOM`, and answers with how
/// many bytes it takes.
const fn write<const ROOM: usize>(types: &[&Declared], out: &mut [u8]) -> usize {
    let mut at = count(out, 0, types.len());
    let mut index = 0;
    while index < types.len() {
        let declared = types[index];
        at = declared_type(out, at, declared);
        at = state::write::<ROOM>(out, at, built(declared));
        at = state::write::<ROOM>(out, at, built_config(declared));
        index += 1;
    }

    at
}

/// Writes the header fields of `declared` shared by compile-time and runtime section encoding.
const fn declared_type_header(out: &mut [u8], at: usize, declared: &Declared) -> usize {
    let mut at = name(out, at, declared.name());
    at = id(out, at, declared.id());
    at = key(out, at, declared.key());
    at = id(out, at, declared.config());
    at = match declared.keyed() {
        Keyed::Singleton => count(out, at, 0),
        Keyed::Instanced => count(out, at, 1),
    };
    let replaceable = if declared.is_replaceable() {
        1
    } else {
        0
    };
    at = put(out, at, &[replaceable]);
    match declared.spawner() {
        Spawner::Nobody => count(out, at, 0),
        Spawner::Anyone => count(out, at, 1),
        Spawner::Own => count(out, at, 2),
        Spawner::Type(type_id) => {
            let at = count(out, at, 3);

            id(out, at, type_id)
        }
    }
}

/// Writes what the section says of the compile-time type `declared` at `at`, but for its state's schema, which follows it.
const fn declared_type(out: &mut [u8], at: usize, declared: &Declared) -> usize {
    let mut at = declared_type_header(out, at, declared);
    at = depends(out, at, declared.built_depends());
    at = kinds(out, at, declared.built_spawns());
    at = handlers(out, at, declared.built_handlers());

    turns(out, at, declared)
}

/// Writes what the section says of any native or runtime guest `declared` at `at`, excluding its state schema.
fn declared_type_any(out: &mut [u8], at: usize, declared: &Declared) -> usize {
    let mut at = declared_type_header(out, at, declared);
    at = depends_any(out, at, declared.depends());
    at = kinds(out, at, declared.spawns());
    at = handlers(out, at, declared.handlers());

    turns(out, at, declared)
}

/// Writes the typed path to each type a native or guest declaration depends on, as [`Depended`] reads them.
fn depends_any(out: &mut [u8], at: usize, depends: crate::DependsIter<'_>) -> usize {
    let mut at = count(out, at, depends.len());
    for last in depends {
        at = segment(out, at, last);
        let mut depth = 1usize;
        let mut cur = last;
        while let Some(above) = cur.beneath.as_segment() {
            depth += 1;
            cur = above;
        }
        at = count(out, at, depth - 1);
        let mut below = last;
        while let Some(above) = below.beneath.as_segment() {
            at = segment(out, at, above);
            below = above;
        }
        at = relying(out, at, last.relying.as_slice());
    }

    at
}

/// Writes where an actor of the type `declared` runs its turns, as [`Turns`] reads it: inside the steps, or apart from
/// them with the deadline its type sets, when it sets one (ADR-0072).
const fn turns(out: &mut [u8], at: usize, declared: &Declared) -> usize {
    if !declared.is_blocking() {
        return count(out, at, 0);
    }
    let at = count(out, at, 1);
    match declared.deadline_nanos() {
        None => put(out, at, &[0]),
        Some(nanos) => {
            let at = put(out, at, &[1]);

            put(out, at, &nanos.to_le_bytes())
        }
    }
}

/// The shape of the state of `declared`, as its code is built: what a section is written from.
///
/// # Panics
///
/// Panics when its state is one a host read from a section, which no build writes again.
const fn built(declared: &Declared) -> &'static Shape {
    match declared.state() {
        StateSchema::Built(shape) => shape,
        StateSchema::Read(_) => panic!("a section is written from the types its code is built with"),
    }
}

/// The shape of the config of `declared`, as its code is built: what a section is written from.
///
/// # Panics
///
/// Panics when its config schema is one a host read from a section, which no build writes again.
const fn built_config(declared: &Declared) -> &'static Shape {
    match declared.config_schema() {
        StateSchema::Built(shape) => shape,
        StateSchema::Read(_) => panic!("a section is written from the types its code is built with"),
    }
}

const fn id(out: &mut [u8], at: usize, id: KindId) -> usize {
    put(out, at, &id.plain_bytes())
}

const fn key(out: &mut [u8], at: usize, key: KindKey) -> usize {
    put(out, at, &key.plain_bytes())
}

const fn name(out: &mut [u8], at: usize, name: &KindName) -> usize {
    text(out, at, name.as_str())
}

/// Writes the typed path to each type a type depends on: its last segment, then those above it to its root, as
/// [`Depended`] reads them.
const fn depends(out: &mut [u8], at: usize, depends: &[&TypeSegment]) -> usize {
    let mut at = count(out, at, depends.len());
    let mut index = 0;
    while index < depends.len() {
        let last = depends[index];
        at = segment(out, at, last);
        at = count(out, at, depth(last) - 1);
        let mut below = last;
        while let Beneath::Type(above) = &below.beneath {
            at = segment(out, at, above);
            below = above;
        }
        at = relying(out, at, last.relying.built());
        index += 1;
    }

    at
}

/// Writes each frozen protocol reliance of a dependency, as [`Depended::relying`] reads them.
const fn relying(out: &mut [u8], at: usize, entries: &[Relying]) -> usize {
    let mut at = count(out, at, entries.len());
    let mut index = 0;
    while index < entries.len() {
        at = id(out, at, entries[index].kind);
        at = answer(out, at, entries[index].answer);
        index += 1;
    }

    at
}

/// How many segments the typed path whose last is `segment` has.
const fn depth(segment: &TypeSegment) -> usize {
    let mut depth = 1;
    let mut segment = segment;
    while let Beneath::Type(above) = &segment.beneath {
        depth += 1;
        segment = above;
    }

    depth
}

/// Writes each of `kinds`: the kind of each type a type spawns, as [`Made::spawns`] reads them.
const fn kinds(out: &mut [u8], at: usize, kinds: &[KindId]) -> usize {
    let mut at = count(out, at, kinds.len());
    let mut index = 0;
    while index < kinds.len() {
        at = id(out, at, kinds[index]);
        index += 1;
    }

    at
}

/// Writes what a handler answers with, nothing or one kind, as [`Answers`] reads it.
const fn answer(out: &mut [u8], at: usize, answer: AnsweredWith) -> usize {
    match answer.id() {
        None => count(out, at, 0),
        Some(kind) => {
            let at = count(out, at, 1);

            id(out, at, kind)
        }
    }
}

/// Writes one segment of a typed path: its type's name and key, and whether it is keyed, as [`Segment`] reads them.
const fn segment(out: &mut [u8], at: usize, segment: &TypeSegment) -> usize {
    let at = name(out, at, &segment.name);
    let at = key(out, at, segment.key);
    let keyed = match segment.keyed {
        Keyed::Singleton => 0,
        Keyed::Instanced => 1,
    };
    let at = count(out, at, keyed);

    let replaceable = if segment.replaceable {
        1
    } else {
        0
    };

    put(out, at, &[replaceable])
}

const fn handlers(out: &mut [u8], at: usize, handlers: &[Handler]) -> usize {
    let mut at = count(out, at, handlers.len());
    let mut index = 0;
    while index < handlers.len() {
        at = match &handlers[index] {
            Handler::Kind { kind, name: kind_name, answer: answered } => {
                let at = count(out, at, 0);
                let at = id(out, at, *kind);
                let at = text(out, at, kind_name.as_str());

                answer(out, at, *answered)
            }
            Handler::Ended => count(out, at, 1),
            Handler::Others => count(out, at, 2),
            Handler::Answer { kind, name: kind_name, context } => {
                let at = count(out, at, 3);
                let at = id(out, at, *kind);
                let at = text(out, at, kind_name.as_str());

                id(out, at, *context)
            }
            Handler::Stage { kind, name: kind_name } => {
                let at = count(out, at, 4);
                let at = id(out, at, *kind);

                text(out, at, kind_name.as_str())
            }
        };
        index += 1;
    }

    at
}

impl Made {
    /// Whether its state's schema, with its name, makes the id it states: two types of one name and layout are one
    /// kind (ADR-0006).
    fn states_its_layout(&self) -> bool {
        KindId::from_description(&self.name, &self.state) == self.id
    }

    /// Whether its key is either its name-based key or its id-based key (ADR-0006).
    fn states_its_key(&self) -> bool {
        self.key == KindKey::name(&self.name) || self.key == KindKey::id(self.id)
    }

    /// Whether every answer id in its handlers and dependency reliances is a real kind id (never the internal sentinel).
    fn has_valid_answers(&self) -> bool {
        let valid = |answers: Answers| match answers {
            Answers::Nothing => true,
            Answers::Kind { id } => AnsweredWith::named(id).is_some(),
        };
        let handlers_ok = self.handlers.iter().all(|handled| match handled {
            Handled::Kind { answers, .. } => valid(*answers),
            Handled::Ended | Handled::Others | Handled::Answer { .. } | Handled::Stage { .. } => true,
        });
        let depends_ok = self.depends.iter().all(|dep| dep.relying.iter().all(|exp| valid(exp.answers)));

        handlers_ok && depends_ok
    }

    /// What the type declares, as the engine reads it, owned in a reference-counted handle freed once its blob and
    /// actors unload (ADR-0015).
    #[must_use]
    pub fn to_declared(&self) -> DeclaredRef {
        let handlers: Box<[Handler]> = self
            .handlers
            .iter()
            .map(|handled| match handled {
                Handled::Kind { kind, name, answers: Answers::Nothing } => {
                    Handler::Kind { kind: *kind, name: name.clone(), answer: AnsweredWith::NOTHING }
                }
                Handled::Kind { kind, name, answers: Answers::Kind { id } } => {
                    Handler::Kind { kind: *kind, name: name.clone(), answer: AnsweredWith::kind(*id) }
                }
                Handled::Ended => Handler::Ended,
                Handled::Others => Handler::Others,
                Handled::Answer { kind, name, context } => {
                    Handler::Answer { kind: *kind, name: name.clone(), context: *context }
                }
                Handled::Stage { kind, name } => Handler::Stage { kind: *kind, name: name.clone() },
            })
            .collect();
        let keyed = match self.keyed {
            Key::Singleton => Keyed::Singleton,
            Key::Instanced => Keyed::Instanced,
        };
        let spawner = match self.spawner {
            Spawned::Nobody => Spawner::Nobody,
            Spawned::Anyone => Spawner::Anyone,
            Spawned::Own => Spawner::Own,
            Spawned::Type { id } => Spawner::Type(id),
        };
        let depends: Box<[TypeSegment]> = self.depends.iter().map(build_path).collect();
        let spawns: Box<[KindId]> = self.spawns.clone().into_boxed_slice();
        let state = StateSchema::Read(Box::new(self.state.clone()));
        let config_schema = StateSchema::Read(Box::new(self.config_schema.clone()));
        let (blocking, deadline_nanos) = match self.turns {
            Turns::InSteps => (false, None),
            Turns::Apart { deadline_nanos } => (true, deadline_nanos),
        };
        let declared = Declared::from_guest(
            self.name.clone(),
            self.id,
            self.key,
            state,
            self.config,
            config_schema,
            keyed,
            spawner,
            depends,
            spawns,
            handlers,
        )
        .running(blocking, deadline_nanos)
        .replaceable(self.replaceable);

        DeclaredRef::shared(declared)
    }
}

/// The path `depended` spells, owned by its declaration, with its frozen protocol reliances on the leaf segment.
fn build_path(depended: &Depended) -> TypeSegment {
    let beneath = depended.above.iter().rev().fold(Beneath::Top, |beneath, above| {
        Beneath::Owned(Box::new(build_segment(above, beneath, RelyingSlice::Static(&[]))))
    });
    let relying: Box<[Relying]> = depended
        .relying
        .iter()
        .map(|expected| match expected.answers {
            Answers::Nothing => Relying::told(expected.kind),
            Answers::Kind { id } => Relying { kind: expected.kind, answer: AnsweredWith::kind(id) },
        })
        .collect();

    build_segment(&depended.last, beneath, RelyingSlice::Owned(relying))
}

/// One segment of a typed path, standing beneath `beneath`, owned by its declaration.
fn build_segment(segment: &Segment, beneath: Beneath, relying: RelyingSlice) -> TypeSegment {
    let keyed = match segment.keyed {
        Key::Singleton => Keyed::Singleton,
        Key::Instanced => Keyed::Instanced,
    };

    TypeSegment {
        name: segment.name.clone(),
        key: segment.key,
        keyed,
        replaceable: segment.replaceable,
        beneath,
        relying,
    }
}
