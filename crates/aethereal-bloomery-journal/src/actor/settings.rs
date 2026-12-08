//! The journal's settings (ADR-0028, ADR-0063).

use aethereal_data::Plain;
use alloc::string::String;

/// How aggressively the native vault syncs commits to disk (ADR-0063).
#[derive(Plain, Debug, Default, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.journal.sync")]
pub enum JournalSync {
    /// WAL `PRAGMA synchronous = NORMAL`: full ACID and process-crash durability with zero DB corruption on power
    /// loss, syncing to storage on WAL checkpoints rather than every commit.
    #[default]
    Normal,
    /// WAL `PRAGMA synchronous = FULL` plus per-blob `sync_all` and directory syncs: every acknowledged commit
    /// survives sudden OS power loss at the cost of physical fsync latency per commit.
    Full,
}

/// The journal's section, `journal`: where its host keeps it, and its bounds (ADR-0063).
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "bloomery.journal.settings")]
#[settings]
pub struct JournalSettings {
    /// The directory the journal is kept in: relative to where the program runs, or absolute. Its host's alone.
    #[flag]
    pub root: String,
    /// The most bytes one artifact's plain bytes hold, staged or appended.
    #[flag]
    pub most_artifact_bytes: u64,
    /// The most events one append holds.
    #[flag]
    pub most_batch_events: u32,
    /// The most entries one read of the log answers with.
    #[flag]
    pub most_read_entries: u32,
    /// Durability mode for the native vault: `normal` (WAL checkpoint sync, default) or `full` (per-commit fsync).
    #[flag]
    pub sync: JournalSync,
}

impl Default for JournalSettings {
    fn default() -> Self {
        Self {
            root: String::from("journal"),
            most_artifact_bytes: 64 << 20,
            most_batch_events: 1024,
            most_read_entries: 1024,
            sync: JournalSync::Normal,
        }
    }
}

impl JournalSettings {
    /// What the root is made from: the settings that are its, and not its host's.
    #[must_use]
    pub const fn config(&self) -> JournalConfig {
        JournalConfig {
            most_artifact_bytes: self.most_artifact_bytes,
            most_batch_events: self.most_batch_events,
            most_read_entries: self.most_read_entries,
        }
    }
}

/// What the journal's root is made from: its bounds. Where it is kept is its host's.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.journal.config")]
pub struct JournalConfig {
    /// The most bytes one artifact's plain bytes hold, staged or appended.
    pub most_artifact_bytes: u64,
    /// The most events one append holds.
    pub most_batch_events: u32,
    /// The most entries one read of the log answers with.
    pub most_read_entries: u32,
}
