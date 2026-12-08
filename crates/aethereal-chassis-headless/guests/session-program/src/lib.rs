//! A bundle of programs the headless chassis's session tests run: the tree tools a session offers over its workspace,
//! and [`Scripted`], a provider that answers each turn as written here, in place of a model, so a session a program
//! drives makes the same calls an external agent does (ADR-0068, ADR-0069).

#![no_std]

extern crate alloc;

use aethereal_bloomery_llm::{ContentBlock, LlmTurnInput, LlmTurnResult, Message, Role, StopReason, ToolName};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Pure};
use aethereal_data::{Budget, Json, Str, text};
use alloc::vec;

/// The file every scripted prompt reads, then writes.
pub const FILE: &str = "notes.txt";

/// The arguments of the scripted read: the file, by its path.
pub const READ_ARGUMENTS: &str = r#"{"path":"notes.txt"}"#;

/// The arguments of the scripted write: the file, written whole.
pub const EDIT_ARGUMENTS: &str = r#"{"edit":{"Write":{"content":"rewritten"}},"path":"notes.txt"}"#;

/// What the file holds once the scripted write is made.
pub const REWRITTEN: &str = "rewritten";

/// What the scripted model says once its calls are answered.
pub const DONE: &str = "done";

/// Reads [`FILE`], then writes it, a call to each turn, then says [`DONE`].
#[derive(Default)]
pub struct Scripted;

impl Program for Scripted {
    const NAME: ProgramName = ProgramName::new("scripted");
    const DOC: &'static str = "Reads a file, writes it, and says it is done, a call to each turn.";

    type Mode = Pure;
    type Input = LlmTurnInput;
    type Result = LlmTurnResult;

    async fn run(&self, input: &LlmTurnInput, _: &mut Env) -> Result<LlmTurnResult, FaultError> {
        let answered = input.messages.iter().filter(|message| message.role == Role::Assistant).count();
        let (content, stop_reason) = match answered {
            0 => (vec![call(text!("read"), "read_file", READ_ARGUMENTS)?], StopReason::ToolUse),
            1 => (vec![call(text!("edit"), "edit_file", EDIT_ARGUMENTS)?], StopReason::ToolUse),
            _ => (vec![ContentBlock::Text(Str::from_static(DONE))], StopReason::EndTurn),
        };
        let assistant_message = Message { role: Role::Assistant, content };

        Ok(LlmTurnResult::Completed { assistant_message, stop_reason, usage: None })
    }
}

/// A call `id` of the tool `name` on the JSON arguments `arguments`.
fn call(id: Str, name: &'static str, arguments: &'static str) -> Result<ContentBlock, FaultError> {
    let name = ToolName::parse(name).map_err(|error| FaultError::new(text!("{error:?}")))?;
    let arguments =
        Json::parse(arguments, &mut Budget::new(1 << 12)).map_err(|error| FaultError::new(text!("{error:?}")))?;

    Ok(ContentBlock::ToolUse { id, name, input: arguments })
}

#[cfg(feature = "bundle")]
aethereal_bloomery_program::bundle!(
    aethereal_bloomery_tree::programs::ReadFile,
    aethereal_bloomery_tree::programs::EditFile,
    Scripted
);
