//! [`ToolGroup`]: the tool calls an agent made between two stretches of its prose, kept in the thread as one
//! collapsible bubble so the conversation reads in order without filling the reply bubbles with calls. Whether the
//! group's calls still run is its [`Burst`], which keeps when it settled so its header says how long it worked; whether
//! its list shows is its [`Fold`]: following the burst (open while it runs, closed once it settles) until the person
//! toggles it, and following again each time the group settles. Each call keeps what the agent reported of it, which
//! its row says in a person's words (`label`) and its tooltip as the agent sent it.

mod label;
mod summary;

use aethereal_data::{Json, Plain, Str, text};
pub use label::fit_label;
pub use summary::{ActivityPill, ActivitySummary, PillTone};

#[cfg(test)]
mod tests;

/// The most characters of a call's name, title, or target a row or tooltip shows before cutting it with an ellipsis,
/// so a long title or command keeps its row to one line.
const TOOL_CHARS: usize = 48;

/// The most characters of a call's input its tooltip shows before cutting it with an ellipsis.
const INPUT_CHARS: usize = 160;

/// Nanoseconds in a second.
const SECOND_NANOS: u64 = 1_000_000_000;

/// How a tool call stands, as the agent last reported it.
#[derive(Plain, Debug, Clone, Copy, PartialEq, Eq)]
#[kind(name = "bloomery.tool_status")]
pub enum ToolStatus {
    /// Asked for or running: the agent has not said how it ended.
    Running,
    /// It completed.
    Done,
    /// It failed.
    Failed,
    /// The session refused it permission to run, so it never ran: kept whatever the agent reports of it after.
    Denied,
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
            Self::Denied => "denied",
        }
    }
}

/// What the agent reported of a call as it began it or moved it on: whichever of the tool's programmatic name, its
/// title, and its input the report carried.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reported {
    pub name: Option<Str>,
    pub title: Option<Str>,
    pub input: Option<Json>,
}

/// One tool call: the agent's id for it, the tool's programmatic name (the empty text when the agent named none), its
/// title, the file or folder its input names, its input as the agent sent it, and how it stands. Each text is on one
/// line and cut short, as a row and a tooltip show it.
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "bloomery.tool_call")]
pub struct ToolCall {
    call: Str,
    name: Str,
    title: Str,
    target: Str,
    input: Str,
    status: ToolStatus,
}

impl ToolCall {
    /// A call `call`, standing at `status`, with nothing reported of it yet but what `reported` carries.
    fn new(call: Str, reported: &Reported, status: ToolStatus) -> Self {
        let mut made =
            Self { call, name: Str::empty(), title: Str::empty(), target: Str::empty(), input: Str::empty(), status };
        made.report(reported);

        made
    }

    /// Takes what `reported` carries in place of what it held.
    fn report(&mut self, reported: &Reported) {
        if let Some(name) = &reported.name {
            self.name = one_line(name, TOOL_CHARS);
        }
        if let Some(title) = &reported.title {
            self.title = one_line(title, TOOL_CHARS);
        }
        if let Some(input) = &reported.input {
            self.target = one_line(&label::target_of(input), INPUT_CHARS);
            self.input = one_line(input.as_shared(), INPUT_CHARS);
        }
    }

    /// Takes `status` as the agent reports it, unless permission to run was denied: a call that never ran stays denied
    /// whatever the agent says of it after, as most report it failed.
    fn take(&mut self, status: ToolStatus) {
        if self.status != ToolStatus::Denied {
            self.status = status;
        }
    }

    /// What its row says of it, in a person's words (`label::describe`).
    #[must_use]
    pub fn label(&self) -> Str {
        label::describe(&self.name, &self.title, &self.target, self.status)
    }

    /// What its row says of it, shortened to fit within `max_chars` characters on a single line.
    #[must_use]
    pub fn label_within(&self, max_chars: usize) -> Str {
        fit_label(&self.label(), max_chars)
    }

    /// The tool as the agent named it, for its tooltip: its programmatic name, or its title when it named none.
    #[must_use]
    pub fn raw(&self) -> Str {
        if self.name.is_empty() {
            return self.title.clone();
        }
        self.name.clone()
    }

