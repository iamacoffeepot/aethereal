//! What a table takes of an offer whose input a JSON Schema describes, and what it holds of it.

use super::{HeldOutput, Table};
use crate::{Call, Called, Offered, Output, ToolFlag, ToolInput, ToolSheet, Tooling, Typed};
use aethereal_actor::{Fault, ProtocolRef, actor};
use aethereal_data::{Budget, Json, Plain, SchemaNode, SchemaNodes, Str, from_bytes, text, to_bytes};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Harness, Unheard};
use std::num::NonZeroUsize;

/// What a stand-in worker is made from: nothing.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.tools.table_worker_config")]
struct WorkerConfig;

/// A second worker actor in the same engine so two `ProtocolRef<Tooling>` handles have distinct actor ids.
#[derive(Debug, Plain)]
#[kind(name = "aether.test.tools.table_worker")]
struct OtherWorker;

#[actor]
impl OtherWorker {
    fn begin(_: WorkerConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn call(&mut self, _: Call) -> Result<Called, Fault> {
        Ok(Called::Refused(text!("never asked")))
    }
}

/// A schema deeper than `json_schema`'s depth cap, so `written_tool` refuses it as unwritable.
fn too_deep_schema() -> SchemaNodes {
    let mut nodes = vec![SchemaNode::Boolean];
    for child in 0..200 {
        nodes.push(SchemaNode::Sequence(child));
    }
    let Ok(bytes) = to_bytes(&nodes) else {
        panic!("the nodes encode");
    };
    let Ok(deep) = from_bytes::<SchemaNodes>(&bytes, &mut Budget::new(1 << 16)) else {
        panic!("the nodes decode");
    };

    deep
}

/// Two distinct workers from the same engine.
fn two_workers() -> Result<(ProtocolRef<Tooling>, ProtocolRef<Tooling>), Unheard> {
    let setup = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0).with_cycle::<()>();
    let engine = setup.add_root::<OtherWorker>(&(), WorkerConfig)?.ready();
    let mut harness = Harness::bare(engine)?;
    let first = harness.protocol::<Tooling>();
    let second = harness.root::<OtherWorker>().protocol::<Tooling>();

    Ok((first, second))
}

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

