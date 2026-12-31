//! The sessions' tools (ADR-0057): the hub's caller opens a session, says a line to it, reads its transcript, lists
//! the sessions, interrupts a turn, hibernates or wakes a session, and archives one, each the capability's own ask.
//! Each is named as a verb and its noun, never a bare common word.

mod spec;
#[cfg(test)]
mod tests;

use crate::{
    Archive, Archived, Hibernate, Hibernated, Interrupt, Interrupted, ListSessions, NewSession, Numbered, Opened,
    ReadTranscript, Said, Say, SessionRow, Sessions, SessionsListed, Transcribed, Wake,
};
use aethereal_actor::{Answered, Anywhere, Fault, Reply, Turn, actor, path};
use aethereal_data::{Plain, Str, text};
use aethereal_tools::{Call, Called, Caller, Done, ForwardedCall, ToolResponse, tools};

/// The most bytes reading an input may take: a line said may be long.
const INPUT_BYTES: usize = 1 << 20;

/// What the tools are made from: nothing.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.sessions.sessions_tools_config")]
pub struct SessionsToolsConfig;

/// What `message_session` and `interrupt_session` answer: the number of the transcript's entry they made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.sessions.entered")]
pub struct Entered {
    pub number: u64,
}

/// What `read_session` answers: the entries, in order, and the number of the transcript's last.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.sessions.read")]
pub struct Read {
    pub entries: Vec<Numbered>,
    pub last: u64,
}

/// What `hibernate_session` answers: where the session stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.sessions.hibernation")]
pub enum Hibernation {
    /// It is being wound down: told, compacted, and its container stopped. `list_sessions` lists it hibernating once it
    /// is.
    WindingDown,
    /// It hibernates already.
    Hibernating,
}

/// The sessions' eight tools for the hub's caller (ADR-0057), served by one worker: each takes the capability's own ask
/// as its input, and answers what it answers, a refusal as text the caller reads.
#[derive(Debug, Plain)]
#[kind(name = "aether.sessions.sessions_tools")]
pub struct SessionsTools;

#[actor(parent = Anywhere, depends(Sessions))]
impl SessionsTools {
    fn begin(_: SessionsToolsConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    /// Serves the owner's call, and refuses any other caller every tool: the sessions are the owner's to open, speak
    /// to, and end, and a session that drove another would be a pipeline of sessions, which the hub is not built for
    /// (ADR-0057). A scoped caller is not the owner either.
    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let refusal = match call.caller {
            Caller::Owner => return self.dispatch_tool(&call, turn),
            Caller::Session { .. } => text!("the session tools are the owner's, not a session's"),
            Caller::Scoped { .. } => text!("the session tools are the owner's, not a scoped caller's"),
        };

        Ok(Reply::Now(Called::Refused(refusal)))
    }

    /// The sessions' answer to a call, answered to whoever called, as its tool's output or why it was refused.
    #[answer(Opened, Said, Transcribed, SessionsListed, Interrupted, Hibernated, Archived)]
    fn answered<A: Answers>(
        &mut self,
        (answered, call): (Answered<A>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(answer) => answer.output(),
            Answered::No(why) => Err(text!("the sessions did not answer: {why:?}")),
        };

        call.answer(turn, output)
    }
}

#[tools(host, flagged, async)]
impl SessionsTools {
    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn new_session(new: NewSession, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Sessions>(()), &new)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn message_session(say: Say, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Sessions>(()), &say)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn read_session(read: ReadTranscript, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Sessions>(()), &read)
    }

    #[tool(spec, json, input_bytes = INPUT_BYTES)]
    fn list_sessions(list: ListSessions, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Sessions>(()), &list)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn interrupt_session(interrupt: Interrupt, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Sessions>(()), &interrupt)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn hibernate_session(hibernate: Hibernate, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Sessions>(()), &hibernate)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn wake_session(wake: Wake, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Sessions>(()), &wake)
    }

    #[tool(spec, input_bytes = INPUT_BYTES)]
    fn archive_session(archive: Archive, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path::<Sessions>(()), &archive)
    }
}

/// An answer of the capability's, as a tool's output: a value, or a refusal.
trait Answers: Sized {
    /// What its tool answers with.
    type Output: ToolResponse;

    /// Its tool's output, or what the refusal it is says.
    fn output(self) -> Result<Self::Output, Str>;
}

impl Answers for Opened {
    type Output = SessionRow;

    fn output(self) -> Result<SessionRow, Str> {
        match self {
            Self::Open(session) => Ok(session),
            Self::Refused(why) => Err(text!("{why}")),
        }
    }
}

impl Answers for Said {
    type Output = Entered;

    fn output(self) -> Result<Entered, Str> {
        match self {
            Self::Taken { number } => Ok(Entered { number }),
            Self::Refused(why) => Err(text!("{why}")),
        }
    }
}

impl Answers for Transcribed {
    type Output = Read;

    fn output(self) -> Result<Read, Str> {
        match self {
            Self::Entries { entries, last } => Ok(Read { entries, last }),
            Self::Refused(why) => Err(text!("{why}")),
        }
    }
}

impl Answers for SessionsListed {
    type Output = Self;

    fn output(self) -> Result<Self, Str> {
        Ok(self)
    }
}

impl Answers for Interrupted {
    type Output = Entered;

    fn output(self) -> Result<Entered, Str> {
        match self {
            Self::Sent { number } => Ok(Entered { number }),
            Self::Refused(why) => Err(text!("{why}")),
        }
    }
}

impl Answers for Hibernated {
    type Output = Hibernation;

    fn output(self) -> Result<Hibernation, Str> {
        match self {
            Self::WindingDown => Ok(Hibernation::WindingDown),
            Self::Hibernating => Ok(Hibernation::Hibernating),
            Self::Refused(why) => Err(text!("{why}")),
        }
    }
}

impl Answers for Archived {
    type Output = Done;

    fn output(self) -> Result<Done, Str> {
        match self {
            Self::Done => Ok(Done {}),
            Self::Refused(why) => Err(text!("{why}")),
        }
    }
}
