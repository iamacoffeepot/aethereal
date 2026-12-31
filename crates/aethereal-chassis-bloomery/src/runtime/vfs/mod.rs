//! [`JournalMount`]: Bloomery's branches as mounts of the file capability (ADR-0032, ADR-0068), so what reads and
//! writes files by a mount and a path reads and writes the tree of a branch; and [`HostWriteTool`], the `write_file`
//! tool that may write a file of the host into one.
//!
//! A [`BranchMount`] names a branch by its head's symbol, and its files are those of the tree of the commit the head
//! points at. Every source head is read; only a `branch/<name>` is written, and each change is one commit onto it,
//! appended with its blob, its trees, and the head's move in one batch.
//!
//! `BranchView` says where a head pointed as of the entry it had folded, which may be short of the log's head. A call
//! therefore reads how far the view had reached before it is asked, and then the entries after that, so it knows where
//! the head points at an exact position of the log. A change is appended against that position, so one that another
//! writer overtook is refused by the journal, and made again on what that writer left:
//!
//! ```text
//! Files ─ ReadFile, WriteFile, … ─> JournalMount
//!   ─ InspectReactors ─> Reactors          how far `BranchView` has folded
//!   ─ QueryView ─> BranchView              where the head points there, or later
//!   ─ ReadEntries ─> Journal               the head's moves since: where it points at the log's head
//!   ─ ReadArtifact ─> Journal              the commit, and the trees and blobs the call walks
//!   ─ StatArtifact, StatArtifacts ─> Journal    how large the blobs it only measures are, and when each was kept
//!   ─ Append { blob, trees, commit, head } ─> Journal     ─ HeadMoved ─> from the top
//! ```

#[cfg(all(test, feature = "bundled"))]
pub mod bench;
mod call;
mod host;
mod measure;
mod step;
#[cfg(all(test, feature = "bundled"))]
mod tests;

pub use host::{HostWriteTool, HostWriteToolConfig};

use super::MOST_ARTIFACT_BYTES;
use super::asked::Asked;
use aethereal_actor::{Answered, Beginning, Fault, Later, Level, Reply, Top, Turn, actor, path};
use aethereal_bloomery_journal::{
    Append, Appended, ArtifactRead, ArtifactStat, ArtifactsStat, Blob, DispatchOutcome, EntriesRead, Entry, HeadMoved,
    Journal, JournalSettings, ReadArtifact, ReadEntries, Ref, Seq, StatArtifact, StatArtifacts, Symbol,
};
use aethereal_bloomery_reactor::{InspectReactors, QueryView, Reactors, ReactorsSnapshot, View, ViewQueried, to_bare};
use aethereal_bloomery_tree::{Commit, Tree, TreePath};
use aethereal_bloomery_views::{BRANCH_PREFIX, BranchQuery, BranchView};
use aethereal_data::{Bound, Budget, FilePath, Plain, from_bytes};
use aethereal_files::{
    EntriesListed, FileRead, FileRemoved, FileStat, FileWritten, Files, FilesListed, ListEntries, ListFiles,
    MOUNT_PARAMS_BYTES, Mount, MountCapabilities, MountCommitStaged, MountDecodeError, MountDiscardStaged,
    MountOpenStaged, MountRegistered, MountWriteStaged, RangeRead, ReadFile, ReadRange, RegisterMount, RemoveFile,
    StatFile, WriteFile, Writes,
};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use call::{Batched, Call, Failure, Stage, Tip, Work};
use measure::Measured;
use std::collections::BTreeMap;
use step::{Next, Wanted};

/// The most entries one read of the log asks for.
const PAGE_ENTRIES: u32 = 256;
/// The least a page of entries may allocate as it is read.
const LEAST_PAGE_BYTES: usize = 1 << 20;
/// The most blobs one batch of stats names, so neither the ask nor its answer outgrows a piece of mail however many
/// files a branch holds.
const MOST_MEASURED: usize = 1024;

