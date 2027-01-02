//! What a call of the mount asks, where it stands, and how whoever asked it is answered.

use super::JournalMount;
use super::measure::Measured;
use super::step::Answer;
use crate::runtime::placing::{Placing, Tip};
use crate::runtime::source::Cache;
use aethereal_actor::{Bytes, Fault, Held, Level, Turn};
use aethereal_bloomery_journal::{Blob, Ref, Symbol};
use aethereal_bloomery_tree::TreePath;
use aethereal_data::{Bound, Str};
use aethereal_files::{
    ByteRange, EntriesListed, FileRead, FileRemoved, FileStat, FileWritten, FilesListed, RangeRead, Unlisted, Unread,
    Unremoved, Unwritten, UsageStat, Writes,
};
use std::collections::BTreeMap;

/// Why a call came to nothing. Each request's answer says it as it can.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The branch is not set, or its tree holds no file there.
    Missing,
    /// The branch is not written here, or a read-only link holds the path.
    ReadOnly,
    /// The mount is of another kind, or `BranchView` does not answer.
    Unavailable,
    /// It could not be done.
    Failed,
}

impl From<Failure> for Unread {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Missing => Self::Missing,
            Failure::Unavailable => Self::Unavailable,
            Failure::ReadOnly | Failure::Failed => Self::Failed,
        }
    }
}

impl From<Failure> for Unlisted {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Missing => Self::Missing,
            Failure::Unavailable => Self::Unavailable,
            Failure::ReadOnly | Failure::Failed => Self::Failed,
        }
    }
}

/// A write has no answer that something is missing: one through a file, or to a path no tree holds, has failed.
impl From<Failure> for Unwritten {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::ReadOnly => Self::ReadOnly,
            Failure::Unavailable => Self::Unavailable,
            Failure::Missing | Failure::Failed => Self::Failed,
        }
    }
}

impl From<Failure> for Unremoved {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Missing => Self::Missing,
            Failure::ReadOnly => Self::ReadOnly,
            Failure::Unavailable => Self::Unavailable,
            Failure::Failed => Self::Failed,
        }
    }
}

/// The answer each request is given of a [`Failure`], through the reason its own vocabulary has for it.
macro_rules! answers {
    ($($answer:ty: $reason:ty),* $(,)?) => {$(
        impl From<Failure> for $answer {
            fn from(failure: Failure) -> Self {
                Self::from(<$reason>::from(failure))
            }
        }
    )*};
}

answers! {
    FileRead: Unread,
    RangeRead: Unread,
    FileStat: Unread,
    FilesListed: Unlisted,
    EntriesListed: Unlisted,
    UsageStat: Unlisted,
    FileWritten: Unwritten,
    FileRemoved: Unremoved,
}

/// What a call asks of the branch's files, with whoever asked it.
#[derive(Bound)]
pub enum Work {
    Read {
        held: Held<FileRead>,
        path: TreePath,
    },
    ReadRange {
        held: Held<RangeRead>,
        path: TreePath,
        range: ByteRange,
    },
    Stat {
        held: Held<FileStat>,
        path: TreePath,
    },
    List {
        held: Held<FilesListed>,
    },
    ListEntries {
        held: Held<EntriesListed>,
        prefix: Option<TreePath>,
    },
    StatUsage {
        held: Held<UsageStat>,
        prefix: Option<TreePath>,
    },
    Write {
        held: Held<FileWritten>,
        path: TreePath,
        bytes: Vec<u8>,
        how: Writes,
    },
    Remove {
        held: Held<FileRemoved>,
        path: TreePath,
    },
    /// Whether a staged write of `path` may open, as the one `number` names.
    OpenStaged {
        held: Held<FileWritten>,
        number: u64,
        path: TreePath,
    },
}

/// The batch of a call's change, kept for as long as the branch stands where it was made.
#[derive(Bound)]
pub enum Batched {
    /// None is made.
    Nothing,
    /// `batch`, made on the branch as its head pointed at `tip`.
    At { tip: Tip, batch: Bytes },
}

