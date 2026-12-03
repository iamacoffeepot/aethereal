//! What the library's tools answer: a publish, module by module, and what the engine records of the moves onto every
//! kind's head, read when an agent asks (ADR-0054).

use crate::Holder;
use aethereal_actor::{HeadMoves, Pool, Standing, Standings, WaitsOn};
use aethereal_data::{FilePath, KindId, KindName, Plain, Str};
use aethereal_tools::spoken_name;
use core::fmt::Write as _;

/// What `publish` answers: the group published, or the holders that kept it from being published.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.publish_record")]
pub enum PublishRecord {
    /// Published as one group under `publish`, the number the engine gave it: the head's of every kind each module
    /// makes, as `upgrades` shows it. Each module, in the order named.
    Published { publish: u64, modules: Vec<ModuleRecord> },
    /// Not published: live actors outside the group rely on guests it moves for kinds it drops. Each, sorted by path.
    Refused { holders: Vec<HolderRecord> },
}

/// A module of a published group.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.module_record")]
pub struct ModuleRecord {
    /// Where it is in `Code`.
    pub path: FilePath,
    /// Its content hash, in hexadecimal.
    pub blob: Str,
    /// Each kind it makes, sorted, whose head it now is.
    pub kinds: Vec<KindName>,
}

/// An actor outside a group that kept it from being published. Publishing its module too, built against the group's
/// kinds, is the remedy, or, for a native actor, its end.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.holder_record")]
pub struct HolderRecord {
    /// Its path.
    pub actor: Str,
    /// Each kind, sorted, it relies on a guest the group moves for, which the group drops.
    pub kinds: Vec<KindId>,
}

impl HolderRecord {
    /// `holder` as the agent reads it, its path written in a buffer of `pool`'s.
    pub(super) fn of(Holder { path, kinds }: Holder, pool: &mut Pool<'_>) -> Self {
        let mut actor = pool.utf8(0);
        // Writing into a buffer of the turn's copies the path once, into the `Str`, and gives the buffer back.
        let _ = write!(actor, "{path}");

        Self { actor: actor.into_str(), kinds }
    }
}

/// What `upgrades` answers: every kind's head with what its publish has moved, and every publish's group that has not
/// moved, by the running guest it waits on or that parked it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.upgrading")]
pub struct Upgrading {
    /// Each kind code has been published for, sorted by kind.
    pub heads: Vec<HeadRecord>,
    /// Each group, by its guest, in the order of the publishes.
    pub guests: Vec<BehindGuest>,
}

/// A kind's head, and the actors that moved onto it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.head_record")]
pub struct HeadRecord {
    pub kind: KindName,
    /// The number of the publish that made it the head.
    pub publish: u64,
    /// How many actors moved onto it.
    pub moved: u64,
    /// The fields the old states of those that moved lacked, which their new code worked out.
    pub absent: Vec<Str>,
}

/// A publish's group that has not moved, by the running guest of it that it waits on or that parked it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.behind_guest")]
pub struct BehindGuest {
    /// Its path.
    pub actor: Str,
    pub kind: KindName,
    /// The number of the group's publish.
    pub publish: u64,
    pub standing: GuestStanding,
}

/// Where a publish's group that has not moved stands.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.guest_standing")]
pub enum GuestStanding {
    /// The group waits on the guest, for what `on` says, after each of this many steps.
    Waiting { on: GuestWaits, steps: u32 },
    /// The group did not move, as the guest did not, for this reason: every guest of it runs its old code until one of
    /// its heads moves again.
    Parked { reason: Str },
}

/// What a group waits for of the guest it waits on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.guest_waits")]
pub enum GuestWaits {
    /// The guest answered `Later`.
    Later,
    /// Mail its new code does not take as its old code does is on its way to it, which its old code takes first.
    Mail,
    /// An ask of it waits on an answer its new code would not take as the ask kept it, which its old code takes first.
    Ask,
    /// The ending of an actor it watched is on its way to it, which its new code has no handler for and its old code
    /// takes first.
    Ending,
}

impl Upgrading {
    /// Every head `standings` shows, with what its publish has moved, and every group it shows that has not moved.
    #[must_use]
    pub fn of(standings: &Standings) -> Self {
        let heads = standings.heads.iter().map(HeadRecord::of);
        let guests = standings.behind.iter().map(|behind| BehindGuest {
            actor: Str::from_owned(spoken_name(&behind.actor)),
            kind: behind.kind.clone(),
            publish: behind.publish,
            standing: GuestStanding::of(&behind.standing),
        });

        Self { heads: heads.collect(), guests: guests.collect() }
    }
}

impl HeadRecord {
    /// `head` as the agent reads it.
    fn of(head: &HeadMoves) -> Self {
        let HeadMoves { kind, publish, moved, absent } = head;

        let absent = absent.iter().map(|field| Str::copy_str(field));

        Self { kind: kind.clone(), publish: *publish, moved: *moved, absent: absent.collect() }
    }
}

impl GuestStanding {
    /// `standing` as the agent reads it.
    fn of(standing: &Standing) -> Self {
        match standing {
            Standing::Waiting { on, steps } => Self::Waiting { on: GuestWaits::of(*on), steps: *steps },
            Standing::Parked { reason } => Self::Parked { reason: Str::copy_str(reason) },
        }
    }
}

impl GuestWaits {
    /// `on` as the agent reads it.
    const fn of(on: WaitsOn) -> Self {
        match on {
            WaitsOn::Later => Self::Later,
            WaitsOn::Mail => Self::Mail,
            WaitsOn::Ask => Self::Ask,
            WaitsOn::Ending => Self::Ending,
        }
    }
}
