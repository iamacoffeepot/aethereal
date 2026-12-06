//! A guest that keeps the journal's books by actor mail alone, beside the journal and the reactors in its engine
//! (ADR-0015, ADR-0063, ADR-0065): it listens to the log as it begins, stages a note as a blob and appends a bump with
//! the move of a head to it, reads its note back from the log and the artifact the head names, and queries the
//! ledger's view through the reactors.

#![no_std]

extern crate alloc;

use aethereal_actor::{
    Answered, Anywhere, Beginning, Fault, Held, Later, Portability, Turn, Upgrade, Upgrades, actor, path,
};
use aethereal_data::{
    Bare, Bound, Budget, Decode, Encode, EncodeError, Kind, KindId, Plain, Reader, Writer, from_bytes, to_bytes,
};
use aethereal_guest_view::{Bump, LEDGER, Total, Totalled};
use aethereal_mobius_journal::framing::BYTES_PER_WRITTEN;
use aethereal_mobius_journal::{
    Advanced, Append, Appended, ArtifactRead, Batch, Blob, Cause, EntriesRead, Entry, FoldError, GetHead, Head,
    HeadBinding, HeadIs, Heads, Journal, Listen, ReadArtifact, ReadEntries, Ref, Seq, Stage, StagePayload, Staged,
    Symbol,
};
use aethereal_mobius_reactor::{QueryView, Reactors, ViewQueried};
use alloc::vec::Vec;
use core::mem;

/// The head that names the clerk's last note.
pub const NOTE: Head<Blob> = Head::new(Symbol::new("clerk/note"));

/// The most entries the clerk reads of the log, from its start, to find its note: more than any test's log holds.
pub const MOST_ENTRIES: u32 = 64;

/// What a clerk is made from: nothing.
#[derive(Plain)]
#[kind(name = "test.clerk_guest.config")]
pub struct ClerkConfig;

/// Bump the ledger by `by`, keeping `by` as a note beside it: answered a [`Noted`] once the append committed and the
/// journal told the clerk the log reached it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.clerk_guest.note")]
pub struct Note {
    pub by: u32,
}

/// What became of a [`Note`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.clerk_guest.noted")]
pub enum Noted {
    /// The note and the bump are entries from `first` to `head`, and the journal has told the clerk the log reached
    /// `heard`, at least `head`.
    Committed { first: Seq, head: Seq, heard: Seq },
    /// The journal did not keep the note.
    Unstaged,
    /// The batch did not write, or the journal did not commit it.
    Refused,
    /// The clerk was on another errand.
    Busy,
}

/// Read back the clerk's last note: from where the log's heads point, and the artifact [`NOTE`] names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.clerk_guest.recall")]
pub struct Recall;

/// What became of a [`Recall`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.clerk_guest.recalled")]
pub enum Recalled {
    /// The note the head names holds `by`.
    Note { by: u32 },
    /// No move of the head, in its kind's layout, is in the entries read.
    Unset,
    /// The journal could not read the log or the note, or neither the log's heads nor the note read.
    Failed,
    /// The clerk was on another errand.
    Busy,
}

/// Ask the ledger's view its total, through the reactors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.clerk_guest.consult")]
pub struct Consult;

/// What became of a [`Consult`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.clerk_guest.consulted")]
pub enum Consulted {
    /// The ledger answered.
    Answer(Totalled),
    /// The ledger answered something else than a [`Totalled`], refused, or is not serving: the reactors' answer did
    /// not hold its total.
    Unanswered,
    /// The clerk was on another errand.
    Busy,
}

/// What the clerk is doing, one errand at a time.
#[derive(Bound)]
enum Errand {
    /// Nothing.
    Idle,
    /// Staging the note `by`.
    Staging { held: Held<Noted>, by: u32 },
    /// Asking the log's head, to append the bump `by` and the move of [`NOTE`] to `note` after it.
    Heading { held: Held<Noted>, by: u32, note: Ref<Blob> },
    /// Appending.
    Appending { held: Held<Noted> },
    /// Waiting to be told the log reached `head`, its append committed from `first`.
    Hearing { held: Held<Noted>, first: Seq, head: Seq },
    /// Reading the log.
    Reading { held: Held<Recalled> },
    /// Reading the note.
    Fetching { held: Held<Recalled> },
    /// Asking the ledger.
    Consulting { held: Held<Consulted> },
}

/// The tag of the staging's answer.
#[derive(Plain)]
#[kind(name = "test.clerk_guest.staging")]
pub struct Staging;

/// The tag of the head's answer.
#[derive(Plain)]
#[kind(name = "test.clerk_guest.heading")]
pub struct Heading;

/// The tag of the append's answer.
#[derive(Plain)]
#[kind(name = "test.clerk_guest.appending")]
pub struct Appending;

/// The tag of the log's page.
#[derive(Plain)]
#[kind(name = "test.clerk_guest.reading")]
pub struct Reading;

