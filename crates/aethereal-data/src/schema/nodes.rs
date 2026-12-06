//! A schema as plain data: nodes naming children by index (ADR-0003).

use crate::plain::write_count;
use crate::{
    Answered, Boundary, Decode, DecodeError, Element, Encode, EncodeError, Field, Float, Integer, KindKey, Plain,
    Reader, Schema, Shape, Str, Writer,
};
use alloc::vec::Vec;
use core::fmt;

/// A schema as plain data: nodes that name their children by index, children before parents, the root last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaNodes {
    earlier: Vec<SchemaNode>,
    root: SchemaNode,
}

/// One node of a flat schema (ADR-0003).
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
pub enum SchemaNode {
    Boolean,
    Integer(Integer),
    Float(Float),
    String,
    Bytes,
    Option(u32),
    Sequence(u32),
    Array {
        element: u32,
        length: u32,
    },
    Map {
        key: u32,
        value: u32,
    },
    Struct {
        name: Str,
        fields: Vec<FieldNode>,
    },
    Tuple {
        elements: Vec<u32>,
    },
    Enum {
        name: Str,
        variants: Vec<VariantNode>,
    },
    /// Last, so the variants before it keep their selectors (ADR-0038).
    Json,
    /// A reference: the node its bytes are written as, and the protocol it names, ascending by kind and each kind once
    /// (ADR-0006, ADR-0016). After `Json`, so the variants before it keep their selectors.
    Reference {
        written: u32,
        protocol: Vec<Answered>,
    },
    /// A set of unique key elements in strictly ascending key order (ADR-0002, ADR-0003). After `Reference`, so the
    /// variants before it keep their selectors.
    Set(u32),
    /// A link to content: the node its bytes are written as, and the key of the kind it links to, or `None` for a link
    /// whose bytes name their kind themselves (ADR-0003, ADR-0063). After `Set`, so the variants before it keep their
    /// selectors.
    Link {
        written: u32,
        kind: Option<KindKey>,
    },
}

impl SchemaNode {
    /// Every index this node names.
    fn children(&self) -> Vec<u32> {
        match self {
            Self::Boolean | Self::Integer(_) | Self::Float(_) | Self::String | Self::Bytes | Self::Json => Vec::new(),
            Self::Option(child)
            | Self::Sequence(child)
            | Self::Set(child)
            | Self::Reference { written: child, .. }
            | Self::Link { written: child, .. } => Vec::from([*child]),
            Self::Array { element, .. } => Vec::from([*element]),
            Self::Map { key, value } => Vec::from([*key, *value]),
            Self::Struct { fields, .. } => fields.iter().map(|field| field.shape).collect(),
            Self::Tuple { elements } => elements.clone(),
            Self::Enum { variants, .. } => {
                let mut out = Vec::new();
                for variant in variants {
                    match &variant.fields {
                        FieldsNode::Named(named) => {
                            out.extend(named.iter().map(|field| field.shape));
                        }
                        FieldsNode::Unnamed(indices) => {
                            out.extend(indices.iter().copied());
                        }
                    }
                }
                out
            }
        }
    }
}

/// One struct field naming its shape by index (ADR-0003).
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
pub struct FieldNode {
    /// The field's name; for readers that need it, never in the bytes.
    pub name: Str,
    /// The field's shape as an index into the node list.
    pub shape: u32,
}

/// One enum variant naming its fields by index (ADR-0003).
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
pub struct VariantNode {
    /// The variant's name; for readers that need it, never in the bytes.
    pub name: Str,
    /// The variant's declared number on the wire, not its position.
    pub selector: u32,
    /// The variant's fields in order.
    pub fields: FieldsNode,
}

/// The fields of one flat variant (ADR-0003).
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
pub enum FieldsNode {
    Named(Vec<FieldNode>),
    Unnamed(Vec<u32>),
}

/// Why a received flat schema is refused (ADR-0003).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchemaFault {
    /// There are no nodes, so there is no root.
    Empty,
    /// A node names an index at or above its own.
    ForwardReference,
    /// A map's key is not one of the key shapes ADR-0002 lists.
    KeyShape,
    /// A node equals an earlier node.
    Repeated,
    /// A node other than the last is named by no later node.
    Unreferenced,
    /// A struct or a variant has two fields of one name.
    RepeatedField,
    /// An enum has two variants of one name.
    RepeatedVariant,
    /// An enum has two variants of one selector.
    RepeatedSelector,
    /// A reference's protocol lists its kinds, or a kind's answers, out of ascending order or one twice (ADR-0016).
    UnorderedKinds,
    /// A node lies further below the root than [`DEPTH_LIMIT`](crate::schema::DEPTH_LIMIT) nodes, past where a walk
    /// follows it.
    TooDeep,
}