/// The mount of one branch: the files of the tree its head points at (ADR-0068).
///
/// `engine/main`, `engine/upstream`, `engine/deployed`, and each `project/<id>` are read alone. A `branch/<name>` is
/// written too, and the first write of one that is not set makes it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.files.branch")]
pub struct BranchMount {
    /// The branch's head, such as `branch/assets`.
    pub branch: Symbol,
}

/// Whether the files of `branch` are written: a named `branch/<name>`'s alone, as every other head moves by a merge, a
/// deploy, or a release.
fn is_writable(branch: Symbol) -> bool {
    branch.as_str().strip_prefix(BRANCH_PREFIX).is_some_and(|name| !name.is_empty())
}

/// The branch `mount` names.
fn branch_of(mount: &Mount) -> Result<Symbol, Failure> {
    match mount.decode::<BranchMount>(&mut Budget::new(MOUNT_PARAMS_BYTES)) {
        Ok(BranchMount { branch }) => Ok(branch),
        Err(MountDecodeError::OtherKind { .. }) => Err(Failure::Unavailable),
        Err(MountDecodeError::Decode(_)) => Err(Failure::Failed),
    }
}

/// The branch `mount` names, one that is written.
fn written_branch_of(mount: &Mount) -> Result<Symbol, Failure> {
    let branch = branch_of(mount)?;
    if !is_writable(branch) {
        return Err(Failure::ReadOnly);
    }

    Ok(branch)
}

/// Where the file at `path` is in a tree. A tree holds none at a path that is no [`TreePath`], as one through `.git` is
/// not.
fn tree_path(path: &FilePath) -> Result<TreePath, Failure> {
    TreePath::parse(path.as_str()).map_err(|_| Failure::Missing)
}

/// The most bytes a file holds whose blob a journal keeping artifacts of at most `most_artifact_bytes` keeps: fewer by
/// what a blob is written with before its bytes.
const fn most_file_bytes(most_artifact_bytes: u64) -> u64 {
    match Blob::byte_len_from_payload_bytes(most_artifact_bytes) {
        Some(bytes) => bytes,
        None => 0,
    }
}

/// The settings of [`JournalMount`] (section `journal_mount`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal_mount.settings")]
#[settings]
pub struct JournalMountSettings {
    /// The most bytes one file it writes holds, whole, appended to, or staged.
    pub most_file_bytes: u64,
}

/// As many as Bloomery's journal keeps in one artifact, unless it is set otherwise.
impl Default for JournalMountSettings {
    fn default() -> Self {
        Self { most_file_bytes: most_file_bytes(MOST_ARTIFACT_BYTES) }
    }
}

impl JournalMountSettings {
    /// Files as large as a journal of the settings `journal` keeps, so one the mount takes is never too large for it.
    #[must_use]
    pub const fn from_journal(journal: &JournalSettings) -> Self {
        Self { most_file_bytes: most_file_bytes(journal.most_artifact_bytes) }
    }

    /// What the mount is made from.
    #[must_use]
    pub const fn config(self) -> JournalMountConfig {
        JournalMountConfig { most_file_bytes: self.most_file_bytes }
    }
}

/// What the mount is made from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal_mount.config")]
pub struct JournalMountConfig {
    /// The most bytes one file it writes holds, whole, appended to, or staged.
    pub most_file_bytes: u64,
}

/// What the default settings make it from.
impl Default for JournalMountConfig {
    fn default() -> Self {
        JournalMountSettings::default().config()
    }
}

/// What the mount keeps for its registration: nothing, as any refusal ends the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal_mount.registering")]
pub struct Registering;

/// What the mount keeps for a step of a call that is asked alone: which call it is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal_mount.stepping")]
pub struct Stepping {
    call: u64,
}

/// What the mount keeps for a read of an artifact: which call it is of, and what was asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal_mount.reading")]
pub struct Reading {
    call: u64,
    wanted: Wanted,
}

