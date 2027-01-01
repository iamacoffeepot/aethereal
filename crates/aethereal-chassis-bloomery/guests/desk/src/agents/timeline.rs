//! Pure timeline projection, transcript thread restoration, and auto-title helpers for [`Desk`](crate::Desk).

use crate::items::AgentStageTimelineItem;
use aethereal_bloomery_desk_ui::thread::{Moment, Thread};
use aethereal_bloomery_desk_ui::tool_group::{Reported, ToolStatus};
use aethereal_bloomery_journal::Seq;
use aethereal_bloomery_views::{AgentDetail, AgentTimelineItem};
use aethereal_data::{Str, text};

/// Journal sequence watermark of the latest [`AgentTimelineItem`] reflected in a chat thread.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum TimelineSyncWatermark {
    /// No journal timeline entries have been applied to this thread yet.
    #[default]
    Empty,
    /// Journal timeline entries up through this sequence number are reflected in this thread.
    At(Seq),
}

impl TimelineSyncWatermark {
    /// Returns the watermark representing the highest sequence number present in `timeline`.
    #[must_use]
    pub fn from_timeline(timeline: &[AgentTimelineItem]) -> Self {
        timeline.iter().map(AgentTimelineItem::seq).max().map_or(Self::Empty, Self::At)
    }

    /// Whether `latest` contains journal entries newer than this watermark.
    #[must_use]
    pub const fn is_behind(self, latest: Self) -> bool {
        match (self, latest) {
            (_, Self::Empty) => false,
            (Self::Empty, Self::At(_)) => true,
            (Self::At(applied), Self::At(incoming)) => incoming.value() > applied.value(),
        }
    }
}

/// Whether live ACP streaming for a thread ran uninterrupted or was detached while a turn was in flight.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ThreadStreamCompleteness {
    /// Thread matches an uninterrupted stream or has been synchronized cleanly from the durable journal.
    #[default]
    Complete,
    /// Live ACP chunks or tool events are streaming into an active foreground turn.
    Streaming,
    /// The user switched away while a turn was in flight (or opened an already-running turn), so live ACP chunks
    /// may have been missed and the thread must reconcile against the durable journal once idle.
    DetachedMidTurn,
}

/// Per-thread journal timeline watermark and live-stream completeness state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ThreadSyncState {
    pub watermark: TimelineSyncWatermark,
    pub stream: ThreadStreamCompleteness,
}

/// Cached per-agent chat thread paired with its journal timeline synchronization metadata.
#[derive(Debug, Default)]
pub(crate) struct CachedAgentThread {
    pub thread: Thread,
    pub sync: ThreadSyncState,
}

/// Decides whether `apply_agent_detail` should rebuild the displayed thread from `detail.timeline` instead of
/// keeping the currently cached or live-streamed messages.
#[must_use]
pub(crate) const fn should_restore_thread_from_timeline(
    thread_is_empty: bool,
    is_running: bool,
    sync: ThreadSyncState,
    latest: TimelineSyncWatermark,
) -> bool {
    if matches!(latest, TimelineSyncWatermark::Empty) {
        return false;
    }
    if thread_is_empty {
        return true;
    }
    if is_running {
        return false;
    }
    sync.watermark.is_behind(latest) || matches!(sync.stream, ThreadStreamCompleteness::DetachedMidTurn)
}

