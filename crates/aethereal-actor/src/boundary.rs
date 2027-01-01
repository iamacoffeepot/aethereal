//! The boundaries an actor's values cross: `Within` and `Actors` (ADR-0004).

#[cfg(feature = "std")]
use crate::LiveGuest;
use crate::Stored;
#[cfg(feature = "std")]
use crate::blob::handed_index;
use crate::decoded::Refs;
use crate::held::Debt;
use crate::holders;
use crate::{
    BlobId, DeclaredRef, Effect, EngineStats, Logged, Moves, Proof, Proving, Recent, RecentStalls, Relying, SeatNumber,
    Seated, Time, Unreached, WallTime,
};
use aethereal_data::Digest;
#[cfg(feature = "std")]
use aethereal_data::KindName;
use aethereal_data::Rope;
use aethereal_data::{
    ActorId, ActorPath, Boundary, Decode, DecodeError, Element, Encode, EncodeError, KindId, KindKey, PathSegment,
    Reader, Writer, read_text,
};
use alloc::string::String;
#[cfg(feature = "std")]
use alloc::sync::Arc;
use alloc::vec::Vec;
#[cfg(not(feature = "std"))]
use core::marker::PhantomData;

/// The table of actors as a turn reads it: as it stood when the turn's step began (ADR-0008, ADR-0011).
///
/// The engine answers it. A turn writes nothing here: what it asks for is an
/// effect, applied after it returns.
pub trait Table {
    /// The actor `path` names, and its seat, when that actor is live.
    fn resolve(&self, path: &ActorPath) -> Option<Seated>;

    /// The actor `path` names, and its seat, when one of key `key` is live there; otherwise the place's id in
    /// [`SeatNumber::NOWHERE`], where mail is dropped and a request answered `Ended` (ADR-0006, ADR-0022). What a
    /// typed path reaches at each send.
    fn reach(&self, path: &ActorPath, key: KindKey) -> Seated;

    /// The actor `path` names, and its seat, when one of key `key` is live there: none when nothing live stands
    /// there, or an actor of another key does, as [`Self::reach`] reads it (ADR-0006, ADR-0022).
    fn found(&self, path: &ActorPath, key: KindKey) -> Option<Seated> {
        let reached = self.reach(path, key);

        (reached.seat != SeatNumber::NOWHERE).then_some(reached)
    }

    /// Whether an actor of key `key` is live at `path`, as [`Self::found`] finds it (ADR-0006, ADR-0022).
    fn holds(&self, path: &ActorPath, key: KindKey) -> bool {
        self.found(path, key).is_some()
    }

    /// Whether a live actor of key `key` stands at `path` whose declaration keeps every reliance in `relying`, or why
    /// not (ADR-0022, ADR-0054).
    fn holds_protocol(&self, path: &ActorPath, key: KindKey, relying: &[Relying]) -> Result<(), Unreached> {
        let Some(seated) = self.found(path, key) else {
            return Err(Unreached::Missing);
        };
        if relying.is_empty() || self.keeps(seated.id, relying) {
            Ok(())
        } else {
            Err(Unreached::Incompatible)
        }
    }

    /// The child `segment` names beneath the actor `parent` stands for, and its seat, when one of key `key` is live
    /// there, as a resolve sees it (ADR-0006, ADR-0022). What `turn.child` reads, in one call out from a guest.
    fn reach_child(&self, parent: ActorId, segment: &PathSegment, key: KindKey) -> Option<Seated>;

    /// The concrete live actor bound to the logical slot `path`, and its seat, via a single-hop binding lookup
    /// (ADR-0076).
    fn resolve_binding(&self, _path: &ActorPath) -> Option<Seated> {
        None
    }

    /// The concrete live actor bound to the logical slot `path`, and its seat, when one of key `key` is bound there;
    /// otherwise the logical slot's place in [`SeatNumber::NOWHERE`] (ADR-0076).
    fn reach_binding(&self, _path: &ActorPath, _key: KindKey) -> Seated {
        Seated { id: ActorId::new(0), seat: SeatNumber::NOWHERE }
    }

