//! One actor's reading of the journal's log: every entry handed over in the log's order, and none past an entry whose
//! schema is still being read (ADR-0063).
//!
//! An actor that folds the log keeps a [`Follower`] in its state. The follower does no I/O: its actor
//! [asks](NextRead::ask) the [`Journal`](crate::Journal) each [`NextRead`] the follower hands out, hands it back what the
//! journal answered, and folds what it then holds.

use crate::{
    BYTES_PER_WRITTEN, DispatchOutcome, EntriesRead, Entry, GetHead, HeadIs, ReadEntries, ReadSchema, SchemaRead, Seq,
};
use aethereal_actor::{Answered, Askable, Bytes, Lives, NoContext, Seated, Toward, Within};
use aethereal_data::{Bound, Budget, Encode, EncodeError, Kind, KindId, MigrateError, SchemaNodes, from_bytes};
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// The most entries a follower asks for in one read of the log, and so the most it holds.
const PAGE_ENTRIES: u32 = 64;

/// What a follower asks the journal next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextRead {
    /// The log's head, which the journal did not say when it was first asked: answered to [`Follower::head_is`].
    Head(GetHead),
    /// A page of the log: answered to [`Follower::entries_read`].
    Entries(ReadEntries),
    /// The schema an entry is read by: answered to [`Follower::schema_read`].
    Schema(ReadSchema),
}

impl NextRead {
    /// Asks it of the journal, for an actor whose `#[answer]` handlers of [`HeadIs`], [`EntriesRead`], and
    /// [`SchemaRead`] hand its follower what they are answered: `next.ask(&mut turn.to(path::<Journal>(())),
    /// &NoContext)?`. The head is asked for with `head_context`, by which an actor that asks for it to append too tells
    /// the two answers apart; the others go without a context.
    ///
    /// # Errors
    ///
    /// When the ask does not encode.
    pub fn ask<Me, R, C, H, E, S>(
        self,
        journal: &mut Toward<'_, '_, Me, R, Seated, Lives>,
        head_context: &C,
    ) -> Result<(), EncodeError>
    where
        R: Askable<Me, GetHead, C, H> + Askable<Me, ReadEntries, NoContext, E> + Askable<Me, ReadSchema, NoContext, S>,
        C: Kind + Encode<Within>,
    {
        match self {
            Self::Head(get) => journal.ask(&get, head_context)?,
            Self::Entries(read) => journal.ask_bare(&read)?,
            Self::Schema(read) => journal.ask_bare(&read)?,
        };

        Ok(())
    }
}

/// Why a read the journal answered brought the follower nothing. It asks nothing more until the log moves on or its
/// actor [checks](Follower::check) it, so a read that always fails is asked once for each of those, never in a loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unfollowed {
    /// The journal did not say its head.
    Head,
    /// The journal did not read the page after `since`.
    Entries {
        /// The last entry folded.
        since: Seq,
    },
    /// What the journal answered as the page after `since` does not read as the entries that follow it.
    Malformed {
        /// The last entry folded.
        since: Seq,
    },
    /// The journal did not read the schema of `kind_id`, though it may keep one.
    Schema {
        /// The kind's id.
        kind_id: KindId,
    },
}

impl fmt::Display for Unfollowed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Head => write!(f, "the journal did not say its head"),
            Self::Entries { since } => write!(f, "the journal did not read its log after entry {}", since.value()),
            Self::Malformed { since } => {
                write!(f, "the journal's page after entry {} is not the entries that follow it", since.value())
            }
            Self::Schema { kind_id } => write!(f, "the journal did not read the schema of kind {kind_id:?}"),
        }
    }
}

impl Error for Unfollowed {}

/// An entry the fold could not read, which the follower went past.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PassedOver {
    /// Its position.
    pub seq: Seq,
    /// Why the fold could not read it.
    pub why: Unfoldable,
}

impl fmt::Display for PassedOver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "entry {} is passed over: {}", self.seq.value(), self.why)
    }
}

/// Why no fold can read an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unfoldable {
    /// It is written under a prior layout whose schema the journal does not keep.
    NoSchema(KindId),
    /// Its payload does not read as the kind it is folded as.
    Fault(MigrateError),
}

