//! What a turn reads of guests moving onto their kinds' heads: what each head's publish has moved, and each publish's
//! group that has not moved (ADR-0054).

use crate::ActorName;
use aethereal_data::KindName;
use alloc::string::String;
use alloc::vec::Vec;

/// What a turn reads of the moves onto kinds' heads, as the heads view stood when the step began (ADR-0054).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Moves {
    /// The table the turn read through reads no heads view: a guest's, as it reads no log.
    Unread,
    /// The heads, and the groups behind them.
    Read(Standings),
}

/// Each kind's head with what its publish has moved, and each publish's group the engine found behind its heads that has
/// not moved (ADR-0054).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standings {
    /// Each kind code has been published for: its head's publish, and what that publish has moved.
    pub heads: Vec<HeadMoves>,
    /// Each publish's group that waits or is parked, by the live guest it waits on or that parked it, in the order of
    /// their publishes.
    pub behind: Vec<Behind>,
}

/// A kind's head, and the actors that moved onto it (ADR-0054).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadMoves {
    pub kind: KindName,
    /// The number of the publish that made it the head.
    pub publish: u64,
    /// How many actors have moved onto it.
    pub moved: u64,
    /// The fields the old states of those that moved lacked, each once, sorted.
    pub absent: Vec<String>,
}

/// A publish's group that has not moved onto its heads, by the guest of it the group waits on or that parked it
/// (ADR-0054).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Behind {
    /// The guest.
    pub actor: ActorName,
    /// The guest's kind.
    pub kind: KindName,
    /// The number of the group's publish.
    pub publish: u64,
    /// Where the group stands.
    pub standing: Standing,
}

/// Where a publish's group that has not moved stands (ADR-0054).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Standing {
    /// It waits on the guest, for what `on` says, as the group was looked at after each of this many steps: its old
    /// code runs the next step, and the group is looked at again.
    Waiting { on: WaitsOn, steps: u32 },
    /// The group did not move, as the guest did not, for `reason`: every guest of it runs its old code until one of its
    /// heads moves again.
    Parked { reason: String },
}

/// What a group waits for of the guest it waits on (ADR-0054).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitsOn {
    /// The guest answered `Later`.
    Later,
    /// Mail its old code takes and its new code does not, or, for a request, does not answer with the kind its old
    /// code does, is on its way to it: its old code takes it first.
    Mail,
    /// A request or job it asked still waits on its answer, which its new code has no handler for, or would hand with
    /// another kind of context than the one the ask kept: its old code takes the answer first.
    Ask,
    /// The ending of an actor it watched is on its way to it, and its new code has no handler for endings: its old
    /// code takes it first.
    Ending,
}

impl WaitsOn {
    /// What the group waits for, in words: what a park for waiting on it too long names.
    #[must_use]
    pub const fn what(self) -> &'static str {
        match self {
            Self::Later => "a guest that answers `Later`",
            Self::Mail => "mail its new code does not take as its old code does",
            Self::Ask => "an answer its new code does not take as its old code does",
            Self::Ending => "the ending of an actor it watched, which its new code has no handler for",
        }
    }
}

impl Standings {
    /// The head of the kind `kind`, when code has been published for it.
    #[must_use]
    pub fn head(&self, kind: &KindName) -> Option<&HeadMoves> {
        self.heads.iter().find(|head| head.kind == *kind)
    }

    /// The groups that have not moved whose guest it names is of the kind `kind`.
    pub fn behind_of<'a>(&'a self, kind: &'a KindName) -> impl Iterator<Item = &'a Behind> + 'a {
        self.behind.iter().filter(move |behind| behind.kind == *kind)
    }
}
