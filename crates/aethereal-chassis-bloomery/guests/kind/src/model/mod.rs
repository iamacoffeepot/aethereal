//! Schema-driven editable value tree, typed node addressing, validation, and canonical `Envelope` round-trip
//! re-encoding for [`KindViewer`](crate::KindViewer).

mod codec;
mod rows;

pub use rows::{CompactCell, EditorRow, RemovableSlot, RowKind, RowTarget, project_rows};

use aethereal_data::{
    Budget, Float, Integer, KindHead, SchemaNode, SchemaNodes, Str, envelope_to_pretty_json, from_bytes, read_json,
    reencode_envelope_from_json, split_envelope, text,
};

/// Maximum memory budget allocated when decoding, validating, or re-encoding one `Envelope` file (16 MiB).
pub const ENVELOPE_BUDGET_BYTES: usize = 16 * 1024 * 1024;

/// Maximum fixed byte array length rendered as inline numeric `u8` cells rather than a hex string.
pub const COMPACT_BYTE_ARRAY_MAX_LENGTH: u32 = 4;

/// Validation state of an edited primitive input cell.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ValidationState {
    #[default]
    Valid,
    Invalid(Str),
}

impl ValidationState {
    /// Returns whether this input currently holds an invalid value.
    #[must_use]
    pub const fn is_invalid(&self) -> bool {
        matches!(self, Self::Invalid(_))
    }

    /// Returns the human-readable validation error message when invalid.
    #[must_use]
    pub fn error_message(&self) -> Option<&str> {
        match self {
            Self::Valid => None,
            Self::Invalid(msg) => Some(msg.as_str()),
        }
    }
}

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

/// One editable entry in a `BTreeMap<K, V>` value node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapEntry {
    pub key_text: String,
    pub key_valid: ValidationState,
    pub value: ValueNode,
}

/// Schema-typed editable value node mirroring `aethereal_data::SchemaNode`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValueNode {
    Bool(bool),
    Integer { kind: Integer, text: String, valid: ValidationState },
    Float { kind: Float, text: String, valid: ValidationState },
    Text(String),
    Bytes { hex: String, valid: ValidationState },
    ByteArray { length: u32, hex: String, valid: ValidationState },
    JsonText { text: String, valid: ValidationState },
    Optional { inner_node: u32, wraps_null: bool, state: OptionalValue },
    Sequence { element_node: u32, items: Vec<ValueNode> },
    Set { element_node: u32, items: Vec<ValueNode> },
    Array { element_node: u32, length: u32, as_hex_bytes: bool, items: Vec<ValueNode> },
    Map { key_node: u32, value_node: u32, entries: Vec<MapEntry> },
    Tuple { elements: Vec<ValueNode> },
    Struct { name: Str, layout: StructLayoutKind, fields: Vec<NamedField> },
    Enum { name: Str, schema_node: u32, active_variant: usize, payload: EnumPayload },
}

impl ValueNode {
    /// Returns whether this node is a scalar numeric leaf (`Integer` or `Float`).
    #[must_use]
    pub const fn is_numeric_leaf(&self) -> bool {
        matches!(self, Self::Integer { .. } | Self::Float { .. })
    }

    /// Returns whether this node qualifies for compact single-row vector/tuple editing (2..=4 numeric components).
    #[must_use]
    pub fn is_compact_numeric_group(&self) -> bool {
        match self {
            Self::Struct { fields, .. } => {
                (2..=4).contains(&fields.len()) && fields.iter().all(|field| field.value.is_numeric_leaf())
            }
            Self::Array { items, .. } => (2..=4).contains(&items.len()) && items.iter().all(Self::is_numeric_leaf),
            Self::Tuple { elements } => (2..=4).contains(&elements.len()) && elements.iter().all(Self::is_numeric_leaf),
            _ => false,
        }
    }

