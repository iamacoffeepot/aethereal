//! `SearchTree`: batched literal or linear-time regex search across a Merkle tree, plus native host `Vault` search.

use super::fetched::Fetched;
use super::glob::matches_glob;
use super::lines::{iter_lines, line_spans};
use super::{BLOB_BATCH_SIZE, fault, text_blob};
use crate::diff::child;
use crate::{LinkTarget, MemoryError, Node, Tree, TreePath, TreeRead, list, lookup};
use aethereal_bloomery_journal::{Blob, Ref};
#[cfg(feature = "vault")]
use aethereal_bloomery_journal::{Found, Stored, Vault};
use aethereal_bloomery_program::{Env, FaultError, Program, ProgramName, Pure};
#[cfg(feature = "vault")]
use aethereal_data::{Budget, Kind, KindId, from_bytes, verify_framed};
use aethereal_data::{Plain, Str, text};
use alloc::boxed::Box;
#[cfg(feature = "vault")]
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use regex_automata::nfa::thompson::{self, pikevm};
use regex_automata::util::syntax;

/// Default maximum matches returned by [`SearchTree`].
const DEFAULT_MAX_MATCHES: u32 = 50;
/// Hard ceiling on matches returned by [`SearchTree`].
const MAX_ALLOWED_MATCHES: u32 = 200;
/// Hard ceiling on context lines before/after each match.
const MAX_CONTEXT_LINES: u32 = 5;
/// Soft output byte budget so search results never trigger mid-JSON truncation.
const MAX_OUTPUT_BYTES: usize = 7 * 1024;
/// Maximum compiled NFA bytes for a regex query, bounding work inside WASM.
const MAX_REGEX_NFA_BYTES: usize = 1024 * 1024;
/// Number of candidate file blobs read per batched native `Vault` round.
#[cfg(feature = "vault")]
const VAULT_BLOB_BATCH_SIZE: usize = 256;
/// Decode budget for one directory tree or text blob read directly from `Vault`.
#[cfg(feature = "vault")]
const VAULT_DECODE_BUDGET_BYTES: usize = 16 * 1024 * 1024;

/// What [`SearchTree`] searches for, and optional path, glob, regex, context, and match bounds.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.search_tree_input")]
pub struct SearchTreeInput {
    /// The tree to search.
    pub tree: Ref<Tree>,
    /// Literal substring (default) or regex pattern (when `regex: true`) to match against each line.
    pub query: Str,
    /// Optional file or directory path to scope the search beneath.
    pub path: Option<TreePath>,
    /// Optional glob filter (e.g. `*.rs` or `crates/**/src/*.rs`) applied before reading blobs.
    pub glob: Option<Str>,
    /// Whether `query` is a regular expression (`false` by default: literal substring).
    pub regex: Option<bool>,
    /// Whether matching ignores ASCII/Unicode letter case (`false` by default).
    pub case_insensitive: Option<bool>,
    /// Number of context lines before and after each match (`0` by default, capped at `5`).
    pub context_lines: Option<u32>,
    /// Maximum matches to return (`50` by default, capped at `200`).
    pub max_matches: Option<u32>,
}

/// One matching line found by [`SearchTree`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.search_match")]
pub struct SearchMatch {
    /// File path from the tree's root.
    pub path: TreePath,
    /// 1-indexed line number of the matching line.
    pub line: u32,
    /// The matching line text (without trailing newline).
    pub text: Str,
    /// Context lines immediately before `line`, formatted as `"{line} | {text}"`.
    pub before: Vec<Str>,
    /// Context lines immediately after `line`, formatted as `"{line} | {text}"`.
    pub after: Vec<Str>,
}

/// Results of [`SearchTree`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.tree.program.search_tree_output")]
pub struct SearchTreeOutput {
    /// Matching lines in deterministic path and line order.
    pub matches: Vec<SearchMatch>,
    /// Number of UTF-8 text files scanned before finishing or hitting the match/byte cap.
    pub files_searched: u32,
    /// Whether scanning stopped early because `max_matches` or the output byte budget was reached.
    pub truncated: bool,
}

