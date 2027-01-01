//! Self-describing typed blobs: a value's flat schema paired with its framed bytes (ADR-0063).
//!
//! A plain framed blob ([`to_framed_bytes`]) carries only its 16-byte [`KindHead`] before its payload, assuming the
//! reader either shares the writer's exact layout or holds a sidecar schema table (such as a journal's `schemas` table,
//! or in-flight wire and ephemeral blobs). Standalone files persisted on disk or on repository branches have no sidecar
//! schema table and must survive layout evolution on their own.
//!
//! [`Envelope`] is a frozen outer kind (`aether.data.envelope`) framed by the same [`to_framed_bytes`] format—with no
//! custom container format—carrying two `Vec<u8>` fields:
//!
//! - `schema`: raw `Plain`-encoded [`SchemaNodes`] bytes describing the inner value's layout. Keeping the schema as raw
//!   bytes rather than a `SchemaNodes` field keeps `Envelope`'s [`KindId`] invariant as future `SchemaNode` variants are
//!   appended.
//! - `inner`: the standard 16-byte framed blob produced by [`to_framed_bytes`].
//!
//! Reading an envelope via [`from_envelope_bytes`] peels the outer frame in place with zero heap allocation
//! ([`split_envelope`]) and inspects the inner [`KindHead`]:
//!
//! - **Fast path** (`head.id == KindId::of::<K>()`): skips `schema` completely and decodes the inner payload directly
//!   through [`from_bytes`].
//! - **Migrate path** (`head.key == K::KEY`, `head.id != KindId::of::<K>()`): decodes [`SchemaNodes`] from `schema`
//!   within the caller's [`Budget`] and projects the payload field-by-field through [`Migrate`].
//!
//! With the `json` feature enabled, `envelope_to_json` renders any envelope to JSON from its embedded schema alone,
//! without requiring the inner Rust type.

use crate::plain::{read_count, take_bytes};
use crate::{
    Bare, Budget, DecodeError, EncodeError, FrameError, KIND_PREFIX_BYTES, Kind, KindHead, KindId, Migrate,
    MigrateError, NamedSchema, Plain, SchemaNodes, from_bytes, peek_kind, to_bytes, to_framed_bytes, unframe_kind,
};
#[cfg(feature = "json")]
use crate::{
    Json, JsonError, JsonFault, SchemaFault, SchemaNode, Str, frame_bytes, from_json, text, to_json, to_json_pretty,
};
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// A self-describing typed blob: raw flat-schema bytes paired with an inner framed blob (ADR-0063).
///
/// Framed with standard [`to_framed_bytes`] and decodable with [`from_framed_bytes`](crate::from_framed_bytes). Storing
/// `schema` as raw `Plain`-encoded [`SchemaNodes`] bytes keeps `Envelope`'s [`KindId`] fixed even when new
/// `SchemaNode` variants are appended.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.data.envelope")]
pub struct Envelope {
    /// Raw `Plain`-encoded [`SchemaNodes`] describing the layout `inner` was written under.
    pub schema: Vec<u8>,
    /// Standard 16-byte framed blob (`[KindKey][KindId][Plain payload]`) of the inner value.
    pub inner: Vec<u8>,
}

/// Borrowed slices peeled in place from an encoded [`Envelope`] blob without allocation or copying (ADR-0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EnvelopeParts<'a> {
    /// Raw `Plain`-encoded [`SchemaNodes`] bytes describing the layout `inner` was written under.
    pub schema: &'a [u8],
    /// The complete inner 16-byte framed blob (`[KindKey][KindId][Plain payload]`).
    pub inner: &'a [u8],
    /// The 16-byte kind head peeked from the front of `inner`.
    pub head: KindHead,
}

/// Peels an encoded [`Envelope`] blob in place with zero heap allocation and zero payload copying (ADR-0063).
///
/// Validates the outer `Envelope` frame head, reads both length-prefixed slices (`schema` and `inner`) matching
/// `Plain`'s exact wire format, rejects trailing bytes after `inner`, and peeks the inner [`KindHead`].
///
/// # Errors
///
/// Returns [`EnvelopeError::Outer`] when the outer frame is truncated, holds another kind, has an outdated layout, is
/// cut short within `schema` or `inner`, or has trailing bytes after `inner`. Returns [`EnvelopeError::Inner`] when
/// `inner` is shorter than its 16-byte [`KindHead`].
pub fn split_envelope(bytes: &[u8]) -> Result<EnvelopeParts<'_>, EnvelopeError> {
    let mut input = unframe_kind::<Envelope>(bytes).map_err(EnvelopeError::Outer)?;
    let schema = take_length_prefixed(&mut input)?;
    let inner = take_length_prefixed(&mut input)?;

    if !input.is_empty() {
        return Err(outer_decode(DecodeError::TrailingBytes { count: input.len() }));
    }

    let head = peek_kind(inner).map_err(EnvelopeError::Inner)?;

    Ok(EnvelopeParts { schema, inner, head })
}

