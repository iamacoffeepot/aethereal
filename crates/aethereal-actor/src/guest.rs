//! What a guest's code runs on inside its instance: the calls its host makes, which [`guest!`](crate::guest!) exports
//! (ADR-0015).
//!
//! A guest runs the same actors a native program does, on the same turns. What
//! a turn reads of the engine, the actor a path names, whether an actor is
//! live, and what it needs to spawn a child, it asks its host for in a call
//! out, which the host answers from what its batch was lent; it checks no
//! send, which its host checks as it reads the turn's mail.
//! After each call the guest writes a record of what each of its turns asked
//! for, in the layout of [`records`], and its host reads each
//! where it lies, the bytes of mail and the text of lines among them. A child
//! that sits in the part of the actor that spawned it lives in the same
//! instance; one that sits in another part is taken out at [`Within`](crate::Within), for its
//! host to take into that part's instance. A child of other code, a native
//! type or another blob's, its host begins in a call out, and holds.
//!
//! The guest's references to blobs are the ids native code holds, and their
//! pins are noted in the guest's own buffer: after each call the guest hands
//! its host what the call's pin changes came to for each blob, where each
//! reference lies in what it sent, and the blobs an actor's state taken out
//! refers to, and its host holds the instance to them (ADR-0014). A read of a
//! blob, its hash, a put, and a kind's head are calls out.

use crate::Written;
use crate::boundary::Tickets;
use crate::decoded::{Refs, unkept};
use crate::records::{
    self, Born, CancelRecord, ClaimRecord, Gone, Handed, HoldRecord, HolderRecord, ItemHead, JobRecord, Kept, Keying,
    LineRecord, Naming, Other, OutHead, Parent, PinRecord, RefRecord, Requesting, Reread, SendRecord, Span,
    SpawnRecord, Spawning, StageRecord, Staging, StoodRecord, Stopped, TakenOver, TurnEnds, UnreadRecord, Waited,
    WatchRecord,
};
use crate::section;
use crate::{
    Above, Actors, ActorsReader, Asked, Asking, BlobId, Bytes, Children, Declared, DeclaredRef, Due, Ended,
    EngineStats, Fault, How, Item, Recent, RecentWire, Tie, Tied, Unanswered,
};
use crate::{
    Arena, Beginning, Birth, BlobType, Cancels, Closing, CompiledCode, Guests, HostPuts, Instances, Keeps, Mail,
    PinSource, Preparing, Puts, Refused, Spares, Stored,
};
use crate::{
    Effect, OldState, Owed, Owes, Proof, Proving, Relying, Runs, SeatNumber, Seated, Seats, SenderType, Table, Time,
    Turning, Unfit, WallTime, What,
};
use crate::{HandledList, HeldAt, TakeOverError, Upgrade, Upgrades};
use crate::{holders, pins};
use aethereal_data::Digest;
use aethereal_data::{
    ActorId, ActorPath, Budget, Decode, DecodeError, Encode, EncodeError, FieldBytes, KindId, KindKey, KindName,
    NamedFields, NamedSchema, PathSegment, Reader, SchemaNodes, Shape, from_bytes, to_bytes,
};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::any::Any;
use core::cell::OnceCell;
use core::cell::{Cell, RefCell};
use core::iter::Peekable;
use core::mem;
use core::mem::MaybeUninit;
use core::slice;

/// Begins an actor of one type as it is seated, where it stands, from its config's bytes.
type Begin =
    fn(&[u8], Seated, &Standing, &Host, &mut Asked, &mut Instances, &mut Spares) -> Result<Box<dyn Lodged>, Fault>;

/// Takes an actor of one type in from where it stands and its state, as [`Lodged::take_out`] wrote them.
type TakeIn = fn(&[u8], usize) -> Option<(Box<dyn Lodged>, Standing)>;

/// Builds an actor of one type from where it stands and the state another version of its code left, as that version's
/// [`Lodged::take_out`] wrote them, read with the schema that version declared, within a read limit: why it did not,
/// otherwise (ADR-0054).
type TakeOver = fn(&[u8], &SchemaNodes, usize) -> Result<(Box<dyn Lodged>, Standing), String>;

/// Holds a child of one type that a turn of the guest's code stood up, which the turn holds as any actor: nothing when
/// it is not of that type.
type Lodge = fn(Box<dyn Runs>) -> Option<Box<dyn Lodged>>;

/// The most bytes a state's schema handed in to take a state over allocates as it is read: its host read it from a
/// section it checked, within as much (ADR-0054).
const SCHEMA_BYTES: usize = 1 << 20;

/// Where an actor of the guest stands: its path, and what is above it.
struct Standing {
    path: ActorPath,
    above: Above,
}

impl Standing {
    /// Where `born` says an actor stands.
    fn of(born: Born) -> Self {
        let above = match born.parent {
            Parent::Chassis => Above::Chassis,
            Parent::Beneath { id, seat } => {
                Above::Elsewhere(Seated { id: ActorId::new(id), seat: SeatNumber::new(seat) })
            }
        };

        Self { path: born.path, above }
    }

    /// Where it stands, as it is written.
    fn born(&self) -> Born {
        let parent = match self.above {
            Above::Chassis => Parent::Chassis,
            Above::Actor(above, _) | Above::Elsewhere(above) => {
                Parent::Beneath { id: above.id.bits(), seat: above.seat.number() }
            }
        };

        Born { path: self.path.clone(), parent }
    }
}

/// What the guest's code does for one actor type it makes before there is an actor of it to ask: begin one, take one
/// in, build one from the state another version of it left (ADR-0054), and hold a child of it its turn stood up. What
/// an actor of it does itself, `Lodged` asks of it.
pub struct Type {
    declared: &'static Declared,
    begin: Begin,
    take_in: TakeIn,
    take_over: TakeOver,
    lodge: Lodge,
}

impl Type {
    /// What the guest's code does for actors of type `A`.
    #[must_use]
    pub const fn of<A: Upgrades>() -> Self {
        Self {
            declared: Declared::of::<A>(),
            begin: begin::<A>,
            take_in: take_in::<A>,
            take_over: take_over::<A>,
            lodge: lodge::<A>,
        }
    }
}

/// What the guest holds each of its actors as: one that runs, and answers itself whether it moves onto its kind's
/// head and how it is written out of the instance. Every type `guest!` lists is one.
trait Lodged: Runs {
    /// What it answers when it is asked whether to move onto its kind's head (ADR-0054).
    fn upgrade(&self) -> Upgrade;

    /// Writes it, standing where `standing` says, after `out`, as [`records::carried`] reads it: the length of what
    /// follows, where it stands and then its state, at [`Within`](crate::Within), and then the blob of each reference in them.
    ///
    /// # Errors
    ///
    /// Why where it stands or its state does not encode: nothing is written then.
    fn take_out(&self, standing: &Standing, out: &mut Vec<u8>) -> Result<(), EncodeError>;

    /// Reads its own state again, and each of `asks`, the context of an ask it still waits on, as the handler of its
    /// answer reads it, within `read_limit` bytes each, each protocol reference proven by `host`, held by `me`, as its
    /// decode proves one: the ticket of each handle they hold. What its new code reads of what it holds as its group
    /// moves (ADR-0054).
    ///
    /// # Errors
    ///
    /// Why they do not read: a reference whose actor's code, once the group has moved, does not keep its protocol,
    /// [`TakeOverError::Unproven`] naming where it is held.
    fn reread(&self, me: Seated, asks: &[Waited], host: &Host, read_limit: usize) -> Result<Vec<u64>, String>;
}

impl<A: Upgrades> Lodged for A {
    fn upgrade(&self) -> Upgrade {
        Upgrades::upgrade(self)
    }

    fn take_out(&self, standing: &Standing, out: &mut Vec<u8>) -> Result<(), EncodeError> {
        let mut written = Written::writing(|writer| {
            standing.born().encode(writer)?;
            self.encode(writer)
        })?;
        records::write_carried(out, written.bytes(), written.pins().iter().map(Bytes::id));
        written.transfer_debts();

        Ok(())
    }

    fn reread(&self, me: Seated, asks: &[Waited], host: &Host, read_limit: usize) -> Result<Vec<u64>, String> {
        let mut tickets = Vec::new();
        let written = Written::of(self).map_err(|error| error.to_string())?;
        let bytes = written.bytes();
        let reading = (Refs::Asked { by: me, table: host }, Tickets::Noted(&mut tickets));
        let failed = written.reading_tickets(read_limit, reading, |reader| {
            let read = A::decode(reader).err();

            Ok(read.map(|error| (error, bytes.len() - reader.input().len())))
        });
        let failed = failed.map_err(|error| error.to_string())?;
        if let Some((error, read)) = failed {
            return Err(unproven(error, || held_at(&A::SHAPE, bytes, read)).to_string());
        }

        for ask in asks {
            let context = carried_in(&ask.context).ok_or_else(|| String::from("a context was not handed in whole"))?;
            let reading = (Refs::Asked { by: me, table: host }, Tickets::Noted(&mut tickets));
            let read = <A::Handles as HandledList<A>>::reread_context(ask.answer, &context, read_limit, reading);
            read.map_err(|error| unproven(error, || HeldAt::Ask(ask.count)).to_string())?;
        }

        Ok(tickets)
    }
}

/// Why what a moving actor holds did not read, as `error` says: a reference whose actor does not keep its protocol,
/// held where `at` says, or another reason it does not read (ADR-0054).
fn unproven(error: DecodeError, at: impl FnOnce() -> HeldAt) -> TakeOverError {
    if error == unkept() {
        TakeOverError::Unproven { at: at() }
    } else {
        TakeOverError::Unreadable(error)
    }
}

/// Where in a state of the shape `shape`, whose bytes are `bytes`, a read that stopped once `read` of them were read
/// stopped: the top-level field the last byte read lies in, or the state itself when none is found, as its top level
/// is not a struct (ADR-0054).
fn held_at(shape: &'static Shape, bytes: &[u8], read: usize) -> HeldAt {
    let Shape::Struct { fields, .. } = *shape else {
        return HeldAt::State;
    };
    let nodes = SchemaNodes::of(shape);
    let schema = NamedSchema::of(&nodes);
    let Ok(found) = NamedFields::of(&schema, bytes) else {
        return HeldAt::State;
    };
    let last = bytes.as_ptr().addr() + read.saturating_sub(1);
    let field = fields.iter().find(|field| {
        let FieldBytes::Same(within) = found.field(field.name, &field.shape) else {
            return false;
        };
        let from = within.as_ptr().addr();

        (from..from + within.len()).contains(&last)
    });

    field.map_or(HeldAt::State, |field| HeldAt::Field(field.name))
}

/// Nothing, for every type that says how it moves onto its kind's head: what `guest!` checks of each type it lists,
/// on every target, so a guest that does not say does not build (ADR-0054).
pub const fn upgrades<A: Upgrades>() {}

