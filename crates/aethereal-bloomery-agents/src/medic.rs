//! Starter `0`-token reflex watcher agent (`BuildMedic`, Bloomery ADR-0005).
//!
//! [`BuildMedic`] tracks consecutive build failures per [`HeadRef`] in durable Rust actor state and reacts to
//! subscribed [`HeadMoved`], [`BuildCompleted`], and [`BuildFailed`] [`AgentEvent`] notifications at `0` LLM tokens.
//! Single transient failures stay strictly at `0` LLM tokens (`AgentStatus::Reflex`); once a branch reaches
//! `wake_threshold` consecutive failures, [`BuildMedic`] wakes its own LLM cortex via [`agent::prompt`] and forwards
//! completed diagnosis reports directly to live `HumanActor`'s logical `ActorPath`.

use aethereal_actor::{Anywhere, Beginning, Fault, Portability, Turn, Upgrades, actor};
use aethereal_bloomery_agent::{
    AgentControl, AgentEvent, AgentMail, AgentStatus, HeadRef, PromptRequest, TimerToken, TurnDone, agent,
    colony_human_path,
};
use aethereal_bloomery_build::{BuildCompleted, BuildFailed};
use aethereal_bloomery_journal::{HeadMoved, Seq};
use aethereal_data::{Plain, Str, text};
use aethereal_tools::{ToolSpec, tools};

/// Default number of consecutive build failures on one branch before [`BuildMedic`] wakes its LLM cortex.
pub const DEFAULT_WAKE_THRESHOLD: u32 = 2;

/// Durable per-branch build failure counters kept by [`BuildMedic`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.branch_failure_tracker")]
pub struct BranchFailureTracker {
    /// Current streak of consecutive failed builds on this branch (resets on any passing build).
    pub consecutive_failures: u32,
    /// Cumulative number of failed builds observed on this branch.
    pub total_failures: u32,
    /// Number of times this branch crossed `wake_threshold` and woke the LLM cortex.
    pub woken_count: u32,
    /// Sequence number of the most recently observed build for this branch.
    pub last_build_seq: Seq,
    /// Concise diagnostic text from the most recent failure (cleared on passing build).
    pub last_error: Str,
}

impl Default for BranchFailureTracker {
    fn default() -> Self {
        Self {
            consecutive_failures: 0,
            total_failures: 0,
            woken_count: 0,
            last_build_seq: Seq::ZERO,
            last_error: Str::empty(),
        }
    }
}

/// Paired [`HeadRef`] and [`BranchFailureTracker`] stored inside [`BuildMedic`]'s durable state.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.branch_failure_entry")]
pub struct BranchFailureEntry {
    /// Watched branch identity.
    pub branch: HeadRef,
    /// Failure streak and wake counters for `branch`.
    pub tracker: BranchFailureTracker,
}

/// Startup configuration for [`BuildMedic`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.build_medic_config")]
pub struct BuildMedicConfig {
    /// Consecutive build failures required on one branch before waking the LLM cortex (clamped to `>= 1`).
    pub wake_threshold: u32,
}

impl Default for BuildMedicConfig {
    fn default() -> Self {
        Self { wake_threshold: DEFAULT_WAKE_THRESHOLD }
    }
}

/// Typed build observation delivered to [`BuildMedic`] at `0` LLM tokens.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.observe_build_result")]
pub struct ObserveBuildResult {
    /// Branch that produced this build outcome.
    pub branch: HeadRef,
    /// Journal sequence number identifying this build run.
    pub build_seq: Seq,
    /// Whether the build compiled cleanly.
    pub succeeded: bool,
    /// Concise compiler error summary when `!succeeded`.
    pub diagnostic: Str,
}

/// Input payload for [`BuildMedic`]'s `set_wake_threshold` tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.set_wake_threshold_in")]
#[tool(name = "set_wake_threshold", output = SetWakeThresholdOut)]
pub struct SetWakeThresholdIn {
    /// New consecutive-failure threshold required before waking the LLM cortex (clamped to `>= 1`).
    pub wake_threshold: u32,
}