    /// Counts invalid primitive inputs in this subtree.
    #[must_use]
    pub fn invalid_count(&self) -> usize {
        match self {
            Self::Bool(_) | Self::Text(_) => 0,
            Self::Integer { valid, .. }
            | Self::Float { valid, .. }
            | Self::Bytes { valid, .. }
            | Self::ByteArray { valid, .. }
            | Self::JsonText { valid, .. } => usize::from(valid.is_invalid()),
            Self::Optional { state: OptionalValue::Absent, .. } => 0,
            Self::Optional { state: OptionalValue::Present(inner), .. } => inner.invalid_count(),
            Self::Sequence { items, .. } | Self::Set { items, .. } | Self::Array { items, .. } => {
                items.iter().map(Self::invalid_count).sum()
            }
            Self::Map { entries, .. } => entries
                .iter()
                .map(|entry| usize::from(entry.key_valid.is_invalid()) + entry.value.invalid_count())
                .sum(),
            Self::Tuple { elements } => elements.iter().map(Self::invalid_count).sum(),
            Self::Struct { fields, .. } => fields.iter().map(|field| field.value.invalid_count()).sum(),
            Self::Enum { payload, .. } => match payload {
                EnumPayload::Unit => 0,
                EnumPayload::Single(inner) => inner.invalid_count(),
                EnumPayload::Unnamed(items) => items.iter().map(Self::invalid_count).sum(),
                EnumPayload::Named(fields) => fields.iter().map(|field| field.value.invalid_count()).sum(),
            },
        }
    }

    /// Finds the first validation error message anywhere in this subtree.
    #[must_use]
    pub fn first_invalid_message(&self) -> Option<Str> {
        match self {
            Self::Bool(_) | Self::Text(_) => None,
            Self::Integer { valid, .. }
            | Self::Float { valid, .. }
            | Self::Bytes { valid, .. }
            | Self::ByteArray { valid, .. }
            | Self::JsonText { valid, .. } => valid.error_message().map(Str::copy_str),
            Self::Optional { state: OptionalValue::Absent, .. } => None,
            Self::Optional { state: OptionalValue::Present(inner), .. } => inner.first_invalid_message(),
            Self::Sequence { items, .. } | Self::Set { items, .. } | Self::Array { items, .. } => {
                items.iter().find_map(Self::first_invalid_message)
            }
            Self::Map { entries, .. } => entries.iter().find_map(|entry| {
                entry.key_valid.error_message().map(Str::copy_str).or_else(|| entry.value.first_invalid_message())
            }),
            Self::Tuple { elements } => elements.iter().find_map(Self::first_invalid_message),
            Self::Struct { fields, .. } => fields.iter().find_map(|field| field.value.first_invalid_message()),
            Self::Enum { payload, .. } => match payload {
                EnumPayload::Unit => None,
                EnumPayload::Single(inner) => inner.first_invalid_message(),
                EnumPayload::Unnamed(items) => items.iter().find_map(Self::first_invalid_message),
                EnumPayload::Named(fields) => fields.iter().find_map(|field| field.value.first_invalid_message()),
            },
        }
    }
}

/// One typed navigation step from an [`EnvelopeDocument`]'s root to a descendant [`ValueNode`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PathStep {
    Field(usize),
    Index(usize),
    MapValue(usize),
    OptionInner,
    EnumSingle,
    EnumUnnamed(usize),
    EnumNamed(usize),
}

/// Typed path addressing a [`ValueNode`] inside an [`EnvelopeDocument`].
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NodePath(pub Vec<PathStep>);

impl NodePath {
    /// Returns a child path with `step` appended.
    #[must_use]
    pub fn child(&self, step: PathStep) -> Self {
        let mut next = self.0.clone();
        next.push(step);
        Self(next)
    }

    /// Deterministic 64-bit FNV-1a key identifying this path for widget state and collapse tracking.
    #[must_use]
    pub fn stable_key(&self) -> u64 {
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
        for step in &self.0 {
            let (tag, index): (u8, u64) = match *step {
                PathStep::Field(i) => (1, i as u64),
                PathStep::Index(i) => (2, i as u64),
                PathStep::MapValue(i) => (3, i as u64),
                PathStep::OptionInner => (4, 0),
                PathStep::EnumSingle => (5, 0),
                PathStep::EnumUnnamed(i) => (6, i as u64),
                PathStep::EnumNamed(i) => (7, i as u64),
            };
            hash ^= u64::from(tag);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
            for byte in index.to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
        }
        hash
    }
}

/// Loaded, schema-driven editable `Envelope` document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvelopeDocument {
    pub head: KindHead,
    pub schema: SchemaNodes,
    pub root_name: Str,
    pub original_bytes: Vec<u8>,
    pub root: ValueNode,
    pub original_root: ValueNode,
}