/// The calls out a guest makes to its host, which the guest's crate imports: each answered from what the call under
/// way was lent (ADR-0015).
pub struct Calls {
    /// The id of the child the [`Naming`] written at the address, of the length, names, beneath the actor of the id.
    pub child: extern "C" fn(u64, u32, u32) -> u64,
    /// The seat of the child of the id, beneath the actor whose call it is, when it was made or stood up in the step:
    /// `u64::MAX` when none was.
    pub child_seat: extern "C" fn(u64) -> u64,
    /// Whether the actor whose call it is has made the child of the id: one when it has.
    pub has_made: extern "C" fn(u64) -> u32,
    /// Whether the path written at the address, of the length, names a live actor: one when it does, and then its
    /// id and seat are written at the third address, as 16 bytes.
    pub resolve: extern "C" fn(u32, u32, u32) -> u32,
    /// The actor the path written at the address, of the length, names, when one of the key is live there,
    /// or the place's id in no seat: its id and seat written at the fourth address, as 16 bytes.
    pub reach: extern "C" fn(u32, u32, u64, u32),
    /// Whether the child the [`Naming`] written at the second address, of the length, names beneath the actor of the
    /// id is live and of the key: one when it is, and then its id and seat are written at the fifth
    /// address, as 16 bytes.
    pub reach_child: extern "C" fn(u64, u32, u32, u64, u32) -> u32,
    /// Whether the logical slot path written at the address, of the length, is bound to a live concrete actor: one
    /// when it is, and then its id and seat are written at the third address, as 16 bytes (ADR-0076).
    pub resolve_binding: extern "C" fn(u32, u32, u32) -> u32,
    /// The concrete live actor bound to the logical slot path written at the address, of the length, when one of the
    /// key is bound there, or the logical slot's id in no seat: its id and seat written at the fourth address, as 16
    /// bytes (ADR-0076).
    pub reach_binding: extern "C" fn(u32, u32, u64, u32),
    /// Whether the logical child [`Naming`] written at the second address, of the length, beneath `parent` is bound
    /// to a live concrete actor of the key: one when it is, and then its id and seat are written at the fifth address,
    /// as 16 bytes (ADR-0076).
    pub reach_child_binding: extern "C" fn(u64, u32, u32, u64, u32) -> u32,
    /// The concrete target id bound to logical slot `slot`, or `u64::MAX` when unbound (ADR-0076).
    pub child_binding: extern "C" fn(u64) -> u64,
    /// The next monotonic generation number for a replaceable child at logical slot `slot` (ADR-0076).
    pub next_generation: extern "C" fn(u64) -> u64,
    /// The parent actor id of the live actor `id`, or `u64::MAX` when it is a root or not live (ADR-0075).
    pub parent_of: extern "C" fn(u64) -> u64,
    /// Whether a live actor of the key stands at the path (or logical binding when `replaceable == 1`) keeping every
    /// [`Relying`] written at the relying span: `0` for `Ok`, `1` for `Missing`, `2` for `Incompatible` (ADR-0022).
    pub holds_protocol: extern "C" fn(u32, u32, u64, u32, u32, u32) -> u32,
    /// Whether the actor of the id is live: one when it is.
    pub is_live: extern "C" fn(u64) -> u32,
    /// Whether the type of the actor of the id lists every kind of the ids written at the address, of the length:
    /// one when it does.
    pub lists: extern "C" fn(u64, u32, u32) -> u32,
    /// Whether the type of the actor of the id keeps every [`Relying`] written at the address, of the length:
    /// one when it does (ADR-0022, ADR-0054).
    pub keeps: extern "C" fn(u64, u32, u32) -> u32,
    /// Whether the sender of the item of the batch handed in at the index sent it as the type of the id, as its host
    /// holds the stamp the engine put on it at the send: one when it did (ADR-0058).
    pub sent_is: extern "C" fn(u32, u64) -> u32,
    /// Whether the type the sender of the item of the batch handed in at the index, the actor of the id, sent it as
    /// keeps every [`Relying`] written at the address, of the length, as its host holds the stamp the engine put on it
    /// at the send: one when it does (ADR-0058). When it does, its host relies on the sender for each, held by the
    /// guest the item is handed to, for the call's turn of the index (ADR-0054).
    pub sent_proves: extern "C" fn(u32, u64, u32, u32) -> u32,
    /// Whether the type of the actor of the second id keeps every [`Relying`] written at the address, of the length,
    /// one after another as [`Relying::to_bytes`] writes them: one when it does. When it does, its host relies on the
    /// actor for each, held by the actor of the first id, whose code the call's turn of the index runs: the proof a
    /// cast makes (ADR-0016, ADR-0054).
    pub proves: extern "C" fn(u32, u64, u64, u32, u32) -> u32,
    /// As [`Self::proves`], for the actor of the second id, in the seat of the number, which the actor of the first id
    /// decoded a reference to: the proof a read makes. Its host may take the read as kept and prove it once the call is
    /// done, when it gave the seat in the call to a child whose type it learns only then (ADR-0054).
    pub reads: extern "C" fn(u32, u64, u64, u64, u32, u32) -> u32,
    /// Relies on the actor of the second id for each [`Relying`] written at the address, of the length, as
    /// [`Self::proves`] does, held by the actor of the first id, for a proof the guest checked itself, of an actor whose
    /// type it holds: itself, its parent, or a child the turn stood up. Its host checks the proof again, and fails the
    /// turn of the index when the actor is none of those, or its type does not keep every reliance (ADR-0054).
    pub rely: extern "C" fn(u32, u64, u64, u32, u32),
    /// Whether the table held the actor of the id as the step began, or it was stood up since in the part: one when
    /// it was.
    pub held: extern "C" fn(u64) -> u32,
    /// A seat for a child, which [`given_seat`] reads from what the host answers.
    pub take: fn() -> SeatNumber,
    /// Hands back the seat of a child that never began.
    pub give_back: fn(SeatNumber),
    /// Begins the child of other code the [`Spawning`] written at the address, of the length, names: answers as
    /// [`records::refusal`] writes it.
    pub spawn: extern "C" fn(u32, u32) -> u64,
    /// Writes the fault the `begin` of the last child of other code refused returned at the address, as
    /// [`records::write_fault`] writes it, in the length the spawn's answer said.
    pub refusal: extern "C" fn(u32),
    /// The actor types the guest's blob makes, which it begins itself: its host begins a child of any other.
    pub made: &'static [&'static Declared],
    /// How many bytes the blob of the engine's number and bits holds, when the instance holds a pin on it or one was
    /// offered to the call: `u64::MAX` otherwise.
    pub blob_len: extern "C" fn(u32, u64) -> u64,
    /// Copies the bytes of the blob of the engine's number and bits to the address, as [`Self::blob_len`] allows.
    pub blob_read: extern "C" fn(u32, u64, u32),
    /// Writes the content hash of the blob of the engine's number and bits at the address, as 32 bytes, as
    /// [`Self::blob_len`] allows: one when it did.
    pub blob_hash: extern "C" fn(u32, u64, u32) -> u32,
    /// Puts bytes, or text, as a blob, in a call out to its host, which [`put_with`] and [`put_utf8_with`] answer
    /// (ADR-0062).
    pub put: HostPuts,
    /// The time the step carries, in nanoseconds on the host's clock (ADR-0018).
    pub now: extern "C" fn() -> u64,
    /// The wall time the step carries, in milliseconds since the Unix epoch (ADR-0001).
    pub wall_time: extern "C" fn() -> u64,
    /// Whether the engine's lifecycle runs the stage of the kind of these bits, its plain bytes read as little-endian:
    /// one when it does (ADR-0020).
    pub runs_stage: extern "C" fn(u64) -> u32,
    /// Whether the kind whose name is written at the address, of the length, has a head: one when it has, and then the
    /// blob's engine and bits are written at the third address, as 12 bytes, and a pin on it is offered to the call
    /// (ADR-0054).
    pub head: extern "C" fn(u32, u32, u32) -> u32,
    /// Prepares the encoded [`section::Made`] for `kind` in code blob `(engine, bits)` in the host's reply buffer and
    /// answers its byte length (ADR-0015, ADR-0059): zero when unknown or not made.
    pub named_len: extern "C" fn(u32, u64, u32, u32) -> u32,
    /// Prepares the encoded [`RecentWire`] from `since` on in the host's reply buffer and answers its byte length
    /// (ADR-0053): zero when unread.
    pub recent_len: extern "C" fn(u64) -> u32,
    /// Prepares the encoded [`EngineStats`] in the host's reply buffer and answers its byte length (ADR-0053): zero
    /// when unread.
    pub engine_stats_len: extern "C" fn() -> u32,
    /// Copies the host's prepared reply buffer into guest memory at the address.
    pub reply_read: extern "C" fn(u32),
    /// Whether the blocking turn the call runs has been asked to stop, by its actor's parent or its deadline: one when
    /// it has, and nought for a sync turn's call, which nothing asks (ADR-0072).
    pub is_cancelled: extern "C" fn() -> u32,
}

/// What asks a blocking turn of the guest's to stop, as its code reads it: a call out to its host, which reads the
/// engine's token for it (ADR-0072).
struct AskedToStop {
    calls: &'static Calls,
}

impl Cancels for AskedToStop {
    fn is_cancelled(&self) -> bool {
        (self.calls.is_cancelled)() != 0
    }

    /// Run at once when the turn has been asked to stop, and dropped otherwise: a guest's code cannot stop itself apart
    /// from its own look at the flag, which its host stops for it, trapping its instance.
    fn on_cancel(&self, hook: Box<dyn FnOnce() + Send>) {
        if self.is_cancelled() {
            hook();
        }
    }
}

/// What the guest holds: its actors, where its host writes what it hands in, and where it writes what it asked for.
#[derive(Default)]
struct Guest {
    actors: Vec<Slot>,
    /// The most bytes a read of one piece of mail, config, or state allocates, as its host sets it as it loads the
    /// instance: none before, so nothing is read.
    read_limit: usize,
    /// The handles of the slots in `actors` that are empty, given to the next actors the guest keeps.
    free: Vec<u32>,
    inbox: Vec<u8>,
    out: Vec<u8>,
    /// The bytes the records point to that no buffer of `asked` holds: the keys of children spawned, and the paths and
    /// state of children taken out.
    held: Vec<u8>,
    /// The pin records of a call that writes no other records, as its host asks for them after it.
    pinned: Vec<u8>,
    /// The pin changes taken from the guest's buffer, emptied and kept for its room.
    changes: Vec<pins::Change>,
    /// The holder records of a call that writes no other records, as its host asks for them after it.
    let_go: Vec<u8>,
    /// The changes to how many values hold each debt, taken from the guest's buffer, emptied and kept for its room.
    holder_changes: Vec<holders::Change>,
    /// The call's turns that were handed mail that did not read, for its host to answer or drop: emptied as each call
    /// opens, and kept for its room (ADR-0017).
    unread: Vec<UnreadRecord>,
    asked: Asked,
    /// The buffers its actors' turns dropped unput, and those its host copied blobs out of, emptied and kept in its own
    /// memory to hand out again, as the engine keeps a native actor's: one pool for every actor of the instance, as one
    /// thread runs them all, kept under [`MOST_KEPT_BYTES`] (ADR-0042, ADR-0062).
    spares: Spares,
    /// What its actors' turns are lent: a guest's actors are its own code, run in no instance, so it holds no
    /// instance, and it carries the calls out to its host that begin a child of any other code.
    instances: Instances,
}

/// One actor of the guest, by the handle its host knows it by.
enum Slot {
    Live {
        runs: Box<dyn Lodged>,
        me: Seated,
        standing: Standing,
    },
    /// Empty, as its actor ended or was taken out of the instance: its handle is given to the next actor kept.
    Empty,
}

std::thread_local! {
    static GUEST: RefCell<Guest> = RefCell::new(Guest::new());
    /// The seats the host gave in the call under way that are in another part than the actor whose call it is.
    static ELSEWHERE: RefCell<Vec<SeatNumber>> = const { RefCell::new(Vec::new()) };
    /// Which of the call under way's turns is running, counted from zero.
    static TURN: Cell<u32> = const { Cell::new(0) };
    /// Bounded move-to-front cache of dynamic `spawn_named*` target declarations keyed by immutable `(BlobId,
    /// KindName)`, paired with pre-encoded `section::of` bytes to avoid repeated host crossings and schema decoding.
    static NAMED_CACHE: RefCell<Vec<CachedNamed>> = const { RefCell::new(Vec::new()) };
}

/// Maximum entries retained in [`NAMED_CACHE`] per guest instance.
const NAMED_CACHE_CAPACITY: usize = 32;

/// One cached target declaration for dynamic `spawn_named*` inside a guest instance.
struct CachedNamed {
    blob: BlobId,
    kind: KindName,
    made: Arc<BlobType>,
    section_of: Vec<u8>,
}

/// The most bytes of buffers a guest keeps for its actors, the engine's default for each native actor (ADR-0042,
/// ADR-0062).
const MOST_KEPT_BYTES: usize = 16 << 20;

/// The handle of an actor that did not begin or was not taken in, and of a child of a turn that failed, which the guest
/// drops as the engine drops it: never one the guest keeps.
const NO_HANDLE: u32 = u32::MAX;

/// The top bit of a seat the host gives, set when the seat is in another part.
const ELSEWHERE_BIT: u64 = 1 << 63;

/// Begins an actor of type `A` as `me`, where it stands, from its config's bytes.
fn begin<A: Upgrades>(
    config: &[u8],
    me: Seated,
    standing: &Standing,
    host: &Host,
    asked: &mut Asked,
    instances: &mut Instances,
    spares: &mut Spares,
) -> Result<Box<dyn Lodged>, Fault> {
    let mut budget = Budget::new(instances.read_limit());
    // Its host offered the call the pins the config holds (ADR-0014), and proves each protocol reference in it as the
    // actor reads it, held by the actor (ADR-0054).
    let offers = ActorsReader::of(&PinSource::OFFERED, Refs::Asked { by: me, table: host });
    let mut reader = Reader::<Actors>::new(config, &mut budget, offers);
    let config = A::Config::decode(&mut reader)?;
    let Standing { path, above } = standing;
    // A guest's code keeps no resource, and keeps its buffers in its own memory (ADR-0010, ADR-0015, ADR-0062).
    let mut beginning = Beginning::beneath(me, path, above, host, asked, instances, Keeps::Claimed(spares));
    let actor = A::begin(config, &mut beginning)?;

    Ok(Box::new(actor))
}

/// An actor of type `A` taken in from `bytes`, its path and state as [`Lodged::take_out`] wrote them, read within
/// `read_limit` bytes: nothing when they do not read back.
fn take_in<A: Upgrades>(bytes: &[u8], read_limit: usize) -> Option<(Box<dyn Lodged>, Standing)> {
    let (born, actor) = carried_in(bytes)?
        .reading(read_limit, Refs::Carried, |reader| Ok((Born::decode(reader)?, A::decode(reader)?)))
        .ok()?;

    Some((Box::new(actor), Standing::of(born)))
}

/// An actor of type `A` built from `carried`, where it stood and the state another version of its code left, as that
/// version's [`Lodged::take_out`] wrote them, the state read by field name with `schema`, the schema that version
/// declared, within `read_limit` bytes, into `A`'s portable form, which its `take_over` builds it from: why it was not,
/// otherwise (ADR-0054).
fn take_over<A: Upgrades>(
    carried: &[u8],
    schema: &SchemaNodes,
    read_limit: usize,
) -> Result<(Box<dyn Lodged>, Standing), String> {
    let written = carried_in(carried).ok_or_else(|| String::from("the old state was not handed over whole"))?;
    let (born, rest) = written
        .reading(read_limit, Refs::Carried, |reader| Ok((Born::decode(reader)?, reader.input().len())))
        .map_err(|error| error.to_string())?;
    let bytes = written.bytes();
    let state = Written::new(bytes[bytes.len() - rest..].to_vec(), written.pins().to_vec());
    let old = OldState::new(&state, schema, read_limit);
    let actor = A::read(&old).and_then(A::take_over).map_err(|error| error.to_string())?;

    Ok((Box::new(actor), Standing::of(born)))
}

/// `bytes`, which its host handed in as [`records::carried`] reads them, as written: with a pin on each blob they
/// refer to, which the host offered to the call and checks the pins taken against (ADR-0014, ADR-0015).
fn carried_in(bytes: &[u8]) -> Option<Written> {
    let (written, blobs) = records::carried(bytes)?;

    Some(Written::new(written.to_vec(), blobs.into_iter().map(Bytes::pin).collect()))
}

/// `runs`, a child a turn of the guest's code stood up, held as what it is, an actor of type `A`: nothing when it is
/// not, which a guest's own types rule out, as [`lodged`] finds each child's type by its kind.
fn lodge<A: Upgrades>(runs: Box<dyn Runs>) -> Option<Box<dyn Lodged>> {
    let actor = (runs as Box<dyn Any>).downcast::<A>().ok()?;

    Some(actor)
}

