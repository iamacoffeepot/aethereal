//! What crosses the link: each frame one plain kind's bytes, in a `LengthPrefixed` frame (ADR-0038).

use crate::{TicketActionWire, TicketEventWire, Token};
use aethereal_actor::{Due, Time, Turn};
use aethereal_data::{Budget, DecodeError, EncodeError, Plain, from_bytes, to_bytes};
use aethereal_sessions::{Chat, Numbered, SessionRow};
use aethereal_tools::{Called, Caller, ToolSheet};
use core::time::Duration;

/// The revision of the link this crate speaks. A change to [`Up`] or [`Down`] that an older side would misread is the
/// next. `2` brought [`Down::Call`]'s `within`, the time a call has left (ADR-0041), which a side of `1` misreads. `3`
/// brought [`Outcome::Image`] and each sheet's `Output` (ADR-0043), which a side of `2` misreads. `4` brought the chat
/// frames of trusted engines (ADR-0057), which a side of `3` misreads. `5` brought each session's row, its
/// conversation's state and its container's apart, with the time it was sent, and [`Down::Declined`] (ADR-0057), which
/// a side of `4` misreads. `6` brought [`Up::Hibernate`] and [`Up::Wake`], and a refusal past the most awake naming the
/// awake sessions (ADR-0057), which a side of `5` misreads. `7` brought a row's container whose last start failed,
/// saying why and how many lines it holds, the refusals of a start the hub's repository cannot serve and of a bootstrap
/// container that did not exit 0, and a transcript's note of a run's bootstrap container starting (ADR-0057), which a
/// side of `6` misreads. `8` brought [`Down::Call`]'s `caller`, and [`Up::Grant`] and [`Up::Revoke`] (ADR-0057), which
/// a side of `7` misreads. `9` brought [`Up::Hello`]'s optional `build`, which a side of `8` misreads. `10` brought
/// [`Up::Ticket`] and [`Down::Ticket`] for visual tickets, which a side of `9` misreads.
pub const REVISION: u32 = 10;

/// The port a hub listens for engines on, and an engine dials, unless set otherwise.
pub const PORT: u16 = 8892;

/// A frame from an engine to its hub.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.link.up")]
pub enum Up {
    /// The first frame of a connection: the revision the engine speaks, the name the hub shows the agent beside it,
    /// which is not an identity, the token the hub minted for it, which is (ADR-0040), and the build identifier the
    /// program gave if any (such as a git commit).
    Hello { revision: u32, name: String, token: Token, build: Option<String> },
    /// Every tool the engine holds, and the revision of the set: a count the engine raises with each change.
    Sheets { revision: u64, tools: Vec<ToolSheet> },
    /// What the hub's call `call` came to.
    Called { call: u64, called: Outcome },
    /// A line the owner typed in chat mode, to the session `session` (ADR-0057).
    Say { session: u32, text: String },
    /// A command the owner ran here in `!` mode, with `session`'s tab open, and what it printed: a line to the session,
    /// which starts a turn.
    Ran { session: u32, line: String, printed: String },
    /// The owner's answer to the ask numbered `ask`.
    Answer { ask: u64, allow: bool },
    /// Interrupt the session's running turn: the session carries on.
    Interrupt { session: u32 },
    /// A tab opened, to be shown every event of the session's transcript after `after`, then each as it comes.
    Open { session: u32, after: u64 },
    /// A tab closed.
    Close { session: u32 },
    /// A session made.
    New { name: String },
    /// A session archived: it never wakes again.
    Archive { session: u32 },
    /// A session wound down to hibernate, as an idle one is.
    Hibernate { session: u32 },
    /// A hibernating session woken.
    Wake { session: u32 },
    /// Grants `session` access to this trusted engine's tools and `place_modules` until revoked or the engine ends
    /// (ADR-0057).
    Grant { session: u32 },
    /// Revokes `session`'s grant to this trusted engine (ADR-0057).
    Revoke { session: u32 },
    /// Visual note action from a trusted engine's Paint & Tickets screen.
    Ticket(Box<TicketActionWire>),
}

