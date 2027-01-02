//! Direct guest-addressable [`Colony`] actor and protocol (`feature = "mail"`, Bloomery ADR-0005, ADR-0006).
//!
//! Decouples Bloomery's colony state, direct `/` tool results, and user actions from `StageBus`: UI guests (`Desk`)
//! and viewers address `path::<Colony>(())` directly without linking host ACP, Library, or substrate dependencies.

use crate::{
    AgentControl, AgentId, AgentLifetime, AgentStatus, AutoTriagePolicy, HeadRef, HumanInbox, InboxEntryId, Patch,
    PatchId, StageId,
};
use aethereal_actor::{Beginning, Ended, Fault, Speaks, Subscribers, Top, Turn, actor};
use aethereal_bloomery_journal::{Blob, Ref, Seq};
use aethereal_data::{ActorPath, Bound, KindName, Plain, Str};
use alloc::vec::Vec;

/// One `#[tool]` exported by a live colony agent, surfaced in Desk's `/` direct tool invocation menu.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.tool")]
pub struct ColonyTool {
    pub name: Str,
    pub description: Str,
}

/// Supervising parent relationship of one colony agent in [`ColonySnapshot`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.parent")]
pub enum ColonyParent {
    /// Top-level root agent supervised directly by the colony runtime.
    #[default]
    Root,
    /// Child agent spawned under `Agent(parent_id)`.
    Agent(AgentId),
}

impl ColonyParent {
    /// Returns the parent [`AgentId`] when this agent is a child.
    #[must_use]
    pub const fn agent_id(self) -> Option<AgentId> {
        match self {
            Self::Root => None,
            Self::Agent(id) => Some(id),
        }
    }
}

/// Effective code-source inheritance state of one colony agent without paired `Option`s.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.code_override")]
pub enum ColonyCodeOverride {
    /// Follows `engine/main` directly with no branch override.
    #[default]
    FollowingMain,
    /// Inherits the `codeBranch` override owned by ancestor agent `AgentId`.
    FollowingAncestor(AgentId),
    /// Owns its own local `codeBranch` override.
    LocalBranch(HeadRef),
}

impl ColonyCodeOverride {
    /// Returns the agent's own local `codeBranch`, when [`Self::LocalBranch`].
    #[must_use]
    pub const fn local_branch(&self) -> Option<&HeadRef> {
        match self {
            Self::LocalBranch(branch) => Some(branch),
            Self::FollowingMain | Self::FollowingAncestor(_) => None,
        }
    }

    /// Returns the ancestor [`AgentId`] whose `codeBranch` is inherited, when [`Self::FollowingAncestor`].
    #[must_use]
    pub const fn ancestor(&self) -> Option<AgentId> {
        match self {
            Self::FollowingAncestor(id) => Some(*id),
            Self::FollowingMain | Self::LocalBranch(_) => None,
        }
    }
}

/// Ephemeral auto-archive countdown state for a `Done` agent.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.archive_countdown")]
pub enum ColonyArchiveCountdown {
    /// No active countdown (persistent, active, or held by selection).
    #[default]
    Inactive,
    /// Auto-archive scheduled at Unix timestamp `millis`.
    DeadlineMillis(u64),
}

impl ColonyArchiveCountdown {
    /// Returns the scheduled Unix millisecond deadline when active.
    #[must_use]
    pub const fn deadline_millis(self) -> Option<u64> {
        match self {
            Self::Inactive => None,
            Self::DeadlineMillis(millis) => Some(millis),
        }
    }
}

/// Last-known-good compiled `.wasm` blob retained for rollback on compile failure.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.known_good_wasm")]
pub enum ColonyKnownGoodWasm {
    /// No compiled rollback `.wasm` recorded yet.
    #[default]
    Absent,
    /// Content-addressed rollback `.wasm` blob in `Journal`.
    Blob(Ref<Blob>),
}

impl ColonyKnownGoodWasm {
    /// Returns the rollback `.wasm` blob ref when present.
    #[must_use]
    pub const fn blob(self) -> Option<Ref<Blob>> {
        match self {
            Self::Absent => None,
            Self::Blob(blob) => Some(blob),
        }
    }
}

/// Selected agent focus reported to [`Colony`] (holds `Done` ephemeral auto-archive countdown).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.selected_agent")]
pub enum ColonySelectedAgent {
    /// No agent is currently selected.
    #[default]
    None,
    /// `agent_id` is currently focused in the UI.
    Selected(AgentId),
}

