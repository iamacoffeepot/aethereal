//! The engine's own tools: `actor_logs`, which reads what an actor logged (ADR-0044), and `read_recent`, which reads
//! what every actor logged, naming none (ADR-0053).

use crate::{Call, Called, Output, Tool, ToolSheet, Tooling};
use aethereal_actor::{ActorName, ActorRef, Anywhere, Entry, Fault, Level, ProtocolRef, Recent, Turn, actor};
use aethereal_data::{
    ActorPath, Bare, Budget, Encode, EncodeError, Plain, Schema, SchemaNodes, Str, Writer, from_bytes, text, to_bytes,
};
use core::fmt::{self, Write as _};
use std::borrow::Cow;

/// The most bytes one answer is written in, its entries' own fields with their text: past it, the answer stops early,
/// and its `next` says where to go on. Text alone would leave many short entries unbounded.
const MOST_ANSWER_BYTES: usize = 256 * 1024;
/// The most bytes reading an input may take. A path and a filter are short.
const INPUT_BYTES: usize = 8 * 1024;
/// The most entries a read answers when it names no `most`.
const MOST_ENTRIES: u32 = 100;

/// How much a logged line matters, as the agent names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.log_level")]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    /// The level a line was logged at.
    const fn of(level: Level) -> Self {
        match level {
            Level::Debug => Self::Debug,
            Level::Info => Self::Info,
            Level::Warn => Self::Warn,
            Level::Error => Self::Error,
        }
    }

    /// Where the level stands, least first.
    const fn rank(self) -> u8 {
        self as u8
    }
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

impl ReadLog {
    /// What the read keeps, its fallbacks applied.
    fn filter(&self) -> Filter<'_> {
        Filter::of(self.level, self.contains.as_deref(), self.most)
    }
}

/// What a read keeps, each field it left out read as its fallback: lines at `level` and above, and every entry that is
/// not a line; those whose text holds `contains`; at most `most`.
struct Filter<'r> {
    level: LogLevel,
    contains: &'r str,
    most: usize,
}

impl<'r> Filter<'r> {
    /// The filter of a read's `level`, `contains`, and `most`: `info`, every entry, and [`MOST_ENTRIES`] when left out.
    fn of(level: Option<LogLevel>, contains: Option<&'r str>, most: Option<u32>) -> Self {
        let most = most.unwrap_or(MOST_ENTRIES);

        Self {
            level: level.unwrap_or(LogLevel::Info),
            contains: contains.unwrap_or(""),
            most: usize::try_from(most).unwrap_or(usize::MAX),
        }
    }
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

/// An entry as a read weighs and writes it: a line, with its level, or another entry, with its selector in
/// [`LoggedEntry`], and its text, borrowed from the entry or written into a scratch the read reuses.
enum Spoken<'e> {
    Line { level: LogLevel, text: &'e str },
    Other { selector: u32, text: &'e str },
}

impl<'e> Spoken<'e> {
    /// `entry` as a read weighs it, any text it is not already written into `scratch`.
    fn of(entry: &'e Entry, scratch: &'e mut String) -> Self {
        scratch.clear();
        let other = |selector: u32, text: &'e str| Self::Other { selector, text };
        // Selectors as `LoggedEntry` declares its variants, in order: a tripwire below pins them.
        match entry {
            Entry::Line { level, text } => Self::Line { level: LogLevel::of(*level), text },
            Entry::Failed(fault) => other(1, spelled(fault, scratch)),
            Entry::EndFailed(fault) => other(2, spelled(fault, scratch)),
            Entry::Dropped(name) => other(3, name),
            Entry::Unbrought(name) => other(4, name),
            Entry::JobFaulted(fault) => other(5, spelled(fault, scratch)),
            Entry::Unread(reason) => {
                let _ = write!(scratch, "{reason:?}");
                other(6, scratch)
            }
        }
    }

    /// The text the entry holds, which `contains` is looked for in.
    const fn text(&self) -> &'e str {
        match self {
            Self::Line { text, .. } | Self::Other { text, .. } => text,
        }
    }

    /// Whether `filter` keeps the entry: a line at its level or above, or any other entry, holding its text.
    fn is_kept(&self, filter: &Filter<'_>) -> bool {
        let at_level = match self {
            Self::Line { level, .. } => level.rank() >= filter.level.rank(),
            Self::Other { .. } => true,
        };

        at_level && self.text().contains(filter.contains)
    }

    /// Writes the entry numbered `n` as the [`LogEntry`] it is (ADR-0002): its number, its variant's selector, and
    /// its fields in order.
    fn write(&self, n: u64, out: &mut Writer<'_, Bare>) -> Result<(), EncodeError> {
        n.encode(out)?;
        match self {
            Self::Line { level, text } => {
                0_u32.encode(out)?;
                level.encode(out)?;
                text.encode(out)
            }
            Self::Other { selector, text } => {
                selector.encode(out)?;
                text.encode(out)
            }
        }
    }
}

/// A fault as the agent reads it, written into `scratch`: its reason's kind and size, as no table names a kind by its
/// id here.
fn spelled<'s>(fault: &Fault, scratch: &'s mut String) -> &'s str {
    let _ = write!(scratch, "{}", Spelled(fault));

    scratch
}