    /// The concrete live actor bound to the logical slot `path`, and its seat, when one of key `key` is bound there
    /// (ADR-0076).
    fn found_binding(&self, path: &ActorPath, key: KindKey) -> Option<Seated> {
        let reached = self.reach_binding(path, key);

        (reached.seat != SeatNumber::NOWHERE).then_some(reached)
    }

    /// Whether a live actor of key `key` is bound at logical slot `path` whose declaration keeps every reliance in
    /// `relying`, or why not (ADR-0022, ADR-0054, ADR-0076).
    fn holds_protocol_binding(&self, path: &ActorPath, key: KindKey, relying: &[Relying]) -> Result<(), Unreached> {
        let Some(seated) = self.found_binding(path, key) else {
            return Err(Unreached::Missing);
        };
        if relying.is_empty() || self.keeps(seated.id, relying) {
            Ok(())
        } else {
            Err(Unreached::Incompatible)
        }
    }

    /// The concrete live actor bound to the logical child `segment` beneath `parent`, and its seat, when one of key
    /// `key` is bound there (ADR-0076).
    fn reach_child_binding(&self, _parent: ActorId, _segment: &PathSegment, _key: KindKey) -> Option<Seated> {
        None
    }

    /// The concrete target id currently bound to logical slot `slot` (either in the table as the step began or bound
    /// earlier in the current step), or `None` when unbound (ADR-0076).
    fn child_binding(&self, _slot: ActorId) -> Option<ActorId> {
        None
    }

    /// The next monotonic generation number to allocate for a replaceable child at logical slot `slot` (ADR-0076).
    fn next_generation(&self, _slot: ActorId) -> u64 {
        0
    }

    /// The id of the child `segment` names beneath the actor `parent` stands for. Only the engine computes an id.
    fn child(&self, parent: ActorId, segment: &PathSegment) -> ActorId;

    /// Whether the actor `id` stands for is live.
    fn is_live(&self, id: ActorId) -> bool;

    /// What the type of the actor `id` stands for declares (ADR-0013), when it was live as the step began, or this
    /// actor stood it up in an earlier turn of the step. An actor that has ended is not found, so a check of whoever
    /// sent mail reads the type the mail was sent as, never this (ADR-0058).
    fn declared(&self, id: ActorId) -> Option<DeclaredRef>;

    /// Whether the type of the actor `id` stands for lists every one of `kinds`, as [`Self::declared`] finds it: what
    /// a turn's cast to a protocol reads (ADR-0016). A table that holds no other actor's type asks whoever does.
    fn lists(&self, id: ActorId, kinds: &[KindId]) -> bool {
        self.declared(id).is_some_and(|declared| declared.lists_all(kinds))
    }

    /// Whether the type of the actor `id` stands for keeps every reliance in `relying`, as [`Self::declared`] finds it
    /// (ADR-0022, ADR-0054). A table that holds no other actor's type asks whoever does.
    fn keeps(&self, id: ActorId, relying: &[Relying]) -> bool {
        if relying.is_empty() {
            return self.is_live(id);
        }

        self.declared(id).is_some_and(|declared| declared.keeps_all(relying))
    }

    /// The path the actor `id` stands for, when the table can name it: what a refusal names its sender by (ADR-0058).
    /// A table that holds no paths, as a guest's does, names none.
    fn path_of(&self, _id: ActorId) -> Option<ActorPath> {
        None
    }

    /// The live actor directly above `id`, when `id` is live and not a root (ADR-0008, ADR-0075). A table that keeps
    /// no parent links, as a guest's does, names none.
    fn parent_of(&self, _id: ActorId) -> Option<ActorId> {
        None
    }

    /// Whether the table held the actor `id` stands for as the step began, or it was stood up since in this part of
    /// the engine: whether, for whoever holds a reference to it, its ending is still to come (ADR-0008).
    fn held(&self, id: ActorId) -> bool;

    /// The seat of the child `id` stands for, beneath the actor whose turn reads the table, when it was made or that
    /// actor stood it up in an earlier turn of the step.
    fn child_seat(&self, id: ActorId) -> Option<SeatNumber>;

    /// What the blob `id` names holds, bytes or text, when the store held it as the step began (ADR-0014, ADR-0062).
    fn blob(&self, id: BlobId) -> Option<&Stored>;

