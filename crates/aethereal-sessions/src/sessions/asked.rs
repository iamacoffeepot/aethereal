//! What the capability is asked (ADR-0057): a session opened, a line said, a transcript read, the sessions listed, a
//! turn interrupted, a session hibernated or woken, and a session archived. Any session reads in full from the
//! transcript it holds, with no container, whether it is awake, hibernating, or archived.

use super::asks::{
    Archive, Archived, AwakeSession, DEFAULT_LISTED, DEFAULT_READ, Hibernate, Hibernated, Interrupt, Interrupted,
    ListSessions, Listed, MOST_READ, NewSession, Opened, READ_BYTES, ReadTranscript, Refusal, Refuses, Said, Say,
    SessionsShown, Transcribed, Wake,
};
use super::chat::Chat;
use super::effort::Effort;
use super::row::State;
use super::saves::Indexed;
use super::session::{Activity, Life, Session, Then};
use super::transcript::{Ended, Entry, Speaker, is_command};
use super::{Phase, Sessions};
use aethereal_actor::{Actors, Fault, Held, Later, Turn};
use aethereal_data::{Bound, Encode, Kind, Str};
use core::fmt::Write as _;

/// An ask the capability holds until it has found its sessions' containers, and answers once it has.
#[derive(Bound)]
pub(super) enum Waiting {
    New {
        held: Held<Opened>,
        name: Str,
        effort: Option<Effort>,
    },
    Say {
        held: Held<Said>,
        session: u32,
        text: Str,
    },
    Read {
        held: Held<Transcribed>,
        read: ReadTranscript,
    },
    Interrupt {
        held: Held<Interrupted>,
        session: u32,
    },
    Hibernate {
        held: Held<Hibernated>,
        session: u32,
    },
    Wake {
        held: Held<Opened>,
        session: u32,
    },
    Archive {
        held: Held<Archived>,
        session: u32,
    },
    /// What the owner did at the trusted engine `engine` (ADR-0057), which is answered only when it cannot be done.
    Chat {
        engine: u32,
        chat: Chat,
    },
}

/// Who waits on what an ask comes to: a caller of the capability, answered with it, or the trusted engine `engine`
/// whose chat frame `chat` it was, which is declined when it is refused and told nothing otherwise, as the session list
/// shows it what came of it.
#[derive(Bound)]
pub(super) enum Asker<A> {
    Caller(Held<A>),
    Engine { engine: u32, chat: Chat },
}