/// `runs`, a child a turn of the guest's code stood up, held as what the type of its kind in `types` is: nothing when
/// `types` makes no such type. The turn holds it as any actor, as it begins a child of the guest's own type as a
/// native program does, so it is held as what it is here, once, as it comes to the guest to keep.
fn lodged(types: &[Type], runs: Box<dyn Runs>) -> Option<Box<dyn Lodged>> {
    if (&*runs as &dyn Any).is::<LocalBegun>() {
        return (runs as Box<dyn Any>).downcast::<LocalBegun>().ok().map(|local| local.lodged);
    }
    let id = runs.declared().id();
    let made = types.iter().find(|made| made.declared.id() == id)?;

    (made.lodge)(runs)
}

/// Where the host writes up to `len` bytes to hand in: an address in the guest's memory, which stays where it is until
/// the host asks for more room than it has.
#[must_use]
pub fn inbox(len: u32) -> u32 {
    GUEST.with_borrow_mut(|guest| {
        let short = guest.inbox.len() < len as usize;
        if short {
            guest.inbox.resize(len as usize, 0);
        }

        address(guest.inbox.as_ptr())
    })
}

/// Where what the last call asked for lies: its address in the high 32 bits, and its length in the low.
#[must_use]
pub fn out() -> u64 {
    GUEST.with_borrow(Guest::out_at)
}

/// Begins an actor of the `of`th type in `types`, as `me` and `seat` name it, from the first `len` bytes of the inbox:
/// a [`Born`] saying where it stands, its length first, and then its config. Its handle, or `u32::MAX` when its
/// `begin` failed.
#[must_use]
pub fn begin_at(types: &'static [Type], calls: &'static Calls, of: u32, me: u64, seat: u64, len: u32) -> u32 {
    GUEST.with_borrow_mut(|guest| {
        let me = Seated { id: ActorId::new(me), seat: SeatNumber::new(seat) };
        let Some(made) = types.get(of as usize) else {
            return NO_HANDLE;
        };
        // What the last call asked for has been read by now, so its buffers are emptied for this one.
        guest.open(calls, types);
        let inbox = mem::take(&mut guest.inbox);
        let len = (len as usize).min(inbox.len());
        let began = standing(&inbox[..len], guest.read_limit).map_err(Fault::from).and_then(|(standing, config)| {
            let Guest { asked, instances, spares, .. } = &mut *guest;
            let runs = (made.begin)(config, me, &standing, &Host::new(calls), asked, instances, spares)?;
            Ok((runs, standing))
        });
        guest.inbox = inbox;
        let (handle, last) = match began {
            Ok((runs, standing)) => (guest.seat(runs, me, standing), Last::Ran),
            Err(fault) => (NO_HANDLE, Last::Failed(fault)),
        };
        room_for_head(&mut guest.out);
        write_ends(&mut guest.out, &guest.asked, (0, &mut guest.unread), &mut Counted::default());
        guest.write_records(types, 1, 0, &last);

        handle
    })
}

/// Where an actor to begin stands, and its config, from what its host handed in: a [`Born`], its length first, and then
/// the config's bytes. The [`Born`] is read within `read_limit` bytes.
fn standing(handed: &[u8], read_limit: usize) -> Result<(Standing, &[u8]), DecodeError> {
    let (len, rest) = handed.split_at_checked(4).ok_or(DecodeError::UnexpectedEnd)?;
    let len = len.try_into().map_or(0, u32::from_le_bytes) as usize;
    let (born, config) = rest.split_at_checked(len).ok_or(DecodeError::UnexpectedEnd)?;
    let born = from_bytes::<Born>(born, &mut Budget::new(read_limit))?;

    Ok((Standing::of(born), config))
}

/// Takes in an actor of the `of`th type in `types`, as `me` and `seat` name it, from the first `len` bytes of the
/// inbox: its path and state, as the guest that took it out wrote them. Its handle, or `u32::MAX` when they do not read
/// back.
#[must_use]
pub fn take_in_at(types: &[Type], of: u32, me: u64, seat: u64, len: u32) -> u32 {
    GUEST.with_borrow_mut(|guest| {
        let me = Seated { id: ActorId::new(me), seat: SeatNumber::new(seat) };
        let Some(made) = types.get(of as usize) else {
            return NO_HANDLE;
        };
        let len = (len as usize).min(guest.inbox.len());
        let Some((runs, standing)) = (made.take_in)(&guest.inbox[..len], guest.read_limit) else {
            return NO_HANDLE;
        };

        guest.seat(runs, me, standing)
    })
}

/// Takes the actor `handle` names out of the instance: writes where it stands and its state, at [`Within`](crate::Within), as a child
/// taken out is written, and answers where they lie, as [`out`] does. Nothing, `0`, when it holds no such actor or
/// its state does not encode.
#[must_use]
pub fn take_out_at(handle: u32) -> u64 {
    GUEST.with_borrow_mut(|guest| {
        let Some(slot) = guest.actors.get_mut(handle as usize) else {
            return 0;
        };
        let Slot::Live { runs, standing, .. } = mem::replace(slot, Slot::Empty) else {
            return 0;
        };
        guest.free.push(handle);
        guest.held.clear();
        let wrote = runs.take_out(&standing, &mut guest.held);
        if wrote.is_err() {
            return 0;
        }

        (u64::from(address(guest.held.as_ptr())) << 32) | guest.held.len() as u64
    })
}

/// Runs the actor `handle` names on the `items` items written into the first `len` bytes of the inbox, each an
/// [`ItemHead`] and then its bytes, one turn for each until one fails or closes the actor. The actor had sent `sent`
/// pieces of mail and jobs before the first, which its turns count on from, as the engine counts them, so a job's id is
/// the one its host files it under (ADR-0018). Answers where what the turns asked for lies, as [`out`] does.
#[must_use]
pub fn turns(types: &'static [Type], calls: &'static Calls, handle: u32, items: u32, len: u32, sent: u64) -> u64 {
    GUEST.with_borrow_mut(|guest| {
        // What the last call asked for has been read by now, so its buffers are emptied for this batch, whose turns
        // all add to them.
        guest.open(calls, types);
        room_for_head(&mut guest.out);
        let host = Host::new(calls);
        let Guest { actors, inbox, asked, out, instances, read_limit, unread, spares, .. } = &mut *guest;
        let read_limit = *read_limit;
        let Some(Slot::Live { runs, me, standing }) = actors.get_mut(handle as usize) else {
            return 0;
        };
        // Every actor a guest holds is an `Actor`, which computes each turn when it is asked for and has nothing to
        // prepare, so its batch goes straight to its turns.
        let inbox = &inbox[..(len as usize).min(inbox.len())];
        let mut rest = inbox;
        let mut ran: u32 = 0;
        let mut last = Last::Ran;
        let mut stood_before = 0;
        let mut counted = Counted::default();
        let mut sent = sent;
        for _ in 0..items {
            // The item's sender sent it as the type its host holds the stamp of, by the item's place in the batch.
            let sender_type = SenderType::Hosted { item: ran, calls };
            let Some((read, ItemHead { source, chain, handed, .. }, after)) = read_item(rest, sender_type, read_limit)
            else {
                break;
            };
            rest = after;
            // What became of a request is handed to its handler with the request as it was filed, which the turn
            // reads.
            // What the item is to a request: one the turn answers, now or by holding it, and the deadline its asks inherit
            // (ADR-0017, ADR-0041).
            let (tie, due) = match handed {
                Handed::Asks { request, due, .. } => (Tie::asks(request), due),
                _ => (Tie::TELL, Due::Never),
            };
            let filed;
            let item = match read {
                Inboxed::Item(item) => item,
                Inboxed::Answer { mail, asking } => {
                    filed = asking;
                    Item::Answer { mail, asking: &filed }
                }
                Inboxed::Unanswered { mail, asking } => {
                    filed = asking;
                    Item::Unanswered { mail, asking: &filed }
                }
            };
            TURN.set(ran);
            stood_before = asked.stood_count();
            let Standing { path, above } = &*standing;
            let keeps = Keeps::Claimed(spares);
            let turning =
                Turning::new(*me, path, above, &host, &host, asked, instances, keeps, sent, source, chain, tie, due);
            // Only a blocking turn reads whether it was asked to stop, from its host: a sync turn makes no call out.
            let asked_to_stop = AskedToStop { calls };
            let turning = if runs.declared().is_blocking() {
                turning.cancelled_by(&asked_to_stop)
            } else {
                turning
            };
            let result = runs.turn(item, turning);
            // The buffers its host copied the turn's blobs out of are handed out again from the next turn on.
            spares.keep_all(asked.lent().1.take_copied(), MOST_KEPT_BYTES);
            sent = asked.last_sent(*me).unwrap_or(sent);
            write_ends(out, asked, (ran, unread), &mut counted);
            ran += 1;
            last = match result {
                Err(fault) => Last::Failed(fault),
                Ok(()) if counted.closes => Last::Closed,
                Ok(()) => Last::Ran,
            };
            // The engine asks for no turn after one that fails or closes the actor, so none is run.
            let ends_batch = !matches!(last, Last::Ran);
            if ends_batch {
                break;
            }
        }
        guest.write_records(types, ran, stood_before, &last);

        guest.out_at()
    })
}

/// How the last turn a guest ran ended: as [`Stopped`] says, with the fault itself while the guest still holds it.
enum Last {
    Ran,
    Failed(Fault),
    Closed,
}

