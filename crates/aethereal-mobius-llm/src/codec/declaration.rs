//! Declaring an offered program to the model as a tool: its name, what it does, and the JSON Schema of the arguments
//! the model gives, every field a slot fills hidden (ADR-0069, §4).

use super::{DeclarationError, field_named, object_fields};
use crate::{ToolDeclaration, ToolOffer};
use aethereal_data::{Budget, Json, SchemaNode, Str, json_schema_at, write_json_string};
use aethereal_mobius_program::{ProgramManifest, ProgramRef};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::string::String;
use alloc::vec::Vec;

/// The tool `offer` declares to the model, from the manifest of its program.
///
/// Its description is the offer's, or the program's own. Its input schema is the JSON Schema of the program's input
/// that `aethereal-data` writes for a struct of named fields, its fields in declared order, each required but an option,
/// and no other member allowed, with every field the offer binds to a slot left out of both `properties` and
/// `required`: the model never sees a slot's reference, and cannot give one. The text is the same for the same offer and
/// manifest, so the prompt's prefix stays the same from turn to turn. What is written is charged to `budget`.
///
/// # Errors
///
/// The program's input is not a struct of named fields, or of none; a binding names no field of it; or a field's
/// schema would not write within the budget.
pub fn tool_declaration(
    offer: &ToolOffer,
    manifest: &ProgramManifest,
    budget: &mut Budget,
) -> Result<ToolDeclaration, DeclarationError> {
    let tool = &offer.tool_name;
    let schema = &manifest.input.schema;
    let fields = object_fields(schema).ok_or_else(|| DeclarationError::InputNotObject { tool: tool.clone() })?;
    let unknown = offer.input_bindings.keys().find(|bound| field_named(fields, bound).is_none());
    if let Some(field) = unknown {
        return Err(DeclarationError::UnknownInputField { tool: tool.clone(), field: field.clone() });
    }

    let mut properties = String::new();
    let mut required = String::new();
    for field in fields.iter().filter(|field| !offer.input_bindings.contains_key(field.name.as_str())) {
        let described = json_schema_at(schema, field.shape, budget)
            .map_err(|error| DeclarationError::Schema { tool: tool.clone(), error })?;
        if !properties.is_empty() {
            properties.push(',');
        }
        write_json_string(&field.name, &mut properties);
        properties.push(':');
        properties.push_str(&described);

        // An option left out reads as none, as `from_json` reads it.
        if matches!(schema.node(field.shape), Some(SchemaNode::Option(_))) {
            continue;
        }
        if !required.is_empty() {
            required.push(',');
        }
        write_json_string(&field.name, &mut required);
    }

    let text = [
        "{\"type\":\"object\",\"properties\":{",
        &properties,
        "},\"required\":[",
        &required,
        "],\"additionalProperties\":false}",
    ]
    .concat();
    let input_schema =
        Json::parse(text, budget).map_err(|error| DeclarationError::Schema { tool: tool.clone(), error })?;
    let description = offer.description.clone().unwrap_or_else(|| Str::copy_str(&manifest.doc));

    Ok(ToolDeclaration { name: tool.clone(), description, input_schema })
}

/// The tools `offers` declare to the model, each from the manifest of its program in `manifests`, in the order of their
/// names: the same offers declare the same text, in the same order, whatever order they are offered in, so the
/// prompt's prefix stays the same from turn to turn. What is written is charged to `budget`.
///
/// # Errors
///
/// Two offers share a name, an offer's program has no manifest in `manifests`, or as [`tool_declaration`] says.
pub fn tool_declarations(
    offers: &[ToolOffer],
    manifests: &BTreeMap<ProgramRef, ProgramManifest>,
    budget: &mut Budget,
) -> Result<Vec<ToolDeclaration>, DeclarationError> {
    let mut sorted: Vec<&ToolOffer> = offers.iter().collect();
    sorted.sort_by(|left, right| left.tool_name.cmp(&right.tool_name));

    let mut named = BTreeSet::new();
    let mut declarations = Vec::with_capacity(sorted.len());
    for offer in sorted {
        let tool = &offer.tool_name;
        if !named.insert(tool) {
            return Err(DeclarationError::RepeatedTool { tool: tool.clone() });
        }
        let manifest =
            manifests.get(&offer.program).ok_or_else(|| DeclarationError::MissingManifest { tool: tool.clone() })?;
        declarations.push(tool_declaration(offer, manifest, budget)?);
    }

    Ok(declarations)
}
