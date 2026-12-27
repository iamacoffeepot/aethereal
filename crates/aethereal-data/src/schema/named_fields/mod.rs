//! A struct value's fields, or an enum value's variant and its fields, found by name in its bytes with the schema they
//! were written with (ADR-0054).

mod extents;
#[cfg(test)]
mod tests;

use super::DEPTH_LIMIT;
use super::same_layout::NodeLayouts;
#[cfg(feature = "json")]
use crate::json::to_json_at;
use crate::plain::{read_count, read_selector};
#[cfg(feature = "json")]
use crate::{Budget, Json, JsonError, JsonFault};
use crate::{DecodeError, FieldNode, FieldsNode, SchemaFault, SchemaNode, SchemaNodes, Shape};
use alloc::borrow::Cow;
use alloc::string::ToString;
use alloc::vec::Vec;
use extents::{Extents, Sizes};

/// A struct value's fields, or the fields of the variant an enum value holds, as its bytes hold them, each found by its
/// name with the schema the bytes were written with (ADR-0054).
///
/// The bytes are walked once, as it is made, by the schema alone (ADR-0007): each field's bytes begin where the
/// fields the schema lists before it end, whatever type later reads them. A field is then found by its name and
/// matched by its layout, the names inside it ignored (ADR-0006), and the protocols its references name ignored too,
/// at any depth: those change with the code that declares them, never the bytes (ADR-0054). Whoever asked for it reads
/// its bytes whole as the type it asked with, or finds the fields inside it by name in turn, through
/// [`Self::nested`]. A field a value holds by position, as a tuple struct or a tuple variant does, is named by its
/// position: `0`, `1`, and on.
pub struct NamedFields<'a> {
    schema: &'a NamedSchema<'a>,
    fields: Vec<Located<'a>>,
}

/// A schema values are found by name in, with what each walk of it needs worked out once, as it is made, and shared by
/// every value found in it: the size of each node's values, and each node's layout but for its references' protocols
/// (ADR-0054). Its work is in proportion to the schema's size, however many values are found in it.
pub struct NamedSchema<'a> {
    nodes: &'a SchemaNodes,
    sizes: Sizes,
    layouts: NodeLayouts,
}

impl<'a> NamedSchema<'a> {
    /// `nodes`, with the size and the layout of each node worked out.
    #[must_use]
    pub fn of(nodes: &'a SchemaNodes) -> Self {
        Self { nodes, sizes: Sizes::of(nodes), layouts: NodeLayouts::of(nodes) }
    }
}

/// One field: its name, the node of its shape, and its bytes.
struct Located<'a> {
    name: Cow<'a, str>,
    node: u32,
    bytes: &'a [u8],
}

/// What a struct holds under one field name, against the layout it is to be read with.
#[derive(Debug, PartialEq, Eq)]
pub enum FieldBytes<'a> {
    /// The struct has no field of that name.
    Absent,
    /// The struct has a field of that name, of another layout than in the protocols its references name: reading its
    /// bytes as the layout asked for would read something else.
    OtherLayout,
    /// The struct has a field of that name and of that layout but for the protocols its references name, which do not
    /// change its bytes: its bytes.
    Same(&'a [u8]),
}

/// A value whose fields are found by name in turn: a struct's, or those of the variant an enum value holds (ADR-0054).
pub enum NamedValue<'a> {
    /// A struct, and its fields.
    Struct(NamedFields<'a>),
    /// An enum, the variant its value holds, and that variant's fields.
    Variant {
        /// The variant's name in the schema the bytes were written with.
        name: &'a str,
        /// The variant's selector in that schema.
        selector: u32,
        /// The variant's fields.
        fields: NamedFields<'a>,
    },
    /// A sequence of values, each walked by its element schema.
    Sequence(NamedElements<'a>),
    /// A value of any other shape, which has no fields to name.
    Other,
}

/// Elements of a sequence value walked by their stored element schema (ADR-0054, ADR-0063).
pub struct NamedElements<'a> {
    schema: &'a NamedSchema<'a>,
    element: u32,
    items: Vec<&'a [u8]>,
}

impl<'a> NamedElements<'a> {
    /// Number of elements in the sequence.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.items.len()
    }

    /// Whether the sequence holds no elements.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Resolves each element into a [`NamedValue`] using the sequence's stored element schema.
    pub fn iter(&self) -> impl Iterator<Item = Result<NamedValue<'a>, DecodeError>> + '_ {
        self.items.iter().map(|bytes| NamedValue::at(self.schema, self.element, bytes))
    }
}

impl<'a> NamedValue<'a> {
    /// The value `bytes` holds for `schema`, by the shape of its root.
    ///
    /// # Errors
    ///
    /// [`DecodeError::InvalidSchema`] with [`SchemaFault::TooDeep`] when a node of `schema` lies further below its root
    /// than [`DEPTH_LIMIT`] nodes: each value found by name is a level a reader may walk down in turn, and a schema
    /// that arrives as bytes is held to the limit every walk is. Otherwise why `bytes` are not a value of `schema` as
    /// far as where each value ends shows it, as [`NamedFields::of`] says.
    pub fn of(schema: &'a NamedSchema<'a>, bytes: &'a [u8]) -> Result<Self, DecodeError> {
        let root = schema.nodes.count().saturating_sub(1);
        if schema.nodes.depth() > DEPTH_LIMIT {
            return Err(DecodeError::InvalidSchema { node: root, fault: SchemaFault::TooDeep });
        }

        Self::at(schema, root, bytes)
    }

