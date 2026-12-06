//! Reading a call's result back as the text the model is shown and the references the session's slots take
//! (ADR-0069, §4).

use super::{LinkForm, ToolDecodeError, field_named, object_fields, slot_link};
use crate::{FieldName, OutputBinding, SlotDecl, SlotName, ToolOffer};
use aethereal_data::{
    Budget, Digest, FieldBytes, NamedFields, NamedSchema, Str, from_bytes, to_json, write_json_string,
};
use aethereal_mobius_journal::{ErasedRef, KindSchema, framing};
use aethereal_mobius_program::ProgramManifest;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;

/// What the model is shown of a call's result: everything given to no slot.
const BOUND_WHOLE: &str = "ok";

/// A call's result as the session takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedToolResult {
    /// The text the model is shown.
    pub content: Str,
    /// The slots the result fills, and with what.
    pub slot_updates: BTreeMap<SlotName, ErasedRef>,
}

/// The result `result_bytes` of `offer`'s program, named `result_ref`, read back for the model and the slots.
///
/// The result must be of the kind the program's manifest says it makes, and its bytes those its reference names. With
/// no output binding the model is shown the result's JSON whole. Bound whole, the result's reference fills its slot,
/// and the model is shown `ok`. Bound by field, each bound field's reference fills its slot: a `Ref<K>` field's digest
/// with the slot's kind key and id, an `ErasedRef` field whole once its kind is checked to be the slot's; and the model
/// is shown a JSON object of the fields left, in declared order, or `ok` when none is left. Text longer than
/// `max_tool_result_bytes` is cut to at most that many bytes on a character's boundary and marked
/// `[truncated: N bytes omitted]`; the result itself stays whole in the journal. What is written is charged to `budget`.
///
/// # Errors
///
/// The result is of another kind or other bytes than it claims, a bound slot is undeclared or of another kind, a bound
/// field is missing or not a link to the slot's kind, or the bytes do not read, or their JSON passes the budget.
pub fn decode_tool_result(
    offer: &ToolOffer,
    manifest: &ProgramManifest,
    result_ref: ErasedRef,
    result_bytes: &[u8],
    slots: &BTreeMap<SlotName, SlotDecl>,
    max_tool_result_bytes: u32,
    budget: &mut Budget,
) -> Result<DecodedToolResult, ToolDecodeError> {
    let result = &manifest.result;
    let same_key = result_ref.kind_key() == result.kind_key;
    let same_id = result_ref.kind_id() == result.kind_id;
    if !(same_key && same_id) {
        return Err(ToolDecodeError::WrongKind { kind_key: result_ref.kind_key(), kind_id: result_ref.kind_id() });
    }
    if framing::address(result.kind_id, result_bytes) != result_ref.digest() {
        return Err(ToolDecodeError::WrongBytes);
    }

    let (text, slot_updates) = match &offer.output_binding {
        None => (to_json(&result.schema, result_bytes, budget).map_err(ToolDecodeError::Json)?, BTreeMap::new()),
        Some(OutputBinding::Root(slot_name)) => {
            let slot = declared(slots, slot_name)?;
            let same_key = slot.kind_key() == result.kind_key;
            let same_id = slot.kind_id() == result.kind_id;
            if !(same_key && same_id) {
                return Err(ToolDecodeError::NotSlotKind { slot: slot_name.clone() });
            }
            (String::from(BOUND_WHOLE), BTreeMap::from([(slot_name.clone(), result_ref)]))
        }
        Some(OutputBinding::Fields(bindings)) => bound_fields(bindings, result, result_bytes, slots, budget)?,
    };

    Ok(DecodedToolResult { content: truncated(text, max_tool_result_bytes), slot_updates })
}

