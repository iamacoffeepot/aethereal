//! Sessions an external agent drives: folded by the session's view from the events the agent's host records, as a
//! provider-driven session's are, and left alone by the session's reactor, which runs the provider-driven sessions
//! beside them.

use crate::harness::{Engine, replayed};
use crate::programs::{Scribe, tools_bundle};
use crate::{
    Opening, completions, offer_tools, open, prompt, session_id, state, tool, turn_inputs, workspace, workspace_slot,
};
use aethereal_bloomery_journal::{Batch, Cause, Ref, Seq};
use aethereal_bloomery_llm::{
    AgentProfileName, ContentBlock, Message, Role, SessionBuilder, SessionCancelled, SessionFaulted, SessionQuery,
    SessionStatus, SlotDecl, ToolCallInput, ToolCallSettled, TurnCompleted, TurnStopReason, UserPrompted,
};
use aethereal_bloomery_tree::Tree;
use aethereal_data::{Str, text};
use aethereal_substrate::harness::Unheard;
use std::collections::BTreeMap;

/// Opens the session `name`, driven by the external agent `claude`, over a workspace of `files` with the tree tools
/// offered over it; answers with the workspace as it began.
fn open_agent(engine: &mut Engine, name: &str, files: &[(&str, &str)]) -> Result<Ref<Tree>, Unheard> {
    let mut batch = Batch::new();
    let Ok(tools) = batch.stage(&tools_bundle().0) else {
        panic!("the tools' bundle stages");
    };
    let workspace = workspace(&mut batch, files);
    let Ok(agent) = AgentProfileName::parse("claude") else {
        panic!("`claude` is an agent profile's name");
    };
    let mut builder = SessionBuilder::acp(session_id(name), agent, text!("You keep a workspace of text files."));
    builder.model(text!("opus"));
    let Ok(()) = offer_tools(&mut builder, tools, workspace) else {
        panic!("the tools are offered");
    };
    assert_eq!(batch.event(&builder.build(), Cause::Seed), Ok(()));
    engine.commit(&batch)?;

    Ok(workspace)
}

/// The entry of the last prompt the session `name` was sent.
fn last_prompt(engine: &mut Engine, name: &str) -> Result<Seq, Unheard> {
    let prompts = engine.events::<UserPrompted>()?;
    let Some((entry, _)) = prompts.iter().rev().find(|(_, prompted)| *prompted.session == *name) else {
        panic!("the session {name} was prompted");
    };
    Ok(entry.seq)
}

/// Records that the agent driving the session `name` called `edit_file` as `call`, and that its workspace became a
/// workspace of `files`; answers with that workspace.
fn edited(engine: &mut Engine, name: &str, call: &'static str, files: &[(&str, &str)]) -> Result<Ref<Tree>, Unheard> {
    let mut batch = Batch::new();
    let edited = workspace(&mut batch, files);
    let settled = ToolCallSettled {
        session: session_id(name),
        tool_use_id: Str::from_static(call),
        tool_name: tool("edit_file"),
        input: ToolCallInput::Omitted,
        content: text!("ok"),
        attachments: Vec::new(),
        is_error: false,
        slot_updates: BTreeMap::from([(workspace_slot(), edited.erase())]),
    };
    assert_eq!(batch.event(&settled, Cause::Seed), Ok(()));
    engine.commit(&batch)?;

    Ok(edited)
}

/// The end of the agent's prompt to the session `name`, its last text `text`, its workspace `workspace`.
fn completed(name: &str, text: &'static str, workspace: Ref<Tree>) -> TurnCompleted {
    TurnCompleted {
        session: session_id(name),
        stop_reason: TurnStopReason::EndTurn,
        assistant_text: Str::from_static(text),
        slots: BTreeMap::from([(workspace_slot(), workspace.erase())]),
    }
}

/// A message of `role` holding `content` alone.
fn said(role: Role, content: ContentBlock) -> Message {
    Message { role, content: vec![content] }
}

