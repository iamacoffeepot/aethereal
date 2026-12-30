//! End-to-end tests for `#[derive(ToolSpec)]` and `#[tools]` / `#[tool]`.

use crate::{Call, Called, Caller, CommandLine, Done, Output, Tool, ToolError, ToolImage, ToolOutput, ToolSpec, tools};
use aethereal_actor::{Answered, Anywhere, Fault, ProtocolRef, Reply, Turn, actor};
use aethereal_data::{Plain, Str, text, to_bytes};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Bench, Harness, Unheard};
use std::num::NonZeroUsize;

/// Adds two integers and returns their sum.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.tools.macro_test.add_numbers")]
#[tool(output = AddSum)]
struct AddNumbers {
    #[flag(position)]
    left: i32,
    #[flag(position)]
    right: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.macro_test.add_sum")]
struct AddSum {
    sum: i32,
}

/// Captures a synthetic image frame.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "aether.tools.macro_test.snap_frame")]
#[tool(name = "snap", output = ToolImage)]
struct SnapFrame {
    label: Str,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.macro_test.note_added")]
struct NoteAdded {
    count: u32,
    pitch: u8,
    beat: u32,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.macro_test.demo_config")]
struct DemoConfig;

#[derive(Debug, Plain)]
#[kind(name = "aether.tools.macro_test.demo_actor")]
struct DemoActor {
    notes: Vec<(u8, u32)>,
    cleared: u32,
}

#[actor(parent = Anywhere)]
impl DemoActor {
    fn begin(_: DemoConfig) -> Result<Self, Fault> {
        Ok(Self { notes: Vec::new(), cleared: 0 })
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Called, Fault> {
        self.dispatch_tool(&call, turn)
    }
}

#[tools(host, prefix = "demo_")]
impl DemoActor {
    /// Inserts a note into the demo score.
    #[tool]
    fn insert_note(
        &mut self,
        #[arg(doc = "MIDI pitch (0-127)")]
        #[flag(position)]
        pitch: u8,
        #[arg(doc = "Beat offset")]
        #[flag]
        beat: u32,
    ) -> Result<NoteAdded, ToolError> {
        if pitch > 127 {
            return Err(ToolError::refused(Str::from_static("pitch out of range")));
        }
        self.notes.push((pitch, beat));
        Ok(NoteAdded { count: u32::try_from(self.notes.len()).unwrap_or(u32::MAX), pitch, beat })
    }

    /// Clears all notes from the score.
    #[tool(name = "reset_score")]
    fn clear_all(&mut self) {
        self.notes.clear();
        self.cleared += 1;
    }

    /// Reports who called this tool.
    #[tool]
    fn whoami(&self, caller: Caller) -> Str {
        match caller {
            Caller::Owner => Str::from_static("owner"),
            Caller::Session { session } => text!("session:{session}"),
            Caller::Scoped { .. } => Str::from_static("scoped"),
        }
    }

    #[tool(spec, flagged)]
    fn add(&mut self, input: AddNumbers) -> AddSum {
        AddSum { sum: input.left + input.right }
    }

    #[tool(spec)]
    fn snap(&self, input: SnapFrame) -> ToolImage {
        ToolImage { png: vec![0x89, 0x50, 0x4E, 0x47], text: input.label }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.macro_test.async_config")]
struct AsyncDemoConfig;

#[derive(Debug, Plain)]
#[kind(name = "aether.tools.macro_test.async_actor")]
struct AsyncDemoActor;

#[actor(parent = Anywhere)]
impl AsyncDemoActor {
    fn begin(_: AsyncDemoConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.dispatch_tool(&call, turn)
    }
}

#[tools(host, async)]
impl AsyncDemoActor {
    #[tool(spec, flagged)]
    fn add_sync(&mut self, input: AddNumbers) -> AddSum {
        AddSum { sum: input.left + input.right }
    }

    #[tool(spec)]
    fn snap_async(&mut self, input: SnapFrame, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        Ok(Reply::Now(Called::image(turn, vec![1, 2, 3], input.label)))
    }
}

fn ask_tool(
    harness: &mut Harness<Bench>,
    worker: ProtocolRef<crate::Tooling>,
    name: &'static str,
    payload: Vec<u8>,
    caller: Caller,
) -> Result<Called, Unheard> {
    let input = harness.put(payload)?;
    let asked = harness.ask(worker, &Call { tool: Str::from_static(name), input, caller })?;
    let Answered::Yes(called) = harness.answer(asked)? else {
        panic!("expected Answered::Yes for tool `{name}`");
    };

    Ok(called)
}

fn read_blob<'a>(harness: &'a mut Harness<Bench>, blob: &aethereal_actor::Bytes) -> &'a [u8] {
    let Some(bytes) = harness.read(blob) else {
        panic!("expected reply blob to be readable");
    };