    /// The hash the store kept for the blob `id` names as the step began, when it held one.
    fn blob_hash(&self, id: BlobId) -> Option<Digest>;

    /// What the blob `id` names holds, shared rather than borrowed, with its hash when one is kept: for a blocking
    /// turn's snapshot, which holds what its item refers to while the steps go on without it (ADR-0014, ADR-0072).
    /// Nothing by default, and for a blob put in the step that has not been taken in yet.
    #[cfg(feature = "std")]
    fn shared(&self, _id: BlobId) -> Option<(Arc<Stored>, Option<Digest>)> {
        None
    }

    /// A pin on the head of the kind `kind`, as the heads view stood when the step began: the blob last published for
    /// it, which a spawn from the head is made from. Nothing when no code has been published for it (ADR-0054).
    #[cfg(feature = "std")]
    fn head(&self, kind: &KindName) -> Option<crate::Bytes>;

    /// How many publishes the heads view had folded as the step began: the number of the last, none before the first.
    /// A publish asked in the step is numbered on from it (ADR-0054).
    #[cfg(feature = "std")]
    fn published(&self) -> u64;

    /// Hands `each` each live guest of the kind `kind`, as the table stood when the step began, with what it is relied
    /// on for and what it relies on: the guests behind the head a publish moves, which move with its group, found in
    /// proportion to how many there are (ADR-0054). A table that holds no other actor's type, as a guest's does, hands
    /// none.
    #[cfg(feature = "std")]
    fn guests_of<'t>(&'t self, _kind: &KindName, _each: &mut dyn FnMut(LiveGuest<'t>)) {}

    /// Hands `each` each live actor that relies on a guest for anything, with what it relies on each guest for, as the
    /// table's copies of the holders' sets stood when the step began: read only to name the holders that keep a publish
    /// from going ahead, once it is refused (ADR-0054). A table that keeps no holders, as a guest's does, hands none.
    #[cfg(feature = "std")]
    fn holders<'t>(&'t self, _each: &mut dyn FnMut(ActorId, &'t [(ActorId, Relying)])) {}

    /// The time the turn's step carries: the host's, as it began the step (ADR-0011, ADR-0018).
    fn now(&self) -> Time;

    /// The wall time the turn's step carries: the host's wall clock, as it began the step (ADR-0001).
    fn wall_time(&self) -> WallTime;

    /// Whether the engine's lifecycle runs the stage of kind `stage`: `Start`, `Stop`, or a stage of its chassis's
    /// cycle (ADR-0020).
    fn runs_stage(&self, stage: KindId) -> bool;

    /// What the actor `path` names has logged, live or ended, as the log view stood when the step began (ADR-0044).
    /// A table that reads no log view, as a guest's does until a guest asks for one, reads every log as nothing.
    fn logged(&self, _path: &ActorPath) -> Logged<'_> {
        Logged::Nothing
    }

    /// What every actor, live or ended, has logged most recently from the step `since` on, as the log view stood when
    /// the step began (ADR-0053). A table that reads no log view reads nothing, and goes on from `since`.
    fn recent(&self, since: u64) -> Recent<'_> {
        Recent::nothing(since)
    }

    /// The engine's memory against its limits, as it stood when the step began (ADR-0053). A table that reads no
    /// engine reads [`EngineStats::Unread`].
    fn engine_stats(&self) -> EngineStats {
        EngineStats::Unread
    }

    /// Recent slow turns and steps recorded by the engine's causal flight recorder, as they stood when the step began.
    /// A table that reads no engine reads [`RecentStalls::Unread`].
    fn recent_stalls(&self) -> RecentStalls {
        RecentStalls::Unread
    }

    /// Each kind's head with what its publish has moved, and each publish's group that waits or is parked, by the
    /// live guest it waits on or that parked it, as the heads view stood when the step began (ADR-0054). A table that reads no heads view, as a guest's does,
    /// reads [`Moves::Unread`].
    fn moves(&self) -> Moves {
        Moves::Unread
    }

