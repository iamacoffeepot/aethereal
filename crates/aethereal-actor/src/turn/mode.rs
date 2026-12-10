//! The two colors of turn: a sync actor's, run inside the steps, and a blocking actor's, run apart from them on a
//! snapshot of the step it was handed in (ADR-0072).
//!
//! A turn's color is a type parameter of [`Turn`], so what a blocking turn may not do is a method its type does not
//! have: the check is the compiler's, and a sync turn pays nothing for it.

use super::Turn;
use crate::guard::Anyone;

mod sealed {
    /// Only this crate's colors are colors.
    pub trait Sealed {}
}

/// The color of a turn: [`SyncTurn`] or [`Blocking`] (ADR-0072). An actor's type names its color once, as its
/// [`Actor::Mode`](crate::Actor::Mode), and every handler of it takes a turn of that color.
pub trait TurnMode: sealed::Sealed + Send + Sync + 'static {
    /// Whether an actor whose turns are of this color is blocking: run apart from the steps, one turn at a time.
    const BLOCKING: bool;
}

/// The color of a sync actor's turns: run inside a step, reading the step's table, and able to ask anything of the
/// engine (ADR-0009, ADR-0072). The default of every turn, so a type written before blocking actors names it nowhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncTurn {}

/// The color of a blocking actor's turns: run apart from the steps, on the host's blocking crew, on a snapshot of the
/// step its item was handed in, and folded into the step it lands in (ADR-0072). Such a turn sends, asks, answers,
/// logs, and closes its actor, and reads whether its parent asked it to stop, but spawns, looks up, watches,
/// subscribes, and runs jobs never: what reads the live table, or stands something up beside the steps, is a sync
/// turn's.
///
/// An actor's type takes the color with `#[actor(blocking)]`, and its handlers a [`BlockingTurn`]:
///
/// ```
/// use aethereal_actor::{BlockingTurn, Fault, actor};
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.digest")]
/// struct Digest {
///     rounds: u64,
/// }
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.digested")]
/// struct Digested {
///     rounds: u64,
/// }
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.hasher")]
/// struct Hasher;
///
/// #[actor(blocking, deadline_millis = 250)]
/// impl Hasher {
///     fn begin(hasher: Hasher) -> Result<Self, Fault> {
///         Ok(hasher)
///     }
///
///     #[request]
///     fn digest(&mut self, digest: Digest, turn: &mut BlockingTurn<'_, Self>) -> Result<Digested, Fault> {
///         let mut rounds = 0;
///         while rounds < digest.rounds && !turn.is_cancelled() {
///             rounds += 1;
///         }
///
///         Ok(Digested { rounds })
///     }
/// }
/// ```
///
/// A blocking turn spawns nothing:
///
/// ```compile_fail,E0599
/// use aethereal_actor::{BlockingTurn, Fault, Spawn, actor};
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.hasher")]
/// struct Hasher;
///
/// #[actor(blocking)]
/// impl Hasher {
///     fn begin(hasher: Hasher) -> Result<Self, Fault> {
///         Ok(hasher)
///     }
///
///     #[tell]
///     fn again(&mut self, hasher: Hasher, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
///         let _ = turn.spawn::<Hasher>(&(), hasher);
///
///         Ok(())
///     }
/// }
/// ```
///
/// nor runs a job, which is a sync turn's way to wait on the host:
///
/// ```compile_fail,E0599
/// use aethereal_actor::{BlockingTurn, Fault, Sleep, Time, actor};
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.hasher")]
/// struct Hasher;
///
/// #[actor(blocking)]
/// impl Hasher {
///     fn begin(hasher: Hasher) -> Result<Self, Fault> {
///         Ok(hasher)
///     }
///
///     #[tell]
///     fn nap(&mut self, hasher: Hasher, turn: &mut BlockingTurn<'_, Self>) -> Result<(), Fault> {
///         turn.run(&Sleep { until: Time::ZERO }, &hasher)?;
///
///         Ok(())
///     }
/// }
/// ```
///
/// A blocking type lists nothing it spawns:
///
/// ```compile_fail
/// use aethereal_actor::{Fault, actor};
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.hasher")]
/// struct Hasher;
///
/// #[actor(blocking, spawns(Hasher))]
/// impl Hasher {
///     fn begin(hasher: Hasher) -> Result<Self, Fault> {
///         Ok(hasher)
///     }
/// }
/// ```
///
/// and a deadline is a blocking type's alone:
///
/// ```compile_fail
/// use aethereal_actor::{Fault, actor};
/// use aethereal_data::Plain;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.hasher")]
/// struct Hasher;
///
/// #[actor(deadline_millis = 250)]
/// impl Hasher {
///     fn begin(hasher: Hasher) -> Result<Self, Fault> {
///         Ok(hasher)
///     }
/// }
/// ```
///
/// Only a blocking child is asked to stop:
///
/// ```compile_fail,E0271
/// use aethereal_actor::{ActorRef, Fault, Turn, actor};
/// use aethereal_data::{Bound, Plain};
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.stop")]
/// struct Stop;
///
/// #[derive(Plain)]
/// #[kind(name = "aether.doc.clerk")]
/// struct Clerk;
///
/// #[actor]
/// impl Clerk {
///     fn begin(clerk: Clerk) -> Result<Self, Fault> {
///         Ok(clerk)
///     }
/// }
///
/// #[derive(Bound)]
/// #[kind(name = "aether.doc.office")]
/// struct Office {
///     clerk: ActorRef<Clerk>,
/// }
///
/// #[actor]
/// impl Office {
///     fn begin(office: Office) -> Result<Self, Fault> {
///         Ok(office)
///     }
///
///     #[tell]
///     fn stop(&mut self, _: Stop, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
///         turn.interrupt(self.clerk)?;
///
///         Ok(())
///     }
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocking {}

impl sealed::Sealed for SyncTurn {}
impl sealed::Sealed for Blocking {}

impl TurnMode for SyncTurn {
    const BLOCKING: bool = false;
}

impl TurnMode for Blocking {
    const BLOCKING: bool = true;
}

/// A blocking actor's turn, through a handler whose guard `F` checked the sender (ADR-0058, ADR-0072).
pub type BlockingTurn<'a, Me, F = Anyone> = Turn<'a, Me, F, Blocking>;

/// What a parent sends its blocking child through [`Doing::interrupt`](super::Doing::interrupt): an ask to stop the turn
/// it has in flight, which the engine reads where the child's mail arrives and its code is never handed (ADR-0072).
#[derive(Debug, Clone, Copy, PartialEq, Eq, aethereal_data::Plain)]
#[kind(name = "aether.actor.interrupt")]
pub struct Interrupt;