/// An item read from the inbox: one whole, or what became of a request with the request as its host filed it, which
/// the item refers to.
enum Inboxed<'a> {
    Item(Item<'a>),
    Answer { mail: Mail<'a>, asking: Asking },
    Unanswered { mail: Mail<'a>, asking: Asking },
}

/// One item read from the inbox, its head, and what follows it, its mail sent as `sender_type` and read within
/// `read_limit` bytes.
fn read_item<'a>(
    items: &'a [u8],
    sender_type: SenderType<'a>,
    read_limit: usize,
) -> Option<(Inboxed<'a>, ItemHead, &'a [u8])> {
    let head = ItemHead::read(items)?;
    let rest = items.get(ItemHead::BYTES..)?;
    let (bytes, rest) = rest.split_at_checked(head.len as usize)?;
    let ItemHead { handed, source, chain, .. } = head;
    // Its host offered the call the pins the item holds (ADR-0014).
    let mail = |kind, bytes| Mail::new(kind, bytes, &PinSource::OFFERED, source, sender_type, chain, read_limit);
    let read = match handed {
        Handed::Mail { kind } | Handed::Asks { kind, .. } => Inboxed::Item(Item::Mail(mail(kind, bytes))),
        Handed::Ended(gone) => Inboxed::Item(Item::Ended(ended(gone, source, bytes)?)),
        Handed::Answer { kind, request, context, due } => {
            let (bytes, asking) = filed(bytes, (request, kind, due), context)?;
            Inboxed::Answer { mail: mail(kind, bytes), asking }
        }
        Handed::Unanswered { answer, request, context, due } => {
            let (bytes, asking) = filed(bytes, (request, answer, due), context)?;
            Inboxed::Unanswered { mail: mail(KindId::of::<Unanswered>(), bytes), asking }
        }
    };

    Some((read, head, rest))
}

/// The bytes of what became of the request of the count `request`, answered with a kind `answer` names and due as
/// `due` says, and the request as its host filed it: the last `context` of `bytes` are its context, as
/// [`records::carried`] reads it. Kept out of line, as most items are mail.
#[cold]
#[inline(never)]
fn filed(bytes: &[u8], (request, answer, due): (u64, KindId, Due), context: u32) -> Option<(&[u8], Asking)> {
    let (bytes, context) = bytes.split_at_checked(bytes.len().checked_sub(context as usize)?)?;

    Some((bytes, Asking { count: request, answer, context: carried_in(context)?, lent: Vec::new(), due }))
}

/// The ending of `source`, which ended as `gone` says, a fault written in `bytes`: nothing when that does not read.
/// Kept out of line: built in the reading of mail, which most items are, it costs each piece of mail about a hundred
/// instructions.
#[cold]
#[inline(never)]
fn ended(gone: Gone, source: Seated, bytes: &[u8]) -> Option<Ended> {
    let how = match gone {
        Gone::Closed => How::Closed,
        Gone::Failed => How::Failed(records::fault_at(bytes)?),
        Gone::Earlier => How::Earlier,
    };

    Some(Ended::new(source, how))
}

/// Where a child's state is, as its stood record is written: under a handle in this instance, taken out, at an
/// offset into the guest's held bytes and of a length, or with its host, as it is of other code.
enum Held {
    Here(u32),
    Out(usize, usize),
    Elsewhere,
}

impl Guest {
    /// Opens a call: what the last one asked for has been read by its host, so it is emptied, and the seats children
    /// are given are asked of the host through `calls`.
    fn open(&mut self, calls: &'static Calls, types: &'static [Type]) {
        self.asked.empty();
        let is_hosted = self.asked.seats_mut().is_of_host();
        if !is_hosted {
            *self.asked.seats_mut() = Seats::of_host(calls.take, calls.give_back);
        }
        let is_calling = self.instances.is_guest();
        if !is_calling {
            self.instances = Instances::of_guest(
                Arc::new(Calling { calls, types, read_limit: self.read_limit }),
                calls.made,
                self.read_limit,
            );
        }
        let (_, puts, _) = self.asked.lent();
        let puts_hosted = puts.is_of_host();
        if !puts_hosted {
            *puts = Puts::of_host(calls.put, MOST_KEPT_BYTES);
        }
        self.spares.keep_all(puts.take_copied(), MOST_KEPT_BYTES);
        self.held.clear();
        self.unread.clear();
        ELSEWHERE.with_borrow_mut(Vec::clear);
        TURN.set(0);
    }

    /// A guest that holds nothing yet, whose pin changes go to a buffer of its own from then on, and whose actors keep
    /// at most [`MOST_KEPT_BYTES`] of buffers between them.
    fn new() -> Self {
        pins::take_own(&mut Vec::new());
        holders::open(Vec::new());
        let puts = Puts::new(u32::MAX, 0, usize::MAX);

        Self { asked: Asked::writing(Arena::default(), Seats::one_part(), puts, MOST_KEPT_BYTES), ..Self::default() }
    }

    /// Keeps `runs`, the actor `me` names at `path`, under the handle of an empty slot, or a new one when none is.
    fn seat(&mut self, runs: Box<dyn Lodged>, me: Seated, standing: Standing) -> u32 {
        let live = Slot::Live { runs, me, standing };
        let Some(handle) = self.free.pop() else {
            self.actors.push(live);
            return count(self.actors.len() - 1);
        };
        self.actors[handle as usize] = live;

        handle
    }

    /// Where what the last call asked for lies.
    fn out_at(&self) -> u64 {
        (u64::from(address(self.out.as_ptr())) << 32) | self.out.len() as u64
    }

    /// Keeps each child the call's turns stood up: under a handle, or taken out when its seat is in another part. The
    /// children stood up by the last turn, from the `stood_before`th, are dropped when it failed, as the engine drops
    /// them. Answers with each, and where it is held.
    fn keep_stood(&mut self, types: &[Type], stood_before: usize, is_failed: bool) -> Vec<(Seated, Seated, Held)> {
        let stood = self.asked.take_stood();
        let mut kept = Vec::with_capacity(stood.len());
        for (index, child) in stood.into_iter().enumerate() {
            let (me, path, above, runs, _) = child.into_parts();
            let Above::Actor(parent, _) = above else {
                continue;
            };
            let is_begun = (&*runs as &dyn Any).is::<Begun>();
            if is_begun {
                kept.push((me, parent, Held::Elsewhere));
                continue;
            }
            let is_dropped = is_failed && index >= stood_before;
            let held = if is_dropped {
                // The engine drops the children of a failed turn and never ends them, so the guest keeps none.
                Held::Here(NO_HANDLE)
            } else {
                self.keep(types, runs, me, Standing { path, above })
            };
            kept.push((me, parent, held));
        }

        kept
    }

    /// Keeps `runs`, the child `me` names, standing where `standing` says: under a handle in this instance, or taken
    /// out when its seat is in another part or it is blocking.
    ///
    /// # Panics
    ///
    /// When it is of no type in `types`, or where it stands or its state does not encode to be taken out. Each is a
    /// bug in the guest's code, never a state to recover from: the panic traps the call, so its host reads none of
    /// what the call asked for, the child's spawn among it, and ends every actor in the instance (ADR-0015).
    fn keep(&mut self, types: &[Type], runs: Box<dyn Runs>, me: Seated, standing: Standing) -> Held {
        let declared = runs.declared();
        let kind = declared.name();
        // `guest!` lists every type the guest makes, and a turn begins a child of no type it makes only as a child
        // of other code, which is held elsewhere: so a child of no type here is a bug in the guest's library.
        let Some(actor) = lodged(types, runs) else {
            panic!("the guest began a child of {kind}, a type it does not make");
        };
        // A blocking child runs in an instance of its own, apart from the steps, so it is taken out wherever it sits
        // (ADR-0072).
        let is_elsewhere = ELSEWHERE.with_borrow(|elsewhere| elsewhere.contains(&me.seat));
        let is_apart = actor.declared().is_blocking();
        let is_kept_here = !is_elsewhere && !is_apart;
        if is_kept_here {
            return Held::Here(self.seat(actor, me, standing));
        }
        let at = self.held.len();

        // A state that does not encode at `Within` holds a value whose codec carries it to no other instance, which
        // only a broken codec writes: so a child that cannot be taken out is a bug in its type.
        match actor.take_out(&standing, &mut self.held) {
            Ok(()) => Held::Out(at, self.held.len() - at),
            Err(error) => panic!("the guest cannot take out a child of {kind}, seated in another part: {error}"),
        }
    }

    /// Writes the record of each send, line, spawn and child stood up in what the call's `ran` turns asked for, after
    /// their ends, and the head before them all, saying how the last of them ended. Each record says where its bytes
    /// lie in the guest's memory, which keeps them until the next call.
    fn write_records(&mut self, types: &[Type], ran: u32, stood_before: usize, last: &Last) {
        let is_failed = matches!(last, Last::Failed(_));
        // Most calls spawn nothing, and a child that began was spawned, so they keep no child and write no key.
        let spawned =
            !self.asked.effects().is_empty() && self.asked.effects().iter().any(|effect| is_spawn(effect.what()));
        let mut kept = Vec::new();
        let mut keys = Vec::new();
        if spawned {
            kept = self.keep_stood(types, stood_before, is_failed);
            for effect in self.asked.effects() {
                let key = match effect.what() {
                    What::SpawnInstanced { key, .. } => to_bytes(key).unwrap_or_default(),
                    _ => Vec::new(),
                };
                keys.push((self.held.len(), key.len()));
                self.held.extend_from_slice(&key);
            }
        }
        let job_bytes = jobs(&mut self.held, &self.asked);
        let asks = contexts(&mut self.held, &mut self.asked);

        let Self { out, asked, held, changes, holder_changes, unread, .. } = self;
        let held_at = address(held.as_ptr());
        let in_held = |(at, len): (usize, usize)| Span { at: held_at + count(at), len: count(len) };
        let sends_at = out.len();
        let (refs, refers) = write_sends(out, asked, &asks, sends_at);
        let lines_at = out.len();
        for line in asked.lines() {
            let text = span(asked.text(line).as_bytes());
            out.extend_from_slice(&LineRecord { by: line.by, level: line.level, text }.to_bytes());
        }
        let spawns_at = out.len();
        for (effect, key) in asked.effects().iter().zip(keys) {
            let (from, key, seat) = match effect.what() {
                What::Spawn { from, seat } => (from, Keying::Singleton, *seat),
                What::SpawnInstanced { from, seat, .. } => (from, Keying::Keyed(in_held(key)), *seat),
                _ => continue,
            };
            let record = SpawnRecord { by: effect.seated(), kind: from.declared().id(), key, seat };
            out.extend_from_slice(&record.to_bytes());
        }
        let stood_at = out.len();
        for (me, above, held) in kept {
            let held = match held {
                Held::Here(handle) => Kept::Here { handle },
                Held::Out(at, len) => Kept::Out { state: in_held((at, len)) },
                Held::Elsewhere => Kept::Elsewhere,
            };
            out.extend_from_slice(&StoodRecord { me, above, held }.to_bytes());
        }
        let watches_at = out.len();
        write_watches(out, asked);
        write_claims(out, asked);
        jobs_out(out, asked, &asks, job_bytes.into_iter().map(in_held));
        // Where its mail's references lie is written, and its host pins them itself, so the guest's own pins go now and
        // count among the call's changes.
        if refers {
            asked.let_go_of_pins();
        }
        let pins_at = out.len();
        let pins = write_pins(out, changes);
        let refs_at = out.len();
        for reference in &refs {
            out.extend_from_slice(&reference.to_bytes());
        }
        let holders_at = out.len();
        let holders = write_holders(out, holder_changes);
        let unread_at = out.len();
        out.extend(unread.iter().flat_map(UnreadRecord::to_bytes));
        let fault_at = out.len();
        if let Last::Failed(fault) = &last {
            records::write_fault(out, fault);
        }
        let fault_len = out.len() - fault_at;
        // Every address is taken once the buffer is written, as it moves when it grows.
        let base = address(out.as_ptr());
        let at = |offset: usize| base + count(offset);
        let stopped = match last {
            Last::Ran => Stopped::No,
            Last::Closed => Stopped::Closed,
            Last::Failed(_) => Stopped::Failed { fault: Span { at: at(fault_at), len: count(fault_len) } },
        };
        let head = OutHead {
            ran,
            stopped,
            turns_at: at(OutHead::BYTES),
            sends_at: at(sends_at),
            lines_at: at(lines_at),
            spawns_at: at(spawns_at),
            stood_at: at(stood_at),
            watches_at: at(watches_at),
            pins_at: at(pins_at),
            pins,
            refs_at: at(refs_at),
            refs: count(refs.len()),
            holders_at: at(holders_at),
            holders,
            unread_at: at(unread_at),
            unread: count(unread.len()),
        };
        head.write_over(out);
    }
}

/// Empties `out` but for room for its [`OutHead`], which is written over once the rest is: room the last call's head
/// already holds, so it is not written twice. Zeroing the room each call costs more than all else the head does, as a
/// zeroing that long is a call out of the instance in wasmtime.
fn room_for_head(out: &mut Vec<u8>) {
    out.truncate(OutHead::BYTES);
    // Only the first call has no head to write over.
    let has_room = out.len() == OutHead::BYTES;
    if !has_room {
        out.resize(OutHead::BYTES, 0);
    }
}

/// Where the context a request or a job keeps lies, as its host is told: who asked it or ran it, the count it took
/// among what they send, the kind it is answered with, and where the context lies (ADR-0017, ADR-0018).
struct Lying {
    by: Seated,
    count: u64,
    answer: KindId,
    context: Span,
}

/// As [`write_contexts`], for a call that may ask nothing.
#[inline]
fn contexts(held: &mut Vec<u8>, asked: &mut Asked) -> Vec<Lying> {
    // Most calls ask nothing.
    if !asked.has_asked() {
        return Vec::new();
    }
    write_contexts(held, asked)
}

/// Writes the context of each request and job in `asked` after `held`, with the blob of each reference it holds, as a
/// state taken out is, for its host to pin them itself; and answers with where each lies, in the order asked. Nothing
/// is written after them, as their addresses are taken once they are written and the buffer moves when it grows. Kept
/// out of line, as most calls ask nothing.
#[cold]
#[inline(never)]
fn write_contexts(held: &mut Vec<u8>, asked: &mut Asked) -> Vec<Lying> {
    let mut lying = Vec::new();
    for (by, awaited) in asked.asks_mut() {
        let asking = awaited.asking_mut();
        let at = held.len();
        records::write_carried(held, asking.context.bytes(), asking.context.pins().iter().map(Bytes::id));
        asking.context.transfer_debts();
        lying.push((*by, asking.count, asking.answer, at, held.len() - at));
    }
    // Every address is taken once the buffer is written, as it moves when it grows.
    let base = address(held.as_ptr());
    let asks = lying.into_iter().map(|(by, request, answer, at, len)| {
        let context = Span { at: base + count(at), len: count(len) };
        Lying { by, count: request, answer, context }
    });

    asks.collect()
}

/// As [`write_ran`], for a call that may run no job.
#[inline]
fn jobs(held: &mut Vec<u8>, asked: &Asked) -> Vec<(usize, usize)> {
    // Most calls run no job.
    if asked.jobs().is_empty() {
        return Vec::new();
    }
    write_ran(held, asked)
}

/// Writes the bytes of each job in `asked` after `held`, with the blob of each reference they hold, as [`records::carried`]
/// reads them, for its host to pin them itself; and answers with where each lies in `held`, in the order run. Kept out
/// of line, as most calls run none (ADR-0018).
#[cold]
#[inline(never)]
fn write_ran(held: &mut Vec<u8>, asked: &Asked) -> Vec<(usize, usize)> {
    let mut ran = Vec::new();
    for job in asked.jobs() {
        let at = held.len();
        records::write_carried(held, &job.bytes, job.refers.iter().copied());
        ran.push((at, held.len() - at));
    }

    ran
}

/// As [`write_jobs`], for a call that may run and cancel no job.
#[inline]
fn jobs_out(out: &mut Vec<u8>, asked: &Asked, asks: &[Lying], ran: impl Iterator<Item = Span>) {
    let runs = !asked.jobs().is_empty();
    let cancels = !asked.cancelled().is_empty();
    let runs_or_cancels = runs || cancels;
    if runs_or_cancels {
        write_jobs(out, asked, asks, ran);
    }
}

/// Writes after `out` a [`JobRecord`] for each job the turns of `asked` ran, its bytes where the next of `ran` says and
/// its context where `asks` says it lies, and then a [`CancelRecord`] for each job they cancelled: right after what they
/// asked of the program's lifecycle, where its host finds them. Kept out of line, as most calls run and cancel none
/// (ADR-0018).
#[cold]
#[inline(never)]
fn write_jobs(out: &mut Vec<u8>, asked: &Asked, asks: &[Lying], ran: impl Iterator<Item = Span>) {
    // Each job's context was filed as it ran, so the contexts are in the order of the jobs.
    let mut asks = asks.iter();
    for (job, bytes) in asked.jobs().iter().zip(ran) {
        let kept = asks.find(|lying| lying.by == job.by && lying.count == job.count);
        // A context that does not lie there reads back as none, and its host finds the call garbled.
        let context = kept.map_or(Span { at: 0, len: 0 }, |lying| lying.context);
        let record =
            JobRecord { by: job.by, count: job.count, kind: job.code.kind(), answer: job.answer, job: bytes, context };
        out.extend_from_slice(&record.to_bytes());
    }
    for job in asked.cancelled() {
        out.extend_from_slice(&CancelRecord { job: *job }.to_bytes());
    }
}

/// Whether `what` is the spawn of a child.
const fn is_spawn(what: &What) -> bool {
    matches!(what, What::Spawn { .. } | What::SpawnInstanced { .. })
}

/// Writes a [`SendRecord`] after `out` for each piece of mail in `asked`, from `sends_at`, each that asks a request
/// with its own of `asks`, the answer it waits for and where its context lies, and answers with where each reference
/// in them lies, and whether any piece holds a pin.
fn write_sends(out: &mut Vec<u8>, asked: &Asked, asks: &[Lying], sends_at: usize) -> (Vec<RefRecord>, bool) {
    let mut refs = Vec::new();
    // Most calls send no reference to a blob, and their mail holds no pin.
    let refers = asked.arena().holds_pins();
    // Each request is filed as the mail that asks it is written, so the requests are in the order of that mail, among
    // the jobs run between them; and so is each answer to a held request.
    let mut asks = asks.iter();
    let mut answers = asked.owes().iter().filter_map(Owes::answered).peekable();
    for mailed in asked.mailed() {
        let is_run = mailed.bytes.pieces() > 1;
        if is_run {
            write_run(out, asked, mailed, sends_at, &mut refs);
            continue;
        }
        let bytes = asked.arena().read(mailed.bytes).unwrap_or_default();
        if refers {
            note_refs(asked, mailed.bytes, sends_at, out.len(), &mut refs);
        }
        let request = requesting(mailed, &mut asks, &mut answers);
        let record = SendRecord { by: mailed.by, to: mailed.to, kind: mailed.kind, bytes: span(bytes), request };
        out.extend_from_slice(&record.to_bytes());
    }

    (refs, refers)
}

/// What the piece of mail `mailed` is to a request, as its host is told: its own of `asks`, the next that its sender
/// asked of that count, when it asks one, and the next of `answers`, the debts the turns answered, when it answers that
/// one: or the answer the handler returned to the request the turn handles, as an answer that is no debt's is.
fn requesting(
    mailed: &crate::Mailed,
    asks: &mut slice::Iter<'_, Lying>,
    answers: &mut Peekable<impl Iterator<Item = Owed>>,
) -> Requesting {
    match mailed.tie.read() {
        Tied::Asks(request) => {
            let asking = asks.find(|lying| lying.by == mailed.by && lying.count == request);
            let due = mailed.due;
            asking.map_or(Requesting::Not, |lying| Requesting::Asks {
                answer: lying.answer,
                context: lying.context,
                due,
            })
        }
        Tied::Answers(request) => {
            let is_held = answers.next_if(|owed| owed.asker == mailed.to && owed.request == request).is_some();
            if is_held {
                Requesting::Answers { request }
            } else {
                Requesting::Replies
            }
        }
        Tied::Tell | Tied::Unanswered(_) => Requesting::Not,
    }
}

/// Writes a record for each piece of `mailed`, a run of mail in `asked`, after `out`, whose records begin at
/// `sends_at`: each is a send its host checks and hands over. Kept out of line, as a turn seldom sends a run, which is
/// of mail that asks nothing.
#[cold]
#[inline(never)]
fn write_run(out: &mut Vec<u8>, asked: &Asked, mailed: &crate::Mailed, sends_at: usize, refs: &mut Vec<RefRecord>) {
    for piece in mailed.bytes.each_piece() {
        let bytes = asked.arena().read(piece).unwrap_or_default();
        note_refs(asked, piece, sends_at, out.len(), refs);
        let request = Requesting::Not;
        let record = SendRecord { by: mailed.by, to: mailed.to, kind: mailed.kind, bytes: span(bytes), request };
        out.extend_from_slice(&record.to_bytes());
    }
}

/// Notes in `refs` where each reference in the piece of mail `piece` lies, which the send whose record is written at
/// `written`, of those written from `sends_at` in the out buffer, sends.
fn note_refs(asked: &Asked, piece: crate::Payload, sends_at: usize, written: usize, refs: &mut Vec<RefRecord>) {
    let pinned = asked.arena().pinned(piece);
    if pinned.is_nothing() {
        return;
    }
    let send = count((written - sends_at) / SendRecord::BYTES);
    pinned.each(|at, _| refs.push(RefRecord { send, at }));
}

/// Writes after `out` a [`PinRecord`] for each blob whose pins the guest's references to it have changed since this
/// was last done, with what the changes came to, and answers with how many: taken through `changes`, emptied and
/// kept for its room.
fn write_pins(out: &mut Vec<u8>, changes: &mut Vec<pins::Change>) -> u32 {
    pins::take_own(changes);
    if changes.is_empty() {
        return 0;
    }
    let mut summed: BTreeMap<(u32, u64), i64> = BTreeMap::new();
    for (blob, by) in changes.drain(..) {
        *summed.entry((blob.engine(), blob.bits())).or_default() += by;
    }
    let mut written = 0;
    for ((engine, bits), by) in summed {
        let is_changed = by != 0;
        if is_changed {
            out.extend_from_slice(&PinRecord { blob: BlobId::new(engine, bits), by }.to_bytes());
            written += 1;
        }
    }

    written
}

/// Writes the [`PinRecord`]s of what the call that just returned changed, for a call that writes no other records:
/// answers where they lie, as [`out`] does.
#[must_use]
pub fn pins_out() -> u64 {
    GUEST.with_borrow_mut(|guest| {
        let Guest { pinned, changes, .. } = &mut *guest;
        pinned.clear();
        write_pins(pinned, changes);

        (u64::from(address(guest.pinned.as_ptr())) << 32) | guest.pinned.len() as u64
    })
}

/// Writes after `out` a [`WatchRecord`] for each actor the turns of `asked` watched, where its host finds them.
fn write_watches(out: &mut Vec<u8>, asked: &Asked) {
    let watches = asked.effects().iter().filter_map(|effect| match effect.what() {
        What::Watch { of, .. } => Some(WatchRecord { by: effect.seated(), of: of.seated() }),
        _ => None,
    });
    for watch in watches {
        out.extend_from_slice(&watch.to_bytes());
    }
}

/// Writes after `out` a [`ClaimRecord`] for each claim the turns of `asked` made, right after the last watch, where
/// its host finds them (ADR-0015); then the requests they held (ADR-0017); then what they asked of the program's
/// lifecycle (ADR-0020).
fn write_claims(out: &mut Vec<u8>, asked: &Asked) {
    for claim in asked.claims() {
        out.extend_from_slice(&ClaimRecord(*claim).to_bytes());
    }
    let has_owes = !asked.owes().is_empty();
    if has_owes {
        write_holds(out, asked);
    }
    for effect in asked.effects() {
        let staging = match effect.what() {
            What::Subscribe(kind) => Staging::Subscribe(*kind),
            What::Unsubscribe(kind) => Staging::Unsubscribe(*kind),
            What::Quit => Staging::Quit,
            What::Unsent { bytes, most } => Staging::Unsent { bytes: saturated(*bytes), most: saturated(*most) },
            What::Terminate { child } => Staging::Terminate(*child),
            _ => continue,
        };
        out.extend_from_slice(&StageRecord { by: effect.seated(), asked: staging }.to_bytes());
    }
}

/// `figure` in the four bytes a guest's stage record says it in: `u32::MAX` for one past them (ADR-0053).
fn saturated(figure: u64) -> u32 {
    u32::try_from(figure).unwrap_or(u32::MAX)
}

/// Writes after `out` a [`HoldRecord`] for each request the turns of `asked` held. Kept out of line, as most turns hold
/// none.
#[cold]
#[inline(never)]
fn write_holds(out: &mut Vec<u8>, asked: &Asked) {
    for answer in asked.owes().iter().filter_map(Owes::held) {
        out.extend_from_slice(&HoldRecord { answer }.to_bytes());
    }
}

/// Writes after `out` a [`HolderRecord`] for each debt whose holders the guest's held requests have changed since this
/// was last done, with what the changes came to, and answers with how many: taken through `changes`, emptied and kept
/// for its room (ADR-0017).
fn write_holders(out: &mut Vec<u8>, changes: &mut Vec<holders::Change>) -> u32 {
    holders::take(changes);
    // Most calls make, write and drop no held request.
    if changes.is_empty() {
        return 0;
    }
    write_summed(out, changes)
}

/// Writes after `out` a [`HolderRecord`] for each debt `changes` change, with what they came to, emptying them, and
/// answers with how many. Kept out of line, as most calls change no debt's holders.
#[cold]
#[inline(never)]
fn write_summed(out: &mut Vec<u8>, changes: &mut Vec<holders::Change>) -> u32 {
    let mut summed: Vec<holders::Change> = Vec::new();
    for (owed, by) in changes.drain(..) {
        match summed.iter_mut().find(|(seen, _)| *seen == owed) {
            Some((_, total)) => *total += by,
            None => summed.push((owed, by)),
        }
    }
    let mut written = 0;
    for (owed, by) in summed {
        let is_changed = by != 0;
        if is_changed {
            out.extend_from_slice(&HolderRecord { owed, by }.to_bytes());
            written += 1;
        }
    }

    written
}

/// Writes the [`HolderRecord`]s of what the call that just returned changed, for a call that writes no other records:
/// answers where they lie, as [`out`] does.
#[must_use]
pub fn holders_out() -> u64 {
    GUEST.with_borrow_mut(|guest| {
        let Guest { let_go, holder_changes, .. } = &mut *guest;
        let_go.clear();
        write_holders(let_go, holder_changes);

        (u64::from(address(guest.let_go.as_ptr())) << 32) | guest.let_go.len() as u64
    })
}

/// Runs the closing turn of the actor `handle` names, which runs as the number `why` says (ADR-0009): the actor ends
/// with it, and its state and the references it holds are dropped. Answers where what the turn asked for lies, as
/// [`out`] does: nothing, `0`, when it holds no such actor, or `why` names no reason.
#[must_use]
pub fn end_at(types: &[Type], calls: &'static Calls, handle: u32, why: u32) -> u64 {
    GUEST.with_borrow_mut(|guest| {
        let Some(why) = records::why_of(why) else {
            return 0;
        };
        let Some(slot) = guest.actors.get_mut(handle as usize) else {
            return 0;
        };
        let Slot::Live { runs, me, standing } = mem::replace(slot, Slot::Empty) else {
            return 0;
        };
        guest.free.push(handle);
        // What the last call asked for has been read by now, so its buffers are emptied for this one.
        guest.open(calls, &[]);
        room_for_head(&mut guest.out);
        let host = Host::new(calls);
        let Guest { asked, instances, out, unread, spares, .. } = &mut *guest;
        let Standing { path, above } = &standing;
        let ended = runs.end(Closing::new(me, path, above, &host, asked, instances, Keeps::Claimed(spares), 0, why));
        write_ends(out, asked, (0, unread), &mut Counted::default());
        let last = match ended {
            Ok(()) => Last::Ran,
            Err(fault) => Last::Failed(fault),
        };
        guest.write_records(types, 1, 0, &last);

        guest.out_at()
    })
}

/// Drops the actor `handle` names, with no closing turn, as the engine drops a child of a turn that failed: its state,
/// and the references it holds with it, which [`pins_out`] then tells its host of. Nothing when it holds no such actor.
pub fn drop_at(handle: u32) {
    GUEST.with_borrow_mut(|guest| {
        let Some(slot) = guest.actors.get_mut(handle as usize) else {
            return;
        };
        let was_live = matches!(mem::replace(slot, Slot::Empty), Slot::Live { .. });
        if was_live {
            guest.free.push(handle);
        }
    });
}

/// What the actor `handle` names answers, asked in a call of its own whether to move onto its kind's head: before each
/// batch of its turns while it is behind the head, and once when it has no mail as the head moves. One for
/// [`Upgrade::Now`], nought for [`Upgrade::Later`], and `u32::MAX` when it holds no such actor (ADR-0054).
#[must_use]
pub fn upgrade_at(handle: u32) -> u32 {
    GUEST.with_borrow(|guest| {
        let Some(Slot::Live { runs, .. }) = guest.actors.get(handle as usize) else {
            return NO_HANDLE;
        };

        match runs.upgrade() {
            Upgrade::Now => 1,
            Upgrade::Later => 0,
        }
    })
}

/// Builds an actor of the `of`th type in `types`, as `me` and `seat` name it, from the state another version of its
/// code left, handed in in the first `len` bytes of the inbox: the length of that version's state schema, the schema,
/// and then where the actor stood and its state, as that version took them out. Its `take_over` runs on the state's
/// portable form, read by field name (ADR-0054). Writes a [`TakenOver`] saying whether it was taken and under which
/// handle, or why not, and answers where it lies, as [`out`] does.
#[must_use]
pub fn take_over_at(types: &[Type], of: u32, me: u64, seat: u64, len: u32) -> u64 {
    GUEST.with_borrow_mut(|guest| {
        let me = Seated { id: ActorId::new(me), seat: SeatNumber::new(seat) };
        let inbox = mem::take(&mut guest.inbox);
        let len = (len as usize).min(inbox.len());
        let read_limit = guest.read_limit;
        let built =
            types.get(of as usize).ok_or_else(|| String::from("the new code makes no such type")).and_then(|made| {
                let (schema, carried) = handed_over(&inbox[..len])?;
                (made.take_over)(carried, &schema, read_limit)
            });
        guest.inbox = inbox;
        let taken = match built {
            Ok((runs, standing)) => TakenOver::Taken { handle: guest.seat(runs, me, standing) },
            Err(reason) => TakenOver::Refused { reason },
        };
        guest.held.clear();
        let written = to_bytes(&taken).unwrap_or_default();
        guest.held.extend_from_slice(&written);

        (u64::from(address(guest.held.as_ptr())) << 32) | guest.held.len() as u64
    })
}

/// Reads again what the actor `handle` names holds, as its code reads it, once its host has taken its state over or in
/// as its group moves: its state, and the context of each ask it still waits on, handed in in the first `len` bytes of
/// the inbox as a list of [`Waited`], each protocol reference proven by asking its host, held by the actor (ADR-0054).
/// Writes a [`Reread`], the ticket of each handle they hold or why they did not read, and answers where it lies, as
/// [`out`] does.
#[must_use]
pub fn reread_at(calls: &'static Calls, handle: u32, len: u32) -> u64 {
    GUEST.with_borrow_mut(|guest| {
        let host = Host::new(calls);
        let len = (len as usize).min(guest.inbox.len());
        let asks = from_bytes::<Vec<Waited>>(&guest.inbox[..len], &mut Budget::new(guest.read_limit));
        let read = match (asks, guest.actors.get(handle as usize)) {
            (Ok(asks), Some(Slot::Live { runs, me, .. })) => runs.reread(*me, &asks, &host, guest.read_limit),
            (Err(error), _) => Err(error.to_string()),
            (Ok(_), _) => Err(String::from("the new code holds no such actor")),
        };
        let reread = match read {
            Ok(tickets) => Reread::Held { tickets },
            Err(reason) => Reread::Refused { reason },
        };
        guest.held.clear();
        let written = to_bytes(&reread).unwrap_or_default();
        guest.held.extend_from_slice(&written);

        (u64::from(address(guest.held.as_ptr())) << 32) | guest.held.len() as u64
    })
}

/// The state schema and the state its host handed over, as [`take_over_at`] reads them: why they do not read,
/// otherwise.
fn handed_over(handed: &[u8]) -> Result<(SchemaNodes, &[u8]), String> {
    let unread = |error: DecodeError| error.to_string();
    let (len, rest) = handed.split_at_checked(4).ok_or(DecodeError::UnexpectedEnd).map_err(unread)?;
    let len = len.try_into().map_or(0, u32::from_le_bytes) as usize;
    let (schema, carried) = rest.split_at_checked(len).ok_or(DecodeError::UnexpectedEnd).map_err(unread)?;
    let schema = from_bytes::<SchemaNodes>(schema, &mut Budget::new(SCHEMA_BYTES)).map_err(unread)?;

    Ok((schema, carried))
}

/// Sets the most bytes a read of one piece of mail, config, or state allocates in the guest to `bytes`, as its host's
/// reads do: the host sets it once, as it loads the instance, before any other call.
pub fn read_limit_at(bytes: u32) {
    GUEST.with_borrow_mut(|guest| guest.read_limit = bytes as usize);
}

/// Puts `bytes` as a blob in a call out to its host through `put`, the call out [`Calls::put`] wraps: answers with
/// its id.
///
/// # Errors
///
/// Why the host refused it.
pub fn put_with(put: extern "C" fn(u32, u32, u32) -> u64, bytes: &[u8]) -> Result<BlobId, Refused> {
    let mut id = [0u8; 12];
    let answer = put(address(bytes.as_ptr()), count(bytes.len()), address(id.as_mut_ptr()));
    records::refused(answer, |_| None)?;

    records::blob_at(&id).ok_or(Refused::NotMade)
}

/// Puts `text` as a blob of text in a call out to its host through `put_utf8`, the call out [`Calls::put`] wraps for
/// text: answers with its id. The host checks it is UTF-8 once, as it copies it out of a guest it does not trust, and
/// keeps it as text, which no read checks again (ADR-0062).
///
/// # Errors
///
/// Why the host refused it.
pub fn put_utf8_with(put_utf8: extern "C" fn(u32, u32, u32) -> u64, text: &str) -> Result<BlobId, Refused> {
    put_with(put_utf8, text.as_bytes())
}

/// How far a call's turns' ends have been counted in what they asked for, so each turn counts only what it added.
#[derive(Default)]
struct Counted {
    mailed: usize,
    effects: usize,
    owes: usize,
    ends: TurnEnds,
    /// Whether the turn counted last asked to close its actor.
    closes: bool,
}

/// Writes where the turn just run, the call's `turn`th, ends in `asked`'s buffers, after the ends of the turns before
/// it, which `counted` says, counting what it added: a send for each piece of mail, as a run's pieces are each a send.
/// A turn whose mail did not read is added to `unread`, for its host to answer or drop it (ADR-0017).
fn write_ends(out: &mut Vec<u8>, asked: &Asked, (turn, unread): (u32, &mut Vec<UnreadRecord>), counted: &mut Counted) {
    let Counted { mailed, effects, owes, ends, closes } = counted;
    for added in &asked.mailed()[*mailed..] {
        ends.sends += added.bytes.pieces();
    }
    for effect in &asked.effects()[*effects..] {
        match effect.what() {
            What::Spawn { .. } | What::SpawnInstanced { .. } => ends.spawns += 1,
            What::Watch { .. } => ends.watches += 1,
            What::Close => *closes = true,
            What::Subscribe(_) | What::Unsubscribe(_) | What::Quit | What::Unsent { .. } | What::Terminate { .. } => {
                ends.stages += 1
            }
            What::Unread(reason) => unread.push(UnreadRecord { turn, reason: *reason }),
            _ => {}
        }
    }
    // A turn holds the one request it handles, or none.
    // A turn holds the one request it handles, or none.
    let owed = &asked.owes()[*owes..];
    if !owed.is_empty() {
        ends.holds += held(owed);
    }
    *mailed = asked.mailed().len();
    *effects = asked.effects().len();
    *owes = asked.owes().len();
    ends.lines = count(asked.lines().len());
    ends.stood = count(asked.stood_count());
    ends.claims = count(asked.claims().len());
    ends.jobs = count(asked.jobs().len());
    ends.cancels = count(asked.cancelled().len());
    out.extend_from_slice(&ends.to_bytes());
}

/// How many requests `owed`, what turns did to their actor's debts, held. Kept out of line, as most turns do nothing
/// to them.
#[cold]
#[inline(never)]
fn held(owed: &[Owes]) -> u32 {
    count(owed.iter().filter_map(Owes::held).count())
}

/// Where `bytes` lie in the guest's memory.
fn span(bytes: &[u8]) -> Span {
    Span { at: address(bytes.as_ptr()), len: count(bytes.len()) }
}

/// A count of a guest's, which its 32-bit memory holds.
fn count(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// Decodes the status code returned by `aethereal_holds_protocol` into `Result<(), Unreached>`.
const fn decode_unreached(code: u32) -> Result<(), crate::Unreached> {
    match code {
        0 => Ok(()),
        2 => Err(crate::Unreached::Incompatible),
        _ => Err(crate::Unreached::Missing),
    }
}

/// The number `bytes` hold, in ADR-0002's order: nothing when they are not eight.
fn u64_of(bytes: &[u8]) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.try_into().ok()?))
}

