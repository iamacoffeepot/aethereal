//! What an actor's code is written against (ADR-0009).
//!
//! An actor asks the engine for things as effects, and says why a turn could
//! not go on as a fault. This crate holds what an
//! author names and nothing of the engine, so a guest, which is compiled apart
//! from the engine, depends on it alone. The engine depends on it too, since
//! it runs turns and applies their effects.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
extern crate self as aethereal_actor;
#[cfg(feature = "std")]
extern crate std;

mod actor;
mod answering;
mod arena;
mod ask;
mod blob;
mod blocking;
mod boundary;
mod buffer;
#[cfg(feature = "std")]
mod controller;
mod declared;
mod decoded;
mod due;
mod effect;
mod ended;
#[cfg(test)]
mod erased_tests;
mod fault;
mod forwarded;
#[cfg(feature = "std")]
mod group;
pub mod guard;
#[cfg(feature = "guest")]
pub mod guest;
mod guests;
mod held;
mod instances;
mod item;
mod job;
mod log;
mod macros;
mod mail;
mod moves;
mod path;
mod placement;
mod portable;
mod publisher;
#[cfg(feature = "std")]
mod randomness;
pub mod records;
mod reference;
mod relied;
mod resource;
mod seat;
pub mod section;
mod services;
mod sleep;
mod source;
mod spares;
mod stage;
mod stalls;
mod stats;
mod stream;
mod subscribers;
mod time;
#[cfg(feature = "std")]
pub mod tuning;
mod turn;
mod upgrade;
mod written;

