//! Read-only `diff_branch` state machine for [`SourceTools`] (Bloomery ADR-0006 Phase 2B).
//!
//! Walks two Merkle trees (`base`, defaulting to `engine/main`, and `branch`) through `Journal::ReadArtifact`,
//! skipping equal subtrees without reading them, then computes unified diffs for changed UTF-8 files without ever
//! mutating any head or appending to the journal.
//!
//! An answer lists a bounded number of files, each with a bounded number of patch lines, as only the files it lists
//! have their contents read; it says how much of each it left out (ADR-0037), and [`DiffScope`] is how a call goes on.

use super::{Cache, Next, Reading, SourceTools, Wanted, answered, head};
use aethereal_actor::{Fault, Turn, path};
use aethereal_bloomery_journal::{Blob, Journal, ReadArtifact, Ref, Symbol};
use aethereal_bloomery_stage::{BranchDiff, BranchDiffFile, BranchDiffStatus, DiffBranch};
use aethereal_bloomery_tree::programs::unified_diff;
use aethereal_bloomery_tree::{LinkTarget, Node, Tree, TreeChange, TreeError, TreePath, TreeRead, diff};
use aethereal_bloomery_views::{BranchHead, BranchSnapshot};
use aethereal_data::{Plain, Str, text};
use core::mem;
use core::str;
use std::collections::BTreeSet;

/// The most changed files one `diff_branch` answer lists, and how many it does when no `limit` is given.
const MAX_DIFF_FILES: u32 = 64;

/// The most patch lines of each file an answer that lists files holds.
const MAX_DIFF_LINES_PER_FILE: usize = 400;

/// Maximum blob size in bytes examined as UTF-8 text.
const MAX_TEXT_BLOB_BYTES: usize = 512 * 1024;

/// State held while reading trees for `diff_branch`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct DiffTreesFetching {
    branch: BranchHead,
    base: BranchHead,
    cache: Cache,
}

/// State held while reading changed file blobs for `diff_branch`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub struct DiffBlobsFetching {
    branch: BranchHead,
    base: BranchHead,
    selected: Selected,
    cache: Cache,
}

/// Which of the changed files a call answers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum DiffScope {
    /// The first `limit` of those past `after`, or of all of them when none is given, each with the start of its patch.
    Listed { after: Option<TreePath>, limit: u32 },
    /// The one at a path, with its whole patch.
    Whole(TreePath),
}

impl DiffScope {
    /// What `request` asks for, or why it asks for nothing that can be answered.
    pub fn of(request: &DiffBranch) -> Result<Self, Str> {
        let Some(path) = &request.path else {
            let after = request.after.as_ref().map(tree_path).transpose()?;
            return Ok(Self::Listed { after, limit: request.limit.unwrap_or(MAX_DIFF_FILES).min(MAX_DIFF_FILES) });
        };
        if request.limit.is_some() || request.after.is_some() {
            return Err(text!("`path` asks for one file's whole diff, so it is not given with `limit` or `after`"));
        }

        tree_path(path).map(Self::Whole)
    }

    /// Those of `changes`, in the canonical order [`diff`] tells them in, that the call answers.
    fn select(&self, mut changes: Vec<TreeChange>) -> Result<Selected, Str> {
        let total = count(changes.len());
        match self {
            Self::Listed { after, limit } => {
                if let Some(after) = after {
                    changes.drain(..changes.partition_point(|change| change.path() <= after));
                }
                let limit = usize::try_from(*limit).unwrap_or(usize::MAX);
                let omitted = count(changes.len().saturating_sub(limit));
                changes.truncate(limit);

                Ok(Selected { changes, changed: total, omitted })
            }
            Self::Whole(path) => {
                changes.retain(|change| change.path() == path);
                if changes.is_empty() {
                    return Err(text!(
                        "`{path}` is not among the {total} changed files: call without `path` to list them"
                    ));
                }

                Ok(Selected { changes, changed: total, omitted: 0 })
            }
        }
    }

    /// The most patch lines of each file the call answers.
    const fn most_patch_lines(&self) -> usize {
        match self {
            Self::Listed { .. } => MAX_DIFF_LINES_PER_FILE,
            Self::Whole(_) => usize::MAX,
        }
    }
}