/// A fault as the agent reads it: its reason's kind and size, as no table names a kind by its id here.
struct Spelled<'f>(&'f Fault);

impl fmt::Display for Spelled<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a fault of kind {:?}, {} bytes", self.0.kind(), self.0.bytes().len())
    }
}

/// The tool that reads what every actor logged.
const READ_RECENT: &str = "read_recent";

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

impl ReadRecent {
    /// What the read keeps, its fallbacks applied.
    fn filter(&self) -> Filter<'_> {
        Filter::of(self.level, self.contains.as_deref(), self.most)
    }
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
    /// `entry` as the agent reads it.
    fn of(entry: &Entry) -> Self {
        match entry {
            Entry::Line { level, text } => Self::Line { level: LogLevel::of(*level), text: Str::copy_str(text) },
            Entry::Failed(fault) => Self::Failed(text!("{}", Spelled(fault))),
            Entry::EndFailed(fault) => Self::EndFailed(text!("{}", Spelled(fault))),
            // A name logged as a literal is borrowed, and any other copied.
            Entry::Dropped(Cow::Borrowed(name)) => Self::Dropped(Str::from_static(name)),
            Entry::Dropped(Cow::Owned(name)) => Self::Dropped(Str::copy_str(name)),
            Entry::Unbrought(Cow::Borrowed(name)) => Self::Unbrought(Str::from_static(name)),
            Entry::Unbrought(Cow::Owned(name)) => Self::Unbrought(Str::copy_str(name)),
            Entry::JobFaulted(fault) => Self::JobFaulted(text!("{}", Spelled(fault))),
            Entry::Unread(reason) => Self::Unread(text!("{reason:?}")),
        }
    }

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

impl LogLevel {
    /// How much `entry` matters: a line's own level, an error for a fault, and a warning for a drop or mail that did
    /// not read.
    const fn of_entry(entry: &Entry) -> Self {
        match entry {
            Entry::Line { level, .. } => Self::of(*level),
            Entry::Failed(_) | Entry::EndFailed(_) | Entry::JobFaulted(_) => Self::Error,
            Entry::Dropped(_) | Entry::Unbrought(_) | Entry::Unread(_) => Self::Warn,
        }
    }
}

/// How a read names an actor to the agent: its path, or its id in hex. A path of at most [`Str::INLINE_MAX`] bytes, and
/// every id, is written inline with nothing allocated; a longer path is copied once.
#[must_use]
pub fn spoken_name(actor: &ActorName) -> Str {
    match actor {
        ActorName::Path(path) => Str::copy_str(path.as_str()),
        ActorName::Unnamed(id) => text!("{:#018x}", id.bits()),
    }
}

/// The bytes of a recent answer's own fields, beside its entries: their count, `next`, `left`, and `cut`.
const RECENT_ANSWER_BYTES: usize = 4 + 8 + 8 + 8;
/// The bytes of a recent entry's own fields, beside its actor's name and its text: the name's count, its level, its
/// step, its selector, a line's level, and its text's count.
const RECENT_ENTRY_BYTES: usize = 4 + 4 + 8 + 4 + 4 + 4;