impl Sessions {
    /// A new session, numbered after every other, its first container started: answered once it runs.
    pub(super) fn handle_new_session(
        &mut self,
        new: NewSession,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<Opened>, Fault> {
        let (held, later) = turn.hold();
        self.take(turn, Waiting::New { held, name: new.name, effort: new.effort })?;

        Ok(later)
    }

    /// A line for a session: written to it in order, a turn running or not; a hibernating session is woken first.
    pub(super) fn handle_say(&mut self, say: Say, turn: &mut Turn<'_, Self>) -> Result<Later<Said>, Fault> {
        let (held, later) = turn.hold();
        self.take(turn, Waiting::Say { held, session: say.session, text: say.text })?;

        Ok(later)
    }

    pub(super) fn handle_read_transcript(
        &mut self,
        read: ReadTranscript,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<Transcribed>, Fault> {
        let (held, later) = turn.hold();
        self.take(turn, Waiting::Read { held, read })?;

        Ok(later)
    }

    #[allow(clippy::unnecessary_wraps, reason = "a handler's body, it takes and answers what its handler does")]
    pub(super) fn handle_list_sessions(&mut self, list: ListSessions, turn: &Turn<'_, Self>) -> Result<Listed, Fault> {
        let show = list.show.unwrap_or_default();
        let limit = usize::try_from(list.limit.unwrap_or(DEFAULT_LISTED)).unwrap_or(usize::MAX);
        let skip = usize::try_from(list.skip.unwrap_or(0)).unwrap_or(usize::MAX);
        let shown: Vec<u32> = self
            .held
            .iter()
            .rev()
            .filter(|(_, held)| match show {
                SessionsShown::Current => !held.is_archived(),
                SessionsShown::Awake => held.counts(),
                SessionsShown::Archived => held.is_archived(),
                SessionsShown::All => true,
            })
            .map(|(&session, _)| session)
            .skip(skip)
            .collect();
        let sessions = shown.iter().take(limit).filter_map(|&session| self.row(session)).collect();
        let omitted = u32::try_from(shown.len().saturating_sub(limit)).unwrap_or(u32::MAX);
        let most_running = self.settings.most_running;

        Ok(Listed { sessions, omitted, now: turn.now(), most_running, strays: self.strays.clone() })
    }

    /// The session's running turn interrupted, through the control request Claude Code reads on its stdin.
    #[allow(clippy::needless_pass_by_value, reason = "a handler's body, it takes and answers what its handler does")]
    pub(super) fn handle_interrupt(
        &mut self,
        interrupt: Interrupt,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<Interrupted>, Fault> {
        let (held, later) = turn.hold();
        self.take(turn, Waiting::Interrupt { held, session: interrupt.session })?;

        Ok(later)
    }

    /// The session wound down to hibernate, as an idle one is: answered as it stands once its wind-down has begun.
    #[allow(clippy::needless_pass_by_value, reason = "a handler's body, it takes and answers what its handler does")]
    pub(super) fn handle_hibernate(
        &mut self,
        hibernate: Hibernate,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<Hibernated>, Fault> {
        let (held, later) = turn.hold();
        self.take(turn, Waiting::Hibernate { held, session: hibernate.session })?;

        Ok(later)
    }

    /// The session woken in a new container on its home: answered once it runs, or why not.
    #[allow(clippy::needless_pass_by_value, reason = "a handler's body, it takes and answers what its handler does")]
    pub(super) fn handle_wake(&mut self, wake: Wake, turn: &mut Turn<'_, Self>) -> Result<Later<Opened>, Fault> {
        let (held, later) = turn.hold();
        self.take(turn, Waiting::Wake { held, session: wake.session })?;

        Ok(later)
    }

    /// The session archived: its container stopped and removed, its transcript and home kept. Answered once no
    /// container of it is left.
    #[allow(clippy::needless_pass_by_value, reason = "a handler's body, it takes and answers what its handler does")]
    pub(super) fn handle_archive(
        &mut self,
        archive: Archive,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<Archived>, Fault> {
        let (held, later) = turn.hold();
        self.take(turn, Waiting::Archive { held, session: archive.session })?;

        Ok(later)
    }
}

impl Sessions {
    /// Answers `waiting`, or holds it until the capability has found its sessions' containers.
    pub(super) fn take(&mut self, turn: &mut Turn<'_, Self>, waiting: Waiting) -> Result<(), Fault> {
        match &mut self.phase {
            Phase::Indexing { waiting: held }
            | Phase::Reading { waiting: held, .. }
            | Phase::Listing { waiting: held, .. }
            | Phase::Admitting { waiting: held, .. } => {
                held.push(waiting);
                return Ok(());
            }
            Phase::Ready { .. } => {}
        }
        match waiting {
            Waiting::New { held, name, effort } => self.open(turn, Asker::Caller(held), name, effort)?,
            Waiting::Say { held, session, text } => {
                let said = self.say(turn, session, Speaker::Caller, text)?;
                turn.answer(held, &said)?;
            }
            Waiting::Read { held, read } => turn.answer(held, &self.read(&read))?,
            Waiting::Interrupt { held, session } => {
                let interrupted = self.interrupt(turn, session, Speaker::Caller)?;
                turn.answer(held, &interrupted)?;
            }
            Waiting::Hibernate { held, session } => {
                let hibernated = self.hibernate(turn, session)?;
                turn.answer(held, &hibernated)?;
            }
            Waiting::Wake { held, session } => self.wake(turn, Asker::Caller(held), session)?,
            Waiting::Archive { held, session } => self.archive(turn, Asker::Caller(held), session)?,
            Waiting::Chat { engine, chat } => self.chat(turn, engine, chat)?,
        }

        self.flush(turn)
    }

    /// Opens a session named `name`, its Claude Code spending `effort` on each turn, none for the settings', numbered
    /// after every other, its first container started: `opener` is answered once it runs, or why not.
    pub(super) fn open(
        &mut self,
        turn: &mut Turn<'_, Self>,
        opener: Asker<Opened>,
        name: Str,
        effort: Option<Effort>,
    ) -> Result<(), Fault> {
        if let Err(why) = self.may_start() {
            return self.reply(turn, opener, &Opened::Refused(why));
        }
        let session = self.held.keys().next_back().map_or(1, |last| last + 1);
        self.held.insert(session, Session::new(name, effort, opener));
        self.indexed = Indexed::Changed;
        self.start(session);

        Ok(())
    }

    /// The entries `read` asks for, from the transcript held, whatever the session stands as.
    fn read(&self, read: &ReadTranscript) -> Transcribed {
        let ReadTranscript { session, after, before, most } = *read;
        let Some(held) = self.held.get(&session) else {
            return Transcribed::Refused(Refusal::NoSuchSession);
        };
        let most = usize::try_from(most.unwrap_or(DEFAULT_READ).min(MOST_READ)).unwrap_or(usize::MAX);
        let entries = held.transcript.page(after, before, most, READ_BYTES);

        Transcribed::Entries { entries, last: held.transcript.last() }
    }

    /// Interrupts `session`'s running turn, as `by` asked.
    pub(super) fn interrupt(
        &mut self,
        turn: &mut Turn<'_, Self>,
        session: u32,
        by: Speaker,
    ) -> Result<Interrupted, Fault> {
        let Some(held) = self.held.get(&session) else {
            return Ok(Interrupted::Refused(Refusal::NoSuchSession));
        };
        let is_running = matches!(held.life, Life::Running(_));
        if !is_running {
            return Ok(Interrupted::Refused(Refusal::NotRunning));
        }
        let number = self.note(turn, session, Entry::Interrupted { by });
        self.type_interrupt(turn, session, number)?;

        Ok(Interrupted::Sent { number })
    }

    /// Winds `session` down to hibernate, as an idle one is, or says why not: refused while a turn or a background task
    /// runs in it, one waits on the owner's answer to an ask, or a compaction the hub did not ask for runs, so nothing
    /// is cut short or left unanswered; one winding down or hibernating already is answered as it stands.
    pub(super) fn hibernate(&mut self, turn: &mut Turn<'_, Self>, session: u32) -> Result<Hibernated, Fault> {
        let asking = self.chats.asking(session);
        let Some(held) = self.held.get(&session) else {
            return Ok(Hibernated::Refused(Refusal::NoSuchSession));
        };
        let hibernating = match &held.life {
            Life::Archived => Hibernating::Stands(Hibernated::Refused(Refusal::Archived)),
            Life::Starting { .. } | Life::Stopping { then: Then::Archive { .. }, .. } => {
                Hibernating::Stands(Hibernated::Refused(Refusal::Busy))
            }
            Life::Stopping { then: Then::Hibernate { .. }, .. } => Hibernating::Stands(Hibernated::WindingDown),
            Life::Hibernating { .. } => Hibernating::Stands(Hibernated::Hibernating),
            // A running session is refused in the state the list shows it in, so the two never disagree, save that
            // the hub's own wind-down, its notice listed working and its compaction compacting, stands as it is.
            Life::Running(running) => match held.state(asking) {
                State::Waiting => Hibernating::Stands(Hibernated::Refused(Refusal::Waiting)),
                _ if running.activity.winds_down() => Hibernating::Stands(Hibernated::WindingDown),
                State::Working => Hibernating::Stands(Hibernated::Refused(Refusal::Working)),
                State::Compacting => Hibernating::Stands(Hibernated::Refused(Refusal::Compacting)),
                State::Idle => Hibernating::Begins,
                State::Hibernating => Hibernating::Stands(Hibernated::Hibernating),
                State::Archived => Hibernating::Stands(Hibernated::Refused(Refusal::Archived)),
            },
        };

        match hibernating {
            Hibernating::Stands(hibernated) => Ok(hibernated),
            Hibernating::Begins => {
                self.wind_down(turn, session)?;
                Ok(Hibernated::WindingDown)
            }
        }
    }

    /// Wakes `session` in a new container on its home, answering `waker` once it runs, or why not: a hibernating
    /// session past the most awake is refused, naming the awake ones. One already waking, or being stopped to
    /// hibernate, wakes as it stands, and one awake is answered at once.
    pub(super) fn wake(&mut self, turn: &mut Turn<'_, Self>, waker: Asker<Opened>, session: u32) -> Result<(), Fault> {
        self.wake_lost(turn, session);
        let Some(held) = self.held.get_mut(&session) else {
            return self.reply(turn, waker, &Opened::Refused(Refusal::NoSuchSession));
        };
        match &mut held.life {
            Life::Archived => self.reply(turn, waker, &Opened::Refused(Refusal::Archived))?,
            Life::Stopping { then: Then::Archive { .. }, .. } => {
                self.reply(turn, waker, &Opened::Refused(Refusal::Busy))?;
            }
            Life::Starting { opening, .. } | Life::Stopping { then: Then::Hibernate { opening, .. }, .. } => {
                opening.push(waker);
            }
            Life::Running(_) => {
                let Some(row) = self.row(session) else {
                    return Ok(());
                };
                self.reply(turn, waker, &Opened::Open(row))?;
            }
            Life::Hibernating { .. } => match self.may_start() {
                Ok(()) => self.restart(session, vec![waker], Vec::new()),
                Err(why) => self.reply(turn, waker, &Opened::Refused(why))?,
            },
        }

        Ok(())
    }

    /// Archives `session`, answering `archiver` once no container of it is left.
    pub(super) fn archive(
        &mut self,
        turn: &mut Turn<'_, Self>,
        archiver: Asker<Archived>,
        session: u32,
    ) -> Result<(), Fault> {
        let Some(held) = self.held.get_mut(&session) else {
            return self.reply(turn, archiver, &Archived::Refused(Refusal::NoSuchSession));
        };
        match &mut held.life {
            Life::Archived => self.reply(turn, archiver, &Archived::Done)?,
            Life::Hibernating { .. } => {
                held.life = Life::Archived;
                self.dirty(session);
                self.reply(turn, archiver, &Archived::Done)?;
            }
            Life::Starting { .. } | Life::Stopping { then: Then::Hibernate { .. }, .. } => {
                self.reply(turn, archiver, &Archived::Refused(Refusal::Busy))?;
            }
            Life::Stopping { then: Then::Archive { archiving }, .. } => archiving.push(archiver),
            Life::Running(_) => {
                let then = Then::Archive { archiving: vec![archiver] };
                self.stop(turn, session, Ended::Archived, then)?;
            }
        }

        Ok(())
    }

    /// Answers `asker` with `answer`: a caller with it, and an engine, when it refuses, with the refusal, declined.
    pub(super) fn reply<A: Kind + Encode<Actors> + Refuses>(
        &self,
        turn: &mut Turn<'_, Self>,
        asker: Asker<A>,
        answer: &A,
    ) -> Result<(), Fault> {
        match asker {
            Asker::Caller(held) => turn.answer(held, answer)?,
            Asker::Engine { engine, chat } => self.decline(turn, engine, chat, answer)?,
        }

        Ok(())
    }

    /// Takes `text` for `session`, as `by` said it: noted as said, and written to the session tagged with the engine it
    /// was typed at.
    pub(super) fn say(
        &mut self,
        turn: &mut Turn<'_, Self>,
        session: u32,
        by: Speaker,
        text: Str,
    ) -> Result<Said, Fault> {
        let written = said(by, &text);

        self.take_line(turn, session, &written, Entry::Said { by, text })
    }

    /// Takes `line`, a command the owner ran in `!` mode at the trusted engine `engine`, and what it `printed`, for
    /// `session`: noted as run, and written to the session as a line of its own, which starts a turn, as Claude Code's
    /// own `!` does (ADR-0057: The console is the chat).
    pub(super) fn ran(
        &mut self,
        turn: &mut Turn<'_, Self>,
        session: u32,
        engine: u32,
        line: Str,
        printed: Str,
    ) -> Result<Said, Fault> {
        let written = ran(engine, &line, &printed);

        self.take_line(turn, session, &written, Entry::Ran { engine, line, printed })
    }

    /// Takes the line `entry` notes for `session`, `written` as the session reads it: noted, and written to the
    /// session's stdin, kept until its container is attached, or resuming it, as the session stands.
    fn take_line(
        &mut self,
        turn: &mut Turn<'_, Self>,
        session: u32,
        written: &str,
        entry: Entry,
    ) -> Result<Said, Fault> {
        self.wake_lost(turn, session);
        let Some(held) = self.held.get(&session) else {
            return Ok(Said::Refused(Refusal::NoSuchSession));
        };
        let taking = match &held.life {
            Life::Archived => Taking::Refused(Refusal::Archived),
            Life::Stopping { then: Then::Archive { .. }, .. } => Taking::Refused(Refusal::Busy),
            Life::Stopping { then: Then::Hibernate { .. }, .. } | Life::Starting { .. } => Taking::Kept,
            Life::Running(_) => Taking::Typed,
            Life::Hibernating { .. } => match self.may_start() {
                Ok(()) => Taking::Woken,
                Err(why) => Taking::Refused(why),
            },
        };
        if let Taking::Refused(why) = &taking {
            return Ok(Said::Refused(why.clone()));
        }
        let number = self.note(turn, session, entry);
        match taking {
            Taking::Kept => {
                if let Some(Life::Stopping { then: Then::Hibernate { lines, .. }, .. } | Life::Starting { lines, .. }) =
                    self.held.get_mut(&session).map(|held| &mut held.life)
                {
                    lines.push(number);
                }
            }
            Taking::Typed => {
                if let Some(Life::Running(running)) = self.held.get_mut(&session).map(|held| &mut held.life) {
                    running.activity.cancel(turn);
                    running.activity = Activity::Working;
                }
                self.type_line(turn, session, written)?;
            }
            Taking::Woken => self.restart(session, Vec::new(), vec![number]),
            Taking::Refused(_) => {}
        }

        Ok(Said::Taken { number })
    }
}

impl Sessions {
    /// Readies `session` to wake to the hub's line first, when its last container was lost and nothing has asked it to
    /// wake since: the line, the setting `lost`, is noted as the hub's and held as the first its next container is
    /// written, so it comes before any line of the owner's that wakes it, in the transcript as on its stdin. A session
    /// that hibernates lost is started at once to hold it, unless no more may wake, when nothing is done and the wake
    /// that asked is refused as it would be. Should that start fail, before Claude Code runs in its container, the line
    /// is held with the others it was to be written, for the next, and the session is no longer lost, so it is
    /// written once.
    fn wake_lost(&mut self, turn: &mut Turn<'_, Self>, session: u32) {
        let Some(held) = self.held.get(&session) else {
            return;
        };
        if !held.lost_unwoken() {
            return;
        }
        let may_wake = match &held.life {
            Life::Hibernating { .. } => self.may_start().is_ok(),
            Life::Starting { .. } | Life::Running(_) | Life::Stopping { .. } | Life::Archived => true,
        };
        if !may_wake {
            return;
        }
        let text = self.settings.lost.clone();
        let number = self.note(turn, session, Entry::Said { by: Speaker::Hub, text });
        match self.held.get_mut(&session).map(|held| &mut held.life) {
            Some(Life::Stopping { then: Then::Hibernate { lines, .. }, .. }) => lines.push(number),
            Some(Life::Hibernating { .. }) => self.restart(session, Vec::new(), vec![number]),
            Some(Life::Starting { .. } | Life::Running(_) | Life::Stopping { .. } | Life::Archived) | None => {}
        }
    }
}

/// What is written to a session of `text`, said by `by`: tagged `[engine]` with the engine it was typed at (ADR-0057).
/// One of Claude Code's own commands, `/compact` and the like, is written alone and untagged, as Claude Code reads a
/// command only so.
fn said(by: Speaker, text: &str) -> String {
    match by {
        Speaker::Engine { engine } if !is_command(text) => format!("[{engine}] {text}"),
        Speaker::Engine { .. } | Speaker::Caller | Speaker::Hub => String::from(text),
    }
}

/// What is written to a session of `entry`, a line said or run, as [`said`] and [`ran`] write it: none for an entry of
/// anything else.
pub(super) fn written(entry: &Entry) -> Option<String> {
    match entry {
        Entry::Said { by, text } => Some(said(*by, text)),
        Entry::Ran { engine, line, printed } => Some(ran(*engine, line, printed)),
        Entry::Claude(_)
        | Entry::Stdout { .. }
        | Entry::Stderr { .. }
        | Entry::Interrupted { .. }
        | Entry::Hub(_)
        | Entry::Answered { .. } => None,
    }
}

/// What is written to a session of `line`, a command run in `!` mode at the engine `engine`: the command tagged
/// `[engine]` and marked `!`, then what it `printed` on the lines after it.
fn ran(engine: u32, line: &str, printed: &str) -> String {
    let mut written = format!("[{engine}] !{line}");
    let printed = printed.trim_end();
    if !printed.is_empty() {
        let _ = write!(written, "\n{printed}");
    }

    written
}

/// What a hibernate does to a session, as it stands.
enum Hibernating {
    /// It is answered as it stands: refused, winding down, or hibernating.
    Stands(Hibernated),
    /// It is idle: its wind-down begins now.
    Begins,
}

/// What becomes of a line said to a session.
enum Taking {
    /// It is refused.
    Refused(Refusal),
    /// It waits for the session's container to be attached.
    Kept,
    /// It is written to the session's stdin.
    Typed,
    /// It wakes the session, which hibernates.
    Woken,
}

impl Sessions {
    /// Whether one more session may wake: fewer than the most are awake, or else the awake ones, by their numbers and
    /// names, so the owner chooses one to hibernate.
    fn may_start(&self) -> Result<(), Refusal> {
        let awake: Vec<AwakeSession> = self
            .held
            .iter()
            .filter(|(_, held)| held.counts())
            .map(|(&session, held)| AwakeSession { session, name: held.name.clone() })
            .collect();
        let most = self.settings.most_running;
        let is_full = awake.len() >= usize::try_from(most).unwrap_or(usize::MAX);
        if is_full {
            return Err(Refusal::Full { most, awake });
        }

        Ok(())
    }
}
