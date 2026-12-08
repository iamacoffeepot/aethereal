//! The programs the sessions run: tools over trees, which know nothing of models, and providers that answer each turn
//! from the turn's input alone, as written here, in place of a model.

use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_llm::provider::anthropic::AnthropicMessages;
use aethereal_bloomery_llm::{
    ContentBlock, LlmTurnInput, LlmTurnResult, Message, Role, StopReason, TokenUsage, ToolName,
};
use aethereal_bloomery_program::{
    ClockNow, Declared, Env, FaultError, Program, ProgramMode, ProgramName, Pure, SECTION_NAME, Sampled, section,
};
use aethereal_bloomery_tree::{MemoryStore, Name, Node, Tree, TreePath, TreeRead, TreeWrite, write};
use aethereal_data::{Budget, Json, Plain, Str, text};

use crate::harness::module;
use std::fmt::Display;

/// A file's text, read from a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.llm.read_file_input")]
pub struct ReadFileInput {
    pub workspace: Ref<Tree>,
    pub path: Str,
}

/// The text of a file.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.llm.file_text")]
pub struct FileText {
    pub path: Str,
    pub text: Str,
}

/// A file of a workspace, written whole.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.llm.edit_file_input")]
pub struct EditFileInput {
    pub workspace: Ref<Tree>,
    pub path: Str,
    pub text: Str,
}

/// The workspace with a file written, and how many bytes were.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.llm.edited")]
pub struct Edited {
    pub workspace: Ref<Tree>,
    pub bytes: u64,
}

/// A workspace's root, listed.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.llm.list_tree_input")]
pub struct ListTreeInput {
    pub workspace: Ref<Tree>,
}

/// The names in a workspace's root.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "test.llm.listing")]
pub struct Listing {
    pub names: Vec<Str>,
}

/// A failure of a tool, told as `detail`.
fn failed(detail: impl Display) -> FaultError {
    FaultError::new(text!("{detail}"))
}

/// The path `text`.
fn path(text: &str) -> Result<TreePath, FaultError> {
    TreePath::parse(text).map_err(failed)
}

/// The directories from `root` down to the one holding the entry at `path`, read through `env`: as far as they go,
/// when one is missing or no directory.
async fn spine<M: ProgramMode>(env: &mut Env<M>, root: Ref<Tree>, path: &TreePath) -> Result<Vec<Tree>, FaultError> {
    let names: Vec<Name> = path.names().collect();
    let mut trees = vec![env.read(root).await?];
    for name in names.iter().take(names.len().saturating_sub(1)) {
        let Some(Node::Directory(next)) = trees.last().and_then(|tree| tree.get(name.as_str())).cloned() else {
            break;
        };
        trees.push(env.read(next).await?);
    }

    Ok(trees)
}

/// Reads a file of a workspace as text.
#[derive(Default)]
pub struct ReadFile;

impl Program for ReadFile {
    const NAME: ProgramName = ProgramName::new("read-file");
    const DOC: &'static str = "Reads a file of the workspace as text.";

    type Mode = Pure;
    type Input = ReadFileInput;
    type Result = FileText;

    async fn run(&self, input: &ReadFileInput, env: &mut Env) -> Result<FileText, FaultError> {
        let at = path(&input.path)?;
        let trees = spine(env, input.workspace, &at).await?;
        let name = at.file_name();
        let node = trees.last().and_then(|tree| tree.get(name.as_str())).cloned();
        let Some(Node::File(blob)) = node else {
            return Err(failed(format_args!("no file at {}", input.path)));
        };
        let text = String::from_utf8(env.read(blob).await?.0).map_err(failed)?;

        Ok(FileText { path: input.path.clone(), text: Str::from_owned(text) })
    }
}

/// Writes a file of a workspace whole, making the workspace it is in.
#[derive(Default)]
pub struct EditFile;

impl Program for EditFile {
    const NAME: ProgramName = ProgramName::new("edit-file");
    const DOC: &'static str = "Writes a file of the workspace whole.";

    type Mode = Pure;
    type Input = EditFileInput;
    type Result = Edited;