/// The tag of the note's read.
#[derive(Plain)]
#[kind(name = "test.clerk_guest.fetching")]
pub struct Fetching;

/// The tag of the ledger's answer.
#[derive(Plain)]
#[kind(name = "test.clerk_guest.consulting")]
pub struct Consulting;

/// A guest actor that depends on the journal and the reactors, and reaches both by their typed paths.
#[derive(Bound, Portability)]
#[kind(name = "test.clerk_guest.clerk")]
pub struct Clerk {
    /// The furthest head the journal told it the log reached.
    heard: Seq,
    errand: Errand,
}

impl Clerk {
    /// Answers the note it waits on once the log has reached its append.
    fn settle(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Errand::Hearing { head, .. } = self.errand else {
            return Ok(());
        };
        if self.heard < head {
            return Ok(());
        }

        let Errand::Hearing { held, first, head } = mem::replace(&mut self.errand, Errand::Idle) else {
            return Ok(());
        };
        turn.answer(held, &Noted::Committed { first, head, heard: self.heard })?;

        Ok(())
    }
}

/// A clerk moves onto new code between errands, and writes no `take_over`: the tests publish no new code for it
/// (ADR-0054).
impl Upgrades for Clerk {
    fn upgrade(&self) -> Upgrade {
        match self.errand {
            Errand::Idle => Upgrade::Now,
            _ => Upgrade::Later,
        }
    }
}

/// `value`'s bare bytes: a query as a view is asked it.
fn bare<T: Encode<Bare>>(value: &T) -> Result<Vec<u8>, EncodeError> {
    let mut out = Writer::<Bare>::new(());
    value.encode(&mut out)?;

    Ok(out.into_bytes())
}

/// The `T` the bare bytes `bytes` hold, when they hold one.
fn from_bare<T: Decode<Bare>>(bytes: &[u8]) -> Option<T> {
    let mut budget = Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN));

    T::decode(&mut Reader::<Bare>::new(bytes, &mut budget, ())).ok()
}

/// Where [`NOTE`] points after `entries`, the log from its start.
fn noted(entries: &[Entry]) -> Result<HeadBinding<Blob>, FoldError> {
    let mut heads = Heads::new();
    for entry in entries {
        heads.apply(entry)?;
    }

    Ok(heads.get(&NOTE))
}

#[actor(parent = Anywhere, depends(Journal, Reactors))]
impl Clerk {
    fn begin(_: ClerkConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(path::<Journal>(())).send(&Listen)?;

        Ok(Self { heard: Seq::ZERO, errand: Errand::Idle })
    }

    #[request]
    fn note(&mut self, Note { by }: Note, turn: &mut Turn<'_, Self>) -> Result<Later<Noted>, Fault> {
        let (held, later) = turn.hold();
        let Errand::Idle = self.errand else {
            turn.answer(held, &Noted::Busy)?;
            return Ok(later);
        };
        let Ok(bytes) = turn.put(by.to_le_bytes().to_vec()) else {
            turn.answer(held, &Noted::Unstaged)?;
            return Ok(later);
        };
        turn.to(path::<Journal>(())).ask(&Stage { payload: StagePayload::Bytes(bytes) }, &Staging)?;
        self.errand = Errand::Staging { held, by };

        Ok(later)
    }

    #[request]
    fn recall(&mut self, _: Recall, turn: &mut Turn<'_, Self>) -> Result<Later<Recalled>, Fault> {
        let (held, later) = turn.hold();
        let Errand::Idle = self.errand else {
            turn.answer(held, &Recalled::Busy)?;
            return Ok(later);
        };
        turn.to(path::<Journal>(())).ask(&ReadEntries { since: Seq::ZERO, limit: MOST_ENTRIES }, &Reading)?;
        self.errand = Errand::Reading { held };

        Ok(later)
    }

    #[request]
    fn consult(&mut self, _: Consult, turn: &mut Turn<'_, Self>) -> Result<Later<Consulted>, Fault> {
        let (held, later) = turn.hold();
        let Errand::Idle = self.errand else {
            turn.answer(held, &Consulted::Busy)?;
            return Ok(later);
        };
        let Some(query) = bare(&Total).ok().and_then(|bytes| turn.put(bytes).ok()) else {
            turn.answer(held, &Consulted::Unanswered)?;
            return Ok(later);
        };
        turn.to(path::<Reactors>(())).ask(&QueryView { view: LEDGER, query }, &Consulting)?;
        self.errand = Errand::Consulting { held };

        Ok(later)
    }

    /// The log moved on: a note waiting for it is answered.
    #[tell]
    fn advanced(&mut self, Advanced { head }: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.heard = self.heard.max(head);

        self.settle(turn)
    }

