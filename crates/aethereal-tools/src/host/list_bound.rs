//! Checks that a tool whose output carries a list bounds it with a limit and reports what it left out (ADR-0037).

use crate::{Output, ToolSheet};
use aethereal_data::{SchemaNode, SchemaNodes};

/// Why a tool sheet whose output carries a sequence fails the list-bound rule (ADR-0037).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListBoundFault {
    /// The output carries a top-level sequence, and the input has no integer `limit` or `most` field.
    NoLimit,
    /// The output carries a top-level sequence, and the output has no integer `omitted`, `skipped`, `next`, or `last`
    /// field to tell the caller what was left out or where to continue.
    NoOmitted,
}

/// Checks that `sheet` follows ADR-0037's list-bound rule: when its output carries a top-level sequence, its input
/// takes an integer `limit` or `most` field and its output reports what was left out (`omitted`, `skipped`, `next`, or
/// `last`).
///
/// # Errors
///
/// Returns [`ListBoundFault::NoLimit`] when a list-answering sheet takes no integer `limit` or `most` field, or
/// [`ListBoundFault::NoOmitted`] when its output has no integer field telling the caller what was left out.
pub fn list_bound(sheet: &ToolSheet) -> Result<(), ListBoundFault> {
    let schema = match &sheet.output {
        // An image, and JSON of no schema, carry no list this can see.
        Output::Image | Output::Json | Output::JsonOrImage => return Ok(()),
        Output::Value(schema) | Output::ValueOrImage(schema) => schema,
    };
    if !has_top_level_sequence(schema) {
        return Ok(());
    }
    let limited = sheet.input.schema().is_some_and(|input| has_integer_field(input, &["limit", "most"]));
    if !limited {
        return Err(ListBoundFault::NoLimit);
    }
    if !has_integer_field(schema, &["omitted", "skipped", "next", "last"]) {
        return Err(ListBoundFault::NoOmitted);
    }

    Ok(())
}

/// Whether `schema`'s root is a sequence or set, or a struct with a direct sequence or set field.
fn has_top_level_sequence(schema: &SchemaNodes) -> bool {
    match schema.root() {
        SchemaNode::Sequence(_) | SchemaNode::Set(_) => true,
        SchemaNode::Struct { fields, .. } => fields
            .iter()
            .filter_map(|field| unwrap_option(schema, field.shape))
            .any(|node| matches!(node, SchemaNode::Sequence(_) | SchemaNode::Set(_))),
        _ => false,
    }
}

/// Whether `schema`'s root is a struct with an integer field (or optional integer field) named in `names`.
fn has_integer_field(schema: &SchemaNodes, names: &[&str]) -> bool {
    let SchemaNode::Struct { fields, .. } = schema.root() else {
        return false;
    };

    fields.iter().any(|field| {
        names.contains(&field.name.as_str())
            && matches!(unwrap_option(schema, field.shape), Some(SchemaNode::Integer(_)))
    })
}

/// The node at `index` in `schema`, unwrapping one `Option` if present.
fn unwrap_option(schema: &SchemaNodes, index: u32) -> Option<&SchemaNode> {
    match schema.node(index)? {
        SchemaNode::Option(inner) => schema.node(*inner),
        other => Some(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Done, Output, ToolSheet};
    use aethereal_data::{Plain, Schema, SchemaNodes, text};

    #[derive(Plain)]
    #[kind(name = "aether.tools.test.bounded_in")]
    struct BoundedIn {
        limit: Option<u32>,
    }

    #[derive(Plain)]
    #[kind(name = "aether.tools.test.bounded_out")]
    struct BoundedOut {
        items: Vec<u32>,
        omitted: u32,
    }

    #[derive(Plain)]
    #[kind(name = "aether.tools.test.unbounded_in")]
    struct UnboundedIn {}

    #[derive(Plain)]
    #[kind(name = "aether.tools.test.no_omitted_out")]
    struct NoOmittedOut {
        items: Vec<u32>,
    }

    #[test]
    fn non_list_and_image_sheets_pass() {
        let done = ToolSheet::json::<UnboundedIn>(
            text!("done"),
            text!("does work."),
            Output::Value(SchemaNodes::of(&Done::SHAPE)),
        );
        let image = ToolSheet::json::<UnboundedIn>(text!("shot"), text!("captures a frame."), Output::Image);

        assert_eq!(list_bound(&done), Ok(()));
        assert_eq!(list_bound(&image), Ok(()));
    }

    #[test]
    fn list_sheet_with_limit_and_omitted_passes() {
        let sheet = ToolSheet::json::<BoundedIn>(
            text!("list_things"),
            text!("lists things."),
            Output::Value(SchemaNodes::of(&BoundedOut::SHAPE)),
        );

        assert_eq!(list_bound(&sheet), Ok(()));
    }

    #[test]
    fn list_sheet_without_limit_or_omitted_is_refused() {
        let no_limit = ToolSheet::json::<UnboundedIn>(
            text!("list_things"),
            text!("lists things."),
            Output::Value(SchemaNodes::of(&BoundedOut::SHAPE)),
        );
        let no_omitted = ToolSheet::json::<BoundedIn>(
            text!("list_things"),
            text!("lists things."),
            Output::Value(SchemaNodes::of(&NoOmittedOut::SHAPE)),
        );

        assert_eq!(list_bound(&no_limit), Err(ListBoundFault::NoLimit));
        assert_eq!(list_bound(&no_omitted), Err(ListBoundFault::NoOmitted));
    }
}