/// Peeks the inner [`KindHead`] of an encoded [`Envelope`] blob without allocating or decoding its schema (ADR-0063).
///
/// # Errors
///
/// As [`split_envelope`].
pub fn peek_envelope_kind(bytes: &[u8]) -> Result<KindHead, EnvelopeError> {
    let parts = split_envelope(bytes)?;

    Ok(parts.head)
}

/// Encodes `value` into a self-describing [`Envelope`] blob framed with [`to_framed_bytes`] (ADR-0063).
///
/// # Errors
///
/// Returns [`EncodeError`] when the value, its flat schema, or the resulting envelope exceeds plain-data count limits.
pub fn to_envelope_bytes<K: Plain + Kind>(value: &K) -> Result<Vec<u8>, EncodeError> {
    let schema = to_bytes(&SchemaNodes::of(&K::SHAPE))?;
    let inner = to_framed_bytes(value)?;
    let envelope = Envelope { schema, inner };

    to_framed_bytes(&envelope)
}

/// Wraps an already-framed blob `framed` of kind `K` into a self-describing [`Envelope`] blob (ADR-0063).
///
/// Validates `framed` against `K`'s key and current layout via [`unframe_kind`] before attaching `K::SHAPE`, so bytes
/// of another kind or an outdated layout can never be paired with `K`'s schema.
///
/// # Errors
///
/// Returns [`EnvelopeError::Inner`] when `framed` does not carry `K`'s exact [`KindHead`], or
/// [`EnvelopeError::Encode`] when encoding the schema or envelope exceeds plain-data count limits.
pub fn wrap_in_envelope<K: Kind>(framed: &[u8]) -> Result<Vec<u8>, EnvelopeError> {
    unframe_kind::<K>(framed).map_err(EnvelopeError::Inner)?;
    let schema = to_bytes(&SchemaNodes::of(&K::SHAPE)).map_err(EnvelopeError::Encode)?;
    let envelope = Envelope { schema, inner: framed.to_vec() };

    to_framed_bytes(&envelope).map_err(EnvelopeError::Encode)
}

/// Decodes a value of kind `K` from a self-describing [`Envelope`] blob, charging allocations to `budget` (ADR-0063).
///
/// When the inner [`KindId`] matches `KindId::of::<K>()`, takes the O(1) fast path: `schema` is never decoded and the
/// inner payload is decoded directly via [`from_bytes`]. When the inner [`KindKey`](crate::KindKey) matches `K::KEY`
/// under a different [`KindId`], decodes the embedded [`SchemaNodes`] within `budget` and migrates the payload through
/// [`Migrate`].
///
/// # Errors
///
/// - [`EnvelopeError::Outer`] when the outer `Envelope` frame is malformed.
/// - [`EnvelopeError::Inner`] when the inner frame is truncated, holds another kind, or fails fast-path decoding.
/// - [`EnvelopeError::Schema`] when the embedded [`SchemaNodes`] cannot be decoded within `budget` on the migrate path.
/// - [`EnvelopeError::Migrate`] when migrating from the prior layout fails.
pub fn from_envelope_bytes<K: Plain + Kind + Migrate<Bare>>(
    bytes: &[u8],
    budget: &mut Budget,
) -> Result<K, EnvelopeError> {
    let parts = split_envelope(bytes)?;
    if parts.head.key != K::KEY {
        return Err(EnvelopeError::Inner(FrameError::WrongKind { expected: K::KEY, found: parts.head.key }));
    }

    let payload = inner_payload(parts.inner)?;
    if parts.head.id == KindId::of::<K>() {
        return from_bytes(payload, budget).map_err(inner_decode);
    }

    let nodes = from_bytes::<SchemaNodes>(parts.schema, budget).map_err(EnvelopeError::Schema)?;
    let named = NamedSchema::of(&nodes);

    K::migrate(&named, payload, budget).map_err(EnvelopeError::Migrate)
}

/// Pretty-printed JSON rendering of an [`Envelope`] together with its inner kind head and root schema name
/// (ADR-0007, ADR-0063).
#[cfg(feature = "json")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvelopeJson {
    /// The 16-byte inner kind head (`key` and `id`) peeled from the envelope.
    pub head: KindHead,
    /// Root type name recorded in the embedded [`SchemaNodes`], or a hex key fallback for unnamed root shapes.
    pub kind_name: Str,
    /// Pretty-printed JSON text of the inner value.
    pub json: Json,
}