/// The changes a call answers, and how many it does not.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
struct Selected {
    changes: Vec<TreeChange>,
    /// How many there are in all.
    changed: u32,
    /// How many past the last of `changes` were left out.
    omitted: u32,
}

/// The path `text`, or why it is none.
fn tree_path(text: &Str) -> Result<TreePath, Str> {
    TreePath::from_text(text.clone()).map_err(|error| text!("`{text}` is no path in a tree: {error}"))
}

/// `length` as an answer tells it.
fn count(length: usize) -> u32 {
    u32::try_from(length).unwrap_or(u32::MAX)
}

/// Asynchronous read-only state machine for `diff_branch`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum DiffStage {
    /// Waiting for `BranchView`.
    Heads,
    /// Reading differing directory trees between `base` and `branch`.
    Trees(Box<DiffTreesFetching>),
    /// Reading changed file blobs to compute unified line diffs.
    Blobs(Box<DiffBlobsFetching>),
}

impl DiffStage {
    /// Returns the artifact cache while reads are in flight.
    pub fn cache_mut(&mut self) -> Option<&mut Cache> {
        match self {
            Self::Trees(fetching) => Some(&mut fetching.cache),
            Self::Blobs(fetching) => Some(&mut fetching.cache),
            Self::Heads => None,
        }
    }
}

/// Starts `diff_branch` once `BranchView` answered the current heads.
pub fn start_diff(branch: Symbol, base: Symbol, heads: &BranchSnapshot) -> Result<DiffStage, Str> {
    let branch_head = head(heads, branch)?;
    let base_head = head(heads, base)?;
    Ok(DiffStage::Trees(Box::new(DiffTreesFetching { branch: branch_head, base: base_head, cache: Cache::default() })))
}

/// Steps the read-only `diff_branch` state machine once pending artifact reads have settled.
pub fn step_diff(
    stage: &mut DiffStage,
    scope: &DiffScope,
    call: u64,
    turn: &mut Turn<'_, SourceTools>,
) -> Result<Next, Fault> {
    match stage {
        DiffStage::Heads => Ok(Next::Wait),
        DiffStage::Trees(fetching) => {
            let missing = collect_missing_trees(&fetching.cache, fetching.base.tree, fetching.branch.tree);
            if !missing.is_empty() {
                ask_trees(&mut fetching.cache, &missing, call, turn)?;
                return Ok(Next::Wait);
            }
            let changes = match diff(&fetching.cache, fetching.base.tree, fetching.branch.tree) {
                Ok(changes) => changes,
                Err(TreeError::Store(err)) => {
                    return Ok(Next::Refuse(text!("could not read branch tree: {err}")));
                }
                Err(err) => {
                    return Ok(Next::Refuse(text!("could not diff branch trees: {err}")));
                }
            };
            let selected = match scope.select(changes) {
                Ok(selected) => selected,
                Err(why) => return Ok(Next::Refuse(why)),
            };
            let blob_refs = collect_needed_blobs(&fetching.cache, &selected.changes);
            let branch = fetching.branch;
            let base = fetching.base;
            let mut cache = mem::take(&mut fetching.cache);
            if !blob_refs.is_empty() {
                ask_blobs(&mut cache, &blob_refs, call, turn)?;
                *stage = DiffStage::Blobs(Box::new(DiffBlobsFetching { branch, base, selected, cache }));
                return Ok(Next::Wait);
            }
            Ok(diffed(branch, base, &selected, scope, &cache))
        }
        DiffStage::Blobs(fetching) => {
            Ok(diffed(fetching.branch, fetching.base, &fetching.selected, scope, &fetching.cache))
        }
    }
}

/// A call answered with the diff of `selected`, every file of which `cache` holds.
fn diffed(branch: BranchHead, base: BranchHead, selected: &Selected, scope: &DiffScope, cache: &Cache) -> Next {
    build_branch_diff(branch, base, selected, scope, cache).map_or_else(Next::Refuse, |diff| answered(&diff))
}

fn read_or_mark_missing(cache: &Cache, tree_ref: Option<Ref<Tree>>, missing: &mut BTreeSet<Ref<Tree>>) -> Option<Tree> {
    let reference = tree_ref?;
    cache.read_tree(reference).map_or_else(
        |_| {
            missing.insert(reference);
            None
        },
        Some,
    )
}