impl fmt::Display for Unfoldable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSchema(kind_id) => write!(f, "the journal keeps no schema of its layout, kind {kind_id:?}"),
            Self::Fault(error) => write!(f, "{error}"),
        }
    }
}

/// An entry handed over to be folded.
#[derive(Debug, Clone, Copy)]
pub struct Followed<'a> {
    /// The entry.
    pub entry: &'a Entry,
    /// The schemas read so far, which [`Entry::dispatch`] reads a prior layout by.
    pub schemas: &'a BTreeMap<KindId, SchemaNodes>,
    /// Whether it was appended after the follower began, rather than being the log's history.
    pub is_live: bool,
}

/// What the log held as the follower began.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
enum History {
    /// The journal has not said yet.
    Unknown,
    /// Every entry up to this one is history, and every later one is live.
    Through(Seq),
}

/// What the follower needs from the journal to go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
enum Needs {
    /// The log's head as it began.
    Head,
    /// The entries after its cursor, once it has folded those it holds.
    Entries,
    /// The schema of the first entry it holds.
    Schema(KindId),
}

/// Where the follower's read is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
enum Reading {
    /// None is out.
    Idle,
    /// The journal owes the answer.
    Asked,
    /// The last one failed, and the next waits for the log to move on or for a check.
    Failed,
}

/// Whether the log is read again though the journal has not said it moved on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
enum Check {
    Unasked,
    Due,
}

/// One actor's place in the log: one read out at a time, and each entry folded once, in order. An entry written under
/// a prior layout holds back every entry after it until the journal answers its schema, so a fold never sees a later
/// event before an earlier one. The follower holds at most the one page it is folding.
///
/// It begins with the log's head asked for: its actor tells the [`Journal`](crate::Journal) [`Listen`](crate::Listen)
/// and asks it [`GetHead`] as it begins.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
pub struct Follower {
    /// The last entry folded or passed over.
    cursor: Seq,
    /// The highest head the journal has said.
    head: Seq,
    history: History,
    needs: Needs,
    reading: Reading,
    check: Check,
    /// The entries read and not folded yet, the next one first.
    page: VecDeque<Entry>,
    schemas: BTreeMap<KindId, SchemaNodes>,
    /// The prior layouts the journal said it keeps no schema of, so none is asked for twice.
    unkept: BTreeSet<KindId>,
}

impl Default for Follower {
    fn default() -> Self {
        Self {
            cursor: Seq::ZERO,
            head: Seq::ZERO,
            history: History::Unknown,
            needs: Needs::Head,
            reading: Reading::Asked,
            check: Check::Unasked,
            page: VecDeque::new(),
            schemas: BTreeMap::new(),
            unkept: BTreeSet::new(),
        }
    }
}

impl Follower {
    /// The last entry folded or passed over.
    #[must_use]
    pub const fn cursor(&self) -> Seq {
        self.cursor
    }

    /// The highest head the journal has said.
    #[must_use]
    pub const fn head(&self) -> Seq {
        self.head
    }

    /// Whether every entry the log held as the follower began is folded.
    #[must_use]
    pub fn is_caught_up(&self) -> bool {
        match self.history {
            History::Unknown => false,
            History::Through(end) => self.cursor >= end,
        }
    }

    /// Whether nothing is out and nothing is left to ask or fold: the log is folded to the highest head said, or the
    /// last read failed.
    #[must_use]
    pub fn is_rested(&self) -> bool {
        match self.reading {
            Reading::Idle => self.page.is_empty() && self.needed().is_none(),
            Reading::Asked => false,
            Reading::Failed => true,
        }
    }

    /// The journal's head is at least `head`.
    pub fn advanced(&mut self, head: Seq) {
        self.head = self.head.max(head);
        self.resume();
    }

    /// Reads the log on once more though the journal has not said it moved on: again after a failed read, or before an
    /// answer that must hold everything appended until now.
    pub fn check(&mut self) {
        self.check = Check::Due;
        self.resume();
    }