impl ColonySelectedAgent {
    /// Constructs a [`ColonySelectedAgent`] from an optional lookup result.
    #[must_use]
    pub const fn from_option(agent: Option<AgentId>) -> Self {
        match agent {
            None => Self::None,
            Some(id) => Self::Selected(id),
        }
    }

    /// Returns the focused [`AgentId`] when selected.
    #[must_use]
    pub const fn agent_id(self) -> Option<AgentId> {
        match self {
            Self::None => None,
            Self::Selected(id) => Some(id),
        }
    }
}

/// Ephemeral agent auto-archive policy configured on the colony runtime.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.archive_policy")]
pub enum ColonyArchivePolicy {
    /// Manual archive only (no automatic countdown).
    #[default]
    Manual,
    /// Automatically archive `Done` ephemeral agents after `seconds`.
    AfterSeconds(u64),
}

impl ColonyArchivePolicy {
    /// Constructs a policy from an optional duration in seconds.
    #[must_use]
    pub const fn from_option_seconds(seconds: Option<u64>) -> Self {
        match seconds {
            None => Self::Manual,
            Some(secs) => Self::AfterSeconds(secs),
        }
    }

    /// Returns the auto-archive delay in seconds when automatic archiving is enabled.
    #[must_use]
    pub const fn seconds(self) -> Option<u64> {
        match self {
            Self::Manual => None,
            Self::AfterSeconds(secs) => Some(secs),
        }
    }
}

/// Optional archetype override when creating a new root colony agent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.archetype_choice")]
pub enum ColonyArchetypeChoice {
    /// Use the default built-in `DefaultAgent` archetype.
    #[default]
    DefaultAgent,
    /// Use the explicit deployed `#[agent]` actor kind.
    Kind(KindName),
}

/// Optional update to the default compaction token threshold in [`ColonyAction::UpdateSettings`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.compact_threshold")]
pub enum ColonyCompactThreshold {
    /// Leave the current compaction threshold unchanged.
    #[default]
    Unchanged,
    /// Update the default compaction threshold to `tokens`.
    Tokens(u32),
}

/// Optional update to the default idle hibernation timeout in [`ColonyAction::UpdateSettings`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.idle_hibernate")]
pub enum ColonyIdleHibernate {
    /// Leave the current idle hibernation timeout unchanged.
    #[default]
    Unchanged,
    /// Update the default idle hibernation timeout to `seconds`.
    Seconds(u64),
}

/// One live colony agent record projected into [`ColonySnapshot`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.agent")]
pub struct ColonyAgent {
    pub agent_id: AgentId,
    pub path: ActorPath,
    pub crate_name: Str,
    pub label: Str,
    pub parent: ColonyParent,
    pub project: StageId,
    pub depth: u8,
    pub lifetime: AgentLifetime,
    pub status: AgentStatus,
    pub status_detail: Str,
    pub archived: bool,
    pub provider: Str,
    pub model: Str,
    pub code_override: ColonyCodeOverride,
    pub source_file: Str,
    pub tools: Vec<ColonyTool>,
    pub archive_countdown: ColonyArchiveCountdown,
    pub last_known_good_wasm: ColonyKnownGoodWasm,
}

/// One deployed `#[agent]` archetype discovered from `ACTIVE_AGENTS` (`bloomery.agents` WASM section).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.deployed_agent_info")]
pub struct ColonyDeployedAgent {
    pub actor_kind: KindName,
    pub label: Str,
    pub default_prompt: Str,
    pub offers_tooling: bool,
}

/// Compact pending patch entry carried on [`ColonySnapshot`] for Inbox cards and diff line counts.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.patch_summary")]
pub struct ColonyPatchSummary {
    pub patch: Patch,
    pub diff_text: Str,
}

/// Authoritative colony snapshot pushed directly from [`Colony`] to subscribed UI guests and viewers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.snapshot")]
pub struct ColonySnapshot {
    pub revision: u64,
    pub agents: Vec<ColonyAgent>,
    pub selected: ColonySelectedAgent,
    pub inbox: HumanInbox,
    pub patches: Vec<ColonyPatchSummary>,
    pub deployed_agents: Vec<ColonyDeployedAgent>,
    pub circuit_breaker_hops: u32,
    pub circuit_breaker_tripped: bool,
    pub max_spawn_depth: u8,
    pub max_autonomous_hops: u32,
    pub ephemeral_auto_archive: ColonyArchivePolicy,
    pub human_source_path: Str,
}

