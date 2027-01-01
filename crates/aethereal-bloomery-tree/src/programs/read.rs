//! `ReadFile`: format-aware, bounded reads of UTF-8 text, self-describing `Envelope` blobs, and raw binary files.

use super::branch::BranchName;
use super::fetched::Fetched;
use super::lines::format_numbered_slice;
use super::{ENVELOPE_BUDGET_BYTES, byte_count, fault, file_contents, no_branch};
use crate::{MemoryError, Node, Tree, TreeError, TreePath, list, lookup};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_program::{Env, FaultError, ProgramMode, program};
use aethereal_data::{Budget, Digest, Plain, Str, base64, envelope_to_pretty_json, peek_envelope_kind};
use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Reverse;
use core::fmt::Write as _;
use core::str;

/// The most lines of one text or `Envelope` file a `read_file` call returns.
const MOST_LINES: u32 = 500;
/// The most bytes of formatted content a `read_file` call returns, over every file it reads: under the 64 KiB a session
/// keeps of a tool's result, with a third again left for JSON's escapes.
const MOST_BYTES: usize = 48 * 1024;
/// The most files one `read_file` call reads, so each file's share of [`MOST_BYTES`] is a useful one.
const MOST_FILES: usize = 16;
/// The most entries of the nearest directory a miss names.
const MOST_HINTED: usize = 8;

/// How [`ReadFile`] interprets and slices a file.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.read_mode")]
pub enum ReadMode {
    /// Auto-detects UTF-8 text (first 500 lines) vs `Envelope` (decoded via embedded schema, first 500 lines) vs binary
    /// summary.
    #[default]
    Auto,
    /// Line-numbered UTF-8 text slice (1-indexed inclusive `start_line..=end_line`).
    Text {
        /// First 1-indexed line to return.
        start_line: u32,
        /// Last 1-indexed line to return, inclusive.
        end_line: u32,
    },
    /// Decoded `Envelope` slice (1-indexed inclusive `start_line..=end_line` of formatted JSON).
    Envelope {
        /// First 1-indexed line of the pretty-printed JSON to return.
        start_line: u32,
        /// Last 1-indexed line of the pretty-printed JSON to return, inclusive.
        end_line: u32,
    },
    /// Raw binary slice by byte offset (base64-encoded, capped cleanly to stay within tool byte budget).
    Bytes {
        /// Zero-based byte offset into the file.
        offset_bytes: u64,
        /// Maximum raw bytes to return before base64 encoding.
        max_bytes: u32,
    },
}

/// The files [`ReadFile`] reads: one at `path`, with an optional [`ReadMode`], or several at `paths`.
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
    /// How to read `path` (`"Auto"` when omitted). Kept `Option` so JSON callers may omit `"mode"`.
    pub mode: Option<ReadMode>,
}

/// How [`ReadFile`] presents one file, matching the file's format and requested [`ReadMode`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.read_file_output")]
pub enum ReadFileOutput {
    /// A line-numbered slice of a UTF-8 text file.
    Text {
        /// How many bytes the full file holds.
        bytes: u64,
        /// Total number of lines in the full file.
        total_lines: u32,
        /// First 1-indexed line returned (`0` when the file is empty or `start_line > total_lines`).
        start_line: u32,
        /// Last 1-indexed line returned (`0` when empty).
        end_line: u32,
        /// Whether more lines follow `end_line` or a single line exceeded the byte budget.
        truncated: bool,
        /// The returned lines, each prefixed with `"{line} | "`.
        content: Str,
    },
    /// A line-numbered slice of a self-describing `Envelope` rendered as pretty-printed JSON via its embedded schema.
    Envelope {
        /// How many raw bytes the full `Envelope` file holds.
        bytes: u64,
        /// Root type name recorded in the `Envelope`'s embedded schema.
        kind_name: Str,
        /// Total number of lines in the pretty-printed JSON.
        total_lines: u32,
        /// First 1-indexed line returned (`0` when empty or `start_line > total_lines`).
        start_line: u32,
        /// Last 1-indexed line returned (`0` when empty).
        end_line: u32,
        /// Whether more lines follow `end_line` or a single line exceeded the byte budget.
        truncated: bool,
        /// The returned pretty-printed JSON lines, each prefixed with `"{line} | "`.
        content: Str,
    },
    /// Summary of an opaque non-UTF-8, non-`Envelope` binary file returned by [`ReadMode::Auto`].
    BinarySummary {
        /// How many raw bytes the full file holds.
        bytes: u64,
        /// Content digest of the raw file bytes.
        digest: Digest,
    },
    /// A raw binary slice encoded as padded RFC 4648 base64, returned by [`ReadMode::Bytes`].
    Bytes {
        /// How many raw bytes the full file holds.
        bytes: u64,
        /// Zero-based byte offset where this slice begins.
        offset_bytes: u64,
        /// Whether more bytes follow this slice in the file.
        truncated: bool,
        /// Base64-encoded bytes of this slice.
        base64: Str,
    },
}

