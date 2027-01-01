//! What an actor asks of the engine, in three lists a turn fills as it runs: the mail it sends, the lines it logs,
//! and the rest, its effects on the lives of actors (ADR-0009).

#[cfg(feature = "std")]
use crate::Bytes;
use crate::{
    BlobId, Declared, DeclaredRef, Due, ErasedActorRef, Fault, How, Payload, Relying, SeatNumber, Seated, SentAs,
    Unreadable,
};
use aethereal_data::{ActorId, KeyName, KindId, KindName, PathSegment, Plain};
use alloc::boxed::Box;
use alloc::sync::Arc;
#[cfg(feature = "std")]
use alloc::vec::Vec;

/// One thing an actor asks of the engine, and which actor asked (ADR-0009).
///
/// A turn returns a list of these, and nothing a turn asks for happens during
/// the turn. A view is folded from them (ADR-0011).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Effect {
    /// The actor that asked, and its seat.
    by: Seated,
    what: What,
}

impl Effect {
    /// The effect by which the actor `by` names asks for `what`.
    #[must_use]
    pub const fn new(by: Seated, what: What) -> Self {
        Self { by, what }
    }

    /// The id of the actor that asked.
    #[must_use]
    pub const fn by(&self) -> ActorId {
        self.by.id
    }

    /// The actor that asked, and its seat.
    #[must_use]
    pub const fn seated(&self) -> Seated {
        self.by
    }

    /// What it asked for.
    #[must_use]
    pub const fn what(&self) -> &What {
        &self.what
    }
}

/// What an effect asks for (ADR-0009).
///
/// The cases here are the ones a turn can ask for so far. The others ADR-0009
/// lists enter with the piece of the engine that applies each.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    /// A root, a singleton, has been made. Written by the engine for the chassis, by the root itself.
    Root { from: Code },
    /// A root of an instanced type has been made. Written by the engine for the chassis, by the root itself.
    RootInstanced { from: Code, key: KeyName },
    /// A child, a singleton, stands beneath the asking actor in `seat` and takes its own mail.
    Spawn { from: Code, seat: SeatNumber },
    /// A child of an instanced type stands beneath the asking actor in `seat` and takes its own mail.
    SpawnInstanced { from: Code, key: KeyName, seat: SeatNumber },
    /// The asking actor's turn failed with this fault, and the actor has ended. Written by the engine, since the
    /// actor asked for nothing.
    Failed(Fault),
    /// The asking actor's closing turn failed with this fault. Written by the engine. The actor had already
    /// ended, so this marks nothing: it is there for the log.
    EndFailed(Fault),
    /// The asking actor's closing turn has run, and its life is over: this is how it ended. Written by the engine,
    /// with the closing turn's effects, so it comes after the actor's last mail.
    Ended(How),
    /// The asking actor is shown the ending of `of`, once, when that actor ends. `seen` is how the asking turn saw
    /// `of`, so the engine keeps nothing of an actor once it has ended (ADR-0008).
    Watch { of: ErasedActorRef, seen: Seen },
    /// The asking actor closes.
    Close,
    /// The asking actor forcibly terminates `child`, a direct live child of it, and its live subtree, without running
    /// their closing turns (ADR-0075). Ignored by the engine unless `child` is a direct live child of the asking actor.
    Terminate { child: ActorId },
    /// The asking actor binds the logical child `slot` beneath itself to the live concrete actor `target` (1-hop,
    /// ADR-0076). Auto-cleared when either the asking owner or `target` ends.
    Bind { slot: Box<PathSegment>, target: ActorId },
    /// The asking actor clears the logical child `slot` beneath itself (ADR-0076).
    Unbind { slot: Box<PathSegment> },
    /// The asking actor is sent the stage of the program's lifecycle of this kind, each time it runs (ADR-0020).
    Subscribe(KindId),
    /// The asking actor is no longer sent the stage of this kind.
    Unsubscribe(KindId),
    /// The asking actor asks the program to stop: the engine lets a cycle under way finish, and runs the last stage
    /// (ADR-0020).
    Quit,
    /// The asking actor holds `bytes` unsent, of the most it may hold, `most`: what it said last is the engine's
    /// figure for it until it says again or ends (ADR-0053).
    Unsent { bytes: u64, most: u64 },
    /// The mail the asking actor's turn was handed did not read as its kind, for this reason, and its handler did not
    /// run: the engine answers it [`Unanswered::Unreadable`](crate::Unanswered::Unreadable) when it asks a request, and
    /// otherwise drops it, as the actor's log records (ADR-0017). Written by the engine, or by a guest's host as its
    /// library reports it, since the actor's code asked for nothing.
    Unread(Unreadable),
    /// The head of each kind of `heads` is the blob it is paired with from now on, under the one publish numbered
    /// `number`, asked with the engine's one publisher for a group of blobs, and checked where it was asked: `heads`
    /// holds every kind the group's modules make, each once, sorted (ADR-0009, ADR-0054). The heads view takes the number
    /// as it folds it, and keeps a pin on each blob.
    #[cfg(feature = "std")]
    Publish { heads: Vec<(KindName, Bytes)>, number: u64 },
    /// The asking actor moved onto its kind's head in the step, and runs the code `made` names, the head's type of its
    /// kind, from now on: its path, seat and place in the table are as they were. Written by the engine as the actor's
    /// group moved between steps (ADR-0054).
    Moved { made: Arc<BlobType> },
    /// The asking actor relies on the guest `on` stands for for `relying` from now on: it proved a reference to the
    /// guest for the reliance's kind, and did not hold the reliance yet (ADR-0054). The table keeps it under the guest's
    /// id, as one more holder of the reliance. Many actors rely on one guest, and a count is a sum, so they fold alike
    /// in whatever order they come.
    Relied { on: ActorId, relying: Relying },
    /// The asking actor holds `relying` on the guest `on` stands for from now on, as its seat does: asked beside each
    /// [`Self::Relied`], and kept beside the asking actor's entry in the table, so a check that cannot reach its seat
    /// names it as a holder (ADR-0054). Let go of with the entry as the actor ends.
    Holding { on: ActorId, relying: Relying },
    /// The asking actor, which has ended, no longer relies on the guest `on` stands for for `relying`: one fewer holder
    /// of the reliance, which is released with its last (ADR-0054). Kept under the guest's id, as [`Self::Relied`] is.
    Unrelied { on: ActorId, relying: Relying },
    /// The asking actor holds nothing on the guest `on` stands for from now on, which has ended: its seat dropped what
    /// it held of the guest, and the table drops the same from its copy (ADR-0054). The guest let go of what it was
    /// relied on for with its entry, so nothing is kept under its id.
    Unholding { on: ActorId },
    /// The asking actor, a guest that moved onto new code, no longer relies on the guest `on` stands for for `relying`:
    /// neither its new state nor the context of an ask it still waits on holds a reference proven for it. Its seat
    /// dropped it, and the table drops the same from its copy: asked beside each [`Self::Unrelied`] the move asks, as
    /// [`Self::Holding`] is beside each [`Self::Relied`] (ADR-0054).
    Unheld { on: ActorId, relying: Relying },
}