/// Compiled line matcher for [`SearchTree`].
enum Matcher {
    /// Case-sensitive literal substring.
    Literal(String),
    /// Zero-allocation ASCII case-insensitive literal substring (stored lowercased ASCII bytes).
    AsciiFold(Vec<u8>),
    /// Unicode case-insensitive literal substring (stored lowercased).
    UnicodeFold(String),
    /// Linear-time `PikeVM` regex engine (`no_std + alloc`).
    Regex(Box<(pikevm::PikeVM, pikevm::Cache)>),
}

impl Matcher {
    /// Compiles `query` according to `is_regex` and `case_insensitive`.
    fn compile(query: &str, is_regex: bool, case_insensitive: bool) -> Result<Self, FaultError> {
        if query.is_empty() {
            return Err(FaultError::new(text!("the search query is empty")));
        }

        if is_regex {
            let regex = pikevm::Builder::new()
                .thompson(thompson::Config::new().nfa_size_limit(Some(MAX_REGEX_NFA_BYTES)))
                .syntax(syntax::Config::new().case_insensitive(case_insensitive))
                .build(query)
                .map_err(|error| fault(format_args!("invalid regex `{query}`: {error}")))?;
            let cache = regex.create_cache();

            Ok(Self::Regex(Box::new((regex, cache))))
        } else if case_insensitive {
            if query.is_ascii() {
                Ok(Self::AsciiFold(query.as_bytes().iter().map(u8::to_ascii_lowercase).collect()))
            } else {
                Ok(Self::UnicodeFold(query.to_lowercase()))
            }
        } else {
            Ok(Self::Literal(String::from(query)))
        }
    }

    /// Fast whole-file pre-check for single-line literal matchers so non-matching files skip line iteration entirely.
    fn may_match_file(&mut self, source: &str) -> bool {
        match self {
            Self::Literal(needle) => source.contains(needle.as_str()),
            Self::AsciiFold(needle) => contains_ascii_fold(source.as_bytes(), needle),
            Self::UnicodeFold(_) | Self::Regex(_) => true,
        }
    }

    /// Whether `line` matches.
    fn is_match(&mut self, line: &str) -> bool {
        match self {
            Self::Literal(needle) => line.contains(needle.as_str()),
            Self::AsciiFold(needle) => contains_ascii_fold(line.as_bytes(), needle),
            Self::UnicodeFold(needle) => line.to_lowercase().contains(needle.as_str()),
            Self::Regex(boxed) => boxed.0.is_match(&mut boxed.1, line),
        }
    }

    /// Returns the first matching UTF-8 byte range `(start, end)` in `line`, if any.
    fn find_first(&mut self, line: &str) -> Option<(usize, usize)> {
        match self {
            Self::Literal(needle) => line.find(needle.as_str()).map(|start| (start, start + needle.len())),
            Self::AsciiFold(needle) => find_ascii_fold(line, needle),
            Self::UnicodeFold(needle) => find_unicode_fold(line, needle.as_str()),
            Self::Regex(boxed) => boxed.0.find(&mut boxed.1, line).map(|matched| (matched.start(), matched.end())),
        }
    }
}

/// Reusable linear-time literal or regex text matcher shared by [`SearchTree`] and interactive UI search surfaces.
pub struct TextMatcher(Matcher);

impl TextMatcher {
    /// Compiles `query` as a literal or linear-time NFA regex (`no_std + alloc`), returning an error if `query` is
    /// empty or an invalid/oversized regular expression.
    pub fn compile(query: &str, is_regex: bool, case_insensitive: bool) -> Result<Self, FaultError> {
        Matcher::compile(query, is_regex, case_insensitive).map(Self)
    }

    /// Whether `line` matches this compiled query.
    #[must_use]
    pub fn is_match(&mut self, line: &str) -> bool {
        self.0.is_match(line)
    }

