//! Kinds the `kind` and `same_layout` tests share (ADR-0006).

use crate::{
    AnswerKey, Answered, Boundary, Budget, Decode, DecodeError, Element, Encode, EncodeError, FieldNode, Key, Kind,
    KindKey, Plain, Reader, Schema, SchemaNode, SchemaNodes, Shape, Str, Writer, from_bytes, to_bytes,
};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use core::cmp::Ordering;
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
    label: Str,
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
    Say(Str, u16),
}

/// A struct holding maps and a set.
#[derive(Plain)]
#[kind(name = "test.ledger")]
pub struct Ledger {
    balances: BTreeMap<u64, i64>,
    notes: BTreeMap<Str, (u32, bool)>,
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
    title: Str,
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
        text: Str,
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
    Say(Str, u16),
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

/// A link to `K` written as four bytes: the shape a typed content link has, for the tests of a crate below the one that
/// has it (ADR-0063).
pub struct LinkTo<K>(pub [u8; 4], PhantomData<K>);

impl<K> LinkTo<K> {
    /// The link written as `bytes`.
    pub const fn new(bytes: [u8; 4]) -> Self {
        Self(bytes, PhantomData)
    }
}

impl<K: Kind> Schema for LinkTo<K> {
    const SHAPE: Shape = Shape::Link { written: &<[u8; 4]>::SHAPE, kind: Some(K::KEY) };
}

impl<B: Boundary, K> Encode<B> for LinkTo<K> {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.0.encode(out)
    }
}

impl<B: Boundary, K> Decode<B> for LinkTo<K> {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        <[u8; 4]>::decode(input).map(Self::new)
    }
}

impl<K: Kind> Plain for LinkTo<K> {}

impl<K: Kind> Key for LinkTo<K> {}

impl<B: Boundary, K> Element<B> for LinkTo<K> {}

impl<K> PartialEq for LinkTo<K> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<K> Eq for LinkTo<K> {}

impl<K> PartialOrd for LinkTo<K> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<K> Ord for LinkTo<K> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
}

/// A link written as `T`, whose bytes name the kind it links to themselves: the shape an erased content link has
/// (ADR-0063).
pub struct Unkeyed<T>(pub T);

impl<T: Schema> Schema for Unkeyed<T> {
    const SHAPE: Shape = Shape::Link { written: &T::SHAPE, kind: None };
}

impl<B: Boundary, T: Encode<B>> Encode<B> for Unkeyed<T> {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.0.encode(out)
    }
}

impl<B: Boundary, T: Decode<B>> Decode<B> for Unkeyed<T> {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        T::decode(input).map(Self)
    }
}

impl<T: Plain> Plain for Unkeyed<T> {}

impl<B: Boundary, T> Element<B> for Unkeyed<T> {}

/// What an erased link is written as: the key of the kind it links to, then the four bytes of the link.
#[derive(Plain)]
pub struct Named {
    /// The key of the kind it links to.
    pub kind: KindKey,
    /// The link's bytes.
    pub bytes: [u8; 4],
}

/// Kinds that hold a link written as four bytes, which differ only in what the link names: one name, so their ids
/// differ by their layouts alone.
#[derive(Plain)]
#[kind(name = "test.linking")]
pub struct LinkingNoteOn {
    to: LinkTo<NoteOn>,
}

/// `LinkingNoteOn` linking to `Path` instead.
#[derive(Plain)]
#[kind(name = "test.linking")]
pub struct LinkingPath {
    to: LinkTo<Path>,
}

/// `LinkingNoteOn` with a link that names no kind.
#[derive(Plain)]
#[kind(name = "test.linking")]
pub struct LinkingUnkeyed {
    to: Unkeyed<[u8; 4]>,
}

/// `LinkingNoteOn` with its link's four bytes held bare.
#[derive(Plain)]
#[kind(name = "test.linking")]
pub struct LinkingBare {
    to: [u8; 4],
}

/// A kind that links to itself, through a sequence and an option: its shape names its own key, never its own shape.
#[derive(Plain)]
#[kind(name = "test.tree")]
pub struct Tree {
    children: Vec<LinkTo<Self>>,
    parent: Option<LinkTo<Self>>,
    label: Str,
}

/// `Tree` with its links held bare.
#[derive(Plain)]
#[kind(name = "test.tree")]
pub struct BareTree {
    children: Vec<[u8; 4]>,
    parent: Option<[u8; 4]>,
    label: Str,
}

/// A flat schema of `depth` structs over `leaf`: each has two fields, and both name the level below.
pub fn doubling(depth: u32, prefix: &str, leaf: SchemaNode) -> SchemaNodes {
    let mut levels = Vec::new();
    for level in 0..depth {
        let name = Str::from_args(format_args!("{prefix}{level}"));
        let fields = Vec::from([
            FieldNode { name: Str::from_static("left"), shape: level },
            FieldNode { name: Str::from_static("right"), shape: level },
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