    /// The value `bytes` holds for the node at `node` of `schema`.
    fn at(schema: &'a NamedSchema<'a>, node: u32, bytes: &'a [u8]) -> Result<Self, DecodeError> {
        let value = match schema.nodes.node(node) {
            Some(SchemaNode::Struct { fields, .. }) => Self::Struct(NamedFields::walked(schema, named(fields), bytes)?),
            Some(SchemaNode::Enum { variants, .. }) => {
                let mut input = bytes;
                let selector = read_selector(&mut input)?;
                let Some(variant) = variants.iter().find(|variant| variant.selector == selector) else {
                    return Err(DecodeError::InvalidSelector { name: "named by a schema", selector });
                };
                let held = match &variant.fields {
                    FieldsNode::Named(fields) => named(fields),
                    FieldsNode::Unnamed(shapes) => positional(shapes),
                };
                let fields = NamedFields::walked(schema, held, input)?;

                Self::Variant { name: &variant.name, selector, fields }
            }
            Some(SchemaNode::Sequence(element)) => {
                let mut input = bytes;
                let count = read_count(&mut input)?;
                let mut extents = Extents::of(schema.nodes, &schema.sizes, input);
                let mut items = Vec::new();
                for _ in 0..count {
                    items.push(extents.step_over(*element)?);
                }
                extents.finish()?;

                Self::Sequence(NamedElements { schema, element: *element, items })
            }
            _ => Self::Other,
        };

        Ok(value)
    }
}

impl<'a> NamedFields<'a> {
    /// The fields of the struct value `bytes` holds for `schema`.
    ///
    /// # Errors
    ///
    /// [`DecodeError::NotAStruct`] when `schema`'s root is not a struct, and [`SchemaFault::TooDeep`] as
    /// [`NamedValue::of`] says. Otherwise why `bytes` are not a value of `schema` as far as where each value ends shows
    /// it: an option byte other than `0` or `1`, a selector that names no variant, input that ends early, or bytes left
    /// over. What lies inside a field is checked by the type that reads it.
    pub fn of(schema: &'a NamedSchema<'a>, bytes: &'a [u8]) -> Result<Self, DecodeError> {
        let NamedValue::Struct(fields) = NamedValue::of(schema, bytes)? else {
            return Err(DecodeError::NotAStruct);
        };

        Ok(fields)
    }

    /// The fields `held` names, each a name and the node of its shape, in the order `bytes` holds them.
    fn walked(
        schema: &'a NamedSchema<'a>,
        held: Vec<(Cow<'a, str>, u32)>,
        bytes: &'a [u8],
    ) -> Result<Self, DecodeError> {
        let mut extents = Extents::of(schema.nodes, &schema.sizes, bytes);
        let mut fields = Vec::with_capacity(held.len());
        for (name, node) in held {
            let bytes = extents.step_over(node)?;
            fields.push(Located { name, node, bytes });
        }
        extents.finish()?;

        Ok(Self { schema, fields })
    }

    /// What the value holds under `name`, to be read as a value of `shape`.
    #[must_use]
    pub fn field(&self, name: &str, shape: &Shape) -> FieldBytes<'a> {
        let Some((node, bytes)) = self.find(name) else {
            return FieldBytes::Absent;
        };

        let same = self.schema.layouts.matches(node, &SchemaNodes::of(shape));
        if same {
            FieldBytes::Same(bytes)
        } else {
            FieldBytes::OtherLayout
        }
    }

    /// What the value holds under `name`, its own fields to be found by name in turn: none when it has no field of that
    /// name.
    ///
    /// # Errors
    ///
    /// Why the field's bytes are not a value of its shape as far as where each of its fields ends shows it, as
    /// [`Self::of`] says.
    pub fn nested(&self, name: &str) -> Result<Option<NamedValue<'a>>, DecodeError> {
        let Some((node, bytes)) = self.find(name) else {
            return Ok(None);
        };

        NamedValue::at(self.schema, node, bytes).map(Some)
    }

    /// What the value holds under `name` as JSON, written by the walk of ADR-0007 with the schema the bytes were
    /// written with, so a reader without the type it was written as reads it: none when it has no field of that name.
    /// The text written is charged to `budget`.
    ///
    /// # Errors
    ///
    /// Why the field's bytes are not a value of its shape, or the budget is spent.
    #[cfg(feature = "json")]
    pub fn json(&self, name: &str, budget: &mut Budget) -> Result<Option<Json>, DecodeError> {
        let Some((node, bytes)) = self.find(name) else {
            return Ok(None);
        };

        let text = to_json_at(self.schema.nodes, node, bytes, budget).map_err(|error| decode_fault(&error, node))?;

        Ok(Some(Json::written(text)))
    }

    /// The node and the bytes of the field `name`.
    fn find(&self, name: &str) -> Option<(u32, &'a [u8])> {
        self.fields.iter().find(|field| field.name == name).map(|field| (field.node, field.bytes))
    }
}

/// The fault the JSON walk from the field at `node` meets, as the byte codec names it: it walks bytes to text, so it
/// meets only what the codec refuses, and a schema nested past where it follows, which [`NamedValue::of`] already
/// refused.
#[cfg(feature = "json")]
fn decode_fault(error: &JsonError, node: u32) -> DecodeError {
    match error.fault() {
        JsonFault::Decode(fault) => fault,
        JsonFault::SchemaTooDeep => DecodeError::InvalidSchema { node, fault: SchemaFault::TooDeep },
        _ => DecodeError::InvalidJson,
    }
}

/// Each of `fields`, by its name.
fn named(fields: &[FieldNode]) -> Vec<(Cow<'_, str>, u32)> {
    fields.iter().map(|field| (Cow::Borrowed(field.name.as_str()), field.shape)).collect()
}

/// Each of `shapes`, named by its position.
fn positional<'a>(shapes: &[u32]) -> Vec<(Cow<'a, str>, u32)> {
    shapes.iter().enumerate().map(|(position, shape)| (Cow::Owned(position.to_string()), *shape)).collect()
}
