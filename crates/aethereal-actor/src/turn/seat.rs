//! The shared seat backing `Turn`, `Beginning`, and `Ending` (ADR-0009, ADR-0010, ADR-0017).

use super::Logger;
use super::asked::{Above, Asked, Marks, SlotBinding, SlotState, Stood, has_ended};
use super::beginning::Beginning;
#[cfg(feature = "std")]
use super::origin::Origin;
use super::read::StoodUp;
use super::refused::Refused;
use crate::Actor;
use crate::Submitted;
#[cfg(feature = "std")]
use crate::group::Group;
#[cfg(feature = "guest")]
use crate::guard::SenderType;
#[cfg(feature = "std")]
use crate::job::{WrittenJob, lending_given};
use crate::resource::{self, Reach};
use crate::{
    ActorRef, Actors, ActorsWriter, Asking, Awaited, Children, Claim, Claimed, Code, Declared, DeclaredRef, Due,
    Effect, EngineStats, ErasedActorRef, Fault, Given, Giver, Handle, Instances, Job, JobId, Keeping, Keeps, Listed,
    Listing, Logged, MailId, Mailed, Moves, NotOwed, Owed, Owes, Payload, ProtocolRef, Proving, Recent, RecentStalls,
    Reliant, Resource, Runs, SeatNumber, Seated, Seen, SentAs, Spares, Table, Tie, Tied, Unrun, What, Within, Written,
};
use crate::{
    Birth, BlobId, Bytes, Config, Guests, JobCode, JobType, Kept, Maker, NoDefers, Pool, Publisher, Stored, Utf8,
    Utf8Buffer, config_bytes,
};
use aethereal_data::{
    ActorId, ActorPath, Encode, EncodeError, Kind, KindId, KindKey, KindName, PathSegment, PathTooDeep, Writer,
    generation_key_name,
};
#[cfg(feature = "std")]
use aethereal_data::{ActorKey, Budget, Digest, KeyName, Keyed};
use alloc::boxed::Box;
#[cfg(feature = "std")]
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use core::marker::PhantomData;

/// The published head of an actor kind as the step began: its pinned code blob, content hash, and what its type
/// declares (ADR-0054, ADR-0075).
#[cfg(feature = "std")]
#[derive(Debug, Clone)]
pub struct PublishedHead {
    blob: Bytes,
    hash: Digest,
    declared: DeclaredRef,
}

#[cfg(feature = "std")]
impl PublishedHead {
    /// A pin on the published code blob.
    #[must_use]
    pub const fn blob(&self) -> &Bytes {
        &self.blob
    }

    /// The BLAKE3 content hash of the published code blob.
    #[must_use]
    pub const fn hash(&self) -> Digest {
        self.hash
    }

    /// What the head's actor type declares: its spawner, keying, config schema, dependencies, and handlers.
    #[must_use]
    pub const fn declared(&self) -> &DeclaredRef {
        &self.declared
    }
}

/// Whose turn it is, and what every kind of turn works with.
pub(super) struct Seat<'a> {
    /// The actor, and its seat.
    pub(super) me: Seated,
    pub(super) path: &'a ActorPath,
    /// What stands above the actor, kept when it was stood up, so a send to its parent reads no path.
    pub(super) above: &'a Above,
    pub(super) table: &'a dyn Table,
    /// The children the actor made before this turn's step, whose keys it may not use again.
    pub(super) made: &'a dyn Children,
    pub(super) asked: &'a mut Asked,
    /// The resources the actor keeps, which its resource calls reach (ADR-0010).
    pub(super) keeps: Reach<'a>,
    /// What the actor holds of the proofs it made, which each proof it makes reads and adds to (ADR-0054).
    pub(super) held: Reliant<'a>,
    /// How many pieces of mail this actor has sent, this turn's included, and jobs it has run, which each take a
    /// count among what it sends (ADR-0018).
    pub(super) sent: u64,
    /// How many it had sent as the turn began. Mail it sent before is no turn's of this one, which joins none of it into
    /// a run: a guest's turns of a batch all add to the same buffers, counted on from each other (ADR-0015).
    pub(super) sent_before: u64,
    /// What the actor's type declares (ADR-0013).
    pub(crate) declared: &'a DeclaredRef,
    /// What the turn owes the source of the item it handles (ADR-0017).
    pub(crate) owing: Owing,
    /// When the request the turn handles is due, which an ask that states no deadline of its own inherits: `Never`
    /// when the item is no request, and for a `begin` or a closing turn, which handle none (ADR-0041).
    pub(crate) due: Due,
}

/// The type a refused sender sent its mail as, as the refusal's line names it (ADR-0058).
pub enum SentType {
    /// An actor of the type of this name sent it.
    Of(KindName),
    /// The engine said it, where no actor's code sent it.
    Engine,
    /// A guest refused it, whose host holds the stamp, of a type the guest does not hold (ADR-0015).
    #[cfg(feature = "guest")]
    Unknown,
}

/// The type the engine stamped, by its declaration's name.
impl From<&SentAs> for SentType {
    fn from(sent_as: &SentAs) -> Self {
        match sent_as {
            SentAs::Actor(declared) => Self::Of(declared.name().clone()),
            SentAs::Engine => Self::Engine,
        }
    }
}

impl fmt::Display for SentType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Of(name) => write!(f, "of {name}"),
            Self::Engine => f.write_str("sent by the engine"),
            #[cfg(feature = "guest")]
            Self::Unknown => f.write_str("of an unknown type"),
        }
    }
}

/// What a seat lent for a guarded turn's code written for any sender counted, which the seat it was lent from takes
/// back: how much it sent, and what it owes the source.
#[derive(Clone, Copy)]
pub(super) struct Counted {
    pub(super) sent: u64,
    pub(super) owing: Owing,
}

/// What a turn owes the source of the item it handles (ADR-0017).
///
/// It is read only when the turn answers or holds, so a turn that does neither reads nothing of it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Owing {
    /// What the item is to a request, as its mail says: an answer when it asks one.
    Item(Tie),
    /// Nothing more: it has answered the request, or held it.
    Answered,
    /// It held what it did not owe: its item no request, or one it had answered or held. The turn fails with
    /// [`NotOwed`] once its handler returns.
    Misheld,
}

impl Owing {
    /// What a turn that owes nothing owes.
    pub const NOTHING: Self = Self::Item(Tie::TELL);

    /// The count of the request the turn holds: refused when the item is no request, or it is answered or held.
    pub(super) fn held(self) -> Result<u64, NotOwed> {
        let Self::Item(tie) = self else {
            return Err(NotOwed);
        };
        let Tied::Asks(request) = tie.read() else {
            return Err(NotOwed);
        };

        Ok(request)
    }

    /// The count of the request an answer answers: refused once the request is answered or held, and none when the
    /// item asked for no answer, as a request's kind told does.
    pub(super) fn answers(self) -> Result<Replying, EncodeError> {
        let Self::Item(tie) = self else {
            return Err(EncodeError::Answered);
        };
        let answers = match tie.read() {
            Tied::Asks(count) => Replying::Request(count),
            Tied::Tell | Tied::Answers(_) | Tied::Unanswered(_) => Replying::Nothing,
        };

        Ok(answers)
    }
}

/// What an answer a turn's handler returns answers.
#[derive(Clone, Copy)]
pub(super) enum Replying {
    /// The request of this count, which the item asked.
    Request(u64),
    /// Nothing asked for it: it is dropped.
    Nothing,
}