/// The [`RecentLog`] a read answers of `recent`: the entries `filter` keeps, at most its `most` and
/// [`MOST_ANSWER_BYTES`] of answer. An answer that stops short ends at a whole step, which `next` then names, so no
/// entry is read twice; when even the first step's do not fit, it holds what fits of them, reads on past that step, and
/// counts the rest as `cut`.
fn recent_answered(recent: Recent<'_>, filter: &Filter<'_>) -> RecentLog {
    let most = filter.most;
    let Recent { entries, next, left } = recent;
    let mut kept = entries.into_iter().filter_map(|named| {
        let level = LogLevel::of_entry(named.recorded.entry());
        if level.rank() < filter.level.rank() {
            return None;
        }
        let entry = LoggedEntry::of(named.recorded.entry());
        let holds = entry.text().contains(filter.contains);

        holds.then(|| RecentEntry { actor: spoken_name(&named.actor), level, step: named.recorded.step(), entry })
    });

    let mut answer = RecentLog { entries: Vec::new(), next, left, cut: 0 };
    let mut room = RECENT_ANSWER_BYTES;
    let stopped = loop {
        let Some(entry) = kept.next() else {
            return answer;
        };
        let bytes = RECENT_ENTRY_BYTES + entry.actor.len() + entry.entry.text().len();
        let under_most = answer.entries.len() < most;
        let has_room = room + bytes <= MOST_ANSWER_BYTES;
        let fits = under_most && has_room;
        if !fits {
            break entry.step;
        }
        room += bytes;
        answer.entries.push(entry);
    };

    let first_step = answer.entries.first().map_or(stopped, |entry| entry.step);
    if first_step == stopped {
        answer.cut = 1 + kept.take_while(|entry| entry.step == stopped).count() as u64;
        answer.next = stopped + 1;
    } else {
        answer.entries.retain(|entry| entry.step < stopped);
        answer.next = stopped;
    }

    answer
}

impl LogsTool {
    /// Answers `read_recent`: what every actor logged from the step its input names on (ADR-0053).
    fn read_recent(call: &Call, turn: &mut Turn<'_, Self>) -> Result<Called, Fault> {
        let read = match from_bytes::<ReadRecent>(turn.read(&call.input), &mut Budget::new(INPUT_BYTES)) {
            Ok(read) => read,
            Err(fault) => return Ok(Called::Refused(text!("the input of `{READ_RECENT}`: {fault}"))),
        };
        let answer = recent_answered(turn.recent(read.since.unwrap_or(0)), &read.filter());

        Ok(Called::output(turn, to_bytes(&answer)?))
    }
}

/// What the tool is made from: nothing.
#[derive(Debug, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.tools.logs_tool_config")]
pub struct LogsToolConfig;

/// The tool `actor_logs`: answers what an actor logged, live or ended, from the engine's log as the step began.
#[derive(Debug, Plain)]
#[kind(name = "aether.tools.logs_tool")]
pub struct LogsTool;

#[actor(parent = Anywhere)]
impl LogsTool {
    fn begin(_: LogsToolConfig) -> Result<Self, Fault> {
        Ok(Self)
    }

    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Called, Fault> {
        if call.tool == READ_RECENT {
            return Self::read_recent(&call, turn);
        }
        let read = match from_bytes::<ReadLog>(turn.read(&call.input), &mut Budget::new(INPUT_BYTES)) {
            Ok(read) => read,
            Err(fault) => {
                return Ok(Called::Refused(text!("the input of `actor_logs`: {fault}")));
            }
        };
        let since = read.since.unwrap_or(0);
        let filter = read.filter();
        let planned = plan(turn.logged(&read.actor).since(since), &filter);
        let buffer = Vec::from(turn.buffer(planned.room));
        let logged = turn.logged(&read.actor);
        let skipped = logged.first().saturating_sub(since);
        let next = match planned.ended {
            Ended::Last => logged.next().max(since),
            Ended::Short(n) => n,
        };
        let written = written(logged.since(since), &filter, &planned, &Tail { next, skipped }, buffer)?;

        Ok(Called::output(turn, written))
    }
}