impl EnvelopeDocument {
    /// Decodes any self-describing ADR-0063 `Envelope` blob into an editable schema-driven document.
    ///
    /// # Errors
    ///
    /// Returns a human-readable error message when `bytes` is not a valid `Envelope`, exceeds [`ENVELOPE_BUDGET_BYTES`],
    /// or cannot be decoded against its embedded schema.
    pub fn from_envelope_bytes(bytes: &[u8]) -> Result<Self, Str> {
        let parts = split_envelope(bytes).map_err(|err| text!("Invalid Envelope header: {err}"))?;
        let mut schema_budget = Budget::new(ENVELOPE_BUDGET_BYTES);
        let schema = from_bytes::<SchemaNodes>(parts.schema, &mut schema_budget)
            .map_err(|err| text!("Cannot decode embedded schema: {err}"))?;

        let mut json_budget = Budget::new(ENVELOPE_BUDGET_BYTES);
        let rendered = envelope_to_pretty_json(bytes, &mut json_budget)
            .map_err(|err| text!("Cannot render Envelope payload: {err}"))?;

        let mut tree_budget = Budget::new(ENVELOPE_BUDGET_BYTES);
        let tree = read_json(rendered.json.as_str(), &mut tree_budget)
            .map_err(|err| text!("Cannot parse rendered JSON: {err}"))?;

        let root_index = schema.count().saturating_sub(1);
        let root = codec::decode_value(&schema, root_index, &tree, tree.root(), 0)?;

        Ok(Self {
            head: rendered.head,
            schema,
            root_name: rendered.kind_name,
            original_bytes: bytes.to_vec(),
            original_root: root.clone(),
            root,
        })
    }