pub use actor::{Actor, Batch, NoConfig, Peeked, Preparing, Reads, Runs};
pub use answering::{Answering, Answers, Later, Refusal, Reply};
pub use arena::{ARENA_BYTES, Arena, CARRIED, Payload};
#[cfg(feature = "std")]
pub use arena::{PinSource, Pinned};
pub use ask::{Answer, Answered, AnswersByType, Askable, AskedByType, Asking, Awaited, NoContext, Unanswered};
pub use blob::{BlobId, HostPuts, Maker, Puts, Stored};
#[cfg(feature = "std")]
pub use blob::{Bytes, Pinning, Utf8, pins, within};
pub use blocking::{Cancels, InFlightBlocking, Uncancellable, WaitingAsk};
pub use boundary::{
    Actors, ActorsReader, ActorsWriter, Children, Proves, Refers, Table, Within, WithinReader, WithinWriter,
};
pub use buffer::{Buffer, BufferGroup, Pool, Utf8Buffer, Utf8BufferGroup};
#[cfg(feature = "std")]
pub use controller::{Controller, Requests};
pub use declared::{
    AnsweredAlike, At, Both, ByName, CarriedBy, Carries, Conforms, Covers, Declared, DeclaredRef, Depends, DependsIter,
    DependsOn, DependsOnProtocol, Down, Each, Handled, HandledBy, HandledList, Handler, Handles, Kinds, Last,
    LastProtocol, Listed, Listing, Lists, Many, Narrow, One, Others, Pick, Protocol, ProtocolRootsHold, Reached,
    Received, Receives, Role, RootIs, RootsHold, SpawnedProtocolsIter, Spawns, StateSchema, Takes, Through, TypeList,
    Unreached, Untaken, Watched, Watches, Whole,
};
pub use due::Due;
pub use effect::{BlobType, Code, Effect, Level, Line, Mailed, Seen, Terminated, Tie, Tied, What};
pub use ended::{Ended, How};
pub use fault::{Fault, Unreadable, Unwritable};
pub use forwarded::Forwarded;
#[cfg(feature = "std")]
#[cfg(feature = "std")]
pub use group::unkept;
pub use guard::{
    Admits, Anyone, Checks, Guard, Itself, NativeActor, Sender, SenderType, SenderTypes, Sent, SentBy, Speaks,
};
pub use guests::{Birth, CompiledCode, Defers, Guests, Link, Links, NoDefers, NoGuests, Unfit};
pub use guests::{Config, config_bytes};
#[cfg(feature = "std")]
pub use held::holders;
pub use held::{Held, NotOwed, Owed, Owes};
pub use instances::{Instances, Lent, Loadable, Memory};
pub use item::Item;
pub use job::{Copied, Driven, Fills, Job, JobCode, JobId, Runner, Running, Submitted, Unrun, Working};
#[cfg(feature = "std")]
pub use job::{JobList, JobType, Lending, Outcome, Produced, lending};
pub use log::{ActorName, Entry, KeptLog, Logged, Named, Recent, RecentRing, RecentWire, Recorded};
pub use macros::{Guard, Sent, actor, protocol};
pub use mail::{Mail, MailId, SentAs};
pub use moves::{Behind, HeadMoves, Moves, Standing, Standings, WaitsOn};
pub use path::{
    Beneath, Child, Fits, Follow, HasRoot, Here, HoldsRoot, MadeAfter, NeedsIn, Ordered, Parent, Path, PathParent,
    PathTo, Placed, ProtocolPath, RelyingSlice, RootAbove, Rooted, Skip, There, TypeSegment, Walked, child, parent,
    path, path_as,
};
pub use placement::{
    ActorLife, Anywhere, AtTop, ChildOf, ListsChild, ParentOf, Parented, Permanent, Placement, PlacesBeneath,
    Recursive, Replaceable, ReplaceableParent, Root, Spawner, Top,
};
pub use portable::{
    HeldAt, OldFields, OldState, OldValue, OldValues, OldVariant, Portability, Portable, TakeOverError,
};
pub use publisher::Publisher;
#[cfg(feature = "std")]
pub use randomness::{DRAWN_BYTES, Draw, Drawn, Randomness, Unfilled};
pub use records::{ABI_SECTION, GUEST_ABI_HASH, GUEST_EXPORTS, guest_abi_hash};
pub use reference::{ActorRef, ErasedActorRef, Findable, ProtocolRef, Proven, Reachable, Reaches, Watchable};
pub use relied::{
    AnsweredWith, HeldBy, HolderSet, LiveGuest, Proof, ProtocolId, Proving, Reliance, Reliances, Reliant, Relied,
    Relies, Relying, Unkept,
};
pub use resource::{
    Carried, Claim, Claimed, Erased, Gift, Given, Giver, Handle, Holds, Keeping, Keeps, KeepsNothing, Kept, NotHeld,
    Resource, Resources, Was, carry, is_loose_claim, take_claimed, take_loose_ticket,
};
pub use seat::{SeatNumber, Seated, Seats};
pub use services::{SendServiceFuture, Service, ServiceFuture, Services};
pub use sleep::{Never, Sleep, Slept, Timer, Until};
pub use source::Source;
pub use spares::{PoolStats, Spares};
pub use stage::{
    Cycle, Cycled, Cycling, Drained, End, Follows, InCycle, On, Own, Place, Prepare, Present, Render, Stage,
    StandsAfter, Start, Stop, Tick, Unshared,
};
pub use stalls::{
    DEFAULT_STALL_COOLDOWN_NANOS, DEFAULT_STALL_THRESHOLD_NANOS, MOST_STALL_CHAIN, MOST_STALL_OTHER, MOST_STALLS,
    RecentStalls, StallHop, StallReport, StallSnapshot, StallTurn,
};
pub use stats::{Against, Backlog, EngineStats, Figures, GuestMemory, LARGEST, Process};
pub use stream::{
    Enough, More, Number, Open, Part, Serving, Stream, StreamKey, Streamed, Streaming, Streams, Taken, Unsent,
};
pub use subscribers::Subscribers;
pub use time::{Time, WallTime};
#[cfg(feature = "std")]
pub use tuning::{ReadTuning, Tunable, Tune, Tuned, Tunes, Tuning};
pub use turn::{
    Above, Asked, Beginning, Blocking, BlockingTurn, Broke, Buffers, Cancelled, Chain, Closing, Dependent, Doing,
    Ending, FalseRely, FalseSend, FalseStage, FalseWatch, Forged, Garbled, Hosted, Interrupt, Leaves, Lives, Logger,
    Mailing, Refused, Request, Spawn, Stood, StoodUp, SyncTurn, Toward, Trapped, Turn, TurnMode, Turning, Unspawned,
    Vantage, Why,
};
#[cfg(feature = "std")]
pub use turn::{Apart, Landed, Landing, Relayed, Relaying, TurnPanicked};
#[cfg(feature = "std")]
pub use turn::{Origin, PublishedHead};

#[cfg(feature = "std")]
pub use upgrade::{Broken, Check, Moving, Staged, Unstaged};
pub use upgrade::{Upgrade, Upgrades};
pub use written::Written;