impl Tool for LogsTool {
    fn sheets() -> Vec<ToolSheet> {
        let read_log = text!(
            "Reads what one actor logged, live or ended. It reads the actor at `actor` (its path): its entries \
             numbered `since` and after (the oldest kept when left out), oldest first; lines at `level` and above \
             (info when left out) and every fault, drop, or unread mail; those whose text holds `contains` (every \
             entry when left out); at most `most` ({MOST_ENTRIES} when left out), in an answer of at most \
             {MOST_ANSWER_BYTES} bytes. Ask again from `next` to go on; `skipped` counts entries that had left the \
             log."
        );
        let read_recent = text!(
            "Reads what every actor logged, live or ended, with no path needed. It reads entries from the step \
             `since` on (all the engine keeps when left out), merged by step, oldest first, each with its actor's \
             path, level, and step; lines at `level` and above (info when left out), a fault at Error, a drop or \
             unread mail at Warn; those whose text holds `contains` (every entry when left out); at most `most` \
             ({MOST_ENTRIES} when left out), in an answer of at most {MOST_ANSWER_BYTES} bytes. Ask again from \
             `next` to go on; `left` counts entries that had left the log, and `cut` those of one step too many for \
             an answer."
        );

        vec![
            ToolSheet::of::<ReadLog>(text!("actor_logs"), read_log, Output::Value(SchemaNodes::of(&ActorLog::SHAPE))),
            ToolSheet::of::<ReadRecent>(
                Str::from_static(READ_RECENT),
                read_recent,
                Output::Value(SchemaNodes::of(&RecentLog::SHAPE)),
            ),
        ]
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}

/// What a read keeps of an actor's entries, found before its answer is written: how many, the bytes they take, and
/// where it ended.
struct Plan {
    count: usize,
    room: usize,
    ended: Ended,
}

/// Where a read of an actor's entries ended.
enum Ended {
    /// At the last entry the log holds.
    Last,
    /// Short of the entry numbered this, past `most` or the bytes an answer holds.
    Short(u64),
}

/// The `next` and `skipped` an answer ends with.
struct Tail {
    next: u64,
    skipped: u64,
}

/// The bytes of an answer's own fields, beside its entries: their count, `next`, and `skipped`.
const ANSWER_BYTES: usize = 4 + 8 + 8;
/// The bytes of an entry's own fields, beside its text: its number, its selector, a line's level, and its text's
/// count.
const ENTRY_BYTES: usize = 8 + 4 + 4 + 4;

/// What `filter` keeps of `entries`, those numbered from a read's `since`, oldest first: at most its `most`, and
/// [`MOST_ANSWER_BYTES`] of answer.
fn plan<'e>(entries: impl Iterator<Item = (u64, &'e Entry)>, filter: &Filter<'_>) -> Plan {
    let most = filter.most;
    let mut scratch = String::new();
    let mut plan = Plan { count: 0, room: ANSWER_BYTES, ended: Ended::Last };
    for (n, entry) in entries {
        let spoken = Spoken::of(entry, &mut scratch);
        if !spoken.is_kept(filter) {
            continue;
        }
        let length = spoken.text().len();
        let full = plan.count >= most || plan.room + ENTRY_BYTES + length > MOST_ANSWER_BYTES;
        if full {
            plan.ended = Ended::Short(n);
            break;
        }
        plan.count += 1;
        plan.room += ENTRY_BYTES + length;
    }

    plan
}