fn collect_missing_trees(cache: &Cache, from: Ref<Tree>, to: Ref<Tree>) -> Vec<Ref<Tree>> {
    let mut missing = BTreeSet::new();
    let mut stack = vec![(Some(from), Some(to))];
    while let Some((left, right)) = stack.pop() {
        if left == right {
            continue;
        }
        let left_tree = read_or_mark_missing(cache, left, &mut missing);
        let right_tree = read_or_mark_missing(cache, right, &mut missing);
        if (left.is_some() && left_tree.is_none()) || (right.is_some() && right_tree.is_none()) {
            continue;
        }
        match (left_tree, right_tree) {
            (Some(a), Some(b)) => {
                for (name, node_a) in &a.entries {
                    match (node_a, b.entries.get(name)) {
                        (Node::Directory(dir_a), Some(Node::Directory(dir_b))) if dir_a != dir_b => {
                            stack.push((Some(*dir_a), Some(*dir_b)));
                        }
                        (Node::Directory(dir_a), None) => stack.push((Some(*dir_a), None)),
                        (Node::Directory(dir_a), Some(other)) if !matches!(other, Node::Directory(_)) => {
                            stack.push((Some(*dir_a), None));
                        }
                        _ => {}
                    }
                }
                for (name, node_b) in &b.entries {
                    match (a.entries.get(name), node_b) {
                        (None, Node::Directory(dir_b)) => stack.push((None, Some(*dir_b))),
                        (Some(other), Node::Directory(dir_b)) if !matches!(other, Node::Directory(_)) => {
                            stack.push((None, Some(*dir_b)));
                        }
                        _ => {}
                    }
                }
            }
            (Some(a), None) => {
                for node in a.entries.values() {
                    if let Node::Directory(dir) = node {
                        stack.push((Some(*dir), None));
                    }
                }
            }
            (None, Some(b)) => {
                for node in b.entries.values() {
                    if let Node::Directory(dir) = node {
                        stack.push((None, Some(*dir)));
                    }
                }
            }
            (None, None) => {}
        }
    }
    missing.into_iter().collect()
}

fn ask_trees(cache: &mut Cache, trees: &[Ref<Tree>], call: u64, turn: &mut Turn<'_, SourceTools>) -> Result<(), Fault> {
    for &tree in trees {
        if cache.has_tree(tree) {
            continue;
        }
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: tree.digest() }, &Reading { call, wanted: Wanted::Tree(tree) })?;
        cache.asked();
    }
    Ok(())
}

fn collect_needed_blobs(cache: &Cache, changes: &[TreeChange]) -> Vec<Ref<Blob>> {
    let mut needed = BTreeSet::new();
    for change in changes {
        match change {
            TreeChange::Added { node, .. } | TreeChange::Removed { node, .. } => {
                if let Some(blob) = node.blob() {
                    if !cache.has_blob(blob) {
                        needed.insert(blob);
                    }
                }
            }
            TreeChange::Modified { from, to, .. } => {
                if let Some(blob) = from.blob() {
                    if !cache.has_blob(blob) {
                        needed.insert(blob);
                    }
                }
                if let Some(blob) = to.blob() {
                    if !cache.has_blob(blob) {
                        needed.insert(blob);
                    }
                }
            }
        }
    }
    needed.into_iter().collect()
}

fn ask_blobs(cache: &mut Cache, blobs: &[Ref<Blob>], call: u64, turn: &mut Turn<'_, SourceTools>) -> Result<(), Fault> {
    for &blob in blobs {
        if cache.has_blob(blob) {
            continue;
        }
        turn.to(path::<Journal>(()))
            .ask(&ReadArtifact { digest: blob.digest() }, &Reading { call, wanted: Wanted::Blob(blob) })?;
        cache.asked();
    }
    Ok(())
}

/// One side of a changed entry, as its line diff reads it.
enum Side<'c> {
    /// Nothing is there: the entry was added or removed.
    Absent,
    /// A file of text.
    Text(&'c str),
    /// A file no line diff is made of, and what it is.
    Undiffed(Str),
    /// No file, and what it is.
    Other(Str),
}