/// Output payload returned by [`BuildMedic`]'s `set_wake_threshold` tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.set_wake_threshold_out")]
pub struct SetWakeThresholdOut {
    /// Previous consecutive-failure threshold.
    pub previous: u32,
    /// Active consecutive-failure threshold after clamping to `>= 1`.
    pub current: u32,
}

/// Input payload for [`BuildMedic`]'s `read_branch_health` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.read_branch_health_in")]
#[tool(name = "read_branch_health", output = ReadBranchHealthOut)]
pub struct ReadBranchHealthIn {
    /// Branch whose failure counters should be inspected.
    pub branch: HeadRef,
}

/// Output payload returned by [`BuildMedic`]'s `read_branch_health` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.read_branch_health_out")]
pub struct ReadBranchHealthOut {
    /// Currently configured wake threshold.
    pub wake_threshold: u32,
    /// Current consecutive failure streak on the requested branch.
    pub consecutive_failures: u32,
    /// Total observed failures on the requested branch.
    pub total_failures: u32,
    /// Number of LLM cortex wakes triggered for the requested branch.
    pub woken_count: u32,
    /// Most recent failure diagnostic text recorded on the branch.
    pub last_error: Str,
}

/// Input payload for [`BuildMedic`]'s `reset_branch_failures` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.reset_branch_failures_in")]
#[tool(name = "reset_branch_failures", output = ResetBranchFailuresOut)]
pub struct ResetBranchFailuresIn {
    /// Branch whose consecutive failure streak should be cleared.
    pub branch: HeadRef,
}

/// Output payload returned by [`BuildMedic`]'s `reset_branch_failures` tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.reset_branch_failures_out")]
pub struct ResetBranchFailuresOut {
    /// Consecutive failure count before the reset.
    pub previous_consecutive: u32,
}

/// Input payload for [`BuildMedic`]'s `read_event_stats` tool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.read_event_stats_in")]
#[tool(name = "read_event_stats", output = ReadEventStatsOut)]
pub struct ReadEventStatsIn {}

/// Output payload returned by [`BuildMedic`]'s `read_event_stats` tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.read_event_stats_out")]
pub struct ReadEventStatsOut {
    /// Count of subscribed [`AgentEvent`] notifications processed at `0` LLM tokens.
    pub events_seen: u32,
    /// Most recent [`Seq`] delivered through [`BuildMedic::on_event`].
    pub last_event_seq: Seq,
    /// Count of `AgentMail` messages received by this watcher.
    pub mail_seen: u32,
}

/// Starter `0`-token reflex watcher monitoring consecutive build failures per [`HeadRef`] (Bloomery ADR-0005).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Portability, Upgrades)]
#[kind(name = "bloomery.agents.build_medic")]
pub struct BuildMedic {
    #[upgrade(default = DEFAULT_WAKE_THRESHOLD)]
    wake_threshold: u32,
    branches: Vec<BranchFailureEntry>,
    paused: bool,
    woken_turns: u32,
    #[upgrade(default = 0)]
    events_seen: u32,
    #[upgrade(default = Seq::ZERO)]
    last_event_seq: Seq,
    #[upgrade(default = 0)]
    mail_seen: u32,
}

impl BuildMedic {
    /// Current consecutive-failure threshold required before waking the LLM cortex.
    #[must_use]
    pub const fn wake_threshold(&self) -> u32 {
        self.wake_threshold
    }

    /// Number of times this watcher has woken its LLM cortex across all branches.
    #[must_use]
    pub const fn woken_turns(&self) -> u32 {
        self.woken_turns
    }

    /// Number of subscribed journal [`AgentEvent`] notifications processed at `0` LLM tokens.
    #[must_use]
    pub const fn events_seen(&self) -> u32 {
        self.events_seen
    }

    /// Journal sequence number of the most recent [`AgentEvent`] observed by `on_event`.
    #[must_use]
    pub const fn last_event_seq(&self) -> Seq {
        self.last_event_seq
    }

