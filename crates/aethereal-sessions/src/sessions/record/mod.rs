//! A session's record (ADR-0057): what the hub keeps of a session beside its transcript, so a hub that starts again
//! knows its sessions and picks each up. A session's container exists only while its record says it may: the record
//! saying a run starts lands before anything of that run is made, and the record saying the session hibernates is
//! written only once its container is removed.

#[cfg(test)]
mod tests;

use super::effort::Effort;
use crate::ContainerId;
use aethereal_data::{Budget, DecodeError, Plain, from_bytes};

/// A session as the hub keeps it on disk.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.sessions.record")]
pub struct Record {
    /// What its caller named it: shown, and never part of its container.
    pub name: String,
    pub conversation: Conversation,
    /// How many containers it has run in, each a run.
    pub runs: u32,
    pub kept: Standing,
    /// The effort its Claude Code spends on each turn, as it was opened: none for the setting `sessions.effort`. Last,
    /// so a record written before there was one is read as one without it, [`Record::read`].
    pub effort: Option<Effort>,
}

/// A record as a hub wrote it before a session kept its effort: a [`Record`] without its last field, read by the place
/// of each field as a record is.
#[derive(Plain)]
struct Effortless {
    name: String,
    conversation: Conversation,
    runs: u32,
    kept: Standing,
}

impl Record {
    /// The record `bytes` hold, each read allocating at most `most_bytes`: as this hub writes one, or as a hub wrote one before a session kept its
    /// effort, which reads as one opened with none. A record is read by the place of each field, and the two differ
    /// only in the effort after the last, so bytes of one never read as the other: an earlier record ends where the
    /// effort would begin, and a record of now holds bytes after an earlier one's end.
    ///
    /// # Errors
    ///
    /// Why the bytes read as neither: the error of reading them as a record of now.
    pub fn read(bytes: &[u8], most_bytes: usize) -> Result<Self, DecodeError> {
        let now = from_bytes::<Self>(bytes, &mut Budget::new(most_bytes));
        let Err(why) = now else {
            return now;
        };
        let Ok(Effortless { name, conversation, runs, kept }) =
            from_bytes::<Effortless>(bytes, &mut Budget::new(most_bytes))
        else {
            return Err(why);
        };

        Ok(Self { name, conversation, runs, kept, effort: None })
    }
}

/// The conversation Claude Code keeps for a session, in the session's home.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.sessions.conversation")]
pub enum Conversation {
    /// Claude has named none yet: the next container starts one.
    Unbegun,
    /// Claude named it by this id, a UUID: the next container resumes it.
    Begun(String),
}

/// Where a session stood when the hub last wrote its record: awake, with a container of it that may exist, its
/// bootstrap container's or its Claude Code container's, and what a hub that starts again finds it by among the
/// containers Docker lists; hibernating, its last container removed by the hub, lost, or after a failed start, with why
/// and the lines that start never wrote; or archived. Each case keeps its place, as a record is read by the place of its
/// case, so a record written before a case was renamed or added still reads.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.sessions.standing")]
pub enum Standing {
    /// Awake: its Claude Code container of the run `run` was made, and may run still.
    Awake { container: ContainerId, run: u32 },
    /// No container of it exists, as the hub removed its last or has made none: it hibernates, and the next line wakes
    /// it.
    Hibernating,
    /// It was archived: its container is gone, and it never wakes again.
    Archived,
    /// Awake: a container of the run `run`, its bootstrap container or its Claude Code container, may be being made,
    /// under the name its number and the run give it, as Docker has not yet answered its id. After `Archived`, so a
    /// record written before there was one still reads.
    Starting { run: u32 },
    /// No container of it exists, as its last ended without the hub ending it: it hibernates, shown as lost until the
    /// next line wakes it. After `Starting`, so a record written before there was one still reads.
    Lost,
    /// No container of it exists, as its last start failed before Claude Code ran, as `why` says, in words, so a hub
    /// that starts again shows it as the hub before did, however the reasons a start fails for change: a container of
    /// it was never made or started, the hub's repository was not served, or its bootstrap container did not exit 0. It
    /// hibernates, and `unread`, the lines that waited for that start, each the number of its entry in the
    /// transcript, in order, are written first to its next. Last of the cases, after `Lost`, so a record written before
    /// there was one still reads.
    Unstarted { unread: Vec<u64>, why: String },
    /// Awake: its bootstrap container of the run `run` was made, and may run, or may have ended, still. A hub that
    /// starts again judges it from Docker alone, as the hub before would have, and takes one that is gone for a failed
    /// start. After `Unstarted`, so a record written before there was one still reads.
    Bootstrapping { container: ContainerId, run: u32 },
}
