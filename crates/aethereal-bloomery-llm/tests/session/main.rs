//! LLM sessions end to end (ADR-0069, §6): the journal, the driver, and the reactors' root on one engine, the session's
//! view and reactor deployed, scripted providers answering turns, and tools over trees run as the programs they are;
//! and the Anthropic provider answering turns through the outbound HTTPS effect, its server played by the test.

mod agents;
mod anthropic;
mod errors;
mod harness;
mod limits;
mod programs;
mod replay;
mod tools;
mod turns;

use aethereal_bloomery_journal::{Batch, Blob, Cause, Ref};
use aethereal_bloomery_llm::{
    BuilderError, LlmTurnDispatched, LlmTurnInput, SessionAnswer, SessionBuilder, SessionId, SessionQuery,
    SessionState, SlotName, ToolName, TurnCompleted, UserPrompted, field,
};
use aethereal_bloomery_program::{Program, ProgramRef};
use aethereal_bloomery_tree::{Name, Node, Tree};
use aethereal_data::{Str, text};
use aethereal_substrate::harness::Unheard;
use harness::Engine;
use programs::{
    EditFile, EditFileInput, Edited, ListTree, ListTreeInput, ReadFile, ReadFileInput, providers_bundle, tools_bundle,
};
use std::collections::BTreeMap;

/// The session `text`.
fn session_id(text: &str) -> SessionId {
    let Ok(id) = SessionId::parse(text) else {
        panic!("{text:?} is a session's identifier");
    };
    id
}

/// The tool name `text`.
fn tool(text: &str) -> ToolName {
    let Ok(name) = ToolName::parse(text) else {
        panic!("{text:?} is a tool's name");
    };
    name
}

/// The slot every session threads its workspace through.
fn workspace_slot() -> SlotName {
    let Ok(name) = SlotName::parse("workspace") else {
        panic!("`workspace` is a slot's name");
    };
    name
}

/// A session's opening: a workspace, and the provider `P` and the tools offered over it.
struct Opening {
    files: Vec<(&'static str, &'static str)>,
    max_turns_per_prompt: u32,
}

impl Opening {
    /// A workspace of `files`, each a name and its text, and a session's other defaults.
    fn of(files: &[(&'static str, &'static str)]) -> Self {
        Self { files: files.to_vec(), max_turns_per_prompt: 8 }
    }

    /// It, allowing a prompt at most `max_turns_per_prompt` turns.
    const fn turns(mut self, max_turns_per_prompt: u32) -> Self {
        self.max_turns_per_prompt = max_turns_per_prompt;
        self
    }

    /// Stages its bundles and workspace into `batch`, and answers with the session `name` opened over them through the
    /// provider `P`, and its workspace.
    fn stage<P: Program>(&self, name: &str, batch: &mut Batch) -> (aethereal_bloomery_llm::SessionOpened, Ref<Tree>) {
        let staged = batch.stage(&tools_bundle().0).and_then(|tools| Ok((tools, batch.stage(&providers_bundle().0)?)));
        let Ok((tools, providers)) = staged else {
            panic!("the bundles stage");
        };
        let workspace = workspace(batch, &self.files);
        let mut builder = SessionBuilder::new(
            session_id(name),
            ProgramRef::of::<P>(providers),
            text!("mock-model"),
            text!("You keep a workspace of text files."),
        );
        builder.max_turns_per_prompt(self.max_turns_per_prompt);
        let Ok(()) = offer_tools(&mut builder, tools, workspace) else {
            panic!("the tools are offered");
        };

        (builder.build(), workspace)
    }
}