/// Renders any encoded [`Envelope`] blob to [`Json`] using its embedded [`SchemaNodes`], without requiring the inner
/// Rust type (ADR-0007, ADR-0063).
///
/// Allocations for decoding the embedded schema and formatting the resulting JSON text are charged to `budget`.
///
/// # Errors
///
/// - [`EnvelopeError::Outer`] when the outer `Envelope` frame is malformed.
/// - [`EnvelopeError::Inner`] when the inner frame is truncated or its payload does not conform to its embedded schema
///   within `budget`.
/// - [`EnvelopeError::Schema`] when the embedded [`SchemaNodes`] cannot be decoded or exceeds
///   [`DEPTH_LIMIT`](crate::DEPTH_LIMIT).
#[cfg(feature = "json")]
pub fn envelope_to_json(bytes: &[u8], budget: &mut Budget) -> Result<Json, EnvelopeError> {
    let parts = split_envelope(bytes)?;
    let payload = inner_payload(parts.inner)?;
    let nodes = from_bytes::<SchemaNodes>(parts.schema, budget).map_err(EnvelopeError::Schema)?;
    let root = nodes.count().saturating_sub(1);
    let text = to_json(&nodes, payload, budget).map_err(|error| json_fault(&error, root))?;

    Ok(Json::written(text))
}

/// Renders any encoded [`Envelope`] blob to pretty-printed [`Json`] alongside its inner [`KindHead`] and root schema
/// name (ADR-0007, ADR-0063).
///
/// Allocations for decoding the embedded schema and formatting the resulting JSON text are charged to `budget`.
///
/// # Errors
///
/// As [`envelope_to_json`].
#[cfg(feature = "json")]
pub fn envelope_to_pretty_json(bytes: &[u8], budget: &mut Budget) -> Result<EnvelopeJson, EnvelopeError> {
    let parts = split_envelope(bytes)?;
    let payload = inner_payload(parts.inner)?;
    let nodes = from_bytes::<SchemaNodes>(parts.schema, budget).map_err(EnvelopeError::Schema)?;
    let root = nodes.count().saturating_sub(1);
    let kind_name = schema_root_name(&nodes, parts.head);
    let json = to_json_pretty(&nodes, payload, budget).map_err(|error| json_fault(&error, root))?;

    Ok(EnvelopeJson { head: parts.head, kind_name, json })
}

/// Validates replacement `json` against `existing_envelope`'s embedded [`SchemaNodes`] and re-encodes it into a
/// canonical [`Envelope`] blob preserving the exact inner [`KindHead`] and embedded schema bytes (ADR-0007, ADR-0063).
///
/// Allocations for decoding the embedded schema, parsing `json`, and verifying round-trip integrity of the newly
/// encoded envelope are charged to `budget`.
///
/// # Errors
///
/// - [`EnvelopeJsonError::Envelope`] when `existing_envelope` is malformed, its embedded schema cannot be decoded
///   within `budget`, or encoding the resulting envelope exceeds plain-data count limits.
/// - [`EnvelopeJsonError::Json`] when `json` is malformed or fails schema validation (preserving the exact
///   [`JsonPath`](crate::JsonPath) and [`JsonFault`]).
#[cfg(feature = "json")]
pub fn reencode_envelope_from_json(
    existing_envelope: &[u8],
    json: &str,
    budget: &mut Budget,
) -> Result<Vec<u8>, EnvelopeJsonError> {
    let parts = split_envelope(existing_envelope)?;
    let _ = inner_payload(parts.inner)?;
    let nodes = from_bytes::<SchemaNodes>(parts.schema, budget).map_err(EnvelopeError::Schema)?;
    let payload = from_json(&nodes, json, budget)?;
    let inner = frame_bytes(parts.head.key, parts.head.id, &payload);
    let envelope = Envelope { schema: parts.schema.to_vec(), inner };
    let encoded = to_framed_bytes(&envelope).map_err(EnvelopeError::Encode)?;

    // Verify round-trip framing and schema readability before handing back the canonical bytes.
    let verified = split_envelope(&encoded)?;
    let verified_payload = inner_payload(verified.inner)?;
    let _ = to_json(&nodes, verified_payload, budget)?;

    Ok(encoded)
}

/// Why re-encoding an [`Envelope`] from JSON text failed (ADR-0007, ADR-0063).
#[cfg(feature = "json")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvelopeJsonError {
    /// The existing envelope frame, embedded schema, or resulting envelope encoding failed.
    Envelope(EnvelopeError),
    /// The replacement JSON text is malformed or does not conform to the envelope's embedded schema.
    Json(JsonError),
}

#[cfg(feature = "json")]
impl From<EnvelopeError> for EnvelopeJsonError {
    fn from(error: EnvelopeError) -> Self {
        Self::Envelope(error)
    }
}