    /// Its input as the agent sent it, cut to one line: the empty text when it sent none.
    #[must_use]
    pub const fn input(&self) -> &Str {
        &self.input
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
    /// The prose after it, or its whole turn, ended at `ended_nanos` on the desk's clock.
    Settled { ended_nanos: u64 },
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

/// The tool calls an agent made between two stretches of its prose, in the order it began them, and when on the
/// desk's clock its first began.
#[derive(Plain, Debug, Clone, PartialEq, Eq)]
#[kind(name = "bloomery.tool_group")]
pub struct ToolGroup {
    calls: Vec<ToolCall>,
    began_nanos: u64,
    burst: Burst,
    fold: Fold,
}

impl ToolGroup {
    /// A group begun at `now_nanos` by the call `call`, `reported` so, standing at `status`: running, and following
    /// its burst.
    #[must_use]
    pub fn begun(call: Str, reported: &Reported, status: ToolStatus, now_nanos: u64) -> Self {
        Self {
            calls: vec![ToolCall::new(call, reported, status)],
            began_nanos: now_nanos,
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
            Fold::Following => self.is_running(),
            Fold::Opened => true,
            Fold::Closed => false,
        }
    }

    /// Whether it holds the call `call`.
    #[must_use]
    pub fn holds(&self, call: &Str) -> bool {
        self.calls.iter().any(|held| held.call == *call)
    }

    /// The agent began, or reported again, the call `call`, `reported` so, standing at `status`: a call it already
    /// holds takes what the report carries and the status, and a new one joins after the others.
    pub fn began(&mut self, call: Str, reported: &Reported, status: ToolStatus) {
        if let Some(held) = self.calls.iter_mut().find(|held| held.call == call) {
            held.report(reported);
            held.take(status);
            return;
        }
        self.calls.push(ToolCall::new(call, reported, status));
    }

    /// The agent moved the call `call` on, which it holds: what the update reports replaces the call's, and a status
    /// it gives is taken.
    pub fn moved(&mut self, call: &Str, reported: &Reported, status: Option<ToolStatus>) {
        let Some(held) = self.calls.iter_mut().find(|held| held.call == *call) else {
            return;
        };
        held.report(reported);
        if let Some(status) = status {
            held.take(status);
        }
    }

    /// The prose after it, or its turn, ended at `now_nanos`: it takes no more calls and folds closed, the person's own
    /// fold given back to following, and a call the agent never reported ending ended with it, so none shows running on.
    pub fn settle(&mut self, now_nanos: u64) {
        for held in &mut self.calls {
            if held.status == ToolStatus::Running {
                held.status = ToolStatus::Done;
            }
        }
        self.burst = Burst::Settled { ended_nanos: now_nanos.max(self.began_nanos) };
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

    /// The tools of its calls the session refused permission, in the order the agent began them.
    pub fn denied(&self) -> impl Iterator<Item = Str> + '_ {
        self.calls.iter().filter(|held| held.status == ToolStatus::Denied).map(ToolCall::raw)
    }

    /// How long it has worked at `now_nanos` while it runs, or worked from its first call until it settled.
    #[must_use]
    pub const fn worked_nanos(&self, now_nanos: u64) -> u64 {
        match self.burst {
            Burst::Running => now_nanos.saturating_sub(self.began_nanos),
            Burst::Settled { ended_nanos } => ended_nanos.saturating_sub(self.began_nanos),
        }
    }

    /// Its header's words at `now_nanos`: that it works, or worked, and for how long, how many calls it made, and how
    /// many of them failed, as `Working for 3s · 2 tool calls` and `Worked for 1m 12s · 3 tool calls, 1 failed`.
    #[must_use]
    pub fn title(&self, now_nanos: u64) -> Str {
        let made = self.calls.len();
        let failed = self.calls.iter().filter(|held| held.status == ToolStatus::Failed).count();
        let denied = self.denied().count();
        let calls = if made == 1 {
            "tool call"
        } else {
            "tool calls"
        };
        let works = match self.burst {
            Burst::Running => "Working",
            Burst::Settled { .. } => "Worked",
        };
        let worked = worked(self.worked_nanos(now_nanos));
        let failed_part = (failed > 0).then(|| text!("{failed} failed"));
        let denied_part = (denied > 0).then(|| text!("{denied} denied"));
        let issues =
            Str::join_non_empty([failed_part.as_deref().unwrap_or(""), denied_part.as_deref().unwrap_or("")], ", ");
        if issues.is_empty() {
            text!("{works} for {worked} · {made} {calls}")
        } else {
            text!("{works} for {worked} · {made} {calls}, {issues}")
        }
    }

    /// Deterministic 2-line scannable activity summary (headline, outcome pill, and inline phase trail) at `now_nanos`.
    #[must_use]
    pub fn activity_summary(&self, now_nanos: u64) -> ActivitySummary {
        summary::summarize(self, now_nanos)
    }
}

/// `nanos` as a header says how long a group worked: `<1s` under a second, whole seconds under a minute (`4s`), and
/// minutes and seconds (`1m 12s`) or hours and minutes (`2h 5m`) beyond.
#[must_use]
pub fn worked(nanos: u64) -> Str {
    let seconds = nanos / SECOND_NANOS;
    match seconds {
        0 => text!("<1s"),
        1..60 => text!("{seconds}s"),
        60..3600 => text!("{}m {}s", seconds / 60, seconds % 60),
        _ => text!("{}h {}m", seconds / 3600, seconds % 3600 / 60),
    }
}

/// `text` on one line, cut to `most` characters with an ellipsis when it runs longer.
fn one_line(text: &Str, most: usize) -> Str {
    let first = match text.split_once("\n") {
        Some((first, _)) => text.slice(0..first.len()),
        None => text.clone(),
    };
    let first = first.trim();
    match first.char_indices().nth(most) {
        Some((cut, _)) => text!("{}…", first.slice(0..cut).trim()),
        None => first,
    }
}
