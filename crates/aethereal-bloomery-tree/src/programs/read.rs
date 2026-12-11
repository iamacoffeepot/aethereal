//! `ReadFile`: a bounded, line-numbered slice of a file of a tree, as text.

use super::fetched::Fetched;
use super::lines::format_numbered_slice;
use super::{byte_count, fault, file_contents, present, text_of};
use crate::{Tree, TreePath, lookup};
use aethereal_bloomery_journal::Ref;
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramMode, ProgramName, Pure};
use aethereal_data::{Plain, Str};

/// Default maximum lines returned in a single `read_file` call.
const DEFAULT_MAX_LINES: u32 = 400;
/// Default maximum bytes of formatted content returned in a single `read_file` call.
const DEFAULT_MAX_BYTES: usize = 32 * 1024;

/// The file [`ReadFile`] reads, and optional 1-indexed inclusive line window.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.read_file_input")]
pub struct ReadFileInput {
    /// The tree the file is in.
    pub tree: Ref<Tree>,
    /// Where the file is, from the tree's root.
    pub path: TreePath,
    /// First 1-indexed line to return (defaults to `1`).
    pub start_line: Option<u32>,
    /// Last 1-indexed line to return, inclusive (defaults to up to 400 lines / 32 KiB from `start_line`).
    pub end_line: Option<u32>,
}

/// A line-numbered slice of a file, as [`ReadFile`] read it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.read_file_output")]
pub struct ReadFileOutput {
    /// How many bytes the full file holds.
    pub bytes: u64,
    /// Total number of lines in the full file.
    pub total_lines: u32,
    /// First 1-indexed line returned (`0` when the file is empty or `start_line > total_lines`).
    pub start_line: u32,
    /// Last 1-indexed line returned (`0` when empty).
    pub end_line: u32,
    /// Whether more lines follow `end_line` or a single line exceeded the byte budget.
    pub truncated: bool,
    /// The returned lines, each prefixed with `"{line} | "`.
    pub content: Str,
}

/// Reads a file of a tree, or an executable, as UTF-8 text with 1-indexed line numbers and optional line bounds
/// (ADR-0068 §6).
///
/// It reads the directories from the root down to the one holding the file, then the file's blob. Nothing at the path,
/// a directory or a symbolic link there, invalid line bounds, or contents that are not UTF-8 fail the run, saying
/// which.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadFile;

impl Program for ReadFile {
    const NAME: ProgramName = ProgramName::new("bloomery.tree.read_file");
    const DOC: &'static str = "Reads a file of the tree as UTF-8 text, by its path from the tree's root (such as \
                               `src/lib.rs`), returning 1-indexed line-numbered text (`1 | ...`) bounded to 400 lines \
                               or 32 KiB per call. Pass optional `start_line` and `end_line` (1-indexed inclusive) to \
                               read a specific range or continue when `truncated` is true. Fails when nothing is at \
                               the path, bounds are invalid, or what is there is a directory, a symbolic link, or not \
                               UTF-8 text.";

    type Mode = Pure;
    type Input = ReadFileInput;
    type Result = ReadFileOutput;

    async fn run(&self, input: &ReadFileInput, env: &mut Env) -> Result<ReadFileOutput, FaultError> {
        read_file_in_tree(env, input.tree, &input.path, input.start_line, input.end_line).await
    }
}

/// Reads a bounded, 1-indexed line-numbered UTF-8 slice of `path` from `tree` through `env`.
pub async fn read_file_in_tree<M: ProgramMode>(
    env: &mut Env<M>,
    tree: Ref<Tree>,
    path: &TreePath,
    start_line: Option<u32>,
    end_line: Option<u32>,
) -> Result<ReadFileOutput, FaultError> {
    let start_line = start_line.unwrap_or(1);
    let mut fetched = Fetched::new();
    fetched.fetch_path(env, tree, path.parent().as_ref()).await?;
    let found = lookup(&fetched, tree, path).map_err(fault)?;
    let blob = file_contents(path, &present(path, found)?)?;
    let full = text_of(path, env.read(blob).await?)?;
    let bytes = byte_count(full.len());
    let slice = format_numbered_slice(&full, start_line, end_line, DEFAULT_MAX_BYTES, DEFAULT_MAX_LINES)?;

    Ok(ReadFileOutput {
        bytes,
        total_lines: slice.total_lines,
        start_line: slice.start_line,
        end_line: slice.end_line,
        truncated: slice.truncated,
        content: slice.content,
    })
}