/// Offers the tree tools of `tools` in `builder`, each bound to the slot `workspace`, starting at `workspace`.
fn offer_tools<D>(builder: &mut SessionBuilder<D>, tools: Ref<Blob>, workspace: Ref<Tree>) -> Result<(), BuilderError> {
    let workspace = builder.slot(workspace_slot(), workspace)?;
    builder.offer::<ReadFile>(tool("read_file"), tools)?.bind_input(field!(ReadFileInput::workspace), &workspace)?;
    builder
        .offer::<EditFile>(tool("edit_file"), tools)?
        .bind_input(field!(EditFileInput::workspace), &workspace)?
        .bind_output(field!(Edited::workspace), &workspace)?;
    builder
        .offer::<ListTree>(tool("list_tree"), tools)?
        .description(text!("Lists the files of the workspace."))
        .bind_input(field!(ListTreeInput::workspace), &workspace)?;

    Ok(())
}

/// Stages a workspace of `files`, each a name and its text, into `batch`.
fn workspace(batch: &mut Batch, files: &[(&str, &str)]) -> Ref<Tree> {
    let mut entries = BTreeMap::new();
    for (name, text) in files {
        let Ok(name) = Name::parse(name) else {
            panic!("{name:?} is a file's name");
        };
        let Ok(blob) = batch.stage(&Blob(text.as_bytes().to_vec())) else {
            panic!("a file's text stages");
        };
        entries.insert(name, Node::File(blob));
    }
    let Ok(tree) = batch.stage(&Tree::new(entries)) else {
        panic!("a tree stages");
    };
    tree
}

/// Opens the session `name` as `opening` says, through the provider `P`, and answers with its workspace as it began.
fn open<P: Program>(engine: &mut Engine, name: &str, opening: &Opening) -> Result<Ref<Tree>, Unheard> {
    let mut batch = Batch::new();
    let (opened, workspace) = opening.stage::<P>(name, &mut batch);
    assert_eq!(batch.event(&opened, Cause::Seed), Ok(()));
    engine.commit(&batch)?;

    Ok(workspace)
}

/// The user's prompt `content` to the session `name`.
fn prompt(name: &str, content: &'static str) -> UserPrompted {
    UserPrompted { session: session_id(name), content: Str::from_static(content), attachments: Vec::new() }
}

/// The session `name`'s state, as the live view answers it.
fn state(engine: &mut Engine, name: &str) -> Result<SessionState, Unheard> {
    let SessionAnswer::Session(state) = engine.ask(&SessionQuery::BySession(session_id(name)))? else {
        panic!("the session {name} is open");
    };
    Ok(state)
}

/// The inputs the provider of the session `name` was asked for, in turn order.
fn turn_inputs(engine: &mut Engine, name: &str) -> Result<Vec<LlmTurnInput>, Unheard> {
    let dispatched = engine.events::<LlmTurnDispatched>()?;
    dispatched
        .into_iter()
        .filter(|(_, dispatched)| *dispatched.session == *name)
        .map(|(_, dispatched)| engine.artifact(dispatched.input))
        .collect()
}

/// The ends of the session `name`'s prompts.
fn completions(engine: &mut Engine, name: &str) -> Result<Vec<TurnCompleted>, Unheard> {
    Ok(engine
        .events::<TurnCompleted>()?
        .into_iter()
        .filter(|(_, completed)| *completed.session == *name)
        .map(|(_, completed)| completed)
        .collect())
}

/// The text of `path` in the tree `tree`, as the journal keeps it.
fn file_text(engine: &mut Engine, tree: Ref<Tree>, path: &str) -> Result<String, Unheard> {
    let tree = engine.artifact(tree)?;
    let Some(Node::File(blob)) = tree.get(path).cloned() else {
        panic!("the tree holds a file at {path}");
    };
    let Ok(text) = String::from_utf8(engine.artifact(blob)?.0) else {
        panic!("the file is text");
    };
    Ok(text)
}

/// The workspace `completed` ends with.
fn final_workspace(completed: &TurnCompleted) -> Ref<Tree> {
    let workspace = completed.slots.get(&workspace_slot()).and_then(|slot| slot.typed::<Tree>());
    let Some(workspace) = workspace else {
        panic!("the prompt ends with a workspace");
    };
    workspace
}
