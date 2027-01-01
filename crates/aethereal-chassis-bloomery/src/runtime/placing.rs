//! Where heads point at an exact entry of the log, so a change made from where one points lands only while it still
//! points there (ADR-0068, §3).
//!
//! A head's move says where it goes and not where it came from, so the journal cannot tell one computed from a commit the
//! head has since left. Whoever moves one from where it pointed therefore keeps a [`Place`]: the heads as of some
//! entry, and the log's moves read on from it to the log's head. The change is made from the heads placed, and appended
//! with that entry as `expect_head`. An append refused as `HeadMoved` reads the log on from there, and is sent again
//! when the head has not moved and made again when it has, at most [`MOST_APPENDS`] times.
//!
//! [`Placing`] places the source heads, starting from `BranchView`, which may be short of the log's head:
//!
//! ```text
//! Reaching  ─ InspectReactors ─> Reactors     how far `BranchView` has folded
//! Viewing   ─ QueryView ─> BranchView         where the heads point there, or later
//! Following ─ ReadEntries ─> Journal          the moves since, page by page, to the log's head
//! Placed                                      where every head points at an exact entry
//! ```
//!
//! It does no I/O: its actor asks what each stage waits on, and hands it what was answered.

use super::asked::Asked;
use aethereal_actor::{Answered, Turn};
use aethereal_bloomery_journal::{EntriesRead, Entry, Head, HeadBinding, Heads, ReadEntries, Ref, Seq, Symbol};
use aethereal_bloomery_reactor::{ReactorsSnapshot, View, ViewQueried};
use aethereal_bloomery_tree::Commit;
use aethereal_bloomery_views::{BranchSnapshot, BranchView};
use aethereal_data::{Bound, Budget, Kind, Plain, Str, from_bytes, text};
use core::mem;

/// The most times one change is appended, each but the last refused because the log had moved on.
pub const MOST_APPENDS: u8 = 16;
/// The most entries one read of the log asks for.
const PAGE_ENTRIES: u32 = 256;
/// The least a page of entries may allocate as it is read.
const LEAST_PAGE_BYTES: usize = 1 << 20;

/// Where a branch's head points.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Tip {
    /// Nowhere: no commit was ever made on it.
    Unset,
    /// At this commit.
    At(Ref<Commit>),
}

impl From<Option<Ref<Commit>>> for Tip {
    fn from(commit: Option<Ref<Commit>>) -> Self {
        commit.map_or(Self::Unset, Self::At)
    }
}

/// How often a change was overtaken: its append refused because another writer's landed first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
pub struct Overtaken(u8);

impl Overtaken {
    /// Counts one more append refused.
    ///
    /// # Errors
    ///
    /// Why the change is given up, once it was overtaken [`MOST_APPENDS`] times.
    pub fn again(&mut self) -> Result<(), Str> {
        self.0 = self.0.saturating_add(1);
        if self.0 >= MOST_APPENDS {
            return Err(text!(
                "other writers moved the log on under each of its {MOST_APPENDS} appends, so it was given up: ask again"
            ));
        }

        Ok(())
    }
}

/// How far a page read a [`Place`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reached {
    /// Entries are left to read.
    Short,
    /// The log's head, as it stood when the page was read.
    Head,
}

/// Where heads point as of an entry, read on to the log's head, for a change made from them.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
pub struct Place {
    heads: Heads,
    overtaken: Overtaken,
}

/// The heads as they are known so far, for a change not yet appended.
impl From<Heads> for Place {
    fn from(heads: Heads) -> Self {
        Self { heads, overtaken: Overtaken::default() }
    }
}

impl Place {
    /// The heads placed.
    pub const fn heads(&self) -> &Heads {
        &self.heads
    }

    /// The entry the heads point as of: what a change made from them is appended at.
    pub const fn position(&self) -> Seq {
        self.heads.cursor()
    }

    /// The read of the log that goes on from there.
    pub const fn next_read(&self) -> ReadEntries {
        ReadEntries { since: self.heads.cursor(), limit: PAGE_ENTRIES }
    }