    async fn run(&self, input: &EditFileInput, env: &mut Env) -> Result<Edited, FaultError> {
        let at = path(&input.path)?;
        let mut store = MemoryStore::new();
        for tree in spine(env, input.workspace, &at).await? {
            store.write_tree(&tree).map_err(failed)?;
        }
        let blob = env.stage(&Blob(input.text.as_bytes().to_vec()))?;
        let root = write(&mut store, input.workspace, &at, Node::File(blob)).map_err(failed)?;

        // The directories the write made new, from the root down, staged for the result to cite.
        let mut tree = store.read_tree(root).map_err(failed)?;
        env.stage(&tree)?;
        let names: Vec<Name> = at.names().collect();
        for name in names.iter().take(names.len().saturating_sub(1)) {
            let Some(Node::Directory(next)) = tree.get(name.as_str()).cloned() else {
                break;
            };
            tree = store.read_tree(next).map_err(failed)?;
            env.stage(&tree)?;
        }
        let bytes = u64::try_from(input.text.len()).unwrap_or(u64::MAX);

        Ok(Edited { workspace: root, bytes })
    }
}

/// Lists the names in a workspace's root.
#[derive(Default)]
pub struct ListTree;

impl Program for ListTree {
    const NAME: ProgramName = ProgramName::new("list-tree");
    const DOC: &'static str = "Lists the names in the workspace's root.";

    type Mode = Pure;
    type Input = ListTreeInput;
    type Result = Listing;

    async fn run(&self, input: &ListTreeInput, env: &mut Env) -> Result<Listing, FaultError> {
        let tree = env.read(input.workspace).await?;

        Ok(Listing { names: tree.entries.keys().map(|name| Str::copy_str(name.as_str())).collect() })
    }
}

/// The tokens a provider reports for a turn of `input`: a fixed prompt tail and output, and a cached prefix that grows
/// with the prompt, as a prompt whose earlier messages never change is cached.
pub fn usage_of(input: &LlmTurnInput) -> TokenUsage {
    let earlier = u64::try_from(input.messages.len()).unwrap_or(u64::MAX).saturating_sub(1);

    TokenUsage {
        uncached_input_tokens: 100,
        cache_read_input_tokens: 300 * earlier,
        cache_creation_input_tokens: 50,
        output_tokens: 20,
        thinking_tokens: 0,
    }
}

/// The model's message of `content`, stopped for `stop_reason`, with the usage of `input`.
fn answered(input: &LlmTurnInput, content: Vec<ContentBlock>, stop_reason: StopReason) -> LlmTurnResult {
    let assistant_message = Message { role: Role::Assistant, content };

    LlmTurnResult::Completed { assistant_message, stop_reason, usage: Some(usage_of(input)) }
}

/// The text `text`, as a block.
fn text(text: Str) -> ContentBlock {
    ContentBlock::Text(text)
}

/// A call `id` of the tool `name` on the JSON arguments `arguments`.
pub fn call(id: Str, name: &str, arguments: &str) -> Result<ContentBlock, FaultError> {
    let name = ToolName::parse(name).map_err(failed)?;
    let input = Json::parse(String::from(arguments), &mut Budget::new(1 << 12)).map_err(failed)?;

    Ok(ContentBlock::ToolUse { id, name, input })
}

/// The results of the tools the last message of `input` answers, in its order: each one's text and whether it failed.
pub fn results(input: &LlmTurnInput) -> Vec<(String, bool)> {
    let Some(last) = input.messages.last() else {
        return Vec::new();
    };

    last.content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::ToolResult { content, is_error, .. } => Some((String::from(content.as_str()), *is_error)),
            _ => None,
        })
        .collect()
}

/// How many turns the model has answered in `input`.
fn answered_turns(input: &LlmTurnInput) -> usize {
    input.messages.iter().filter(|message| message.role == Role::Assistant).count()
}

/// The texts of the results the last message of `input` answers, joined by `|`.
fn joined(input: &LlmTurnInput) -> Str {
    Str::from_owned(results(input).into_iter().map(|(content, _)| content).collect::<Vec<_>>().join("|"))
}

/// Reads `c.txt`, then `a.txt`, `b.txt`, and `c.txt` together, then answers with what it read.
#[derive(Default)]
pub struct FanOut;

impl Program for FanOut {
    const NAME: ProgramName = ProgramName::new("fan-out");

