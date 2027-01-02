//! A step of a call over the tree of its branch: what it reads next, what it is answered, or the batch it appends.
//!
//! A step runs the tree crate's own operations over what the call has read. One that meets a tree not yet read stops
//! there, the tree is read, and the step is run again, so no operation is written a second time for reading in parts.

use super::call::{Batched, Call, Failure, Work};
use super::measure::Measured;
use crate::runtime::placing::Tip;
use crate::runtime::source::Cache;
use aethereal_bloomery_journal::{Batch, Blob, Cause, ErasedRef, Head, Ref, Symbol};
use aethereal_bloomery_tree::{
    Commit, LinksFollowed, MemoryError, Node, Tree, TreeError, TreePath, TreeRead, list, lookup, lookup_raw, remove,
    write,
};
use aethereal_data::{Digest, EncodeError, FilePath, Kind, KindId, Plain, Str, text, to_bytes};
use aethereal_files::{FileEntry, Part, Writes};
use std::collections::BTreeMap;

/// An artifact a call reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Wanted {
    /// The commit the branch's head points at.
    Commit(Ref<Commit>),
    /// A directory it walks.
    Tree(Ref<Tree>),
    /// A file's bytes.
    Blob(Ref<Blob>),
}

impl Wanted {
    /// The digest it is read by.
    pub const fn digest(self) -> Digest {
        match self {
            Self::Commit(commit) => commit.digest(),
            Self::Tree(tree) => tree.digest(),
            Self::Blob(blob) => blob.digest(),
        }
    }
}

/// What a call is answered.
pub enum Answer {
    /// A whole file.
    File(Vec<u8>),
    /// A range of one.
    Part(Part),
    /// How large one is, and when it was kept.
    Measured(Measured),
    /// Every file's path.
    Paths(Vec<FilePath>),
    /// The files beneath a prefix.
    Entries(Vec<FileEntry>),
    /// Total file count and bytes beneath a prefix.
    Usage { files: u64, bytes: u64 },
    /// The change asked is made.
    Changed,
}

/// What a call does next.
pub enum Next {
    /// It reads these.
    Read(Vec<Wanted>),
    /// It asks what the journal recorded of these.
    Measure(Vec<Ref<Blob>>),
    /// It is answered.
    Answer(Answer),
    /// Its staged write opens.
    Open,
    /// It came to nothing.
    Fail(Failure),
    /// It appends this batch, newly made.
    Batch(Vec<u8>),
    /// It appends again the batch it made, the branch standing where it was made.
    Append,
}

/// Why a step stopped short.
enum Stop {
    /// It needs these read first.
    Unread(Vec<Wanted>),
    /// It needs these measured first.
    Unmeasured(Vec<Ref<Blob>>),
    /// It cannot be done.
    Failed(Failure),
}

impl From<Stop> for Next {
    fn from(stop: Stop) -> Self {
        match stop {
            Stop::Unread(wanted) => Self::Read(wanted),
            Stop::Unmeasured(blobs) => Self::Measure(blobs),
            Stop::Failed(failure) => Self::Fail(failure),
        }
    }
}

/// The tree operations read trees alone, so what one misses is a tree.
impl From<TreeError<MemoryError>> for Stop {
    fn from(error: TreeError<MemoryError>) -> Self {
        match error {
            TreeError::Store(MemoryError::Missing { digest }) => {
                let tree = ErasedRef::from_parts(Tree::KEY, KindId::of::<Tree>(), digest).typed::<Tree>();
                tree.map_or(Self::Failed(Failure::Failed), |tree| Self::Unread(vec![Wanted::Tree(tree)]))
            }
            TreeError::NotFound { .. } | TreeError::NotADirectory { .. } => Self::Failed(Failure::Missing),
            TreeError::ReadOnlyLink { .. } => Self::Failed(Failure::ReadOnly),
            _ => Self::Failed(Failure::Failed),
        }
    }
}

impl From<EncodeError> for Stop {
    fn from(_: EncodeError) -> Self {
        Self::Failed(Failure::Failed)
    }
}