    /// Current durable tracker for `branch`, if any build outcomes have been observed for it.
    #[must_use]
    pub fn branch_tracker(&self, branch: &HeadRef) -> Option<&BranchFailureTracker> {
        self.branches.iter().find(|entry| &entry.branch == branch).map(|entry| &entry.tracker)
    }

    fn tracker_mut(&mut self, branch: &HeadRef) -> &mut BranchFailureTracker {
        if let Some(index) = self.branches.iter().position(|entry| &entry.branch == branch) {
            return &mut self.branches[index].tracker;
        }
        self.branches.push(BranchFailureEntry { branch: branch.clone(), tracker: BranchFailureTracker::default() });
        let last = self.branches.len().saturating_sub(1);
        &mut self.branches[last].tracker
    }
}

#[aethereal_bloomery_agent::agent(
    label = "Build Medic",
    prompt = "Inspect repeated build failures on a branch, diagnose root cause, and send a fix or patch to Human.",
    on = [HeadMoved, BuildCompleted, BuildFailed],
    bundle = false,
)]
#[tools]
#[actor(parent = Anywhere, key = u64)]
impl BuildMedic {
    fn begin(config: BuildMedicConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        agent::begin(turn)?;
        agent::offer_tools(turn, Self::tool_sheets(), turn.me().protocol())?;
        Ok(Self {
            wake_threshold: config.wake_threshold.max(1),
            branches: Vec::new(),
            paused: false,
            woken_turns: 0,
            events_seen: 0,
            last_event_seq: Seq::ZERO,
            mail_seen: 0,
        })
    }

    /// Updates the consecutive build-failure count required before waking [`BuildMedic`]'s LLM cortex.
    #[agent(shared)]
    #[tool(spec)]
    fn set_wake_threshold(&mut self, input: SetWakeThresholdIn) -> SetWakeThresholdOut {
        let previous = self.wake_threshold;
        self.wake_threshold = input.wake_threshold.max(1);
        SetWakeThresholdOut { previous, current: self.wake_threshold }
    }

    /// Reads the durable failure streak and wake statistics tracked for one [`HeadRef`].
    #[agent(shared)]
    #[tool(spec)]
    fn read_branch_health(&mut self, input: ReadBranchHealthIn) -> ReadBranchHealthOut {
        let tracker = self.branch_tracker(&input.branch);
        ReadBranchHealthOut {
            wake_threshold: self.wake_threshold,
            consecutive_failures: tracker.map_or(0, |entry| entry.consecutive_failures),
            total_failures: tracker.map_or(0, |entry| entry.total_failures),
            woken_count: tracker.map_or(0, |entry| entry.woken_count),
            last_error: tracker.map_or_else(Str::empty, |entry| entry.last_error.clone()),
        }
    }

    /// Resets the consecutive failure streak for one [`HeadRef`] without erasing cumulative totals.
    #[agent(shared)]
    #[tool(spec)]
    fn reset_branch_failures(&mut self, input: ResetBranchFailuresIn) -> ResetBranchFailuresOut {
        let previous_consecutive =
            self.branches.iter_mut().find(|entry| entry.branch == input.branch).map_or(0, |entry| {
                let previous = entry.tracker.consecutive_failures;
                entry.tracker.consecutive_failures = 0;
                entry.tracker.last_error = Str::empty();
                previous
            });
        ResetBranchFailuresOut { previous_consecutive }
    }

    /// Reads `0`-token event and mail counters tracked by [`BuildMedic`].
    #[agent(shared)]
    #[tool(spec)]
    fn read_event_stats(&mut self, _: ReadEventStatsIn) -> ReadEventStatsOut {
        ReadEventStatsOut {
            events_seen: self.events_seen,
            last_event_seq: self.last_event_seq,
            mail_seen: self.mail_seen,
        }
    }