impl fmt::Display for SchemaFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("no nodes, so no root"),
            Self::ForwardReference => f.write_str("a node names an index at or above its own"),
            Self::KeyShape => f.write_str("a map key is not a key shape"),
            Self::Repeated => f.write_str("a node equals an earlier node"),
            Self::Unreferenced => f.write_str("a node is named by no later node"),
            Self::RepeatedField => f.write_str("a struct or a variant has two fields of one name"),
            Self::RepeatedVariant => f.write_str("an enum has two variants of one name"),
            Self::RepeatedSelector => f.write_str("an enum has two variants of one selector"),
            Self::UnorderedKinds => f.write_str("a reference's protocol lists its kinds out of ascending order"),
            Self::TooDeep => f.write_str("a node lies deeper below the root than a walk follows"),
        }
    }
}

impl SchemaNodes {
    /// The flat form of `shape`: children before parents, equal shapes sharing one node, the root last.
    #[must_use]
    pub fn of(shape: &Shape) -> Self {
        let mut earlier = Vec::new();
        let root = node_of(shape, &mut earlier);

        Self { earlier, root }
    }

    /// The flat form of a struct named `name` with `fields`, each a name and its shape, in order.
    #[cfg(feature = "json")]
    pub(crate) fn of_fields(name: &'static str, fields: &[(&'static str, Shape)]) -> Self {
        let mut earlier = Vec::new();
        let mut flat = Vec::new();
        for (field, shape) in fields {
            let child = intern(shape, &mut earlier);
            flat.push(FieldNode { name: Str::from_static(field), shape: child });
        }
        let root = SchemaNode::Struct { name: Str::from_static(name), fields: flat };

        Self { earlier, root }
    }

    /// The root node: the last one.
    #[must_use]
    pub fn root(&self) -> &SchemaNode {
        &self.root
    }

    /// Every node but the root, in stored order.
    pub(crate) fn earlier(&self) -> &[SchemaNode] {
        &self.earlier
    }

    /// The node at `index`, or `None` past the end. The root is at `len() - 1`.
    #[must_use]
    pub fn node(&self, index: u32) -> Option<&SchemaNode> {
        let position = index as usize;
        let root_position = self.earlier.len();
        let is_root = position == root_position;
        if is_root {
            Some(&self.root)
        } else {
            self.earlier.get(position)
        }
    }

    /// The most nodes below the root any node lies: zero for a schema of one node.
    ///
    /// Each node's depth is worked out once, in stored order from the root down, so the work is in proportion to the
    /// schema's size, and nothing recurses: a schema that arrives as bytes can nest as deep as its nodes allow.
    pub(crate) fn depth(&self) -> u32 {
        let count = self.earlier.len() + 1;
        let mut below = alloc::vec![0_u32; count];
        let mut deepest = 0;
        for position in (0..count).rev() {
            let Some(node) = self.node(node_index(position)) else {
                continue;
            };
            let level = below.get(position).copied().unwrap_or(0);
            deepest = deepest.max(level);
            for child in node.children() {
                if let Some(slot) = below.get_mut(child as usize) {
                    *slot = (*slot).max(level + 1);
                }
            }
        }

        deepest
    }

    /// The number of nodes, root included.
    #[must_use]
    pub fn count(&self) -> u32 {
        node_index(self.earlier.len() + 1)
    }
}

impl Schema for SchemaNodes {
    const SHAPE: Shape =
        Shape::Struct { name: "SchemaNodes", fields: &[Field { name: "nodes", shape: Vec::<SchemaNode>::SHAPE }] };
}

impl<B: Boundary> Encode<B> for SchemaNodes {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        let total = self.earlier.len() + 1;
        write_count(out.bytes(), total)?;
        for node in &self.earlier {
            node.encode(out)?;
        }
        self.root.encode(out)
    }
}

