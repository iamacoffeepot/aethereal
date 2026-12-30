//! `ReadFile`: bounded, line-numbered slices of one file of a tree, or of several in one call, as text.

use super::branch::BranchName;
use super::fetched::Fetched;
use super::lines::format_numbered_slice;
use super::{byte_count, fault, file_contents, no_branch, text_of};
use crate::{MemoryError, Node, Tree, TreeError, TreePath, list, lookup};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramMode, ProgramName, Pure};
use aethereal_data::{Plain, Str};
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Reverse;
use core::fmt::Write as _;

/// The most lines of one file a `read_file` call returns.
const MOST_LINES: u32 = 500;
/// The most bytes of formatted content a `read_file` call returns, over every file it reads: under the 64 KiB a session
/// keeps of a tool's result, with a third again left for JSON's escapes.
const MOST_BYTES: usize = 48 * 1024;
/// The most files one `read_file` call reads, so each file's share of [`MOST_BYTES`] is a useful one.
const MOST_FILES: usize = 16;
/// The most entries of the nearest directory a miss names.
const MOST_HINTED: usize = 8;

/// The files [`ReadFile`] reads: one at `path`, with an optional 1-indexed inclusive line window, or several at
/// `paths`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.read_file_input")]
pub struct ReadFileInput {
    /// The tree the files are in.
    pub tree: Ref<Tree>,
    /// The branch to read instead of the workspace (`engine/main` or `branch/<name>`).
    pub branch: Option<BranchName>,
    /// Where the file is, from the tree's root.
    pub path: Option<TreePath>,
    /// Several files to read in one call, at most 16, sharing the call's 48 KiB.
    pub paths: Option<Vec<TreePath>>,
    /// First 1-indexed line of `path` to return (defaults to `1`).
    pub start_line: Option<u32>,
    /// Last 1-indexed line of `path` to return, inclusive (defaults to up to 500 lines / 48 KiB from `start_line`).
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

/// What a [`ReadFile`] call read.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.read_file_result")]
pub enum ReadFileResult {
    /// The one file at `path`.
    File(ReadFileOutput),
    /// Each file of `paths`, in the order asked, after the one at `path` when both were given.
    Files(Vec<FileRead>),
}

/// One file of a [`ReadFile`] call for several: a file that cannot be read leaves the others read.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.file_read")]
pub enum FileRead {
    /// The file was read.
    Read {
        /// Where it is, from the tree's root.
        path: TreePath,
        /// Its lines.
        file: ReadFileOutput,
    },
    /// The file was not read.
    Refused {
        /// The path asked for.
        path: TreePath,
        /// Why it was not.
        reason: Str,
    },
}

/// Reads a file of a tree, or an executable, as UTF-8 text with 1-indexed line numbers and optional line bounds, or
/// several whole files in one call (ADR-0068 §6).
///
/// It reads the directories from the root down to the one holding each file, through links, then every file's blob in
/// one round. Nothing at the path, a directory or a symbolic link there, invalid line bounds, or contents that are not
/// UTF-8 fail the run, saying which; among several files each is refused alone. A miss names what is nearby.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReadFile;

impl Program for ReadFile {
    const NAME: ProgramName = ProgramName::new("bloomery.tree.read_file");
    const DOC: &'static str = "Reads a file of the tree as UTF-8 text, by its `path` from the tree's root (such as \
                               `src/lib.rs`), returning 1-indexed line-numbered text (`1 | ...`) bounded to 500 lines \
                               or 48 KiB per call. Pass optional `start_line` and `end_line` (1-indexed inclusive) to \
                               read a specific range or continue when `truncated` is true. Pass `paths` (up to 16) to \
                               read several files from their first line in one call, sharing the 48 KiB, each read or \
                               refused alone. Pass `branch` (`engine/main` or `branch/<name>`) to read that branch \
                               instead of the workspace. Reads through mounted branch links. Fails when nothing is at \
                               the path, bounds are invalid, or what is there is a directory, a symbolic link, or not \
                               UTF-8 text.";

    type Mode = Pure;
    type Input = ReadFileInput;
    type Result = ReadFileResult;