#[cfg(feature = "json")]
impl From<JsonError> for EnvelopeJsonError {
    fn from(error: JsonError) -> Self {
        Self::Json(error)
    }
}

#[cfg(feature = "json")]
impl fmt::Display for EnvelopeJsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Envelope(error) => fmt::Display::fmt(error, f),
            Self::Json(error) => fmt::Display::fmt(error, f),
        }
    }
}

#[cfg(feature = "json")]
impl Error for EnvelopeJsonError {}

/// Why a self-describing [`Envelope`] blob could not be peeled, wrapped, decoded, or rendered (ADR-0063).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnvelopeError {
    /// The outer `Envelope` frame is truncated, holds another kind, has an outdated layout, or fails to decode.
    Outer(FrameError),
    /// The inner framed blob is truncated, holds another kind, or fails to decode.
    Inner(FrameError),
    /// The embedded [`SchemaNodes`] bytes do not decode as a valid schema within the budget.
    Schema(DecodeError),
    /// The inner value written under a prior layout could not migrate into the current type.
    Migrate(MigrateError),
    /// Encoding the embedded schema or envelope exceeded plain-data count limits.
    Encode(EncodeError),
}

impl fmt::Display for EnvelopeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Outer(error) => write!(f, "envelope outer frame: {error}"),
            Self::Inner(error) => write!(f, "envelope inner frame: {error}"),
            Self::Schema(error) => write!(f, "envelope schema: {error}"),
            Self::Migrate(error) => write!(f, "envelope migrate: {error}"),
            Self::Encode(error) => write!(f, "envelope encode: {error}"),
        }
    }
}

impl Error for EnvelopeError {}

/// Reads one `Plain` length-prefixed byte slice (`Vec<u8>`) without allocating or copying.
fn take_length_prefixed<'a>(input: &mut &'a [u8]) -> Result<&'a [u8], EnvelopeError> {
    let count = read_count(input).map_err(outer_decode)?;
    let length = count as usize;

    take_bytes(input, length).map_err(outer_decode)
}

/// Returns the inner payload slice past its 16-byte [`KindHead`].
fn inner_payload(inner: &[u8]) -> Result<&[u8], EnvelopeError> {
    inner.get(KIND_PREFIX_BYTES..).ok_or(EnvelopeError::Inner(FrameError::Truncated { length: inner.len() }))
}

/// Wraps a decode error from the outer `Envelope` body.
const fn outer_decode(error: DecodeError) -> EnvelopeError {
    EnvelopeError::Outer(FrameError::Decode(error))
}

/// Wraps a decode error from the inner framed payload.
const fn inner_decode(error: DecodeError) -> EnvelopeError {
    EnvelopeError::Inner(FrameError::Decode(error))
}

/// Returns the root type name recorded in `nodes`, or a hex key fallback for unnamed root shapes.
#[cfg(feature = "json")]
fn schema_root_name(nodes: &SchemaNodes, head: KindHead) -> Str {
    match nodes.root() {
        SchemaNode::Struct { name, .. } | SchemaNode::Enum { name, .. } => name.clone(),
        _ => {
            let bits = u64::from_le_bytes(head.key.plain_bytes());
            text!("kind:{bits:016x}")
        }
    }
}

