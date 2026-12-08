//! [`ToolGroup`]: the tool calls an agent made between two stretches of its prose, kept in the thread as one
//! collapsible bubble so the conversation reads in order without filling the reply bubbles with calls. Whether the
//! group's calls still run is its [`Burst`]; whether its list shows is its [`Fold`]: following the burst (open while it
//! runs, closed once it settles) until the person toggles it, and following again each time the group settles.

use aethereal_data::{Plain, Str, text};

#[cfg(test)]
mod tests;

/// The most characters of a tool's name a call's row shows before cutting it with an ellipsis, so a long title or
/// command keeps its row to one line.
const TOOL_CHARS: usize = 48;

/// How a tool call stands, as the agent last reported it.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.tool_status")]
pub enum ToolStatus {
    /// Asked for or running: the agent has not said how it ended.
    Running,
    /// It completed.
    Done,
    /// It failed, or was refused: a call whose permission is denied ends failed.
    Failed,
}

impl ToolStatus {
    /// The status an ACP tool call's `status` names: `completed` is done, `failed` failed, and `pending`,
    /// `in_progress`, or any other word still running.
    #[must_use]
    pub fn of_acp(status: &str) -> Self {
        match status {
            "completed" => Self::Done,
            "failed" => Self::Failed,
            _ => Self::Running,
        }
    }

    /// The word a call's row ends with.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
        }
    }
}

/// One tool call: the agent's id for it, the tool's name as its row shows it, and how it stands.
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "bloomery.tool_call")]
pub struct ToolCall {
    call: Str,
    tool: Str,
    status: ToolStatus,
}

impl ToolCall {
    /// The tool's name, or its title when the agent named none, cut to one line.
    #[must_use]
    pub const fn tool(&self) -> &Str {
        &self.tool
    }

    /// How it stands.
    #[must_use]
    pub const fn status(&self) -> ToolStatus {
        self.status
    }
}

/// Whether a group's calls still run.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.tool_burst")]
pub enum Burst {
    /// Its turn runs and no prose has followed it to its end: calls may still join it or move on.
    Running,
    /// The prose after it, or its whole turn, has ended.
    Settled,
}

/// How a group's list of calls is folded.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.tool_fold")]
pub enum Fold {
    /// As its burst is: open while it runs, so the calls can be watched, and closed once it settles.
    Following,
    /// Opened by the person.
    Opened,
    /// Closed by the person.
    Closed,
}

/// The tool calls an agent made between two stretches of its prose, in the order it began them.
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "bloomery.tool_group")]
pub struct ToolGroup {
    calls: Vec<ToolCall>,
    burst: Burst,
    fold: Fold,
}

impl ToolGroup {
    /// A group begun by the call `call` of the tool `tool`, standing at `status`: running, and following its burst.
    #[must_use]
    pub fn begun(call: Str, tool: &Str, status: ToolStatus) -> Self {
        Self {
            calls: vec![ToolCall { call, tool: one_line(tool), status }],
            burst: Burst::Running,
            fold: Fold::Following,
        }
    }

    /// Its calls, in the order the agent began them.
    #[must_use]
    pub fn calls(&self) -> &[ToolCall] {
        &self.calls
    }

    /// Whether its calls still run.
    #[must_use]
    pub const fn burst(&self) -> Burst {
        self.burst
    }

    /// How its list is folded.
    #[must_use]
    pub const fn fold(&self) -> Fold {
        self.fold
    }

    /// Whether it still takes calls: a running group is the one a new call of its turn joins.
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.burst == Burst::Running
    }

    /// Whether its list of calls shows.
    #[must_use]
    pub fn is_expanded(&self) -> bool {
        match self.fold {
            Fold::Following => self.burst == Burst::Running,
            Fold::Opened => true,
            Fold::Closed => false,
        }
    }

    /// Whether it holds the call `call`.
    #[must_use]
    pub fn holds(&self, call: &Str) -> bool {
        self.calls.iter().any(|held| held.call == *call)
    }

    /// The agent began, or reported again, the call `call` of the tool `tool`, standing at `status`: a call it already
    /// holds takes the new name and status, and a new one joins after the others.
    pub fn began(&mut self, call: Str, tool: &Str, status: ToolStatus) {
        let tool = one_line(tool);
        if let Some(held) = self.calls.iter_mut().find(|held| held.call == call) {
            held.tool = tool;
            held.status = status;
            return;
        }
        self.calls.push(ToolCall { call, tool, status });
    }

    /// The agent moved the call `call` on, which it holds: a name the update gives replaces the call's, and a status it
    /// gives is taken.
    pub fn moved(&mut self, call: &Str, tool: Option<&Str>, status: Option<ToolStatus>) {
        let Some(held) = self.calls.iter_mut().find(|held| held.call == *call) else {
            return;
        };
        if let Some(tool) = tool {
            held.tool = one_line(tool);
        }
        if let Some(status) = status {
            held.status = status;
        }
    }

    /// The prose after it, or its turn, ended: it takes no more calls and folds closed, the person's own fold given
    /// back to following, and a call the agent never reported ending ended with it, so none shows running on.
    pub fn settle(&mut self) {
        for held in &mut self.calls {
            if held.status == ToolStatus::Running {
                held.status = ToolStatus::Done;
            }
        }
        self.burst = Burst::Settled;
        self.fold = Fold::Following;
    }

    /// The person pressed its header: an open list closes and a closed one opens, while it runs or after.
    pub fn toggle(&mut self) {
        self.fold = if self.is_expanded() {
            Fold::Closed
        } else {
            Fold::Opened
        };
    }

    /// Its header's words: that it works while it runs, how many calls it made, and how many of them failed.
    #[must_use]
    pub fn title(&self) -> Str {
        let made = self.calls.len();
        let failed = self.calls.iter().filter(|held| held.status == ToolStatus::Failed).count();
        let calls = if made == 1 {
            "tool call"
        } else {
            "tool calls"
        };
        match (self.burst, failed) {
            (Burst::Running, 0) => text!("Working… ({made} {calls})"),
            (Burst::Running, _) => text!("Working… ({made} {calls}, {failed} failed)"),
            (Burst::Settled, 0) => text!("{made} {calls}"),
            (Burst::Settled, _) => text!("{made} {calls}, {failed} failed"),
        }
    }
}

/// `tool` on one line, cut to [`TOOL_CHARS`] characters with an ellipsis when it runs longer.
fn one_line(tool: &Str) -> Str {
    let first = match tool.split_once("\n") {
        Some((first, _)) => tool.slice(0..first.len()),
        None => tool.clone(),
    };
    let first = first.trim();
    match first.char_indices().nth(TOOL_CHARS) {
        Some((cut, _)) => text!("{}…", first.slice(0..cut).trim()),
        None => first,
    }
}