/// Derives `Portability` for a struct or an enum: its portable form, a type named `Portable` and the type's name, of
/// its fields under the same names and in the same positions, each read by field name out of the value an earlier or a
/// later version of its code left, and a field marked `#[portable]` read field by field in turn, into its own type's
/// form (ADR-0054).
///
/// Only a struct's or an enum's fields have names to be read by, so a union is a compile error saying so.
///
/// ```compile_fail
/// use aethereal_actor::Portability;
///
/// #[derive(Portability)]
/// union Bits {
///     whole: u32,
///     half: u16,
/// }
/// ```
///
/// `#[portable]` is written once on a field: a second is a compile error, never read as anything.
///
/// ```compile_fail
/// use aethereal_actor::Portability;
/// use aethereal_data::Plain;
///
/// #[derive(Plain, Portability)]
/// struct Settings {
///     volume: u8,
/// }
///
/// #[derive(Plain, Portability)]
/// struct Prefs {
///     #[portable]
///     #[portable]
///     settings: Settings,
/// }
/// ```
pub use aethereal_data_derive::Portability;

/// Derives `Upgrades` for an actor struct that also derives `Portability` (ADR-0054).
///
/// Container `#[upgrade(…)]` accepts `now` (the default), `when = <path>` for custom readiness, and `after = <path>`
/// for a post-construction hook returning `()` or `Result<(), TakeOverError>`. Field `#[upgrade(…)]` accepts
/// `required`, `default = <expr>`, `reset`, `reset = <expr>`, and `map = <expr>`; unmarked fields fall back to
/// `Default::default()` when absent or mismatched.
///
/// Only structs have a single field list to take over, so an enum or union is a compile error:
///
/// ```compile_fail
/// use aethereal_actor::Upgrades;
///
/// #[derive(Upgrades)]
/// enum Mode {
///     A,
///     B,
/// }
/// ```
///
/// `required`, `default`, and `reset` are mutually exclusive on a field:
///
/// ```compile_fail
/// use aethereal_actor::{Portability, Upgrades};
/// use aethereal_data::Plain;
///
/// #[derive(Plain, Portability, Upgrades)]
/// struct Bad {
///     #[upgrade(required, default = 1)]
///     count: u32,
/// }
/// ```
///
/// `map` cannot be combined with `reset`:
///
/// ```compile_fail
/// use aethereal_actor::{Portability, Upgrades};
/// use aethereal_data::Plain;
///
/// #[derive(Plain, Portability, Upgrades)]
/// struct BadResetMap {
///     #[upgrade(reset = 1, map = |v| v + 1)]
///     count: u32,
/// }
/// ```
pub use aethereal_data_derive::Upgrades;

/// Items the derives expand to; not part of the public interface.
#[doc(hidden)]
pub mod __derive {
    /// What a portable form reads an old field it has no type for as (ADR-0054).
    pub use aethereal_data::Json;
    /// What a named protocol's entry in a spawns list names no kinds of.
    pub use aethereal_data::KindId;
    /// The codec a field of a portable form is read with.
    pub use aethereal_data::{Decode, Schema};

    /// Runs an infallible `#[actor]` handler or `begin`/`end` body and wraps its value in `Ok` (ADR-0059).
    #[inline]
    pub fn infallible<T>(body: impl FnOnce() -> T) -> Result<T, crate::Fault> {
        Ok(body())
    }

    /// Maps one field's value inside a derived `Upgrades::take_over` (ADR-0054).
    #[inline]
    pub fn map_field<T, U>(value: T, f: impl FnOnce(T) -> U) -> U {
        f(value)
    }

    /// Converts the return value of a `#[upgrade(after = …)]` hook (`()` or `Result<(), TakeOverError>`) into
    /// `Result<(), TakeOverError>` (ADR-0054).
    pub trait AfterUpgrade {
        fn into_take_over(self) -> Result<(), crate::TakeOverError>;
    }

    impl AfterUpgrade for () {
        #[inline]
        fn into_take_over(self) -> Result<(), crate::TakeOverError> {
            Ok(())
        }
    }

    impl AfterUpgrade for Result<(), crate::TakeOverError> {
        #[inline]
        fn into_take_over(self) -> Result<(), crate::TakeOverError> {
            self
        }
    }
}