    /// Returns the first matching UTF-8 byte range `(start, end)` within `line`, if any.
    #[must_use]
    pub fn find_first(&mut self, line: &str) -> Option<(usize, usize)> {
        self.0.find_first(line)
    }
}

/// Zero-allocation ASCII case-insensitive substring span finder where `needle` is already lowercased ASCII.
fn find_ascii_fold(haystack: &str, needle: &[u8]) -> Option<(usize, usize)> {
    let bytes = haystack.as_bytes();
    let (&first_lower, rest) = needle.split_first()?;
    if bytes.len() < needle.len() {
        return None;
    }

    let first_upper = first_lower.to_ascii_uppercase();
    let last_start = bytes.len() - needle.len();
    for index in 0..=last_start {
        let byte = bytes[index];
        let end = index + needle.len();
        let starts_match = byte == first_lower || byte == first_upper;
        let rest_matches = starts_match && bytes[index + 1..end].eq_ignore_ascii_case(rest);
        if rest_matches && haystack.is_char_boundary(index) && haystack.is_char_boundary(end) {
            return Some((index, end));
        }
    }

    None
}

/// Unicode case-insensitive substring span finder mapping back to valid UTF-8 byte offsets in `haystack`.
fn find_unicode_fold(haystack: &str, lower_needle: &str) -> Option<(usize, usize)> {
    if lower_needle.is_empty() {
        return None;
    }

    let lower_haystack = haystack.to_lowercase();
    let lower_pos = lower_haystack.find(lower_needle)?;
    let prefix_chars = lower_haystack[..lower_pos].chars().count();
    let match_chars = lower_needle.chars().count();
    let start = haystack.char_indices().nth(prefix_chars).map_or(0, |(idx, _)| idx);
    let end =
        haystack.char_indices().nth(prefix_chars.saturating_add(match_chars)).map_or(haystack.len(), |(idx, _)| idx);

    Some((start, end))
}

/// Zero-allocation ASCII case-insensitive substring search where `needle` is already lowercased ASCII.
fn contains_ascii_fold(haystack: &[u8], needle: &[u8]) -> bool {
    let Some((&first_lower, rest)) = needle.split_first() else {
        return true;
    };
    if haystack.len() < needle.len() {
        return false;
    }

    let first_upper = first_lower.to_ascii_uppercase();
    let last_start = haystack.len() - needle.len();
    let mut index = 0;

    while index <= last_start {
        let byte = haystack[index];
        let starts_match = byte == first_lower || byte == first_upper;
        if starts_match && haystack[index + 1..index + needle.len()].eq_ignore_ascii_case(rest) {
            return true;
        }
        index += 1;
    }

    false
}

/// Shared scan accumulator driving both WASI [`SearchTree`] and native [`search_tree_in_vault`].
struct ScanAccumulator {
    matcher: Matcher,
    context_lines: usize,
    max_matches: usize,
    hits: Vec<SearchMatch>,
    files_searched: u32,
    output_bytes: usize,
    truncated: bool,
}

/// Whether scanning should continue to the next file or stop because a cap was reached.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ScanControl {
    Continue,
    Stop,
}

impl ScanAccumulator {
    fn from_input(input: &SearchTreeInput) -> Result<Self, FaultError> {
        let matcher =
            Matcher::compile(&input.query, input.regex.unwrap_or(false), input.case_insensitive.unwrap_or(false))?;
        let context_lines = usize::try_from(input.context_lines.unwrap_or(0).min(MAX_CONTEXT_LINES)).unwrap_or(0);
        let max_matches =
            usize::try_from(input.max_matches.unwrap_or(DEFAULT_MAX_MATCHES).clamp(1, MAX_ALLOWED_MATCHES))
                .unwrap_or(50);

        Ok(Self {
            matcher,
            context_lines,
            max_matches,
            hits: Vec::new(),
            files_searched: 0,
            output_bytes: 0,
            truncated: false,
        })
    }

