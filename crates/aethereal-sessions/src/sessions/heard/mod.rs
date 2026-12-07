//! What a line of Claude Code's stream-json output says to the hub (ADR-0057): whether a turn began or ended, a
//! compaction began or ended, or a background task started or ended, and the id of Claude's own session it names.

#[cfg(test)]
mod tests;

use aethereal_data::{Budget, Json, JsonView, Str, read_json};

/// The letters of an id Claude Code names its sessions by: a UUID's.
const ID_LETTERS: usize = 36;

/// What an event of Claude's means to the hub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Heard {
    /// `system` `init`: a turn began, asked for or not.
    Init,
    /// `result`: a turn ended.
    Result,
    /// `system` `status` of `compacting`: Claude Code began to compact the session, as the hub's wind-down, the owner's
    /// `/compact`, or its own context running full asked.
    Compacting,
    /// `system` `compact_boundary`: the session was compacted.
    CompactBoundary,
    /// `system` `status` of anything else, or of none: Claude Code's status moved on, past any compaction.
    Status,
    /// `system` `task_started`: a background task of this id began.
    TaskStarted(String),
    /// `system` `task_notification`, or `task_updated` to a state it does not leave: the task of this id ended.
    TaskEnded(String),
    /// `control_request` `can_use_tool`: Claude Code asks, by the request's id, whether it may use `tool` with
    /// `input`, the JSON of the input it asked with, and waits for the answer (ADR-0057).
    Asked { request: String, tool: String, input: String },
    /// Anything else.
    Other,
}

/// What the line `line` says, and the id of Claude's session it names: none when it names none, or one that is not a
/// UUID, which is never passed on to a container's command.
#[must_use]
pub fn read(line: &str) -> (Heard, Option<Str>) {
    let Ok(tree) = read_json(line, &mut Budget::for_json(line)) else {
        return (Heard::Other, None);
    };
    let root = JsonView::root(&tree);
    let text = |name: &str| root.field(name)?.text();
    let session = text("session_id").filter(|id| is_uuid(id)).map(Str::copy_str);
    let kind = text("type");
    let subtype = text("subtype");
    let task = text("task_id").map(String::from);
    let status = text("status");
    let is_done = status.is_some_and(is_final);
    let is_compacting = status == Some("compacting");
    if kind == Some("control_request") {
        return (asked(root).unwrap_or(Heard::Other), session);
    }
    let heard = match (kind, subtype, task) {
        (Some("result"), _, _) => Heard::Result,
        (Some("system"), Some("init"), _) => Heard::Init,
        (Some("system"), Some("status"), _) if is_compacting => Heard::Compacting,
        (Some("system"), Some("status"), _) => Heard::Status,
        (Some("system"), Some("compact_boundary"), _) => Heard::CompactBoundary,
        (Some("system"), Some("task_started"), Some(task)) => Heard::TaskStarted(task),
        (Some("system"), Some("task_notification"), Some(task)) => Heard::TaskEnded(task),
        (Some("system"), Some("task_updated"), Some(task)) if is_done => Heard::TaskEnded(task),
        _ => Heard::Other,
    };

    (heard, session)
}

/// What a control request of Claude Code's, `root`, asks the owner: none for a request that asks them nothing, as
/// only `can_use_tool` does.
fn asked(root: JsonView<'_, '_>) -> Option<Heard> {
    let request = root.field("request_id")?.text()?;
    let asking = root.field("request")?;
    if asking.field("subtype")?.text() != Some("can_use_tool") {
        return None;
    }
    let tool = asking.field("tool_name")?.text()?;
    let input = asking.field("input").map_or_else(Json::empty_object, |input| input.json());

    Some(Heard::Asked { request: String::from(request), tool: String::from(tool), input: String::from(input.as_str()) })
}

/// Whether a task's status is one it does not leave.
fn is_final(status: &str) -> bool {
    matches!(status, "completed" | "failed" | "stopped" | "killed")
}

/// Whether `id` is a UUID, as Claude Code writes one: 36 of lowercase hex digits and dashes, the dashes where a
/// UUID's are.
fn is_uuid(id: &str) -> bool {
    let is_long = id.len() == ID_LETTERS;
    let is_spelled = id.bytes().enumerate().all(|(place, byte)| match place {
        8 | 13 | 18 | 23 => byte == b'-',
        _ => matches!(byte, b'0'..=b'9' | b'a'..=b'f'),
    });

    is_long && is_spelled
}