impl Effect {
    /// Whether it says the mail the actor `by`'s turn was handed did not read (ADR-0017).
    #[must_use]
    pub const fn is_unread_by(&self, by: Seated) -> bool {
        let is_unread = matches!(self.what, What::Unread(_));
        let is_own = self.by.id.bits() == by.id.bits();

        is_unread && is_own
    }
}

/// A piece of mail a turn sends, or a run of them (ADR-0009, ADR-0011).
///
/// Mail of kind `kind`, whose bytes are at `bytes`, in the arena of the worker that ran the turn or in bytes of
/// their own, is sent by the actor `by` names, as the type `sent_as` stands for, to the actor `to` names, in its seat,
/// as the turn resolved the target it was given. `count` is the sender's count of mail sent, which with the sender is
/// the mail's id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mailed {
    pub by: Seated,
    /// The type `by` sent it as, stamped as it was sent, while `by` is live in its turn: what a guard reads of the
    /// sender where the mail is delivered (ADR-0058).
    pub sent_as: SentAs,
    pub to: Seated,
    pub count: u64,
    pub kind: KindId,
    pub bytes: Payload,
    /// What it is to a request: none of one, one, or an answer to one (ADR-0017).
    pub tie: Tie,
    /// When the request it is stops being waited for: `Never` for mail that asks nothing (ADR-0041).
    pub due: Due,
}

impl Mailed {
    /// Whether it answers the request of the count `request` that `asker` sent. A count names a request only with its
    /// asker, as each sender counts its own mail, so two askers' requests may share one (ADR-0017).
    #[must_use]
    pub fn answers(&self, asker: Seated, request: u64) -> bool {
        self.to.id == asker.id && self.tie == Tie::answers(request)
    }
}

/// What a piece of mail is to a request, in the eight bytes every piece carries (ADR-0017).
///
/// A request names itself by its count, and an answer the request it answers by that request's count: its
/// receiver sent the request, so the count is enough to name it. Counts start at one and stay below the top two
/// bits: the top marks a request, and the next what the engine says of a request that was not answered, which only
/// the engine writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tie(u64);

/// What a [`Tie`] says, read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tied {
    /// The mail is no request, nor an answer to one.
    Tell,
    /// The mail is the request of this count of its sender's.
    Asks(u64),
    /// The mail answers its receiver's request of this count.
    Answers(u64),
    /// The mail is what the engine says of its receiver's request of this count, which was not answered: an
    /// [`Unanswered`](crate::Unanswered).
    Unanswered(u64),
}