#[test]
fn an_agent_driven_session_folds_its_prompts_tool_calls_and_ends() -> Result<(), Unheard> {
    // Catches an external agent's prompt sent to the provider loop or left idle; a second prompt taken while the agent
    // runs, where a provider-driven session refuses it; a tool call whose slot updates are lost, or which leaves no
    // call and result in the transcript a later driver is handed; an end that keeps the session busy, drops the agent's
    // text, or counts no turn; a fault that reopens a cancelled session; and a view rebuilt from the log that differs
    // from the live one.
    let mut engine = Engine::new()?;
    let began = open_agent(&mut engine, "agent", &[("a.txt", "alpha")])?;
    let opened = state(&mut engine, "agent")?;
    assert_eq!(opened.status(), SessionStatus::Idle);
    assert_eq!(opened.slots().get(&workspace_slot()), Some(&SlotDecl::Filled(began.erase())));

    engine.seed(&[prompt("agent", "Edit a.txt.")])?;
    let trigger = last_prompt(&mut engine, "agent")?;
    assert_eq!(state(&mut engine, "agent")?.status(), SessionStatus::RunningExternal { trigger });
    engine.seed(&[prompt("agent", "Are you done?")])?;
    let busy = state(&mut engine, "agent")?;
    assert_eq!(busy.status(), SessionStatus::RunningExternal { trigger }, "a prompt while the agent runs is not taken");
    assert_eq!(busy.messages(), [said(Role::User, ContentBlock::Text(text!("Edit a.txt.")))]);

    let workspace = edited(&mut engine, "agent", "call-1", &[("a.txt", "beta")])?;
    let running = state(&mut engine, "agent")?;
    assert_eq!(running.status(), SessionStatus::RunningExternal { trigger });
    assert_eq!(running.slots().get(&workspace_slot()), Some(&SlotDecl::Filled(workspace.erase())));
    let [_, call, result] = running.messages().try_into().unwrap_or_else(|messages| {
        panic!("the call and its result follow the prompt: {messages:?}");
    });
    let Message { role: Role::Assistant, content } = call else {
        panic!("the agent makes the call: {call:?}");
    };
    let [ContentBlock::ToolUse { id, name, input }] = content.as_slice() else {
        panic!("the call is one tool use: {content:?}");
    };
    assert_eq!((id.as_str(), name.as_str(), input.as_str()), ("call-1", "edit_file", "{}"));
    let answer = ContentBlock::ToolResult {
        tool_use_id: text!("call-1"),
        content: text!("ok"),
        attachments: Vec::new(),
        is_error: false,
    };
    assert_eq!(result, said(Role::User, answer));

    engine.seed(&[completed("agent", "Done.", workspace)])?;
    let idle = state(&mut engine, "agent")?;
    assert_eq!(idle.status(), SessionStatus::Idle);
    assert_eq!(idle.messages().last(), Some(&said(Role::Assistant, ContentBlock::Text(text!("Done.")))));
    assert_eq!(idle.messages().len(), 4);
    assert_eq!(idle.last_text().as_str(), "Done.");
    assert_eq!(idle.filled_slots(), BTreeMap::from([(workspace_slot(), workspace.erase())]));
    let metrics = idle.metrics();
    assert_eq!((metrics.turns_completed, metrics.last_turn_usage, metrics.cache_hit_ratio_millis), (1, None, None));

    engine.seed(&[prompt("agent", "Now b.txt.")])?;
    let second = last_prompt(&mut engine, "agent")?;
    let again = state(&mut engine, "agent")?;
    assert_eq!(again.status(), SessionStatus::RunningExternal { trigger: second });
    assert_eq!(again.messages().len(), 5, "the second prompt continues the transcript");

    engine.seed(&[SessionCancelled { session: session_id("agent"), reason: text!("enough") }])?;
    engine.seed(&[SessionFaulted { session: session_id("agent"), detail: text!("late") }])?;
    engine.seed(&[prompt("agent", "Hello?")])?;
    let cancelled = state(&mut engine, "agent")?;
    assert_eq!(cancelled.status(), SessionStatus::Cancelled { reason: text!("enough") });
    assert_eq!(cancelled.messages().len(), 5);

    let query = SessionQuery::BySession(session_id("agent"));
    assert_eq!(replayed(&engine.log()?, &query), engine.ask_bytes(&query)?);
    assert!(turn_inputs(&mut engine, "agent")?.is_empty(), "no provider is asked for an agent's turn");

    Ok(())
}