    /// Returns a compact lowercase hex representation of the inner 64-bit `KindKey`.
    #[must_use]
    pub fn kind_key_hex(&self) -> Str {
        let b = self.head.key.plain_bytes();
        text!("{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}", b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7])
    }

    /// Returns the original loaded byte length of the `Envelope`.
    #[must_use]
    pub fn byte_len(&self) -> usize {
        self.original_bytes.len()
    }

    /// Returns whether the editable value tree differs from the loaded/last-saved snapshot.
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.root != self.original_root
    }

    /// Returns the number of invalid primitive inputs currently in the tree.
    #[must_use]
    pub fn validation_error_count(&self) -> usize {
        self.root.invalid_count()
    }

    /// Returns whether any primitive input currently fails validation.
    #[must_use]
    pub fn has_validation_errors(&self) -> bool {
        self.validation_error_count() > 0
    }

    /// Restores all edits back to the loaded/last-saved value tree.
    pub fn revert(&mut self) {
        self.root = self.original_root.clone();
    }

    /// Updates the baseline snapshot after a successful save to `Files`.
    pub fn mark_saved(&mut self, saved_bytes: Vec<u8>) {
        self.original_bytes = saved_bytes;
        self.original_root = self.root.clone();
    }

    /// Serializes the current value tree into ADR-0007 JSON text.
    ///
    /// # Errors
    ///
    /// Returns an error if any field currently fails validation or cannot be formatted.
    pub fn to_json_text(&self) -> Result<String, Str> {
        if let Some(err) = self.root.first_invalid_message() {
            return Err(err);
        }
        let mut out = String::new();
        codec::write_json(&self.schema, &self.root, &mut out)?;
        Ok(out)
    }

    /// Re-encodes the current value tree back into canonical `Envelope` bytes using `aethereal-data`'s
    /// [`reencode_envelope_from_json`], preserving the exact inner `KindHead` and embedded `SchemaNodes`.
    ///
    /// # Errors
    ///
    /// Returns a human-readable error message when validation or schema-checked re-encoding fails.
    pub fn reencode_envelope(&self) -> Result<Vec<u8>, Str> {
        let json = self.to_json_text()?;
        let mut budget = Budget::new(ENVELOPE_BUDGET_BYTES);
        reencode_envelope_from_json(&self.original_bytes, &json, &mut budget)
            .map_err(|err| text!("Envelope validation failed: {err}"))
    }

    /// Formats the current value tree as canonical pretty-printed JSON text.
    ///
    /// # Errors
    ///
    /// Returns an error when the current edits are not schema-valid.
    pub fn to_pretty_json(&self) -> Result<String, Str> {
        let encoded = self.reencode_envelope()?;
        let mut budget = Budget::new(ENVELOPE_BUDGET_BYTES);
        let rendered =
            envelope_to_pretty_json(&encoded, &mut budget).map_err(|err| text!("Cannot format JSON: {err}"))?;
        Ok(String::from(rendered.json.as_str()))
    }

    /// Replaces the current editable value tree from edited raw JSON text, validating it against the embedded schema
    /// while preserving `original_bytes` and `original_root` so dirty tracking remains exact.
    ///
    /// # Errors
    ///
    /// Returns the exact schema/JSON validation error when `json` is malformed or violates the embedded schema.
    pub fn apply_json_text(&mut self, json: &str) -> Result<(), Str> {
        let mut encode_budget = Budget::new(ENVELOPE_BUDGET_BYTES);
        let reencoded = reencode_envelope_from_json(&self.original_bytes, json, &mut encode_budget)
            .map_err(|err| text!("JSON validation failed: {err}"))?;

        let mut render_budget = Budget::new(ENVELOPE_BUDGET_BYTES);
        let rendered = envelope_to_pretty_json(&reencoded, &mut render_budget)
            .map_err(|err| text!("Cannot decode updated Envelope: {err}"))?;

        let mut tree_budget = Budget::new(ENVELOPE_BUDGET_BYTES);
        let tree = read_json(rendered.json.as_str(), &mut tree_budget)
            .map_err(|err| text!("Cannot parse updated JSON: {err}"))?;

        let root_index = self.schema.count().saturating_sub(1);
        self.root = codec::decode_value(&self.schema, root_index, &tree, tree.root(), 0)?;

        Ok(())
    }

    /// Looks up a mutable reference to the node at `path`.
    pub fn node_mut(&mut self, path: &NodePath) -> Option<&mut ValueNode> {
        let mut current = &mut self.root;
        for step in &path.0 {
            current = match (current, *step) {
                (ValueNode::Struct { fields, .. }, PathStep::Field(idx)) => &mut fields.get_mut(idx)?.value,
                (
                    ValueNode::Sequence { items, .. } | ValueNode::Set { items, .. } | ValueNode::Array { items, .. },
                    PathStep::Index(idx),
                ) => items.get_mut(idx)?,
                (ValueNode::Tuple { elements }, PathStep::Index(idx)) => elements.get_mut(idx)?,
                (ValueNode::Map { entries, .. }, PathStep::MapValue(idx)) => &mut entries.get_mut(idx)?.value,
                (ValueNode::Optional { state: OptionalValue::Present(inner), .. }, PathStep::OptionInner) => {
                    inner.as_mut()
                }
                (ValueNode::Enum { payload: EnumPayload::Single(inner), .. }, PathStep::EnumSingle) => inner.as_mut(),
                (ValueNode::Enum { payload: EnumPayload::Unnamed(items), .. }, PathStep::EnumUnnamed(idx)) => {
                    items.get_mut(idx)?
                }
                (ValueNode::Enum { payload: EnumPayload::Named(fields), .. }, PathStep::EnumNamed(idx)) => {
                    &mut fields.get_mut(idx)?.value
                }
                _ => return None,
            };
        }
        Some(current)
    }

    /// Updates a primitive leaf's text input at `path` with live inline validation.
    pub fn set_text(&mut self, path: &NodePath, value: String) -> bool {
        let Some(node) = self.node_mut(path) else {
            return false;
        };
        apply_leaf_text(node, value)
    }

    /// Updates one numeric cell inside a compact vector/array/tuple row at `path`.
    pub fn set_compact_component(&mut self, path: &NodePath, component: usize, value: String) -> bool {
        let Some(node) = self.node_mut(path) else {
            return false;
        };
        let target = match node {
            ValueNode::Struct { fields, .. } => fields.get_mut(component).map(|f| &mut f.value),
            ValueNode::Array { items, .. } => items.get_mut(component),
            ValueNode::Tuple { elements } => elements.get_mut(component),
            _ => None,
        };
        let Some(leaf) = target else {
            return false;
        };
        apply_leaf_text(leaf, value)
    }

    /// Toggles a boolean leaf at `path`.
    pub fn toggle_bool(&mut self, path: &NodePath) -> bool {
        let Some(ValueNode::Bool(flag)) = self.node_mut(path) else {
            return false;
        };
        *flag = !*flag;

        true
    }

    /// Toggles an `Option<T>` node between `Absent` and `Present(default)` at `path`.
    pub fn toggle_option(&mut self, path: &NodePath) -> bool {
        let inner_node = {
            let Some(ValueNode::Optional { inner_node, state, .. }) = self.node_mut(path) else {
                return false;
            };
            if matches!(state, OptionalValue::Present(_)) {
                *state = OptionalValue::Absent;
                return true;
            }
            *inner_node
        };
        let default_val = codec::default_value(&self.schema, inner_node, 0);
        if let Some(ValueNode::Optional { state, .. }) = self.node_mut(path) {
            *state = OptionalValue::Present(Box::new(default_val));
            return true;
        }

        false
    }

    /// Switches an enum node at `path` to `variant_index`, initializing its payload with schema-valid defaults.
    pub fn select_enum_variant(&mut self, path: &NodePath, variant_index: usize) -> bool {
        let schema_node = {
            let Some(ValueNode::Enum { schema_node, active_variant, .. }) = self.node_mut(path) else {
                return false;
            };
            if *active_variant == variant_index {
                return false;
            }
            *schema_node
        };

        let Some(SchemaNode::Enum { variants, .. }) = self.schema.node(schema_node) else {
            return false;
        };
        let Some(variant) = variants.get(variant_index) else {
            return false;
        };
        let new_payload = codec::default_enum_payload(&self.schema, &variant.fields, 0);

        if let Some(ValueNode::Enum { active_variant, payload, .. }) = self.node_mut(path) {
            *active_variant = variant_index;
            *payload = new_payload;
            return true;
        }

        false
    }

    /// Appends a new schema-valid default element to a `Sequence`, `Set`, or `Map` at `path`.
    pub fn push_item(&mut self, path: &NodePath) -> bool {
        enum AddKind {
            Element(u32),
            Map { key_node: u32, value_node: u32 },
        }

        let add_kind = match self.node_mut(path) {
            Some(ValueNode::Sequence { element_node, .. } | ValueNode::Set { element_node, .. }) => {
                AddKind::Element(*element_node)
            }
            Some(ValueNode::Map { key_node, value_node, .. }) => {
                AddKind::Map { key_node: *key_node, value_node: *value_node }
            }
            _ => return false,
        };

        match add_kind {
            AddKind::Element(element_node) => {
                let item = codec::default_value(&self.schema, element_node, 0);
                match self.node_mut(path) {
                    Some(ValueNode::Sequence { items, .. } | ValueNode::Set { items, .. }) => {
                        items.push(item);
                        true
                    }
                    _ => false,
                }
            }
            AddKind::Map { key_node, value_node } => {
                let existing_count = match self.node_mut(path) {
                    Some(ValueNode::Map { entries, .. }) => entries.len(),
                    _ => 0,
                };
                let key_text = codec::default_map_key(&self.schema, key_node, existing_count);
                let key_valid = codec::validate_map_key(&self.schema, key_node, &key_text);
                let value = codec::default_value(&self.schema, value_node, 0);
                if let Some(ValueNode::Map { entries, .. }) = self.node_mut(path) {
                    entries.push(MapEntry { key_text, key_valid, value });
                    return true;
                }

                false
            }
        }
    }

    /// Removes item `index` from a `Sequence`, `Set`, or `Map` at `path`. Fixed-length `Array`s ignore removal.
    pub fn remove_item(&mut self, path: &NodePath, index: usize) -> bool {
        match self.node_mut(path) {
            Some(ValueNode::Sequence { items, .. } | ValueNode::Set { items, .. }) if index < items.len() => {
                items.remove(index);
                true
            }
            Some(ValueNode::Map { entries, .. }) if index < entries.len() => {
                entries.remove(index);
                true
            }
            _ => false,
        }
    }

    /// Updates the key text of entry `entry_index` inside a `Map` at `path` with live key validation.
    pub fn set_map_key(&mut self, path: &NodePath, entry_index: usize, key_text: String) -> bool {
        let key_node = match self.node_mut(path) {
            Some(ValueNode::Map { key_node, entries, .. }) if entry_index < entries.len() => *key_node,
            _ => return false,
        };
        let key_valid = codec::validate_map_key(&self.schema, key_node, &key_text);
        if let Some(ValueNode::Map { entries, .. }) = self.node_mut(path) {
            if let Some(entry) = entries.get_mut(entry_index) {
                entry.key_text = key_text;
                entry.key_valid = key_valid;
                return true;
            }
        }

        false
    }
}

fn apply_leaf_text(node: &mut ValueNode, value: String) -> bool {
    match node {
        ValueNode::Integer { kind, text: slot, valid } => {
            *valid = codec::validate_integer(*kind, &value);
            *slot = value;
            true
        }
        ValueNode::Float { kind, text: slot, valid } => {
            *valid = codec::validate_float(*kind, &value);
            *slot = value;
            true
        }
        ValueNode::Text(slot) => {
            *slot = value;
            true
        }
        ValueNode::Bytes { hex, valid } => {
            *valid = codec::validate_hex(&value, None);
            *hex = value;
            true
        }
        ValueNode::ByteArray { length, hex, valid } => {
            *valid = codec::validate_hex(&value, Some(*length));
            *hex = value;
            true
        }
        ValueNode::JsonText { text: slot, valid } => {
            *valid = codec::validate_json_text(&value);
            *slot = value;
            true
        }
        _ => false,
    }
}