/// An address in the guest's memory, which is 32-bit.
fn address(pointer: *const u8) -> u32 {
    u32::try_from(pointer as usize).unwrap_or(u32::MAX)
}

/// The seat a host gave, `given` as its call out answers: its number, with the top bit set when it is in another part
/// than the actor whose call it is, which is kept.
#[must_use]
pub fn given_seat(given: u64) -> SeatNumber {
    let seat = SeatNumber::new(given & !ELSEWHERE_BIT);
    let is_elsewhere = given & ELSEWHERE_BIT != 0;
    if is_elsewhere {
        ELSEWHERE.with_borrow_mut(|elsewhere| elsewhere.push(seat));
    }

    seat
}

/// What a guest's turns reach other code through: its host, which begins a child of a native type or of another
/// blob's in a call out, and holds it (ADR-0015).
struct Calling {
    calls: &'static Calls,
    types: &'static [Type],
    read_limit: usize,
}

impl Guests for Calling {
    /// Refused: a guest takes in no code.
    fn compile(&self, _: &[u8]) -> Result<CompiledCode, Unfit> {
        Err(Unfit::NoRuntime)
    }

    /// Refused: a guest takes in no code.
    fn load(&self, _: BlobId, _: &[u8]) -> Result<(), Unfit> {
        Err(Unfit::NoRuntime)
    }