/// The [`ActorLog`] a read answers with, written into `buffer` with no value of it made (ADR-0002): the first
/// `plan.count` entries of `entries` `filter` keeps, then `tail`.
fn written<'e>(
    entries: impl Iterator<Item = (u64, &'e Entry)>,
    filter: &Filter<'_>,
    plan: &Plan,
    tail: &Tail,
    buffer: Vec<u8>,
) -> Result<Vec<u8>, EncodeError> {
    let mut scratch = String::new();
    let mut out = Writer::<Bare>::appending(buffer, ());
    let count = u32::try_from(plan.count).map_err(|_| EncodeError::CountOverflow { count: plan.count })?;
    count.encode(&mut out)?;
    let mut left = plan.count;
    for (n, entry) in entries {
        if left == 0 {
            break;
        }
        let spoken = Spoken::of(entry, &mut scratch);
        if !spoken.is_kept(filter) {
            continue;
        }
        spoken.write(n, &mut out)?;
        left -= 1;
    }
    tail.next.encode(&mut out)?;
    tail.skipped.encode(&mut out)?;

    Ok(out.into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CommandLine, FlagsFault};
    use aethereal_actor::{Named, Recorded, Unreadable};
    use aethereal_data::ActorId;
    use aethereal_data::to_bytes;
    use core::iter;
    use std::borrow::Cow;

    /// A read of every entry from `since`, at `level` and above, holding `contains`, at most `most`.
    fn read(since: u64, level: LogLevel, contains: &str, most: u32) -> ReadLog {
        ReadLog {
            actor: ActorPath::new("aether.test.logs"),
            since: Some(since),
            level: Some(level),
            contains: Some(Str::copy_str(contains)),
            most: Some(most),
        }
    }

    /// The answer `read` writes of `entries`, numbered from `first`, the log's next entry numbered `next`.
    fn answered(entries: &[Entry], first: u64, next: u64, read: &ReadLog) -> Vec<u8> {
        let since = read.since.unwrap_or(0);
        let filter = read.filter();
        let numbered = || (first..).zip(entries).filter(|(n, _)| *n >= since);
        let planned = plan(numbered(), &filter);
        let next = match planned.ended {
            Ended::Last => next.max(since),
            Ended::Short(n) => n,
        };
        let tail = Tail { next, skipped: first.saturating_sub(since) };
        let Ok(bytes) = written(numbered(), &filter, &planned, &tail, Vec::new()) else {
            panic!("the answer is written");
        };

        bytes
    }

    /// A fault whose reason is `LogsToolConfig`, and how the agent reads it.
    fn fault() -> (Fault, Str) {
        let Ok(fault) = Fault::new(&LogsToolConfig) else {
            panic!("the reason encodes");
        };
        let mut scratch = String::new();
        let text = Str::copy_str(spelled(&fault, &mut scratch));

        (fault, text)
    }

    /// A line entry numbered `n`, as the agent reads it.
    fn line(n: u64, level: LogLevel, text: &str) -> LogEntry {
        LogEntry { n, entry: LoggedEntry::Line { level, text: Str::copy_str(text) } }
    }

    #[test]
    fn an_answer_is_written_as_the_actor_log_it_holds() {
        // Tripwire: the bytes written by hand are those `to_bytes` writes of the `ActorLog` they hold, for every
        // variant of `LoggedEntry` and a level other than the first, so a variant reordered or a field added to a
        // kind the sheet names cannot drift from what is written.
        let (fault, spelled) = fault();
        let entries = [
            Entry::Line { level: Level::Warn, text: String::from("slow frame") },
            Entry::Failed(fault.clone()),
            Entry::EndFailed(fault.clone()),
            Entry::Dropped(Cow::Borrowed("a texture")),
            Entry::Unbrought(Cow::Borrowed("aether.window.key")),
            Entry::JobFaulted(fault),
            Entry::Unread(Unreadable::Malformed),
        ];
        // Read from 3 while the log holds 5 on: two had left it.
        let read = read(3, LogLevel::Debug, "", u32::MAX);

        let expected = ActorLog {
            entries: vec![
                line(5, LogLevel::Warn, "slow frame"),
                LogEntry { n: 6, entry: LoggedEntry::Failed(spelled.clone()) },
                LogEntry { n: 7, entry: LoggedEntry::EndFailed(spelled.clone()) },
                LogEntry { n: 8, entry: LoggedEntry::Dropped(text!("a texture")) },
                LogEntry { n: 9, entry: LoggedEntry::Unbrought(text!("aether.window.key")) },
                LogEntry { n: 10, entry: LoggedEntry::JobFaulted(spelled) },
                LogEntry { n: 11, entry: LoggedEntry::Unread(text!("Malformed")) },
            ],
            next: 12,
            skipped: 2,
        };
        assert_eq!(Ok(answered(&entries, 5, 12, &read)), to_bytes(&expected));
    }

    #[test]
    fn a_read_stops_at_most_and_names_the_first_it_left_out() {
        // Catches `next` set past an entry left out, entries filtered out counted toward `most`, and `skipped` lost.
        let entries: Vec<Entry> = ["a", "skip", "b", "c"]
            .into_iter()
            .map(|text| Entry::Line { level: Level::Info, text: String::from(text) })
            .collect();
        let filtered = ReadLog { contains: Some(text!("a")), ..read(0, LogLevel::Debug, "", 1) };
        let stopped = read(0, LogLevel::Debug, "", 2);

        let expected_filtered = ActorLog { entries: vec![line(2, LogLevel::Info, "a")], next: 6, skipped: 2 };
        let expected_stopped = ActorLog {
            entries: vec![line(2, LogLevel::Info, "a"), line(3, LogLevel::Info, "skip")],
            next: 4,
            skipped: 2,
        };
        assert_eq!(Ok(answered(&entries, 2, 6, &filtered)), to_bytes(&expected_filtered));
        assert_eq!(Ok(answered(&entries, 2, 6, &stopped)), to_bytes(&expected_stopped));
    }

    /// What `read` answers of info lines, each at its step, read from step 0 in step 9.
    fn recent_of(lines: &[(u64, &str)], read: &ReadRecent) -> RecentLog {
        let recorded: Vec<Recorded> = lines
            .iter()
            .map(|(step, text)| {
                let entry = Entry::Line { level: Level::Info, text: String::from(*text) };

                Recorded::new(ActorId::new(7), *step, entry)
            })
            .collect();
        let entries = recorded
            .iter()
            .map(|recorded| Named { actor: ActorName::Unnamed(recorded.by()), recorded: Cow::Borrowed(recorded) });

        recent_answered(Recent { entries: entries.collect(), next: 9, left: 0 }, &read.filter())
    }

    /// The steps and texts of `log`'s entries.
    fn steps_and_texts(log: &RecentLog) -> Vec<(u64, &str)> {
        log.entries.iter().map(|entry| (entry.step, entry.entry.text())).collect()
    }

    #[test]
    fn a_recent_answer_that_stops_short_ends_at_a_whole_step() {
        // Catches an answer cut inside a step whose `next` then reads its first entries again, and one whose first
        // step alone is past `most` that never reads on past it.
        let lines = [(1, "a"), (2, "b"), (2, "c"), (3, "d")];
        let most = |most| ReadRecent { since: None, level: Some(LogLevel::Debug), contains: None, most: Some(most) };

        let whole = recent_of(&lines, &most(2));
        let past = recent_of(&lines[1..], &most(1));

        assert_eq!((steps_and_texts(&whole), whole.next, whole.cut), (vec![(1, "a")], 2, 0));
        assert_eq!((steps_and_texts(&past), past.next, past.cut), (vec![(2, "b")], 3, 1));
    }

    #[test]
    fn a_read_that_names_nothing_keeps_info_and_above_up_to_its_most() {
        // Catches a fallback that keeps debug lines, filters by an empty field, or answers every entry kept.
        let debug = Entry::Line { level: Level::Debug, text: String::from("noise") };
        let info = Entry::Line { level: Level::Info, text: String::from("said") };
        let entries: Vec<Entry> = iter::once(debug).chain(iter::repeat_n(info, 150)).collect();
        let read =
            ReadLog { actor: ActorPath::new("aether.test.logs"), since: None, level: None, contains: None, most: None };

        let bytes = answered(&entries, 0, 151, &read);
        let Ok(log) = from_bytes::<ActorLog>(&bytes, &mut Budget::new(bytes.len() * 8)) else {
            panic!("the answer reads");
        };

        assert_eq!(
            (log.entries.first(), log.entries.len(), log.next),
            (Some(&line(1, LogLevel::Info, "said")), 100, 101)
        );
    }

    #[test]
    fn an_answer_of_many_short_entries_stays_within_its_bytes() {
        // Catches a bound on text alone, under which entries with little text make an answer of any size: its own
        // fields count too, and `next` names the first entry left out.
        let entries: Vec<Entry> =
            (0..100_000).map(|_| Entry::Line { level: Level::Info, text: String::new() }).collect();
        let read = read(0, LogLevel::Debug, "", u32::MAX);

        let bytes = answered(&entries, 0, 100_000, &read);
        let Ok(log) = from_bytes::<ActorLog>(&bytes, &mut Budget::new(bytes.len() * 8)) else {
            panic!("the answer reads");
        };

        assert!(bytes.len() <= MOST_ANSWER_BYTES, "{} bytes", bytes.len());
        assert_eq!(log.next, log.entries.len() as u64);
    }

    #[test]
    fn every_sheet_s_flags_fit_its_input() {
        // Catches a `#[flag]` an `Offer` refuses (`Offered::BadFlags`): the tool would be missing from a running
        // engine, and nothing would answer when it is called.
        let sheets = LogsTool::sheets();
        let refused: Vec<(&str, FlagsFault)> = sheets
            .iter()
            .filter_map(|sheet| CommandLine::of(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
            .collect();

        assert!(refused.is_empty(), "{refused:?}");
    }

    #[test]
    fn every_list_sheet_is_bounded() {
        // Catches a tool whose output carries an unbounded sequence without a limit and omitted count (ADR-0037).
        let sheets = LogsTool::sheets();
        let refused: Vec<(&str, crate::ListBoundFault)> = sheets
            .iter()
            .filter_map(|sheet| crate::list_bound(sheet).err().map(|fault| (sheet.name.as_str(), fault)))
            .collect();

        assert!(refused.is_empty(), "{refused:?}");
    }
}
