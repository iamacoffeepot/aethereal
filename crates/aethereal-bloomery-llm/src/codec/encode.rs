//! Writing a call's JSON arguments and the session's slots as its program's input bytes (ADR-0069, §4).

use super::{LinkForm, ToolEncodeError, object_fields, slot_link};
use crate::{SlotDecl, SlotName, ToolOffer};
use aethereal_bloomery_journal::ErasedRef;
use aethereal_bloomery_program::ProgramManifest;
use aethereal_data::{
    Budget, DecodeError, FieldsNode, Json, JsonError, JsonFault, JsonForm, JsonStep, JsonTree, JsonValue, SchemaNode,
    SchemaNodes, Str, VariantNode, from_value_at, read_json, to_bytes,
};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

/// A program's input, written from a call's arguments and the session's slots: what `Batch::stage_erased` takes with
/// the manifest's input description.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedToolInput {
    /// The input's plain bytes.
    pub payload: Vec<u8>,
    /// The artifacts the bytes cite, in the order they hold them: the slots' references.
    pub citations: Vec<ErasedRef>,
}

/// The input of `offer`'s program, written from the model's arguments `llm_args` and the references `slots` hold.
///
/// The input's fields are written in their declared order. A field the offer binds to a slot is written from the slot's
/// reference, as a `Ref<K>`'s 32-byte digest or an `ErasedRef`'s 48 bytes as the field is declared, and cited; every
/// other field is read from the member of the arguments of its name by the JSON walk of ADR-0007, an option left out
/// reading as none. So the bytes are those the program's own Rust input type writes for the same values, citing what
/// it cites. What is read is charged to `budget`.
///
/// # Errors
///
/// The arguments are not a JSON object; they hold a member that is no field, or is a field a slot fills; they leave out
/// a field that is not an option; a member is not a value of its field; they hold a reference to an artifact, which
/// only a slot may give; or a bound slot is undeclared, empty, or of another kind than its field links to. Each is told
/// to the model, which may correct its call.
pub fn encode_tool_input(
    offer: &ToolOffer,
    manifest: &ProgramManifest,
    llm_args: &Json,
    slots: &BTreeMap<SlotName, SlotDecl>,
    budget: &mut Budget,
) -> Result<EncodedToolInput, ToolEncodeError> {
    let schema = &manifest.input.schema;
    let fields = object_fields(schema).ok_or(ToolEncodeError::InputNotObject)?;
    let tree = read_json(llm_args.as_str(), budget).map_err(ToolEncodeError::Unreadable)?;
    let JsonValue::Object(members) = tree.root() else {
        return Err(ToolEncodeError::ArgumentsNotObject);
    };
    let members = *members;

    // Members are sorted by name, so the first that is no unbound field is the one told.
    let unknown = tree.members(members).iter().find(|member| {
        let is_field = fields.iter().any(|field| *field.name == *member.name);
        let is_bound = offer.input_bindings.contains_key(member.name.as_str());

        is_bound || !is_field
    });
    if let Some(member) = unknown {
        return Err(ToolEncodeError::UnknownArgument { name: Str::copy_str(&member.name) });
    }

    let mut payload = Vec::new();
    let mut citations = Vec::new();
    for field in fields {
        if let Some((field_name, slot_name)) = offer.input_bindings.get_key_value(field.name.as_str()) {
            let slot = slots.get(slot_name).ok_or_else(|| ToolEncodeError::UnknownSlot { slot: slot_name.clone() })?;
            let form = slot_link(schema, field, slot).ok_or_else(|| ToolEncodeError::FieldNotSlotLink {
                field: field_name.clone(),
                slot: slot_name.clone(),
            })?;
            let reference = slot.erased_ref().ok_or_else(|| ToolEncodeError::EmptySlot { slot: slot_name.clone() })?;
            match form {
                LinkForm::Digest(_) => payload.extend_from_slice(&reference.digest().bytes()),
                LinkForm::Erased => payload.extend(to_bytes(&reference).map_err(ToolEncodeError::Encode)?),
            }
            citations.push(reference);
            continue;
        }

        let Some(value) = tree.member(members, &field.name) else {
            if matches!(schema.node(field.shape), Some(SchemaNode::Option(_))) {
                payload.push(0);
                continue;
            }
            return Err(ToolEncodeError::MissingArgument { name: field.name.clone() });
        };
        let bytes = from_value_at(schema, field.shape, &tree, value).map_err(|error| {
            let hint = enum_hint(schema, field.shape, &tree, value, &error);
            ToolEncodeError::InvalidArgument { name: field.name.clone(), error, hint }
        })?;
        payload.extend(bytes);
    }

    // The model can name no artifact: every link the bytes hold must be a slot's, so one more is in its arguments.
    let mut links = 0_usize;
    schema
        .validate_links(&payload, budget, |_, _| {
            links += 1;
            Ok::<(), DecodeError>(())
        })
        .map_err(ToolEncodeError::Unchecked)?;
    if links != citations.len() {
        return Err(ToolEncodeError::UncitedLink);
    }

    Ok(EncodedToolInput { payload, citations })
}