    bytes
}
#[test]
fn derive_tool_spec_populates_name_doc_and_types() {
    assert_eq!(AddNumbers::NAME, "add_numbers");
    assert_eq!(AddNumbers::DOC, "Adds two integers and returns their sum.");
    assert_eq!(SnapFrame::NAME, "snap");
    assert_eq!(SnapFrame::DOC, "Captures a synthetic image frame.");
    assert_eq!(<SnapFrame as ToolSpec>::Output::output(), Output::Image);
}

#[test]
fn tools_macro_generates_sheets_flags_and_dispatches_all_shapes() -> Result<(), Unheard> {
    let sheets = DemoActor::sheets();
    let names: Vec<&str> = sheets.iter().map(|sheet| sheet.name.as_str()).collect();
    assert_eq!(names, ["demo_insert_note", "reset_score", "demo_whoami", "add_numbers", "snap"]);

    let insert_sheet = &sheets[0];
    assert_eq!(insert_sheet.description.as_str(), "Inserts a note into the demo score.");
    assert_eq!(insert_sheet.flags.len(), 2);
    assert_eq!(insert_sheet.flags[0].doc.as_str(), "MIDI pitch (0-127)");
    assert!(CommandLine::of(insert_sheet).is_ok());

    assert_eq!(sheets[3].flags.len(), 2);
    assert!(CommandLine::of(&sheets[3]).is_ok());
    assert_eq!(sheets[4].output, Output::Image);

    let engine = Engine::new(NonZeroUsize::MIN, 1024, 0, 1 << 20, 0)
        .with_cycle::<()>()
        .add_root::<DemoActor>(&(), DemoConfig)?
        .ready();
    let mut harness = Harness::bare(engine)?;
    let worker = harness.root::<DemoActor>().protocol();

    #[derive(Plain)]
    struct InsertWire {
        pitch: u8,
        beat: u32,
    }

    let Ok(bytes) = to_bytes(&InsertWire { pitch: 60, beat: 4 }) else {
        panic!("encode InsertWire");
    };
    let reply = ask_tool(&mut harness, worker, "demo_insert_note", bytes, Caller::Owner)?;
    let Called::Output(out) = reply else {
        panic!("expected Output, got {reply:?}");
    };
    assert_eq!(
        NoteAdded::from_value_bytes(read_blob(&mut harness, &out)),
        Ok(NoteAdded { count: 1, pitch: 60, beat: 4 })
    );

    let Ok(bad) = to_bytes(&InsertWire { pitch: 200, beat: 0 }) else {
        panic!("encode bad InsertWire");
    };
    let reply = ask_tool(&mut harness, worker, "demo_insert_note", bad, Caller::Owner)?;
    assert_eq!(reply, Called::Refused(Str::from_static("pitch out of range")));

    let Ok(empty) = to_bytes(&Done {}) else {
        panic!("encode Done");
    };
    let reply = ask_tool(&mut harness, worker, "reset_score", empty.clone(), Caller::Owner)?;
    let Called::Output(out) = reply else {
        panic!("expected Output, got {reply:?}");
    };
    assert_eq!(Done::from_value_bytes(read_blob(&mut harness, &out)), Ok(Done {}));

    let reply = ask_tool(&mut harness, worker, "demo_whoami", empty.clone(), Caller::Session { session: 7 })?;
    let Called::Output(out) = reply else {
        panic!("expected Output, got {reply:?}");
    };
    assert_eq!(Str::from_value_bytes(read_blob(&mut harness, &out)), Ok(Str::from_static("session:7")));

    let Ok(add_in) = to_bytes(&AddNumbers { left: 19, right: 23 }) else {
        panic!("encode AddNumbers");
    };
    let reply = ask_tool(&mut harness, worker, "add_numbers", add_in, Caller::Owner)?;
    let Called::Output(out) = reply else {
        panic!("expected Output, got {reply:?}");
    };
    assert_eq!(AddSum::from_value_bytes(read_blob(&mut harness, &out)), Ok(AddSum { sum: 42 }));

    let Ok(snap_in) = to_bytes(&SnapFrame { label: Str::from_static("frame-1") }) else {
        panic!("encode SnapFrame");
    };
    let reply = ask_tool(&mut harness, worker, "snap", snap_in, Caller::Owner)?;
    let Called::Image { png, text } = reply else {
        panic!("expected Image, got {reply:?}");
    };
    assert_eq!(read_blob(&mut harness, &png), &[0x89, 0x50, 0x4E, 0x47]);
    assert_eq!(text.as_str(), "frame-1");

    let reply = ask_tool(&mut harness, worker, "does_not_exist", empty, Caller::Owner)?;
    assert_eq!(reply, Called::Refused(Str::from_static("unknown tool `does_not_exist`")));

    Ok(())
}

#[test]
fn tools_async_mode_mixes_sync_and_reply_handlers() -> Result<(), Unheard> {
    let engine = Engine::new(NonZeroUsize::MIN, 1024, 0, 1 << 20, 0)
        .with_cycle::<()>()
        .add_root::<AsyncDemoActor>(&(), AsyncDemoConfig)?
        .ready();
    let mut harness = Harness::bare(engine)?;
    let worker = harness.root::<AsyncDemoActor>().protocol();

    let Ok(add_in) = to_bytes(&AddNumbers { left: 2, right: 5 }) else {
        panic!("encode AddNumbers");
    };
    let reply = ask_tool(&mut harness, worker, "add_numbers", add_in, Caller::Owner)?;
    let Called::Output(out) = reply else {
        panic!("expected Output, got {reply:?}");
    };
    assert_eq!(AddSum::from_value_bytes(read_blob(&mut harness, &out)), Ok(AddSum { sum: 7 }));

    let Ok(snap_in) = to_bytes(&SnapFrame { label: Str::from_static("async-shot") }) else {
        panic!("encode SnapFrame");
    };
    let reply = ask_tool(&mut harness, worker, "snap", snap_in, Caller::Owner)?;
    let Called::Image { png, text } = reply else {
        panic!("expected Image, got {reply:?}");
    };
    assert_eq!(read_blob(&mut harness, &png), &[1, 2, 3]);
    assert_eq!(text.as_str(), "async-shot");

    Ok(())
}