    /// What the proof of a reference to the actor `id` stands for, for the protocol `proving` reads, finds, as a cast
    /// reads it (ADR-0016), asked of whoever holds the actor's type: whether its type keeps every kind of the protocol,
    /// or it has ended; when it keeps them, relies on the actor for the protocol for `by`, the actor whose turn proved
    /// it (ADR-0054). The proof a cast makes where [`Self::declared`] finds no such actor, and a guest's decode of a
    /// protocol reference: a guest's table, which holds no other actor's type, asks its host, in one call, which checks
    /// the proof and holds it for its guest. A table that holds the types it reads finds no such actor live.
    fn proves(&self, _by: Seated, _id: ActorId, _proving: &Proving) -> Proof {
        Proof::Ended
    }

    /// What the proof of a reference to the actor `on` names, for the protocol `proving` reads, which `by` decoded,
    /// finds, as [`Self::proves`] finds it (ADR-0054). Asked apart from a cast's proof, and with the actor's seat, so
    /// a guest's host can tell a read of an actor its call stood up, whose type it learns only once the call is done,
    /// and prove the read then: a cast is answered as it is made.
    fn reads(&self, by: Seated, on: Seated, proving: &Proving) -> Proof {
        self.proves(by, on.id, proving)
    }

    /// Relies on the actor `on` for the protocol `proving` reads, which the turn of `by` proved of it itself, reading
    /// its type as `read`, for a turn that holds none of its proofs, a guest's: its table asks its host, which checks the
    /// proof again and holds it for the guest (ADR-0054). A turn that holds its proofs relies through them, and a table
    /// that answers such turns does nothing here.
    fn rely(&self, _by: Seated, _on: ActorId, _read: (&Proving, DeclaredRef), _effects: &mut Vec<Effect>) {}
}

/// The children an actor has made, live or ended, whose keys it may not use again (ADR-0008).
///
/// The engine answers it from the actor's seat, where a parent's own
/// knowledge of its keys is kept.
pub trait Children {
    /// Whether the actor has made the child `child` stands for.
    fn has_made(&self, child: ActorId) -> bool;
}

/// An actor that has made no child: one being stood up, or one whose turn cannot spawn.
impl Children for () {
    fn has_made(&self, _: ActorId) -> bool {
        false
    }
}

/// What a boundary's writer and reader offer a reference: leave to cross (ADR-0008).
///
/// A reference means something only inside the engine that holds its actor,
/// so it is written and read only at a boundary that stays inside one engine.
/// A reference to an actor, typed or erased, was proven when it was made, so
/// nothing is looked up to read it; a protocol reference is proven again where
/// it is read, through what its reader offers it, [`Proves`] (ADR-0054).
pub trait Refers {}