/// Maps a JSON walk failure over the inner bytes to the matching [`EnvelopeError`].
#[cfg(feature = "json")]
fn json_fault(error: &JsonError, root: u32) -> EnvelopeError {
    match error.fault() {
        JsonFault::Decode(fault) => inner_decode(fault),
        JsonFault::SchemaTooDeep => {
            EnvelopeError::Schema(DecodeError::InvalidSchema { node: root, fault: SchemaFault::TooDeep })
        }
        JsonFault::UnknownSelector(selector) => {
            inner_decode(DecodeError::InvalidSelector { name: "named by a schema", selector })
        }
        _ => inner_decode(DecodeError::InvalidJson),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Answered, FieldNode, FieldsNode, Float, Integer, Migrate, Schema, SchemaNode, Str, VariantNode,
        from_framed_bytes, text,
    };
    use alloc::vec;

    #[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
    #[kind(name = "test.envelope.note")]
    struct Note {
        pitch: u32,
        tags: Vec<u8>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
    #[kind(name = "test.envelope.note")]
    struct OlderNote {
        pitch: u32,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
    #[kind(name = "test.envelope.note")]
    struct MigratedNote {
        tags: Vec<u8>,
        pitch: u32,
        #[migrate(default)]
        label: Str,
        #[migrate(default = 7)]
        weight: u32,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
    #[kind(name = "test.envelope.note")]
    struct StrictNote {
        pitch: u32,
        required_name: Str,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
    #[kind(name = "test.envelope.note")]
    struct MismatchedNote {
        pitch: Str,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
    #[kind(name = "test.envelope.rest")]
    struct Rest {
        pitch: u32,
        tags: Vec<u8>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
    struct InnerOld {
        title: Str,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
    struct InnerNew {
        title: Str,
        #[migrate(default = 3)]
        priority: u32,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
    #[kind(name = "test.envelope.doc")]
    struct DocOld {
        id: u32,
        meta: InnerOld,
        obsolete: u64,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
    #[kind(name = "test.envelope.doc")]
    struct DocNew {
        #[migrate(nested)]
        meta: InnerNew,
        id: u32,
        #[migrate(default)]
        archived: bool,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
    #[kind(name = "test.envelope.event")]
    enum EventOld {
        Created { id: u32 },
        Deleted(Str),
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
    #[kind(name = "test.envelope.event")]
    enum EventNew {
        Deleted(Str),
        Created {
            id: u32,
            #[migrate(default)]
            author: Str,
        },
    }

    fn sample_note() -> Note {
        Note { pitch: 440, tags: vec![1, 2, 3] }
    }

    #[test]
    fn envelope_wire_layout_matches_framed_envelope_and_pins_identity() {
        // Catches any drift in Envelope::KEY, KindId::of::<Envelope>(), or split_envelope vs from_framed_bytes.
        // Tripwire: every standalone self-describing file on disk or in a branch carries this outer head (ADR-0063).
        let key_bits = u64::from_le_bytes(Envelope::KEY.plain_bytes());
        let id_bits = u64::from_le_bytes(KindId::of::<Envelope>().plain_bytes());
        assert_eq!(key_bits, 0x1757_f3e6_42c1_f51c);
        assert_eq!(id_bits, 0x0413_4b4c_0510_5b6b);

        assert_eq!(
            KindId::from_description(&Envelope::NAME, &SchemaNodes::of(&Envelope::SHAPE)),
            KindId::of::<Envelope>()
        );

        let note = sample_note();
        let encoded = to_envelope_bytes(&note).expect("encode envelope");
        let manual = Envelope {
            schema: to_bytes(&SchemaNodes::of(&Note::SHAPE)).expect("encode schema"),
            inner: to_framed_bytes(&note).expect("encode inner"),
        };
        let manual_framed = to_framed_bytes(&manual).expect("frame manual envelope");
        assert_eq!(encoded, manual_framed);

        let mut budget = Budget::new(4096);
        let decoded_outer = from_framed_bytes::<Envelope>(&encoded, &mut budget).expect("decode outer envelope");
        assert_eq!(decoded_outer, manual);

        let parts = split_envelope(&encoded).expect("split envelope");
        assert_eq!(parts.schema, manual.schema.as_slice());
        assert_eq!(parts.inner, manual.inner.as_slice());
        assert_eq!(parts.head, KindHead::of::<Note>());

        assert_eq!(peek_envelope_kind(&encoded), Ok(KindHead::of::<Note>()));
    }

    #[test]
    fn schema_node_wire_selectors_remain_append_only() {
        // Catches any reordering or insertion before existing SchemaNode variants, which would corrupt embedded schemas.
        // Tripwire: SchemaNode variants 0..=15 are append-only wire opcodes persisted inside Envelope::schema (ADR-0063).
        let samples: [SchemaNode; 16] = [
            SchemaNode::Boolean,
            SchemaNode::Integer(Integer::U32),
            SchemaNode::Float(Float::F64),
            SchemaNode::String,
            SchemaNode::Bytes,
            SchemaNode::Option(0),
            SchemaNode::Sequence(0),
            SchemaNode::Array { element: 0, length: 4 },
            SchemaNode::Map { key: 0, value: 0 },
            SchemaNode::Struct { name: text!("S"), fields: vec![FieldNode { name: text!("a"), shape: 0 }] },
            SchemaNode::Tuple { elements: vec![0] },
            SchemaNode::Enum {
                name: text!("E"),
                variants: vec![VariantNode { name: text!("V"), selector: 0, fields: FieldsNode::Unnamed(vec![]) }],
            },
            SchemaNode::Json,
            SchemaNode::Reference { written: 0, protocol: Vec::<Answered>::new() },
            SchemaNode::Set(0),
            SchemaNode::Link { written: 0, kind: Some(Note::KEY) },
        ];

        for (index, node) in samples.iter().enumerate() {
            let expected = match node {
                SchemaNode::Boolean => 0u32,
                SchemaNode::Integer(_) => 1,
                SchemaNode::Float(_) => 2,
                SchemaNode::String => 3,
                SchemaNode::Bytes => 4,
                SchemaNode::Option(_) => 5,
                SchemaNode::Sequence(_) => 6,
                SchemaNode::Array { .. } => 7,
                SchemaNode::Map { .. } => 8,
                SchemaNode::Struct { .. } => 9,
                SchemaNode::Tuple { .. } => 10,
                SchemaNode::Enum { .. } => 11,
                SchemaNode::Json => 12,
                SchemaNode::Reference { .. } => 13,
                SchemaNode::Set(_) => 14,
                SchemaNode::Link { .. } => 15,
            };
            assert_eq!(u32::try_from(index), Ok(expected));

            let bytes = to_bytes(node).expect("encode schema node");
            let selector_bytes = bytes.get(..4).expect("selector bytes");
            assert_eq!(selector_bytes, &expected.to_le_bytes(), "selector drifted for variant {expected}");
        }
    }

    #[test]
    fn fast_path_does_not_decode_schema_when_kind_id_matches() {
        // Catches a reader that unconditionally decodes SchemaNodes even when the inner KindId already matches K.
        let note = sample_note();
        let envelope =
            Envelope { schema: vec![0xFF, 0x00, 0xAB, 0xCD, 0x42], inner: to_framed_bytes(&note).expect("frame note") };
        let encoded = to_framed_bytes(&envelope).expect("frame envelope");
        let mut budget = Budget::new(64);
        let decoded = from_envelope_bytes::<Note>(&encoded, &mut budget).expect("fast path ignores schema");
        assert_eq!(decoded, note);
    }

    #[test]
    fn migrate_path_handles_added_reordered_dropped_nested_and_enum_changes() {
        // Catches broken field projection, default evaluation, nested recursion, or variant matching across layouts.
        let note_bytes = to_envelope_bytes(&sample_note()).expect("encode note");
        let mut budget = Budget::new(4096);
        let migrated: MigratedNote = from_envelope_bytes(&note_bytes, &mut budget).expect("migrate note -> migrated");
        assert_eq!(migrated, MigratedNote { tags: vec![1, 2, 3], pitch: 440, label: Str::default(), weight: 7 });

        let older: OlderNote = from_envelope_bytes(&note_bytes, &mut budget).expect("migrate note -> older");
        assert_eq!(older, OlderNote { pitch: 440 });

        let doc_old = DocOld { id: 9, meta: InnerOld { title: text!("plan") }, obsolete: 99 };
        let doc_bytes = to_envelope_bytes(&doc_old).expect("encode old doc");
        let doc_new: DocNew = from_envelope_bytes(&doc_bytes, &mut budget).expect("migrate nested doc");
        assert_eq!(doc_new, DocNew { meta: InnerNew { title: text!("plan"), priority: 3 }, id: 9, archived: false });

        let event_old = EventOld::Created { id: 5 };
        let event_bytes = to_envelope_bytes(&event_old).expect("encode old event");
        let event_new: EventNew = from_envelope_bytes(&event_bytes, &mut budget).expect("migrate reordered enum");
        assert_eq!(event_new, EventNew::Created { id: 5, author: Str::default() });
    }

    #[test]
    fn migrate_path_rejects_missing_required_field_and_type_mismatch() {
        // Catches silent defaulting of required fields or misreading bytes after a field type change.
        let old = OlderNote { pitch: 12 };
        let bytes = to_envelope_bytes(&old).expect("encode older note");
        let mut budget = Budget::new(4096);

        let missing = from_envelope_bytes::<StrictNote>(&bytes, &mut budget);
        assert_eq!(missing, Err(EnvelopeError::Migrate(MigrateError::Missing { field: "required_name" })));

        let mismatch = from_envelope_bytes::<MismatchedNote>(&bytes, &mut budget);
        assert_eq!(mismatch, Err(EnvelopeError::Migrate(MigrateError::Mismatch { field: "pitch" })));
    }

    #[test]
    fn outer_inner_truncation_trailing_and_budget_errors_are_reported_precisely() {
        // Catches conflating bare frames with envelopes, accepting trailing garbage, or bypassing budget accounting.
        let note = sample_note();
        let bare = to_framed_bytes(&note).expect("frame bare note");
        let mut budget = Budget::new(4096);
        let bare_err = from_envelope_bytes::<Note>(&bare, &mut budget);
        assert_eq!(
            bare_err,
            Err(EnvelopeError::Outer(FrameError::WrongKind { expected: Envelope::KEY, found: Note::KEY }))
        );

        let encoded = to_envelope_bytes(&note).expect("encode note envelope");
        let wrong_inner = from_envelope_bytes::<Rest>(&encoded, &mut budget);
        assert_eq!(
            wrong_inner,
            Err(EnvelopeError::Inner(FrameError::WrongKind { expected: Rest::KEY, found: Note::KEY }))
        );

        for length in 0..KIND_PREFIX_BYTES {
            let err = split_envelope(&encoded[..length]);
            assert_eq!(err, Err(EnvelopeError::Outer(FrameError::Truncated { length })));
        }

        for length in KIND_PREFIX_BYTES..encoded.len() {
            let err = split_envelope(&encoded[..length]);
            assert_eq!(err, Err(EnvelopeError::Outer(FrameError::Decode(DecodeError::UnexpectedEnd))));
        }

        let mut with_trailing = encoded.clone();
        with_trailing.extend_from_slice(&[1, 2, 3]);
        let trailing_err = split_envelope(&with_trailing);
        assert_eq!(
            trailing_err,
            Err(EnvelopeError::Outer(FrameError::Decode(DecodeError::TrailingBytes { count: 3 })))
        );

        let short_inner = Envelope { schema: vec![], inner: vec![0; 5] };
        let short_inner_bytes = to_framed_bytes(&short_inner).expect("frame short inner");
        assert_eq!(split_envelope(&short_inner_bytes), Err(EnvelopeError::Inner(FrameError::Truncated { length: 5 })));

        let fast_budget_err = from_envelope_bytes::<Note>(&encoded, &mut Budget::new(1));
        assert_eq!(
            fast_budget_err,
            Err(EnvelopeError::Inner(FrameError::Decode(DecodeError::BudgetExceeded { requested: 3, remaining: 1 })))
        );

        let schema_budget_err = from_envelope_bytes::<MigratedNote>(&encoded, &mut Budget::new(4));
        assert!(matches!(schema_budget_err, Err(EnvelopeError::Schema(DecodeError::BudgetExceeded { .. }))));

        let schema_bytes = to_bytes(&SchemaNodes::of(&Note::SHAPE)).expect("encode schema");
        let mut measure_budget = Budget::new(4096);
        let _ = from_bytes::<SchemaNodes>(&schema_bytes, &mut measure_budget).expect("measure schema budget");
        let schema_cost = 4096 - measure_budget.remaining();
        let inner_migrate_err = from_envelope_bytes::<MigratedNote>(&encoded, &mut Budget::new(schema_cost + 1));
        assert_eq!(
            inner_migrate_err,
            Err(EnvelopeError::Migrate(MigrateError::Decode(DecodeError::BudgetExceeded {
                requested: 3,
                remaining: 1
            })))
        );
    }

    #[test]
    fn wrap_in_envelope_validates_head_and_matches_to_envelope_bytes() {
        // Catches pairing bytes of another kind or older layout with K::SHAPE.
        let note = sample_note();
        let framed = to_framed_bytes(&note).expect("frame note");
        let wrapped = wrap_in_envelope::<Note>(&framed).expect("wrap note");
        let direct = to_envelope_bytes(&note).expect("direct envelope");
        assert_eq!(wrapped, direct);

        let wrong_kind = wrap_in_envelope::<Rest>(&framed);
        assert_eq!(
            wrong_kind,
            Err(EnvelopeError::Inner(FrameError::WrongKind { expected: Rest::KEY, found: Note::KEY }))
        );

        let outdated = wrap_in_envelope::<OlderNote>(&framed);
        let expected_outdated = FrameError::OutdatedLayout {
            kind: Note::KEY,
            expected: KindId::of::<OlderNote>(),
            found: KindId::of::<Note>(),
        };
        assert_eq!(outdated, Err(EnvelopeError::Inner(expected_outdated)));

        let truncated = wrap_in_envelope::<Note>(&[1, 2, 3]);
        assert_eq!(truncated, Err(EnvelopeError::Inner(FrameError::Truncated { length: 3 })));
    }

    #[cfg(feature = "json")]
    #[test]
    fn envelope_to_json_renders_structs_enums_nested_and_historical_layouts() {
        // Catches type-erased inspection diverging from ADR-0007 JSON output or ignoring the embedded schema.
        let mut budget = Budget::new(8192);

        let note_env = to_envelope_bytes(&sample_note()).expect("encode note");
        let note_json = envelope_to_json(&note_env, &mut budget).expect("note json");
        assert_eq!(note_json.as_str(), r#"{"pitch":440,"tags":"010203"}"#);

        let older_env = to_envelope_bytes(&OlderNote { pitch: 12 }).expect("encode older note");
        let older_json = envelope_to_json(&older_env, &mut budget).expect("older json");
        assert_eq!(older_json.as_str(), r#"{"pitch":12}"#);

        let doc_old = DocOld { id: 9, meta: InnerOld { title: text!("plan") }, obsolete: 99 };
        let doc_env = to_envelope_bytes(&doc_old).expect("encode doc");
        let doc_json = envelope_to_json(&doc_env, &mut budget).expect("doc json");
        assert_eq!(doc_json.as_str(), r#"{"id":9,"meta":{"title":"plan"},"obsolete":"99"}"#);

        let event_env = to_envelope_bytes(&EventOld::Created { id: 5 }).expect("encode event");
        let event_json = envelope_to_json(&event_env, &mut budget).expect("event json");
        assert_eq!(event_json.as_str(), r#"{"Created":{"id":5}}"#);

        let budget_err = envelope_to_json(&note_env, &mut Budget::new(4));
        match budget_err {
            Err(EnvelopeError::Schema(DecodeError::BudgetExceeded { .. })) => {}
            other => panic!("expected schema budget error, got {other:?}"),
        }
    }

    #[cfg(feature = "json")]
    #[test]
    fn envelope_to_pretty_json_returns_kind_head_schema_name_and_formatted_json() {
        // Catches wrong root name extraction, broken pretty formatting, or dropped KindHead metadata.
        let mut budget = Budget::new(16_384);
        let note_env = to_envelope_bytes(&sample_note()).expect("encode note");
        let rendered = envelope_to_pretty_json(&note_env, &mut budget).expect("pretty note json");
        assert_eq!(rendered.head, KindHead::of::<Note>());
        assert_eq!(rendered.kind_name, text!("Note"));
        assert_eq!(rendered.json.as_str(), "{\n  \"pitch\": 440,\n  \"tags\": \"010203\"\n}");

        let event_env = to_envelope_bytes(&EventOld::Created { id: 5 }).expect("encode event");
        let rendered_event = envelope_to_pretty_json(&event_env, &mut budget).expect("pretty event json");
        assert_eq!(rendered_event.head, KindHead::of::<EventOld>());
        assert_eq!(rendered_event.kind_name, text!("EventOld"));
    }

    #[cfg(feature = "json")]
    #[test]
    fn reencode_envelope_from_json_preserves_head_and_schema_and_rejects_invalid_json() {
        // Catches head/schema drift during JSON round-trip, broken Plain re-encoding, or swallowed JSON validation
        // paths.
        use alloc::string::ToString as _;

        let mut budget = Budget::new(32_768);
        let original = to_envelope_bytes(&sample_note()).expect("encode note");
        let original_parts = split_envelope(&original).expect("split original");

        let updated_json = r#"{"pitch": 880, "tags": "0a0b"}"#;
        let updated = reencode_envelope_from_json(&original, updated_json, &mut budget).expect("reencode note");
        let updated_parts = split_envelope(&updated).expect("split updated");
        assert_eq!(updated_parts.head, original_parts.head);
        assert_eq!(updated_parts.schema, original_parts.schema);

        let decoded: Note = from_envelope_bytes(&updated, &mut budget).expect("decode updated note");
        assert_eq!(decoded, Note { pitch: 880, tags: vec![0x0a, 0x0b] });

        let migrated: MigratedNote = from_envelope_bytes(&updated, &mut budget).expect("migrate updated note");
        assert_eq!(migrated, MigratedNote { tags: vec![0x0a, 0x0b], pitch: 880, label: Str::default(), weight: 7 });

        let event_env = to_envelope_bytes(&EventOld::Created { id: 5 }).expect("encode event");
        let edited_event =
            reencode_envelope_from_json(&event_env, r#"{"Deleted":"gone"}"#, &mut budget).expect("reencode event");
        let decoded_event: EventOld = from_envelope_bytes(&edited_event, &mut budget).expect("decode updated event");
        assert_eq!(decoded_event, EventOld::Deleted(text!("gone")));

        let bad_type = reencode_envelope_from_json(&original, r#"{"pitch":"wrong","tags":"01"}"#, &mut budget);
        let Err(EnvelopeJsonError::Json(type_error)) = bad_type else {
            panic!("expected Json error for wrong field type, got {bad_type:?}");
        };
        assert!(type_error.to_string().contains("pitch"), "{type_error}");

        let missing_field = reencode_envelope_from_json(&original, r#"{"pitch":440}"#, &mut budget);
        let Err(EnvelopeJsonError::Json(missing_error)) = missing_field else {
            panic!("expected Json error for missing field, got {missing_field:?}");
        };
        assert_eq!(missing_error.fault(), JsonFault::MissingField);
        assert!(missing_error.to_string().contains("tags"), "{missing_error}");

        let bad_variant = reencode_envelope_from_json(&event_env, r#"{"Bogus":1}"#, &mut budget);
        let Err(EnvelopeJsonError::Json(variant_error)) = bad_variant else {
            panic!("expected Json error for unknown variant, got {bad_variant:?}");
        };
        assert_eq!(variant_error.fault(), JsonFault::UnknownVariant);
        assert!(variant_error.to_string().contains("Bogus"), "{variant_error}");

        let not_envelope = reencode_envelope_from_json(b"plain text", r#"{}"#, &mut budget);
        assert!(matches!(not_envelope, Err(EnvelopeJsonError::Envelope(EnvelopeError::Outer(_)))));
    }
}
