//! Plain data: values that are only their bytes.
//!
//! The byte layout is ADR-0002, the schema vocabulary ADR-0003, and the
//! codec over a boundary, with `Plain` and the Rust types that implement it,
//! ADR-0004. A value kept behind the kind it is of, a typed blob, is ADR-0063.
//! A program's configuration, the sections its roots read, is
//! ADR-0028, in [`config`].

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
extern crate self as aethereal_data;
#[cfg(any(feature = "std", test))]
extern crate std;

pub mod base64;
mod boundary;
mod bounded_str;
mod budget;
pub mod config;
pub mod constant;
mod digest;
mod envelope;
mod ephemeral;
mod error;
mod field;
mod file_path;
mod fixed_str;
mod fnv;
mod frame;
#[cfg(feature = "json")]
mod json;
mod key;
mod kind;
mod literal;
mod migrate;
mod path;
mod plain;
mod rope;
mod schema;
mod shared_str;
pub mod url;

pub use boundary::{Bare, Boundary, Decode, Element, Encode, Reader, Writer};
pub use bounded_str::BoundedStr;
pub use budget::Budget;
pub use digest::Digest;
pub use envelope::{
    Envelope, EnvelopeError, EnvelopeParts, from_envelope_bytes, peek_envelope_kind, split_envelope, to_envelope_bytes,
    wrap_in_envelope,
};
#[cfg(feature = "json")]
pub use envelope::{
    EnvelopeJson, EnvelopeJsonError, envelope_to_json, envelope_to_pretty_json, reencode_envelope_from_json,
};
pub use ephemeral::Ephemeral;
pub use error::{DecodeError, EncodeError};
pub use file_path::FilePath;
pub use fixed_str::{FixedStr, TooLong};
pub use fnv::Fnv;
pub use frame::{
    FrameError, KIND_PREFIX_BYTES, KindHead, VerifyError, frame_bytes, framed_digest, from_framed_bytes, peek_kind,
    to_framed_bytes, unframe_bytes, unframe_kind, verify_framed,
};
#[cfg(feature = "json")]
pub use json::escape::write as write_json_string;
#[cfg(feature = "json")]
pub use json::reader::read as read_json;
#[cfg(feature = "json")]
pub use json::tree::{Member as JsonMember, Tree as JsonTree, Value as JsonValue};
#[cfg(feature = "json")]
pub use json::{
    Json, JsonArray, JsonAt, JsonError, JsonFault, JsonForm, JsonKeyShape, JsonLayout, JsonObject, JsonPath, JsonStep,
    JsonView, TextFault, from_json, from_value, from_value_at, is_object, json_key_shape, json_schema, json_schema_at,
    parse_json_integer, read_hex, to_json, to_json_at, to_json_pretty, validate_json_float, validate_json_key,
    write_hex, write_json_float, write_json_integer,
};
pub use key::Key;
pub use kind::{IntoKinds, Kind, KindId, KindKey, KindName};
pub use migrate::{Migrate, MigrateError, migrate_field, migrate_nested};
pub use path::{
    ActorId, ActorKey, ActorPath, Generation, Instanced, KeyName, Keyed, PathSegment, PathTooDeep, Singleton, Then,
    TypedKey, generation_key_name, split_generation_key_name,
};
pub use plain::{Plain, from_bytes, read_text, to_bytes};
pub use rope::{Chunks as RopeChunks, Rope, Strs as RopeStrs};
pub use schema::{
    AnswerKey, Answered, DEPTH_LIMIT, Field, FieldBytes, FieldNode, Fields, FieldsNode, Float, Integer, NamedElements,
    NamedFields, NamedSchema, NamedValue, ProtocolSet, Schema, SchemaFault, SchemaNode, SchemaNodes, Shape, Variant,
    VariantNode,
};
pub use shared_str::Str;