/// A call under way.
#[derive(Bound)]
pub struct Call {
    /// The branch whose files it is of.
    pub branch: Symbol,
    /// What it asks.
    pub work: Work,
    /// Where the placing of its branch's head stands: once placed, it reads the tree, or appends.
    pub placing: Placing,
    /// The commits, trees, and blobs it has read.
    pub cache: Cache,
    /// What the journal recorded of each blob it only measures.
    pub measured: BTreeMap<Ref<Blob>, Measured>,
    /// The change it appends.
    pub batched: Batched,
}

impl Call {
    /// A call of `work` on `branch`, at its beginning.
    pub fn new(branch: Symbol, work: Work) -> Self {
        Self {
            branch,
            work,
            placing: Placing::Reaching,
            cache: Cache::default(),
            measured: BTreeMap::new(),
            batched: Batched::Nothing,
        }
    }

    /// As [`fail`](Self::fail), its branch's head not placed, as `why` says.
    pub fn unplaced(self, failure: Failure, why: &Str, turn: &mut Turn<'_, JournalMount>) -> Result<(), Fault> {
        turn.log(Level::Warn, format_args!("`{}` could not be placed: {why}", self.branch));

        self.fail(failure, turn)
    }

    /// Answers whoever asked that it came to nothing, and why.
    pub fn fail(self, failure: Failure, turn: &mut Turn<'_, JournalMount>) -> Result<(), Fault> {
        match self.work {
            Work::Read { held, .. } => turn.answer(held, &failure.into())?,
            Work::ReadRange { held, .. } => turn.answer(held, &failure.into())?,
            Work::Stat { held, .. } => turn.answer(held, &failure.into())?,
            Work::List { held } => turn.answer(held, &failure.into())?,
            Work::ListEntries { held, .. } => turn.answer(held, &failure.into())?,
            Work::StatUsage { held, .. } => turn.answer(held, &failure.into())?,
            Work::Write { held, .. } | Work::OpenStaged { held, .. } => turn.answer(held, &failure.into())?,
            Work::Remove { held, .. } => turn.answer(held, &failure.into())?,
        }

        Ok(())
    }

    /// Answers whoever asked a change that it is made.
    pub fn changed(self, turn: &mut Turn<'_, JournalMount>) -> Result<(), Fault> {
        self.answer(Answer::Changed, turn)
    }

    /// Answers whoever asked with `answer`: as failed, when it is no answer of what was asked.
    pub fn answer(self, answer: Answer, turn: &mut Turn<'_, JournalMount>) -> Result<(), Fault> {
        match (self.work, answer) {
            (Work::Read { held, .. }, Answer::File(bytes)) => {
                let read = turn.put(bytes).map_or(FileRead::Failed, |bytes| FileRead::Read { bytes });
                turn.answer(held, &read)?;
            }
            (Work::ReadRange { held, .. }, Answer::Part(part)) => {
                let total_bytes = part.total_bytes;
                let read =
                    turn.put(part.bytes).map_or(RangeRead::Failed, |bytes| RangeRead::Read { bytes, total_bytes });
                turn.answer(held, &read)?;
            }
            (Work::Stat { held, .. }, Answer::Measured(Measured { bytes, modified })) => {
                turn.answer(held, &FileStat::Found { bytes, modified: Some(modified) })?;
            }
            (Work::List { held }, Answer::Paths(paths)) => turn.answer(held, &FilesListed::Listed { paths })?,
            (Work::ListEntries { held, .. }, Answer::Entries(entries)) => {
                turn.answer(held, &EntriesListed::Listed { entries })?;
            }
            (Work::StatUsage { held, .. }, Answer::Usage { files, bytes }) => {
                turn.answer(held, &UsageStat::Found { files, bytes })?;
            }
            (Work::Write { held, .. }, Answer::Changed) => turn.answer(held, &FileWritten::Written)?,
            (Work::Remove { held, .. }, Answer::Changed) => turn.answer(held, &FileRemoved::Removed)?,
            (work, _) => return Self::new(self.branch, work).fail(Failure::Failed, turn),
        }

        Ok(())
    }
}