impl ReadFileOutput {
    /// Bytes of payload text carried by this output, counted against multi-file call budgets.
    #[must_use]
    fn payload_bytes(&self) -> usize {
        match self {
            Self::Text { content, .. } | Self::Envelope { content, .. } => content.len(),
            Self::Bytes { base64, .. } => base64.len(),
            Self::BinarySummary { .. } => 0,
        }
    }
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
        /// Its formatted contents or binary summary.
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

/// Reads a file of the tree by its `path` from the tree's root (such as `src/lib.rs` or `form.bin`), bounded to 500
/// lines or 48 KiB per call. Omit `mode` (or pass `"Auto"`) to auto-detect UTF-8 text (`Text`, 1-indexed line-numbered
/// `1 | ...`), self-describing `Envelope` files (`Envelope`, decoded to pretty-printed line-numbered JSON via embedded
/// schema), or opaque binary files (`BinarySummary` with byte count and digest). Pass
/// `{"Text":{"start_line":1,"end_line":500}}` or `{"Envelope":{"start_line":1,"end_line":500}}` to page a specific
/// 1-indexed inclusive line window, or `{"Bytes":{"offset_bytes":0,"max_bytes":4096}}` to read a raw base64 byte
/// slice. Pass `paths` (up to 16, in `Auto` mode) to read several files in one call sharing the 48 KiB budget. Pass
/// `branch` (`engine/main` or `branch/<name>`) to read that branch instead of the workspace. Reads through mounted
/// branch links. Fails when nothing is at the path, bounds are invalid, or what is there is a directory or symlink.
#[program(name = "bloomery.tree.read_file")]
pub async fn read_file(input: &ReadFileInput, env: &mut Env<_>) -> Result<ReadFileResult, FaultError> {
    no_branch(input.branch.as_ref())?;

    read_files_in(env, input.tree, input).await
}

/// Reads the files `input` asks for from `tree` through `env`, whatever tree or branch `input` itself names.
pub async fn read_files_in<M: ProgramMode>(
    env: &mut Env<M>,
    tree: Ref<Tree>,
    input: &ReadFileInput,
) -> Result<ReadFileResult, FaultError> {
    let mode = input.mode.unwrap_or_default();
    let several = input.paths.as_deref().unwrap_or_default();
    match (&input.path, several) {
        (None, []) => Err(fault("pass `path`, or `paths` to read several files")),
        (Some(path), []) => {
            let file = read_file_in_tree(env, tree, path, mode).await?;
            Ok(ReadFileResult::File(file))
        }
        (first, several) => {
            if mode != ReadMode::Auto {
                return Err(fault("`mode` bounds one file: pass `path` without `paths`"));
            }
            let paths: Vec<&TreePath> = first.iter().chain(several).collect();
            let files = read_several(env, tree, &paths).await?;
            Ok(ReadFileResult::Files(files))
        }
    }
}

/// Reads `path` from `tree` through `env` according to `mode`, bounded to 500 lines or 48 KiB.
pub async fn read_file_in_tree<M: ProgramMode>(
    env: &mut Env<M>,
    tree: Ref<Tree>,
    path: &TreePath,
    mode: ReadMode,
) -> Result<ReadFileOutput, FaultError> {
    let blob = locate(env, &mut Fetched::new(), tree, path).await?;
    let blob = env.read(blob).await?;

    present_blob(path, &blob, mode, MOST_BYTES)
}

/// Reads each of `paths` in [`ReadMode::Auto`], fetching their blobs in one round. Each file is given an even share of
/// what the files before it left of [`MOST_BYTES`], so short files leave room for long ones after them.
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
            present_blob(path, &blob, ReadMode::Auto, share)
        });
        let file = match read {
            Ok(file) => {
                left = left.saturating_sub(file.payload_bytes());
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

/// Formats `blob` at `path` according to `mode`, capping output payload to `most_bytes`.
fn present_blob(path: &TreePath, blob: &Blob, mode: ReadMode, most_bytes: usize) -> Result<ReadFileOutput, FaultError> {
    match mode {
        ReadMode::Auto => present_auto(blob, most_bytes),
        ReadMode::Text { start_line, end_line } => present_text(path, blob, start_line, Some(end_line), most_bytes),
        ReadMode::Envelope { start_line, end_line } => {
            present_envelope(path, blob, start_line, Some(end_line), most_bytes)
        }
        ReadMode::Bytes { offset_bytes, max_bytes } => Ok(present_bytes(blob, offset_bytes, max_bytes, most_bytes)),
    }
}

/// Auto-detects UTF-8 text, self-describing `Envelope`, or opaque binary summary for `blob`.
fn present_auto(blob: &Blob, most_bytes: usize) -> Result<ReadFileOutput, FaultError> {
    if let Ok(text) = str::from_utf8(&blob.0) {
        return format_text_output(blob.0.len(), text, 1, None, most_bytes);
    }

    if peek_envelope_kind(&blob.0).is_ok() {
        let mut budget = Budget::new(ENVELOPE_BUDGET_BYTES);
        if let Ok(decoded) = envelope_to_pretty_json(&blob.0, &mut budget) {
            return format_envelope_output(blob.0.len(), decoded.kind_name, decoded.json.as_str(), 1, None, most_bytes);
        }
    }

    Ok(ReadFileOutput::BinarySummary { bytes: byte_count(blob.0.len()), digest: Digest::of(&blob.0) })
}

/// Formats `blob` as UTF-8 text lines `start_line..=end_line`, refusing non-UTF-8 files with an actionable hint.
fn present_text(
    path: &TreePath,
    blob: &Blob,
    start_line: u32,
    end_line: Option<u32>,
    most_bytes: usize,
) -> Result<ReadFileOutput, FaultError> {
    let Ok(text) = str::from_utf8(&blob.0) else {
        if peek_envelope_kind(&blob.0).is_ok() {
            return Err(fault(format_args!(
                "{path} is an Envelope, not UTF-8 text: use `mode: \"Auto\"` or `mode: {{\"Envelope\": ...}}`"
            )));
        }
        return Err(fault(format_args!(
            "{path} is not UTF-8 text: use `mode: \"Auto\"` for a summary or `mode: {{\"Bytes\": ...}}` for base64 bytes"
        )));
    };

    format_text_output(blob.0.len(), text, start_line, end_line, most_bytes)
}

/// Decodes `blob` as a self-describing `Envelope` and formats its pretty-printed JSON lines `start_line..=end_line`.
fn present_envelope(
    path: &TreePath,
    blob: &Blob,
    start_line: u32,
    end_line: Option<u32>,
    most_bytes: usize,
) -> Result<ReadFileOutput, FaultError> {
    let mut budget = Budget::new(ENVELOPE_BUDGET_BYTES);
    let decoded = envelope_to_pretty_json(&blob.0, &mut budget)
        .map_err(|error| fault(format_args!("{path} is not a valid Envelope: {error}")))?;

    format_envelope_output(blob.0.len(), decoded.kind_name, decoded.json.as_str(), start_line, end_line, most_bytes)
}

/// Encodes a bounded raw byte slice of `blob` as standard padded base64 fitting within `most_bytes`.
fn present_bytes(blob: &Blob, offset_bytes: u64, max_bytes: u32, most_bytes: usize) -> ReadFileOutput {
    let total_bytes = byte_count(blob.0.len());
    let start = usize::try_from(offset_bytes).unwrap_or(usize::MAX).min(blob.0.len());
    let available = blob.0.len() - start;
    let max_raw_bytes = (most_bytes / 4) * 3;
    let requested = usize::try_from(max_bytes).unwrap_or(usize::MAX);
    let take = available.min(requested).min(max_raw_bytes);
    let slice = &blob.0[start..start + take];

    let mut encoded = String::with_capacity(base64::encoded_len(slice.len()));
    base64::encode(slice, &mut encoded);

    let truncated = start + take < blob.0.len();

    ReadFileOutput::Bytes { bytes: total_bytes, offset_bytes, truncated, base64: Str::from_owned(encoded) }
}

/// Slices UTF-8 `text` into a [`ReadFileOutput::Text`].
fn format_text_output(
    raw_len: usize,
    text: &str,
    start_line: u32,
    end_line: Option<u32>,
    most_bytes: usize,
) -> Result<ReadFileOutput, FaultError> {
    let slice = format_numbered_slice(text, start_line, end_line, most_bytes, MOST_LINES)?;

    Ok(ReadFileOutput::Text {
        bytes: byte_count(raw_len),
        total_lines: slice.total_lines,
        start_line: slice.start_line,
        end_line: slice.end_line,
        truncated: slice.truncated,
        content: slice.content,
    })
}

/// Slices pretty-printed `Envelope` JSON into a [`ReadFileOutput::Envelope`].
fn format_envelope_output(
    raw_len: usize,
    kind_name: Str,
    json: &str,
    start_line: u32,
    end_line: Option<u32>,
    most_bytes: usize,
) -> Result<ReadFileOutput, FaultError> {
    let slice = format_numbered_slice(json, start_line, end_line, most_bytes, MOST_LINES)?;

    Ok(ReadFileOutput::Envelope {
        bytes: byte_count(raw_len),
        kind_name,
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