    /// Processes a build outcome at `0` LLM tokens, waking the LLM cortex only when `wake_threshold` is reached.
    #[tell]
    fn observe_build(&mut self, outcome: ObserveBuildResult, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let wake_threshold = self.wake_threshold;
        let paused = self.paused;
        let entry = self.tracker_mut(&outcome.branch);
        entry.last_build_seq = outcome.build_seq;

        if outcome.succeeded {
            entry.consecutive_failures = 0;
            entry.last_error = Str::empty();
            if paused {
                return Ok(());
            }
            return agent::report_status(
                turn,
                AgentStatus::Resting,
                text!("{} green (seq {})", outcome.branch, outcome.build_seq.value()),
            );
        }

        entry.consecutive_failures = entry.consecutive_failures.saturating_add(1);
        entry.total_failures = entry.total_failures.saturating_add(1);
        entry.last_error = outcome.diagnostic.clone();
        let consecutive = entry.consecutive_failures;

        if paused || consecutive < wake_threshold {
            return agent::report_status(
                turn,
                AgentStatus::Reflex,
                text!("{} failure {consecutive}/{wake_threshold}", outcome.branch),
            );
        }

        entry.woken_count = entry.woken_count.saturating_add(1);
        self.woken_turns = self.woken_turns.saturating_add(1);
        agent::report_status(
            turn,
            AgentStatus::Thinking,
            text!("waking cortex for {} ({consecutive} failures)", outcome.branch),
        )?;
        agent::prompt(
            turn,
            text!(
                "Branch {} failed {consecutive} consecutive builds (latest seq {}): {}",
                outcome.branch,
                outcome.build_seq.value(),
                outcome.diagnostic
            ),
        )
    }

    #[agent]
    fn on_mail(&mut self, mail: AgentMail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.mail_seen = self.mail_seen.saturating_add(1);
        if self.paused {
            return Ok(());
        }
        agent::prompt_with(turn, PromptRequest { text: mail.body, attachments: mail.attachments })
    }

    #[agent]
    fn on_event(&mut self, event: AgentEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.events_seen = self.events_seen.saturating_add(1);
        self.last_event_seq = event.seq;
        if self.paused {
            return Ok(());
        }
        let detail = if event.is_kind::<HeadMoved>() {
            text!("observed HeadMoved seq {} (#{})", event.seq.value(), self.events_seen)
        } else if event.is_kind::<BuildCompleted>() {
            text!("observed BuildCompleted seq {} (#{})", event.seq.value(), self.events_seen)
        } else if event.is_kind::<BuildFailed>() {
            text!("observed BuildFailed seq {} (#{})", event.seq.value(), self.events_seen)
        } else {
            return Ok(());
        };
        agent::report_status(turn, AgentStatus::Reflex, detail)
    }

    #[agent]
    fn on_turn_done(&mut self, done: TurnDone, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let status = if done.succeeded() {
            AgentStatus::Resting
        } else {
            AgentStatus::Error
        };
        agent::report_status(turn, status, done.summary.clone())?;
        if done.succeeded() && !done.summary.is_empty() {
            let human_path = colony_human_path(turn.path());
            let mut mail = AgentMail::new(turn.path().clone(), done.summary);
            mail.attachments = done.attachments;
            agent::send_mail(turn, human_path, mail)?;
        }
        Ok(())
    }

    #[agent]
    fn on_timer(&mut self, token: TimerToken, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        agent::report_status(turn, AgentStatus::Reflex, text!("medic timer {}", token.raw()))
    }

    #[agent]
    fn on_control(&mut self, control: AgentControl, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match control {
            AgentControl::Pause => {
                self.paused = true;
                agent::interrupt(turn)?;
                agent::report_status(turn, AgentStatus::Paused, Str::from_static("watcher paused"))
            }
            AgentControl::Resume | AgentControl::Wake => {
                self.paused = false;
                agent::report_status(turn, AgentStatus::Resting, Str::from_static("watching builds"))
            }
            AgentControl::StopTurn => agent::interrupt(turn),
            AgentControl::Archive => {
                self.paused = true;
                agent::interrupt(turn)?;
                agent::withdraw_tools(turn)?;
                agent::report_status(turn, AgentStatus::Done, Str::from_static("watcher archived"))
            }
        }
    }
}
