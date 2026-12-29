//! Pure timeline projection, transcript thread restoration, and auto-title helpers for [`Desk`](crate::Desk).

use crate::items::AgentStageTimelineItem;
use aethereal_bloomery_desk_ui::thread::{Moment, Thread};
use aethereal_bloomery_desk_ui::tool_group::{Reported, ToolStatus};
use aethereal_bloomery_views::{AgentDetail, AgentTimelineItem};
use aethereal_data::{Str, text};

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

pub fn restore_thread_from_timeline(
    thread: &mut Thread,
    timeline: &[AgentTimelineItem],
    is_running: bool,
    now_secs: u64,
    now_nanos: u64,
) {
    *thread = Thread::default();
    let moment = Moment { wall_seconds: now_secs, nanos: now_nanos };
    let mut has_open_tools = false;
    for item in timeline {
        match item {
            AgentTimelineItem::UserTurn { content, attachment_count, .. } => {
                if has_open_tools {
                    thread.end_turn(Str::empty(), moment);
                    has_open_tools = false;
                }
                let badge = if *attachment_count > 0 {
                    text!("{attachment_count} attachment(s)")
                } else {
                    Str::empty()
                };
                let _ = thread.asked(content.clone(), badge, now_secs);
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
                thread.tool_began(tool_use_id.clone(), &reported, status, moment);
                has_open_tools = true;
            }
            AgentTimelineItem::AssistantTurn { text: reply, .. } => {
                thread.end_turn(reply.clone(), moment);
                has_open_tools = false;
            }
            AgentTimelineItem::CompactionDivider { through_seq, summary, .. } => {
                if has_open_tools {
                    thread.end_turn(Str::empty(), moment);
                    has_open_tools = false;
                }
                thread.notice(text!("*Compacted through #{}:* {summary}", through_seq.value()), now_secs);
            }
            AgentTimelineItem::GenerationHandoff { from_generation, to_generation, reason, .. } => {
                if has_open_tools {
                    thread.end_turn(Str::empty(), moment);
                    has_open_tools = false;
                }
                thread.notice(
                    text!("*Session handoff (gen {from_generation} → gen {to_generation}):* {reason}"),
                    now_secs,
                );
            }
            AgentTimelineItem::StatusNote { detail, .. } => {
                if has_open_tools {
                    thread.end_turn(Str::empty(), moment);
                    has_open_tools = false;
                }
                thread.notice(detail.clone(), now_secs);
            }
        }
    }
    if !is_running && has_open_tools {
        thread.end_turn(Str::empty(), moment);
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