/// What the mount keeps for a stat of blobs: which call it is of, and what was asked, in order.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.journal_mount.measuring")]
pub struct Measuring {
    call: u64,
    blobs: Vec<Ref<Blob>>,
}

/// A staged write open: the file it lands as, and the parts written, which are in no journal until they land.
#[derive(Bound)]
struct Staging {
    branch: Symbol,
    path: TreePath,
    bytes: Vec<u8>,
}

/// Serves every [`BranchMount`], as an actor that speaks [`FileMount`](aethereal_files::FileMount) (ADR-0068): it reads
/// the files of a branch's tree, through its read-only links, and lands each change of a `branch/<name>` as one commit.
///
/// Calls run beside one another, each a walk of its own; the journal's check of the position a change was made at is
/// what keeps two changes of one branch from losing either. A staged write's parts are held here until it is committed,
/// so one discarded, or open as the mount ends, leaves the journal as it was.
///
/// A file's path is a [`FilePath`], which spells less than a tree's names do, so a listing leaves out each file no
/// `FilePath` names, as nothing could read it here.
#[derive(Bound)]
#[kind(name = "bloomery.journal_mount")]
pub struct JournalMount {
    most_file_bytes: u64,
    /// Each call held, by number.
    calls: BTreeMap<u64, Call>,
    /// The number of the next call.
    next: u64,
    /// The staged writes open, each by the number `Files` gave it.
    staged: BTreeMap<u64, Staging>,
}

#[actor(parent = Top, depends(Files, Journal, Reactors))]
impl JournalMount {
    fn begin(config: JournalMountConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let capabilities = MountCapabilities { listable: true, ..MountCapabilities::WRITTEN };
        let register = RegisterMount::of::<BranchMount>(capabilities, turn.me().protocol());
        turn.to(path::<Files>(())).ask(&register, &Registering)?;

        Ok(Self { most_file_bytes: config.most_file_bytes, calls: BTreeMap::new(), next: 0, staged: BTreeMap::new() })
    }

