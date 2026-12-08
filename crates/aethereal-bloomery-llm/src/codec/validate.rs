//! Checking an offer against its program's manifest and the session's slots, before any turn runs (ADR-0069, §4).

use super::{OfferError, field_named, object_fields, slot_link};
use crate::{FieldName, OutputBinding, SlotDecl, SlotName, ToolOffer};
use aethereal_bloomery_program::ProgramManifest;
use alloc::collections::{BTreeMap, BTreeSet};

/// Checks that `offer` fits the program `manifest` describes and the session's `slots`.
///
/// Both kinds the manifest describes must be consistent, and the input must be a struct of named fields, or of none,
/// so the model's arguments are a JSON object. Every input binding must name a declared slot and an input field that
/// links to an artifact of the slot's kind: a `Ref<K>` of the slot's kind key, or an `ErasedRef`. A result bound whole
/// must be of the slot's kind key and id; a result bound by field must be a struct of named fields, each bound field a
/// link to an artifact of its slot's kind, and no two bound to one slot. So a bound field is proven to be a reference
/// of the right kind, not 32 bytes of anything, before the model is asked anything.
///
/// # Errors
///
/// The first rule the offer breaks.
pub fn validate_offer(
    offer: &ToolOffer,
    manifest: &ProgramManifest,
    slots: &BTreeMap<SlotName, SlotDecl>,
) -> Result<(), OfferError> {
    if !manifest.input.is_consistent() {
        return Err(OfferError::InputInconsistent);
    }
    if !manifest.result.is_consistent() {
        return Err(OfferError::ResultInconsistent);
    }

    let input = &manifest.input.schema;
    let fields = object_fields(input).ok_or(OfferError::InputNotObject)?;
    for (field_name, slot_name) in &offer.input_bindings {
        let slot = declared(slots, slot_name)?;
        let field = field_named(fields, field_name)
            .ok_or_else(|| OfferError::UnknownInputField { field: field_name.clone() })?;
        if slot_link(input, field, slot).is_none() {
            return Err(OfferError::InputFieldNotSlotLink { field: field_name.clone(), slot: slot_name.clone() });
        }
    }

    match &offer.output_binding {
        None => Ok(()),
        Some(OutputBinding::Root(slot_name)) => {
            let slot = declared(slots, slot_name)?;
            let result = &manifest.result;
            let same_key = result.kind_key == slot.kind_key();
            let same_id = result.kind_id == slot.kind_id();
            if same_key && same_id {
                Ok(())
            } else {
                Err(OfferError::ResultNotSlotKind { slot: slot_name.clone() })
            }
        }
        Some(OutputBinding::Fields(bindings)) => bound_result_fields(bindings, manifest, slots),
    }
}

/// Checks each result field `bindings` binds, and that no two are bound to one slot.
fn bound_result_fields(
    bindings: &BTreeMap<FieldName, SlotName>,
    manifest: &ProgramManifest,
    slots: &BTreeMap<SlotName, SlotDecl>,
) -> Result<(), OfferError> {
    let result = &manifest.result.schema;
    let fields = object_fields(result).ok_or(OfferError::ResultNotObject)?;
    let mut filled = BTreeSet::new();
    for (field_name, slot_name) in bindings {
        let slot = declared(slots, slot_name)?;
        let field = field_named(fields, field_name)
            .ok_or_else(|| OfferError::UnknownResultField { field: field_name.clone() })?;
        if slot_link(result, field, slot).is_none() {
            return Err(OfferError::ResultFieldNotSlotLink { field: field_name.clone(), slot: slot_name.clone() });
        }
        if !filled.insert(slot_name) {
            return Err(OfferError::SlotBoundTwice { slot: slot_name.clone() });
        }
    }

    Ok(())
}

/// The slot `name` declares.
fn declared<'slots>(
    slots: &'slots BTreeMap<SlotName, SlotDecl>,
    name: &SlotName,
) -> Result<&'slots SlotDecl, OfferError> {
    slots.get(name).ok_or_else(|| OfferError::UnknownSlot { slot: name.clone() })
}