pub fn build_stage_timeline_items(detail: &AgentDetail) -> Vec<AgentStageTimelineItem> {
    detail
        .timeline
        .iter()
        .enumerate()
        .map(|(idx, item)| {
            let id = u64::try_from(idx).unwrap_or(0);
            match item {
                AgentTimelineItem::UserTurn { generation, content, .. } => AgentStageTimelineItem {
                    id,
                    kind_label: text!("USER · gen {generation}"),
                    body: content.clone(),
                    is_divider: false,
                    is_error: false,
                },
                AgentTimelineItem::ToolStep { tool_name, summary, is_error, .. } => AgentStageTimelineItem {
                    id,
                    kind_label: text!(
                        "TOOL · {} {}",
                        tool_name.as_str(),
                        if *is_error {
                            "✗"
                        } else {
                            "✓"
                        }
                    ),
                    body: if summary.is_empty() {
                        Str::from_static("Settled")
                    } else {
                        summary.clone()
                    },
                    is_divider: false,
                    is_error: *is_error,
                },
                AgentTimelineItem::AssistantTurn { generation, text: reply, .. } => AgentStageTimelineItem {
                    id,
                    kind_label: text!("ASSISTANT · gen {generation}"),
                    body: reply.clone(),
                    is_divider: false,
                    is_error: false,
                },
                AgentTimelineItem::CompactionDivider { through_seq, summary, .. } => AgentStageTimelineItem {
                    id,
                    kind_label: text!("COMPACTED THROUGH #{}", through_seq.value()),
                    body: summary.clone(),
                    is_divider: true,
                    is_error: false,
                },
                AgentTimelineItem::GenerationHandoff { from_generation, to_generation, reason, .. } => {
                    AgentStageTimelineItem {
                        id,
                        kind_label: text!("HANDOFF · gen {from_generation} → gen {to_generation}"),
                        body: reason.clone(),
                        is_divider: true,
                        is_error: false,
                    }
                }
                AgentTimelineItem::StatusNote { detail: note, .. } => AgentStageTimelineItem {
                    id,
                    kind_label: Str::from_static("STATUS"),
                    body: note.clone(),
                    is_divider: true,
                    is_error: true,
                },
            }
        })
        .collect()
}

/// Resolves one timeline item's wall-clock Unix seconds from its recorded journal milliseconds, falling back to
/// `fallback_seconds` only when the journal entry recorded `0` (such as synthetic test entries).
const fn item_wall_seconds(recorded_at_millis: u64, fallback_seconds: u64) -> u64 {
    if recorded_at_millis == 0 {
        fallback_seconds
    } else {
        recorded_at_millis / 1000
    }
}

pub fn restore_thread_from_timeline(
    thread: &mut Thread,
    timeline: &[AgentTimelineItem],
    is_running: bool,
    now_seconds: u64,
    now_nanos: u64,
) {
    *thread = Thread::default();
    let mut has_open_tools = false;
    let mut last_tool_seconds = now_seconds;
    for item in timeline {
        let item_seconds = item_wall_seconds(item.recorded_at_millis(), now_seconds);
        let item_moment = Moment { wall_seconds: item_seconds, nanos: now_nanos };
        match item {
            AgentTimelineItem::UserTurn { content, attachment_count, .. } => {
                if has_open_tools {
                    thread.end_turn(Str::empty(), Moment { wall_seconds: last_tool_seconds, nanos: now_nanos });
                    has_open_tools = false;
                }
                let badge = if *attachment_count > 0 {
                    text!("{attachment_count} attachment(s)")
                } else {
                    Str::empty()
                };
                let _ = thread.asked(content.clone(), badge, item_seconds);
            }
            AgentTimelineItem::ToolStep { tool_use_id, tool_name, input, is_error, .. } => {
                let status = if *is_error {
                    ToolStatus::Failed
                } else {
                    ToolStatus::Done
                };
                let parsed_input = match input {
                    aethereal_bloomery_llm::ToolCallInput::Recorded(json) => Some(json.clone()),
                    aethereal_bloomery_llm::ToolCallInput::Truncated { preview, .. } => {
                        aethereal_data::Json::parse(preview.as_str(), &mut aethereal_data::Budget::new(1 << 16)).ok()
                    }
                    aethereal_bloomery_llm::ToolCallInput::Omitted => None,
                };
                let reported =
                    Reported { name: Some(Str::copy_str(tool_name.as_str())), title: None, input: parsed_input };
                thread.tool_began(tool_use_id.clone(), &reported, status, item_moment);
                last_tool_seconds = item_seconds;
                has_open_tools = true;
            }
            AgentTimelineItem::AssistantTurn { text: reply, .. } => {
                thread.end_turn(reply.clone(), item_moment);
                has_open_tools = false;
            }
            AgentTimelineItem::CompactionDivider { through_seq, summary, .. } => {
                if has_open_tools {
                    thread.end_turn(Str::empty(), Moment { wall_seconds: last_tool_seconds, nanos: now_nanos });
                    has_open_tools = false;
                }
                thread.notice(text!("*Compacted through #{}:* {summary}", through_seq.value()), item_seconds);
            }
            AgentTimelineItem::GenerationHandoff { from_generation, to_generation, reason, .. } => {
                if has_open_tools {
                    thread.end_turn(Str::empty(), Moment { wall_seconds: last_tool_seconds, nanos: now_nanos });
                    has_open_tools = false;
                }
                thread.notice(
                    text!("*Session handoff (gen {from_generation} → gen {to_generation}):* {reason}"),
                    item_seconds,
                );
            }
            AgentTimelineItem::StatusNote { detail, .. } => {
                if has_open_tools {
                    thread.end_turn(Str::empty(), Moment { wall_seconds: last_tool_seconds, nanos: now_nanos });
                    has_open_tools = false;
                }
                thread.notice(detail.clone(), item_seconds);
            }
        }
    }
    if !is_running && has_open_tools {
        thread.end_turn(Str::empty(), Moment { wall_seconds: last_tool_seconds, nanos: now_nanos });
    }
}