    fn scan_blob(&mut self, file_path: &TreePath, blob: &Blob) -> ScanControl {
        let Some(source) = text_blob(blob) else {
            return ScanControl::Continue;
        };
        self.files_searched = self.files_searched.saturating_add(1);
        if !self.matcher.may_match_file(source) {
            return ScanControl::Continue;
        }

        // Only allocate `Vec<LineSpan>` if `context_lines > 0` and this file actually yields a match.
        let mut cached_spans = None;
        for (line_no, line_text) in iter_lines(source) {
            if !self.matcher.is_match(line_text) {
                continue;
            }
            let (before, after) = if self.context_lines > 0 {
                let spans = cached_spans.get_or_insert_with(|| line_spans(source));
                let index = usize::try_from(line_no - 1).unwrap_or(0);
                let start = index.saturating_sub(self.context_lines);
                let end = (index + 1 + self.context_lines).min(spans.len());
                let before = spans[start..index]
                    .iter()
                    .map(|ctx| Str::from_owned(format!("{} | {}", ctx.number, ctx.text(source))))
                    .collect();
                let after = spans[index + 1..end]
                    .iter()
                    .map(|ctx| Str::from_owned(format!("{} | {}", ctx.number, ctx.text(source))))
                    .collect();
                (before, after)
            } else {
                (Vec::new(), Vec::new())
            };

            let entry_bytes = file_path.len()
                + line_text.len()
                + before.iter().map(|s| s.len() + 4).sum::<usize>()
                + after.iter().map(|s| s.len() + 4).sum::<usize>()
                + 64;
            if !self.hits.is_empty() && self.output_bytes + entry_bytes > MAX_OUTPUT_BYTES {
                self.truncated = true;
                return ScanControl::Stop;
            }

            self.output_bytes += entry_bytes;
            self.hits.push(SearchMatch {
                path: file_path.clone(),
                line: line_no,
                text: Str::copy_str(line_text),
                before,
                after,
            });
            if self.hits.len() >= self.max_matches {
                self.truncated = true;
                return ScanControl::Stop;
            }
        }

        ScanControl::Continue
    }

    fn finish(self) -> SearchTreeOutput {
        SearchTreeOutput { matches: self.hits, files_searched: self.files_searched, truncated: self.truncated }
    }
}

/// Searches UTF-8 files in a tree for a literal string or regular expression (ADR-0068 §6).
///
/// Walks directories a level at a time, prunes candidates by `path` and `glob` before reading blobs, fetches blobs in
/// bounded batches, skips binary/oversized files cleanly, and short-circuits immediately once `max_matches` or the
/// output byte cap is reached.
#[derive(Debug, Clone, Copy, Default)]
pub struct SearchTree;

impl Program for SearchTree {
    const NAME: ProgramName = ProgramName::new("bloomery.tree.search_tree");
    const DOC: &'static str = "Search UTF-8 files by literal (`regex: false`) or regex (`regex: true`). Optional                                `path`, `glob` (`*.rs`), `case_insensitive`, `context_lines` (0..=5), `max_matches`                                (default 50, max 200).";

    type Mode = Pure;
    type Input = SearchTreeInput;
    type Result = SearchTreeOutput;

    async fn run(&self, input: &SearchTreeInput, env: &mut Env) -> Result<SearchTreeOutput, FaultError> {
        let mut scan = ScanAccumulator::from_input(input)?;
        let glob = input.glob.as_deref();
        let candidates = collect_candidates(env, input.tree, input.path.as_ref(), glob).await?;

        'batches: for chunk in candidates.chunks(BLOB_BATCH_SIZE) {
            let refs: Vec<Ref<Blob>> = chunk.iter().map(|(_, blob)| *blob).collect();
            let blobs = env.read_all(&refs).await;

            for ((file_path, _), blob_result) in chunk.iter().zip(blobs) {
                let blob = blob_result?;
                if scan.scan_blob(file_path, &blob) == ScanControl::Stop {
                    break 'batches;
                }
            }
        }

