//! A call its worker answers with what another actor answers it (ADR-0017, ADR-0037).

use crate::{Called, ToolResponse};
use aethereal_actor::{Actors, Askable, Fault, Held, Reachable, Reply, Seated, Turn};
use aethereal_data::{Bound, Encode, Kind, Str};

/// A call its worker holds while it asks another actor for what answers it: the context of that ask.
///
/// It is to a call what [`Forwarded`](aethereal_actor::Forwarded) is to a request whose answer is handed on as it
/// comes: a call is answered [`Called`], which its worker makes of what the other actor answered.
///
/// An actor handles each kind of answer once, with one kind of context, so a worker keeps this one for every ask it
/// makes: which ask was answered is told by the kind of the answer.
///
/// The call is held nowhere else, so a worker keeps nothing of it in its state, and a call whose ask is let go of is
/// answered that it went unanswered. It holds nothing of what the caller wrote: a context is read back within the
/// engine's `read_limit`, and one past it fails the worker's turn, so a worker that needs a call's text once its ask is
/// answered keeps that text in its state.
#[derive(Debug, Bound)]
#[kind(name = "aether.tools.forwarded_call")]
pub struct ForwardedCall {
    held: Held<Called>,
}

impl ForwardedCall {
    /// Holds the call `turn` handles and asks `mail` of `target` for it, due when the call is: what the call's handler
    /// returns.
    ///
    /// # Errors
    ///
    /// Why `mail` could not be written.
    pub fn ask<Me, R, K, I>(turn: &mut Turn<'_, Me>, target: R, mail: &K) -> Result<Reply<Called>, Fault>
    where
        R: Reachable<Me, At = Seated>,
        R::Through: Askable<Me, K, Self, I>,
        K: Kind + Encode<Actors>,
    {
        let (held, later) = turn.hold();
        turn.to(target).ask(mail, &Self { held })?;

        Ok(Reply::Later(later))
    }

    /// Answers the call with `output`, a value of its tool's output, or refuses it for the reason given.
    ///
    /// # Errors
    ///
    /// Why the output could not be written.
    pub fn answer<Me, O: ToolResponse>(self, turn: &mut Turn<'_, Me>, output: Result<O, Str>) -> Result<(), Fault> {
        let called = match output {
            Ok(output) => output.into_called(turn)?,
            Err(why) => Called::Refused(why),
        };

        self.answer_called(turn, &called)
    }

    /// Answers the call with `called`: for a worker whose output is a blob it already holds, or one of several kinds.
    ///
    /// # Errors
    ///
    /// Why it could not be written.
    pub fn answer_called<Me>(self, turn: &mut Turn<'_, Me>, called: &Called) -> Result<(), Fault> {
        turn.answer(self.held, called)?;

        Ok(())
    }
}