/// Result of a direct `0`-token `/` tool invocation executed against a live agent's `Tooling`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.direct_tool_result")]
pub struct ColonyToolResult {
    pub agent_id: AgentId,
    pub tool_name: Str,
    pub succeeded: bool,
    pub output: Str,
}

/// Hearing tuple required by subscribers calling [`SubscribeColony`].
pub type ColonyHearing = (ColonySnapshot, ColonyToolResult);

/// Hearing tuple required by the host colony runtime calling [`SubscribeColonyRuntime`].
pub type ColonyRuntimeHearing = (ColonyAction,);

/// Subscribes the sender to live [`ColonySnapshot`] and [`ColonyToolResult`] pushes from [`Colony`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.subscribe")]
pub struct SubscribeColony;

/// Unsubscribes the sender from [`Colony`] snapshot and tool result pushes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.unsubscribe")]
pub struct UnsubscribeColony;

/// Queries [`Colony`]'s latest cached [`ColonySnapshot`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.read_snapshot")]
pub struct ReadColonySnapshot;

/// Subscribes the host colony runtime to receive [`ColonyAction`] commands sent directly to [`Colony`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.subscribe_runtime")]
pub struct SubscribeColonyRuntime;

/// Publishes a refreshed [`ColonySnapshot`] from the host colony runtime (or test harness) to [`Colony`] subscribers.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.sync_snapshot")]
pub struct SyncColonySnapshot {
    pub snapshot: ColonySnapshot,
}

/// Publishes a direct `0`-token `/` [`ColonyToolResult`] from the host colony runtime to [`Colony`] subscribers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.emit_tool_result")]
pub struct EmitColonyToolResult(pub ColonyToolResult);

/// Typed colony runtime commands sent directly from `Desk` or `ViewerBridge` to `path::<Colony>(())`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.action")]
pub enum ColonyAction {
    /// Create a new root colony agent under `project`.
    CreateAgent {
        project: StageId,
        label: Str,
        archetype: ColonyArchetypeChoice,
        provider: Str,
        model: Str,
        lifetime: AgentLifetime,
    },
    /// Promote an ephemeral agent to [`AgentLifetime::Persistent`] (`Keep`).
    KeepAgent { agent_id: AgentId },
    /// Restore an archived agent as [`AgentLifetime::Persistent`].
    RestoreAgent { agent_id: AgentId, restore_subtree: bool },
    /// Apply a lifecycle control (`Pause`, `Resume`, `StopTurn`, `Archive`, `Wake`) with subtree cascades.
    ControlAgent { agent_id: AgentId, control: AgentControl, reason: Str },
    /// Notify the colony runtime which agent is currently selected (holds `Done` ephemeral auto-archive countdown).
    SelectAgent { selected: ColonySelectedAgent },
    /// Lazily open a local `codeBranch` override on a persistent agent.
    OpenCodeBranch { agent_id: AgentId, branch: HeadRef },
    /// Reset an agent's local `codeBranch` override back to inheriting its nearest code ancestor or `engine/main`.
    ResetCodeBranch { agent_id: AgentId },
    /// Monotonically promote an agent's `codeBranch` override (to nearest code ancestor or as a `Patch` to `HumanInbox`).
    PromoteCodeBranch { agent_id: AgentId, summary: Str, diff_text: Str, diff_blob: Ref<Blob>, build_ids: Vec<Seq> },
    /// Request a live hot-swap rebuild of an agent's `codeBranch`.
    HotSwapCodeBranch { agent_id: AgentId },
    /// Deliver human mail to `target`, resetting the autonomous turn circuit breaker.
    SendHumanMail { target: AgentId, body: Str },
    /// Directly invoke an agent's exported `#[tool]` at `0` LLM tokens via Composer `/`.
    InvokeAgentTool { agent_id: AgentId, tool_name: Str, arguments_json: Str },
    /// Mark one `HumanInbox` entry as read.
    MarkInboxRead { entry_id: InboxEntryId },
    /// Mark one `HumanInbox` entry as resolved.
    ResolveInboxEntry { entry_id: InboxEntryId },
    /// Mark any `HumanInbox` entry matching `patch_id` as resolved (after `Apply` or `Dismiss`).
    ResolvePatch { patch_id: PatchId },
    /// Update the live `HumanActor`'s [`AutoTriagePolicy`].
    SetHumanAutoTriage { policy: AutoTriagePolicy },
    /// Update colony guardrails, ephemeral auto-archive timer, and default compaction/idle policy.
    UpdateSettings {
        max_spawn_depth: u8,
        max_autonomous_hops: u32,
        ephemeral_auto_archive: ColonyArchivePolicy,
        compact_after_tokens: ColonyCompactThreshold,
        idle_hibernate: ColonyIdleHibernate,
    },
}