/// Derives a concise, sanitized initial tab title from a Draft agent's first prompt.
pub fn auto_title_from_prompt(prompt: &str) -> Str {
    let first_line = prompt.lines().find(|line| !line.trim().is_empty()).unwrap_or("").trim();
    let cleaned_words: Vec<&str> = first_line
        .split_whitespace()
        .filter(|word| !(word.starts_with(':') && word.ends_with(':') && word.len() > 2))
        .map(|word| word.trim_matches(|ch: char| matches!(ch, '#' | '*' | '`' | '>')))
        .filter(|word| !word.is_empty())
        .collect();
    let normalized = cleaned_words.join(" ");
    if normalized.is_empty() {
        return Str::from_static("Chat");
    }
    let max_chars = 24_usize;
    if normalized.chars().count() <= max_chars {
        return Str::from_owned(normalized);
    }
    let prefix: String = normalized.chars().take(max_chars.saturating_sub(1)).collect();
    let clipped = prefix
        .rfind(' ')
        .filter(|&idx| idx >= 10)
        .map_or(prefix.as_str(), |idx| &prefix[..idx])
        .trim_end_matches(|ch: char| ch.is_whitespace() || matches!(ch, ',' | '.' | ':' | ';'));
    text!("{clipped}…")
}

#[cfg(test)]
mod tests {
    use super::{
        ThreadStreamCompleteness, ThreadSyncState, TimelineSyncWatermark, restore_thread_from_timeline,
        should_restore_thread_from_timeline,
    };
    use crate::items::{format_exact_utc, format_time_ago};
    use aethereal_bloomery_desk_ui::thread::Thread;
    use aethereal_bloomery_journal::Seq;
    use aethereal_bloomery_llm::{ToolCallInput, ToolName, TurnStopReason};
    use aethereal_bloomery_views::AgentTimelineItem;
    use aethereal_data::Str;

