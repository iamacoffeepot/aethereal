//! Writing a call's JSON arguments and the session's slots as its program's input bytes (ADR-0069, §4).

use super::{LinkForm, ToolEncodeError, object_fields, slot_link};
use crate::{SlotDecl, SlotName, ToolOffer};
use aethereal_data::{Budget, DecodeError, Json, JsonValue, SchemaNode, from_value_at, read_json, to_bytes};
use aethereal_mobius_journal::ErasedRef;
use aethereal_mobius_program::ProgramManifest;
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
        return Err(ToolEncodeError::UnknownArgument { name: member.name.clone() });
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
            return Err(ToolEncodeError::MissingArgument { name: String::from(field.name.as_str()) });
        };
        let bytes = from_value_at(schema, field.shape, &tree, value)
            .map_err(|error| ToolEncodeError::InvalidArgument { name: String::from(field.name.as_str()), error })?;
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