/// Startup configuration for [`Colony`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.config")]
pub struct ColonyConfig;

/// Guest-addressable root colony actor at `path::<Colony>(())` serving live [`ColonySnapshot`] and
/// [`ColonyToolResult`] subscriptions and forwarding [`ColonyAction`] commands to the host colony runtime
/// (Bloomery ADR-0005, ADR-0006).
#[derive(Bound)]
#[kind(name = "bloomery.colony")]
pub struct Colony {
    subscribers: Subscribers<ColonyHearing>,
    runtimes: Subscribers<ColonyRuntimeHearing>,
    snapshot: ColonySnapshot,
}

#[actor(parent = Top)]
impl Colony {
    #[allow(clippy::unnecessary_wraps, reason = "actor begin returns Result")]
    fn begin(_: ColonyConfig, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self { subscribers: Subscribers::new(), runtimes: Subscribers::new(), snapshot: ColonySnapshot::default() })
    }

    #[tell]
    fn subscribe(&mut self, _: SubscribeColony, turn: &mut Turn<'_, Self, Speaks<ColonyHearing>>) -> Result<(), Fault> {
        let who = *turn.from();
        let _ = self.subscribers.subscribe(turn, who);
        turn.to(who).send(&self.snapshot)?;
        Ok(())
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
    fn unsubscribe(&mut self, _: UnsubscribeColony, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.subscribers.unsubscribe(turn.sender());
        Ok(())
    }

    #[request]
    #[allow(clippy::unnecessary_wraps, reason = "actor request handler returns Result")]
    fn read_snapshot(&mut self, _: ReadColonySnapshot) -> Result<ColonySnapshot, Fault> {
        Ok(self.snapshot.clone())
    }

    #[tell]
    fn action(&mut self, action: ColonyAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.runtimes.references().is_empty() {
            turn.to(&self.runtimes).send(&action)?;
        }
        Ok(())
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
    fn subscribe_runtime(
        &mut self,
        _: SubscribeColonyRuntime,
        turn: &mut Turn<'_, Self, Speaks<ColonyRuntimeHearing>>,
    ) -> Result<(), Fault> {
        let who = *turn.from();
        let _ = self.runtimes.subscribe(turn, who);
        Ok(())
    }

    #[tell]
    fn sync_snapshot(&mut self, sync: SyncColonySnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.snapshot = sync.snapshot;
        if !self.subscribers.references().is_empty() {
            turn.to(&self.subscribers).send(&self.snapshot)?;
        }
        Ok(())
    }

    #[tell]
    fn emit_tool_result(&mut self, emit: EmitColonyToolResult, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.subscribers.references().is_empty() {
            turn.to(&self.subscribers).send(&emit.0)?;
        }
        Ok(())
    }

    #[ended]
    fn subscriber_ended(&mut self, ended: Ended) {
        self.subscribers.ended(&ended);
        self.runtimes.ended(&ended);
    }
}

#[cfg(feature = "host")]
impl<H: aethereal_substrate::Host> aethereal_substrate::Bootstrap<H> for Colony {
    const SECTION: &'static str = "colony";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        (): (),
        (): (),
        cx: &mut aethereal_substrate::Bootstrapping<'_, H, Self>,
    ) -> Result<(), aethereal_substrate::Unbuilt> {
        cx.begin(&(), ColonyConfig)?;
        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use aethereal_actor::{Answered, path};
    use aethereal_substrate::Engine;
    use aethereal_substrate::harness::{Bench, Harness, Unheard};
    use core::num::NonZeroUsize;

    #[derive(Debug, Default, Clone, Copy, Plain)]
    #[kind(name = "bloomery.colony.test_subscriber_cfg")]
    struct TestSubscriberCfg;

    #[derive(Debug, Default, Plain)]
    #[kind(name = "bloomery.colony.test_subscriber")]
    struct TestSubscriber {
        snapshots: Vec<u64>,
        tool_results: Vec<Str>,
    }

    #[actor(depends(Colony))]
    impl TestSubscriber {
        fn begin(_: TestSubscriberCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            turn.to(path::<Colony>(())).send(&SubscribeColony)?;
            Ok(Self::default())
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn on_snapshot(&mut self, snapshot: ColonySnapshot) -> Result<(), Fault> {
            self.snapshots.push(snapshot.revision);
            Ok(())
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn on_tool_result(&mut self, result: ColonyToolResult) -> Result<(), Fault> {
            self.tool_results.push(result.tool_name);
            Ok(())
        }

        #[tell]
        fn stop_listening(&mut self, _: UnsubscribeColony, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            turn.to(path::<Colony>(())).send(&UnsubscribeColony)?;
            Ok(())
        }
    }

    #[derive(Debug, Default, Clone, Copy, Plain)]
    #[kind(name = "bloomery.colony.test_runtime_cfg")]
    struct TestRuntimeCfg;

    #[derive(Debug, Default, Plain)]
    #[kind(name = "bloomery.colony.test_runtime")]
    struct TestRuntime {
        actions: Vec<ColonyAction>,
    }

    #[actor(depends(Colony))]
    impl TestRuntime {
        fn begin(_: TestRuntimeCfg, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            turn.to(path::<Colony>(())).send(&SubscribeColonyRuntime)?;
            Ok(Self::default())
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn on_action(&mut self, action: ColonyAction) -> Result<(), Fault> {
            self.actions.push(action);
            Ok(())
        }
    }

    #[test]
    fn colony_routes_snapshots_tool_results_actions_and_unsubscribes_cleanly() -> Result<(), Unheard> {
        // Catches dropped initial snapshot pushes, failed action routing to the host runtime, or lingering deliveries
        // after UnsubscribeColony.
        let engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0)
            .with_cycle::<()>()
            .add_root::<Colony>(&(), ColonyConfig)?
            .add_root::<TestRuntime>(&(), TestRuntimeCfg)?
            .add_root::<TestSubscriber>(&(), TestSubscriberCfg)?
            .ready();
        let mut harness = Harness::<Bench>::bare(engine)?;
        let colony = harness.root::<Colony>();
        let runtime = harness.root::<TestRuntime>();
        let sub = harness.root::<TestSubscriber>();
        harness.settle();

        assert_eq!(harness.state(sub)?.snapshots, alloc::vec![0]);

        harness.tell(
            colony,
            &SyncColonySnapshot { snapshot: ColonySnapshot { revision: 4, ..ColonySnapshot::default() } },
        )?;
        harness.tell(
            colony,
            &EmitColonyToolResult(ColonyToolResult {
                agent_id: AgentId::new(1),
                tool_name: Str::from_static("reset_budget"),
                succeeded: true,
                output: Str::from_static("ok"),
            }),
        )?;
        harness.tell(colony, &ColonyAction::KeepAgent { agent_id: AgentId::new(7) })?;
        harness.settle();

        assert_eq!(harness.state(sub)?.snapshots, alloc::vec![0, 4]);
        assert_eq!(harness.state(sub)?.tool_results, alloc::vec![Str::from_static("reset_budget")]);
        assert_eq!(harness.state(runtime)?.actions, alloc::vec![ColonyAction::KeepAgent { agent_id: AgentId::new(7) }]);

        let read = harness.ask(colony, &ReadColonySnapshot)?;
        harness.settle();
        assert_eq!(harness.answer(read)?, Answered::Yes(ColonySnapshot { revision: 4, ..ColonySnapshot::default() }));

        harness.tell(sub, &UnsubscribeColony)?;
        harness.settle();
        harness.tell(
            colony,
            &SyncColonySnapshot { snapshot: ColonySnapshot { revision: 5, ..ColonySnapshot::default() } },
        )?;
        harness.settle();
        assert_eq!(harness.state(sub)?.snapshots, alloc::vec![0, 4]);
        Ok(())
    }
}