impl Call {
    /// Runs the call as far as what it has read goes, the branch's head pointing at `tip`, a file it writes holding at
    /// most `most_file_bytes`.
    pub fn step(&mut self, tip: Tip, most_file_bytes: u64) -> Next {
        let is_batched = matches!(&self.batched, Batched::At { tip: made_at, .. } if *made_at == tip);
        if is_batched {
            return Next::Append;
        }

        self.stepped(tip, most_file_bytes).unwrap_or_else(Next::from)
    }

    fn stepped(&mut self, tip: Tip, most_file_bytes: u64) -> Result<Next, Stop> {
        let Self { branch, work, cache, measured, .. } = self;
        let answer = match work {
            Work::Read { path, .. } => {
                let root = root(cache, tip)?;
                let Blob(bytes) = contents(cache, file(cache, root, path)?)?;
                Answer::File(bytes.clone())
            }
            Work::ReadRange { path, range, .. } => {
                let root = root(cache, tip)?;
                let Blob(bytes) = contents(cache, file(cache, root, path)?)?;
                Answer::Part(range.part_of(bytes))
            }
            Work::Stat { path, .. } => {
                let root = root(cache, tip)?;
                let blob = file(cache, root, path)?;
                let found = measured.get(&blob).copied();
                Answer::Measured(found.ok_or_else(|| Stop::Unmeasured(vec![blob]))?)
            }
            Work::List { .. } => {
                let root = root(cache, tip)?;
                let files = files_beneath(cache, root, None)?;
                let mut paths: Vec<FilePath> =
                    files.into_iter().filter_map(|(path, _)| FilePath::parse(path.as_str()).ok()).collect();
                paths.sort();
                Answer::Paths(paths)
            }
            Work::ListEntries { prefix, .. } => {
                let root = root(cache, tip)?;
                let files = files_beneath(cache, root, prefix.as_ref())?;
                Answer::Entries(entries(files, measured, prefix.as_ref())?)
            }
            Work::StatUsage { prefix, .. } => {
                let root = root(cache, tip)?;
                let files = files_beneath(cache, root, prefix.as_ref())?;
                let (files, bytes) = usage(&files, measured)?;
                Answer::Usage { files, bytes }
            }
            Work::Write { path, bytes, how, .. } => {
                return written(cache, *branch, tip, path, bytes, *how, most_file_bytes);
            }
            Work::Remove { path, .. } => return removed(cache, *branch, tip, path),
            Work::OpenStaged { path, .. } => {
                // A branch not set holds nothing a write may not replace.
                if let Tip::At(_) = tip {
                    let root = root(cache, tip)?;
                    replaced(cache, root, path)?;
                }
                return Ok(Next::Open);
            }
        };

        Ok(Next::Answer(answer))
    }
}

/// The tree of the commit `tip` names: missing when the head is not set.
fn root(cache: &Cache, tip: Tip) -> Result<Ref<Tree>, Stop> {
    let Tip::At(commit) = tip else {
        return Err(Stop::Failed(Failure::Missing));
    };
    let read = cache.commit(commit).ok_or_else(|| Stop::Unread(vec![Wanted::Commit(commit)]))?;

    Ok(read.tree)
}

/// The blob of the file at `path` in `root`, read through links: missing when a directory or nothing is there.
fn file(cache: &Cache, root: Ref<Tree>, path: &TreePath) -> Result<Ref<Blob>, Stop> {
    let Some(node) = lookup(cache, root, path)? else {
        return Err(Stop::Failed(Failure::Missing));
    };
    // A symbolic link is neither a file nor a directory, and no mount follows one.
    if matches!(node, Node::Symlink(_)) {
        return Err(Stop::Failed(Failure::Failed));
    }

    node.readable_blob().ok_or(Stop::Failed(Failure::Missing))
}

/// The bytes of `blob`.
fn contents(cache: &Cache, blob: Ref<Blob>) -> Result<&Blob, Stop> {
    cache.blob(blob).ok_or_else(|| Stop::Unread(vec![Wanted::Blob(blob)]))
}

/// A directory a listing walks.
struct Directory {
    /// Where it is: nowhere for the tree's root.
    path: Option<TreePath>,
    tree: Tree,
    /// The links followed from the directory listed to it.
    links: LinksFollowed,
}