    fn unload(&self, _: BlobId) {}

    /// The type the guest holds `declared` declares, of the blob `code`: its host checks that the blob makes it as
    /// the guest holds it when it is asked to begin a child of it, and refuses the child otherwise.
    fn made(&self, code: BlobId, declared: &'static Declared) -> Option<Arc<BlobType>> {
        Some(Arc::new(BlobType { blob: code, declared: DeclaredRef::from_static(declared) }))
    }

    /// Reads the [`section::Made`] declaration for `kind` in code blob `code` from the host (or the per-instance
    /// immutable `(BlobId, KindName)` cache) so dynamic `spawn_named*` can validate placement, keying, protocol
    /// conformance, config schema, and dependencies (ADR-0015, ADR-0059).
    fn named(&self, code: BlobId, kind: &KindName) -> Option<Arc<BlobType>> {
        let cached = NAMED_CACHE.with_borrow_mut(|cache| {
            let pos = cache.iter().position(|entry| entry.blob == code && &entry.kind == kind)?;
            if pos > 0 {
                cache[..=pos].rotate_right(1);
            }

            Some(Arc::clone(&cache[0].made))
        });
        if cached.is_some() {
            return cached;
        }

        let kind_bytes = to_bytes(kind).ok()?;
        let len =
            (self.calls.named_len)(code.engine(), code.bits(), address(kind_bytes.as_ptr()), count(kind_bytes.len()))
                as usize;
        if len == 0 {
            return None;
        }

        let mut bytes = alloc::vec![0u8; len];
        (self.calls.reply_read)(address(bytes.as_mut_ptr()));

        let read_limit = self.read_limit.max(len.saturating_mul(8)).max(1 << 16);
        let mut budget = Budget::new(read_limit);
        let made = from_bytes::<section::Made>(&bytes, &mut budget).ok()?;
        let declared = made.to_declared();
        let section_of = section::of(&declared);
        let blob_type = Arc::new(BlobType { blob: code, declared });

        NAMED_CACHE.with_borrow_mut(|cache| {
            if cache.len() >= NAMED_CACHE_CAPACITY {
                cache.pop();
            }
            cache.insert(0, CachedNamed { blob: code, kind: kind.clone(), made: Arc::clone(&blob_type), section_of });
        });

        Some(blob_type)
    }

    fn begin(
        &self,
        _: &Bytes,
        made: &Arc<BlobType>,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        let from = Other::Blob { engine: made.blob.engine(), bits: made.blob.bits() };

        match self.spawn(from, made.declared.clone(), config, &birth)? {
            Spawned::Foreign(runs) => Ok(runs),
            Spawned::Local => self.begin_local(&made.declared, config, birth),
        }
    }

    fn begin_locked(
        &self,
        _: &Bytes,
        made: &Arc<BlobType>,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        let from = Other::Locked { engine: made.blob.engine(), bits: made.blob.bits() };

        match self.spawn(from, made.declared.clone(), config, &birth)? {
            Spawned::Foreign(runs) => Ok(runs),
            Spawned::Local => Err(Refused::Waiting),
        }
    }

    fn begin_linked(
        &self,
        declared: &'static Declared,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        match self.spawn(Other::Linked, DeclaredRef::from_static(declared), config, &birth)? {
            Spawned::Foreign(runs) => Ok(runs),
            Spawned::Local => Err(Refused::Waiting),
        }
    }
}

impl Calling {
    /// Asks the host to begin `birth`'s child, of the type `declared` of the code `from`, from `config`: answers with
    /// what the guest holds of it, which it keeps nothing of, once it began.
    fn spawn(&self, from: Other, declared: DeclaredRef, config: &[u8], birth: &Birth<'_>) -> Result<Spawned, Refused> {
        let by = match birth.above {
            Above::Actor(by, _) | Above::Elsewhere(by) => by,
            Above::Chassis => return Err(Refused::NotMade),
        };
        let declared_bytes = cached_section_of(from, declared.name()).unwrap_or_else(|| section::of(&declared));
        let spawning = Spawning {
            turn: TURN.get(),
            by: by.id.bits(),
            by_seat: by.seat.number(),
            me: birth.me.id.bits(),
            me_seat: birth.me.seat.number(),
            path: birth.path.clone(),
            from,
            kind: declared.name().clone(),
            declared: declared_bytes,
            config: config.to_vec(),
            refs: birth.refers.iter().map(|(at, _)| *at).collect(),
            carried: birth.carried.to_vec(),
        };
        let bytes = to_bytes(&spawning).map_err(|_| Refused::NotMade)?;
        let answer = (self.calls.spawn)(address(bytes.as_ptr()), count(bytes.len()));
        if answer == records::BEGIN_LOCAL {
            return Ok(Spawned::Local);
        }
        records::refused(answer, |len| {
            let mut fault = alloc::vec![0; len];
            (self.calls.refusal)(address(fault.as_mut_ptr()));

            records::fault_at(&fault)
        })?;

        Ok(Spawned::Foreign(Box::new(Begun { declared })))
    }
}

/// Returns cached `section::of` bytes for a blob-backed target kind when already populated by [`Calling::named`].
fn cached_section_of(from: Other, kind: &KindName) -> Option<Vec<u8>> {
    let blob = match from {
        Other::Linked => return None,
        Other::Blob { engine, bits } | Other::Locked { engine, bits } => BlobId::new(engine, bits),
    };

    NAMED_CACHE.with_borrow(|cache| {
        cache.iter().find(|entry| entry.blob == blob && &entry.kind == kind).map(|entry| entry.section_of.clone())
    })
}

/// A child of other code that the guest's host began, as the guest's turn holds it: the guest keeps nothing of it,
/// and its host hands it to the engine (ADR-0015).
/// Outcome of asking the host to begin a child via `aethereal_spawn`.
enum Spawned {
    Foreign(Box<dyn Runs>),
    Local,
}

impl Calling {
    /// Begins a child of a type made by this same guest module in-process when `aethereal_spawn` returned
    /// [`records::BEGIN_LOCAL`] because the target blob is this guest's own module (ADR-0015, ADR-0059).
    fn begin_local(&self, declared: &DeclaredRef, config: &[u8], birth: Birth<'_>) -> Result<Box<dyn Runs>, Refused> {
        let Some(local) = self.types.iter().find(|made| made.declared.id() == declared.id()) else {
            return Err(Refused::Waiting);
        };
        if !birth.carried.is_empty() {
            return Err(Refused::Waiting);
        }
        let standing = Standing { path: birth.path.clone(), above: birth.above.clone() };
        let mut spares = Spares::new();
        let lodged = (local.begin)(
            config,
            birth.me,
            &standing,
            &Host::new(self.calls),
            birth.asked,
            birth.instances,
            &mut spares,
        )
        .map_err(Refused::Began)?;

        Ok(Box::new(LocalBegun { declared: DeclaredRef::from_static(local.declared), lodged }))
    }
}

/// A child of this same guest module begun dynamically through `spawn_named*`, wrapped so `Guest::keep` seats it
/// directly inside this instance (ADR-0015, ADR-0059).
struct LocalBegun {
    declared: DeclaredRef,
    lodged: Box<dyn Lodged>,
}

impl Runs for LocalBegun {
    fn declared(&self) -> DeclaredRef {
        self.declared.clone()
    }

    fn prepares(&self) -> bool {
        false
    }