impl Up {
    /// The chat this frame carries, or the frame itself when it is one of the link's tools (ADR-0057).
    ///
    /// # Errors
    ///
    /// The frame, when it carries no chat.
    pub fn into_chat(self) -> Result<Chat, Self> {
        match self {
            Self::Say { session, text } => Ok(Chat::Say { session, text }),
            Self::Ran { session, line, printed } => Ok(Chat::Ran { session, line, printed }),
            Self::Answer { ask, allow } => Ok(Chat::Answer { ask, allow }),
            Self::Interrupt { session } => Ok(Chat::Interrupt { session }),
            Self::Open { session, after } => Ok(Chat::Open { session, after }),
            Self::Close { session } => Ok(Chat::Close { session }),
            Self::New { name } => Ok(Chat::New { name }),
            Self::Archive { session } => Ok(Chat::Archive { session }),
            Self::Hibernate { session } => Ok(Chat::Hibernate { session }),
            Self::Wake { session } => Ok(Chat::Wake { session }),
            other @ (Self::Hello { .. }
            | Self::Sheets { .. }
            | Self::Called { .. }
            | Self::Grant { .. }
            | Self::Revoke { .. }
            | Self::Ticket(_)) => Err(other),
        }
    }
}

/// The frame that carries `chat` up (ADR-0057).
impl From<Chat> for Up {
    fn from(chat: Chat) -> Self {
        match chat {
            Chat::Say { session, text } => Self::Say { session, text },
            Chat::Ran { session, line, printed } => Self::Ran { session, line, printed },
            Chat::Answer { ask, allow } => Self::Answer { ask, allow },
            Chat::Interrupt { session } => Self::Interrupt { session },
            Chat::Open { session, after } => Self::Open { session, after },
            Chat::Close { session } => Self::Close { session },
            Chat::New { name } => Self::New { name },
            Chat::Archive { session } => Self::Archive { session },
            Chat::Hibernate { session } => Self::Hibernate { session },
            Chat::Wake { session } => Self::Wake { session },
        }
    }
}

/// What a call came to, its output's bytes inline: as a frame carries a [`Called`], since a frame crosses to another
/// engine, where a blob does not (ADR-0042), and as the hub's tools build one before its output is put.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.outcome")]
pub enum Outcome {
    /// The bytes of a value of the tool's output schema.
    Output(Vec<u8>),
    /// A PNG's bytes, and the text the agent reads beside it (ADR-0043).
    Image { png: Vec<u8>, text: String },
    /// The tool could not do it, and says why, for the agent to read.
    Refused(String),
}

impl Outcome {
    /// `called`, its output read in `turn` and copied in, to write into a frame.
    #[must_use]
    pub fn of<A>(called: Called, turn: &Turn<'_, A>) -> Self {
        match called {
            Called::Output(bytes) => Self::Output(turn.read(&bytes).to_vec()),
            Called::Image { png, text } => Self::Image { png: turn.read(&png).to_vec(), text },
            Called::Refused(why) => Self::Refused(why),
        }
    }

    /// This as a [`Called`], its output put in `turn`: refused when the engine has no room to hold it.
    pub fn into_called<A>(self, turn: &mut Turn<'_, A>) -> Called {
        match self {
            Self::Output(bytes) => Called::output(turn, bytes),
            Self::Image { png, text } => Called::image(turn, png, text),
            Self::Refused(why) => Called::Refused(why),
        }
    }
}

/// A frame from a hub to an engine.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.link.down")]
pub enum Down {
    /// The hub refused the engine's `Hello`, saying why. The hub then hangs up.
    Refused(Refusal),
    /// A call of `tool`, numbered by the hub, with `input` bytes of its input schema in the set of `revision`, the one
    /// the hub converted it with, the time it has left (ADR-0041), and who called it (ADR-0057).
    Call { call: u64, revision: u64, tool: String, input: Vec<u8>, within: Within, caller: Caller },
    /// Every session as a row: sent whole as a trusted engine links, and on every change (ADR-0057). Each row's time is
    /// on the hub's clock, and `now` is the hub's time as it wrote the frame, so the engine reads each on its own, as
    /// two engines' clocks are their own.
    Sessions { list: Vec<SessionRow>, now: Time },
    /// Events of `session`'s transcript, for a tab open: the backlog first, then each as it comes.
    Show { session: u32, events: Vec<Numbered> },
    /// Something in `session` waits for the owner's answer, numbered `ask`, and says `what`.
    Ask { ask: u64, session: u32, what: String },
    /// A chat frame of this engine's that the hub could not do, and why: the refusal its tools would answer.
    Declined { chat: Chat, why: aethereal_sessions::Refusal },
    /// Visual note update from the hub to a trusted engine.
    Ticket(Box<TicketEventWire>),
}