#[test]
fn the_reactor_runs_provider_sessions_beside_agent_sessions_it_leaves_alone() -> Result<(), Unheard> {
    // Catches a reactor that asks a provider for an agent-driven session's turn or faults it for having none, one
    // that stops driving provider sessions once an agent-driven one shares the journal, and a fault of one session
    // that reaches the other.
    let mut engine = Engine::new()?;
    open::<Scribe>(&mut engine, "scribe", &Opening::of(&[]))?;
    open_agent(&mut engine, "agent", &[("a.txt", "alpha")])?;
    engine.seed(&[prompt("agent", "Edit a.txt."), prompt("scribe", "first")])?;

    let trigger = last_prompt(&mut engine, "agent")?;
    assert_eq!(state(&mut engine, "agent")?.status(), SessionStatus::RunningExternal { trigger });
    assert!(turn_inputs(&mut engine, "agent")?.is_empty());
    assert!(completions(&mut engine, "agent")?.is_empty());
    assert_eq!(state(&mut engine, "scribe")?.status(), SessionStatus::Idle);
    let [first] = completions(&mut engine, "scribe")?.try_into().unwrap_or_else(|completed| {
        panic!("the provider session's prompt ends once: {completed:?}");
    });
    assert_eq!(first.assistant_text.as_str(), "3 messages");

    engine.seed(&[SessionFaulted { session: session_id("agent"), detail: text!("the agent exited") }])?;
    engine.seed(&[prompt("scribe", "second")])?;
    assert_eq!(state(&mut engine, "agent")?.status(), SessionStatus::Faulted { detail: text!("the agent exited") });
    assert_eq!(completions(&mut engine, "scribe")?.len(), 2, "the provider session goes on");
    assert_eq!(state(&mut engine, "scribe")?.status(), SessionStatus::Idle);
    assert!(engine.events::<SessionFaulted>()?.iter().all(|(_, faulted)| *faulted.session == *"agent"));

    Ok(())
}

#[test]
fn acp_session_bound_and_recorded_tool_input_survive_session_view_fold() -> Result<(), Unheard> {
    use aethereal_bloomery_llm::{AcpSessionBound, ExternalSessionId, MAX_TOOL_INPUT_BYTES, ModeId, ModelId};
    use aethereal_data::{Budget, Json};

    assert!(ExternalSessionId::parse("ext-session-42").is_ok());
    assert!(ExternalSessionId::parse("bad id").is_err());
    assert!(ModelId::parse("gemini-3.1-pro").is_ok());
    assert!(ModeId::parse("default").is_ok());

    let raw_input = r#"{"path":"crates/aethereal-chassis-bloomery/guests/desk/src/view.rs"}"#;
    let parsed_json = Json::parse(raw_input, &mut Budget::for_json(raw_input)).expect("valid json");
    let recorded = ToolCallInput::from_json(&parsed_json);
    assert_eq!(recorded, ToolCallInput::Recorded(parsed_json.clone()));

    let big_payload = format!("{{\"text\":\"{}\"}}", "x".repeat(MAX_TOOL_INPUT_BYTES + 64));
    let big_json = Json::parse(&big_payload, &mut Budget::for_json(&big_payload)).expect("valid big json");
    let truncated = ToolCallInput::from_json(&big_json);
    let ToolCallInput::Truncated { preview, total_bytes } = truncated else {
        panic!("expected Truncated for oversized JSON input");
    };
    assert!(preview.len() <= MAX_TOOL_INPUT_BYTES);
    assert_eq!(usize::try_from(total_bytes).unwrap_or(0), big_payload.len());

    let mut engine = Engine::new()?;
    let _ = open_agent(&mut engine, "acp-bound-test", &[("a.txt", "hello")])?;
    let ext = ExternalSessionId::parse("provider-uuid-99").expect("external id");

    let mut bind_batch = Batch::new();
    assert_eq!(
        bind_batch.event(
            &AcpSessionBound { session: session_id("acp-bound-test"), external_session_id: ext.clone() },
            Cause::Seed
        ),
        Ok(())
    );
    engine.commit(&bind_batch)?;

    engine.seed(&[prompt("acp-bound-test", "read file")])?;
    let mut call_batch = Batch::new();
    assert_eq!(
        call_batch.event(
            &ToolCallSettled {
                session: session_id("acp-bound-test"),
                tool_use_id: text!("acp_3_0"),
                tool_name: tool("read_file"),
                input: recorded,
                content: Str::from_static("1 | fn main() {}"),
                attachments: Vec::new(),
                is_error: false,
                slot_updates: BTreeMap::new(),
            },
            Cause::Seed,
        ),
        Ok(())
    );
    engine.commit(&call_batch)?;

    let folded = state(&mut engine, "acp-bound-test")?;
    assert_eq!(folded.external_session_id(), Some(&ext));
    let has_recorded_input = folded.messages().iter().any(|message| {
        message
            .content
            .iter()
            .any(|block| matches!(block, ContentBlock::ToolUse { input, .. } if input.as_str() == raw_input))
    });
    assert!(has_recorded_input, "replayed ToolUse block must preserve recorded JSON input");
    Ok(())
}