    #[test]
    fn restore_thread_from_timeline_preserves_distinct_recorded_timestamps_and_utc_labels() {
        // Catches restoring a timeline stamping every message with `now_seconds` so all messages read "just now".
        let now_seconds = 1_750_000_600_u64;
        let first_prompt_seconds = now_seconds - 300;
        let tool_seconds = now_seconds - 180;
        let first_reply_seconds = now_seconds - 120;
        let second_prompt_seconds = now_seconds - 25;
        let synthetic_zero_reply_millis = 0_u64;

        let timeline = [
            AgentTimelineItem::UserTurn {
                seq: Seq::new(1),
                recorded_at_millis: first_prompt_seconds * 1000,
                generation: 1,
                content: Str::from_static("First prompt"),
                attachment_count: 0,
            },
            AgentTimelineItem::ToolStep {
                seq: Seq::new(2),
                recorded_at_millis: tool_seconds * 1000,
                generation: 1,
                tool_use_id: Str::from_static("tool_1"),
                tool_name: ToolName::parse("read_file").expect("tool name"),
                input: ToolCallInput::Omitted,
                summary: Str::from_static("Read source"),
                is_error: false,
            },
            AgentTimelineItem::AssistantTurn {
                seq: Seq::new(3),
                recorded_at_millis: first_reply_seconds * 1000,
                generation: 1,
                text: Str::from_static("First reply"),
                stop_reason: TurnStopReason::EndTurn,
            },
            AgentTimelineItem::UserTurn {
                seq: Seq::new(4),
                recorded_at_millis: second_prompt_seconds * 1000,
                generation: 1,
                content: Str::from_static("Follow-up prompt"),
                attachment_count: 0,
            },
            AgentTimelineItem::AssistantTurn {
                seq: Seq::new(5),
                recorded_at_millis: synthetic_zero_reply_millis,
                generation: 1,
                text: Str::from_static("Synthetic reply"),
                stop_reason: TurnStopReason::EndTurn,
            },
        ];

        let mut thread = Thread::default();
        restore_thread_from_timeline(&mut thread, &timeline, false, now_seconds, 9_000_000_000);

        let stamps: Vec<u64> = thread.messages().iter().map(|msg| msg.sent_wall_secs).collect();
        assert_eq!(
            stamps,
            vec![first_prompt_seconds, tool_seconds, first_reply_seconds, second_prompt_seconds, now_seconds]
        );

        let labels: Vec<Str> =
            thread.messages().iter().map(|msg| format_time_ago(msg.sent_wall_secs, now_seconds)).collect();
        assert_eq!(labels[0].as_str(), "5m ago");
        assert_eq!(labels[1].as_str(), "3m ago");
        assert_eq!(labels[2].as_str(), "2m ago");
        assert_eq!(labels[3].as_str(), "25s ago");
        assert_eq!(labels[4].as_str(), "just now");

        assert_eq!(format_exact_utc(stamps[0]), format_exact_utc(first_prompt_seconds));
        assert_ne!(format_exact_utc(stamps[0]), format_exact_utc(now_seconds));
        assert_eq!(format_exact_utc(stamps[2]), format_exact_utc(first_reply_seconds));
    }

    #[test]
    fn should_restore_reconciles_detached_mid_turn_and_advancing_journal_seq() {
        // Catches keeping truncated streamed prose when switching back after a background turn completes,
        // and catches rebuilding an already-synced idle thread when switching tabs with no new journal entries.
        let seq_two = TimelineSyncWatermark::At(Seq::new(2));
        let seq_four = TimelineSyncWatermark::At(Seq::new(4));

        assert!(
            should_restore_thread_from_timeline(
                false,
                false,
                ThreadSyncState { watermark: seq_two, stream: ThreadStreamCompleteness::DetachedMidTurn },
                seq_four,
            ),
            "detached mid-turn thread must restore when agent finishes at a newer seq"
        );
        assert!(
            should_restore_thread_from_timeline(
                false,
                false,
                ThreadSyncState { watermark: seq_two, stream: ThreadStreamCompleteness::Complete },
                seq_four,
            ),
            "idle cached thread behind journal seq must restore even if it already ended in partner prose"
        );
        assert!(
            !should_restore_thread_from_timeline(
                false,
                false,
                ThreadSyncState { watermark: seq_four, stream: ThreadStreamCompleteness::Complete },
                seq_four,
            ),
            "already-synced idle thread must not needlessly rebuild at the same seq"
        );
        assert!(
            !should_restore_thread_from_timeline(
                false,
                true,
                ThreadSyncState { watermark: seq_two, stream: ThreadStreamCompleteness::DetachedMidTurn },
                seq_four,
            ),
            "non-empty thread must not be wiped while the turn is still running"
        );
        assert!(
            should_restore_thread_from_timeline(true, true, ThreadSyncState::default(), seq_two,),
            "empty thread must restore existing journal history even while a turn is running"
        );
    }
}