impl<'c> Side<'c> {
    /// The side `node` is, its bytes read from `cache`, or why they do not read.
    fn of(node: &Node, cache: &'c Cache) -> Result<Self, Str> {
        match node {
            Node::File(blob) | Node::Executable(blob) => Self::file(*blob, cache),
            Node::Symlink(target) => Ok(Self::Other(text!("a symlink to `{target}`"))),
            Node::Directory(_) => Ok(Self::Other(text!("a directory"))),
            Node::Link(link) => {
                let pinned = match link.target {
                    LinkTarget::Tree(tree) => tree.digest(),
                    LinkTarget::Blob(blob) => blob.digest(),
                };
                Ok(Self::Other(text!("a link to `{}` at {pinned}", link.head)))
            }
        }
    }

    /// The side the file `blob` is. A file that was not read is an error, never told as one that is binary.
    fn file(blob: Ref<Blob>, cache: &'c Cache) -> Result<Self, Str> {
        let Some(Blob(bytes)) = cache.blob(blob) else {
            return Err(text!("could not read the changed file {}", blob.digest()));
        };
        let length = bytes.len();
        if length > MAX_TEXT_BLOB_BYTES {
            return Ok(Self::Undiffed(text!(
                "a file of {length} bytes, past the {MAX_TEXT_BLOB_BYTES} a line diff is made of"
            )));
        }

        let side = match str::from_utf8(bytes) {
            Ok(text) if !text.contains('\0') => Self::Text(text),
            _ => Self::Undiffed(text!("a binary file of {length} bytes")),
        };

        Ok(side)
    }

    /// The text its lines are read from, none of them when it is no file: `None` when no line diff is made of it.
    const fn lines(&self) -> Option<&'c str> {
        match self {
            Self::Text(text) => Some(text),
            Self::Absent | Self::Other(_) => Some(""),
            Self::Undiffed(_) => None,
        }
    }

    /// What it is, when its lines do not show it.
    const fn note(&self) -> Option<&Str> {
        match self {
            Self::Undiffed(what) | Self::Other(what) => Some(what),
            Self::Absent | Self::Text(_) => None,
        }
    }
}

/// The diff of one changed entry, with at most `most_lines` lines of its patch, or why it could not be read.
fn diff_file(change: &TreeChange, most_lines: usize, cache: &Cache) -> Result<BranchDiffFile, Str> {
    let path = Str::copy_str(change.path().as_str());
    let (status, base, branch) = match change {
        TreeChange::Added { node, .. } => (BranchDiffStatus::Added, Side::Absent, Side::of(node, cache)?),
        TreeChange::Removed { node, .. } => (BranchDiffStatus::Removed, Side::of(node, cache)?, Side::Absent),
        TreeChange::Modified { from, to, .. } => {
            let status = match (from.blob(), to.blob()) {
                (Some(_), Some(_)) => BranchDiffStatus::Modified,
                _ => BranchDiffStatus::TypeChanged,
            };
            (status, Side::of(from, cache)?, Side::of(to, cache)?)
        }
    };

    let mut diff_lines = vec![text!("diff --git a/{path} b/{path}")];
    diff_lines.extend(base.note().map(|what| text!("base is {what}")));
    diff_lines.extend(branch.note().map(|what| text!("branch is {what}")));
    let Some((base_text, branch_text)) = base.lines().zip(branch.lines()) else {
        return Ok(BranchDiffFile { path, status, added_lines: 0, removed_lines: 0, diff_lines, omitted_lines: 0 });
    };

    let unified = unified_diff(base_text, branch_text, 3);
    let base_header = if status == BranchDiffStatus::Added {
        text!("--- /dev/null")
    } else {
        text!("--- a/{path}")
    };
    let branch_header = if status == BranchDiffStatus::Removed {
        text!("+++ /dev/null")
    } else {
        text!("+++ b/{path}")
    };
    diff_lines.extend([base_header, branch_header]);
    diff_lines.extend(unified.patch.lines().take(most_lines).map(Str::copy_str));
    let omitted_lines = count(unified.patch.lines().count().saturating_sub(most_lines));

    Ok(BranchDiffFile {
        path,
        status,
        added_lines: unified.added_lines,
        removed_lines: unified.removed_lines,
        diff_lines,
        omitted_lines,
    })
}