impl<B: Boundary> Decode<B> for SchemaNodes {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        let mut nodes = Vec::<SchemaNode>::decode(input)?;
        reject_forward(&nodes)?;
        reject_bad_key(&nodes)?;
        reject_repeated(&nodes)?;
        reject_unreferenced(&nodes)?;
        reject_repeated_field(&nodes)?;
        reject_repeated_variant(&nodes)?;
        reject_repeated_selector(&nodes)?;
        reject_unordered_kinds(&nodes)?;

        let Some(root) = nodes.pop() else {
            return Err(DecodeError::InvalidSchema { node: 0, fault: SchemaFault::Empty });
        };

        Ok(Self { earlier: nodes, root })
    }
}

impl Plain for SchemaNodes {}

impl<B: Boundary> Element<B> for SchemaNodes {}

/// Converts a position in the node list to its wire index.
///
/// Positions come from a vector built either by walking a finite `Shape` or by
/// decoding a `u32` count, so they always fit in a `u32`; the fallback below
/// cannot be reached but keeps the conversion total without panicking.
pub(super) fn node_index(position: usize) -> u32 {
    u32::try_from(position).unwrap_or(u32::MAX)
}

/// Returns the shape's own node, interning its children first without pushing it.
///
/// A `Shape` is a finite tree, so the recursion below is bounded by the type.
fn node_of(shape: &Shape, earlier: &mut Vec<SchemaNode>) -> SchemaNode {
    match *shape {
        Shape::Boolean => SchemaNode::Boolean,
        Shape::Integer(kind) => SchemaNode::Integer(kind),
        Shape::Float(kind) => SchemaNode::Float(kind),
        Shape::String => SchemaNode::String,
        Shape::Bytes => SchemaNode::Bytes,
        Shape::Json => SchemaNode::Json,
        Shape::Option(inner) => {
            let child = intern(inner, earlier);
            SchemaNode::Option(child)
        }
        Shape::Sequence(inner) => {
            let child = intern(inner, earlier);
            SchemaNode::Sequence(child)
        }
        Shape::Set(inner) => {
            let child = intern(inner, earlier);
            SchemaNode::Set(child)
        }
        Shape::Array { element, length } => {
            let child = intern(element, earlier);
            SchemaNode::Array { element: child, length }
        }
        Shape::Map { key, value } => {
            let key_child = intern(key, earlier);
            let value_child = intern(value, earlier);
            SchemaNode::Map { key: key_child, value: value_child }
        }
        Shape::Struct { name, fields } => {
            let mut flat = Vec::new();
            for field in fields {
                let child = intern(&field.shape, earlier);
                let entry = FieldNode { name: Str::from_static(field.name), shape: child };
                flat.push(entry);
            }
            SchemaNode::Struct { name: Str::from_static(name), fields: flat }
        }
        Shape::Tuple { elements } => {
            let mut flat = Vec::new();
            for element in elements {
                let child = intern(element, earlier);
                flat.push(child);
            }
            SchemaNode::Tuple { elements: flat }
        }
        Shape::Enum { name, variants } => {
            let mut flat = Vec::new();
            for variant in variants {
                let fields = intern_fields(&variant.fields, earlier);
                let entry = VariantNode { name: Str::from_static(variant.name), selector: variant.selector, fields };
                flat.push(entry);
            }
            SchemaNode::Enum { name: Str::from_static(name), variants: flat }
        }
        Shape::Reference { written, protocol } => {
            let child = intern(written, earlier);
            SchemaNode::Reference { written: child, protocol: super::protocol::protocol_node(protocol) }
        }
        Shape::Link { written, kind } => {
            let child = intern(written, earlier);
            SchemaNode::Link { written: child, kind }
        }
    }
}

/// Returns the index for `shape`, pushing its node when no equal node is present.
fn intern(shape: &Shape, earlier: &mut Vec<SchemaNode>) -> u32 {
    let node = node_of(shape, earlier);
    find_or_push(node, earlier)
}

/// Interns one variant's fields.
fn intern_fields(fields: &crate::Fields, earlier: &mut Vec<SchemaNode>) -> FieldsNode {
    match fields {
        crate::Fields::Named(named) => {
            let mut flat = Vec::new();
            for field in *named {
                let child = intern(&field.shape, earlier);
                let entry = FieldNode { name: Str::from_static(field.name), shape: child };
                flat.push(entry);
            }
            FieldsNode::Named(flat)
        }
        crate::Fields::Unnamed(shapes) => {
            let mut flat = Vec::new();
            for shape in *shapes {
                let child = intern(shape, earlier);
                flat.push(child);
            }
            FieldsNode::Unnamed(flat)
        }
    }
}

