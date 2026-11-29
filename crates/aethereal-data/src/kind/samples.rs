//! Kinds the `kind` and `same_layout` tests share (ADR-0006).

use crate::{
    AnswerKey, Answered, Boundary, Budget, Decode, DecodeError, Encode, EncodeError, FieldNode, Kind, Plain, Reader,
    Schema, SchemaNode, SchemaNodes, Shape, Writer, from_bytes, to_bytes,
};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::iter::once;
use core::marker::PhantomData;

/// Two bytes the layout and id tests hash.
#[derive(Plain)]
#[kind(name = "aether.audio.note_on")]
pub struct NoteOn {
    pitch: u8,
    velocity: u8,
}

/// Two floats; not a kind, only a shape the tests share.
#[derive(Plain)]
pub struct Point {
    x: f32,
    y: f32,
}

/// A struct touching every leaf shape the tests hash.
#[derive(Plain)]
#[kind(name = "test.path")]
pub struct Path {
    label: String,
    points: Vec<Point>,
    origin: Point,
    closed: bool,
    weights: [f64; 3],
    parent: Option<u64>,
    raw: Vec<u8>,
}

/// An enum with an empty, a named, and an unnamed variant.
#[derive(Plain)]
#[kind(name = "test.command")]
pub enum Command {
    Stop,
    #[plain(selector = 7)]
    Move {
        dx: i32,
        dy: i32,
    },
    Say(String, u16),
}

/// A struct holding maps and a set.
#[derive(Plain)]
#[kind(name = "test.ledger")]
pub struct Ledger {
    balances: BTreeMap<u64, i64>,
    notes: BTreeMap<String, (u32, bool)>,
    marks: BTreeSet<u16>,
}

/// Two floats under other names; the `Point` its copies use.
#[derive(Plain)]
pub struct Spot {
    across: f32,
    up: f32,
}

/// `Path` with every field and struct renamed and `Point` replaced by `Spot`.
#[derive(Plain)]
#[kind(name = "test.path")]
pub struct Route {
    title: String,
    stops: Vec<Spot>,
    start: Spot,
    done: bool,
    factors: [f64; 3],
    previous: Option<u64>,
    blob: Vec<u8>,
}

/// `Command` renamed, with named and unnamed fields swapped on purpose.
#[derive(Plain)]
#[kind(name = "test.command")]
pub enum Renamed {
    Halt,
    #[plain(selector = 7)]
    Go(i32, i32),
    Speak {
        text: String,
        volume: u16,
    },
}

/// `Command` with the middle selector changed.
#[derive(Plain)]
#[kind(name = "test.command")]
pub enum Reselected {
    Stop,
    #[plain(selector = 8)]
    Move {
        dx: i32,
        dy: i32,
    },
    Say(String, u16),
}

/// `NoteOn` with the second byte widened.
#[derive(Plain)]
#[kind(name = "aether.audio.note_on")]
pub struct Wide {
    pitch: u8,
    velocity: u16,
}

/// `NoteOn` under another name.
#[derive(Plain)]
#[kind(name = "aether.audio.note_off")]
pub struct NoteOff {
    pitch: u8,
    velocity: u8,
}

/// A reference written as a `u64` and laid out with the protocol `P` names: the shape a `ProtocolRef` has, for the
/// tests of a crate below the one that has it (ADR-0016).
pub struct To<P>(PhantomData<P>);

/// A protocol a [`To`] names.
pub trait Takes {
    /// Its kinds, by their keys, each with what it is answered with.
    const PROTOCOL: &'static [Answered];
}

impl<A: Kind> Takes for (A,) {
    const PROTOCOL: &'static [Answered] = &[Answered::told(A::KEY)];
}

impl<A: Kind, B: Kind> Takes for (A, B) {
    const PROTOCOL: &'static [Answered] = &[Answered::told(A::KEY), Answered::told(B::KEY)];
}

impl<P: Takes> Schema for To<P> {
    const SHAPE: Shape = Shape::Reference { written: &u64::SHAPE, protocol: P::PROTOCOL };
}

impl<B: Boundary, P> Encode<B> for To<P> {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        0u64.encode(out)
    }
}

impl<B: Boundary, P> Decode<B> for To<P> {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        u64::decode(input).map(|_| Self(PhantomData))
    }
}

impl<P: Takes> Plain for To<P> {}

/// A kind holding a reference to a protocol that takes it, as `aether.window.pointed` does.
#[derive(Plain)]
#[kind(name = "test.echo")]
pub struct Echo {
    back: To<(Self,)>,
    hops: u8,
}

/// A generic kind, which a reference names by its id.
#[derive(Plain)]
#[kind(name = "test.boxed")]
pub struct Boxed<T> {
    value: T,
}

/// A reference to a generic kind and a named one.
#[derive(Plain)]
#[kind(name = "test.holder")]
pub struct Holder {
    to: To<(Boxed<u8>, NoteOn)>,
}

/// `Holder` with its named kind at another layout: `Wide` is `aether.audio.note_on` widened.
#[derive(Plain)]
#[kind(name = "test.holder")]
pub struct HolderOfWide {
    to: To<(Boxed<u8>, Wide)>,
}

/// `Holder` with its generic kind at another layout.
#[derive(Plain)]
#[kind(name = "test.holder")]
pub struct HolderOfWider {
    to: To<(Boxed<u16>, NoteOn)>,
}

/// A protocol that takes `Asking`, answered with a `NoteOn`, and a generic kind, told; `Asking` is listed twice, and
/// keeps the answer of its first entry.
pub struct Asks;

impl Takes for Asks {
    const PROTOCOL: &'static [Answered] = &[
        Answered { kind: Asking::KEY, answer: AnswerKey::Kind(NoteOn::KEY) },
        Answered::told(<Boxed<u8>>::KEY),
        Answered::told(Asking::KEY),
    ];
}

/// A kind holding a reference to a protocol that takes it and answers it.
#[derive(Plain)]
#[kind(name = "test.asking")]
pub struct Asking {
    back: To<Asks>,
    n: u32,
}

/// A flat schema of `depth` structs over `leaf`: each has two fields, and both name the level below.
pub fn doubling(depth: u32, prefix: &str, leaf: SchemaNode) -> SchemaNodes {
    let mut levels = Vec::new();
    for level in 0..depth {
        let name = format!("{prefix}{level}");
        let fields = Vec::from([
            FieldNode { name: String::from("left"), shape: level },
            FieldNode { name: String::from("right"), shape: level },
        ]);
        levels.push(SchemaNode::Struct { name, fields });
    }
    let nodes: Vec<SchemaNode> = once(leaf).chain(levels).collect();
    let Ok(bytes) = to_bytes(&nodes) else {
        panic!("a doubling schema encodes");
    };
    let Ok(schema) = from_bytes::<SchemaNodes>(&bytes, &mut Budget::new(1 << 20)) else {
        panic!("a doubling schema decodes");
    };

    schema
}