    /// The next read to send, when there is one and none is out: it is then out until it is answered. What the
    /// follower holds is [folded](Self::fold) first.
    pub fn next_read(&mut self) -> Option<NextRead> {
        if self.reading != Reading::Idle {
            return None;
        }
        let next = self.needed()?;

        if let NextRead::Entries(_) = next {
            self.check = Check::Unasked;
        }
        self.reading = Reading::Asked;

        Some(next)
    }

    /// The journal answered its head.
    ///
    /// # Errors
    ///
    /// [`Unfollowed::Head`] when it did not.
    pub fn head_is(&mut self, answered: &Answered<HeadIs>) -> Result<(), Unfollowed> {
        if !self.is_owed(Needs::Head) {
            return Ok(());
        }
        let Answered::Yes(HeadIs { head }) = *answered else {
            return Err(self.failed(Unfollowed::Head));
        };

        self.head = self.head.max(head);
        self.history = History::Through(head);
        self.answered();

        Ok(())
    }

    /// The journal answered a page of the log, whose bytes `read` reads: its entries are held to be
    /// [folded](Self::fold).
    ///
    /// # Errors
    ///
    /// [`Unfollowed::Entries`] when the journal did not read it, and [`Unfollowed::Malformed`] when it is not the
    /// entries after the cursor, or is empty short of the head.
    pub fn entries_read<'a>(
        &mut self,
        answered: &Answered<EntriesRead>,
        read: impl FnOnce(&Bytes) -> &'a [u8],
    ) -> Result<(), Unfollowed> {
        if !self.is_owed(Needs::Entries) {
            return Ok(());
        }
        let since = self.cursor;
        let Answered::Yes(EntriesRead::Read { entries, head }) = answered else {
            return Err(self.failed(Unfollowed::Entries { since }));
        };

        let bytes = read(entries);
        let mut budget = Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN));
        let Ok(page) = from_bytes::<Vec<Entry>>(bytes, &mut budget) else {
            return Err(self.failed(Unfollowed::Malformed { since }));
        };
        // An empty page short of the head would be asked for again at once, and forever.
        let is_short = page.is_empty() && since < *head;
        let is_next = follows(&page, since);
        if is_short || !is_next {
            return Err(self.failed(Unfollowed::Malformed { since }));
        }

        self.head = self.head.max(*head);
        self.page = VecDeque::from(page);
        self.answered();

        Ok(())
    }

    /// The journal answered the schema the first entry held is read by: that entry is [folded](Self::fold) next, or
    /// passed over when the journal keeps no such schema.
    ///
    /// # Errors
    ///
    /// [`Unfollowed::Schema`] when the journal could not read it.
    pub fn schema_read(&mut self, answered: Answered<SchemaRead>) -> Result<(), Unfollowed> {
        let Needs::Schema(kind_id) = self.needs else {
            return Ok(());
        };
        if self.reading != Reading::Asked {
            return Ok(());
        }

        match answered {
            Answered::Yes(SchemaRead::Found(found)) => {
                self.schemas.insert(kind_id, found.schema);
            }
            Answered::Yes(SchemaRead::Missing) => {
                self.unkept.insert(kind_id);
            }
            Answered::Yes(SchemaRead::Failed) | Answered::No(_) => {
                return Err(self.failed(Unfollowed::Schema { kind_id }));
            }
        }
        self.answered();

        Ok(())
    }

    /// Hands `fold` each entry held, in order, as far as the first that needs a schema not read yet: that one and all
    /// after it stay, and it is handed over again once its schema is [answered](Self::schema_read). So `fold` changes
    /// nothing for an entry it answers [`DispatchOutcome::NeedsSchema`] of, as [`Entry::dispatch`] runs no handler
    /// then. Answers the entries it could not read, which the follower went past, for the actor to log.
    pub fn fold<R>(&mut self, mut fold: impl FnMut(Followed<'_>) -> DispatchOutcome<R>) -> Vec<PassedOver> {
        let mut passed = Vec::new();
        while let Some(entry) = self.page.front() {
            let seq = entry.seq;
            let is_live = self.history.is_past(seq);
            match fold(Followed { entry, schemas: &self.schemas, is_live }) {
                DispatchOutcome::Unmatched | DispatchOutcome::Handled(_) => {}
                DispatchOutcome::Fault(error) => passed.push(PassedOver { seq, why: Unfoldable::Fault(error) }),
                DispatchOutcome::NeedsSchema(kind_id) if self.is_unread(kind_id) => {
                    self.needs = Needs::Schema(kind_id);
                    break;
                }
                DispatchOutcome::NeedsSchema(kind_id) => {
                    passed.push(PassedOver { seq, why: Unfoldable::NoSchema(kind_id) });
                }
            }
            self.page.pop_front();
            self.cursor = seq;
        }

        passed
    }

    /// What it needs that no answer has brought.
    fn needed(&self) -> Option<NextRead> {
        match self.needs {
            Needs::Head => Some(NextRead::Head(GetHead)),
            Needs::Schema(kind_id) => Some(NextRead::Schema(ReadSchema { kind_id })),
            Needs::Entries => {
                let is_behind = self.cursor < self.head || self.check == Check::Due;
                let is_folded = self.page.is_empty();
                let read = ReadEntries { since: self.cursor, limit: PAGE_ENTRIES };

                (is_behind && is_folded).then_some(NextRead::Entries(read))
            }
        }
    }

    /// Whether the journal owes the answer to `needs`.
    fn is_owed(&self, needs: Needs) -> bool {
        self.reading == Reading::Asked && self.needs == needs
    }

    /// Whether the journal has not answered the schema of `kind_id`.
    fn is_unread(&self, kind_id: KindId) -> bool {
        let is_kept = self.schemas.contains_key(&kind_id);
        let is_unkept = self.unkept.contains(&kind_id);

        !is_kept && !is_unkept
    }

    /// The read out brought what was needed, and the log is read on.
    const fn answered(&mut self) {
        self.reading = Reading::Idle;
        self.needs = Needs::Entries;
    }

    /// The read out failed as `why` says.
    const fn failed(&mut self, why: Unfollowed) -> Unfollowed {
        self.reading = Reading::Failed;

        why
    }

    /// Lets a failed read be asked again.
    fn resume(&mut self) {
        if self.reading == Reading::Failed {
            self.reading = Reading::Idle;
        }
    }
}