        Ok(scan.finish())
    }
}

/// Searches UTF-8 files in a Merkle tree directly against a host [`Vault`] without WASM round-trips, guaranteeing
/// identical semantics to [`SearchTree`].
#[cfg(feature = "vault")]
pub async fn search_tree_in_vault(vault: &dyn Vault, input: &SearchTreeInput) -> Result<SearchTreeOutput, FaultError> {
    let mut scan = ScanAccumulator::from_input(input)?;
    let glob = input.glob.as_deref();
    let candidates = collect_candidates_in_vault(vault, input.tree, input.path.as_ref(), glob).await?;

    'batches: for chunk in candidates.chunks(VAULT_BLOB_BATCH_SIZE) {
        let digests = chunk.iter().map(|(_, blob)| blob.digest()).collect();
        let found = vault
            .read_artifacts(digests)
            .await
            .map_err(|_| FaultError::new(Str::from_static("failed to read blobs from vault")))?;
        if found.len() != chunk.len() {
            return Err(FaultError::new(Str::from_static("vault returned mismatched blob count")));
        }

        for ((file_path, blob_ref), entry) in chunk.iter().zip(found) {
            let blob: Blob = decode_vault_entry(blob_ref.digest(), entry)?;
            if scan.scan_blob(file_path, &blob) == ScanControl::Stop {
                break 'batches;
            }
        }
    }

    Ok(scan.finish())
}

/// In-memory cache of directory [`Tree`] nodes read directly from [`Vault`] during one native search.
#[cfg(feature = "vault")]
struct VaultTrees {
    trees: BTreeMap<Ref<Tree>, Tree>,
}

#[cfg(feature = "vault")]
impl VaultTrees {
    const fn new() -> Self {
        Self { trees: BTreeMap::new() }
    }

    async fn fetch(&mut self, vault: &dyn Vault, reference: Ref<Tree>) -> Result<(), FaultError> {
        if self.trees.contains_key(&reference) {
            return Ok(());
        }

        let found = vault
            .read_artifact(reference.digest())
            .await
            .map_err(|_| FaultError::new(Str::from_static("failed to read tree from vault")))?;
        let tree: Tree = decode_vault_entry(reference.digest(), found)?;
        self.trees.insert(reference, tree);

        Ok(())
    }

    async fn fetch_all(
        &mut self,
        vault: &dyn Vault,
        references: impl IntoIterator<Item = Ref<Tree>>,
    ) -> Result<(), FaultError> {
        let mut missing = Vec::new();
        for reference in references {
            if !self.trees.contains_key(&reference) && !missing.contains(&reference) {
                missing.push(reference);
            }
        }
        if missing.is_empty() {
            return Ok(());
        }

        let digests = missing.iter().map(Ref::digest).collect();
        let found = vault
            .read_artifacts(digests)
            .await
            .map_err(|_| FaultError::new(Str::from_static("failed to read trees from vault")))?;
        if found.len() != missing.len() {
            return Err(FaultError::new(Str::from_static("vault returned mismatched tree count")));
        }

        for (reference, entry) in missing.into_iter().zip(found) {
            let tree: Tree = decode_vault_entry(reference.digest(), entry)?;
            self.trees.insert(reference, tree);
        }

        Ok(())
    }

    async fn fetch_path(
        &mut self,
        vault: &dyn Vault,
        root: Ref<Tree>,
        path: Option<&TreePath>,
    ) -> Result<(), FaultError> {
        let mut names = path.into_iter().flat_map(TreePath::names);
        let mut next = Some(root);
        while let Some(tree) = next {
            self.fetch(vault, tree).await?;
            next = self
                .trees
                .get(&tree)
                .and_then(|fetched| names.next().and_then(|name| fetched.get(&name).and_then(Node::readable_tree)));
        }

        Ok(())
    }
}