/// Returns the existing index for `node` or pushes it.
fn find_or_push(node: SchemaNode, earlier: &mut Vec<SchemaNode>) -> u32 {
    for (position, existing) in earlier.iter().enumerate() {
        let is_equal = *existing == node;
        if is_equal {
            return node_index(position);
        }
    }

    let index = node_index(earlier.len());
    earlier.push(node);

    index
}

/// Refuses the first node naming an index at or above its own.
fn reject_forward(nodes: &[SchemaNode]) -> Result<(), DecodeError> {
    for (position, node) in nodes.iter().enumerate() {
        let own = node_index(position);
        let children = node.children();
        let is_forward = children.into_iter().any(|child| child >= own);
        if is_forward {
            let fault = SchemaFault::ForwardReference;

            return Err(DecodeError::InvalidSchema { node: own, fault });
        }
    }

    Ok(())
}

/// Refuses the first map or set whose key/element is not a key shape.
fn reject_bad_key(nodes: &[SchemaNode]) -> Result<(), DecodeError> {
    for (position, node) in nodes.iter().enumerate() {
        let key = match node {
            SchemaNode::Map { key, .. } => *key,
            SchemaNode::Set(element) => *element,
            SchemaNode::Boolean
            | SchemaNode::Integer(_)
            | SchemaNode::Float(_)
            | SchemaNode::String
            | SchemaNode::Bytes
            | SchemaNode::Json
            | SchemaNode::Option(_)
            | SchemaNode::Sequence(_)
            | SchemaNode::Array { .. }
            | SchemaNode::Struct { .. }
            | SchemaNode::Tuple { .. }
            | SchemaNode::Enum { .. }
            | SchemaNode::Reference { .. }
            | SchemaNode::Link { .. } => continue,
        };
        let key_ok = is_key_shape(nodes, key);
        if !key_ok {
            let index = node_index(position);
            let fault = SchemaFault::KeyShape;

            return Err(DecodeError::InvalidSchema { node: index, fault });
        }
    }

    Ok(())
}

/// Whether the node at `index` is a key shape: an integer, string, bytes, an array of `U8`, a struct of exactly one key
/// shape, or a link written as a key shape, following single-field structs and links by loop.
fn is_key_shape(nodes: &[SchemaNode], mut index: u32) -> bool {
    loop {
        let position = index as usize;
        let found = nodes.get(position);
        let Some(node) = found else {
            return false;
        };

        match node {
            SchemaNode::Integer(_) | SchemaNode::String | SchemaNode::Bytes => {
                return true;
            }
            SchemaNode::Array { element, .. } => {
                let element_position = *element as usize;
                let element_node = nodes.get(element_position);
                let Some(element_node) = element_node else {
                    return false;
                };
                let is_bytes = *element_node == SchemaNode::Integer(Integer::U8);

                return is_bytes;
            }
            SchemaNode::Struct { fields, .. } => {
                let count = fields.len();
                let is_single = count == 1;
                if is_single {
                    let first = fields.first();
                    let Some(field) = first else {
                        return false;
                    };
                    index = field.shape;
                } else {
                    return false;
                }
            }
            SchemaNode::Link { written, .. } => index = *written,
            SchemaNode::Boolean
            | SchemaNode::Float(_)
            | SchemaNode::Json
            | SchemaNode::Option(_)
            | SchemaNode::Sequence(_)
            | SchemaNode::Set(_)
            | SchemaNode::Map { .. }
            | SchemaNode::Tuple { .. }
            | SchemaNode::Enum { .. }
            | SchemaNode::Reference { .. } => {
                return false;
            }
        }
    }
}

/// Refuses the first node equal to an earlier one.
fn reject_repeated(nodes: &[SchemaNode]) -> Result<(), DecodeError> {
    for (position, node) in nodes.iter().enumerate() {
        let mut duplicate = false;
        for earlier in nodes.iter().take(position) {
            let is_equal = *earlier == *node;
            duplicate = duplicate || is_equal;
        }

        if duplicate {
            let index = node_index(position);
            let fault = SchemaFault::Repeated;

            return Err(DecodeError::InvalidSchema { node: index, fault });
        }
    }

    Ok(())
}

