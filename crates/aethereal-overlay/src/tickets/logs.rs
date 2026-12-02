//! [`LogsTab`], a part (ADR-0056: Parts) that lists the engine's recent warnings and errors, each with a button that
//! attaches it to the ticket being composed and one that drafts a `[Bug]` ticket from it.

use super::styles::{empty_list_box, list_row_card, list_scroll, log_text_col, mono_small, mono_wrap, mono_wrap_small};
use super::styles::{gap, row_bar, row_between};
use crate::colour::{Ink, Palette, Surface};
use crate::widgets::{ChromeButton, Tone};
use aethereal_data::Plain;
use aethereal_tools::{LogLevel, RecentLog};
use aethereal_ui::prelude::*;

/// The most recent `Warn`/`Error` log entries listed, and attached to a saved ticket.
pub const MAX_RECENT_LOGS: usize = 25;

/// One parsed `Warn` or `Error` entry from `read_recent`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.ticket_log_entry")]
pub struct LogEntry {
    pub is_error: bool,
    pub actor: String,
    pub text: String,
}

impl LogEntry {
    /// Formatted single-line representation stored in `TicketContext.recent_logs`.
    #[must_use]
    pub fn formatted(&self) -> String {
        let level = if self.is_error {
            "ERROR"
        } else {
            "WARN"
        };
        format!("[{level}] {}: {}", self.actor, self.text)
    }
}

/// What a [`LogsTab`] hands up to its holder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogsOut {
    /// Attach the entry at this index to the ticket being composed, or detach it.
    Attach(u16),
    /// Draft a `[Bug]` ticket from the entry at this index.
    CreateTicket(u16),
}

/// One entry as its card shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogListItem {
    pub idx: u16,
    pub heading: String,
    pub heading_ink: Ink,
    pub edge: Ink,
    pub text: String,
    pub attached: bool,
}

/// The engine's recent warnings and errors, newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.ticket_logs")]
pub struct LogsTab {
    entries: Vec<LogEntry>,
}

aethereal_ui::part! { LogsTab, (palette: Palette, height: Length, attached: Vec<String>) -> LogsOut,
    Column { style: row_between { gap: gap(0.0, 6.0) },
        Column { show: self.is_empty(), style: empty_list_box { height: height },
            Text { style: mono_wrap { colour: palette.ink(Ink::Dim) }, "No recent warnings or errors in engine logs." }
        }
        Scroll { ..,
            show: !self.is_empty(),
            style: list_scroll { height: height },
            items: self.items(attached) as entry key entry.idx,
            Row { style: list_row_card { background: palette.surface(Surface::Inset), border: palette.border(entry.edge) },
                Column { style: log_text_col,
                    Text { style: mono_small { colour: palette.ink(entry.heading_ink) }, "{entry.heading}" }
                    Text { style: mono_wrap_small { colour: palette.ink(Ink::Text) }, "{entry.text}" }
                }
                Row { style: row_bar,
                    ChromeButton { palette: palette, tone: Tone::raised_if(entry.attached), click => self.attach(entry.idx), "Attach" }
                    ChromeButton { palette: palette, tone: Tone::Active, click => self.ticket_from(entry.idx), "+ Ticket" }
                }
            }
        }
    }
}

#[aethereal_ui::events]
impl LogsTab {
    /// Attaches the entry at `idx`, or detaches it: what it hands up.
    #[allow(clippy::unused_self, reason = "a method a part's event calls takes the part")]
    const fn attach(&mut self, idx: u16) -> LogsOut {
        LogsOut::Attach(idx)
    }

    /// Drafts a ticket from the entry at `idx`: what it hands up.
    #[allow(clippy::unused_self, reason = "a method a part's event calls takes the part")]
    const fn ticket_from(&mut self, idx: u16) -> LogsOut {
        LogsOut::CreateTicket(idx)
    }
}

impl LogsTab {
    /// Lists `entries` in place of those listed.
    pub fn set_entries(&mut self, entries: Vec<LogEntry>) {
        self.entries = entries;
    }

    /// The entry at `idx`, if one is listed there.
    #[must_use]
    pub fn entry(&self, idx: u16) -> Option<&LogEntry> {
        self.entries.get(usize::from(idx))
    }

    /// How many entries are listed.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether none are.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// How many of the entries are errors.
    #[must_use]
    pub fn errors(&self) -> usize {
        self.entries.iter().filter(|entry| entry.is_error).count()
    }

    /// The entries as their cards show them, those whose lines are among `attached` marked so.
    #[allow(clippy::needless_pass_by_value, reason = "a part's markup hands its props by value")]
    fn items(&self, attached: Vec<String>) -> Vec<LogListItem> {
        (0..)
            .zip(&self.entries)
            .map(|(idx, entry)| {
                let (badge, ink) = if entry.is_error {
                    ("ERROR", Ink::Error)
                } else {
                    ("WARN", Ink::Mark)
                };
                let edge = if entry.is_error {
                    Ink::Error
                } else {
                    Ink::Divider
                };

                LogListItem {
                    idx,
                    heading: format!("{badge} · {}", entry.actor),
                    heading_ink: ink,
                    edge,
                    text: entry.text.clone(),
                    attached: attached.contains(&entry.formatted()),
                }
            })
            .collect()
    }
}

/// The `Warn` and `Error` entries of `recent`, newest first, bounded to [`MAX_RECENT_LOGS`].
pub fn warnings_and_errors(recent: &RecentLog) -> Vec<LogEntry> {
    recent
        .entries
        .iter()
        .rev()
        .filter_map(|recent| {
            let is_error = match recent.level {
                LogLevel::Error => true,
                LogLevel::Warn => false,
                LogLevel::Debug | LogLevel::Info => return None,
            };
            let actor = recent.actor.rsplit('/').next().unwrap_or(&recent.actor).to_owned();

            Some(LogEntry { is_error, actor, text: recent.entry.text().to_owned() })
        })
        .take(MAX_RECENT_LOGS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::warnings_and_errors;
    use aethereal_tools::{LogLevel, LoggedEntry, RecentEntry, RecentLog};

    fn line(actor: &str, level: LogLevel, text: &str) -> RecentEntry {
        let entry = LoggedEntry::Line { level, text: String::from(text) };

        RecentEntry { actor: String::from(actor), level, step: 0, entry }
    }

    #[test]
    fn keeps_error_and_warn_entries_newest_first() {
        // Catches a conversion that keeps info lines, keeps the log's oldest-first order, or keeps the whole path.
        let entries = vec![
            line("a/b/info:0", LogLevel::Info, "ignored"),
            line("a/b/cork:1", LogLevel::Warn, "warn one"),
            line("a/b/overlay:0", LogLevel::Error, "err two"),
        ];
        let parsed = warnings_and_errors(&RecentLog { entries, next: 3, left: 0, cut: 0 });

        assert_eq!(parsed.len(), 2);
        assert!(parsed[0].is_error);
        assert_eq!(parsed[0].actor, "overlay:0");
        assert_eq!(parsed[0].text, "err two");
        assert!(!parsed[1].is_error);
        assert_eq!(parsed[1].actor, "cork:1");
        assert_eq!(parsed[1].text, "warn one");
    }
}