/// Every file beneath `prefix` in `root`, or in all of it with none, read through links, each with its blob. It walks a
/// level at a time, so the trees of a level not yet read are asked for together.
fn files_beneath(
    cache: &Cache,
    root: Ref<Tree>,
    prefix: Option<&TreePath>,
) -> Result<Vec<(TreePath, Ref<Blob>)>, Stop> {
    let listed = list(cache, root, prefix)?;
    let mut files = Vec::new();
    let mut level = vec![Directory { path: prefix.cloned(), tree: listed, links: LinksFollowed::default() }];
    while !level.is_empty() {
        let mut beneath = Vec::new();
        let mut unread = Vec::new();
        for Directory { path, tree, links } in level {
            for (name, node) in tree.entries {
                let joined =
                    path.as_ref().map_or_else(|| Ok(TreePath::from_name(name.clone())), |path| path.join(&name));
                // A path longer than any holds is one nothing could read.
                let Ok(joined) = joined else {
                    continue;
                };
                if let Some(blob) = node.readable_blob() {
                    files.push((joined, blob));
                    continue;
                }
                let Some(tree) = node.readable_tree() else {
                    continue;
                };
                let links = links.entering::<MemoryError>(&node, &joined)?;
                match cache.read_tree(tree) {
                    Ok(tree) => beneath.push(Directory { path: Some(joined), tree, links }),
                    Err(_) => unread.push(Wanted::Tree(tree)),
                }
            }
        }
        if !unread.is_empty() {
            return Err(Stop::Unread(distinct(unread)));
        }
        level = beneath;
    }

    Ok(files)
}

/// `wanted`, each once.
fn distinct(mut wanted: Vec<Wanted>) -> Vec<Wanted> {
    wanted.sort_unstable_by_key(|wanted| wanted.digest());
    wanted.dedup();

    wanted
}

/// The entries of `files`, found beneath `prefix`, but for those the walk of any mount leaves out
/// ([`FileEntry::path_of`]). A tree keeps no time, so each says when the journal first kept its blob.
fn entries(
    files: Vec<(TreePath, Ref<Blob>)>,
    measured: &BTreeMap<Ref<Blob>, Measured>,
    prefix: Option<&TreePath>,
) -> Result<Vec<FileEntry>, Stop> {
    let mut entries = Vec::new();
    let mut unmeasured = Vec::new();
    for (path, blob) in files {
        let Some(path) = walked(prefix, &path) else {
            continue;
        };
        match measured.get(&blob) {
            Some(&Measured { bytes, modified }) => entries.push(FileEntry { path, bytes, modified }),
            None => unmeasured.push(blob),
        }
    }
    if !unmeasured.is_empty() {
        unmeasured.sort_unstable();
        unmeasured.dedup();
        return Err(Stop::Unmeasured(unmeasured));
    }

    Ok(FileEntry::in_order(entries))
}

/// The file count and total bytes of `files`, measured from what the journal recorded of each blob without reading any
/// blob's bytes. Counts every file beneath the prefix, including hidden names and paths no [`FilePath`] spells.
fn usage(files: &[(TreePath, Ref<Blob>)], measured: &BTreeMap<Ref<Blob>, Measured>) -> Result<(u64, u64), Stop> {
    let mut count = 0_u64;
    let mut bytes = 0_u64;
    let mut unmeasured = Vec::new();
    for (_, blob) in files {
        match measured.get(blob) {
            Some(&Measured { bytes: size, .. }) => {
                count = count.saturating_add(1);
                bytes = bytes.saturating_add(size);
            }
            None => unmeasured.push(*blob),
        }
    }
    if !unmeasured.is_empty() {
        unmeasured.sort_unstable();
        unmeasured.dedup();
        return Err(Stop::Unmeasured(unmeasured));
    }

    Ok((count, bytes))
}