/// What a boundary's reader offers a protocol reference beside leave to cross: the proof of what it reaches, made
/// where it is read, as it was where it was made (ADR-0016, ADR-0054).
///
/// Where an actor of the engine reads it, the reader notes it, and the actor proves it against the table once the
/// value that holds it is read, and holds what the proof relies on; in a guest's code, the reader asks its host to
/// prove it, as the guest's cast does, held by the guest that reads it; and where no actor reads it, it is refused.
pub trait Proves: Refers {
    /// Takes in a reference to the actor `on` names, read for the protocol `proving` reads.
    ///
    /// # Errors
    ///
    /// [`DecodeError::Refused`] where no actor reads it.
    fn prove(&mut self, on: Seated, proving: &'static Proving) -> Result<(), DecodeError>;
}

/// The boundary between actors in one engine: what mail and a config cross (ADR-0004).
///
/// A byte vector does not cross it, so a kind that holds one is not mail, and says to hold [`Bytes`](crate::Bytes),
/// a blob, instead (ADR-0042):
///
/// ```compile_fail,E0277
/// use aethereal_actor::Actors;
/// use aethereal_data::{Encode, Plain};
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.parcel")]
/// struct Parcel {
///     bytes: Vec<u8>,
/// }
///
/// fn mail<K: Encode<Actors>>() {}
///
/// mail::<Parcel>();
/// ```
///
/// Nor does a `String`, alone or in a collection, so text in mail is a `FixedStr`, a [`Str`](aethereal_data::Str), a
/// `BoundedStr`, or a [`Utf8`](crate::Utf8) blob (ADR-0062):
///
/// ```compile_fail,E0277
/// use aethereal_actor::Actors;
/// use aethereal_data::{Encode, Plain};
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.note")]
/// struct Note {
///     text: String,
/// }
///
/// fn mail<K: Encode<Actors>>() {}
///
/// mail::<Note>();
/// ```
///
/// ```compile_fail,E0277
/// use aethereal_actor::Actors;
/// use aethereal_data::{Decode, Plain};
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.notes")]
/// struct Notes {
///     lines: Vec<String>,
/// }
///
/// fn mail<K: Decode<Actors>>() {}
///
/// mail::<Notes>();
/// ```
///
/// ```compile_fail,E0277
/// use aethereal_actor::Actors;
/// use aethereal_data::{Encode, Plain};
/// use std::collections::BTreeMap;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.tally")]
/// struct Tally {
///     counts: BTreeMap<String, u32>,
///     owner: Option<String>,
/// }
///
/// fn mail<K: Encode<Actors>>() {}
///
/// mail::<Tally>();
/// ```
///
/// A [`Rope`](aethereal_data::Rope) is likewise held in actor state (`Within`) and never crosses `Actors` mail;
/// send short/chunked text as [`Str`](aethereal_data::Str) or large text as a pooled [`Utf8`](crate::Utf8) blob
/// via [`Utf8Buffer::push_rope`](crate::Utf8Buffer::push_rope) (ADR-0062):
///
/// ```compile_fail,E0277
/// use aethereal_actor::Actors;
/// use aethereal_data::{Encode, Plain, Rope};
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.stream")]
/// struct StreamNote {
///     body: Rope,
/// }
///
/// fn mail<K: Encode<Actors>>() {}
///
/// mail::<StreamNote>();
/// ```
///
/// A `String` still crosses `Bare`, as a setting or a frame to another engine holds it, and [`Within`], as an actor's
/// state holds it:
///
/// ```
/// use aethereal_actor::Within;
/// use aethereal_data::{Bare, Decode, Encode, Plain};
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.draft")]
/// struct Draft {
///     text: String,
///     lines: Vec<String>,
/// }
///
/// fn crosses<B: aethereal_data::Boundary, K: Encode<B> + Decode<B>>() {}
///
/// crosses::<Bare, Draft>();
/// crosses::<Within, Draft>();
/// ```
///
/// A fixed array of bytes, and text as a [`Str`](aethereal_data::Str), still cross (ADR-0062):
///
/// ```
/// use aethereal_actor::Actors;
/// use aethereal_data::{Encode, Plain, Str};
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.stamp")]
/// struct Stamp {
///     hash: [u8; 32],
///     note: Str,
/// }
///
/// fn mail<K: Encode<Actors>>() {}
///
/// mail::<Stamp>();
/// ```
pub struct Actors;

impl Boundary for Actors {
    type WriterOffers<'a> = ActorsWriter<'a>;
    type ReaderOffers<'a> = ActorsReader<'a>;
}

/// The boundary of one actor's own state: stored, and read back by that actor (ADR-0004).
pub struct Within;

impl Boundary for Within {
    type WriterOffers<'a> = WithinWriter<'a>;
    type ReaderOffers<'a> = WithinReader<'a>;
}

/// A byte vector crosses [`Within`], so an actor's state may hold one; it crosses nothing between actors, where bytes
/// are a blob (ADR-0042).
impl Element<Within> for u8 {}

/// A `String` crosses [`Within`], so an actor's state may hold one, as an editor's text; it crosses nothing between
/// actors, where text is a `FixedStr`, a `Str`, a `BoundedStr`, or a [`Utf8`](crate::Utf8) blob (ADR-0062).
impl Encode<Within> for String {
    fn encode(&self, out: &mut Writer<'_, Within>) -> Result<(), EncodeError> {
        self.as_str().encode(out)
    }
}

impl Decode<Within> for String {
    fn decode(input: &mut Reader<'_, Within>) -> Result<Self, DecodeError> {
        read_text(input).map(Self::from)
    }
}

impl Element<Within> for String {}

/// A [`Rope`] crosses [`Within`], so actor state, hot-reload snapshots, and Markdown documents may hold growable
/// chunked text; it does not cross [`Actors`], where text is `FixedStr`, `Str`, `BoundedStr`, or [`Utf8`](crate::Utf8)
/// (ADR-0062).
impl Encode<Within> for Rope {
    fn encode(&self, out: &mut Writer<'_, Within>) -> Result<(), EncodeError> {
        let len = u32::try_from(self.len()).map_err(|_| EncodeError::CountOverflow { count: self.len() })?;
        out.bytes().extend_from_slice(&len.to_le_bytes());
        for chunk in self.chunks() {
            out.bytes().extend_from_slice(chunk.as_bytes());
        }
        Ok(())
    }
}

impl Decode<Within> for Rope {
    fn decode(input: &mut Reader<'_, Within>) -> Result<Self, DecodeError> {
        read_text(input).map(Self::copy_str)
    }
}

impl Element<Within> for Rope {}

/// What a writer at [`Actors`] holds beside the bytes written so far: the pins of the blobs it refers to, each at
/// where its reference begins (ADR-0014), and where it notes the resources written, when they are carried on
/// (ADR-0010).
#[cfg(feature = "std")]
pub struct ActorsWriter<'a> {
    held: &'a mut Vec<crate::Pinning>,
    carrying: Carrying<'a>,
}