    type Mode = Pure;
    type Input = LlmTurnInput;
    type Result = LlmTurnResult;

    async fn run(&self, input: &LlmTurnInput, _: &mut Env) -> Result<LlmTurnResult, FaultError> {
        let answer = match answered_turns(input) {
            0 => answered(input, vec![call(text!("read_c"), "read_file", r#"{"path":"c.txt"}"#)?], StopReason::ToolUse),
            1 => {
                let reads = vec![
                    text(text!("Reading three files.")),
                    call(text!("read_a"), "read_file", r#"{"path":"a.txt"}"#)?,
                    call(text!("read_b"), "read_file", r#"{"path":"b.txt"}"#)?,
                    call(text!("read_c_again"), "read_file", r#"{"path":"c.txt"}"#)?,
                ];
                answered(input, reads, StopReason::ToolUse)
            }
            _ => answered(input, vec![text(joined(input))], StopReason::EndTurn),
        };

        Ok(answer)
    }
}

/// Reads `notes.txt`, rewrites it, and reads it again, all in one turn, then answers with what it read.
#[derive(Default)]
pub struct Editor;

impl Program for Editor {
    const NAME: ProgramName = ProgramName::new("editor");

    type Mode = Pure;
    type Input = LlmTurnInput;
    type Result = LlmTurnResult;

    async fn run(&self, input: &LlmTurnInput, _: &mut Env) -> Result<LlmTurnResult, FaultError> {
        if answered_turns(input) > 0 {
            return Ok(answered(input, vec![text(joined(input))], StopReason::EndTurn));
        }

        let calls = vec![
            call(text!("before"), "read_file", r#"{"path":"notes.txt"}"#)?,
            call(text!("rewrite"), "edit_file", r#"{"path":"notes.txt","text":"rewritten"}"#)?,
            call(text!("after"), "read_file", r#"{"path":"notes.txt"}"#)?,
        ];
        Ok(answered(input, calls, StopReason::ToolUse))
    }
}

/// Writes each prompt's text to a file of its own, `note-<n>.txt` for the `n`th prompt, then answers with how many
/// messages its prompt held.
#[derive(Default)]
pub struct Scribe;

impl Program for Scribe {
    const NAME: ProgramName = ProgramName::new("scribe");

    type Mode = Pure;
    type Input = LlmTurnInput;
    type Result = LlmTurnResult;

    async fn run(&self, input: &LlmTurnInput, _: &mut Env) -> Result<LlmTurnResult, FaultError> {
        let prompts: Vec<&Str> = input
            .messages
            .iter()
            .filter(|message| message.role == Role::User)
            .filter_map(|message| {
                message.content.iter().find_map(|block| match block {
                    ContentBlock::Text(text) => Some(text),
                    _ => None,
                })
            })
            .collect();
        let is_prompt = input.messages.last().is_some_and(|last| results(input).is_empty() && last.role == Role::User);
        let Some(prompt) = prompts.last().filter(|_| is_prompt) else {
            let told = text!("{} messages", input.messages.len());
            return Ok(answered(input, vec![text(told)], StopReason::EndTurn));
        };

        let arguments = format!(r#"{{"path":"note-{}.txt","text":"{}"}}"#, prompts.len(), prompt.as_str());
        let id = text!("write-{}", prompts.len());
        Ok(answered(input, vec![call(id, "edit_file", &arguments)?], StopReason::ToolUse))
    }
}

/// Calls a tool the session does not offer, a tool with arguments it does not take, and a tool on a file that is not
/// there; told all three failed, reads `a.txt` as it should; then answers with what it read.
#[derive(Default)]
pub struct Clumsy;

impl Program for Clumsy {
    const NAME: ProgramName = ProgramName::new("clumsy");

    type Mode = Pure;
    type Input = LlmTurnInput;
    type Result = LlmTurnResult;

    async fn run(&self, input: &LlmTurnInput, _: &mut Env) -> Result<LlmTurnResult, FaultError> {
        let answer = match answered_turns(input) {
            0 => {
                let calls = vec![
                    call(text!("unknown"), "frobnicate", "{}")?,
                    call(text!("malformed"), "read_file", r#"{"path":7}"#)?,
                    call(text!("missing"), "read_file", r#"{"path":"missing.txt"}"#)?,
                ];
                answered(input, calls, StopReason::ToolUse)
            }
            1 if results(input).iter().all(|(_, is_error)| *is_error) => {
                answered(input, vec![call(text!("fixed"), "read_file", r#"{"path":"a.txt"}"#)?], StopReason::ToolUse)
            }
            _ => answered(input, vec![text(joined(input))], StopReason::EndTurn),
        };

        Ok(answer)
    }
}

/// The wall time, in milliseconds, from which [`Throttled`] answers.
pub const OPEN_AT_MILLIS: u64 = 1_700_000_005_000;

/// Refuses for now until [`OPEN_AT_MILLIS`], as a rate-limited provider does, then answers: sampled, as every real
/// provider is, so a retry runs again rather than reusing the refusal.
#[derive(Default)]
pub struct Throttled;

impl Program for Throttled {
    const NAME: ProgramName = ProgramName::new("throttled");

    type Mode = Sampled<(ClockNow,)>;
    type Input = LlmTurnInput;
    type Result = LlmTurnResult;

    async fn run(&self, input: &LlmTurnInput, env: &mut Env<Self::Mode>) -> Result<LlmTurnResult, FaultError> {
        let now = env.now().await?;
        if now < OPEN_AT_MILLIS {
            let detail = text!("too many requests");
            return Ok(LlmTurnResult::RateLimited { retry_after_millis: Some(OPEN_AT_MILLIS - now), detail });
        }

        Ok(answered(input, vec![text(text!("made it"))], StopReason::EndTurn))
    }
}

/// Lists the workspace every turn, never answering.
#[derive(Default)]
pub struct Looper;

impl Program for Looper {
    const NAME: ProgramName = ProgramName::new("looper");

    type Mode = Pure;
    type Input = LlmTurnInput;
    type Result = LlmTurnResult;

    async fn run(&self, input: &LlmTurnInput, _: &mut Env) -> Result<LlmTurnResult, FaultError> {
        let id = text!("list-{}", answered_turns(input));
        Ok(answered(input, vec![call(id, "list_tree", "{}")?], StopReason::ToolUse))
    }
}

/// The tools' programs.
const TOOLS: &[&Declared] = &[&Declared::of::<ReadFile>(), &Declared::of::<EditFile>(), &Declared::of::<ListTree>()];

/// The providers' programs.
const PROVIDERS: &[&Declared] = &[
    &Declared::of::<FanOut>(),
    &Declared::of::<Editor>(),
    &Declared::of::<Scribe>(),
    &Declared::of::<Clumsy>(),
    &Declared::of::<Throttled>(),
    &Declared::of::<Looper>(),
];

/// The Anthropic provider's program.
const ANTHROPIC: &[&Declared] = &[&Declared::of::<AnthropicMessages>()];

/// The tools' bundle, and its programs.
pub fn tools_bundle() -> (Blob, &'static [&'static Declared]) {
    const ROOM: usize = section::room(TOOLS);
    const LEN: usize = section::len::<ROOM>(TOOLS);
    static SECTION: [u8; LEN] = section::bytes::<LEN, ROOM>(TOOLS);
    (Blob(module(SECTION_NAME, &SECTION)), TOOLS)
}

/// The providers' bundle, and its programs.
pub fn providers_bundle() -> (Blob, &'static [&'static Declared]) {
    const ROOM: usize = section::room(PROVIDERS);
    const LEN: usize = section::len::<ROOM>(PROVIDERS);
    static SECTION: [u8; LEN] = section::bytes::<LEN, ROOM>(PROVIDERS);
    (Blob(module(SECTION_NAME, &SECTION)), PROVIDERS)
}

/// The Anthropic provider's bundle, and its program.
pub fn anthropic_bundle() -> (Blob, &'static [&'static Declared]) {
    const ROOM: usize = section::room(ANTHROPIC);
    const LEN: usize = section::len::<ROOM>(ANTHROPIC);
    static SECTION: [u8; LEN] = section::bytes::<LEN, ROOM>(ANTHROPIC);
    (Blob(module(SECTION_NAME, &SECTION)), ANTHROPIC)
}