/// The JSON of the result's fields `bindings` leaves to the model, and the references the fields it binds give their
/// slots.
fn bound_fields(
    bindings: &BTreeMap<FieldName, SlotName>,
    result: &KindSchema,
    bytes: &[u8],
    slots: &BTreeMap<SlotName, SlotDecl>,
    budget: &mut Budget,
) -> Result<(String, BTreeMap<SlotName, ErasedRef>), ToolDecodeError> {
    let schema = &result.schema;
    let fields = object_fields(schema).ok_or(ToolDecodeError::ResultNotObject)?;
    let named = NamedSchema::of(schema);
    let values = NamedFields::of(&named, bytes).map_err(ToolDecodeError::Decode)?;

    let mut updates = BTreeMap::new();
    for (field_name, slot_name) in bindings {
        let slot = declared(slots, slot_name)?;
        let field = field_named(fields, field_name)
            .ok_or_else(|| ToolDecodeError::UnknownResultField { field: field_name.clone() })?;
        let not_slot_kind = || ToolDecodeError::NotSlotKind { slot: slot_name.clone() };
        let form = slot_link(schema, field, slot).ok_or_else(not_slot_kind)?;
        let FieldBytes::Same(written) = values.field(field_name, &form.shape()) else {
            return Err(not_slot_kind());
        };
        let reference = match form {
            LinkForm::Digest(_) => {
                let digest = <[u8; 32]>::try_from(written).map_err(|_| not_slot_kind())?;
                ErasedRef::from_parts(slot.kind_key(), slot.kind_id(), Digest::from_bytes(digest))
            }
            LinkForm::Erased => {
                from_bytes::<ErasedRef>(written, &mut Budget::new(written.len())).map_err(ToolDecodeError::Decode)?
            }
        };
        let same_key = reference.kind_key() == slot.kind_key();
        let same_id = reference.kind_id() == slot.kind_id();
        if !(same_key && same_id) {
            return Err(not_slot_kind());
        }
        updates.insert(slot_name.clone(), reference);
    }

    let mut text = String::new();
    for field in fields.iter().filter(|field| !bindings.contains_key(field.name.as_str())) {
        let Some(json) = values.json(&field.name, budget).map_err(ToolDecodeError::Decode)? else {
            continue;
        };
        let opening = if text.is_empty() {
            '{'
        } else {
            ','
        };
        text.push(opening);
        write_json_string(&field.name, &mut text);
        text.push(':');
        text.push_str(json.as_str());
    }
    if text.is_empty() {
        text.push_str(BOUND_WHOLE);
    } else {
        text.push('}');
    }

    Ok((text, updates))
}

/// The slot `name` declares.
fn declared<'slots>(
    slots: &'slots BTreeMap<SlotName, SlotDecl>,
    name: &SlotName,
) -> Result<&'slots SlotDecl, ToolDecodeError> {
    slots.get(name).ok_or_else(|| ToolDecodeError::UnknownSlot { slot: name.clone() })
}

/// `text` cut to at most `most` bytes on a character's boundary, marked with how many bytes were cut, when it is
/// longer: the same text and bound always cut the same.
fn truncated(text: String, most: u32) -> Str {
    let most = usize::try_from(most).unwrap_or(usize::MAX);
    if text.len() <= most {
        return Str::from_owned(text);
    }

    let kept = text.floor_char_boundary(most);
    let omitted = text.len() - kept;
    let cut = text.get(..kept).unwrap_or_default();

    Str::from_owned(format!("{cut}[truncated: {omitted} bytes omitted]"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_on_a_character_boundary_and_marked() {
        // Catches a cut inside a character, which would make the text invalid UTF-8 or panic, a count of the bytes
        // kept rather than omitted, and a cut of text that fits.
        assert_eq!(truncated(String::from("abc"), 3), "abc");
        assert_eq!(truncated(String::from("abcd"), 3), "abc[truncated: 1 bytes omitted]");
        assert_eq!(truncated(String::from("a\u{e9}b"), 2), "a[truncated: 3 bytes omitted]");
        assert_eq!(truncated(String::from("\u{e9}"), 0), "[truncated: 2 bytes omitted]");
    }
}