/// Refuses the first non-root node named by no later node.
fn reject_unreferenced(nodes: &[SchemaNode]) -> Result<(), DecodeError> {
    let length = nodes.len();
    let last_position = length.saturating_sub(1);

    for (position, _) in nodes.iter().enumerate() {
        let is_root = position == last_position;
        if is_root {
            continue;
        }

        let target = node_index(position);
        let mut named = false;
        for later in nodes.iter().skip(position + 1) {
            let direct = later.children().contains(&target);
            named = named || direct;
        }

        if !named {
            let fault = SchemaFault::Unreferenced;

            return Err(DecodeError::InvalidSchema { node: target, fault });
        }
    }

    Ok(())
}

/// Whether two fields share one name, comparing sorted names side by side.
fn has_repeated_field_name(fields: &[FieldNode]) -> bool {
    let mut names: Vec<&str> = fields.iter().map(|field| field.name.as_str()).collect();
    names.sort_unstable();
    let mut repeated = false;
    for window in names.windows(2) {
        let first = window.first();
        let second = window.get(1);
        let same = first == second;
        if same {
            repeated = true;
            break;
        }
    }

    repeated
}

/// Whether two variants share one name, comparing sorted names side by side.
fn has_repeated_variant_name(variants: &[VariantNode]) -> bool {
    let mut names: Vec<&str> = variants.iter().map(|variant| variant.name.as_str()).collect();
    names.sort_unstable();
    let mut repeated = false;
    for window in names.windows(2) {
        let first = window.first();
        let second = window.get(1);
        let same = first == second;
        if same {
            repeated = true;
            break;
        }
    }

    repeated
}

/// Whether two variants share one selector, comparing sorted selectors side by side.
fn has_repeated_variant_selector(variants: &[VariantNode]) -> bool {
    let mut selectors: Vec<u32> = variants.iter().map(|variant| variant.selector).collect();
    selectors.sort_unstable();
    let mut repeated = false;
    for window in selectors.windows(2) {
        let first = window.first();
        let second = window.get(1);
        let same = first == second;
        if same {
            repeated = true;
            break;
        }
    }

    repeated
}

/// Refuses the first struct or variant with two fields of one name.
fn reject_repeated_field(nodes: &[SchemaNode]) -> Result<(), DecodeError> {
    for (position, node) in nodes.iter().enumerate() {
        let mut repeated = false;
        if let SchemaNode::Struct { fields, .. } = node {
            repeated = has_repeated_field_name(fields);
        } else if let SchemaNode::Enum { variants, .. } = node {
            for variant in variants {
                let variant_repeated = match &variant.fields {
                    FieldsNode::Named(named) => has_repeated_field_name(named),
                    FieldsNode::Unnamed(_) => false,
                };
                if variant_repeated {
                    repeated = true;
                    break;
                }
            }
        }

        if repeated {
            let index = node_index(position);
            let fault = SchemaFault::RepeatedField;

            return Err(DecodeError::InvalidSchema { node: index, fault });
        }
    }

    Ok(())
}

/// Refuses the first enum with two variants of one name.
fn reject_repeated_variant(nodes: &[SchemaNode]) -> Result<(), DecodeError> {
    for (position, node) in nodes.iter().enumerate() {
        let repeated = if let SchemaNode::Enum { variants, .. } = node {
            has_repeated_variant_name(variants)
        } else {
            false
        };

        if repeated {
            let index = node_index(position);
            let fault = SchemaFault::RepeatedVariant;

            return Err(DecodeError::InvalidSchema { node: index, fault });
        }
    }

    Ok(())
}

/// Refuses the first enum with two variants of one selector.
fn reject_repeated_selector(nodes: &[SchemaNode]) -> Result<(), DecodeError> {
    for (position, node) in nodes.iter().enumerate() {
        let repeated = if let SchemaNode::Enum { variants, .. } = node {
            has_repeated_variant_selector(variants)
        } else {
            false
        };

        if repeated {
            let index = node_index(position);
            let fault = SchemaFault::RepeatedSelector;

            return Err(DecodeError::InvalidSchema { node: index, fault });
        }
    }

    Ok(())
}