/// Whether a writer at [`Actors`] carries on the resources it writes.
#[cfg(feature = "std")]
enum Carrying<'a> {
    /// It does not: a resource written there is refused.
    Nothing,
    /// It notes the ticket of each into this list, for the turn that writes to carry it with the mail.
    Into(&'a mut Vec<u64>),
    /// It writes a job's result, and takes only the resources that job handed, `count` of them, each once: it notes
    /// where each ticket lies and the ticket, for the engine to write the resource's own over it (ADR-0018).
    Handed { count: usize, tickets: &'a mut Vec<(u32, u64)> },
}

#[cfg(feature = "std")]
impl<'a> ActorsWriter<'a> {
    /// A writer at [`Actors`] that keeps the pins of what it writes in `held`, and carries no resource.
    #[must_use]
    pub const fn new(held: &'a mut Vec<crate::Pinning>) -> Self {
        Self { held, carrying: Carrying::Nothing }
    }

    /// A writer at [`Actors`] that keeps the pins of what it writes in `held`, and notes in `tickets` the ticket of
    /// each resource it writes, to carry on (ADR-0010).
    #[must_use]
    pub const fn carrying(held: &'a mut Vec<crate::Pinning>, tickets: &'a mut Vec<u64>) -> Self {
        Self { held, carrying: Carrying::Into(tickets) }
    }

    /// A writer at [`Actors`] of a job's result, which keeps the pins of what it writes in `held`, and takes only the
    /// `count` resources the job handed, each once, noting in `tickets` where each lies and its ticket (ADR-0018).
    #[must_use]
    pub const fn handed(held: &'a mut Vec<crate::Pinning>, count: usize, tickets: &'a mut Vec<(u32, u64)>) -> Self {
        Self { held, carrying: Carrying::Handed { count, tickets } }
    }

    /// Keeps `pin`, for a reference whose bytes begin at `at`.
    pub(crate) fn hold(&mut self, at: u32, pin: crate::Bytes) {
        self.held.push((at, pin));
    }

    /// Notes that the resource `ticket` names is written, its ticket at `at`, to carry on: refused by a writer that
    /// carries nothing, and by a job's result for a resource the job did not hand, or one written twice.
    pub(crate) fn carry(&mut self, at: u32, ticket: u64) -> Result<(), EncodeError> {
        match &mut self.carrying {
            Carrying::Into(tickets) => {
                tickets.push(ticket);
                Ok(())
            }
            Carrying::Handed { count, tickets } => {
                let index = handed_index(ticket).and_then(|index| usize::try_from(index).ok());
                let was_handed = index.is_some_and(|index| index < *count);
                let is_written = tickets.iter().any(|&(_, written)| written == ticket);
                let takes = was_handed && !is_written;
                if !takes {
                    return Err(EncodeError::NotCarried { name: "Given" });
                }
                tickets.push((at, ticket));
                Ok(())
            }
            Carrying::Nothing => Err(EncodeError::NotCarried { name: "Given" }),
        }
    }
}

/// What a writer at [`Actors`] holds beside the bytes written so far.
#[cfg(not(feature = "std"))]
#[derive(Default)]
pub struct ActorsWriter<'a> {
    /// Nothing is held: no blob can be referred to without the pins `std` keeps.
    held: PhantomData<&'a ()>,
}