impl Seat<'_> {
    /// The same seat, lent for a shorter while: what is asked through it is asked of this one, and what it counts is
    /// taken back by [`Self::restore`].
    pub(super) fn reborrow(&mut self) -> Seat<'_> {
        Seat {
            me: self.me,
            path: self.path,
            above: self.above,
            table: self.table,
            made: self.made,
            asked: &mut *self.asked,
            keeps: self.keeps.reborrow(),
            held: self.held.reborrow(),
            sent: self.sent,
            sent_before: self.sent_before,
            declared: self.declared,
            owing: self.owing,
            due: self.due,
        }
    }

    /// What this seat, lent by [`Self::reborrow`], counted: how much it sent, and what it owes the source. Every field is
    /// named, so one added is decided here.
    pub(super) fn counted(self) -> Counted {
        let Seat {
            me: _,
            path: _,
            above: _,
            table: _,
            made: _,
            asked: _,
            keeps: _,
            held: _,
            sent,
            sent_before: _,
            declared: _,
            owing,
            due: _,
        } = self;

        Counted { sent, owing }
    }

    /// Takes back what the seat it lent counted.
    pub(super) const fn restore(&mut self, counted: Counted) {
        self.sent = counted.sent;
        self.owing = counted.owing;
    }

    /// Adds the effect by which this actor asks for `what`.
    pub(super) fn ask(&mut self, what: What) {
        self.asked.buffers.effects.push(Effect::new(self.me, what));
    }

    /// A reference to this actor.
    pub(super) const fn me(&self) -> ErasedActorRef {
        ErasedActorRef::new(self.me)
    }

    /// A reference to the live actor `path` names.
    pub(super) fn resolve(&self, path: &ActorPath) -> Option<ErasedActorRef> {
        self.table.resolve(path).map(ErasedActorRef::new)
    }

    /// The live actor `path` names, when its type has key `key` and keeps every reliance in `relying`: none when
    /// nothing live stands there, an actor of another key does, or it does not keep the protocol (ADR-0006, ADR-0022,
    /// ADR-0076).
    pub(super) fn found(
        &self,
        path: &ActorPath,
        key: KindKey,
        relying: &[crate::Relying],
        replaceable: bool,
    ) -> Option<Seated> {
        let seated = if replaceable {
            let is_own_child = path.parent().as_ref() == Some(self.path);
            if is_own_child {
                self.found_child(self.me.id, &path.last(), key, true)?
            } else {
                self.table.found_binding(path, key)?
            }
        } else {
            if path == self.path {
                let matches = self.declared.key() == key && self.declared.keeps_all(relying);
                return matches.then_some(self.me);
            }
            self.table.found(path, key)?
        };
        if relying.is_empty() {
            return Some(seated);
        }
        let keeps = self
            .declared_at(seated.id)
            .map_or_else(|| self.table.keeps(seated.id, relying), |declared| declared.keeps_all(relying));

        keeps.then_some(seated)
    }

    /// What the actor `path` names has logged, live or ended (ADR-0044).
    pub(super) fn logged(&self, path: &ActorPath) -> Logged<'_> {
        self.table.logged(path)
    }

    /// What every actor has logged most recently from the step `since` on (ADR-0053).
    pub(super) fn recent(&self, since: u64) -> Recent<'_> {
        self.table.recent(since)
    }

    /// The engine's memory against its limits (ADR-0053).
    pub(super) fn engine_stats(&self) -> EngineStats {
        self.table.engine_stats()
    }

    /// Recent slow turns and steps recorded by the engine's causal flight recorder.
    pub(super) fn recent_stalls(&self) -> RecentStalls {
        self.table.recent_stalls()
    }

    /// Each kind's head with what its publish has moved, and each guest behind its kind's head (ADR-0054).
    pub(super) fn moves(&self) -> Moves {
        self.table.moves()
    }

    /// Every live actor currently relying on `target`, paired with its path when known, sorted deterministically by path
    /// then id (ADR-0054, ADR-0075).
    #[cfg(feature = "std")]
    pub(super) fn holders_of(&self, target: ActorId) -> Vec<(ActorId, Option<ActorPath>)> {
        let mut holders = Vec::new();
        self.table.holders(&mut |holder, holding| {
            if holding.iter().any(|&(on, _)| on == target) {
                holders.push((holder, self.table.path_of(holder)));
            }
        });
        holders.sort_by(|left, right| left.1.cmp(&right.1).then_with(|| left.0.bits().cmp(&right.0.bits())));

        holders
    }

    /// Visits every live actor that relies on any guest, with what it relies on each guest for, as the table stood when
    /// the step began (ADR-0054, ADR-0075).
    #[cfg(feature = "std")]
    pub(super) fn holders(&self, mut each: impl FnMut(ActorId, &[(ActorId, crate::Relying)])) {
        self.table.holders(&mut each);
    }

    /// Visits every live guest of `kind` as the table stood when the step began (ADR-0054, ADR-0075).
    #[cfg(feature = "std")]
    pub(super) fn guests_of(&self, kind: &KindName, mut each: impl FnMut(crate::LiveGuest<'_>)) {
        self.table.guests_of(kind, &mut each);
    }

    /// The published head of `kind` as the step began, including its pinned blob, BLAKE3 hash, and declaration
    /// (ADR-0054, ADR-0075).
    #[cfg(feature = "std")]
    pub(super) fn head(&self, instances: &Instances, kind: &KindName) -> Option<PublishedHead> {
        let blob = self.table.head(kind)?;
        let made = instances.guests().named(blob.id(), kind)?;
        let hash = self.table.blob_hash(blob.id()).unwrap_or_else(|| Digest::of(self.read(&blob)));

        Some(PublishedHead { blob, hash, declared: made.declared.clone() })
    }

    /// The content hash of the blob `id` names when the store held it as the step began (ADR-0014, ADR-0075).
    #[cfg(feature = "std")]
    pub(super) fn blob_hash(&self, id: BlobId) -> Option<Digest> {
        if let Some(hash) = self.table.blob_hash(id) {
            return Some(hash);
        }

        self.table.blob(id).map(|stored| Digest::of(stored.bytes()))
    }

    /// Forcibly terminates `child`, a direct live child of this actor, and its live subtree, without running their
    /// closing turns (ADR-0075). Returns `false` and asks nothing when `child` is not a direct live child of this
    /// actor.
    pub(super) fn terminate_child(&mut self, child: ErasedActorRef) -> bool {
        let child_id = child.id();
        let is_table_child = self.table.parent_of(child_id) == Some(self.me.id);
        let is_made_live = self.made.has_made(child_id) && self.table.is_live(child_id);
        let is_stood_child = self.asked.stood.iter().any(|stood| {
            stood.id() == child_id && matches!(stood.above(), Above::Actor(parent, _) if parent.id == self.me.id)
        });
        if !(is_table_child || is_made_live || is_stood_child) {
            return false;
        }
        self.ask(What::Terminate { child: child_id });

        true
    }

    /// Whether the declaration of the type of the actor `id` stands for lists every one of `kinds`: not when one is
    /// missing, or the table holds no such actor (ADR-0016). A type this turn cannot read itself is read by the table.
    pub(super) fn lists(&self, id: ActorId, kinds: &[KindId]) -> bool {
        self.declared_at(id).map_or_else(|| self.table.lists(id, kinds), |declared| declared.lists_all(kinds))
    }

    /// The reference, to `P`, when the declaration of its actor's type keeps every kind of `P`, with the answer `P`
    /// carries for it: none when one is missing or answered otherwise, or the table holds no such actor (ADR-0016). A
    /// cast that answers is a proof, and relies on its actor for what `P` takes, which this actor holds (ADR-0054).
    #[inline]
    pub(super) fn cast<P: Listed>(&mut self, reference: ErasedActorRef) -> Option<ProtocolRef<P>> {
        let on = reference.seated();
        let proves = self.proves(reference.id(), P::PROVING);

        proves.then(|| ProtocolRef::new(on))
    }

    /// Whether the declaration of the type of the actor `on` stands for keeps every kind of the protocol `proving`
    /// reads; when it does, relies on `on` for the protocol (ADR-0016, ADR-0054). A type this turn cannot read itself
    /// is read from the table.
    #[allow(clippy::inline_always, reason = "once for every cast, where the protocol's kinds are constants to fold")]
    #[inline(always)]
    pub(super) fn proves(&mut self, on: ActorId, proving: &Proving) -> bool {
        match self.declared_here(on) {
            Some(declared) => self.proves_kept(on, declared, proving),
            None => self.proves_from_table(on, proving),
        }
    }

    /// As [`Self::proves`], of an actor whose type this turn does not hold, which the table reads as the step began. A
    /// table that holds no other actor's type, a guest's, asks its host, which checks the proof and holds it for the
    /// guest.
    #[allow(clippy::inline_always, reason = "once for every cast, where the protocol's kinds are constants to fold")]
    #[inline(always)]
    pub(super) fn proves_from_table(&mut self, on: ActorId, proving: &Proving) -> bool {
        let Some(declared) = self.table.declared(on) else {
            return self.proves_elsewhere(on, proving);
        };

        // A native actor never moves, so its type is all a proof of it reads, and the field that says it is native is
        // the one a proof of it reads first; most proofs are of one.
        match declared.listing(proving) {
            Listing::Fixed(kept) => kept,
            Listing::Moves => self.proves_guest(on, declared, proving),
        }
    }

    /// As [`Self::proves`], where the table finds no type for `on`: a guest's table, which holds no other actor's
    /// type, asks its host, which checks the proof and holds it for its guest, and a native turn's finds no such actor
    /// live. Kept out of line, as a native turn's table finds the type of every live actor, so a native cast keeps
    /// nothing live for this call.
    #[cold]
    #[inline(never)]
    pub(super) fn proves_elsewhere(&self, on: ActorId, proving: &Proving) -> bool {
        self.table.proves(self.me, on, proving).is_kept()
    }

    /// As [`Self::proves`], of a guest the table holds, whose type as the step began `declared` declares: one this
    /// actor proved the protocol of before, of that type, keeps it, as a guest moves only onto code that keeps what it
    /// is relied on for (ADR-0054).
    #[allow(clippy::inline_always, reason = "once for every cast of a guest, the most of which find it proven")]
    #[inline(always)]
    pub(crate) fn proves_guest(&mut self, on: ActorId, declared: DeclaredRef, proving: &Proving) -> bool {
        let is_proven = match &self.held {
            Reliant::Here(held) => held.proven(on, proving, &declared),
            Reliant::Hosted => false,
        };
        if is_proven {
            return true;
        }

        self.proves_kept(on, declared, proving)
    }

    /// Whether the type `declared` declares, the actor `on` stands for's, keeps every kind of the protocol `proving`
    /// reads; when it does, relies on `on` for the protocol. Kept out of line: of a guest, it is a proof this actor has
    /// not made before, rare beside one it has; and most casts are of actors the table holds.
    #[inline(never)]
    pub(crate) fn proves_kept(&mut self, on: ActorId, declared: DeclaredRef, proving: &Proving) -> bool {
        let kept = proving.kept_by(&declared);
        if kept {
            self.rely(on, proving, declared);
        }

        kept
    }

    /// Relies on the actor `on` stands for for the protocol `proving` reads, which this turn proved of it, reading its
    /// type as `read`: holds what it did not hold yet, asking for each, or, in a guest's code, asks its host, which
    /// checks the proof again and holds it for the guest. Nothing of a native actor (ADR-0054).
    pub(crate) fn rely(&mut self, on: ActorId, proving: &Proving, read: DeclaredRef) {
        let (table, stood) = (self.table, &self.asked.stood_seats);
        let ended = |id: ActorId| has_ended(table, stood, id);
        let effects = &mut self.asked.buffers.effects;
        match &mut self.held {
            // A proof this actor made before, of the same type, writes nothing.
            Reliant::Here(held) if held.proven(on, proving, &read) => {}
            Reliant::Here(held) => {
                let relying = proving.relying().iter().copied();
                held.rely((self.me, on), (proving.id(), read), relying, (&ended, effects));
            }
            Reliant::Hosted => self.table.rely(self.me, on, (proving, read), effects),
        }
    }

    /// A handle that logs as this actor and does nothing else.
    pub(super) const fn logger(&mut self) -> Logger<'_> {
        Logger { me: self.me, asked: self.asked }
    }

    /// Puts `bytes` as a blob made by this actor, whose buffer comes back to it once the blob is freed, and answers
    /// with the first pin on it: refused when they would take this worker past its share of the budget for blobs
    /// (ADR-0014, ADR-0042).
    #[cfg(feature = "std")]
    pub(super) fn put(&mut self, bytes: impl Into<Vec<u8>>) -> Result<Bytes, Refused> {
        self.asked.puts.pinned(bytes.into(), Maker::Actor(self.me))
    }

    /// Puts the text of `buffer` as a blob of text made by this actor, as [`Self::put`] puts bytes: its buffer is
    /// moved, and never checked again. Refused, the buffer goes back to the actor as it drops (ADR-0042, ADR-0062).
    #[cfg(feature = "std")]
    pub(super) fn put_utf8(&mut self, buffer: Utf8Buffer<'_>) -> Result<Utf8, Refused> {
        buffer.put_in(&mut self.asked.puts, Maker::Actor(self.me))
    }

    /// Puts `text`, made outside the turn's pool, as a blob of text made by this actor, as [`Self::put_utf8`] puts a
    /// buffer the pool handed out: moved, and never checked again (ADR-0062).
    #[cfg(feature = "std")]
    pub(super) fn put_utf8_owned(&mut self, mut text: String) -> Result<Utf8, Refused> {
        self.asked.puts.pinned_utf8(&mut text, Maker::Actor(self.me))
    }

    /// What the blob `id` names holds: put by this worker in this step, or in the store.
    ///
    /// # Panics
    ///
    /// Panics when neither holds it, which a pin on it rules out.
    #[cfg(feature = "std")]
    fn stored(&self, id: BlobId) -> &Stored {
        let Some(stored) = self.asked.puts.stored(id).or_else(|| self.table.blob(id)) else {
            panic!("blob store: the blob {id:?} is pinned and not held");
        };

        stored
    }

    /// The bytes of the blob `blob` pins.
    #[cfg(feature = "std")]
    pub(super) fn read(&self, blob: &Bytes) -> &[u8] {
        self.stored(blob.id()).bytes()
    }

    /// The text of the blob `text` pins, as it was put: never checked again (ADR-0062).
    #[cfg(feature = "std")]
    pub(super) fn read_utf8(&self, text: &Utf8) -> &str {
        self.stored(text.id()).text()
    }

    /// The content hash of the blob `blob` pins: the one the store kept, or one computed now and noted for the store
    /// to keep at the fold (ADR-0014).
    #[cfg(feature = "std")]
    pub(super) fn hash(&mut self, blob: &Bytes) -> Digest {
        let id = blob.id();
        if let Some(kept) = self.table.blob_hash(id) {
            return kept;
        }
        let hash = Digest::of(self.read(blob));
        self.asked.puts.hashed(id, hash);

        hash
    }

    /// Adds the effect that watches the actor `of` refers to, with how this turn sees it: live when the table held
    /// it as the step began or it was stood up since, and ended otherwise, since a reference's actor existed
    /// (ADR-0008). The turn's declaration lists the watch, and its type handles endings, as it built (ADR-0013).
    pub(super) fn watch(&mut self, of: ErasedActorRef) {
        let seen = self.seen(of.seated());
        self.ask(What::Watch { of, seen });
    }

    /// How this turn sees `of`, an actor it watches: live when the table held it as the step began or a turn of the
    /// step stood it up, and ended otherwise, as an actor in no seat always is (ADR-0008, ADR-0022).
    pub(super) fn seen(&self, of: Seated) -> Seen {
        let ended = has_ended(self.table, &self.asked.stood_seats, of.id);
        let is_seated = of.seat != SeatNumber::NOWHERE;
        let is_live = !ended && is_seated;

        if is_live {
            Seen::Live
        } else {
            Seen::Ended
        }
    }

    /// The receiver and kind of this turn's last mail, when this actor sent it.
    pub(super) fn last_send(&self) -> Option<(Seated, KindId)> {
        let last = self.asked.buffers.mailed.last()?;
        let is_mine = last.by.id == self.me.id;
        let is_this_turns = last.count > self.sent_before;
        let is_own = is_mine && is_this_turns;

        is_own.then_some((last.to, last.kind))
    }

    /// Encodes `mail` and adds the effect that sends it to the actor `to`, which this actor reaches as it is: one a
    /// typed reference proves, or the sender.
    pub(super) fn write<K: Kind + Encode<Actors>>(&mut self, to: Seated, mail: &K) -> Result<(), EncodeError> {
        // Mail of one kind sent back to back to one receiver is one run.
        let is_like_last = self.last_send().is_some_and(|(last, kind)| last == to && kind == KindId::of::<K>());

        self.write_after(to, mail, is_like_last, Tie::TELL, Due::Never)
    }

    /// Answers `mail` to `to`, the source of the item handled, as its handler returned it: the answer to it, when it
    /// is a request this turn has not answered or held, and refused when it has. An answer to mail that asked for
    /// none is dropped, as nothing waits for it (ADR-0017, ADR-0059).
    pub(super) fn reply<K: Kind + Encode<Actors>>(&mut self, to: Seated, mail: &K) -> Result<(), EncodeError> {
        let Replying::Request(count) = self.owing.answers()? else {
            return Ok(());
        };
        // An answer is a piece of its own, never part of a run.
        self.write_after(to, mail, false, Tie::answers(count), Due::Never)?;
        self.owing = Owing::Answered;

        Ok(())
    }

    /// Asks `mail` of `to`, keeping `context` until it is answered with a kind `answer` names or `due` comes: a
    /// request, filed by the engine once the turn has run, with a pin on each blob the context refers to (ADR-0014,
    /// ADR-0017, ADR-0041).
    pub(super) fn request<K: Kind + Encode<Actors>, C: Encode<Within>>(
        &mut self,
        to: Seated,
        mail: &K,
        answer: KindId,
        context: &C,
        due: Due,
    ) -> Result<(), EncodeError> {
        let context = Written::of(context)?;
        let count = self.sent + 1;
        self.write_after(to, mail, false, Tie::asks(count), due)?;
        self.asked.asks.push((self.me, Awaited::Request(Asking { count, answer, context, lent: Vec::new(), due })));

        Ok(())
    }

    /// Runs `job`, keeping `context` until it is answered with a `J::Done` (ADR-0018): it takes the next count of what
    /// this actor sends, as a piece of mail would, which with the actor is the job's id. Each resource the job holds,
    /// one this turn gave, goes with it, as a gift goes with mail. A job whose type fills buffers is lent the largest
    /// buffer this actor keeps, out of `pool` (ADR-0042). In a guest's code, its host reads the job from its records and files it as
    /// it is filed here (ADR-0015).
    #[cfg(feature = "std")]
    pub(super) fn run<J: Job, C: Encode<Within>>(
        &mut self,
        job: &J,
        context: &C,
        pool: &mut Pool<'_>,
    ) -> Result<JobId, Unrun> {
        let WrittenJob { bytes, lent, carried } = lending_given(job).map_err(Unrun::Unwritten)?;
        let context = Written::of(context).map_err(Unrun::Unwritten)?;
        let given = self.give_to_job(&carried).map_err(Unrun::Unwritten)?;
        let buffers = pool.lend(J::FILLS);
        self.sent += 1;
        let count = self.sent;
        let id = JobId::new(MailId { sender: self.me.id, count });
        let answer = KindId::of::<J::Done>();
        let refers = lent.iter().map(Bytes::id).collect();
        let code = JobCode::Native(JobType::of::<J>());
        let submitted = Submitted { by: self.me, count, code, answer, bytes, refers, buffers, given };
        self.asked.buffers.jobs.push(submitted);
        // A job is cancelled by its asker, and inherits no deadline (ADR-0041).
        self.asked.asks.push((self.me, Awaited::Job(Asking { count, answer, context, lent, due: Due::Never })));

        Ok(id)
    }

    /// Takes out each resource `carried` names, which a job this turn runs holds, to go with the job: each must be one
    /// this turn gave and nothing carries. A guest's job is given none: its host runs it from its kind alone, with no
    /// resource beside its bytes (ADR-0015, ADR-0018).
    #[cfg(feature = "std")]
    pub(super) fn give_to_job(&mut self, carried: &[u64]) -> Result<Vec<Kept>, EncodeError> {
        // Most jobs are given no resource.
        if carried.is_empty() {
            return Ok(Vec::new());
        }
        match self.keeps {
            Reach::Here(..) => resource::carry_to_job(&mut self.asked.buffers.gifts, carried, self.me),
            Reach::Claimed => Err(EncodeError::NotCarried { name: "Given" }),
        }
    }

    /// Cancels the job `job`, when this actor ran it (ADR-0018).
    pub(super) fn cancel(&mut self, job: JobId) {
        let is_own = job.mail().sender == self.me.id;
        if is_own {
            self.asked.buffers.cancelled.push(job);
        }
    }

    /// Holds the request the turn handles, from `source`, to be answered with a kind `answer` names in a later turn
    /// (ADR-0017): refused when the turn owes it no answer.
    pub(super) fn hold(&mut self, source: Seated, answer: KindId) -> Result<Owed, NotOwed> {
        let request = self.owing.held()?;
        self.owing = Owing::Answered;
        let owed = Owed { holder: self.me, asker: source, request };
        self.asked.owes.push(Owes::Holds { owed, answer });

        Ok(owed)
    }

    /// Notes that the turn held what it did not owe, so it fails once its handler returns, and answers the debt the
    /// held request it is handed names: the request of the count nought, which no actor sends, so letting it go lets
    /// go of no debt (ADR-0017).
    #[cold]
    #[inline(never)]
    pub(super) fn misheld(&mut self, source: Seated) -> Owed {
        self.owing = Owing::Misheld;

        Owed { holder: self.me, asker: source, request: 0 }
    }

    /// Answers the debt `owed` with `mail`: on the chain of this turn, checked by the engine once the turn has run to
    /// be one its actor holds, of the kind of `mail` (ADR-0017).
    pub(super) fn answer<K: Kind + Encode<Actors>>(&mut self, owed: Owed, mail: &K) -> Result<(), EncodeError> {
        self.write_after(owed.asker, mail, false, Tie::answers(owed.request), Due::Never)?;
        self.asked.owes.push(Owes::Answers { owed, answer: KindId::of::<K>() });

        Ok(())
    }

    /// As [`Self::write`], knowing whether `to` and the kind are those of the turn's last send, tied as `tie` says and
    /// due as `due` says.
    pub(super) fn write_after<K: Kind + Encode<Actors>>(
        &mut self,
        to: Seated,
        mail: &K,
        is_like_last: bool,
        tie: Tie,
        due: Due,
    ) -> Result<(), EncodeError> {
        let bytes = self.encode(mail)?;
        self.carry(to)?;
        self.sent += 1;
        let kind = KindId::of::<K>();
        // Mail of one kind to one receiver, sent back to back by sends the turn named or through a reference, is one run:
        // one effect, one item in its stream.
        if is_like_last
            && let Some(last) = self.asked.buffers.mailed.last_mut()
            && last.count + u64::from(last.bytes.pieces()) == self.sent
            && last.tie.is_tell()
            && let Some(joined) = last.bytes.joined(bytes)
        {
            last.bytes = joined;
            return Ok(());
        }
        let sent_as = SentAs::Actor(self.declared.clone());
        self.asked.buffers.mailed.push(Mailed { by: self.me, sent_as, to, count: self.sent, kind, bytes, tie, due });

        Ok(())
    }

    /// Encodes `mail` once and sends it to each of `to`, which this actor reaches as each is: one a typed reference
    /// proves. Each is its own piece of mail, with its own count, in the order `to` gives, as if each were sent alone;
    /// all of them read the one copy of its bytes, and of the pins it holds.
    pub(super) fn write_to_all<K: Kind + Encode<Actors>>(
        &mut self,
        to: impl ExactSizeIterator<Item = Seated>,
        mail: &K,
    ) -> Result<(), EncodeError> {
        // Nothing is written for no one.
        if to.len() == 0 {
            return Ok(());
        }
        let bytes = self.encode(mail)?;
        // One resource has one owner, so it goes to no more than one receiver (ADR-0010).
        if !self.asked.carrying.is_empty() {
            self.asked.carrying.clear();
            return Err(EncodeError::NotCarried { name: "Given" });
        }
        let (kind, sent_as) = (KindId::of::<K>(), SentAs::Actor(self.declared.clone()));
        for to in to {
            self.sent += 1;
            let (count, tie, due) = (self.sent, Tie::TELL, Due::Never);
            self.asked.buffers.mailed.push(Mailed {
                by: self.me,
                sent_as: sent_as.clone(),
                to,
                count,
                kind,
                bytes,
                tie,
                due,
            });
        }

        Ok(())
    }

    /// Writes `mail` into the worker's arena, with the pins on the blobs it refers to, and answers where it lies. The
    /// tickets of the resources it holds are noted, for [`Self::carry`].
    pub(super) fn encode<K: Kind + Encode<Actors>>(&mut self, mail: &K) -> Result<Payload, EncodeError> {
        #[cfg(feature = "std")]
        let carrying = &mut self.asked.carrying;
        #[cfg(feature = "std")]
        let bytes = self.asked.arena.write_holding(|bytes, held| {
            let mut out = Writer::<Actors>::appending(bytes, ActorsWriter::carrying(held, carrying));
            let written = mail.encode(&mut out);

            (out.into_bytes(), written)
        });
        #[cfg(not(feature = "std"))]
        let bytes = self.asked.arena.write(|bytes| {
            let mut out = Writer::<Actors>::appending(bytes, ActorsWriter::new());
            let written = mail.encode(&mut out);

            (out.into_bytes(), written)
        });
        // Mail that did not write carries nothing it began to write.
        if bytes.is_err() {
            self.asked.carrying.clear();
        }

        bytes
    }

    /// Carries each resource the mail just written holds to `to`, with that mail, the next this actor sends: refused
    /// when one is not a resource this turn gave and no other mail carries (ADR-0010).
    #[inline]
    pub(super) fn carry(&mut self, to: Seated) -> Result<(), EncodeError> {
        // Most mail carries no resource.
        if self.asked.carrying.is_empty() {
            return Ok(());
        }
        let carried = match self.keeps {
            Reach::Here(..) => {
                let mail = MailId { sender: self.me.id, count: self.sent + 1 };
                resource::carry(&mut self.asked.buffers.gifts, &self.asked.carrying, self.me, to, mail)
            }
            // A guest's sends are counted by its host, so what it claims names the send by its place in the call.
            Reach::Claimed => {
                let send = self.asked.buffers.mailed.iter().map(|mailed| mailed.bytes.pieces()).sum();
                self.claim_carried(Claimed::Carried { send })
            }
        };
        self.asked.carrying.clear();

        carried
    }

    /// Claims each resource the bytes just written hold as gone with `what`: refused, claiming none, when one is not a
    /// resource this guest's turn claimed as given and nothing has carried or taken since (ADR-0015).
    pub(super) fn claim_carried(&mut self, what: Claimed) -> Result<(), EncodeError> {
        let claims = &self.asked.claims;
        let every = self.asked.carrying.iter().all(|ticket| resource::is_loose_claim(claims, self.me, *ticket));
        if !every {
            return Err(EncodeError::NotCarried { name: "Given" });
        }
        let me = self.me;
        self.asked.claims.extend(self.asked.carrying.iter().map(|&ticket| Claim { by: me, ticket, what }));

        Ok(())
    }

    /// Hands the resources `carried` names to the config of a child of other code: each must be one this turn gave and
    /// nothing carries. Natively they stay this actor's gifts for the child to take; a guest claims them as given in
    /// the config, and its host hands them to the child as it begins it (ADR-0015).
    #[cfg(feature = "std")]
    pub(super) fn hand_config(&mut self, carried: &[u64]) -> Result<(), EncodeError> {
        // Most configs hold no resource.
        if carried.is_empty() {
            return Ok(());
        }
        match self.keeps {
            Reach::Here(..) => {
                let by = Giver::Actor(self.me);
                let gifts = &self.asked.buffers.gifts;
                let every = carried.iter().all(|ticket| gifts.iter().any(|gift| gift.is_loose(by, *ticket)));
                if every {
                    Ok(())
                } else {
                    Err(EncodeError::NotCarried { name: "Given" })
                }
            }
            Reach::Claimed => {
                self.asked.carrying.clear();
                self.asked.carrying.extend_from_slice(carried);
                let claimed = self.claim_carried(Claimed::Configured);
                self.asked.carrying.clear();

                claimed
            }
        }
    }

    /// Keeps `value` as this actor's own, under a ticket no other resource has had, and answers with the handle to it
    /// (ADR-0010).
    pub(super) fn keep<R: Resource>(&mut self, value: R) -> Result<Handle<R>, Fault> {
        let ticket = self.asked.puts.ticket();

        self.keeps.keep(ticket, value)
    }

    /// The resource `handle` names, this actor's own.
    pub(super) fn open<R: Resource>(&mut self, handle: &Handle<R>) -> Result<&mut R, Fault> {
        self.keeps.open(handle)
    }

    /// The resource `handle` names, this actor's own, shared.
    pub(super) fn resource<R: Resource>(&self, handle: &Handle<R>) -> Result<&R, Fault> {
        self.keeps.resource(handle)
    }

    /// Removes the resource `handle` names from this actor's own keeping and answers with its value.
    #[cfg(feature = "std")]
    pub(super) fn remove<R: Resource>(&mut self, handle: Handle<R>) -> Result<R, Fault> {
        self.keeps.remove(handle)
    }

    /// Gives up the resource `handle` names, and answers with what names it on its way: dropped at the end of the
    /// turn unless mail carries it, or a child this turn stands up takes it from its config.
    pub(super) fn give<R: Resource>(&mut self, handle: Handle<R>) -> Result<Given<R>, Fault> {
        self.keeps.give(self.me, handle, &mut self.asked.buffers.gifts, &mut self.asked.claims)
    }

    /// Takes the resource `given` names, which came with the mail being handled, from `source`, as this actor's own.
    pub(super) fn take_arrived<R: Resource>(&mut self, given: Given<R>, source: Seated) -> Result<Handle<R>, Fault> {
        self.keeps.take_arrived(self.me, given, source, &mut self.asked.claims)
    }

    /// Takes the resource `given` names, which this actor's config holds, as its own: given by the actor above it, or
    /// by the chassis to a root.
    pub(super) fn take_config<R: Resource>(&mut self, given: Given<R>) -> Result<Handle<R>, Fault> {
        let by = Giver::above(self.above);

        self.keeps.take_config(self.me, given, by, &mut self.asked.buffers.gifts, &mut self.asked.claims)
    }

    /// What the type of the actor `id` stands for declares: this actor, its parent, a child this turn stood up, or one
    /// the table holds. An actor's own `begin`, and its parent's, may run before the table holds either.
    pub(crate) fn declared_at(&self, id: ActorId) -> Option<DeclaredRef> {
        self.declared_here(id).or_else(|| self.table.declared(id))
    }

    /// What the type of the actor `id` stands for declares, when this turn holds it without the table: this actor,
    /// its parent, or a child this turn stood up.
    pub(crate) fn declared_here(&self, id: ActorId) -> Option<DeclaredRef> {
        let is_me = id == self.me.id;
        if is_me {
            return Some(self.declared.clone());
        }
        if let Above::Actor(parent, declared) = self.above {
            let is_parent = id == parent.id;
            if is_parent {
                return Some(declared.clone());
            }
        }

        self.asked.stood_declared(id)
    }

    /// The type a guest's refused sender sent its mail as, `sent_as`, its host's stamp, as the refusal names it. A guest
    /// holds no other actor's type, and its host answers only whether the stamp is a type the guest names: so it names
    /// the stamp by the types it holds, its own and its parent's, and never by what the table holds of the sender now
    /// (ADR-0015, ADR-0058).
    #[cfg(feature = "guest")]
    pub(crate) fn hosted_type(&self, sent_as: SenderType<'_>) -> SentType {
        let parent = match self.above {
            Above::Actor(_, declared) => Some(declared.as_declared()),
            Above::Chassis | Above::Elsewhere(_) => None,
        };
        let mut held = [Some(self.declared.as_declared()), parent].into_iter().flatten();

        held.find(|declared| sent_as.is(declared.id()))
            .map_or(SentType::Unknown, |declared| SentType::Of(declared.name().clone()))
    }

    /// The actor this one stands beneath, and its seat, live or not: none for a root.
    pub(crate) const fn above(&self) -> Option<Seated> {
        match self.above {
            Above::Chassis => None,
            Above::Actor(parent, _) | Above::Elsewhere(parent) => Some(*parent),
        }
    }

    /// The child `segment` names beneath this actor, and its seat, when it was made: stood up in this turn, or
    /// before.
    pub(super) fn child(&self, segment: &PathSegment) -> Option<Seated> {
        let id = self.table.child(self.me.id, segment);
        let seat = self.asked.stood_seat(id).or_else(|| self.table.child_seat(id))?;

        Some(Seated { id, seat })
    }

    /// The child `segment` names beneath the actor `parent`, and its seat, when one of key `key` is live there, or
    /// this actor stood it up in this turn (ADR-0006, ADR-0022). A guest asks its host once, and once more for a child
    /// of its own that its host does not hold, to look among those this turn stood up.
    pub(super) fn found_child(
        &self,
        parent: ActorId,
        segment: &PathSegment,
        key: KindKey,
        replaceable: bool,
    ) -> Option<Seated> {
        if replaceable {
            let is_mine = parent == self.me.id;
            if is_mine {
                let slot_id = self.table.child(parent, segment);
                match self.asked.bound_slot(slot_id) {
                    SlotState::Bound(target) => {
                        let seat = self.asked.stood_seat(target).or_else(|| self.table.child_seat(target))?;
                        let is_key = self.declared_at(target).is_some_and(|declared| declared.key() == key);
                        return is_key.then_some(Seated { id: target, seat });
                    }
                    SlotState::Unbound => return None,
                    SlotState::Unchanged => {}
                }
            }

            return self.table.reach_child_binding(parent, segment, key);
        }
        let found = self.table.reach_child(parent, segment, key);
        let is_mine = parent == self.me.id;
        if found.is_some() || !is_mine {
            return found;
        }
        let id = self.table.child(parent, segment);
        let seat = self.asked.stood_seat(id)?;
        let is_key = self.asked.stood_declared(id).is_some_and(|declared| declared.key() == key);

        is_key.then_some(Seated { id, seat })
    }

    /// Stands up a child of type `C` under `key`: adds its spawn effect, then runs its `begin` here, lent `instances`.
    /// A guest begins only its own types here, and asks its host to begin a child of any other (ADR-0015).
    pub(super) fn spawn<C: Actor>(
        &mut self,
        instances: &mut Instances,
        key: &C::Key,
        config: C::Config,
    ) -> Result<ActorRef<C>, Refused> {
        let logical = PathSegment::new(C::NAME, key);
        let (segment, path, id, replacing) = self.prepare_spawn(&logical, C::REPLACEABLE)?;
        let declared = Declared::of::<C>();
        self.staged(declared)?;
        self.reaching(declared)?;
        #[cfg(feature = "std")]
        if !instances.is_own(declared) {
            let guests = instances.guests();
            let config = config_bytes(&config).map_err(|_| Refused::NotMade)?;
            let from = Code::Linked(declared);

            let child =
                self.spawn_other(instances, id, &segment, path, from, &config, replacing, |config, birth| {
                    guests.begin_linked(declared, config, birth)
                })?;

            return Ok(ActorRef::new(child));
        }
        let (me, before) = self.ask_spawn(id, &segment, Code::Linked(declared));
        self.record_replacing(&replacing, id);

        let stood_before = self.asked.stood.len();
        let above = Above::Actor(self.me, self.declared.clone());
        let table = self.table;
        let asked = &mut *self.asked;
        let mut keeping = Keeping::default();
        // A child begun in a guest's code claims what it keeps, as its parent does (ADR-0015), and keeps no buffer past
        // its beginning, as a native child's own buffers are kept with it.
        let mut spares = Spares::new();
        let keeps = match self.keeps {
            Reach::Here(..) => keeping.keeps(),
            Reach::Claimed => Keeps::Claimed(&mut spares),
        };
        let (keeps, pool, held) = keeps.split(asked.most_kept_bytes);
        let declared_ref = Declared::of_ref::<C>();
        let child = Seat {
            me,
            path: &path,
            above: &above,
            table,
            made: &(),
            asked,
            keeps,
            held,
            sent: 0,
            sent_before: 0,
            declared: declared_ref,
            owing: Owing::NOTHING,
            due: Due::Never,
        };
        let began = C::begin(config, &mut Beginning { seat: child, instances, pool, of: PhantomData });
        match began {
            Ok(actor) => {
                self.stand(me, path, above, declared_ref.clone(), Box::new(actor), keeping);

                Ok(ActorRef::new(me))
            }
            Err(fault) => {
                self.take_back(before, stood_before, me.seat);
                self.rollback_replacing(replacing);

                Err(Refused::Began(fault))
            }
        }
    }

    /// Stands up a child of type `C` under `key` whose code is the blob `origin` names: the head the heads view shows
    /// for `C`'s kind, or a blob this actor holds. Adds its spawn effect, then has the blob's host run its `begin` here,
    /// in its part's instance of the blob, lent `instances` (ADR-0009, ADR-0015, ADR-0054). Refused when `C`'s kind has
    /// no head, or the blob makes no actor of `C`'s type, as `C` declares it.
    #[cfg(feature = "std")]
    pub(super) fn spawn_from<C: Actor>(
        &mut self,
        instances: &mut Instances,
        origin: Origin<'_>,
        key: &C::Key,
        config: &C::Config,
    ) -> Result<ActorRef<C>, Refused> {
        let logical = PathSegment::new(C::NAME, key);
        let (segment, path, id, replacing) = self.prepare_spawn(&logical, C::REPLACEABLE)?;
        let declared = Declared::of::<C>();
        self.staged(declared)?;
        self.reaching(declared)?;
        let head;
        let (code, is_locked) = match origin {
            Origin::Head => {
                head = self.table.head(declared.name()).ok_or(Refused::NoHead)?;
                (&head, false)
            }
            Origin::Blob(code) => (code, false),
            Origin::Locked(code) => (code, true),
        };
        let guests = instances.guests();
        let made = guests.made(code.id(), declared).ok_or(Refused::NotMade)?;
        let config = config_bytes(config).map_err(|_| Refused::NotMade)?;
        let from = if is_locked {
            Code::Locked(made.clone())
        } else {
            Code::Blob(made.clone())
        };

        let child = self.spawn_other(instances, id, &segment, path, from, &config, replacing, |config, birth| {
            if is_locked {
                guests.begin_locked(code, &made, config, birth)
            } else {
                guests.begin(code, &made, config, birth)
            }
        })?;

        Ok(ActorRef::new(child))
    }

    /// Stands up a child of the kind named `kind` under `key`, from the head the heads view shows for the kind, held
    /// by a reference proven for `P`: adds its spawn effect, then has the head's host run its `begin` here, lent
    /// `instances`, and relies on the child for `P`, held by this actor (ADR-0054, ADR-0059). Refused, before any of the
    /// child's code runs, when the kind has no head; when the head's type does not stand beneath this actor's, or
    /// under a key of `key`'s keying; when it does not keep what a reference proven for `P` relies on it for; when it
    /// is not configured by `config`'s kind; and as a spawn from a blob is.
    #[cfg(feature = "std")]
    pub(super) fn spawn_named<P: Listed, K: ActorKey, C: Kind + Encode<Actors>>(
        &mut self,
        instances: &mut Instances,
        kind: &KindName,
        key: &K,
        config: &C,
    ) -> Result<ProtocolRef<P>, Refused> {
        self.spawn_named_from(instances, Origin::Head, kind, key, config)
    }

    /// Stands up a child of the kind named `kind` under `key`, from `origin` ([`Origin::Head`], [`Origin::Blob`], or
    /// [`Origin::Locked`]), held by a reference proven for `P` (ADR-0054, ADR-0059).
    #[cfg(feature = "std")]
    pub fn spawn_named_from<P: Listed, K: ActorKey, C: Kind + Encode<Actors>>(
        &mut self,
        instances: &mut Instances,
        origin: Origin<'_>,
        kind: &KindName,
        key: &K,
        config: &C,
    ) -> Result<ProtocolRef<P>, Refused> {
        let segment = PathSegment::new(kind.clone(), key);

        self.spawn_named_inner::<P>(
            instances,
            origin,
            kind,
            segment,
            K::KEYED,
            |declared, _| {
                if declared.config() != KindId::of::<C>() {
                    return Err(Refused::Config);
                }

                Ok(())
            },
            || config_bytes(config).map_err(|_| Refused::NotMade),
        )
    }

    /// Stands up a child of the kind named `kind` under dynamic optional `key`, from its published head, validating
    /// `config_bytes` against `Declared::config_schema()` (ADR-0054, ADR-0059, ADR-0075).
    #[cfg(feature = "std")]
    pub(super) fn spawn_named_raw<P: Listed>(
        &mut self,
        instances: &mut Instances,
        kind: &KindName,
        key: Option<&KeyName>,
        config_bytes: &[u8],
    ) -> Result<ProtocolRef<P>, Refused> {
        self.spawn_named_raw_from(instances, Origin::Head, kind, key, config_bytes)
    }

    /// Stands up a child of the kind named `kind` under dynamic optional `key`, from `origin` ([`Origin::Head`],
    /// [`Origin::Blob`], or [`Origin::Locked`]), validating `config_bytes` against `Declared::config_schema()`
    /// (ADR-0054, ADR-0059, ADR-0075).
    #[cfg(feature = "std")]
    pub fn spawn_named_raw_from<P: Listed>(
        &mut self,
        instances: &mut Instances,
        origin: Origin<'_>,
        kind: &KindName,
        key: Option<&KeyName>,
        config_bytes: &[u8],
    ) -> Result<ProtocolRef<P>, Refused> {
        let (segment, keyed) = match key {
            None => (PathSegment::new(kind.clone(), &()), Keyed::Singleton),
            Some(key) => (PathSegment::instanced(kind.clone(), key.clone()), Keyed::Instanced),
        };

        self.spawn_named_inner::<P>(
            instances,
            origin,
            kind,
            segment,
            keyed,
            |declared, read_limit| {
                let schema = declared.config_schema().nodes();
                let mut budget = Budget::new(read_limit);
                schema.validate_bytes(config_bytes, &mut budget).map_err(|_| Refused::Config)
            },
            || Ok(Config { bytes: config_bytes.to_vec(), held: Vec::new(), carried: Vec::new() }),
        )
    }

    /// Shared implementation of `spawn_named_from` and `spawn_named_raw_from`.
    #[cfg(feature = "std")]
    #[allow(clippy::too_many_arguments, reason = "origin, kind, segment, keying, validators, and instances")]
    fn spawn_named_inner<P: Listed>(
        &mut self,
        instances: &mut Instances,
        origin: Origin<'_>,
        kind: &KindName,
        logical: PathSegment,
        keyed: Keyed,
        check_config: impl FnOnce(&Declared, usize) -> Result<(), Refused>,
        build_config: impl FnOnce() -> Result<Config, Refused>,
    ) -> Result<ProtocolRef<P>, Refused> {
        let head;
        let (code, is_locked) = match origin {
            Origin::Head => {
                head = self.table.head(kind).ok_or(Refused::NoHead)?;
                (&head, false)
            }
            Origin::Blob(code) => (code, false),
            Origin::Locked(code) => (code, true),
        };
        let guests = instances.guests();
        let made = guests.named(code.id(), kind).ok_or(Refused::NotMade)?;
        let declared = made.declared.clone();

        // This actor's type names no type of the child's, so where it stands and how it is keyed are read from the blob's
        // declaration, as a guest's host reads a guest's spawn (ADR-0022).
        let stands = declared.admits(self.declared.id());
        let is_keyed_alike = declared.keyed() == keyed;
        let is_placed = stands && is_keyed_alike;
        if !is_placed {
            return Err(Refused::Unplaced);
        }
        let (segment, path, id, replacing) = self.prepare_spawn(&logical, declared.is_replaceable())?;

        // What the reference is proven for is what the child is relied on for, which its own code must keep too.
        if !P::PROVING.kept_by(&declared) {
            return Err(Refused::Nonconforming);
        }
        check_config(&declared, instances.read_limit())?;
        self.staged(&declared)?;
        self.reaching(&declared)?;
        let config = build_config()?;
        let from = if is_locked {
            Code::Locked(made.clone())
        } else {
            Code::Blob(made.clone())
        };

        let child = self.spawn_other(instances, id, &segment, path, from, &config, replacing, |config, birth| {
            if is_locked {
                guests.begin_locked(code, &made, config, birth)
            } else {
                guests.begin(code, &made, config, birth)
            }
        })?;
        if !is_locked {
            self.rely(child.id, P::PROVING, declared);
        }

        Ok(ProtocolRef::new(child))
    }

    /// Asks that the head of every kind the modules of `blobs` make be the blob that makes it, as one publish, with the
    /// engine's one publisher, which this actor holds under `publisher`, and answers with the number the engine gives
    /// the publish (ADR-0009, ADR-0054). Refused, asking nothing, when this actor holds no publisher there, the group is
    /// not one whose heads can be chosen, or live actors outside it rely on a guest it moves for a kind it drops.
    ///
    /// The number is given here, once, and the heads view takes it as it folds the publish. Every publish of a step is
    /// asked by the one actor that holds the engine's one publisher, in one worker's share, so its number is the heads
    /// view's last as the step began, plus the publishes the share has asked, this one among them.
    #[cfg(feature = "std")]
    pub(super) fn publish(
        &mut self,
        guests: &dyn Guests,
        publisher: &Handle<Publisher>,
        blobs: &[Bytes],
    ) -> Result<u64, Refused> {
        self.resource(publisher).map_err(|_| Refused::NotPublisher)?;
        let group = Group::of(guests, blobs)?;
        group.admit(self.table)?;
        self.asked.published += 1;
        let number = self.table.published() + self.asked.published;
        self.ask(What::Publish { heads: group.into_heads(), number });

        Ok(number)
    }

    /// Stands up the child `id`, which `segment` names beneath this actor at `path`, from `from`, code the turn does
    /// not run, made from `config`: adds its spawn effect, then has `begin` begin it where its code runs from the
    /// config's bytes, lent `instances`, and answers with it. The child is taken back when its `begin` was refused.
    #[cfg(feature = "std")]
    #[allow(clippy::too_many_arguments, reason = "the child, what it is made from, and what begins it, each its own")]
    fn spawn_other(
        &mut self,
        instances: &mut Instances,
        id: ActorId,
        segment: &PathSegment,
        path: ActorPath,
        from: Code,
        config: &Config,
        replacing: Option<Replacing>,
        begin: impl FnOnce(&[u8], Birth<'_>) -> Result<Box<dyn Runs>, Refused>,
    ) -> Result<Seated, Refused> {
        let declared = from.declared_ref();
        let claims_before = self.asked.claims.len();
        self.hand_config(&config.carried).map_err(|_| Refused::NotMade)?;
        let (me, before) = self.ask_spawn(id, segment, from);
        self.record_replacing(&replacing, id);

        let stood_before = self.asked.stood.len();
        let above = Above::Actor(self.me, self.declared.clone());
        let (refers, carried) = (&config.held, &config.carried);
        let mut keeping = Keeping::default();
        let birth = Birth {
            me,
            path: &path,
            above: &above,
            table: self.table,
            asked: &mut *self.asked,
            instances,
            refers,
            keeping: &mut keeping,
            carried,
            defers: &mut NoDefers,
        };
        match begin(&config.bytes, birth) {
            Ok(actor) => {
                self.stand(me, path, above, declared, actor, keeping);

                Ok(me)
            }
            Err(refused) => {
                self.take_back(before, stood_before, me.seat);
                self.rollback_replacing(replacing);
                // A child refused took nothing, so what a guest claimed went in its config is its own to give again.
                self.asked.claims.truncate(claims_before);

                Err(refused)
            }
        }
    }

    /// Resolves the concrete segment, path, id, and optional binding plan for spawning a child under `logical`
    /// (ADR-0008, ADR-0076).
    fn prepare_spawn(
        &self,
        logical: &PathSegment,
        is_replaceable: bool,
    ) -> Result<(PathSegment, ActorPath, ActorId, Option<Replacing>), Refused> {
        if !is_replaceable {
            let (path, id) = self.free_child(logical)?;

            return Ok((logical.clone(), path, id, None));
        }
        let slot_id = self.table.child(self.me.id, logical);
        let is_bound = match self.asked.bound_slot(slot_id) {
            SlotState::Bound(_) => true,
            SlotState::Unbound => false,
            SlotState::Unchanged => self.table.child_binding(slot_id).is_some(),
        };
        if is_bound {
            return Err(Refused::KeyTaken);
        }
        let generation = self.asked.next_generation(slot_id).unwrap_or_else(|| self.table.next_generation(slot_id));
        let Some(concrete_key) = generation_key_name(logical.key(), generation) else {
            return Err(Refused::KeyTooLong);
        };
        let concrete = PathSegment::instanced(logical.kind().clone(), concrete_key);
        let (path, id) = self.free_child(&concrete)?;
        let prev_bound = self.asked.bound_slot(slot_id);
        let prev_gen = self.asked.next_generation(slot_id);
        let plan = Replacing { slot: logical.clone(), slot_id, generation, prev_bound, prev_gen };

        Ok((concrete, path, id, Some(plan)))
    }

    /// Emits `What::Bind` and records the same-turn binding override for a replaceable spawn (ADR-0076).
    fn record_replacing(&mut self, replacing: &Option<Replacing>, target: ActorId) {
        let Some(plan) = replacing else {
            return;
        };
        self.ask(What::Bind { slot: Box::new(plan.slot.clone()), target });
        self.asked.record_bind(plan.slot_id, target, plan.generation + 1);
    }

    /// Restores same-turn binding state after a replaceable child's `begin` fails (ADR-0076).
    fn rollback_replacing(&mut self, replacing: Option<Replacing>) {
        let Some(plan) = replacing else {
            return;
        };
        self.asked.restore_slot(plan.slot_id, plan.prev_bound, plan.prev_gen);
    }

    /// Refuses a child of the type `declared` when it subscribes to a stage the engine's lifecycle does not run, before
    /// any of its code runs (ADR-0020).
    pub(super) fn staged(&self, declared: &Declared) -> Result<(), Refused> {
        let unstaged = declared.unstaged(|stage| self.table.runs_stage(stage));

        unstaged.map_or(Ok(()), |stage| Err(Refused::Unstaged(stage)))
    }

    /// Refuses a child of the type `declared` when a typed path of singletons it reaches holds no live actor matching
    /// the segment's key and frozen protocol reliances, before any of its code runs (ADR-0022, ADR-0054). This actor
    /// counts as live to it, though the `begin` that spawns it may still be running.
    pub(super) fn reaching(&self, declared: &Declared) -> Result<(), Refused> {
        let check = |path: &ActorPath, key: KindKey, relying: &[crate::Relying], replaceable: bool| {
            if replaceable {
                let is_own_child = path.parent().as_ref() == Some(self.path);
                if is_own_child {
                    let slot_id = self.table.child(self.me.id, &path.last());
                    match self.asked.bound_slot(slot_id) {
                        SlotState::Bound(target) => {
                            let Some(target_decl) = self.declared_at(target) else {
                                return Err(crate::Unreached::Missing);
                            };
                            if target_decl.key() != key {
                                return Err(crate::Unreached::Missing);
                            }
                            return if target_decl.keeps_all(relying) {
                                Ok(())
                            } else {
                                Err(crate::Unreached::Incompatible)
                            };
                        }
                        SlotState::Unbound => return Err(crate::Unreached::Missing),
                        SlotState::Unchanged => {}
                    }
                }

                return self.table.holds_protocol_binding(path, key, relying);
            }
            if path == self.path {
                if self.declared.key() != key {
                    return Err(crate::Unreached::Missing);
                }
                return if self.declared.keeps_all(relying) {
                    Ok(())
                } else {
                    Err(crate::Unreached::Incompatible)
                };
            }

            self.table.holds_protocol(path, key, relying)
        };

        match declared.missing(check) {
            None => Ok(()),
            Some((segment, crate::Unreached::Missing)) => Err(Refused::Missing(segment.name.clone())),
            Some((segment, crate::Unreached::Incompatible)) => Err(Refused::Incompatible(segment.name.clone())),
        }
    }

    /// The path and id of the child `segment` names beneath this actor, when its key is free: when this actor has
    /// made no child there, none its seat keeps from earlier steps, none live, and none stood up earlier in the step
    /// or in this turn (ADR-0008).
    pub(super) fn free_child(&self, segment: &PathSegment) -> Result<(ActorPath, ActorId), Refused> {
        let path = self.path.child(segment).map_err(|PathTooDeep| Refused::TooDeep)?;
        let id = self.table.child(self.me.id, segment);
        let is_made = self.made.has_made(id);
        let is_live = self.table.child_seat(id).is_some();
        let is_stood = self.asked.stood_seat(id).is_some();
        let is_taken = is_made || is_live || is_stood;
        if is_taken {
            return Err(Refused::KeyTaken);
        }

        Ok((path, id))
    }

    /// Asks for the spawn of the child `id`, which `segment` names beneath this actor, from `from`, in a seat taken
    /// for it: answers with the child, and where the buffers stood before.
    pub(super) fn ask_spawn(&mut self, id: ActorId, segment: &PathSegment, from: Code) -> (Seated, Marks) {
        let seat = self.asked.seats.take();
        let before = self.asked.buffers.marks();
        let spawn = match segment.key() {
            None => What::Spawn { from, seat },
            Some(key) => What::SpawnInstanced { from, key: key.clone(), seat },
        };
        self.ask(spawn);

        (Seated { id, seat }, before)
    }

    /// Records reliances on behalf of `child` for every live singleton guest in `declared.depends()` (ADR-0022,
    /// ADR-0054, ADR-0075). Skipped inside a guest's WASM code, where its host records them in `Hosted::stand_keeping`.
    pub(crate) fn rely_depends_for(&mut self, child: Seated, declared: &Declared, keeping: &mut Keeping) {
        if matches!(self.keeps, Reach::Claimed) {
            return;
        }
        let (me, my_path, my_declared) = (self.me, self.path, self.declared);
        let (table, stood) = (self.table, &self.asked.stood_seats);
        let ended = |id: ActorId| has_ended(table, stood, id);
        let slots = self.asked.slots.as_deref();
        let resolve = |path: &ActorPath, key: KindKey, replaceable: bool| {
            if replaceable {
                let is_own_child = path.parent().as_ref() == Some(my_path);
                let target_id = if is_own_child {
                    let slot_id = table.child(me.id, &path.last());
                    let override_binding = slots.and_then(|s| s.bound_slots.get(&slot_id.bits()).copied());
                    match override_binding {
                        Some(SlotBinding::Bound(target)) => target,
                        Some(SlotBinding::Unbound) => return None,
                        None => table.found_binding(path, key)?.id,
                    }
                } else {
                    table.found_binding(path, key)?.id
                };
                let target = StoodUp::of(stood).declared(target_id).or_else(|| table.declared(target_id))?;

                return (target.key() == key).then_some((target_id, target));
            }
            if path == my_path {
                return (my_declared.key() == key).then(|| (me.id, my_declared.clone()));
            }
            let seated = table.found(path, key)?;
            let target = StoodUp::of(stood).declared(seated.id).or_else(|| table.declared(seated.id))?;

            Some((seated.id, target))
        };
        keeping.held_mut().rely_depends(child, declared, resolve, &ended, &mut self.asked.buffers.effects);
    }

    /// Stands up the child `me`, at `path`, beneath `above`, of the type `declared`, run by `actor` and keeping
    /// `keeping`, once its `begin` succeeded.
    #[allow(
        clippy::too_many_arguments,
        reason = "the child, its path, parent, declaration, actor, keeping, and replacement slot"
    )]
    pub(crate) fn stand(
        &mut self,
        me: Seated,
        path: ActorPath,
        above: Above,
        declared: DeclaredRef,
        actor: Box<dyn Runs>,
        mut keeping: Keeping,
    ) {
        self.rely_depends_for(me, &declared, &mut keeping);
        self.asked.stood_seats.insert(me.id.bits(), (me.seat, declared));
        self.asked.stood.push(Stood { me, path, above, actor, keeping });
    }

    /// Takes back a child that never began, in `seat`, and every child it stood up from the `stood_before`th: their
    /// seats are given back, and what they asked for since `before`, the spawn of the child among it, is taken back
    /// but for the lines they logged. What they gave is dropped with them, as what they kept and took is (ADR-0010).
    pub(super) fn take_back(&mut self, before: Marks, stood_before: usize, seat: SeatNumber) {
        self.asked.buffers.mailed.truncate(before.mailed);
        self.asked.buffers.effects.truncate(before.effects);
        self.asked.buffers.jobs.truncate(before.jobs);
        let mut gone = Vec::from([seat]);
        for below in self.asked.stood.drain(stood_before..) {
            self.asked.stood_seats.remove(&below.me.id.bits());
            self.asked.seats.give_back(below.me.seat);
            gone.push(below.me.seat);
        }
        self.asked.buffers.gifts.retain(|gift| match gift.by {
            Giver::Actor(by) => !gone.contains(&by.seat),
            Giver::Chassis => true,
        });
        self.asked.claims.retain(|claim| !gone.contains(&claim.by.seat));
        self.asked.asks.retain(|(by, _)| !gone.contains(&by.seat));
        self.asked.seats.give_back(seat);
    }
}