#[cfg(feature = "vault")]
impl TreeRead for VaultTrees {
    type Error = MemoryError;

    fn read_tree(&self, reference: Ref<Tree>) -> Result<Tree, Self::Error> {
        self.trees.get(&reference).cloned().ok_or_else(|| MemoryError::Missing { digest: reference.digest() })
    }
}

/// Verifies a `Vault` artifact entry against `digest` and `T::ID`, then decodes `T`.
#[cfg(feature = "vault")]
fn decode_vault_entry<T: Kind + Plain>(digest: aethereal_data::Digest, found: Found<Stored>) -> Result<T, FaultError> {
    let stored = match found {
        Found::Found(stored) => stored,
        Found::Missing => return Err(FaultError::new(text!("missing artifact {digest} in vault"))),
    };
    let payload = verify_framed(&stored.framed, digest, T::KEY, KindId::of::<T>())
        .map_err(|_| FaultError::new(text!("corrupt or mismatched artifact {digest} in vault")))?;

    from_bytes::<T>(payload, &mut Budget::new(VAULT_DECODE_BUDGET_BYTES))
        .map_err(|error| FaultError::new(text!("failed to decode vault artifact {digest}: {error}")))
}

/// Walks the Merkle tree in `vault` under `scope`, returning all candidate `(path, blob)` files matching `glob` in
/// deterministic path order.
#[cfg(feature = "vault")]
async fn collect_candidates_in_vault(
    vault: &dyn Vault,
    root: Ref<Tree>,
    scope: Option<&TreePath>,
    glob: Option<&str>,
) -> Result<Vec<(TreePath, Ref<Blob>)>, FaultError> {
    let mut fetched = VaultTrees::new();
    let mut candidates = Vec::new();
    let mut level: Vec<(Option<TreePath>, Ref<Tree>)> = Vec::new();

    if let Some(target_path) = scope {
        fetched.fetch_path(vault, root, target_path.parent().as_ref()).await?;
        match lookup(&fetched, root, target_path).map_err(fault)? {
            None => return Err(fault(format_args!("nothing is at {target_path}"))),
            Some(Node::File(blob) | Node::Executable(blob)) => {
                if glob.is_none_or(|pattern| matches_glob(pattern, target_path)) {
                    candidates.push((target_path.clone(), blob));
                }
                return Ok(candidates);
            }
            Some(Node::Symlink(target)) => {
                return Err(fault(format_args!("{target_path} is a symbolic link to {target}")));
            }
            Some(Node::Directory(dir)) => {
                fetched.fetch(vault, dir).await?;
                level.push((Some(target_path.clone()), dir));
            }
            Some(Node::Link(link)) => match link.target {
                LinkTarget::Blob(blob) => {
                    if glob.is_none_or(|pattern| matches_glob(pattern, target_path)) {
                        candidates.push((target_path.clone(), blob));
                    }
                    return Ok(candidates);
                }
                LinkTarget::Tree(dir) => {
                    fetched.fetch(vault, dir).await?;
                    level.push((Some(target_path.clone()), dir));
                }
            },
        }
    } else {
        fetched.fetch(vault, root).await?;
        let _ = list(&fetched, root, None).map_err(fault)?;
        level.push((None, root));
    }

    while !level.is_empty() {
        let mut next_dirs = Vec::new();
        for (dir_path, dir_ref) in level {
            let directory = fetched.read_tree(dir_ref).map_err(fault)?;
            for (name, node) in directory.entries {
                let entry_path = child::<MemoryError>(dir_path.as_ref(), &name).map_err(fault)?;
                match node {
                    Node::File(blob) | Node::Executable(blob) => {
                        if glob.is_none_or(|pattern| matches_glob(pattern, &entry_path)) {
                            candidates.push((entry_path, blob));
                        }
                    }
                    Node::Directory(sub) => next_dirs.push((Some(entry_path), sub)),
                    Node::Link(link) => match link.target {
                        LinkTarget::Blob(blob) => {
                            if glob.is_none_or(|pattern| matches_glob(pattern, &entry_path)) {
                                candidates.push((entry_path, blob));
                            }
                        }
                        LinkTarget::Tree(sub) => next_dirs.push((Some(entry_path), sub)),
                    },
                    Node::Symlink(_) => {}
                }
            }
        }
        if !next_dirs.is_empty() {
            fetched.fetch_all(vault, next_dirs.iter().map(|(_, sub)| *sub)).await?;
        }
        level = next_dirs;
    }

    candidates.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    Ok(candidates)
}