    fn prepare(&mut self, _: Preparing<'_>) {}

    fn turn(&mut self, _: Item<'_>, _: Turning<'_>) -> Result<(), Fault> {
        Ok(())
    }

    fn end(self: Box<Self>, _: Closing<'_>) -> Result<(), Fault> {
        Ok(())
    }
}

struct Begun {
    declared: DeclaredRef,
}

impl Runs for Begun {
    fn declared(&self) -> DeclaredRef {
        self.declared.clone()
    }

    /// Never: the guest never runs it.
    fn prepares(&self) -> bool {
        false
    }

    fn prepare(&mut self, _: Preparing<'_>) {}

    /// Nothing: the guest never runs it, as it keeps nothing of it.
    fn turn(&mut self, _: Item<'_>, _: Turning<'_>) -> Result<(), Fault> {
        Ok(())
    }

    fn end(self: Box<Self>, _: Closing<'_>) -> Result<(), Fault> {
        Ok(())
    }
}

/// What a guest's turn reads of the engine, asked of its host in calls out. It holds the declaration of no other
/// actor's type, so it checks no send, and leaves that to its host (ADR-0015).
pub struct Host {
    calls: &'static Calls,
    /// The blobs the call has read, each copied once into the guest's memory and kept for as long as the call.
    read: OnceCell<Box<Read>>,
}

/// A blob a call has read: what it holds, copied from its host, and the next blob read.
struct Read {
    blob: BlobId,
    stored: Stored,
    next: OnceCell<Box<Self>>,
}

impl Host {
    /// What a call's turns read of the engine, asked of its host through `calls`.
    const fn new(calls: &'static Calls) -> Self {
        Self { calls, read: OnceCell::new() }
    }

    /// What the blob `blob` holds, copied from its host the first time the call reads it: nothing when the host
    /// refuses, as the instance holds no pin on it and none was offered to the call. The copy is checked once, as it
    /// is copied in, and kept as text when it is UTF-8, so the call's reads of it as text check nothing again: no safe
    /// code takes bytes as text unchecked, and a copy does not say what it was put as (ADR-0062).
    /// Checks whether a live actor matching `key` stands at `path` (or logical binding when `replaceable` is true) and
    /// keeps every reliance in `relying`, without leaking an actor reference or restricting roots to this guest's own
    /// `depends` (ADR-0022, ADR-0059).
    fn check_holds_protocol(
        &self,
        path: &ActorPath,
        key: KindKey,
        relying: &[Relying],
        replaceable: bool,
    ) -> Result<(), crate::Unreached> {
        let Ok(path_bytes) = to_bytes(path) else {
            return Err(crate::Unreached::Missing);
        };
        let key_bits = u64::from_le_bytes(key.plain_bytes());
        let rep = u32::from(replaceable);
        if relying.is_empty() {
            let code =
                (self.calls.holds_protocol)(address(path_bytes.as_ptr()), count(path_bytes.len()), key_bits, 0, 0, rep);
            return decode_unreached(code);
        }

        for chunk in relying.chunks(64) {
            let mut written = [MaybeUninit::uninit(); Relying::ROOM];
            let len = Relying::write_all(chunk, &mut written);
            let code = (self.calls.holds_protocol)(
                address(path_bytes.as_ptr()),
                count(path_bytes.len()),
                key_bits,
                address(written.as_ptr().cast()),
                count(len),
                rep,
            );
            decode_unreached(code)?;
        }

        Ok(())
    }

    fn stored(&self, blob: BlobId) -> Option<&Stored> {
        let mut at = &self.read;
        while let Some(read) = at.get() {
            if read.blob == blob {
                return Some(&read.stored);
            }
            at = &read.next;
        }
        let len = (self.calls.blob_len)(blob.engine(), blob.bits());
        let is_refused = len == u64::MAX;
        if is_refused {
            return None;
        }
        let mut bytes = alloc::vec![0; usize::try_from(len).ok()?];
        (self.calls.blob_read)(blob.engine(), blob.bits(), address(bytes.as_mut_ptr()));
        let stored = Stored::checked(bytes);
        let read = at.get_or_init(|| Box::new(Read { blob, stored, next: OnceCell::new() }));

        Some(&read.stored)
    }
}

impl Table for Host {
    /// The actor `path` names, asked of the host, which writes its id and seat into the guest's memory.
    fn resolve(&self, path: &ActorPath) -> Option<Seated> {
        let path = to_bytes(path).ok()?;
        let mut seated = [0u8; 16];
        let at = address(seated.as_mut_ptr());
        let is_live = (self.calls.resolve)(address(path.as_ptr()), count(path.len()), at) == 1;
        if !is_live {
            return None;
        }
        let (id, seat) = seated.split_at(8);

        Some(Seated { id: ActorId::new(u64_of(id)?), seat: SeatNumber::new(u64_of(seat)?) })
    }

    /// The place `path` names, asked of the host, which holds every actor's type and alone computes an id.
    fn reach(&self, path: &ActorPath, key: KindKey) -> Seated {
        let nowhere = Seated { id: ActorId::new(0), seat: SeatNumber::NOWHERE };
        let Ok(path) = to_bytes(path) else {
            return nowhere;
        };
        let mut seated = [0u8; 16];
        (self.calls.reach)(
            address(path.as_ptr()),
            count(path.len()),
            u64::from_le_bytes(key.plain_bytes()),
            address(seated.as_mut_ptr()),
        );
        let (id, seat) = seated.split_at(8);
        let (Some(id), Some(seat)) = (u64_of(id), u64_of(seat)) else {
            return nowhere;
        };

        Seated { id: ActorId::new(id), seat: SeatNumber::new(seat) }
    }

    /// The child, asked of the host in one call out, which holds every actor's type and alone computes an id.
    fn reach_child(&self, parent: ActorId, segment: &PathSegment, key: KindKey) -> Option<Seated> {
        let naming = to_bytes(&Naming::of(segment)).ok()?;
        let mut seated = [0u8; 16];
        let at = address(seated.as_mut_ptr());
        let key = u64::from_le_bytes(key.plain_bytes());
        let is_live =
            (self.calls.reach_child)(parent.bits(), address(naming.as_ptr()), count(naming.len()), key, at) == 1;
        if !is_live {
            return None;
        }
        let (id, seat) = seated.split_at(8);

        Some(Seated { id: ActorId::new(u64_of(id)?), seat: SeatNumber::new(u64_of(seat)?) })
    }

    /// The concrete actor bound to logical slot `path`, asked of the host (ADR-0076).
    fn resolve_binding(&self, path: &ActorPath) -> Option<Seated> {
        let path = to_bytes(path).ok()?;
        let mut seated = [0u8; 16];
        let at = address(seated.as_mut_ptr());
        let is_live = (self.calls.resolve_binding)(address(path.as_ptr()), count(path.len()), at) == 1;
        if !is_live {
            return None;
        }
        let (id, seat) = seated.split_at(8);

        Some(Seated { id: ActorId::new(u64_of(id)?), seat: SeatNumber::new(u64_of(seat)?) })
    }

    /// The concrete actor bound to logical slot `path` of key `key`, asked of the host (ADR-0076).
    fn reach_binding(&self, path: &ActorPath, key: KindKey) -> Seated {
        let nowhere = Seated { id: ActorId::new(0), seat: SeatNumber::NOWHERE };
        let Ok(path) = to_bytes(path) else {
            return nowhere;
        };
        let mut seated = [0u8; 16];
        (self.calls.reach_binding)(
            address(path.as_ptr()),
            count(path.len()),
            u64::from_le_bytes(key.plain_bytes()),
            address(seated.as_mut_ptr()),
        );
        let (id, seat) = seated.split_at(8);
        let (Some(id), Some(seat)) = (u64_of(id), u64_of(seat)) else {
            return nowhere;
        };

        Seated { id: ActorId::new(id), seat: SeatNumber::new(seat) }
    }

    /// The concrete actor bound to logical child `segment` beneath `parent` of key `key`, asked of the host (ADR-0076).
    fn reach_child_binding(&self, parent: ActorId, segment: &PathSegment, key: KindKey) -> Option<Seated> {
        let naming = to_bytes(&Naming::of(segment)).ok()?;
        let mut seated = [0u8; 16];
        let at = address(seated.as_mut_ptr());
        let key = u64::from_le_bytes(key.plain_bytes());
        let is_live =
            (self.calls.reach_child_binding)(parent.bits(), address(naming.as_ptr()), count(naming.len()), key, at)
                == 1;
        if !is_live {
            return None;
        }
        let (id, seat) = seated.split_at(8);

        Some(Seated { id: ActorId::new(u64_of(id)?), seat: SeatNumber::new(u64_of(seat)?) })
    }

    /// The concrete target id bound to logical slot `slot`, asked of the host (ADR-0076).
    fn child_binding(&self, slot: ActorId) -> Option<ActorId> {
        let target = (self.calls.child_binding)(slot.bits());

        (target != u64::MAX).then_some(ActorId::new(target))
    }

    /// The next monotonic generation number for a replaceable child at logical slot `slot`, asked of the host (ADR-0076).
    fn next_generation(&self, slot: ActorId) -> u64 {
        (self.calls.next_generation)(slot.bits())
    }

    /// The direct live parent of `id`, asked of the host (ADR-0075).
    fn parent_of(&self, id: ActorId) -> Option<ActorId> {
        let parent = (self.calls.parent_of)(id.bits());

        (parent != u64::MAX).then_some(ActorId::new(parent))
    }

    fn holds_protocol(&self, path: &ActorPath, key: KindKey, relying: &[Relying]) -> Result<(), crate::Unreached> {
        self.check_holds_protocol(path, key, relying, false)
    }

    fn holds_protocol_binding(
        &self,
        path: &ActorPath,
        key: KindKey,
        relying: &[Relying],
    ) -> Result<(), crate::Unreached> {
        self.check_holds_protocol(path, key, relying, true)
    }

    /// The child's id, asked of the host, which alone computes one.
    fn child(&self, parent: ActorId, segment: &PathSegment) -> ActorId {
        let naming = to_bytes(&Naming::of(segment)).unwrap_or_default();

        ActorId::new((self.calls.child)(parent.bits(), address(naming.as_ptr()), count(naming.len())))
    }

    fn is_live(&self, id: ActorId) -> bool {
        (self.calls.is_live)(id.bits()) == 1
    }

    /// Whether the type of the actor `id` stands for lists every one of `kinds`, asked of the host, which holds it.
    fn lists(&self, id: ActorId, kinds: &[KindId]) -> bool {
        let Ok(kinds) = to_bytes(&kinds.to_vec()) else {
            return false;
        };

        (self.calls.lists)(id.bits(), address(kinds.as_ptr()), count(kinds.len())) == 1
    }

    /// Whether the type of the actor `id` stands for keeps every reliance in `relying`, asked of the host in
    /// stack-buffered chunks of up to 64 reliances without recording a holder reliance (ADR-0022, ADR-0054).
    fn keeps(&self, id: ActorId, relying: &[Relying]) -> bool {
        if relying.is_empty() {
            return self.is_live(id);
        }
        for chunk in relying.chunks(64) {
            let mut written = [MaybeUninit::uninit(); Relying::ROOM];
            let len = Relying::write_all(chunk, &mut written);
            if (self.calls.keeps)(id.bits(), address(written.as_ptr().cast()), count(len)) != 1 {
                return false;
            }
        }

        true
    }

    /// Asks the host whether the type of the actor `id` stands for keeps every kind `proving` reads, or it has ended,
    /// and to rely on it for the protocol when it keeps them, held by `by`, as the call's turn running, in one call: the
    /// host holds every other actor's type and what each actor of the guest's holds of its proofs, so it asks for each
    /// reliance itself, and nothing is added to the turn's effects here (ADR-0054). A protocol lists at most 64 kinds,
    /// so they are written on the stack.
    fn proves(&self, by: Seated, id: ActorId, proving: &Proving) -> Proof {
        let mut written = [MaybeUninit::uninit(); Relying::ROOM];
        let len = Relying::write_all(proving.relying(), &mut written);

        Proof::of_code((self.calls.proves)(
            TURN.get(),
            by.id.bits(),
            id.bits(),
            address(written.as_ptr().cast()),
            count(len),
        ))
    }

    /// Asks the host, as [`Self::proves`] does, what the proof of a reference to the actor `on` names, which `by` read,
    /// finds: the host holds every other actor's type, and the types of the children the call stands up once it is
    /// done, so it may take the read as kept until then (ADR-0054).
    fn reads(&self, by: Seated, on: Seated, proving: &Proving) -> Proof {
        let mut written = [MaybeUninit::uninit(); Relying::ROOM];
        let len = Relying::write_all(proving.relying(), &mut written);

        Proof::of_code((self.calls.reads)(
            TURN.get(),
            by.id.bits(),
            on.id.bits(),
            on.seat.number(),
            address(written.as_ptr().cast()),
            count(len),
        ))
    }

    /// Asks the host to rely on `on` for the protocol `proving` reads, held by `by`, as the call's turn running, as
    /// [`Self::proves`] does, for a proof the guest checked itself: of itself, its parent, or a child it stood up,
    /// which its host checks again before it relies on anything, against the type it holds of the actor, not the one
    /// the guest read (ADR-0054).
    fn rely(&self, by: Seated, on: ActorId, (proving, _): (&Proving, DeclaredRef), _: &mut Vec<Effect>) {
        let mut written = [MaybeUninit::uninit(); Relying::ROOM];
        let len = Relying::write_all(proving.relying(), &mut written);

        (self.calls.rely)(TURN.get(), by.id.bits(), on.bits(), address(written.as_ptr().cast()), count(len));
    }

    /// Nothing: the guest holds no other actor's type, and leaves every check of a send to its host, which fails the
    /// turn of a send its declaration does not reach where a native one stops the engine (ADR-0013, ADR-0015).
    fn declared(&self, _: ActorId) -> Option<DeclaredRef> {
        None
    }

    fn held(&self, id: ActorId) -> bool {
        (self.calls.held)(id.bits()) == 1
    }