#[cfg(not(feature = "std"))]
impl ActorsWriter<'_> {
    /// What a writer at [`Actors`] holds.
    #[must_use]
    pub const fn new() -> Self {
        Self { held: PhantomData }
    }

    /// Refuses the resource `ticket` names: without `std` nothing carries one.
    #[expect(clippy::unused_self, reason = "the same call as the writer that carries resources")]
    pub(crate) const fn carry(&mut self, _: u32, _: u64) -> Result<(), EncodeError> {
        Err(EncodeError::NotCarried { name: "Given" })
    }
}

impl Refers for ActorsWriter<'_> {}

/// What a reader at [`Actors`] holds beside the bytes still to read and the budget: where the pins the bytes hold are
/// found, of which each reference read back takes a copy (ADR-0014). Only mail and a config with their pins make one,
/// so a reference is read back only from bytes that hold its blob.
pub struct ActorsReader<'a> {
    #[cfg(feature = "std")]
    pins: &'a crate::PinSource<'a>,
    /// Nothing is pinned without std, where no blob is referred to; the lifetime is kept for the pins it would hold.
    #[cfg(not(feature = "std"))]
    pins: PhantomData<&'a ()>,
    /// What it does with each protocol reference it reads (ADR-0054).
    refs: Refs<'a>,
}

impl<'a> ActorsReader<'a> {
    /// A reader at [`Actors`] of bytes whose pins `pins` finds, which does with each protocol reference it reads as
    /// `refs` says.
    #[cfg(feature = "std")]
    pub(crate) const fn of(pins: &'a crate::PinSource<'a>, refs: Refs<'a>) -> Self {
        Self { pins, refs }
    }

    /// A reader at [`Actors`], where no blob is referred to, which does with each protocol reference it reads as `refs`
    /// says.
    #[cfg(not(feature = "std"))]
    pub(crate) const fn of(refs: Refs<'a>) -> Self {
        Self { pins: PhantomData, refs }
    }

    /// A copy of the pin on `blob` the bytes hold for the reference whose bytes begin at the address `at`: none when
    /// they hold none there, as the reference does not belong to them.
    #[cfg(feature = "std")]
    pub(crate) fn pin(&self, at: usize, blob: BlobId) -> Option<crate::Bytes> {
        self.pins.pin(at, blob)
    }
}

impl Refers for ActorsReader<'_> {}

impl Proves for ActorsReader<'_> {
    fn prove(&mut self, on: Seated, proving: &'static Proving) -> Result<(), DecodeError> {
        self.refs.read(on, proving)
    }
}

/// What a writer at [`Within`] holds beside the bytes written so far: a pin on the blob of each reference written and
/// a holder count on each held debt written, for the bytes to keep (ADR-0014, ADR-0017). Only
/// [`Written`](crate::Written) makes one, so no bytes are written without their pins or debts.
pub struct WithinWriter<'a> {
    #[cfg(feature = "std")]
    pins: &'a mut Vec<crate::Bytes>,
    /// Nothing is pinned without std, where no blob is referred to; the lifetime is kept for the list it would hold.
    #[cfg(not(feature = "std"))]
    pins: PhantomData<&'a ()>,
    debts: &'a mut Vec<Debt>,
}

impl<'a> WithinWriter<'a> {
    /// A writer at [`Within`] that keeps in `pins` a pin on the blob of each reference it writes and in `debts` each
    /// held debt it writes.
    #[cfg(feature = "std")]
    pub(crate) const fn holding(pins: &'a mut Vec<crate::Bytes>, debts: &'a mut Vec<Debt>) -> Self {
        Self { pins, debts }
    }

    /// A writer at [`Within`], where no blob is referred to, keeping each held debt in `debts`.
    #[cfg(not(feature = "std"))]
    pub(crate) const fn holding(debts: &'a mut Vec<Debt>) -> Self {
        Self { pins: PhantomData, debts }
    }