/// The answer that lists `selected`, or why one of its files could not be read.
fn build_branch_diff(
    branch: BranchHead,
    base: BranchHead,
    selected: &Selected,
    scope: &DiffScope,
    cache: &Cache,
) -> Result<BranchDiff, Str> {
    let most_lines = scope.most_patch_lines();
    let files = selected
        .changes
        .iter()
        .map(|change| diff_file(change, most_lines, cache))
        .collect::<Result<Vec<BranchDiffFile>, Str>>()?;
    let listed_added = files.iter().fold(0_u32, |total, file| total.saturating_add(file.added_lines));
    let listed_removed = files.iter().fold(0_u32, |total, file| total.saturating_add(file.removed_lines));

    Ok(BranchDiff {
        branch: Str::copy_str(branch.head.as_str()),
        base: Str::copy_str(base.head.as_str()),
        files,
        changed: selected.changed,
        omitted: selected.omitted,
        listed_added,
        listed_removed,
    })
}

#[cfg(test)]
mod tests {
    use super::{Cache, DiffScope, MAX_DIFF_FILES, MAX_TEXT_BLOB_BYTES, build_branch_diff};
    use aethereal_bloomery_journal::{Batch, Blob, Ref, Symbol};
    use aethereal_bloomery_stage::{BranchDiff, BranchDiffFile, DiffBranch};
    use aethereal_bloomery_tree::{Commit, Name, Node, SymlinkTarget, Tree, TreeWrite, diff};
    use aethereal_bloomery_views::BranchHead;
    use aethereal_data::{Str, text};
    use std::collections::BTreeMap;

    /// Two branches' trees and their files, as the journal answered them.
    #[derive(Default)]
    struct Branches {
        cache: Cache,
        base: BTreeMap<Name, Node>,
        branch: BTreeMap<Name, Node>,
    }

    impl Branches {
        /// A file `bytes`, read.
        fn file(&mut self, bytes: &[u8]) -> Node {
            let file = Blob(bytes.to_vec());
            let reference = Batch::new().stage(&file).expect("a blob stages");
            self.cache.keep_blob(reference, file);
            Node::File(reference)
        }

        /// Adds the entry `name` to the branch.
        fn add(&mut self, name: &str, node: Node) {
            self.branch.insert(Name::parse(name).expect("a name"), node);
        }

        /// Adds the entry `name` to the base.
        fn had(&mut self, name: &str, node: Node) {
            self.base.insert(Name::parse(name).expect("a name"), node);
        }

        /// What `request` is answered.
        fn answer(&mut self, request: &DiffBranch) -> Result<BranchDiff, Str> {
            let base = self.cache.write_tree(&Tree::new(self.base.clone())).expect("a tree is written");
            let branch = self.cache.write_tree(&Tree::new(self.branch.clone())).expect("a tree is written");
            let scope = DiffScope::of(request)?;
            let changes = diff(&self.cache, base, branch).expect("the trees read");
            let selected = scope.select(changes)?;

            build_branch_diff(head("branch/work", branch), head("engine/main", base), &selected, &scope, &self.cache)
        }
    }

    /// The head `symbol` at a commit of `tree`.
    fn head(symbol: &'static str, tree: Ref<Tree>) -> BranchHead {
        let commit = Commit { tree, parents: Vec::new(), message: text!("work"), author: None };
        let commit = Batch::new().stage(&commit).expect("a commit stages");

        BranchHead { head: Symbol::new(symbol), commit, tree }
    }

    /// The paths `diff` lists.
    fn paths(diff: &BranchDiff) -> Vec<Str> {
        diff.files.iter().map(|file| file.path.clone()).collect()
    }

    #[test]
    fn a_diff_of_more_files_than_it_lists_says_how_many_it_left_out_and_goes_on_to_them() {
        // Catches a branch of more changed files than one answer lists reviewed as if the files listed were all of
        // them, and a next page that skips or repeats a file.
        let mut branches = Branches::default();
        let names: Vec<Str> = (0..=MAX_DIFF_FILES + 1).map(|index| text!("{index:03}.rs")).collect();
        for name in &names {
            let file = branches.file(b"one\ntwo\n");
            branches.add(name, file);
        }
        let (listed, left) = names.split_at(names.len() - 2);

        let first = branches.answer(&DiffBranch::default()).expect("the branch diffs");
        assert_eq!(paths(&first), listed);
        assert_eq!((first.changed, first.omitted), (MAX_DIFF_FILES + 2, 2));
        assert_eq!(first.listed_added, 2 * MAX_DIFF_FILES, "the totals cover the files listed");

        let rest = DiffBranch { after: listed.last().cloned(), ..DiffBranch::default() };
        let rest = branches.answer(&rest).expect("the branch diffs");
        assert_eq!(paths(&rest), left);
        assert_eq!((rest.changed, rest.omitted), (MAX_DIFF_FILES + 2, 0));

        let one = DiffBranch { limit: Some(1), ..DiffBranch::default() };
        assert_eq!(branches.answer(&one).expect("the branch diffs").omitted, MAX_DIFF_FILES + 1);
    }

