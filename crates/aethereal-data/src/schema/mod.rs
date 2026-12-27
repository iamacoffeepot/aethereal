//! The schema vocabulary: the shapes a value's bytes can take (ADR-0003).

mod named_fields;
mod nodes;
mod protocol;
mod same_layout;
#[cfg(test)]
mod tests;
mod validate;

pub use named_fields::{FieldBytes, NamedElements, NamedFields, NamedSchema, NamedValue};
pub use nodes::{FieldNode, FieldsNode, SchemaFault, SchemaNode, SchemaNodes, VariantNode};
pub use protocol::{AnswerKey, Answered, ProtocolSet};

use crate::{KindKey, Plain};

/// The deepest schema nesting a walk follows: the most nodes below the root any node may lie, which a schema that
/// arrives as bytes is held to wherever it is walked down node by node (ADR-0007, ADR-0054).
pub const DEPTH_LIMIT: u32 = 128;

/// An integer width and signedness in the schema vocabulary (ADR-0003).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Integer {
    /// An unsigned 8-bit integer.
    U8,
    /// An unsigned 16-bit integer.
    U16,
    /// An unsigned 32-bit integer.
    U32,
    /// An unsigned 64-bit integer.
    U64,
    /// A signed 8-bit integer.
    I8,
    /// A signed 16-bit integer.
    I16,
    /// A signed 32-bit integer.
    I32,
    /// A signed 64-bit integer.
    I64,
}

impl Integer {
    /// The bytes an integer of this width takes (ADR-0002).
    pub(crate) const fn bytes(self) -> u64 {
        match self {
            Self::U8 | Self::I8 => 1,
            Self::U16 | Self::I16 => 2,
            Self::U32 | Self::I32 => 4,
            Self::U64 | Self::I64 => 8,
        }
    }
}

/// A float width in the schema vocabulary (ADR-0003).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Float {
    /// A 32-bit float.
    F32,
    /// A 64-bit float.
    F64,
}

impl Float {
    /// The bytes a float of this width takes (ADR-0002).
    pub(crate) const fn bytes(self) -> u64 {
        match self {
            Self::F32 => 4,
            Self::F64 => 8,
        }
    }
}