/// Refuses the first reference whose protocol is not in ascending order, each kind once.
fn reject_unordered_kinds(nodes: &[SchemaNode]) -> Result<(), DecodeError> {
    for (position, node) in nodes.iter().enumerate() {
        if let SchemaNode::Reference { protocol, .. } = node
            && !super::protocol::is_ascending(protocol)
        {
            let index = node_index(position);
            let fault = SchemaFault::UnorderedKinds;

            return Err(DecodeError::InvalidSchema { node: index, fault });
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Budget, from_bytes, to_bytes};
    use alloc::collections::BTreeMap;
    use alloc::string::String;
    use alloc::vec;

    #[test]
    fn shared_shape_appears_once_with_children_first() {
        // Catches an `of` walk that appends a node per occurrence instead of sharing equals.
        let shape = Shape::Struct {
            name: "Small",
            fields: &[
                Field { name: "a", shape: Shape::Integer(Integer::U32) },
                Field { name: "b", shape: Shape::Integer(Integer::U32) },
            ],
        };
        let flat = SchemaNodes::of(&shape);
        let first = SchemaNode::Integer(Integer::U32);
        let root = SchemaNode::Struct {
            name: Str::from_static("Small"),
            fields: vec![
                FieldNode { name: Str::from_static("a"), shape: 0 },
                FieldNode { name: Str::from_static("b"), shape: 0 },
            ],
        };
        assert_eq!(flat.count(), 2);
        assert_eq!(flat.node(0), Some(&first));
        assert_eq!(flat.node(1), Some(&root));
        assert_eq!(flat.root(), &root);
    }

    #[test]
    fn map_and_enum_flat_form_survives_a_round_trip() {
        // Catches an `of` walk that emits what the checked decode refuses.
        let shape = <BTreeMap<String, Result<u32, String>> as Schema>::SHAPE;
        let flat = SchemaNodes::of(&shape);
        let bytes = to_bytes(&flat);
        let is_ok = bytes.is_ok();
        assert!(is_ok);
        if let Ok(bytes) = bytes {
            let mut budget = Budget::new(4096);
            let back = from_bytes::<SchemaNodes>(&bytes, &mut budget);
            assert_eq!(back, Ok(flat));
        }
    }

    #[test]
    fn empty_list_is_refused() {
        // Catches a decoder that invents a root for no nodes.
        let empty: Vec<SchemaNode> = vec![];
        let bytes = to_bytes(&empty);
        let is_ok = bytes.is_ok();
        assert!(is_ok);
        if let Ok(bytes) = bytes {
            let mut budget = Budget::new(64);
            let refused = from_bytes::<SchemaNodes>(&bytes, &mut budget);
            let expected = Err(DecodeError::InvalidSchema { node: 0, fault: SchemaFault::Empty });
            assert_eq!(refused, expected);
        }
    }

    #[test]
    fn forward_reference_is_refused() {
        // Catches a decoder that follows an index at or above its own node.
        let nodes = vec![SchemaNode::Sequence(1), SchemaNode::Boolean];
        let bytes = to_bytes(&nodes);
        let is_ok = bytes.is_ok();
        assert!(is_ok);
        if let Ok(bytes) = bytes {
            let mut budget = Budget::new(256);
            let refused = from_bytes::<SchemaNodes>(&bytes, &mut budget);
            let expected = Err(DecodeError::InvalidSchema { node: 0, fault: SchemaFault::ForwardReference });
            assert_eq!(refused, expected);
        }
    }

    #[test]
    fn non_key_set_is_refused() {
        // Catches a decoder that accepts a set element outside the key shapes.
        let nodes = vec![SchemaNode::Boolean, SchemaNode::Set(0)];
        let Ok(bytes) = to_bytes(&nodes) else {
            panic!("nodes encode");
        };
        let mut budget = Budget::new(256);
        let refused = from_bytes::<SchemaNodes>(&bytes, &mut budget);
        assert_eq!(refused, Err(DecodeError::InvalidSchema { node: 1, fault: SchemaFault::KeyShape }));
    }

    #[test]
    fn non_key_map_is_refused() {
        // Catches a decoder that accepts a map key outside the key shapes.
        let nodes = vec![SchemaNode::Boolean, SchemaNode::Integer(Integer::U32), SchemaNode::Map { key: 0, value: 1 }];
        let bytes = to_bytes(&nodes);
        let is_ok = bytes.is_ok();
        assert!(is_ok);
        if let Ok(bytes) = bytes {
            let mut budget = Budget::new(256);
            let refused = from_bytes::<SchemaNodes>(&bytes, &mut budget);
            let expected = Err(DecodeError::InvalidSchema { node: 2, fault: SchemaFault::KeyShape });
            assert_eq!(refused, expected);
        }
    }

    #[test]
    fn repeated_node_is_refused() {
        // Catches a decoder that keeps two equal nodes instead of sharing one.
        let nodes = vec![SchemaNode::Boolean, SchemaNode::Boolean];
        let bytes = to_bytes(&nodes);
        let is_ok = bytes.is_ok();
        assert!(is_ok);
        if let Ok(bytes) = bytes {
            let mut budget = Budget::new(256);
            let refused = from_bytes::<SchemaNodes>(&bytes, &mut budget);
            let expected = Err(DecodeError::InvalidSchema { node: 1, fault: SchemaFault::Repeated });
            assert_eq!(refused, expected);
        }
    }

    #[test]
    fn unreferenced_node_is_refused() {
        // Catches a decoder that keeps a node no later node names.
        let nodes = vec![SchemaNode::Boolean, SchemaNode::Integer(Integer::U8), SchemaNode::Sequence(1)];
        let bytes = to_bytes(&nodes);
        let is_ok = bytes.is_ok();
        assert!(is_ok);
        if let Ok(bytes) = bytes {
            let mut budget = Budget::new(256);
            let refused = from_bytes::<SchemaNodes>(&bytes, &mut budget);
            let expected = Err(DecodeError::InvalidSchema { node: 0, fault: SchemaFault::Unreferenced });
            assert_eq!(refused, expected);
        }
    }

    #[test]
    fn repeated_struct_field_is_refused() {
        // Catches a decoder that lets two struct fields share one name.
        let nodes = vec![
            SchemaNode::Integer(Integer::U8),
            SchemaNode::Struct {
                name: Str::from_static("Dup"),
                fields: vec![
                    FieldNode { name: Str::from_static("a"), shape: 0 },
                    FieldNode { name: Str::from_static("a"), shape: 0 },
                ],
            },
        ];
        let bytes = to_bytes(&nodes);
        let is_ok = bytes.is_ok();
        assert!(is_ok);
        if let Ok(bytes) = bytes {
            let mut budget = Budget::new(256);
            let refused = from_bytes::<SchemaNodes>(&bytes, &mut budget);
            let expected = Err(DecodeError::InvalidSchema { node: 1, fault: SchemaFault::RepeatedField });
            assert_eq!(refused, expected);
        }
    }

    #[test]
    fn repeated_variant_field_is_refused() {
        // Catches a decoder that lets two fields of one variant share one name.
        let nodes = vec![
            SchemaNode::Integer(Integer::U8),
            SchemaNode::Enum {
                name: Str::from_static("E"),
                variants: vec![VariantNode {
                    name: Str::from_static("V"),
                    selector: 0,
                    fields: FieldsNode::Named(vec![
                        FieldNode { name: Str::from_static("a"), shape: 0 },
                        FieldNode { name: Str::from_static("a"), shape: 0 },
                    ]),
                }],
            },
        ];
        let bytes = to_bytes(&nodes);
        let is_ok = bytes.is_ok();
        assert!(is_ok);
        if let Ok(bytes) = bytes {
            let mut budget = Budget::new(512);
            let refused = from_bytes::<SchemaNodes>(&bytes, &mut budget);
            let expected = Err(DecodeError::InvalidSchema { node: 1, fault: SchemaFault::RepeatedField });
            assert_eq!(refused, expected);
        }
    }

    #[test]
    fn repeated_variant_name_is_refused() {
        // Catches a decoder that lets two variants share one name.
        let nodes = vec![
            SchemaNode::Boolean,
            SchemaNode::Enum {
                name: Str::from_static("E"),
                variants: vec![
                    VariantNode { name: Str::from_static("A"), selector: 0, fields: FieldsNode::Unnamed(vec![0]) },
                    VariantNode { name: Str::from_static("A"), selector: 1, fields: FieldsNode::Unnamed(vec![0]) },
                ],
            },
        ];
        let bytes = to_bytes(&nodes);
        let is_ok = bytes.is_ok();
        assert!(is_ok);
        if let Ok(bytes) = bytes {
            let mut budget = Budget::new(512);
            let refused = from_bytes::<SchemaNodes>(&bytes, &mut budget);
            let expected = Err(DecodeError::InvalidSchema { node: 1, fault: SchemaFault::RepeatedVariant });
            assert_eq!(refused, expected);
        }
    }

    #[test]
    fn repeated_variant_selector_is_refused() {
        // Catches a decoder that lets two variants share one selector.
        let nodes = vec![
            SchemaNode::Boolean,
            SchemaNode::Enum {
                name: Str::from_static("E"),
                variants: vec![
                    VariantNode { name: Str::from_static("A"), selector: 3, fields: FieldsNode::Unnamed(vec![0]) },
                    VariantNode { name: Str::from_static("B"), selector: 3, fields: FieldsNode::Unnamed(vec![0]) },
                ],
            },
        ];
        let bytes = to_bytes(&nodes);
        let is_ok = bytes.is_ok();
        assert!(is_ok);
        if let Ok(bytes) = bytes {
            let mut budget = Budget::new(512);
            let refused = from_bytes::<SchemaNodes>(&bytes, &mut budget);
            let expected = Err(DecodeError::InvalidSchema { node: 1, fault: SchemaFault::RepeatedSelector });
            assert_eq!(refused, expected);
        }
    }

    #[test]
    fn same_field_name_in_two_variants_is_kept() {
        // Catches a check that compares field names across variants.
        let root = SchemaNode::Enum {
            name: Str::from_static("E"),
            variants: vec![
                VariantNode {
                    name: Str::from_static("A"),
                    selector: 0,
                    fields: FieldsNode::Named(vec![FieldNode { name: Str::from_static("a"), shape: 0 }]),
                },
                VariantNode {
                    name: Str::from_static("B"),
                    selector: 1,
                    fields: FieldsNode::Named(vec![FieldNode { name: Str::from_static("a"), shape: 0 }]),
                },
            ],
        };
        let nodes = vec![SchemaNode::Boolean, root.clone()];
        let bytes = to_bytes(&nodes);
        let is_ok = bytes.is_ok();
        assert!(is_ok);
        if let Ok(bytes) = bytes {
            let mut budget = Budget::new(512);
            let back = from_bytes::<SchemaNodes>(&bytes, &mut budget);
            let expected = SchemaNodes { earlier: vec![SchemaNode::Boolean], root };
            assert_eq!(back, Ok(expected));
        }
    }

    #[test]
    fn links_survive_a_round_trip_and_may_be_keys() {
        // Catches a link's kind lost on the way through bytes, or a decoder that refuses a set or map keyed by a link
        // written as a key shape, which `of` makes for a set of links.
        use crate::kind::samples::{LinkTo, Named, NoteOn, Path, Unkeyed};
        use alloc::collections::BTreeSet;

        let shapes = [
            <BTreeMap<LinkTo<NoteOn>, Unkeyed<Named>> as Schema>::SHAPE,
            <BTreeSet<LinkTo<Path>> as Schema>::SHAPE,
            <(LinkTo<NoteOn>, LinkTo<Path>, Unkeyed<[u8; 4]>) as Schema>::SHAPE,
        ];
        for shape in shapes {
            let flat = SchemaNodes::of(&shape);
            let Ok(bytes) = to_bytes(&flat) else {
                panic!("a flat schema encodes");
            };
            assert_eq!(from_bytes::<SchemaNodes>(&bytes, &mut Budget::new(4096)), Ok(flat));
        }
    }

    #[test]
    fn a_link_written_as_no_key_shape_is_no_key() {
        // Catches a key check that takes any link for a key, whatever it is written as.
        let nodes = vec![SchemaNode::Boolean, SchemaNode::Link { written: 0, kind: None }, SchemaNode::Set(1)];
        let Ok(bytes) = to_bytes(&nodes) else {
            panic!("nodes encode");
        };
        let refused = from_bytes::<SchemaNodes>(&bytes, &mut Budget::new(256));
        assert_eq!(refused, Err(DecodeError::InvalidSchema { node: 2, fault: SchemaFault::KeyShape }));
    }
}
