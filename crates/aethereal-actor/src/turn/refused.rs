//! Why a spawn gave no child (ADR-0009).

use crate::Fault;
use aethereal_data::{ActorPath, KindId, KindName};
use alloc::vec::Vec;
use core::error::Error;
use core::fmt;

/// Why a spawn gave no child (ADR-0009, ADR-0059), a put no blob (ADR-0014), or a publish no head (ADR-0054). The actor
/// handles it in the handler that asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The kind and key have been used beneath this actor, by a child that is live or one that has ended.
    KeyTaken,
    /// The child would stand deeper than [`ActorPath::MAX_DEPTH`] segments.
    TooDeep,
    /// A replaceable child's concrete generation key (`<key>.<generation>`) exceeds `KeyName`'s 64-byte limit (ADR-0076).
    KeyTooLong,
    /// The child's `begin` returned this fault. The child was never live, and its key is still free.
    Began(Fault),
    /// The blob's bytes would take the turn's worker past its share of the budget for blobs in this step.
    NoRoom,
    /// The blob is not code the engine holds, or makes no actor of the child's type; or a publish's group has no blob,
    /// or one that is no code or makes no actor type (ADR-0009, ADR-0054).
    NotMade,
    /// The child would begin in an instance that is waiting on a call out of its own: a chain of `begin`s left its
    /// blob and came back to it within one turn (ADR-0015).
    Waiting,
    /// The child's type subscribes to the stage of this kind, which the engine's lifecycle does not run (ADR-0020).
    Unstaged(KindId),
    /// The child's type sends at a typed path of singletons that holds no live actor of the path's type, of this
    /// name (ADR-0022).
    Missing(KindName),
    /// A live actor matching the dependency's [`KindKey`](aethereal_data::KindKey) stands at a singleton typed path
    /// the child depends on, but its declaration does not keep every frozen protocol reliance (ADR-0022, ADR-0054).
    Incompatible(KindName),
    /// The child was to be made from its kind's head, and the heads view shows its kind none: nothing has published
    /// code for it (ADR-0054).
    NoHead,
    /// The child was spawned by its kind's name under a protocol, and the head's type does not take every kind of the
    /// protocol, or answers one the protocol carries as answered with another kind or none: what the child would be
    /// relied on for, which every code it moves onto must keep (ADR-0054, ADR-0059).
    Nonconforming,
    /// The child was spawned by its kind's name, and the config it was handed is not of the kind the head's type is
    /// configured by (ADR-0059).
    Config,
    /// The child was spawned by its kind's name, and the head's type does not stand beneath this actor's type, as its
    /// parent says, or is not keyed as the key it was spawned under is (ADR-0022, ADR-0059).
    Unplaced,
    /// The handle a publish was asked with names no publisher this actor holds: only the actor that holds the engine's
    /// one publisher moves a head, and a guest's code, which opens no resource, never does (ADR-0054).
    NotPublisher,
    /// Two modules of a publish's group make the kind of this name, so neither can be chosen as its head (ADR-0054).
    Twice(KindName),
    /// Guests behind the heads a publish's group moves are relied on, for kinds the group drops, by live actors outside
    /// it: each named, with those kinds (ADR-0054). Each holds a reference proven for such a kind, which no move of the
    /// group alone proves again: a publish that takes in their modules too, built against the group's kinds, is the
    /// remedy, or, for a native actor, which is never in a group, its end.
    Dependents(Vec<Dependent>),
}

/// An actor outside a publish's group that keeps it from being published: its path, and each kind it relies on a guest
/// behind a head the group moves for that the group drops, sorted (ADR-0054).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependent {
    pub holder: ActorPath,
    pub kinds: Vec<KindId>,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::KeyTaken => write!(f, "spawn: the kind and key have been used beneath this actor"),
            Self::TooDeep => write!(f, "spawn: a child would stand deeper than {} segments", ActorPath::MAX_DEPTH),
            Self::KeyTooLong => write!(f, "spawn: a replaceable child's generation key exceeds 64 bytes"),
            Self::Began(_) => write!(f, "spawn: the child's begin returned a fault"),
            Self::NoRoom => write!(f, "put: the blob would take its worker past its share of the budget for blobs"),
            Self::NotMade => write!(f, "spawn or publish: the blob makes no actor of that type"),
            Self::Waiting => write!(f, "spawn: the child's instance is waiting on a call out of its own"),
            Self::Unstaged(stage) => {
                write!(f, "spawn: the child's type subscribes to {stage:?}, a stage the engine does not run")
            }
            Self::Missing(name) => {
                write!(
                    f,
                    "spawn: the child's type reaches {}, which no live actor of that type stands for",
                    name.as_str()
                )
            }
            Self::Incompatible(name) => {
                write!(
                    f,
                    "spawn: the child's type reaches {}, whose live actor does not keep the protocol it relies on",
                    name.as_str()
                )
            }
            Self::NoHead => write!(f, "spawn: the child's kind has no head: no code has been published for it"),
            Self::Nonconforming => {
                write!(f, "spawn by name: the head's type does not take the protocol as it carries it")
            }
            Self::Config => write!(f, "spawn by name: the config is not of the kind the head's type is configured by"),
            Self::Unplaced => {
                write!(
                    f,
                    "spawn by name: the head's type does not stand beneath this actor, or under a key of this keying"
                )
            }
            Self::NotPublisher => write!(f, "publish: the handle names no publisher this actor holds"),
            Self::Twice(name) => write!(f, "publish: two modules of the group make {}", name.as_str()),
            Self::Dependents(dependents) => {
                let count = dependents.len();
                write!(f, "publish: {count} actors outside the group rely on guests it moves for kinds it drops")
            }
        }
    }
}

impl Error for Refused {}