/// Walks the Merkle tree under `scope`, returning all candidate `(path, blob)` files matching `glob` in path order.
async fn collect_candidates(
    env: &mut Env,
    root: Ref<Tree>,
    scope: Option<&TreePath>,
    glob: Option<&str>,
) -> Result<Vec<(TreePath, Ref<Blob>)>, FaultError> {
    let mut fetched = Fetched::new();
    let mut candidates = Vec::new();
    let mut level: Vec<(Option<TreePath>, Ref<Tree>)> = Vec::new();

    if let Some(target_path) = scope {
        fetched.fetch_path(env, root, target_path.parent().as_ref()).await?;
        match lookup(&fetched, root, target_path).map_err(fault)? {
            None => return Err(fault(format_args!("nothing is at {target_path}"))),
            Some(Node::File(blob) | Node::Executable(blob)) => {
                if glob.is_none_or(|pattern| matches_glob(pattern, target_path)) {
                    candidates.push((target_path.clone(), blob));
                }
                return Ok(candidates);
            }
            Some(Node::Symlink(target)) => {
                return Err(fault(format_args!("{target_path} is a symbolic link to {target}")));
            }
            Some(Node::Directory(dir)) => {
                fetched.fetch(env, dir).await?;
                level.push((Some(target_path.clone()), dir));
            }
            Some(Node::Link(link)) => match link.target {
                LinkTarget::Blob(blob) => {
                    if glob.is_none_or(|pattern| matches_glob(pattern, target_path)) {
                        candidates.push((target_path.clone(), blob));
                    }
                    return Ok(candidates);
                }
                LinkTarget::Tree(dir) => {
                    fetched.fetch(env, dir).await?;
                    level.push((Some(target_path.clone()), dir));
                }
            },
        }
    } else {
        fetched.fetch(env, root).await?;
        let _ = list(&fetched, root, None).map_err(fault)?;
        level.push((None, root));
    }

    while !level.is_empty() {
        let mut next_dirs = Vec::new();
        for (dir_path, dir_ref) in level {
            let directory = fetched.read_tree(dir_ref).map_err(fault)?;
            for (name, node) in directory.entries {
                let entry_path = child::<MemoryError>(dir_path.as_ref(), &name).map_err(fault)?;
                match node {
                    Node::File(blob) | Node::Executable(blob) => {
                        if glob.is_none_or(|pattern| matches_glob(pattern, &entry_path)) {
                            candidates.push((entry_path, blob));
                        }
                    }
                    Node::Directory(sub) => next_dirs.push((Some(entry_path), sub)),
                    Node::Link(link) => match link.target {
                        LinkTarget::Blob(blob) => {
                            if glob.is_none_or(|pattern| matches_glob(pattern, &entry_path)) {
                                candidates.push((entry_path, blob));
                            }
                        }
                        LinkTarget::Tree(sub) => next_dirs.push((Some(entry_path), sub)),
                    },
                    Node::Symlink(_) => {}
                }
            }
        }
        if !next_dirs.is_empty() {
            fetched.fetch_all(env, next_dirs.iter().map(|(_, sub)| *sub)).await?;
        }
        level = next_dirs;
    }

    candidates.sort_unstable_by(|left, right| left.0.cmp(&right.0));
    Ok(candidates)
}
