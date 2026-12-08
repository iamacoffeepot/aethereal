//! What a table takes of an offer whose input a JSON Schema describes, and what it holds of it.

use super::{HeldOutput, Table};
use crate::{Offered, Output, ToolFlag, ToolInput, ToolSheet, Tooling, Typed};
use aethereal_actor::ProtocolRef;
use aethereal_data::{Budget, Json, Str, text};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Harness, Unheard};
use std::num::NonZeroUsize;

/// A worker to name in an offer: the harness's own.
fn worker() -> Result<ProtocolRef<Tooling>, Unheard> {
    let engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0).with_cycle::<()>().ready();

    Ok(Harness::bare(engine)?.protocol::<Tooling>())
}

/// The JSON `text` states.
fn json(text: &str) -> Json {
    let Ok(json) = Json::parse(text, &mut Budget::new(1 << 16)) else {
        panic!("the text is JSON: {text}");
    };

    json
}

/// The sheet of a tool `name` whose input is described by the JSON Schema `schema`, answering JSON.
fn raw(name: &'static str, schema: &str) -> ToolSheet {
    ToolSheet::raw_json(Str::from_static(name), text!("Takes JSON."), json(schema), Output::Json)
}

#[test]
fn a_json_schema_of_an_object_is_held_as_it_was_given() -> Result<(), Unheard> {
    // Catches a given schema rewritten or dropped from what `tools/list` writes, and an output of JSON held as some
    // other output, which would list a schema it does not have.
    let schema = r#"{"type":"object", "properties":{"path":{"type":"string"}}}"#;
    let mut table = Table::new();

    assert_eq!(table.take(vec![raw("free", schema)], worker()?, 8), Offered::Yes);
    let Some(held) = table.tool("free") else {
        panic!("the tool is held");
    };
    assert_eq!(held.input_schema, schema);
    assert_eq!(held.input, ToolInput::JsonSchema(json(schema)));
    assert!(matches!(held.output, HeldOutput::Json));
    assert_eq!(table.sheets(), vec![raw("free", schema)]);
    Ok(())
}

#[test]
fn a_json_schema_of_no_object_is_refused() -> Result<(), Unheard> {
    // Catches a schema of a scalar or an array taken, whose tool no call's arguments, an object, could fit, and the
    // refusal leaving part of the batch held.
    let worker = worker()?;
    let mut table = Table::new();

    for schema in [r#"{"type":"string"}"#, "[]", "true", r#"{"type":["object","null"]}"#] {
        let offered = table.take(vec![raw("fine", "{}"), raw("bad", schema)], worker, 8);

        assert_eq!(offered, Offered::NotAnObject, "{schema}");
        assert!(table.is_empty(), "{schema}");
    }
    Ok(())
}

#[test]
fn a_json_schema_with_flags_is_refused() -> Result<(), Unheard> {
    // Catches flags taken for an input whose fields no schema of this engine's names, which a command line would
    // then read into fields the worker never asked for.
    let path = ToolFlag { field: text!("path"), typed: Typed::Position, doc: text!("The path.") };
    let flagged = ToolSheet { flags: vec![path], ..raw("free", r#"{"type":"object"}"#) };
    let mut table = Table::new();

    assert_eq!(table.take(vec![flagged], worker()?, 8), Offered::BadFlags);
    assert!(table.is_empty());
    Ok(())
}

#[test]
fn a_json_schema_counts_against_the_room_as_any_tool_does() -> Result<(), Unheard> {
    // Catches a raw sheet passed over by the room's check, with which a worker could hold past `most_tools`.
    let mut table = Table::new();

    assert_eq!(table.take(vec![raw("a", "{}"), raw("b", "{}")], worker()?, 1), Offered::Full);
    Ok(())
}