/// The time a call has left when the hub writes it (ADR-0041). Two engines' clocks are their own, so a deadline
/// crosses the link as a span: the hub writes what is left before its call's deadline, and the engine stops waiting for
/// its tool once that much has passed since it read the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.within")]
pub enum Within {
    /// No time at all: its asker waits until it is answered.
    Unbounded,
    /// This many milliseconds, rounded down, so the engine never waits past the hub's deadline.
    Millis(u64),
}

impl Within {
    /// The time left at `now` before `due`: none once it has come, and unbounded for a request never due.
    #[must_use]
    pub fn left(due: Due, now: Time) -> Self {
        match due {
            Due::Never => Self::Unbounded,
            Due::Before(before) => {
                Self::Millis(u64::try_from(before.saturating_duration_since(now).as_millis()).unwrap_or(u64::MAX))
            }
        }
    }

    /// The deadline on this engine's clock of a call read at `now` with this time left.
    #[must_use]
    pub fn due(self, now: Time) -> Due {
        match self {
            Self::Unbounded => Due::Never,
            Self::Millis(millis) => Due::Before(now + Duration::from_millis(millis)),
        }
    }
}

/// Why a hub refused an engine's `Hello`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.link.refusal")]
pub enum Refusal {
    /// The engine's revision is not one the hub speaks: `revision` is the one it does.
    Revision { revision: u32 },
    /// The hub holds no such token: it never minted it, it expired, or a `Hello` brought it already (ADR-0040).
    Token,
}

/// The bytes a frame's decode may allocate for each byte of the frame: a list is charged its elements' size whole,
/// which can be many times the bytes each was written in.
const ALLOCATED_PER_BYTE: usize = 64;

/// A frame as written, or that it would not fit in one.
pub enum Written {
    /// Its bytes, within the limit.
    Fits(Vec<u8>),
    /// Its bytes are past the limit.
    TooLarge,
}

/// `frame` written, when its bytes are at most `most_bytes`.
pub fn written<T: Plain>(frame: &T, most_bytes: u32) -> Result<Written, EncodeError> {
    let bytes = to_bytes(frame)?;
    let most = usize::try_from(most_bytes).unwrap_or(usize::MAX);
    let fits = bytes.len() <= most;
    let written = if fits {
        Written::Fits(bytes)
    } else {
        Written::TooLarge
    };

    Ok(written)
}

/// The frame `bytes` hold, read within the budget a frame of `most_bytes` is allowed.
pub fn read<T: Plain>(bytes: &[u8], most_bytes: u32) -> Result<T, DecodeError> {
    let most = usize::try_from(most_bytes).unwrap_or(usize::MAX);

    from_bytes(bytes, &mut Budget::new(most.saturating_mul(ALLOCATED_PER_BYTE)))
}

#[cfg(test)]
mod tests {
    use super::Within;
    use aethereal_actor::{Due, Time};

    #[test]
    fn the_time_left_is_rounded_down_and_none_once_the_deadline_has_passed() {
        // Catches the time left rounded up, so an engine would wait past the hub's deadline, and a deadline already
        // passed written as a span that wraps around to centuries.
        let now = Time::from_nanos(5_000_000);

        assert_eq!(Within::left(Due::Before(Time::from_nanos(6_999_999)), now), Within::Millis(1));
        assert_eq!(Within::left(Due::Before(Time::from_nanos(1)), now), Within::Millis(0));
        assert_eq!(Within::left(Due::Never, now), Within::Unbounded);
    }
}