#[test]
fn replace_atomically_adds_edits_and_drops_same_worker_tools() -> Result<(), Unheard> {
    // Catches a replacement that refuses a worker's own names, leaves dropped tools behind, or touches another
    // worker's tools.
    let (first, second) = two_workers()?;
    let mut table = Table::new();
    assert_eq!(table.take(vec![raw("alpha", "{}"), raw("beta", "{}")], first, 8), Offered::Yes);
    assert_eq!(table.take(vec![raw("other", "{}")], second, 8), Offered::Yes);

    let updated = ToolSheet::raw_json(
        Str::from_static("alpha"),
        text!("Updated alpha."),
        json(r#"{"type":"object","properties":{"n":{"type":"integer"}}}"#),
        Output::Json,
    );
    let added = raw("gamma", "{}");

    assert_eq!(table.replace(vec![updated.clone(), added.clone()], first, 8), Offered::Yes);
    assert!(table.tool("beta").is_none());
    assert_eq!(table.tool("alpha").map(|held| held.description.as_str()), Some("Updated alpha."));
    assert_eq!(table.tool("gamma").map(|held| held.worker.id()), Some(first.id()));
    assert_eq!(table.tool("other").map(|held| held.worker.id()), Some(second.id()));
    assert_eq!(table.sheets(), vec![updated, added, raw("other", "{}")]);

    Ok(())
}

#[test]
fn replace_collision_with_another_worker_preserves_previous_tools() -> Result<(), Unheard> {
    // Catches a replacement that overwrites another worker's tool or withdraws the caller's prior tools before
    // noticing a name collision.
    let (first, second) = two_workers()?;
    let mut table = Table::new();
    assert_eq!(table.take(vec![raw("alpha", "{}")], first, 8), Offered::Yes);
    assert_eq!(table.take(vec![raw("shared", "{}")], second, 8), Offered::Yes);

    let offered = table.replace(vec![raw("gamma", "{}"), raw("shared", "{}")], first, 8);

    assert_eq!(offered, Offered::Taken);
    assert_eq!(table.sheets(), vec![raw("alpha", "{}"), raw("shared", "{}")]);
    assert_eq!(table.tool("alpha").map(|held| held.worker.id()), Some(first.id()));
    assert_eq!(table.tool("shared").map(|held| held.worker.id()), Some(second.id()));

    Ok(())
}

#[test]
fn replace_duplicate_name_in_batch_preserves_previous_tools() -> Result<(), Unheard> {
    // Catches a replacement with duplicate incoming names withdrawing the caller's existing tools before refusing.
    let worker = worker()?;
    let mut table = Table::new();
    assert_eq!(table.take(vec![raw("alpha", "{}")], worker, 8), Offered::Yes);

    assert_eq!(table.replace(vec![raw("dup", "{}"), raw("dup", "{}")], worker, 8), Offered::Taken);
    assert_eq!(table.sheets(), vec![raw("alpha", "{}")]);

    Ok(())
}

#[test]
fn replace_room_check_counts_net_size_and_preserves_previous_tools_when_full() -> Result<(), Unheard> {
    // Catches a replacement that counts old and new tools together against `room` (blocking an in-place refresh at
    // capacity) or drops old tools before noticing the net size exceeds `room`.
    let (first, second) = two_workers()?;
    let mut table = Table::new();
    assert_eq!(table.take(vec![raw("a", "{}"), raw("b", "{}")], first, 3), Offered::Yes);
    assert_eq!(table.take(vec![raw("other", "{}")], second, 3), Offered::Yes);

    assert_eq!(table.replace(vec![raw("a", "{}"), raw("c", "{}")], first, 3), Offered::Yes);
    assert_eq!(table.sheets(), vec![raw("a", "{}"), raw("c", "{}"), raw("other", "{}")]);

    assert_eq!(table.replace(vec![raw("a", "{}"), raw("c", "{}"), raw("d", "{}")], first, 3), Offered::Full);
    assert_eq!(table.sheets(), vec![raw("a", "{}"), raw("c", "{}"), raw("other", "{}")]);

    Ok(())
}

#[test]
fn replace_invalid_sheet_preserves_previous_tools() -> Result<(), Unheard> {
    // Catches a replacement that mutates the table before checking bad names, non-object inputs, bad flags, or
    // unwritable schemas.
    let worker = worker()?;
    let mut table = Table::new();
    assert_eq!(table.take(vec![raw("kept", "{}")], worker, 8), Offered::Yes);

    let flag = ToolFlag { field: text!("path"), typed: Typed::Position, doc: text!("The path.") };
    let bad_flags = ToolSheet { flags: vec![flag], ..raw("flagged", "{}") };
    let unwritable = ToolSheet::raw_json(
        Str::from_static("unwritable"),
        text!("Bad output."),
        json("{}"),
        Output::Value(too_deep_schema()),
    );

    for (batch, expected) in [
        (vec![raw("fine", "{}"), raw("bad name", "{}")], Offered::BadName),
        (vec![raw("fine", "{}"), raw("bad", r#"{"type":"string"}"#)], Offered::NotAnObject),
        (vec![raw("fine", "{}"), bad_flags], Offered::BadFlags),
        (vec![raw("fine", "{}"), unwritable], Offered::Unwritable),
    ] {
        assert_eq!(table.replace(batch, worker, 8), expected);
        assert_eq!(table.sheets(), vec![raw("kept", "{}")]);
    }

    Ok(())
}

#[test]
fn replace_with_empty_list_withdraws_only_caller_tools() -> Result<(), Unheard> {
    // Catches an empty replacement leaving the caller's tools behind or removing another worker's tools.
    let (first, second) = two_workers()?;
    let mut table = Table::new();
    assert_eq!(table.take(vec![raw("a", "{}"), raw("b", "{}")], first, 8), Offered::Yes);
    assert_eq!(table.take(vec![raw("other", "{}")], second, 8), Offered::Yes);

    assert_eq!(table.replace(Vec::new(), first, 8), Offered::Yes);
    assert_eq!(table.sheets(), vec![raw("other", "{}")]);
    assert_eq!(table.replace(Vec::new(), first, 8), Offered::Yes);
    assert_eq!(table.sheets(), vec![raw("other", "{}")]);

    Ok(())
}