    async fn run(&self, input: &ReadFileInput, env: &mut Env) -> Result<ReadFileResult, FaultError> {
        no_branch(input.branch.as_ref())?;

        read_files_in(env, input.tree, input).await
    }
}

/// Reads the files `input` asks for from `tree` through `env`, whatever tree or branch `input` itself names.
pub async fn read_files_in<M: ProgramMode>(
    env: &mut Env<M>,
    tree: Ref<Tree>,
    input: &ReadFileInput,
) -> Result<ReadFileResult, FaultError> {
    let several = input.paths.as_deref().unwrap_or_default();
    match (&input.path, several) {
        (None, []) => Err(fault("pass `path`, or `paths` to read several files")),
        (Some(path), []) => {
            let file = read_file_in_tree(env, tree, path, input.start_line, input.end_line).await?;
            Ok(ReadFileResult::File(file))
        }
        (first, several) => {
            if input.start_line.is_some() || input.end_line.is_some() {
                return Err(fault("`start_line` and `end_line` bound one file: pass `path` without `paths`"));
            }
            let paths: Vec<&TreePath> = first.iter().chain(several).collect();
            Ok(ReadFileResult::Files(read_several(env, tree, &paths).await?))
        }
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
    let blob = locate(env, &mut Fetched::new(), tree, path).await?;
    let blob = env.read(blob).await?;

    sliced(path, blob, start_line.unwrap_or(1), end_line, MOST_BYTES)
}

/// Reads each of `paths` from its first line, their blobs in one round. Each file is given an even share of what the
/// files before it left of [`MOST_BYTES`], so short files leave room for long ones after them.
async fn read_several<M: ProgramMode>(
    env: &mut Env<M>,
    tree: Ref<Tree>,
    paths: &[&TreePath],
) -> Result<Vec<FileRead>, FaultError> {
    if paths.len() > MOST_FILES {
        return Err(fault(format_args!("{} files asked for: one call reads at most {MOST_FILES}", paths.len())));
    }

    let mut fetched = Fetched::new();
    let mut located = Vec::with_capacity(paths.len());
    for &path in paths {
        located.push((path, locate(env, &mut fetched, tree, path).await));
    }

    let blobs: Vec<Ref<Blob>> = located.iter().filter_map(|(_, blob)| blob.as_ref().ok().copied()).collect();
    let mut contents = if blobs.is_empty() {
        Vec::new().into_iter()
    } else {
        env.read_all(&blobs).await.into_iter()
    };

    let mut left = MOST_BYTES;
    let mut files = Vec::with_capacity(located.len());
    for (index, (path, blob)) in located.into_iter().enumerate() {
        let share = left / (paths.len() - index);
        let read = blob.and_then(|_| {
            let blob = contents.next().ok_or_else(|| fault(format_args!("{path} was not answered")))??;
            sliced(path, blob, 1, None, share)
        });
        let file = match read {
            Ok(file) => {
                left -= file.content.len();
                FileRead::Read { path: path.clone(), file }
            }
            Err(refused) => FileRead::Refused { path: path.clone(), reason: refused.detail().clone() },
        };
        files.push(file);
    }

    Ok(files)
}

/// The contents of the file at `path` in `tree`, reading the directories down to it, refused saying what is nearby when
/// nothing is there.
async fn locate<M: ProgramMode>(
    env: &mut Env<M>,
    fetched: &mut Fetched,
    tree: Ref<Tree>,
    path: &TreePath,
) -> Result<Ref<Blob>, FaultError> {
    fetched.fetch_path(env, tree, path.parent().as_ref()).await?;
    match lookup(fetched, tree, path).map_err(fault)? {
        Some(node) => file_contents(path, &node),
        None => Err(missed(env, fetched, tree, path).await?),
    }
}

/// Lines `start_line` to `end_line` of the file at `path` holding `blob`, in at most `most_bytes`.
fn sliced(
    path: &TreePath,
    blob: Blob,
    start_line: u32,
    end_line: Option<u32>,
    most_bytes: usize,
) -> Result<ReadFileOutput, FaultError> {
    let full = text_of(path, blob)?;
    let slice = format_numbered_slice(&full, start_line, end_line, most_bytes, MOST_LINES)?;

    Ok(ReadFileOutput {
        bytes: byte_count(full.len()),
        total_lines: slice.total_lines,
        start_line: slice.start_line,
        end_line: slice.end_line,
        truncated: slice.truncated,
        content: slice.content,
    })
}

/// The refusal of `path`, which `tree` does not hold: for `x/foo.rs`, that `x/foo/mod.rs` is there when it is, and
/// otherwise the entries of the nearest directory above the path that the tree does hold.
async fn missed<M: ProgramMode>(
    env: &mut Env<M>,
    fetched: &mut Fetched,
    tree: Ref<Tree>,
    path: &TreePath,
) -> Result<FaultError, FaultError> {
    let (nearest, directory) = nearest_directory(fetched, tree, path).map_err(fault)?;
    let module = if nearest == path.parent() {
        module_file(env, fetched, &directory, path).await?
    } else {
        None
    };
    if let Some(module) = module {
        return Ok(fault(format_args!("nothing is at {path}; found {module}")));
    }
    if directory.is_empty() {
        return Ok(fault(format_args!("nothing is at {path}")));
    }

    // The segment that is not there, as the entries likest it are the ones worth naming first.
    let depth = nearest.as_ref().map_or(0, |nearest| nearest.segments().count());
    let absent = path.segments().nth(depth).unwrap_or_default();
    let place = nearest.as_ref().map_or("the root", TreePath::as_str);

    Ok(fault(format_args!("nothing is at {path}; entries in {place}: {}", named_like(&directory, absent))))
}

/// The deepest directory above `path` that `tree` holds, and where it is: none for the root.
fn nearest_directory(
    fetched: &Fetched,
    tree: Ref<Tree>,
    path: &TreePath,
) -> Result<(Option<TreePath>, Tree), TreeError<MemoryError>> {
    let mut above = path.parent();
    loop {
        match list(fetched, tree, above.as_ref()) {
            Err(TreeError::NotFound { .. }) => above = above.and_then(|absent| absent.parent()),
            listed => return listed.map(|directory| (above, directory)),
        }
    }
}

/// The `foo/mod.rs` that stands in for the absent `foo.rs` at `path`, when `directory`, which would hold the file,
/// holds it.
async fn module_file<M: ProgramMode>(
    env: &mut Env<M>,
    fetched: &mut Fetched,
    directory: &Tree,
    path: &TreePath,
) -> Result<Option<Str>, FaultError> {
    let Some(stem) = path.strip_suffix(".rs") else {
        return Ok(None);
    };
    let name = stem.rsplit('/').next().unwrap_or(stem);
    let Some(module) = directory.get(name).and_then(Node::readable_tree) else {
        return Ok(None);
    };
    let holds_file = fetched.fetch(env, module).await?.get("mod.rs").is_some();

    Ok(holds_file.then(|| Str::from_args(format_args!("{stem}/mod.rs"))))
}

/// Up to [`MOST_HINTED`] entries of `directory`, those sharing the longest beginning with `absent` first, each
/// directory marked with a `/`, and how many more there are.
fn named_like(directory: &Tree, absent: &str) -> String {
    let shared = |name: &str| name.bytes().zip(absent.bytes()).take_while(|(one, other)| one == other).count();
    let mut entries: Vec<_> = directory.entries.iter().collect();
    entries.sort_by_key(|(name, _)| Reverse(shared(name)));

    let mut named = String::new();
    for (name, node) in entries.iter().take(MOST_HINTED) {
        let separator = if named.is_empty() {
            ""
        } else {
            ", "
        };
        let mark = if node.readable_tree().is_some() {
            "/"
        } else {
            ""
        };
        let _ = write!(named, "{separator}{name}{mark}");
    }
    let unnamed = entries.len().saturating_sub(MOST_HINTED);
    if unnamed > 0 {
        let _ = write!(named, ", and {unnamed} more");
    }

    named
}