/// A shape in the schema vocabulary (ADR-0003).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// One byte, `0` or `1` (ADR-0002).
    Boolean,
    /// Its declared width, little-endian, two's complement (ADR-0002).
    Integer(Integer),
    /// Its IEEE 754 bits, little-endian (ADR-0002).
    Float(Float),
    /// A count, then that many bytes of UTF-8 (ADR-0002).
    String,
    /// A count, then that many bytes (ADR-0002).
    Bytes,
    /// A JSON value, carried as its text: a string's bytes, a count then that many bytes of UTF-8 (ADR-0038).
    Json,
    /// One byte, `0` or `1`; then the value if `1` (ADR-0002).
    Option(&'static Self),
    /// A count, then that many elements (ADR-0002).
    Sequence(&'static Self),
    /// A count, then that many unique key elements in strictly ascending key order (ADR-0002, ADR-0003).
    Set(&'static Self),
    /// The elements, with no count (ADR-0002).
    Array {
        /// The shape of each element.
        element: &'static Self,
        /// The number of elements.
        length: u32,
    },
    /// A count, then that many key and value pairs (ADR-0002).
    Map {
        /// The shape of each key; one of the key shapes ADR-0002 lists.
        key: &'static Self,
        /// The shape of each value.
        value: &'static Self,
    },
    /// Each field in declared order (ADR-0002).
    Struct {
        /// The struct's name; for readers that need it, never in the bytes (ADR-0003).
        name: &'static str,
        /// Each field in declared order.
        fields: &'static [Field],
    },
    /// Each element in order (ADR-0002).
    Tuple {
        /// Each element in order.
        elements: &'static [Self],
    },
    /// A selector, then the selected variant's fields in order (ADR-0002).
    Enum {
        /// The enum's name; for readers that need it, never in the bytes (ADR-0003).
        name: &'static str,
        /// Each variant with its declared selector.
        variants: &'static [Variant],
    },
    /// A reference to an actor, proven to take a protocol: written as `written` is, whatever the protocol, and laid out
    /// with the protocol it names, so a value that holds one has another layout when the kinds the protocol names
    /// change (ADR-0006, ADR-0016).
    Reference {
        /// The shape its bytes are written as.
        written: &'static Self,
        /// The protocol it was proven to take: its kinds, each with what it is answered with, in any order.
        protocol: &'static [Answered],
    },
    /// A link to content: written as `written` is, and laid out with the kind it names, so a value that holds one has
    /// another layout when the kind it links to changes its key, while its bytes stay those of `written` (ADR-0003,
    /// ADR-0063). Last, so the shapes before it keep their order in the vocabulary.
    Link {
        /// The shape its bytes are written as.
        written: &'static Self,
        /// The key of the kind it links to, named without following that kind's shape, so a kind may link to itself;
        /// `None` for a link whose bytes name their kind themselves.
        kind: Option<KindKey>,
    },
}

impl Shape {
    /// Whether a value of it can hold a reference to an actor: it is one, or one of its parts is. What decides, once for
    /// a type, whether reading its values reads a reference to prove (ADR-0054). A `Shape` is a finite tree fixed by a
    /// type, and a reference names its kinds by their keys without following them, so the recursion is bounded by the
    /// type, as the layout hash's is.
    #[must_use]
    pub const fn holds_reference(&self) -> bool {
        match *self {
            Self::Boolean | Self::Integer(_) | Self::Float(_) | Self::String | Self::Bytes | Self::Json => false,
            Self::Reference { .. } => true,
            Self::Link { written, .. } => written.holds_reference(),
            Self::Option(inner) | Self::Sequence(inner) | Self::Set(inner) | Self::Array { element: inner, .. } => {
                inner.holds_reference()
            }
            Self::Map { key, value } => key.holds_reference() || value.holds_reference(),
            Self::Struct { fields, .. } => fields_hold_reference(fields),
            Self::Tuple { elements } => shapes_hold_reference(elements),
            Self::Enum { variants, .. } => {
                let mut index = 0;
                while index < variants.len() {
                    let holds = match variants[index].fields {
                        Fields::Named(fields) => fields_hold_reference(fields),
                        Fields::Unnamed(shapes) => shapes_hold_reference(shapes),
                    };
                    if holds {
                        return true;
                    }
                    index += 1;
                }

                false
            }
        }
    }
}

/// Whether a value of one of `fields` can hold a reference to an actor, as [`Shape::holds_reference`] reads it.
const fn fields_hold_reference(fields: &[Field]) -> bool {
    let mut index = 0;
    while index < fields.len() {
        if fields[index].shape.holds_reference() {
            return true;
        }
        index += 1;
    }

    false
}

/// Whether a value of one of `shapes` can hold a reference to an actor, as [`Shape::holds_reference`] reads it.
const fn shapes_hold_reference(shapes: &[Shape]) -> bool {
    let mut index = 0;
    while index < shapes.len() {
        if shapes[index].holds_reference() {
            return true;
        }
        index += 1;
    }

    false
}

/// One field of a struct shape (ADR-0003).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field {
    /// The field's name; for readers that need it, never in the bytes (ADR-0003).
    pub name: &'static str,
    /// The field's shape.
    pub shape: Shape,
}

/// One variant of an enum shape (ADR-0003).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Variant {
    /// The variant's name; for readers that need it, never in the bytes (ADR-0003).
    pub name: &'static str,
    /// The variant's declared number on the wire, not its position (ADR-0002).
    pub selector: u32,
    /// The variant's fields in order.
    pub fields: Fields,
}

/// The fields of one enum variant (ADR-0003).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fields {
    /// Named fields, in declared order.
    Named(&'static [Field]),
    /// Positional fields, in order; a variant with no fields is `Unnamed(&[])`.
    Unnamed(&'static [Shape]),
}

/// A type that states its schema as a constant (ADR-0003).
pub trait Schema {
    /// The type's shape in the schema vocabulary (ADR-0003).
    const SHAPE: Shape;
    /// The shape of a sequence of this type (ADR-0004: `Vec<u8>` is `Bytes`).
    #[doc(hidden)]
    const SEQUENCE: Shape = Shape::Sequence(&Self::SHAPE);
}
