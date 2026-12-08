//! `list_tuning` and `tune` (ADR-0050): the tuning of the roots a program lists, read and set by an agent, each
//! field checked against the schema of the root's tuning. What they take and answer is plain data; the worker that
//! serves them is the `host` feature's.

use crate::ToolSpec;
use aethereal_data::config::Declared;
use aethereal_data::{ActorPath, Json, Plain, SchemaNodes, Str};
use alloc::vec::Vec;

/// What the agent asks `list_tuning` for: nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tuning.list_tuning")]
pub struct ListTuning;

/// The tuning of each root the tool lists that is live, in the order it lists them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tuning.tuning_list")]
pub struct TuningList {
    pub actors: Vec<ActorTuning>,
}

/// One actor's tuning as it stands: the actor, its values, their JSON Schema, and what each field does.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tuning.actor_tuning")]
pub struct ActorTuning {
    pub actor: ActorPath,
    pub values: Json,
    pub schema: Json,
    pub fields: Vec<About>,
}

/// What a `tune` answers: the actor, and only the fields it set, as the actor's tuning then holds them, an object
/// of them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tuning.fields_set")]
pub struct FieldsSet {
    pub actor: ActorPath,
    pub values: Json,
}

/// A field of a tuning, and its doc comment.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct About {
    pub name: Str,
    pub doc: Str,
}

/// What the agent asks `tune` for: the fields of `actor`'s tuning to set, each to the value given, an object of
/// them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tuning.tune_fields")]
pub struct TuneFields {
    /// The path of the actor whose tuning is set.
    #[flag(position)]
    pub actor: ActorPath,
    /// An object of the fields to set, each to the value given.
    #[flag(position)]
    pub values: Json,
}

/// A root the tool lists: its path, its tuning's schema, and its tuning's fields with their doc comments.
pub struct Listed {
    pub actor: ActorPath,
    pub schema: SchemaNodes,
    pub fields: &'static [Declared],
}

/// `list_tuning`. Its sheet's description goes on to name the roots tuned here, which only its worker's list knows.
impl ToolSpec for ListTuning {
    const NAME: &'static str = "list_tuning";
    const DOC: &'static str = "Lists the tuning of each tunable root. Tuning is the values a root takes while the \
        program runs, unlike the settings it starts with. Each is answered with its actor's path, which names it to \
        `tune`, its values, their JSON Schema, and each field's doc comment, which says what the field does and what \
        it keeps to.";
    type Input = Self;
    type Output = TuningList;
}

/// `tune`.
impl ToolSpec for TuneFields {
    const NAME: &'static str = "tune";
    const DOC: &'static str = "Sets fields of one actor's tuning. `values` is an object of the fields to set, each \
        replaced whole by the value given and every other kept, checked against the tuning's schema before anything \
        is sent. The actor may refuse a value past what it can take, saying why. Answers only the fields it set, as \
        the actor then holds them; `list_tuning` reads the whole tuning. The next frame drawn is drawn with it.";
    type Input = Self;
    type Output = FieldsSet;
}
