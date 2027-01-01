//! Read-only schema-driven `Envelope` document decoding, 3-column tree projection, Rust schema formatting,
//! and pretty JSON line tokenization for [`KindViewer`](crate::KindViewer).

mod code;
mod decode;
mod rows;

pub use code::{CodeLine, format_json_lines, format_rust_schema, tokenize_rust_lines};
pub use decode::{ColorSwatch, TypeCategory, detect_color_swatch, integer_name, type_category, type_label};
pub use rows::{RowExpansion, SwatchFill, TreeProjection, TreeRow, project_rows};

use aethereal_data::{
    Budget, Float, Integer, KindHead, SchemaNodes, Str, envelope_to_pretty_json, from_bytes, read_json, split_envelope,
    text,
};

/// Maximum memory budget allocated when decoding an `Envelope` file and its embedded schema (16 MiB).
pub const ENVELOPE_BUDGET_BYTES: usize = 16 * 1024 * 1024;

/// Maximum fixed byte array length unpacked as numeric `u8` components rather than a hex string.
pub const COMPACT_BYTE_ARRAY_MAX_LENGTH: u32 = 4;

/// Present or absent state of an `Option<T>` value node.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum OptionalValue {
    #[default]
    Absent,
    Present(Box<ValueNode>),
}

/// Structural JSON layout form of a `SchemaNode::Struct`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructLayoutKind {
    Empty,
    Single,
    Positional,
    Named,
}

/// One named or positional field inside a struct or enum variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedField {
    pub name: Str,
    pub schema_node: u32,
    pub value: ValueNode,
}

/// Payload carried by the active variant of an enum value node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnumPayload {
    Unit,
    Single(Box<ValueNode>),
    Unnamed(Vec<ValueNode>),
    Named(Vec<NamedField>),
}

/// One key-value entry in a `BTreeMap<K, V>` value node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapEntry {
    pub key: Str,
    pub value: ValueNode,
}

/// Read-only schema-typed value node mirroring `aethereal_data::SchemaNode`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValueNode {
    Bool(bool),
    Integer { kind: Integer, text: Str },
    Float { kind: Float, text: Str },
    Text(Str),
    Bytes { hex: Str },
    ByteArray { length: u32, hex: Str },
    JsonText(Str),
    Optional { inner_node: u32, state: OptionalValue },
    Sequence { element_node: u32, items: Vec<ValueNode> },
    Set { element_node: u32, items: Vec<ValueNode> },
    Array { element_node: u32, length: u32, items: Vec<ValueNode> },
    Map { key_node: u32, value_node: u32, entries: Vec<MapEntry> },
    Tuple { elements: Vec<ValueNode> },
    Struct { name: Str, layout: StructLayoutKind, fields: Vec<NamedField> },
    Enum { name: Str, variant_name: Str, payload: EnumPayload },
}

impl ValueNode {
    /// Returns whether this node is a scalar numeric leaf (`Integer` or `Float`).
    #[must_use]
    pub const fn is_numeric_leaf(&self) -> bool {
        matches!(self, Self::Integer { .. } | Self::Float { .. })
    }

    /// Returns whether this node qualifies for compact single-line vector display (2..=4 numeric components,
    /// excluding named color structs which render with an inline color swatch).
    #[must_use]
    pub fn is_compact_vector(&self) -> bool {
        if detect_color_swatch(self).is_some() {
            return false;
        }
        match self {
            Self::Struct { fields, .. } => {
                (2..=4).contains(&fields.len()) && fields.iter().all(|field| field.value.is_numeric_leaf())
            }
            Self::Array { items, .. } => (2..=4).contains(&items.len()) && items.iter().all(Self::is_numeric_leaf),
            Self::Tuple { elements } => (2..=4).contains(&elements.len()) && elements.iter().all(Self::is_numeric_leaf),
            _ => false,
        }
    }
}

/// Decoded read-only `Envelope` document holding its embedded schema, typed value tree, generated Rust schema,
/// and canonical pretty-printed ADR-0007 JSON projection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvelopeDocument {
    pub head: KindHead,
    pub root_name: Str,
    pub byte_count: usize,
    pub schema: SchemaNodes,
    pub root: ValueNode,
    pub pretty_json: Str,
    pub rust_code: Str,
}

impl EnvelopeDocument {
    /// Decodes any self-describing ADR-0063 `Envelope` byte slice into a read-only [`EnvelopeDocument`].
    ///
    /// # Errors
    ///
    /// Returns a human-readable message if `bytes` is not a valid `Envelope`, if its embedded schema cannot be
    /// decoded within [`ENVELOPE_BUDGET_BYTES`], or if its payload fails schema decoding.
    pub fn from_envelope_bytes(bytes: &[u8]) -> Result<Self, Str> {
        let parts = split_envelope(bytes).map_err(|err| text!("{err}"))?;
        let mut budget = Budget::new(ENVELOPE_BUDGET_BYTES);
        let schema: SchemaNodes = from_bytes(parts.schema, &mut budget).map_err(|err| text!("{err}"))?;
        let env_json = envelope_to_pretty_json(bytes, &mut budget).map_err(|err| text!("{err}"))?;
        let parsed = read_json(env_json.json.as_str(), &mut budget).map_err(|err| text!("{err}"))?;
        let root_index = schema.count().saturating_sub(1);
        let root = decode::decode_value(&schema, root_index, &parsed, parsed.root(), 0)?;
        let rust_code = code::format_rust_schema(&schema, &env_json.kind_name, parts.head);

        Ok(Self {
            head: parts.head,
            root_name: env_json.kind_name,
            byte_count: bytes.len(),
            schema,
            root,
            pretty_json: Str::copy_str(env_json.json.as_str()),
            rust_code,
        })
    }

    /// Encoded size of the opened `Envelope` file, in bytes.
    #[must_use]
    pub const fn byte_len(&self) -> usize {
        self.byte_count
    }

    /// Number of embedded [`SchemaNode`](aethereal_data::SchemaNode) entries in this `Envelope`.
    #[must_use]
    pub fn schema_node_count(&self) -> u32 {
        self.schema.count()
    }

    /// Hex-formatted `KindKey` (`0x...`) peeled from the inner framed blob header.
    #[must_use]
    pub fn kind_key_hex(&self) -> Str {
        text!("0x{:016x}", u64::from_le_bytes(self.head.key.plain_bytes()))
    }
}
