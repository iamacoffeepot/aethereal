//! Tests for [`ToolRouter`]: sheet generation, typed dispatch, image outputs, refusal vs fault propagation, decode
//! budget enforcement, and duplicate-name replacement.

use super::*;
use crate::{Caller, Done, Output};
use aethereal_actor::{Answered, actor};
use aethereal_data::{Bound, Plain, Schema, SchemaNodes, Str, from_bytes, text, to_bytes};
use aethereal_substrate::Engine;
use aethereal_substrate::harness::{Bench, Harness, Unheard};
use std::num::NonZeroUsize;

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.router.add_note")]
struct AddNote {
    #[flag(position)]
    pitch: u8,
    #[flag]
    label: Str,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.router.note_added")]
struct NoteAdded {
    total: u32,
    pitch: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.router.render_preview")]
struct RenderPreview {
    tag: Str,
}

#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.router.trigger_fault")]
struct TriggerFault {}

impl ToolSpec for RenderPreview {
    const NAME: &'static str = "render_preview";
    const DOC: &'static str = "Renders a tiny preview PNG.";
    type Input = Self;
    type Output = ToolImage;
}

#[derive(Default, Plain)]
#[kind(name = "aether.test.router.stage_config")]
struct StageConfig;

#[derive(Bound)]
#[kind(name = "aether.test.router.stage")]
struct RouterStage {
    notes: Vec<(u8, Str)>,
}

impl RouterStage {
    fn router() -> ToolRouter<Self> {
        ToolRouter::<Self>::new()
            .tool::<AddNote, NoteAdded>(
                text!("add_note"),
                text!("Append a note when pitch is valid MIDI."),
                |stage, input, _| {
                    if input.pitch > 127 {
                        return Err(ToolError::refused(text!("pitch out of MIDI range")));
                    }
                    stage.notes.push((input.pitch, input.label));
                    let total = u32::try_from(stage.notes.len()).unwrap_or(u32::MAX);

                    Ok(NoteAdded { total, pitch: input.pitch })
                },
            )
            .tool_with_budget::<AddNote, NoteAdded>(
                text!("tight_note"),
                text!("Decodes with a tiny budget."),
                8,
                |_, input, _| Ok(NoteAdded { total: 1, pitch: input.pitch }),
            )
            .tool_spec::<RenderPreview>(|_, input, _| {
                Ok(ToolImage { png: vec![0x89, b'P', b'N', b'G'], text: input.tag })
            })
            .tool::<TriggerFault, Done>(text!("fault_now"), text!("Returns an engine fault."), |_, _, _| {
                Err(Fault::new(&TriggerFault {})?.into())
            })
    }
}

#[actor]
impl RouterStage {
    fn begin(_: StageConfig) -> Result<Self, Fault> {
        Ok(Self { notes: Vec::new() })
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Called, Fault> {
        Self::router().dispatch(self, &call, turn)
    }
}

fn build_harness() -> Result<Harness<Bench>, Unheard> {
    let engine = Engine::new(NonZeroUsize::MIN, 1024, 0, 1 << 20, 0)
        .with_cycle::<()>()
        .add_root::<RouterStage>(&(), StageConfig)?
        .ready();

    Harness::bare(engine)
}

fn call_tool(harness: &mut Harness<Bench>, name: &str, payload: Vec<u8>) -> Result<Answered<Called>, Unheard> {
    let actor = harness.root::<RouterStage>();
    let input = harness.put(payload)?;
    let asked = harness.ask(actor, &Call { tool: Str::copy_str(name), input, caller: Caller::Owner })?;

    harness.answer(asked)
}

#[test]
fn sheets_match_manual_tool_sheets_and_replace_duplicate_names() {
    // Catches schema or flag drift between ToolRouter and ToolSheet constructors, or duplicate sheet names that
    // Offered::Taken would reject.
    let router = ToolRouter::<RouterStage>::new()
        .tool::<AddNote, NoteAdded>(text!("alpha"), text!("old doc"), |_, _, _| Err(text!("old").into()))
        .tool_flagged::<AddNote, NoteAdded>(text!("beta"), text!("flagged doc"), |_, _, _| Err(text!("beta").into()))
        .tool::<AddNote, NoteAdded>(text!("alpha"), text!("new doc"), |_, _, _| Err(text!("new").into()))
        .tool_spec::<RenderPreview>(|_, _, _| Err(text!("img").into()));

    assert_eq!(router.len(), 3);
    assert!(!router.is_empty());
    assert!(router.contains("alpha"));
    assert!(router.contains("beta"));
    assert!(router.contains("render_preview"));
    assert!(!router.contains("missing"));

    let sheets = router.sheets();
    assert_eq!(
        sheets,
        vec![
            ToolSheet::json::<AddNote>(
                text!("alpha"),
                text!("new doc"),
                Output::Value(SchemaNodes::of(&NoteAdded::SHAPE)),
            ),
            ToolSheet::of::<AddNote>(
                text!("beta"),
                text!("flagged doc"),
                Output::Value(SchemaNodes::of(&NoteAdded::SHAPE)),
            ),
            ToolSheet::json_spec::<RenderPreview>(),
        ]
    );
}

#[test]
fn dispatch_handles_typed_values_images_refusals_bad_payloads_and_unknown_tools() -> Result<(), Unheard> {
    // Catches broken payload decoding, missing state mutation, mis-encoded Plain or ToolImage replies, or panics on
    // unknown tools, truncated inputs, budget overruns, and domain refusals.
    let mut harness = build_harness()?;

    let add_bytes = to_bytes(&AddNote { pitch: 60, label: text!("C4") }).expect("encode AddNote");
    let Answered::Yes(Called::Output(reply_blob)) = call_tool(&mut harness, "add_note", add_bytes)? else {
        panic!("expected Called::Output for valid add_note");
    };
    let reply_bytes = harness.read(&reply_blob).expect("reply blob present");
    let decoded: NoteAdded = from_bytes(reply_bytes, &mut Budget::new(1 << 16)).expect("decode NoteAdded");
    assert_eq!(decoded, NoteAdded { total: 1, pitch: 60 });

    let bad_pitch = to_bytes(&AddNote { pitch: 200, label: text!("invalid") }).expect("encode bad pitch");
    let Answered::Yes(Called::Refused(reason)) = call_tool(&mut harness, "add_note", bad_pitch)? else {
        panic!("expected Called::Refused for out-of-range pitch");
    };
    assert_eq!(reason, text!("pitch out of MIDI range"));

    let Answered::Yes(Called::Refused(unknown)) = call_tool(&mut harness, "does_not_exist", Vec::new())? else {
        panic!("expected Called::Refused for unknown tool");
    };
    assert!(unknown.as_str().contains("does_not_exist"), "unexpected message: {unknown}");

    let Answered::Yes(Called::Refused(malformed)) = call_tool(&mut harness, "add_note", vec![0xFF])? else {
        panic!("expected Called::Refused for malformed payload");
    };
    assert!(malformed.as_str().contains("add_note"), "unexpected message: {malformed}");

    let over_budget =
        to_bytes(&AddNote { pitch: 64, label: text!("a label longer than eight bytes") }).expect("encode over budget");
    let Answered::Yes(Called::Refused(budget_msg)) = call_tool(&mut harness, "tight_note", over_budget)? else {
        panic!("expected Called::Refused when decode budget is exceeded");
    };
    assert!(budget_msg.as_str().contains("tight_note"), "unexpected message: {budget_msg}");

    let preview_bytes = to_bytes(&RenderPreview { tag: text!("frame-1") }).expect("encode RenderPreview");
    let preview = call_tool(&mut harness, "render_preview", preview_bytes)?;
    let Answered::Yes(Called::Image { png, text: caption }) = preview else {
        panic!("expected Called::Image for ToolImage output");
    };
    assert_eq!(harness.read(&png).expect("png blob present"), &[0x89, b'P', b'N', b'G']);
    assert_eq!(caption, text!("frame-1"));

    Ok(())
}

#[test]
fn dispatch_propagates_fault_instead_of_swallowing_it_as_refusal() -> Result<(), Unheard> {
    // Catches ToolError::Fault being mistakenly turned into Called::Refused rather than faulting the actor turn.
    let mut harness = build_harness()?;
    let bytes = to_bytes(&TriggerFault {}).expect("encode TriggerFault");
    let answered = call_tool(&mut harness, "fault_now", bytes)?;
    assert!(matches!(answered, Answered::No(_)), "expected actor fault to leave call unanswered, got {answered:?}");

    Ok(())
}
