//! `ReadFile`: a file of a tree, as text.

use super::fetched::Fetched;
use super::{byte_count, fault, file_contents, present, text_of};
use crate::{Tree, TreePath, lookup};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Pure};
use aethereal_data::{Plain, Str};

/// The file [`ReadFile`] reads.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.read_file_input")]
pub struct ReadFileInput {
    /// The tree the file is in.
    pub tree: Ref<Tree>,
    /// Where the file is, from the tree's root.
    pub path: TreePath,
}

/// A file, as [`ReadFile`] read it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.read_file_output")]
pub struct ReadFileOutput {
    /// The file's contents, as the tree cites them.
    pub blob: Ref<Blob>,
    /// How many bytes the file holds.
    pub bytes: u64,
    /// The file's text.
    pub content: Str,
}

/// Reads a file of a tree, or an executable, as UTF-8 text (ADR-0068 §6).
///
/// It reads the directories from the root down to the one holding the file, then the file's blob. Nothing at the path,
/// a directory or a symbolic link there, or contents that are not UTF-8 fail the run, saying which.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadFile;

impl Program for ReadFile {
    const NAME: ProgramName = ProgramName::new("bloomery.tree.read_file");
    const DOC: &'static str = "Reads a file of the tree as UTF-8 text, by its path from the tree's root (such as \
                               `src/lib.rs`). Fails when nothing is at the path, or what is there is a directory, a \
                               symbolic link, or not UTF-8 text.";

    type Mode = Pure;
    type Input = ReadFileInput;
    type Result = ReadFileOutput;

    async fn run(&self, input: &ReadFileInput, env: &mut Env) -> Result<ReadFileOutput, FaultError> {
        let mut fetched = Fetched::new();
        fetched.fetch_path(env, input.tree, input.path.parent().as_ref()).await?;
        let found = lookup(&fetched, input.tree, &input.path).map_err(fault)?;
        let blob = file_contents(&input.path, &present(&input.path, found)?)?;
        let content = text_of(&input.path, env.read(blob).await?)?;

        Ok(ReadFileOutput { blob, bytes: byte_count(content.len()), content })
    }
}