    #[answer]
    fn registered(
        &mut self,
        (answered, Registering): (Answered<MountRegistered>, Registering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if answered == Answered::Yes(MountRegistered::Registered) {
            return Ok(());
        }
        // The kind is Bloomery's own, so another actor serving it is a program built wrong.
        turn.log(Level::Error, format_args!("branches are not mounted, so the program stops: {answered:?}"));
        turn.quit();

        Ok(())
    }

    #[request]
    fn read(&mut self, read: ReadFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRead>, Fault> {
        let placed = branch_of(&read.mount).and_then(|branch| Ok((branch, tree_path(&read.path)?)));
        let (branch, path) = match placed {
            Ok(placed) => placed,
            Err(failure) => return Ok(Reply::Now(failure.into())),
        };
        let (held, later) = turn.hold();
        self.start(branch, Work::Read { held, path }, turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn read_range(&mut self, read: ReadRange, turn: &mut Turn<'_, Self>) -> Result<Reply<RangeRead>, Fault> {
        let placed = branch_of(&read.mount).and_then(|branch| Ok((branch, tree_path(&read.path)?)));
        let (branch, path) = match placed {
            Ok(placed) => placed,
            Err(failure) => return Ok(Reply::Now(failure.into())),
        };
        let (held, later) = turn.hold();
        self.start(branch, Work::ReadRange { held, path, range: read.range() }, turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn stat(&mut self, stat: StatFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileStat>, Fault> {
        let placed = branch_of(&stat.mount).and_then(|branch| Ok((branch, tree_path(&stat.path)?)));
        let (branch, path) = match placed {
            Ok(placed) => placed,
            Err(failure) => return Ok(Reply::Now(failure.into())),
        };
        let (held, later) = turn.hold();
        self.start(branch, Work::Stat { held, path }, turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn list(&mut self, list: ListFiles, turn: &mut Turn<'_, Self>) -> Result<Reply<FilesListed>, Fault> {
        let branch = match branch_of(&list.mount) {
            Ok(branch) => branch,
            Err(failure) => return Ok(Reply::Now(failure.into())),
        };
        let (held, later) = turn.hold();
        self.start(branch, Work::List { held }, turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn list_entries(&mut self, list: ListEntries, turn: &mut Turn<'_, Self>) -> Result<Reply<EntriesListed>, Fault> {
        let placed =
            branch_of(&list.mount).and_then(|branch| Ok((branch, list.prefix.as_ref().map(tree_path).transpose()?)));
        let (branch, prefix) = match placed {
            Ok(placed) => placed,
            Err(failure) => return Ok(Reply::Now(failure.into())),
        };
        let (held, later) = turn.hold();
        self.start(branch, Work::ListEntries { held, prefix }, turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn write(&mut self, write: WriteFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let WriteFile { mount, path, bytes, how } = write;
        let placed = written_branch_of(&mount).and_then(|branch| Ok((branch, tree_path(&path)?)));
        let (branch, path) = match placed {
            Ok(placed) => placed,
            Err(failure) => return Ok(Reply::Now(failure.into())),
        };
        let bytes = turn.read(&bytes).to_vec();
        let (held, later) = turn.hold();
        self.start(branch, Work::Write { held, path, bytes, how }, turn)?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn remove(&mut self, remove: RemoveFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileRemoved>, Fault> {
        let placed = written_branch_of(&remove.mount).and_then(|branch| Ok((branch, tree_path(&remove.path)?)));
        let (branch, path) = match placed {
            Ok(placed) => placed,
            Err(failure) => return Ok(Reply::Now(failure.into())),
        };
        let (held, later) = turn.hold();
        self.start(branch, Work::Remove { held, path }, turn)?;

        Ok(Reply::Later(later))
    }

    /// A path the branch's tree lets no write land on, as one a read-only link holds, is refused before a part of it is
    /// written. Its commit checks again, as the branch may move while the parts are.
    #[request]
    fn open_staged(&mut self, open: MountOpenStaged, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let MountOpenStaged { number, mount, path } = open;
        let placed = written_branch_of(&mount).and_then(|branch| Ok((branch, tree_path(&path)?)));
        let (branch, path) = match placed {
            Ok(placed) => placed,
            Err(failure) => return Ok(Reply::Now(failure.into())),
        };
        let (held, later) = turn.hold();
        self.start(branch, Work::OpenStaged { held, number, path }, turn)?;

        Ok(Reply::Later(later))
    }

    /// A part past the most a file holds lets go of every part before it, as the write can never land.
    #[request]
    fn write_staged(&mut self, part: MountWriteStaged, turn: &mut Turn<'_, Self>) -> Result<FileWritten, Fault> {
        let Some(mut staging) = self.staged.remove(&part.number) else {
            return Ok(FileWritten::Failed);
        };
        staging.bytes.extend_from_slice(turn.read(&part.bytes));
        if !self.fits(staging.bytes.len()) {
            return Ok(FileWritten::Failed);
        }
        self.staged.insert(part.number, staging);

        Ok(FileWritten::Written)
    }

    #[request]
    fn commit_staged(
        &mut self,
        commit: MountCommitStaged,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<FileWritten>, Fault> {
        let Some(Staging { branch, path, bytes }) = self.staged.remove(&commit.number) else {
            return Ok(Reply::Now(FileWritten::Failed));
        };
        let (held, later): (_, Later<FileWritten>) = turn.hold();
        self.start(branch, Work::Write { held, path, bytes, how: Writes::Whole }, turn)?;

        Ok(Reply::Later(later))
    }

    /// A staged write that is not open, as one already ended, is discarded already.
    #[request]
    fn discard_staged(&mut self, discard: MountDiscardStaged) -> Result<FileWritten, Fault> {
        self.staged.remove(&discard.number);

        Ok(FileWritten::Written)
    }

    /// How far `BranchView` has folded: it is asked next, and answers as of there or later.
    #[answer]
    fn reached(
        &mut self,
        (answered, Stepping { call }): (Answered<ReactorsSnapshot>, Stepping),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        let Answered::Yes(ReactorsSnapshot { views, .. }) = answered else {
            return pending.fail(Failure::Unavailable, turn);
        };
        let Some(view) = views.into_iter().find(|view| view.name == BranchView::NAME) else {
            return pending.fail(Failure::Unavailable, turn);
        };
        let Ok(query) = turn.put(to_bare(&BranchQuery::All)?) else {
            return pending.fail(Failure::Failed, turn);
        };
        turn.to(path::<Reactors>(())).ask(&QueryView { view: BranchView::NAME, query }, &Stepping { call })?;
        pending.stage = Stage::Viewing { reached: view.reached_seq };
        self.calls.insert(call, pending);

        Ok(())
    }

    /// Where the branch's head pointed as of the view: its moves since are read next.
    #[answer]
    fn viewed(
        &mut self,
        (answered, Stepping { call }): (Answered<ViewQueried>, Stepping),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        let Stage::Viewing { reached } = pending.stage else {
            return pending.fail(Failure::Failed, turn);
        };
        let heads = match turn.view_answer::<BranchView>(answered) {
            Ok(heads) => heads,
            Err(why) => {
                turn.log(Level::Warn, format_args!("`{}` could not be placed: {why}", pending.branch));
                return pending.fail(Failure::Unavailable, turn);
            }
        };
        let tip = heads.get(pending.branch).map_or(Tip::Unset, |head| Tip::At(head.commit));

        self.follow(call, pending, tip, reached, turn)
    }

    /// The head's moves past the view: once none is left, where it points is known at the log's head.
    #[answer]
    fn followed(
        &mut self,
        (answered, Stepping { call }): (Answered<EntriesRead>, Stepping),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        let Stage::Following { mut tip, mut since } = pending.stage else {
            return pending.fail(Failure::Failed, turn);
        };
        let Answered::Yes(EntriesRead::Read { entries, head }) = answered else {
            return pending.fail(Failure::Failed, turn);
        };
        let bytes = turn.read(&entries);
        let mut budget = Budget::new(bytes.len().saturating_mul(4).max(LEAST_PAGE_BYTES));
        let Ok(page) = from_bytes::<Vec<Entry>>(bytes, &mut budget) else {
            return pending.fail(Failure::Failed, turn);
        };

        let is_last = page.last().is_none_or(|entry| entry.seq >= head);
        for entry in &page {
            since = entry.seq;
            match moved_to(entry, pending.branch) {
                Ok(Tip::At(commit)) => tip = Tip::At(commit),
                Ok(Tip::Unset) => {}
                Err(failure) => return pending.fail(failure, turn),
            }
        }
        if !is_last {
            return self.follow(call, pending, tip, since, turn);
        }
        pending.stage = Stage::Placed { tip, position: head };

        self.advance(call, pending, turn)
    }

    /// The journal read an artifact a call walks: it goes on once every one it asked is answered.
    #[answer]
    fn fetched(
        &mut self,
        (answered, Reading { call, wanted }): (Answered<ArtifactRead>, Reading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        let kept = match wanted {
            Wanted::Commit(commit) => {
                turn.artifact::<Commit>(commit.digest(), answered).map(|read| pending.cache.keep_commit(commit, read))
            }
            Wanted::Tree(tree) => {
                turn.artifact::<Tree>(tree.digest(), answered).map(|read| pending.cache.keep_tree(tree, read))
            }
            Wanted::Blob(blob) => {
                turn.artifact::<Blob>(blob.digest(), answered).map(|read| pending.cache.keep_blob(blob, read))
            }
        };
        if let Err(why) = kept {
            turn.log(Level::Warn, format_args!("a file of `{}` does not read: {why}", pending.branch));
            return pending.fail(Failure::Failed, turn);
        }
        if !pending.cache.answered() {
            self.calls.insert(call, pending);
            return Ok(());
        }

        self.advance(call, pending, turn)
    }

    /// What the journal recorded of the one blob a call measures.
    #[answer]
    fn stated(
        &mut self,
        (answered, Measuring { call, blobs }): (Answered<ArtifactStat>, Measuring),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let stats = match answered {
            Answered::Yes(stat) => vec![stat],
            Answered::No(_) => Vec::new(),
        };

        self.measured(call, &blobs, stats, turn)
    }

    /// What the journal recorded of a batch of the blobs a call measures.
    #[answer]
    fn stated_many(
        &mut self,
        (answered, Measuring { call, blobs }): (Answered<ArtifactsStat>, Measuring),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let stats = match answered {
            Answered::Yes(ArtifactsStat::Read { items }) => items,
            Answered::Yes(ArtifactsStat::Failed) | Answered::No(_) => Vec::new(),
        };

        self.measured(call, &blobs, stats, turn)
    }

    /// What became of a change's batch: answered once committed, and made again from where the head points when another
    /// writer moved the log on.
    #[answer]
    fn appended(
        &mut self,
        (answered, Stepping { call }): (Answered<Appended>, Stepping),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        match answered {
            Answered::Yes(Appended::Committed { .. }) => pending.changed(turn),
            Answered::Yes(Appended::HeadMoved { .. }) => self.place(call, pending, turn),
            refused => {
                turn.log(Level::Warn, format_args!("a change of `{}` did not land: {refused:?}", pending.branch));
                pending.fail(Failure::Failed, turn)
            }
        }
    }
}

impl JournalMount {
    /// Whether a file of `count` bytes is within the most it writes.
    fn fits(&self, count: usize) -> bool {
        u64::try_from(count).is_ok_and(|count| count <= self.most_file_bytes)
    }

    /// Begins `work` on `branch`, by finding where its head points.
    fn start(&mut self, branch: Symbol, work: Work, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let call = self.next;
        self.next += 1;

        self.place(call, Call::new(branch, work), turn)
    }

    /// Finds where the branch's head points, from how far `BranchView` has folded on.
    fn place(&mut self, call: u64, mut pending: Call, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Reactors>(())).ask(&InspectReactors, &Stepping { call })?;
        pending.stage = Stage::Placing;
        self.calls.insert(call, pending);

        Ok(())
    }

    /// Reads the entries after `since`, as of which the branch's head pointed at `tip`.
    fn follow(
        &mut self,
        call: u64,
        mut pending: Call,
        tip: Tip,
        since: Seq,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.to(path::<Journal>(())).ask(&ReadEntries { since, limit: PAGE_ENTRIES }, &Stepping { call })?;
        pending.stage = Stage::Following { tip, since };
        self.calls.insert(call, pending);

        Ok(())
    }

    /// Keeps the `stats` of `blobs`, one for each in order, for the call, which goes on once all it asked is answered:
    /// failed when any is not measured.
    fn measured(
        &mut self,
        call: u64,
        blobs: &[Ref<Blob>],
        stats: Vec<ArtifactStat>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(mut pending) = self.calls.remove(&call) else {
            return Ok(());
        };
        if stats.len() != blobs.len() {
            turn.log(Level::Warn, format_args!("the journal did not measure the files of `{}`", pending.branch));
            return pending.fail(Failure::Failed, turn);
        }
        for (&blob, stat) in blobs.iter().zip(stats) {
            match Measured::of(stat) {
                Ok(measured) => pending.measured.insert(blob, measured),
                Err(why) => {
                    let digest = blob.digest();
                    turn.log(Level::Warn, format_args!("a file of `{}`, {digest}: {why}", pending.branch));
                    return pending.fail(Failure::Failed, turn);
                }
            };
        }
        if !pending.cache.answered() {
            self.calls.insert(call, pending);
            return Ok(());
        }

        self.advance(call, pending, turn)
    }

    /// Asks the journal what it recorded of `blobs`: of one alone, or of many in batches.
    fn measure(
        &mut self,
        call: u64,
        mut pending: Call,
        blobs: &[Ref<Blob>],
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if let [blob] = blobs {
            let measuring = Measuring { call, blobs: vec![*blob] };
            turn.to(path::<Journal>(())).ask(&StatArtifact { digest: blob.digest() }, &measuring)?;
            pending.cache.asked();
        } else {
            for batch in blobs.chunks(MOST_MEASURED) {
                let digests = batch.iter().map(|blob| blob.digest()).collect();
                let measuring = Measuring { call, blobs: batch.to_vec() };
                turn.to(path::<Journal>(())).ask(&StatArtifacts { digests }, &measuring)?;
                pending.cache.asked();
            }
        }
        self.calls.insert(call, pending);

        Ok(())
    }

    /// Opens the staged write `pending` asks for, its path one a write lands on.
    fn open(&mut self, pending: Call, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let branch = pending.branch;
        match pending.work {
            Work::OpenStaged { held, number, path } => {
                self.staged.insert(number, Staging { branch, path, bytes: Vec::new() });
                turn.answer(held, &FileWritten::Written)?;

                Ok(())
            }
            work => Call::new(branch, work).fail(Failure::Failed, turn),
        }
    }

    /// Runs the call as far as what it has read goes: it asks for what it reads next, appends its change, or is
    /// answered.
    fn advance(&mut self, call: u64, mut pending: Call, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Stage::Placed { tip, position } = pending.stage else {
            return pending.fail(Failure::Failed, turn);
        };
        let batched = match pending.step(tip, self.most_file_bytes) {
            Next::Read(wanted) => {
                for wanted in wanted {
                    let digest = wanted.digest();
                    turn.to(path::<Journal>(())).ask(&ReadArtifact { digest }, &Reading { call, wanted })?;
                    pending.cache.asked();
                }
                self.calls.insert(call, pending);
                return Ok(());
            }
            Next::Measure(blobs) => return self.measure(call, pending, &blobs, turn),
            Next::Open => return self.open(pending, turn),
            Next::Answer(answer) => return pending.answer(answer, turn),
            Next::Fail(failure) => return pending.fail(failure, turn),
            Next::Append => match &pending.batched {
                Batched::At { batch, .. } => batch.clone(),
                Batched::Nothing => return pending.fail(Failure::Failed, turn),
            },
            Next::Batch(batch) => {
                let Ok(batch) = turn.put(batch) else {
                    return pending.fail(Failure::Failed, turn);
                };
                pending.batched = Batched::At { tip, batch: batch.clone() };
                batch
            }
        };
        turn.to(path::<Journal>(())).ask(&Append { expect_head: position, batch: batched }, &Stepping { call })?;
        self.calls.insert(call, pending);

        Ok(())
    }
}

/// Where `entry` moved the head `branch` to: unset when it moved it nowhere, or to what is no commit, which
/// `BranchView` passes over too.
fn moved_to(entry: &Entry, branch: Symbol) -> Result<Tip, Failure> {
    let schemas = BTreeMap::new();
    let outcome = entry
        .dispatch(&schemas)
        .on(|moved: HeadMoved| {
            let commit: Option<Ref<Commit>> = moved.to.typed::<Commit>().filter(|_| moved.symbol == branch);
            commit.map_or(Tip::Unset, Tip::At)
        })
        .finish();

    match outcome {
        DispatchOutcome::Handled(tip) => Ok(tip),
        DispatchOutcome::Unmatched => Ok(Tip::Unset),
        DispatchOutcome::NeedsSchema(_) | DispatchOutcome::Fault(_) => Err(Failure::Failed),
    }
}

/// It stands up on every host.
impl<H: Host> Bootstrap<H> for JournalMount {
    const SECTION: &'static str = "journal_mount";
    type Settings = JournalMountSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: JournalMountSettings,
        (): (),
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), settings.config())?;

        Ok(())
    }
}