    /// Keeps `pin`, on the blob of a reference written.
    #[cfg(feature = "std")]
    pub(crate) fn hold(&mut self, pin: crate::Bytes) {
        self.pins.push(pin);
    }

    /// Keeps a holder count for `owed`, a held request written into these bytes.
    pub(crate) fn hold_debt(&mut self, owed: crate::Owed) {
        self.debts.push(Debt::hold(owed));
    }
}

impl Refers for WithinWriter<'_> {}

/// What a reader at [`Within`] holds beside the bytes still to read and the budget: the pins the bytes keep, of which
/// each reference read back takes a copy (ADR-0014). Only [`Written`](crate::Written) makes one, so a reference is read
/// back only from bytes that keep its blob.
pub struct WithinReader<'a> {
    #[cfg(feature = "std")]
    pins: &'a [crate::Bytes],
    /// Nothing is pinned without std, where no blob is referred to; the lifetime is kept for the pins it would hold.
    #[cfg(not(feature = "std"))]
    pins: PhantomData<&'a ()>,
    /// What it does with each protocol reference it reads (ADR-0054).
    refs: Refs<'a>,
    /// What it does with the ticket of each handle it reads (ADR-0010, ADR-0054).
    tickets: Tickets<'a>,
    /// Whether decoding a [`Held`](crate::Held) from these bytes claims a fresh holder count: true for tracked
    /// [`Written`](crate::Written) buffers and peek reads, false when taking over raw carried guest bytes once.
    recounts_debts: bool,
}

/// What a reader at [`Within`] does with the ticket of each handle it reads (ADR-0010, ADR-0054).
pub enum Tickets<'a> {
    /// Nothing: what a ticket names is checked where it is used.
    Unnoted,
    /// Notes each here: what a moved guest's new code reads of what it holds, so each resource it no longer holds a
    /// handle to is let go of as it moves.
    Noted(&'a mut Vec<u64>),
}

impl<'a> WithinReader<'a> {
    /// A reader at [`Within`] of bytes that keep `pins`, which does with each protocol reference it reads as `refs`
    /// says.
    #[cfg(feature = "std")]
    pub(crate) const fn of(pins: &'a [crate::Bytes], refs: Refs<'a>) -> Self {
        Self { pins, refs, tickets: Tickets::Unnoted, recounts_debts: false }
    }

    /// A reader at [`Within`], where no blob is referred to, which does with each protocol reference it reads as `refs`
    /// says.
    #[cfg(not(feature = "std"))]
    pub(crate) const fn of(refs: Refs<'a>) -> Self {
        Self { pins: PhantomData, refs, tickets: Tickets::Unnoted, recounts_debts: false }
    }

    /// A reader as [`Self::of`] makes one, which does with the ticket of each handle it reads as `tickets` says.
    pub(crate) fn with_tickets(self, tickets: Tickets<'a>) -> Self {
        Self { tickets, ..self }
    }

    /// Configures whether decoding a [`Held`](crate::Held) claims a fresh holder count.
    pub(crate) const fn recounting_debts(mut self, recounts_debts: bool) -> Self {
        self.recounts_debts = recounts_debts;
        self
    }

    /// Claims a fresh holder count for `owed` when reading from tracked or peeked bytes.
    pub(crate) fn recount_debt(&self, owed: crate::Owed) {
        if self.recounts_debts {
            holders::change(owed, 1);
        }
    }

    /// Takes in the ticket of a handle read, as the reader does.
    pub(crate) fn ticket(&mut self, ticket: u64) {
        if let Tickets::Noted(noted) = &mut self.tickets {
            noted.push(ticket);
        }
    }

    /// A copy of the pin the bytes keep on the blob `blob`: none when they keep none, as the reference does not belong
    /// to them.
    #[cfg(feature = "std")]
    pub(crate) fn pin(&self, blob: BlobId) -> Option<crate::Bytes> {
        self.pins.iter().find(|pin| pin.id() == blob).cloned()
    }
}

impl Refers for WithinReader<'_> {}

impl Proves for WithinReader<'_> {
    fn prove(&mut self, on: Seated, proving: &'static Proving) -> Result<(), DecodeError> {
        self.refs.read(on, proving)
    }
}