/// The path a walk from `prefix` reaches the file at `path` by, one name at a time.
fn walked(prefix: Option<&TreePath>, path: &TreePath) -> Option<FilePath> {
    let depth = prefix.map_or(0, |prefix| prefix.segments().count());
    let mut reached = prefix.and_then(|prefix| FilePath::parse(prefix.as_str()).ok());
    for name in path.segments().skip(depth) {
        reached = Some(FileEntry::path_of(reached.as_ref(), name)?);
    }

    reached
}

/// The file a write at `path` in `root` replaces, or none where nothing is: refused where it lands on no file.
fn replaced(cache: &Cache, root: Ref<Tree>, path: &TreePath) -> Result<Option<Node>, Stop> {
    let held = lookup_raw(cache, root, path)?;
    match held {
        Some(Node::File(_) | Node::Executable(_)) | None => Ok(held),
        Some(Node::Link(_)) => Err(Stop::Failed(Failure::ReadOnly)),
        // A write never puts a file in place of a directory, or of a symbolic link.
        Some(Node::Directory(_) | Node::Symlink(_)) => Err(Stop::Failed(Failure::Failed)),
    }
}

/// Writes `bytes` to the file at `path` as `how` says, in a commit on `branch`: the first of a branch not set.
fn written(
    cache: &mut Cache,
    branch: Symbol,
    tip: Tip,
    path: &TreePath,
    bytes: &[u8],
    how: Writes,
    most_file_bytes: u64,
) -> Result<Next, Stop> {
    let root = match tip {
        Tip::At(_) => root(cache, tip)?,
        Tip::Unset => {
            let empty = Tree::empty();
            let root = Batch::new().stage(&empty)?;
            cache.keep_tree(root, empty);
            root
        }
    };
    let held = replaced(cache, root, path)?;
    let before = match (&held, how) {
        (Some(Node::File(blob) | Node::Executable(blob)), Writes::Append) => contents(cache, *blob)?.0.as_slice(),
        _ => &[],
    };
    let whole = [before, bytes].concat();
    let fits = u64::try_from(whole.len()).is_ok_and(|count| count <= most_file_bytes);
    if !fits {
        return Err(Stop::Failed(Failure::Failed));
    }

    let mut batch = Batch::new();
    let blob = batch.stage(&Blob(whole))?;
    let node = match held {
        Some(Node::Executable(_)) => Node::Executable(blob),
        _ => Node::File(blob),
    };
    let tree = write(cache, root, path, node)?;
    // A write that leaves a branch as it was commits nothing, as `commit_workspace` does not.
    let is_unchanged = tree == root;
    if is_unchanged {
        return Ok(Next::Answer(Answer::Changed));
    }

    committed(batch, cache, branch, tip, tree, text!("write `{path}`"))
}

/// Removes the file at `path`, and each directory that leaves empty, in a commit on `branch`.
fn removed(cache: &mut Cache, branch: Symbol, tip: Tip, path: &TreePath) -> Result<Next, Stop> {
    let root = root(cache, tip)?;
    match lookup_raw(cache, root, path)? {
        Some(Node::File(_) | Node::Executable(_)) => {}
        Some(Node::Link(_)) => return Err(Stop::Failed(Failure::ReadOnly)),
        Some(Node::Symlink(_)) => return Err(Stop::Failed(Failure::Failed)),
        Some(Node::Directory(_)) | None => return Err(Stop::Failed(Failure::Missing)),
    }
    let tree = remove(cache, root, path)?.root;

    committed(Batch::new(), cache, branch, tip, tree, text!("remove `{path}`"))
}

/// `batch` with the trees written, a commit of `tree` on `tip`, and the move of `branch` to it.
fn committed(
    mut batch: Batch,
    cache: &Cache,
    branch: Symbol,
    tip: Tip,
    tree: Ref<Tree>,
    message: Str,
) -> Result<Next, Stop> {
    for written in cache.written() {
        batch.stage(written)?;
    }
    let parents = match tip {
        Tip::Unset => Vec::new(),
        Tip::At(commit) => vec![commit],
    };
    let commit = batch.stage(&Commit { tree, parents, message, author: Some(text!("bloomery")) })?;
    batch.event(&Head::<Commit>::new(branch).move_to(commit).into_event(), Cause::Seed)?;

    Ok(Next::Batch(to_bytes(&batch)?))
}