/// Produces a concise recovery hint when a JSON tool argument fails to decode an enum variant, naming valid object
/// and unit variants and calling out stringified JSON objects explicitly.
fn enum_hint(
    schema: &SchemaNodes,
    field_shape: u32,
    tree: &JsonTree<'_>,
    value: &JsonValue<'_>,
    error: &JsonError,
) -> Option<Box<str>> {
    let fault = error.fault();
    if !matches!(
        fault,
        JsonFault::UnknownVariant | JsonFault::Expected(JsonForm::Variant | JsonForm::Object | JsonForm::String)
    ) {
        return None;
    }

    let steps = error.path().steps();
    let stop_before_last =
        matches!(fault, JsonFault::UnknownVariant | JsonFault::Expected(JsonForm::Object | JsonForm::String))
            && matches!(steps.last(), Some(JsonStep::Variant(_)));
    let walk_steps = if stop_before_last {
        &steps[..steps.len() - 1]
    } else {
        steps
    };

    let (variants, offending) = locate_enum(schema, field_shape, tree, value, walk_steps)?;
    if variants.is_empty() {
        return None;
    }

    let mut object_variants = Vec::new();
    let mut unit_variants = Vec::new();
    for variant in variants {
        let is_unit = match &variant.fields {
            FieldsNode::Named(fields) => fields.is_empty(),
            FieldsNode::Unnamed(fields) => fields.is_empty(),
        };
        if is_unit {
            unit_variants.push(variant.name.as_str());
        } else {
            object_variants.push(variant.name.as_str());
        }
    }

    let mut out = String::new();
    if matches!(offending, JsonValue::String(_)) && !object_variants.is_empty() {
        out.push_str("received a JSON string; pass an unquoted JSON object ");
        format_variant_list(&object_variants, &unit_variants, &mut out);
        out.push_str(", not a JSON-encoded string");
    } else {
        out.push_str("expected one of: ");
        format_variant_list(&object_variants, &unit_variants, &mut out);
    }

    Some(out.into_boxed_str())
}

/// Walks `steps` through `schema` and `value` in lockstep, returning the target enum's variants and the JSON value at
/// that position when the target node is an enum.
fn locate_enum<'schema, 'json>(
    schema: &'schema SchemaNodes,
    mut shape: u32,
    tree: &'json JsonTree<'json>,
    mut value: &'json JsonValue<'json>,
    steps: &[JsonStep],
) -> Option<(&'schema [VariantNode], &'json JsonValue<'json>)> {
    let mut index = 0_usize;
    while index < steps.len() {
        shape = unwrap_option(schema, shape);
        match (schema.node(shape)?, &steps[index]) {
            (SchemaNode::Struct { fields, .. }, JsonStep::Field(name)) => {
                let field = fields.iter().find(|field| field.name == name.as_str())?;
                let JsonValue::Object(span) = value else {
                    return None;
                };
                value = tree.member(*span, name)?;
                shape = field.shape;
                index += 1;
            }
            (SchemaNode::Enum { variants, .. }, JsonStep::Variant(name)) => {
                let variant = variants.iter().find(|variant| variant.name == name.as_str())?;
                let JsonValue::Object(span) = value else {
                    return None;
                };
                let inner_value = tree.member(*span, name)?;
                match &variant.fields {
                    FieldsNode::Unnamed(elems) if elems.len() == 1 => {
                        value = inner_value;
                        shape = elems[0];
                        index += 1;
                    }
                    FieldsNode::Named(fields) => {
                        let Some(JsonStep::Field(field_name)) = steps.get(index + 1) else {
                            return None;
                        };
                        let field = fields.iter().find(|field| field.name == field_name.as_str())?;
                        let JsonValue::Object(inner_span) = inner_value else {
                            return None;
                        };
                        value = tree.member(*inner_span, field_name)?;
                        shape = field.shape;
                        index += 2;
                    }
                    FieldsNode::Unnamed(elems) => {
                        let Some(JsonStep::Index(pos)) = steps.get(index + 1) else {
                            return None;
                        };
                        let elem_shape = *elems.get(*pos)?;
                        let JsonValue::Array(inner_span) = inner_value else {
                            return None;
                        };
                        value = tree.elements(*inner_span).get(*pos)?;
                        shape = elem_shape;
                        index += 2;
                    }
                }
            }
            (
                SchemaNode::Sequence(elem) | SchemaNode::Set(elem) | SchemaNode::Array { element: elem, .. },
                JsonStep::Index(pos),
            ) => {
                let JsonValue::Array(span) = value else {
                    return None;
                };
                value = tree.elements(*span).get(*pos)?;
                shape = *elem;
                index += 1;
            }
            (SchemaNode::Tuple { elements }, JsonStep::Index(pos)) => {
                let JsonValue::Array(span) = value else {
                    return None;
                };
                value = tree.elements(*span).get(*pos)?;
                shape = *elements.get(*pos)?;
                index += 1;
            }
            (SchemaNode::Map { value: val_shape, .. }, JsonStep::Key(key)) => {
                let JsonValue::Object(span) = value else {
                    return None;
                };
                value = tree.member(*span, key)?;
                shape = *val_shape;
                index += 1;
            }
            _ => return None,
        }
    }

    shape = unwrap_option(schema, shape);
    match schema.node(shape)? {
        SchemaNode::Enum { variants, .. } => Some((variants.as_slice(), value)),
        _ => None,
    }
}

/// Peels any `Option` wrappers from `shape`.
fn unwrap_option(schema: &SchemaNodes, mut shape: u32) -> u32 {
    while let Some(SchemaNode::Option(inner)) = schema.node(shape) {
        shape = *inner;
    }
    shape
}

/// Formats enum variants as `{"Var": {...}}` for object variants and `"Unit"` for unit variants.
fn format_variant_list(object_variants: &[&str], unit_variants: &[&str], out: &mut String) {
    let mut first = true;
    for name in object_variants {
        if !first {
            out.push_str(", ");
        }
        first = false;
        out.push_str("{\"");
        out.push_str(name);
        out.push_str("\": {...}}");
    }
    for name in unit_variants {
        if !first {
            out.push_str(", ");
        }
        first = false;
        out.push('"');
        out.push_str(name);
        out.push('"');
    }
}