impl History {
    /// Whether the entry at `seq` is known to come after the history.
    fn is_past(self, seq: Seq) -> bool {
        match self {
            Self::Unknown => false,
            Self::Through(end) => seq > end,
        }
    }
}

/// Whether `page` is the entries that follow `since`, with none out of place.
fn follows(page: &[Entry], since: Seq) -> bool {
    let mut last = since;
    for entry in page {
        if last.next() != Some(entry.seq) {
            return false;
        }
        last = entry.seq;
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::samples::{Count, entry};
    use crate::{Cause, KindSchema};
    use aethereal_actor::Unanswered;
    use aethereal_data::{Migrate, Plain, to_bytes};
    use aethereal_substrate::Engine;
    use core::num::NonZeroUsize;
    use std::vec;

    /// An event under its present layout.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, Migrate)]
    #[kind(name = "test.journal.noted")]
    struct Noted {
        value: u32,
    }

    /// The same event under the layout it had before a field was dropped.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "test.journal.noted")]
    struct PriorNoted {
        value: u32,
        dropped: u32,
    }

    fn noted(seq: u64, value: u32) -> Entry {
        entry(seq, &Noted { value }, Cause::Seed)
    }

    fn prior(seq: u64, value: u32) -> Entry {
        entry(seq, &PriorNoted { value, dropped: 0 }, Cause::Seed)
    }

    fn page_after(seq: u64) -> NextRead {
        NextRead::Entries(ReadEntries { since: Seq::new(seq), limit: PAGE_ENTRIES })
    }

    fn prior_schema() -> NextRead {
        NextRead::Schema(ReadSchema { kind_id: KindId::of::<PriorNoted>() })
    }

    fn found<K: Kind>() -> Answered<SchemaRead> {
        Answered::Yes(SchemaRead::Found(KindSchema::of::<K>()))
    }

    /// A follower whose journal said `head` as it began, with the first page out.
    fn began_at(head: u64) -> Follower {
        let mut follower = Follower::default();
        assert_eq!(follower.next_read(), None);
        assert_eq!(follower.head_is(&Answered::Yes(HeadIs { head: Seq::new(head) })), Ok(()));
        assert_eq!(follower.next_read(), Some(page_after(0)));

        follower
    }

    /// Answers the page out with the plain bytes `bytes`, read as the log stood at `head`.
    fn answer(follower: &mut Follower, bytes: &[u8], head: u64) -> Result<(), Unfollowed> {
        let mut setup = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 16, 0);
        let Ok(entries) = setup.put_blob(bytes.to_vec()) else {
            panic!("an empty engine has room for a page");
        };
        let read = Answered::Yes(EntriesRead::Read { entries, head: Seq::new(head) });

        follower.entries_read(&read, |_| bytes)
    }

    fn page(follower: &mut Follower, entries: &[Entry], head: u64) -> Result<(), Unfollowed> {
        let bytes = to_bytes(&entries.to_vec()).expect("a page writes");

        answer(follower, &bytes, head)
    }

    /// The position, value, and liveness of each note handed over, in order, and what was passed over.
    fn folded(follower: &mut Follower) -> (Vec<(u64, u32, bool)>, Vec<PassedOver>) {
        let mut notes = Vec::new();
        let passed = follower.fold(|Followed { entry, schemas, is_live }| {
            entry.dispatch(schemas).on(|note: Noted| notes.push((entry.seq.value(), note.value, is_live))).finish()
        });

        (notes, passed)
    }

    #[test]
    fn an_entry_waiting_on_its_schema_holds_back_every_later_one() {
        // Catches entries of a layout the program knows folded ahead of an earlier one waiting on its schema, or the
        // next page read past it, so a fold sees a removal before what it removes.
        let mut follower = began_at(4);
        assert_eq!(page(&mut follower, &[noted(1, 10), prior(2, 20), noted(3, 30)], 4), Ok(()));
        assert_eq!(folded(&mut follower), (vec![(1, 10, false)], vec![]));
        assert_eq!(follower.cursor(), Seq::new(1));

        assert_eq!(follower.next_read(), Some(prior_schema()));
        follower.advanced(Seq::new(5));
        assert_eq!(folded(&mut follower), (vec![], vec![]));
        assert_eq!(follower.next_read(), None);

        assert_eq!(follower.schema_read(found::<PriorNoted>()), Ok(()));
        assert_eq!(folded(&mut follower), (vec![(2, 20, false), (3, 30, false)], vec![]));
        assert!(!follower.is_caught_up());

        assert_eq!(follower.next_read(), Some(page_after(3)));
        assert_eq!(page(&mut follower, &[prior(4, 40), noted(5, 50)], 5), Ok(()));
        assert_eq!(folded(&mut follower), (vec![(4, 40, false), (5, 50, true)], vec![]));
        assert!(follower.is_caught_up());
        assert!(follower.is_rested());
    }

    #[test]
    fn a_layout_the_journal_keeps_no_schema_of_is_passed_over_and_asked_for_once() {
        // Catches a follower stuck behind an entry nothing can read, one that drops it without saying so, or one that
        // asks for the same missing schema at each of its entries.
        let mut follower = began_at(4);
        let damaged = Entry { payload: Vec::new(), ..noted(3, 30) };
        assert_eq!(page(&mut follower, &[prior(1, 10), prior(2, 20), damaged, noted(4, 40)], 4), Ok(()));
        assert_eq!(folded(&mut follower), (vec![], vec![]));
        assert_eq!(follower.next_read(), Some(prior_schema()));
        assert_eq!(follower.schema_read(Answered::Yes(SchemaRead::Missing)), Ok(()));

        let (notes, passed) = folded(&mut follower);
        assert_eq!(notes, vec![(4, 40, false)]);
        let unkept = Unfoldable::NoSchema(KindId::of::<PriorNoted>());
        assert_eq!(
            passed[..2].iter().map(|passed| (passed.seq, &passed.why)).collect::<Vec<_>>(),
            [(Seq::new(1), &unkept), (Seq::new(2), &unkept)]
        );
        assert!(matches!(passed[2..], [PassedOver { why: Unfoldable::Fault(_), .. }]));
        assert_eq!(follower.next_read(), None);
        assert!(follower.is_rested());
    }

    #[test]
    fn a_failed_read_is_asked_again_only_once_the_log_moves_on_or_is_checked() {
        // Catches a read that always fails asked again at once, forever, and one given up for good, or gone past.
        let mut follower = Follower::default();
        assert_eq!(follower.head_is(&Answered::No(Unanswered::Ended)), Err(Unfollowed::Head));
        assert_eq!(follower.next_read(), None);
        follower.check();
        assert_eq!(follower.next_read(), Some(NextRead::Head(GetHead)));
        assert_eq!(follower.head_is(&Answered::Yes(HeadIs { head: Seq::new(2) })), Ok(()));
        assert_eq!(follower.next_read(), Some(page_after(0)));

        let entries = Unfollowed::Entries { since: Seq::ZERO };
        let malformed = Unfollowed::Malformed { since: Seq::ZERO };
        assert_eq!(follower.entries_read(&Answered::Yes(EntriesRead::Failed), |_| &[]), Err(entries));
        assert_eq!(follower.next_read(), None);
        assert!(follower.is_rested());

        follower.check();
        assert_eq!(follower.next_read(), Some(page_after(0)));
        assert_eq!(answer(&mut follower, &[0xff; 3], 2), Err(malformed));
        assert_eq!(follower.next_read(), None);

        follower.advanced(Seq::new(2));
        assert_eq!(follower.next_read(), Some(page_after(0)));
        assert_eq!(page(&mut follower, &[], 2), Err(malformed));
        assert_eq!(follower.next_read(), None);

        follower.check();
        assert_eq!(follower.next_read(), Some(page_after(0)));
        assert_eq!(page(&mut follower, &[noted(2, 20)], 2), Err(malformed));

        follower.check();
        assert_eq!(follower.next_read(), Some(page_after(0)));
        assert_eq!(page(&mut follower, &[prior(1, 10), noted(2, 20)], 2), Ok(()));
        assert_eq!(folded(&mut follower), (vec![], vec![]));
        assert_eq!(follower.next_read(), Some(prior_schema()));
        let schema = Unfollowed::Schema { kind_id: KindId::of::<PriorNoted>() };
        assert_eq!(follower.schema_read(Answered::No(Unanswered::Ended)), Err(schema));
        assert_eq!(follower.next_read(), None);

        follower.check();
        assert_eq!(follower.next_read(), Some(prior_schema()));
        assert_eq!(follower.schema_read(found::<PriorNoted>()), Ok(()));
        assert_eq!(folded(&mut follower), (vec![(1, 10, false), (2, 20, false)], vec![]));
    }

    #[test]
    fn a_check_reads_the_log_once_more_and_a_page_that_reached_the_head_does_not() {
        // Catches a check made while a page is out taken as answered by that page, which may have been read before what
        // the check is for, and a follower that goes on asking for pages past the head.
        let mut follower = began_at(1);
        follower.check();
        assert_eq!(page(&mut follower, &[noted(1, 10)], 1), Ok(()));
        assert_eq!(folded(&mut follower), (vec![(1, 10, false)], vec![]));
        assert!(!follower.is_rested());

        assert_eq!(follower.next_read(), Some(page_after(1)));
        assert_eq!(page(&mut follower, &[], 1), Ok(()));
        assert_eq!(follower.next_read(), None);
        assert!(follower.is_rested());
    }

    #[test]
    fn an_answer_to_nothing_asked_changes_nothing() {
        // Catches a stray answer taken as the read's that is out: a second page folded twice, or a schema kept for the
        // wrong layout.
        let mut follower = began_at(1);
        assert_eq!(follower.schema_read(found::<Count>()), Ok(()));
        assert_eq!(follower.head_is(&Answered::Yes(HeadIs { head: Seq::new(9) })), Ok(()));
        assert_eq!(follower.head(), Seq::new(1));
        assert_eq!(page(&mut follower, &[noted(1, 10)], 1), Ok(()));
        assert_eq!(folded(&mut follower), (vec![(1, 10, false)], vec![]));

        assert_eq!(page(&mut follower, &[noted(1, 10)], 1), Ok(()));
        assert_eq!(folded(&mut follower), (vec![], vec![]));
    }
}