    fn child_seat(&self, id: ActorId) -> Option<SeatNumber> {
        let seat = (self.calls.child_seat)(id.bits());
        let is_none = seat == u64::MAX;

        if is_none {
            None
        } else {
            Some(SeatNumber::new(seat))
        }
    }

    /// What the blob holds, copied into the guest's memory from its host's store.
    fn blob(&self, id: BlobId) -> Option<&Stored> {
        self.stored(id)
    }

    /// The blob's content hash, as its host keeps it or computes it.
    fn blob_hash(&self, id: BlobId) -> Option<Digest> {
        let mut hash = [0u8; 32];
        let is_hashed = (self.calls.blob_hash)(id.engine(), id.bits(), address(hash.as_mut_ptr())) == 1;

        is_hashed.then_some(Digest::from_bytes(hash))
    }

    /// The step's time, asked of the host, which was handed it with the step.
    fn now(&self) -> Time {
        Time::from_nanos((self.calls.now)())
    }

    /// The step's wall time, asked of the host, which was handed it with the step.
    fn wall_time(&self) -> WallTime {
        WallTime::from_millis((self.calls.wall_time)())
    }

    /// Whether the stage is run, asked of the host, which holds the engine's cycle.
    fn runs_stage(&self, stage: KindId) -> bool {
        (self.calls.runs_stage)(u64::from_le_bytes(stage.plain_bytes())) == 1
    }

    /// The kind's head, asked of the host, which reads the heads view and offers the call a pin on the blob: the
    /// guest's own pin is noted in its buffer as any reference it comes by is, and handed to its host after the call
    /// (ADR-0014, ADR-0054).
    fn head(&self, kind: &KindName) -> Option<Bytes> {
        let kind = to_bytes(kind).ok()?;
        let mut blob = [0u8; 12];
        let has_head = (self.calls.head)(address(kind.as_ptr()), count(kind.len()), address(blob.as_mut_ptr())) == 1;
        if !has_head {
            return None;
        }

        records::blob_at(&blob).map(Bytes::pin)
    }

    /// Recent log entries across actors from `since` on, asked of the host (ADR-0053).
    fn recent(&self, since: u64) -> Recent<'_> {
        let len = (self.calls.recent_len)(since) as usize;
        if len == 0 {
            return Recent::nothing(since);
        }
        let mut bytes = alloc::vec![0u8; len];
        (self.calls.reply_read)(address(bytes.as_mut_ptr()));
        let mut budget = Budget::new(len.saturating_mul(4).max(1024));

        from_bytes::<RecentWire>(&bytes, &mut budget).map_or_else(|_| Recent::nothing(since), RecentWire::into_recent)
    }

    /// The engine's memory figures, asked of the host (ADR-0053).
    fn engine_stats(&self) -> EngineStats {
        let len = (self.calls.engine_stats_len)() as usize;
        if len == 0 {
            return EngineStats::Unread;
        }
        let mut bytes = alloc::vec![0u8; len];
        (self.calls.reply_read)(address(bytes.as_mut_ptr()));
        let mut budget = Budget::new(len.saturating_mul(4).max(1024));

        from_bytes::<EngineStats>(&bytes, &mut budget).unwrap_or(EngineStats::Unread)
    }

    /// A guest's code holds no publisher, so it numbers no publish.
    fn published(&self) -> u64 {
        0
    }
}

impl Children for Host {
    fn has_made(&self, child: ActorId) -> bool {
        (self.calls.has_made)(child.bits()) == 1
    }
}

/// Whether the sender of the `item`th item of the batch sent it as the type whose id is `actor_type`, asked through
/// `calls` of the host, which holds the stamp the engine put on it at the send (ADR-0058).
pub(crate) fn sent_is(calls: &Calls, item: u32, actor_type: KindId) -> bool {
    (calls.sent_is)(item, u64::from_le_bytes(actor_type.plain_bytes())) == 1
}

/// Whether the type the sender of the `item`th item of the batch, the actor `source` stands for, sent it as lists every
/// one of `relying`'s kinds, asked through `calls` of the host, which holds the stamp the engine put on it at the send
/// (ADR-0058), and relies on the sender for them when it does, as the guest's module (ADR-0054). A protocol lists at
/// most 64 kinds, so they are written on the stack.
pub(crate) fn sent_proves(calls: &Calls, item: u32, source: ActorId, relying: &[Relying]) -> bool {
    let mut written = [MaybeUninit::uninit(); Relying::ROOM];
    let len = Relying::write_all(relying, &mut written);

    (calls.sent_proves)(item, source.bits(), address(written.as_ptr().cast()), count(len)) == 1
}

/// Exports the calls a guest's host makes, for the actor types listed, imports the calls out it makes of its host,
/// and writes the section that declares them and the one that says which ABI they were built against (ADR-0015). A
/// guest's crate calls it once, at its root. Built for anything but WebAssembly, it emits nothing, so a native program
/// can name the guest's types and spawn them from its blob.
#[macro_export]
macro_rules! guest {
    ($($actor:ty),+ $(,)?) => {
        // Every type says how it moves onto its kind's head, whatever the target (ADR-0054).
        const _: () = {
            $($crate::guest::upgrades::<$actor>();)+
        };

        #[cfg(target_family = "wasm")]
        const _: () = {
            const TYPES: &[&$crate::Declared] = &[$($crate::Declared::of::<$actor>()),+];
            const ROOM: usize = $crate::section::room(TYPES);
            const LEN: usize = $crate::section::len::<ROOM>(TYPES);
            #[unsafe(link_section = "aethereal.declared")]
            #[used]
            static SECTION: [u8; LEN] = $crate::section::bytes::<LEN, ROOM>(TYPES);
            // The name is `ABI_SECTION`'s, written out as the attribute takes only a literal.
            #[unsafe(link_section = "aethereal.abi")]
            #[used]
            static ABI: [u8; 8] = $crate::GUEST_ABI_HASH.to_le_bytes();
            static MADE: &[$crate::guest::Type] = &[$($crate::guest::Type::of::<$actor>()),+];

            #[link(wasm_import_module = "aethereal")]
            unsafe extern "C" {
                safe fn aethereal_child(parent: u64, naming: u32, len: u32) -> u64;
                safe fn aethereal_child_seat(id: u64) -> u64;
                safe fn aethereal_has_made(id: u64) -> u32;
                safe fn aethereal_resolve(path: u32, len: u32, seated: u32) -> u32;
                safe fn aethereal_reach(path: u32, len: u32, key: u64, seated: u32);
                safe fn aethereal_reach_child(parent: u64, naming: u32, len: u32, key: u64, seated: u32) -> u32;
                safe fn aethereal_resolve_binding(path: u32, len: u32, seated: u32) -> u32;
                safe fn aethereal_reach_binding(path: u32, len: u32, key: u64, seated: u32);
                safe fn aethereal_reach_child_binding(parent: u64, naming: u32, len: u32, key: u64, seated: u32) -> u32;
                safe fn aethereal_child_binding(slot: u64) -> u64;
                safe fn aethereal_next_generation(slot: u64) -> u64;
                safe fn aethereal_parent_of(id: u64) -> u64;
                safe fn aethereal_holds_protocol(
                    path: u32,
                    len: u32,
                    key: u64,
                    relying: u32,
                    relying_len: u32,
                    replaceable: u32,
                ) -> u32;
                safe fn aethereal_is_live(id: u64) -> u32;
                safe fn aethereal_lists(id: u64, kinds: u32, len: u32) -> u32;
                safe fn aethereal_keeps(id: u64, relying: u32, len: u32) -> u32;
                safe fn aethereal_sent_is(item: u32, actor_type: u64) -> u32;
                safe fn aethereal_sent_proves(item: u32, source: u64, relying: u32, len: u32) -> u32;
                safe fn aethereal_proves(turn: u32, by: u64, id: u64, relying: u32, len: u32) -> u32;
                safe fn aethereal_reads(turn: u32, by: u64, id: u64, seat: u64, relying: u32, len: u32) -> u32;
                safe fn aethereal_rely(turn: u32, by: u64, id: u64, relying: u32, len: u32);
                safe fn aethereal_held(id: u64) -> u32;
                safe fn aethereal_take_seat() -> u64;
                safe fn aethereal_give_back_seat(seat: u64);
                safe fn aethereal_spawn(spawning: u32, len: u32) -> u64;
                safe fn aethereal_refusal(fault: u32);
                safe fn aethereal_blob_len(engine: u32, bits: u64) -> u64;
                safe fn aethereal_blob_read(engine: u32, bits: u64, at: u32);
                safe fn aethereal_blob_hash(engine: u32, bits: u64, at: u32) -> u32;
                safe fn aethereal_put(at: u32, len: u32, id: u32) -> u64;
                safe fn aethereal_put_utf8(at: u32, len: u32, id: u32) -> u64;
                safe fn aethereal_now() -> u64;
                safe fn aethereal_wall_time() -> u64;
                safe fn aethereal_runs_stage(stage: u64) -> u32;
                safe fn aethereal_head(kind: u32, len: u32, blob: u32) -> u32;
                safe fn aethereal_named_len(engine: u32, bits: u64, kind: u32, len: u32) -> u32;
                safe fn aethereal_recent_len(since: u64) -> u32;
                safe fn aethereal_engine_stats_len() -> u32;
                safe fn aethereal_reply_read(at: u32);
                safe fn aethereal_is_cancelled() -> u32;
            }

            fn put(bytes: &[u8]) -> Result<$crate::BlobId, $crate::Refused> {
                $crate::guest::put_with(aethereal_put, bytes)
            }

            fn put_utf8(text: &str) -> Result<$crate::BlobId, $crate::Refused> {
                $crate::guest::put_utf8_with(aethereal_put_utf8, text)
            }

            fn take() -> $crate::SeatNumber {
                $crate::guest::given_seat(aethereal_take_seat())
            }

            fn give_back(seat: $crate::SeatNumber) {
                aethereal_give_back_seat(seat.number());
            }

            static CALLS: $crate::guest::Calls = $crate::guest::Calls {
                child: aethereal_child,
                child_seat: aethereal_child_seat,
                has_made: aethereal_has_made,
                resolve: aethereal_resolve,
                reach: aethereal_reach,
                reach_child: aethereal_reach_child,
                resolve_binding: aethereal_resolve_binding,
                reach_binding: aethereal_reach_binding,
                reach_child_binding: aethereal_reach_child_binding,
                child_binding: aethereal_child_binding,
                next_generation: aethereal_next_generation,
                parent_of: aethereal_parent_of,
                holds_protocol: aethereal_holds_protocol,
                is_live: aethereal_is_live,
                lists: aethereal_lists,
                keeps: aethereal_keeps,
                sent_is: aethereal_sent_is,
                sent_proves: aethereal_sent_proves,
                proves: aethereal_proves,
                reads: aethereal_reads,
                rely: aethereal_rely,
                held: aethereal_held,
                take,
                give_back,
                spawn: aethereal_spawn,
                refusal: aethereal_refusal,
                made: TYPES,
                blob_len: aethereal_blob_len,
                blob_read: aethereal_blob_read,
                blob_hash: aethereal_blob_hash,
                put: $crate::HostPuts { bytes: put, text: put_utf8 },
                now: aethereal_now,
                wall_time: aethereal_wall_time,
                runs_stage: aethereal_runs_stage,
                head: aethereal_head,
                named_len: aethereal_named_len,
                recent_len: aethereal_recent_len,
                engine_stats_len: aethereal_engine_stats_len,
                reply_read: aethereal_reply_read,
                is_cancelled: aethereal_is_cancelled,
            };

            #[unsafe(no_mangle)]
            extern "C" fn aethereal_read_limit(bytes: u32) {
                $crate::guest::read_limit_at(bytes)
            }

            #[unsafe(no_mangle)]
            extern "C" fn aethereal_pins() -> u64 {
                $crate::guest::pins_out()
            }

            #[unsafe(no_mangle)]
            extern "C" fn aethereal_holders() -> u64 {
                $crate::guest::holders_out()
            }

            #[unsafe(no_mangle)]
            extern "C" fn aethereal_end(handle: u32, why: u32) -> u64 {
                $crate::guest::end_at(MADE, &CALLS, handle, why)
            }

            #[unsafe(no_mangle)]
            extern "C" fn aethereal_drop(handle: u32) {
                $crate::guest::drop_at(handle)
            }

            #[unsafe(no_mangle)]
            extern "C" fn aethereal_inbox(len: u32) -> u32 {
                $crate::guest::inbox(len)
            }

            #[unsafe(no_mangle)]
            extern "C" fn aethereal_out() -> u64 {
                $crate::guest::out()
            }

            #[unsafe(no_mangle)]
            extern "C" fn aethereal_begin(of: u32, me: u64, seat: u64, len: u32) -> u32 {
                $crate::guest::begin_at(MADE, &CALLS, of, me, seat, len)
            }

            #[unsafe(no_mangle)]
            extern "C" fn aethereal_take_in(of: u32, me: u64, seat: u64, len: u32) -> u32 {
                $crate::guest::take_in_at(MADE, of, me, seat, len)
            }

            #[unsafe(no_mangle)]
            extern "C" fn aethereal_take_out(handle: u32) -> u64 {
                $crate::guest::take_out_at(handle)
            }

            #[unsafe(no_mangle)]
            extern "C" fn aethereal_turns(handle: u32, items: u32, len: u32, sent: u64) -> u64 {
                $crate::guest::turns(MADE, &CALLS, handle, items, len, sent)
            }

            #[unsafe(no_mangle)]
            extern "C" fn aethereal_upgrade(handle: u32) -> u32 {
                $crate::guest::upgrade_at(handle)
            }

            #[unsafe(no_mangle)]
            extern "C" fn aethereal_take_over(of: u32, me: u64, seat: u64, len: u32) -> u64 {
                $crate::guest::take_over_at(MADE, of, me, seat, len)
            }

            #[unsafe(no_mangle)]
            extern "C" fn aethereal_reread(handle: u32, len: u32) -> u64 {
                $crate::guest::reread_at(&CALLS, handle, len)
            }
        };
    };
}
