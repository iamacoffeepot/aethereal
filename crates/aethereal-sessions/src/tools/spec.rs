//! What the sessions' tools take and answer: the capability's own asks, which its crate builds with no tools.

use super::{Entered, Hibernation, Read};
use crate::{
    Archive, Hibernate, Interrupt, ListSessions, NewSession, ReadTranscript, Say, SessionRow, SessionsListed, Wake,
};
use aethereal_tools::{Done, ToolSpec};

impl ToolSpec for NewSession {
    const NAME: &'static str = "new_session";
    const DOC: &'static str = "Opens a new Claude session in a container of its own on the hub's machine, and \
        answers once Claude Code runs in it, its start script having readied its work tree: its number, which every \
        other session tool names it by. The name is only shown. Refused when as many sessions are awake as may, \
        naming the awake ones: hibernate one first; and when its start fails, saying why, the session then \
        hibernating and listed so, holding any line said to it meanwhile, until a line or `wake_session` starts it \
        again. `effort` is the effort its Claude Code spends on each turn, kept for its every run: left out for the \
        hub's setting `sessions.effort`, and Claude Code's own default when that names none.";
    type Input = Self;
    type Output = SessionRow;
}

impl ToolSpec for Say {
    const NAME: &'static str = "message_session";
    const DOC: &'static str = "Says a line to a session, as a user's message. A line said while a turn runs is taken \
        after it, in order; a hibernating session is woken, unless as many are awake as may, which refuses it naming \
        them. Answers the number of the transcript's entry the line is.";
    type Input = Self;
    type Output = Entered;
}

impl ToolSpec for ReadTranscript {
    const NAME: &'static str = "read_session";
    const DOC: &'static str = "Reads a session's transcript: every event Claude wrote, every line said to it and who \
        said it, and what the hub did with its container. Any session reads, hibernating and archived ones too. \
        Answers the latest entries, in order, and `last`, the number of the transcript's last. Go back with `before` \
        at the number of the first entry answered; read on from an entry with `after` at its number, 0 for the start. \
        Answers at most `most` entries (50 when left out, 200 at most) and at most 65536 bytes of them, or one entry \
        alone that is larger.";
    type Input = Self;
    type Output = Read;
}

impl ToolSpec for ListSessions {
    const NAME: &'static str = "list_sessions";
    const DOC: &'static str = "Lists sessions, the newest first, up to `limit` (20 when left out), after passing over \
        `skip` of them, and says how many more there are after those as `omitted`. `show` is `Current` for those not \
        archived (when left out), `Awake`, `Archived`, or `All`. Each is its number, name, its conversation's state, \
        its container's state, when its transcript last grew on the hub's clock, and how many of its asks wait. Also \
        answers the hub's time as it listed them, how many may be awake at once, and any container carrying the hub's \
        label that the hub has no record of.";
    type Input = Self;
    type Output = SessionsListed;
}

impl ToolSpec for Interrupt {
    const NAME: &'static str = "interrupt_session";
    const DOC: &'static str = "Interrupts the turn a session runs. The session carries on and takes the next line.";
    type Input = Self;
    type Output = Entered;
}

impl ToolSpec for Hibernate {
    const NAME: &'static str = "hibernate_session";
    const DOC: &'static str = "Hibernates a session now, as one idle a while is: it is told it will be compacted and \
        hibernated, so it writes down its loose threads, then compacted, and its container stopped and removed. Its \
        conversation, transcript, and home are kept, and a line or `wake_session` wakes it. Refused while a turn or \
        a background task runs in it, or a turn waits on the owner's answer to an ask: interrupt or answer it first; \
        and while it is being compacted, by its owner or Claude Code: ask again once the compaction ends. Answers \
        whether it is winding down or hibernates already.";
    type Input = Self;
    type Output = Hibernation;
}

impl ToolSpec for Wake {
    const NAME: &'static str = "wake_session";
    const DOC: &'static str = "Wakes a hibernating session in a new container on its home, which resumes its \
        conversation, and answers once Claude Code runs in it, as `new_session` does. Refused when as many sessions \
        are awake as may, naming the awake ones: hibernate one first; and when its start fails, saying why, the \
        session then hibernating and listed so, holding the lines said to it, until it is started again.";
    type Input = Self;
    type Output = SessionRow;
}

impl ToolSpec for Archive {
    const NAME: &'static str = "archive_session";
    const DOC: &'static str = "Archives a session: its container is stopped and removed, and its transcript and home \
        are kept. An archived session never wakes again, and still reads.";
    type Input = Self;
    type Output = Done;
}
