//! The engine's own tools: `actor_logs`, which reads what an actor logged (ADR-0044), and `read_recent`, which reads
//! what every actor logged, naming none (ADR-0053). What they take and answer is plain data; the worker that serves
//! them is the `host` feature's.

use crate::ToolSpec;
use aethereal_data::{ActorPath, Plain, Str};
use alloc::vec::Vec;

/// How much a logged line matters, as the agent names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.log_level")]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

/// Asks for what the actor at `actor` logged, live or ended: its entries numbered `since` and after, its lines at
/// `level` and above and every entry that is not a line, those whose text holds `contains`, at most `most` of them.
/// The tool reads a field left out as its fallback, which the field's doc names.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.read_log")]
pub struct ReadLog {
    /// The path of the actor whose log is read.
    #[flag(position)]
    pub actor: ActorPath,
    /// The number of the first entry to read, the answer's `next` to go on: none for the oldest kept.
    #[flag]
    pub since: Option<u64>,
    /// The least a line read must matter: none for `info`.
    #[flag]
    pub level: Option<LogLevel>,
    /// Text each entry read must hold: none for every entry.
    #[flag]
    pub contains: Option<Str>,
    /// The most entries read: none for 100.
    #[flag]
    pub most: Option<u32>,
}

/// What an actor logged, as the agent reads it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.actor_log")]
pub struct ActorLog {
    /// The entries, oldest first.
    pub entries: Vec<LogEntry>,
    /// The number to ask from next.
    pub next: u64,
    /// How many entries asked for had already left the log.
    pub skipped: u64,
}

/// One entry, with its number within its actor.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.log_entry")]
pub struct LogEntry {
    pub n: u64,
    pub entry: LoggedEntry,
}

/// What an entry records: a line, or why a turn, a resource, a job, or mail went wrong, written as text.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.logged_entry")]
pub enum LoggedEntry {
    /// A line the actor logged.
    Line { level: LogLevel, text: Str },
    /// A turn returned a fault, and the actor ended.
    Failed(Str),
    /// The actor's closing turn returned a fault.
    EndFailed(Str),
    /// A resource was dropped on its way.
    Dropped(Str),
    /// What a source brought could not be written as mail.
    Unbrought(Str),
    /// A job the actor ran faulted.
    JobFaulted(Str),
    /// Mail the actor was handed did not read.
    Unread(Str),
}

/// Asks for what every actor logged, live or ended, from the step `since` on: its lines at `level` and above, a fault
/// at `Error`, a drop or mail that did not read at `Warn`; those whose text holds `contains`; at most `most` of them.
/// The tool reads a field left out as its fallback, which the field's doc names.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.read_recent")]
pub struct ReadRecent {
    /// The first step whose entries are read, the answer's `next` to go on: none for all the engine keeps.
    #[flag]
    pub since: Option<u64>,
    /// The least an entry read must matter: none for `info`.
    #[flag]
    pub level: Option<LogLevel>,
    /// Text each entry read must hold: none for every entry.
    #[flag]
    pub contains: Option<Str>,
    /// The most entries read: none for 100.
    #[flag]
    pub most: Option<u32>,
}

/// What every actor logged most recently, as the agent reads it (ADR-0053).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.recent_log")]
pub struct RecentLog {
    /// The entries, merged by step, oldest first.
    pub entries: Vec<RecentEntry>,
    /// The step to ask from next.
    pub next: u64,
    /// How many entries from `since` on had already left the log.
    pub left: u64,
    /// How many entries of one step the answer could not hold, past `most` or its bytes, and left out: the step is
    /// then read on past.
    pub cut: u64,
}

/// One entry, with the actor that made it, how much it matters, and the step it was logged in.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.recent_entry")]
pub struct RecentEntry {
    /// The actor's path, or its id in hex when it ended longer ago than the engine remembers its name.
    pub actor: Str,
    pub level: LogLevel,
    pub step: u64,
    pub entry: LoggedEntry,
}

impl LoggedEntry {
    /// The text the entry holds, which `contains` is looked for in.
    #[must_use]
    pub fn text(&self) -> &str {
        match self {
            Self::Line { text, .. }
            | Self::Failed(text)
            | Self::EndFailed(text)
            | Self::Dropped(text)
            | Self::Unbrought(text)
            | Self::JobFaulted(text)
            | Self::Unread(text) => text,
        }
    }
}

/// `actor_logs`. The numbers its description names are the worker's: the most entries a read answers when it names no
/// `most`, and the most bytes one answer is written in, which a test holds it to.
impl ToolSpec for ReadLog {
    const NAME: &'static str = "actor_logs";
    const DOC: &'static str = "Reads what one actor logged, live or ended. It reads the actor at `actor` (its path): \
        its entries numbered `since` and after (the oldest kept when left out), oldest first; lines at `level` and \
        above (info when left out) and every fault, drop, or unread mail; those whose text holds `contains` (every \
        entry when left out); at most `most` (100 when left out), in an answer of at most 262144 bytes. Ask again \
        from `next` to go on; `skipped` counts entries that had left the log.";
    type Input = Self;
    type Output = ActorLog;
}

/// `read_recent`. The numbers its description names are the worker's, as `actor_logs`'s are.
impl ToolSpec for ReadRecent {
    const NAME: &'static str = "read_recent";
    const DOC: &'static str = "Reads what every actor logged, live or ended, with no path needed. It reads entries \
        from the step `since` on (all the engine keeps when left out), merged by step, oldest first, each with its \
        actor's path, level, and step; lines at `level` and above (info when left out), a fault at Error, a drop or \
        unread mail at Warn; those whose text holds `contains` (every entry when left out); at most `most` (100 when \
        left out), in an answer of at most 262144 bytes. Ask again from `next` to go on; `left` counts entries that \
        had left the log, and `cut` those of one step too many for an answer.";
    type Input = Self;
    type Output = RecentLog;
}