/// The bit that marks a request.
const ASKS: u64 = 1 << 63;

/// The bit that marks what the engine says of a request that was not answered.
const UNANSWERED: u64 = 1 << 62;

impl Tie {
    /// Mail that is no request, nor an answer to one.
    pub const TELL: Self = Self(0);

    /// The request that is its sender's `count`th piece of mail.
    #[must_use]
    pub const fn asks(count: u64) -> Self {
        Self(count | ASKS)
    }

    /// The answer to its receiver's request of the count `count`.
    #[must_use]
    pub const fn answers(count: u64) -> Self {
        Self(count)
    }

    /// What the engine says of its receiver's request of the count `count`, which was not answered.
    #[must_use]
    pub const fn unanswered(count: u64) -> Self {
        Self(count | UNANSWERED)
    }

    /// What it says.
    #[must_use]
    pub const fn read(self) -> Tied {
        match self.0 {
            0 => Tied::Tell,
            asks if asks & ASKS != 0 => Tied::Asks(asks & !ASKS),
            unanswered if unanswered & UNANSWERED != 0 => Tied::Unanswered(unanswered & !UNANSWERED),
            count => Tied::Answers(count),
        }
    }

    /// Whether the mail is no request, nor an answer to one.
    #[must_use]
    pub const fn is_tell(self) -> bool {
        self.0 == 0
    }
}

/// A line a turn logs (ADR-0009): by the actor `by` names, at `level`, its text at `text` in the arena of the worker
/// that ran the turn. It is kept when the turn fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub by: Seated,
    pub level: Level,
    pub text: Payload,
}

/// How a turn that watches an actor saw it: live as the turn's step began, or stood up earlier in the step, or
/// already ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    /// Live: its ending is still to come.
    Live,
    /// Ended: its closing turn runs in this step, or has run in one before.
    Ended,
}

/// The fault recorded when a parent forcibly terminates a direct child actor via
/// [`Doing::terminate_child`](crate::Doing::terminate_child) (ADR-0075).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.terminated")]
pub struct Terminated;

/// How much a logged line matters (ADR-0009).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.actor.level")]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

/// The code an actor is made from (ADR-0009).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Code {
    /// The program's own actor type, as it declares itself (ADR-0013).
    Linked(&'static Declared),
    /// An actor type a blob makes, as its section declares it, kept by the blob's host (ADR-0015).
    Blob(Arc<BlobType>),
    /// An actor type a blob makes, locked to that exact blob for its lifetime: never joins `Library` head-upgrade
    /// groups and never blocks or moves on a publish.
    Locked(Arc<BlobType>),
}

/// An actor type a blob makes: the blob, and what the type declares, as the blob's section says. Its host keeps a
/// shared handle for each type of each blob it takes in, freed once the blob and its actors unload (ADR-0015).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobType {
    pub blob: BlobId,
    pub declared: DeclaredRef,
}

impl BlobType {
    /// Whether it is the type of the blob `blob` that declares itself as `declared` does, by its kind.
    #[must_use]
    pub fn is(&self, blob: BlobId, declared: &Declared) -> bool {
        let is_blob = self.blob == blob;
        let is_kind = self.declared.id() == declared.id();

        is_blob && is_kind
    }
}

impl Code {
    /// What the actor type the code makes declares (ADR-0013).
    #[must_use]
    pub fn declared(&self) -> &Declared {
        match self {
            Self::Linked(declared) => declared,
            Self::Blob(made) | Self::Locked(made) => &made.declared,
        }
    }

    /// A reference-counted or static handle to what the actor type the code makes declares (ADR-0013).
    #[must_use]
    pub fn declared_ref(&self) -> DeclaredRef {
        match self {
            Self::Linked(declared) => DeclaredRef::from_static(declared),
            Self::Blob(made) | Self::Locked(made) => made.declared.clone(),
        }
    }

    /// The kind of actor the code makes: the actor's name in its path.
    #[must_use]
    pub fn kind(&self) -> &KindName {
        self.declared().name()
    }

    /// The segment of the singleton this code makes.
    #[must_use]
    pub fn singleton(&self) -> PathSegment {
        PathSegment::new(self.kind().clone(), &())
    }

    /// The segment of the actor this code makes under the key named `key`.
    #[must_use]
    pub fn instanced(&self, key: &KeyName) -> PathSegment {
        PathSegment::instanced(self.kind().clone(), key.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::What;
    use core::mem::size_of;

    #[test]
    fn what_bind_does_not_grow_enum_size() {
        // `What::Bind` and `What::Unbind` box `PathSegment` so they stay well below `SpawnInstanced` (ADR-0076).
        assert!(size_of::<What>() <= 112, "What grew to {} bytes", size_of::<What>());
    }
}