    #[answer]
    fn staged(
        &mut self,
        (staged, Staging): (Answered<Staged>, Staging),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Errand::Staging { held, by } = mem::replace(&mut self.errand, Errand::Idle) else {
            return Ok(());
        };
        let Answered::Yes(Staged::Stored { reference, .. }) = staged else {
            return Ok(turn.answer(held, &Noted::Unstaged)?);
        };
        let Some(note) = reference.typed::<Blob>() else {
            return Ok(turn.answer(held, &Noted::Unstaged)?);
        };
        turn.to(path::<Journal>(())).ask(&GetHead, &Heading)?;
        self.errand = Errand::Heading { held, by, note };

        Ok(())
    }

    #[answer]
    fn head_is(
        &mut self,
        (head, Heading): (Answered<HeadIs>, Heading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Errand::Heading { held, by, note } = mem::replace(&mut self.errand, Errand::Idle) else {
            return Ok(());
        };
        let Answered::Yes(HeadIs { head: expect_head }) = head else {
            return Ok(turn.answer(held, &Noted::Refused)?);
        };
        let mut batch = Batch::new();
        let staged = batch
            .event(&NOTE.move_to(note).into_event(), Cause::Seed)
            .and_then(|()| batch.event(&Bump { by }, Cause::Seed))
            .and_then(|()| to_bytes(&batch));
        let Some(batch) = staged.ok().and_then(|bytes| turn.put(bytes).ok()) else {
            return Ok(turn.answer(held, &Noted::Refused)?);
        };
        turn.to(path::<Journal>(())).ask(&Append { expect_head, batch }, &Appending)?;
        self.errand = Errand::Appending { held };

        Ok(())
    }

    #[answer]
    fn appended(
        &mut self,
        (appended, Appending): (Answered<Appended>, Appending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Errand::Appending { held } = mem::replace(&mut self.errand, Errand::Idle) else {
            return Ok(());
        };
        let Answered::Yes(Appended::Committed { first, head }) = appended else {
            return Ok(turn.answer(held, &Noted::Refused)?);
        };
        self.errand = Errand::Hearing { held, first, head };

        self.settle(turn)
    }

    #[answer]
    fn entries_read(
        &mut self,
        (read, Reading): (Answered<EntriesRead>, Reading),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Errand::Reading { held } = mem::replace(&mut self.errand, Errand::Idle) else {
            return Ok(());
        };
        let Answered::Yes(EntriesRead::Read { entries, .. }) = read else {
            return Ok(turn.answer(held, &Recalled::Failed)?);
        };
        let bytes = turn.read(&entries);
        let Ok(entries) =
            from_bytes::<Vec<Entry>>(bytes, &mut Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN)))
        else {
            return Ok(turn.answer(held, &Recalled::Failed)?);
        };
        let note = match noted(&entries) {
            Ok(HeadBinding::Current(note)) => note,
            Ok(HeadBinding::Unset | HeadBinding::PriorLayout(_)) => return Ok(turn.answer(held, &Recalled::Unset)?),
            Err(_) => return Ok(turn.answer(held, &Recalled::Failed)?),
        };
        turn.to(path::<Journal>(())).ask(&ReadArtifact { digest: note.digest() }, &Fetching)?;
        self.errand = Errand::Fetching { held };

        Ok(())
    }

    #[answer]
    fn artifact_read(
        &mut self,
        (read, Fetching): (Answered<ArtifactRead>, Fetching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Errand::Fetching { held } = mem::replace(&mut self.errand, Errand::Idle) else {
            return Ok(());
        };
        let Answered::Yes(ArtifactRead::Found { payload, .. }) = read else {
            return Ok(turn.answer(held, &Recalled::Failed)?);
        };
        let bytes = turn.read(&payload);
        let note = from_bytes::<Blob>(bytes, &mut Budget::new(bytes.len().saturating_mul(BYTES_PER_WRITTEN)))
            .ok()
            .and_then(|Blob(bytes)| <[u8; 4]>::try_from(bytes.as_slice()).ok());
        let recalled = note.map_or(Recalled::Failed, |by| Recalled::Note { by: u32::from_le_bytes(by) });
        turn.answer(held, &recalled)?;

        Ok(())
    }

    #[answer]
    fn view_queried(
        &mut self,
        (queried, Consulting): (Answered<ViewQueried>, Consulting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Errand::Consulting { held } = mem::replace(&mut self.errand, Errand::Idle) else {
            return Ok(());
        };
        let total = match queried {
            Answered::Yes(ViewQueried::Answer { kind_key, kind_id, payload })
                if (kind_key, kind_id) == (Totalled::KEY, KindId::of::<Totalled>()) =>
            {
                from_bare::<Totalled>(turn.read(&payload))
            }
            _ => None,
        };
        let consulted = total.map_or(Consulted::Unanswered, Consulted::Answer);
        turn.answer(held, &consulted)?;

        Ok(())
    }
}

aethereal_actor::guest!(Clerk);