/// Derives `Schema`, the codec over every boundary, and `Plain` from one field list (ADR-0004).
///
/// Every field must be `Plain`; a field that is not is a compile error
/// naming it.
///
/// ```compile_fail
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// struct HoldsCell {
///     cell: core::cell::Cell<u32>,
/// }
/// ```
///
/// Two variants sharing one selector is a compile error naming the second.
///
/// ```compile_fail
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// enum Dup {
///     #[plain(selector = 1)]
///     First,
///     #[plain(selector = 1)]
///     Second,
/// }
/// ```
///
/// A `Box` is its contents, so a boxed field builds as the field would.
///
/// ```
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// struct Node {
///     next: Option<Box<u32>>,
/// }
/// ```
///
/// A type that contains itself is a compile error, through a `Box` as
/// without one.
///
/// ```compile_fail
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// struct Node {
///     next: Option<Box<Node>>,
/// }
/// ```
///
/// A lifetime parameter is a compile error; decode owns its data.
///
/// ```compile_fail
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// struct Holder<'a> {
///     value: u32,
/// }
/// ```
///
/// `#[kind(name = "…")]` on the type names it as a kind (ADR-0006): the
/// derive also writes `impl Kind`, bounded as `Schema` is.
///
/// ```
/// use aethereal_data::{KindId, Plain};
///
/// #[derive(Plain)]
/// #[kind(name = "aether.audio.note_on")]
/// struct NoteOn {
///     pitch: u8,
///     velocity: u8,
/// }
///
/// const ID: KindId = KindId::of::<NoteOn>();
/// ```
///
/// A name that does not conform stops the build, though nothing uses the kind.
///
/// ```compile_fail
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.Audio")]
/// struct NoteOn {
///     pitch: u8,
/// }
/// ```
///
/// The attribute holds the name and nothing else, and is written once on the
/// type. Each of these is a compile error saying so: a second `kind`, another
/// key, a name that is not a string literal, no name, and `kind` on a variant.
///
/// ```compile_fail
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.audio.note_on")]
/// #[kind(name = "aether.audio.note_off")]
/// struct NoteOn {
///     pitch: u8,
/// }
/// ```
///
/// ```compile_fail
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.audio.note_on", copy)]
/// struct NoteOn {
///     pitch: u8,
/// }
/// ```
///
/// ```compile_fail
/// use aethereal_data::Plain;
///
/// const NAME: &str = "aether.audio.note_on";
///
/// #[derive(Plain)]
/// #[kind(name = NAME)]
/// struct NoteOn {
///     pitch: u8,
/// }
/// ```
///
/// ```compile_fail
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind()]
/// struct NoteOn {
///     pitch: u8,
/// }
/// ```
///
/// ```compile_fail
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// enum Note {
///     #[kind(name = "aether.audio.note_on")]
///     On,
/// }
/// ```
///
/// A written Rust discriminant without `#[plain(selector = N)]` is a compile error, so a variant's wire selector
/// cannot silently disagree with its written discriminant (ADR-0004):
///
/// ```compile_fail
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// enum Mode {
///     Off = 3,
///     On = 7,
/// }
/// ```
///
/// With explicit `#[plain(selector = N)]` alongside the discriminant, the enum builds:
///
/// ```
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[repr(u8)]
/// enum Mode {
///     #[plain(selector = 3)]
///     Off = 3,
///     #[plain(selector = 7)]
///     On = 7,
/// }
/// ```
pub use aethereal_data_derive::Plain;

/// Derives `Schema` and the codec over every boundary, for a type that holds a bound value (ADR-0004).
///
/// It writes the codec `Plain` writes and does not state `Plain`: the type
/// crosses exactly the boundaries all its fields cross. `#[kind(name = "…")]`
/// names the type as a kind, as it does on `Plain`.
pub use aethereal_data_derive::Bound;

/// Derives `Key` for a struct with exactly one field (ADR-0004).
///
/// Anything else is a compile error saying so.
///
/// ```compile_fail
/// use aethereal_data::{Key, Plain};
///
/// #[derive(Plain, Key)]
/// struct Pair {
///     first: u64,
///     second: u64,
/// }
/// ```
pub use aethereal_data_derive::Key;

/// Derives [`Migrate`] for a struct or enum so values written under another layout of its kind project field-by-field
/// by name through [`NamedSchema`] and [`NamedFields`] (ADR-0054, ADR-0063).
pub use aethereal_data_derive::Migrate;

/// Names a type as a kind, written above its derive, `#[kind(name = "…")]`, and writes it erased in the builds without
/// a feature, `erase(without = "…")`, whose resources and actors those builds lack (ADR-0006).
///
/// It is written by its path, `#[aethereal_data::kind(…)]`, above the derives, never imported: a derive's own helper
/// `#[kind(name = "…")]` beneath the derive names a kind as ever, and a `kind` imported beside it would be ambiguous
/// with that helper. With `erase`, the type is written as it is in the builds with the feature, and with each
/// `Handle<R>` and `Given<R>` it holds wrapping `aethereal_actor::Erased`, and each `Held<A>` and `ActorRef<T>`
/// wrapping `()`, in the builds without. Those four are laid out alike whatever they wrap, so the kind has one id in
/// every build. A `ProtocolRef<P>` or `Subscribers<P>`, laid out with `P`'s protocol, is never rewritten, nor is any
/// other type: one the builds without the feature lack is an error where it is named.
///
/// ```text
/// #[aethereal_data::kind(name = "aether.render", erase(without = "host"))]
/// #[derive(Bound)]
/// pub struct Renderer {
///     gpu: Handle<Gpu>,
/// }
/// ```
///
/// `erase` names its feature, as which builds hold the type as written is the crate's to say:
///
/// ```compile_fail
/// use aethereal_data::Bound;
///
/// #[aethereal_data::kind(name = "aether.doc.erased", erase)]
/// #[derive(Bound)]
/// pub struct Erased {
///     count: u64,
/// }
/// ```
pub use aethereal_data_derive::kind;

/// Items the derives expand to; not part of the public interface.
#[doc(hidden)]
pub mod __derive {
    /// Makes the handle of a settings kind's field, for the emitted handle constants.
    pub use crate::field::field;
    /// Reads a selector the emitted decode code calls.
    pub use crate::plain::read_selector;
    /// Writes a selector the emitted encode code calls.
    pub use crate::plain::write_selector;
    /// Writes `fixed!`, handed the crate's path first.
    pub use aethereal_data_derive::__fixed as fixed;
    /// Writes `text!`, handed the crate's path first.
    pub use aethereal_data_derive::__text as text;
}