    #[test]
    fn a_long_patch_says_how_many_lines_it_left_out_and_its_path_reads_it_whole() {
        // Catches the lines of a file past the first few hundred cut without a word, and no way to read them.
        let mut branches = Branches::default();
        let long: Vec<u8> = (0..1000).flat_map(|line| format!("line {line}\n").into_bytes()).collect();
        let long = branches.file(&long);
        let short = branches.file(b"short\n");
        branches.add("long.rs", long);
        branches.add("short.rs", short);

        let listed = branches.answer(&DiffBranch::default()).expect("the branch diffs");
        let [cut, short] = listed.files.as_slice() else {
            panic!("two files are listed: {listed:?}");
        };
        let whole = DiffBranch { path: Some(text!("long.rs")), ..DiffBranch::default() };
        let answer = branches.answer(&whole).expect("the file diffs");
        let [whole] = answer.files.as_slice() else {
            panic!("one file is listed: {answer:?}");
        };

        assert_eq!(short.omitted_lines, 0);
        assert_eq!(cut.added_lines, 1000);
        assert_eq!(whole.omitted_lines, 0);
        assert_eq!(whole.diff_lines.last(), Some(&text!("+line 999")));
        assert_eq!(usize::try_from(cut.omitted_lines), Ok(whole.diff_lines.len() - cut.diff_lines.len()));
        assert_eq!((answer.changed, answer.omitted), (2, 0));
    }

    #[test]
    fn a_path_that_did_not_change_is_refused() {
        // Catches a mistyped path answered as a file with no changes.
        let mut branches = Branches::default();
        let file = branches.file(b"text\n");
        branches.add("lib.rs", file);

        let request = DiffBranch { path: Some(text!("lib.sr")), ..DiffBranch::default() };
        assert!(branches.answer(&request).is_err());
    }

    #[test]
    fn a_path_given_with_a_page_is_refused() {
        // Catches a `limit` or an `after` dropped without a word.
        let request = DiffBranch { path: Some(text!("lib.rs")), limit: Some(2), ..DiffBranch::default() };
        assert!(DiffScope::of(&request).is_err());
    }

    #[test]
    fn a_file_with_no_line_diff_says_what_it_is_and_one_not_read_is_an_error() {
        // Catches a text file past the size bound told as binary, a moved symlink told as no change at all, and a file
        // the journal did not give told as either.
        let mut branches = Branches::default();
        let binary = branches.file(b"\0\x01");
        let large = branches.file("a".repeat(MAX_TEXT_BLOB_BYTES + 1).as_bytes());
        let link = |target| Node::Symlink(SymlinkTarget::parse(target).expect("a target"));
        branches.add("binary", binary);
        branches.add("large", large);
        branches.had("moved", link("old"));
        branches.add("moved", link("new"));

        let answer = branches.answer(&DiffBranch::default()).expect("the branch diffs");
        let told = |file: &BranchDiffFile| file.diff_lines[1..].to_vec();
        let told: Vec<Vec<Str>> = answer.files.iter().map(told).collect();
        assert_eq!(told[0], [text!("branch is a binary file of 2 bytes")]);
        assert_eq!(told[1], [text!("branch is a file of 524289 bytes, past the 524288 a line diff is made of")]);
        assert_eq!(told[2][..2], [text!("base is a symlink to `old`"), text!("branch is a symlink to `new`")]);

        let unread = Batch::new().stage(&Blob(b"unread".to_vec())).expect("a blob stages");
        branches.add("unread", Node::File(unread));
        assert!(branches.answer(&DiffBranch::default()).is_err());
    }
}
