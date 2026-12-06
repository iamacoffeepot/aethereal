//! What the library's tools take and answer: plain data, named by a program that calls them (ADR-0054).

use aethereal_data::{FilePath, KindId, KindName, Plain, Str};
use aethereal_tools::ToolSpec;

/// What `publish` is called with.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.publish")]
pub struct Publish {
    /// Each module's path in `Code`.
    #[flag(position)]
    pub paths: Vec<FilePath>,
}

/// What `upgrades` is called with: nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.library.read_upgrades")]
pub struct ReadUpgrades {}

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

/// `publish`.
impl ToolSpec for Publish {
    const NAME: &'static str = "publish";
    const DOC: &'static str = "Publishes guest modules of `Code` as one group, the head of every kind each makes, \
        moving the heads of kinds other modules made before, and answers at once: each module's hash and the kinds it \
        makes, with the number of the publish; or, when live actors outside the group rely on guests it moves for \
        kinds it drops, each of them with those kinds, and nothing is published: name their modules too. A module \
        that is not read or not taken in as code refuses the whole group. The running guests of the group's kinds \
        move onto it together, between steps, once each answers that it moves now: `upgrades` shows whether they \
        have.";
    type Input = Self;
    type Output = PublishRecord;
}

/// `upgrades`.
impl ToolSpec for ReadUpgrades {
    const NAME: &'static str = "upgrades";
    const DOC: &'static str = "Shows every kind's head, with the number of the publish that made it, how many actors \
        have moved onto it, and the fields their old states lacked; and every publish's group of running guests that \
        has not moved onto its heads: waiting on a guest, with how many steps, as it answered `Later`, as mail its \
        new code does not take as its old code does is on its way to it, as an ask of it waits on an answer its new \
        code would not take, or as the ending of an actor it watched is on its way to it and its new code has no \
        handler for endings; or parked with the guest that did not move and why. A parked group runs its old code \
        until one of its heads moves again.";
    type Input = Self;
    type Output = Upgrading;
}