/// Pending binding and rollback state for a replaceable child spawn (ADR-0076).
struct Replacing {
    slot: PathSegment,
    slot_id: ActorId,
    generation: u64,
    prev_bound: SlotState,
    prev_gen: Option<u64>,
}

/// Delegates the shared read, log, blob, time, identity, resolve, and cast methods of `Doing`, `Beginning`, and
/// `Ending` to `self.seat` so all three keep the exact same API without duplicating the implementations.
macro_rules! delegate_seat_common {
    () => {
        /// Logs `text` at `level`. The line is kept when this turn fails.
        ///
        /// The text is written as `Display` shows it straight into the worker's arena, so a line built with
        /// `format_args!` allocates nothing.
        pub fn log(&mut self, level: Level, text: impl fmt::Display) {
            self.seat.logger().log(level, text);
        }

        /// A handle that logs as this actor and does nothing else: for a helper that logs and should not send.
        pub const fn logger(&mut self) -> Logger<'_> {
            self.seat.logger()
        }

        /// Puts `bytes` as a blob, which nobody changes from then on, and answers with the first reference to it
        /// (ADR-0014). It is refused when the bytes would take this worker past its share of the budget for blobs,
        /// which counts the buffer's capacity: the buffer is kept whole, to come back to this actor (ADR-0042).
        #[cfg(feature = "std")]
        pub fn put(&mut self, bytes: impl Into<Vec<u8>>) -> Result<Bytes, Refused> {
            self.seat.put(bytes)
        }

        /// Puts the text of `buffer`, a [`Utf8Buffer`](crate::Utf8Buffer) the turn's pool handed out, as a blob of
        /// text, which nobody changes from then on, and answers with the first reference to it, as [`Self::put`] puts
        /// bytes: the buffer is moved into the blob, never copied, and its text is never checked again, as it was
        /// UTF-8 as it was written. The buffer comes back to this actor once the blob is freed; refused, as it drops
        /// (ADR-0042, ADR-0062). Text made outside the pool is put with [`Self::put_utf8_owned`].
        #[cfg(feature = "std")]
        pub fn put_utf8(&mut self, buffer: $crate::Utf8Buffer<'_>) -> Result<$crate::Utf8, Refused> {
            self.seat.put_utf8(buffer)
        }

        /// Puts `text`, a `String` made outside the turn's pool, such as one the OS or a library handed over, as a
        /// blob of text, as [`Self::put_utf8`] puts a buffer the pool handed out: moved, never copied or checked
        /// again. Its buffer comes back to this actor once the blob is freed, to be handed out by the pool; refused,
        /// it is dropped (ADR-0042, ADR-0062).
        #[cfg(feature = "std")]
        pub fn put_utf8_owned(&mut self, text: alloc::string::String) -> Result<$crate::Utf8, Refused> {
            self.seat.put_utf8_owned(text)
        }

        /// The bytes of the blob `blob` refers to.
        #[cfg(feature = "std")]
        #[must_use]
        pub fn read(&self, blob: &Bytes) -> &[u8] {
            self.seat.read(blob)
        }

        /// The text of the blob `text` refers to: as it was put, never checked again, so it reads in constant time and
        /// is never refused (ADR-0062). Its bytes are read with [`Self::read`] of
        /// [`Utf8::as_bytes`](crate::Utf8::as_bytes), and hashed with [`Self::hash`] of it.
        #[cfg(feature = "std")]
        #[must_use]
        pub fn read_utf8(&self, text: &$crate::Utf8) -> &str {
            self.seat.read_utf8(text)
        }

        /// The content hash of the blob `blob` refers to: BLAKE3 over its bytes, computed the first time it is asked
        /// for and kept with the blob from the step's fold on.
        #[cfg(feature = "std")]
        pub fn hash(&mut self, blob: &Bytes) -> Digest {
            self.seat.hash(blob)
        }

        /// The time this turn's step carries, the host's as it began the step: the same for every turn of the step
        /// (ADR-0011, ADR-0018).
        #[must_use]
        pub fn now(&self) -> Time {
            self.seat.table.now()
        }

        /// The wall time this turn's step carries, the host's wall clock as it began the step: the same for every turn
        /// of the step, and what dates what the actor records. Never a measure of how long something took: that is
        /// [`Self::now`]'s (ADR-0001).
        #[must_use]
        pub fn wall_time(&self) -> $crate::WallTime {
            self.seat.table.wall_time()
        }

        /// A reference to this actor, typed by its type: what it hands others to send to it, or looks beneath for a
        /// child of its own (ADR-0022).
        #[must_use]
        pub const fn me(&self) -> ActorRef<Me> {
            ActorRef::new(self.seat.me().seated())
        }

        /// Where this actor stands: its own path, the one others resolve it by and its log lines are named by
        /// (ADR-0008, ADR-0022). What it hands out to say which actor it is, as a reference cannot be read back.
        #[must_use]
        pub const fn path(&self) -> &ActorPath {
            self.seat.path
        }

        /// This instanced actor's typed key, parsed from the last segment of its own path: strips the monotonic
        /// generation suffix automatically for `replaceable` actors, returning `None` when the key does not read back
        /// as `Me::Key` (ADR-0008, ADR-0075, ADR-0076).
        #[must_use]
        pub fn key(&self) -> Option<Me::Key>
        where
            Me: $crate::ChildOf,
            Me::Key: aethereal_data::TypedKey,
        {
            let last = self.seat.path.last();
            let raw = last.key()?;
            if Me::REPLACEABLE {
                aethereal_data::Generation::<Me::Key>::from_key_name(raw).map(aethereal_data::Generation::into_key)
            } else {
                <Me::Key as aethereal_data::TypedKey>::from_name(raw)
            }
        }

        /// This actor's monotonic generation number (`Some(0)`, `Some(1)`, …) when its type opts into `replaceable`
        /// mode, or `None` for permanent actors (ADR-0076).
        #[must_use]
        pub fn generation(&self) -> Option<u64>
        where
            Me: $crate::ChildOf,
        {
            if !Me::REPLACEABLE {
                return None;
            }
            let last = self.seat.path.last();
            let raw = last.key()?;
            let is_singleton = matches!(<Me::Key as aethereal_data::ActorKey>::KEYED, aethereal_data::Keyed::Singleton);
            let (_, generation) = aethereal_data::split_generation_key_name(raw, is_singleton)?;

            Some(generation)
        }
    };
}
pub(super) use delegate_seat_common;

/// Delegates the reads of the live table, `resolve` and `cast`, of a sync turn's `Doing`, `Beginning`, and `Ending` to
/// `self.seat`: what a blocking turn, run on a snapshot apart from the steps, has not (ADR-0072).
macro_rules! delegate_seat_lookup {
    () => {
        /// A reference to the live actor `path` names, as of the step's start.
        #[must_use]
        pub fn resolve(&self, path: &ActorPath) -> Option<ErasedActorRef> {
            self.seat.resolve(path)
        }

        /// The actor `reference` refers to, as a reference to `P`, a tuple of kinds or a named protocol, when its type
        /// keeps every kind of `P`, answered as `P` carries it: none when one is missing or answered otherwise
        /// (ADR-0016). It is read once, here, and the reference it answers with is not checked again. A cast of a guest
        /// relies on it for what `P` takes, held by this actor until it ends (ADR-0054).
        #[must_use]
        pub fn cast<P: Listed>(&mut self, reference: impl Into<ErasedActorRef>) -> Option<ProtocolRef<P>> {
            self.seat.cast(reference.into())
        }
    };
}
pub(super) use delegate_seat_lookup;
