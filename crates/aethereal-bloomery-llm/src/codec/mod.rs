//! The codec between a [`ToolOffer`], its program's [`ProgramManifest`], and the model (ADR-0069, §4).
//!
//! A program is offered as a tool from its manifest alone: the session is never built with the program's Rust types.
//! [`validate_offer`] proves, before a turn runs, that every field an offer binds to a slot is a link to an artifact of
//! the slot's kind. [`tool_declaration`] tells the model of the tool, its bound fields hidden. [`encode_tool_input`]
//! writes the model's JSON arguments and the slots' references as the program's input bytes and citations, ready for
//! `Batch::stage_erased`. [`decode_tool_result`] reads the program's result back as the text the model is shown and the
//! references the slots take.
//!
//! [`ToolOffer`]: crate::ToolOffer
//! [`ProgramManifest`]: aethereal_bloomery_program::ProgramManifest

mod declaration;
mod decode;
mod encode;
mod error;
#[cfg(test)]
mod tests;
mod validate;

pub use declaration::{tool_declaration, tool_declarations};
pub use decode::{DecodedToolResult, decode_tool_result, is_media_result};
pub use encode::{EncodedToolInput, encode_tool_input};
pub use error::{DeclarationError, OfferError, ToolDecodeError, ToolEncodeError};
pub use validate::validate_offer;

use crate::SlotDecl;
use aethereal_bloomery_journal::ErasedRef;
use aethereal_data::{Digest, FieldNode, KindKey, Schema, SchemaNode, SchemaNodes, Shape, is_object};

/// How a field holding a link to a slot's artifact writes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkForm {
    /// As a `Ref<K>`: the artifact's 32-byte digest, its kind's key in the schema.
    Digest(KindKey),
    /// As an `ErasedRef`: the artifact's 48-byte kind key, kind id, and digest.
    Erased,
}

impl LinkForm {
    /// The schema of a value written in this form.
    fn schema(self) -> SchemaNodes {
        SchemaNodes::of(&self.shape())
    }

    /// The shape of a value written in this form.
    const fn shape(self) -> Shape {
        match self {
            Self::Digest(key) => Shape::Link { written: &Digest::SHAPE, kind: Some(key) },
            Self::Erased => ErasedRef::SHAPE,
        }
    }
}

/// The fields of `schema`'s root when it is written as a JSON object: a struct of named fields, or of none.
fn object_fields(schema: &SchemaNodes) -> Option<&[FieldNode]> {
    let SchemaNode::Struct { fields, .. } = schema.root() else {
        return None;
    };

    is_object(schema).then_some(fields.as_slice())
}

/// The field of `fields` named `name`.
fn field_named<'fields>(fields: &'fields [FieldNode], name: &str) -> Option<&'fields FieldNode> {
    fields.iter().find(|field| *field.name == *name)
}

/// How the field `field` of `schema` holds an artifact of `slot`'s kind: none when it does not, as a link to another
/// kind, a link laid out as neither a `Ref<K>` nor an `ErasedRef`, or no link at all.
fn slot_link(schema: &SchemaNodes, field: &FieldNode, slot: &SlotDecl) -> Option<LinkForm> {
    let form = match schema.node(field.shape)? {
        SchemaNode::Link { kind: Some(key), .. } if *key == slot.kind_key() => LinkForm::Digest(*key),
        SchemaNode::Link { kind: None, .. } => LinkForm::Erased,
        _ => return None,
    };

    schema.same_layout_at(field.shape, &form.schema()).then_some(form)
}