    /// The journal answered [`next_read`](Self::next_read).
    pub fn read<T>(&mut self, answered: &Answered<EntriesRead>, turn: &Turn<'_, T>) -> Result<Reached, Str> {
        let Answered::Yes(EntriesRead::Read { entries, head }) = answered else {
            return Err(text!("the journal did not read its log"));
        };
        let bytes = turn.read(entries);
        let mut budget = Budget::new(bytes.len().saturating_mul(4).max(LEAST_PAGE_BYTES));
        let page = from_bytes::<Vec<Entry>>(bytes, &mut budget)
            .map_err(|error| text!("a page of the journal's log does not read: {error}"))?;
        for entry in &page {
            self.heads.apply(entry).map_err(|error| text!("the journal's log does not fold: {error}"))?;
        }

        let is_through = self.position() >= *head;
        if !is_through && page.is_empty() {
            return Err(text!("the journal read nothing of its log short of its head"));
        }

        Ok(if is_through {
            Reached::Head
        } else {
            Reached::Short
        })
    }

    /// Counts an append of its change refused as `HeadMoved`: the log is then read on, and the change judged again.
    pub fn overtaken(&mut self) -> Result<(), Str> {
        self.overtaken.again()
    }

    /// The artifact `head` points at: none when it is not set, or points at one of another layout.
    pub fn get<K: Kind>(&self, head: &Head<K>) -> Option<Ref<K>> {
        match self.heads.get(head) {
            HeadBinding::Current(reference) => Some(reference),
            HeadBinding::Unset | HeadBinding::PriorLayout(_) => None,
        }
    }

    /// Where the branch `branch` points.
    pub fn tip(&self, branch: Symbol) -> Tip {
        self.get(&Head::<Commit>::new(branch)).into()
    }

    /// Each head of a commit, and the commit.
    pub fn commits(&self) -> impl Iterator<Item = (Symbol, Ref<Commit>)> + '_ {
        self.heads.of_kind()
    }
}

/// The source heads, as they are placed.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
pub enum Placing {
    /// Asking how far `BranchView` has folded.
    Reaching,
    /// Asking `BranchView`, which had folded to `reached`, where the heads point.
    Viewing { reached: Seq },
    /// Reading the log on from where `place` has read, `viewed` what the view told.
    Following { viewed: BranchSnapshot, place: Place },
    /// Every head points where `place` says, as of its position.
    Placed { viewed: BranchSnapshot, place: Place },
}

impl Placing {
    /// The reactors answered how far each view has folded. One that stands no `BranchView` yet, as while it replays the
    /// log it began with, holds a query of it until it does, and what it then tells is taken as of no entry.
    pub fn reached(&mut self, answered: Answered<ReactorsSnapshot>) -> Result<(), Str> {
        let Answered::Yes(ReactorsSnapshot { views, .. }) = answered else {
            return Err(text!("the reactors did not say how far {} has folded", BranchView::NAME));
        };
        let view = views.into_iter().find(|view| view.name == BranchView::NAME);
        *self = Self::Viewing { reached: view.map_or(Seq::ZERO, |view| view.reached_seq) };

        Ok(())
    }

    /// `BranchView` answered where each head points, as of how far it had folded or later.
    pub fn viewed<T>(&mut self, answered: Answered<ViewQueried>, turn: &Turn<'_, T>) -> Result<(), Str> {
        let Self::Viewing { reached } = *self else {
            return Err(out_of_turn());
        };
        let viewed = turn.view_answer::<BranchView>(answered)?;
        let known = viewed.heads.iter().map(|head| Head::<Commit>::new(head.head).move_to(head.commit).into_event());
        let place = Place::from(Heads::known(reached, known));
        *self = Self::Following { viewed, place };

        Ok(())
    }

    /// The journal answered a page of the log.
    pub fn followed<T>(&mut self, answered: &Answered<EntriesRead>, turn: &Turn<'_, T>) -> Result<(), Str> {
        let Self::Following { viewed, mut place } = mem::replace(self, Self::Reaching) else {
            return Err(out_of_turn());
        };
        *self = match place.read(answered, turn)? {
            Reached::Short => Self::Following { viewed, place },
            Reached::Head => Self::Placed { viewed, place },
        };

        Ok(())
    }

    /// An append made at the position placed was refused as `HeadMoved`: the log is read on from there.
    pub fn overtaken(&mut self) -> Result<(), Str> {
        let Self::Placed { viewed, mut place } = mem::replace(self, Self::Reaching) else {
            return Err(out_of_turn());
        };
        place.overtaken()?;
        *self = Self::Following { viewed, place };

        Ok(())
    }
}

/// Why an answer no stage waits on is refused.
fn out_of_turn() -> Str {
    text!("an answer came that nothing waited on")
}
