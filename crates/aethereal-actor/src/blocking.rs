//! What the engine shows of its blocking actors between steps: each turn in flight, and each request an actor waits
//! on another for, the edges of the graph of who waits on whom (ADR-0072).
//!
//! Both are plain values read off the engine, for a tool or a test to attribute a stall or a cascade of failures to
//! where it began; nothing an actor's turn reads. Beside them is what asks a blocking turn to stop, as its code and the
//! host that runs it read it ([`Cancels`]).

use crate::{Seated, Time};
use aethereal_data::ActorPath;
use alloc::boxed::Box;

/// What asks one blocking turn to stop, as its code and the host that runs it read it (ADR-0072): the engine's token
/// natively, or the call out to its host that reads that token in a guest. A sync turn has none, so nothing on its
/// path reads one.
pub trait Cancels {
    /// Whether the turn has been asked to stop.
    fn is_cancelled(&self) -> bool;

    /// Registers `hook`, what stops the turn's code apart from it, as a host that traps a guest's instance does, to
    /// run once as the turn is asked to stop: at once, on this thread, when it has been already.
    fn on_cancel(&self, hook: Box<dyn FnOnce() + Send>);
}

/// A [`Cancels`] that never asks a run to stop: used by standalone callers and unit tests outside a blocking turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Uncancellable;

impl Cancels for Uncancellable {
    fn is_cancelled(&self) -> bool {
        false
    }

    fn on_cancel(&self, _hook: Box<dyn FnOnce() + Send>) {}
}

/// A blocking actor's turn in flight, as the engine sees it between steps (ADR-0072).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InFlightBlocking {
    /// Where the actor stands.
    pub actor: ActorPath,
    /// The actor, and the seat it sits in.
    pub seat: Seated,
    /// The time of the step its turn left in.
    pub started_at: Time,
    /// How long it has been in flight, as of the last step's time.
    pub elapsed_nanos: u64,
    /// When the engine asks it to stop and ends it: none for a type that sets no deadline.
    pub deadline: Option<Time>,
    /// How many items wait for it behind the turn in flight.
    pub inbox_depth: usize,
    /// Whether it has been asked to stop: by its parent, or by its deadline.
    pub cancelled: bool,
}

/// A request one actor waits on another to answer, which the other holds: one edge of the graph of who waits on whom
/// (ADR-0017, ADR-0072).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingAsk {
    /// Where the asker stands.
    pub asker: ActorPath,
    /// Where the actor that holds the request stands.
    pub target: ActorPath,
    /// The asker's count of the request, which with the asker names it.
    pub request: u64,
    /// The actor that holds it, and its seat.
    pub held_by: Seated,
}
