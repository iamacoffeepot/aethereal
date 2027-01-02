//! Capability-gated [`ColonyControl`] protocol and colony data vocabulary (`feature = "mail"`, Bloomery ADR-0005,
//! ADR-0006).
//!
//! Decouples Bloomery's colony state, direct `/` tool results, and user actions from `StageBus` without a relay actor:
//! the single host `Colony` root provides an unforgeable [`ProtocolRef<ColonyControl>`] capability handed directly to
//! `Viewers` and pinned `Desk` guests via [`GrantColony`].

use crate::{
    AgentControl, AgentId, AgentLifetime, AgentStatus, AutoTriagePolicy, HeadRef, HumanInbox, InboxEntryId, Patch,
    PatchId, StageId,
};
use aethereal_actor::{ProtocolRef, protocol};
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

/// Selected agent focus reported over [`ColonyControl`] (holds `Done` ephemeral auto-archive countdown).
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

/// Authoritative colony snapshot pushed directly over [`ColonyControl`] to subscribed UI guests and viewers.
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

/// Subscribes the sender to live [`ColonySnapshot`] and [`ColonyToolResult`] pushes over [`ColonyControl`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.subscribe")]
pub struct SubscribeColony;

/// Unsubscribes the sender from [`ColonyControl`] snapshot and tool result pushes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.unsubscribe")]
pub struct UnsubscribeColony;

/// Queries the host `Colony` actor's latest live [`ColonySnapshot`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.colony.read_snapshot")]
pub struct ReadColonySnapshot;

/// Typed colony commands sent directly from `Desk` or `Viewers` over [`ProtocolRef<ColonyControl>`].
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

/// Capability-gated colony protocol served directly by the single host `Colony` root actor and handed out via
/// `Colony::bootstrap`'s `Provides = (ProtocolRef<ColonyControl>,)`.
#[protocol(
    SubscribeColony,
    UnsubscribeColony,
    ReadColonySnapshot(answers = ColonySnapshot),
    ColonyAction,
)]
pub struct ColonyControl;

/// Host-to-guest capability grant handing over `Colony`'s unforgeable [`ProtocolRef<ColonyControl>`] token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.colony.grant")]
pub struct GrantColony {
    pub colony: ProtocolRef<ColonyControl>,
}

/// Capability-gated binding to [`ColonyControl`] held by UI guests (`Desk`) and host coordinators (`Viewers`, `Boot`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "bloomery.colony.binding")]
pub enum ColonyBinding {
    /// No `ProtocolRef<ColonyControl>` granted (for example sandbox mode or standalone viewer tests).
    #[default]
    Unbound,
    /// Granted the unforgeable `ProtocolRef<ColonyControl>` pointing directly to the single host `Colony` actor.
    Bound(ProtocolRef<ColonyControl>),
}

impl ColonyBinding {
    /// Returns the granted [`ProtocolRef<ColonyControl>`] when bound.
    #[must_use]
    pub const fn colony(self) -> Option<ProtocolRef<ColonyControl>> {
        match self {
            Self::Unbound => None,
            Self::Bound(colony) => Some(colony),
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use aethereal_actor::{Answered, Beginning, Ended, Fault, Speaks, Subscribers, Top, Turn, actor};
    use aethereal_substrate::Engine;
    use aethereal_substrate::harness::{Bench, Harness, Unheard};
    use core::num::NonZeroUsize;

    #[derive(Debug, Default, Clone, Copy, Plain)]
    #[kind(name = "bloomery.colony.test_server_cfg")]
    struct TestColonyCfg;

    #[derive(Bound)]
    #[kind(name = "bloomery.colony.test_server")]
    struct TestColony {
        subscribers: Subscribers<ColonyHearing>,
        snapshot: ColonySnapshot,
        actions: Vec<ColonyAction>,
    }

    #[actor(parent = Top)]
    impl TestColony {
        #[allow(clippy::unnecessary_wraps, reason = "actor begin returns Result")]
        fn begin(_: TestColonyCfg, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            Ok(Self { subscribers: Subscribers::new(), snapshot: ColonySnapshot::default(), actions: Vec::new() })
        }

        #[tell]
        fn subscribe(
            &mut self,
            _: SubscribeColony,
            turn: &mut Turn<'_, Self, Speaks<ColonyHearing>>,
        ) -> Result<(), Fault> {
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
            self.actions.push(action);
            self.snapshot.revision += 1;
            if !self.subscribers.references().is_empty() {
                turn.to(&self.subscribers).send(&self.snapshot)?;
            }
            Ok(())
        }

        #[ended]
        fn subscriber_ended(&mut self, ended: Ended) {
            self.subscribers.ended(&ended);
        }
    }

    #[derive(Debug, Default, Clone, Copy, Plain)]
    #[kind(name = "bloomery.colony.test_subscriber_cfg")]
    struct TestSubscriberCfg;

    #[derive(Debug, Default, Bound)]
    #[kind(name = "bloomery.colony.test_subscriber")]
    struct TestSubscriber {
        binding: ColonyBinding,
        snapshots: Vec<u64>,
    }

    #[actor(parent = Top)]
    impl TestSubscriber {
        #[allow(clippy::unnecessary_wraps, reason = "actor begin returns Result")]
        fn begin(_: TestSubscriberCfg, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            Ok(Self::default())
        }

        #[tell]
        fn grant(&mut self, grant: GrantColony, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.binding = ColonyBinding::Bound(grant.colony);
            turn.to(grant.colony).send(&SubscribeColony)?;
            Ok(())
        }

        #[tell]
        fn on_snapshot(&mut self, snapshot: ColonySnapshot, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.snapshots.push(snapshot.revision);
            Ok(())
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn on_tool_result(&mut self, _: ColonyToolResult) -> Result<(), Fault> {
            Ok(())
        }

        #[tell]
        fn send_keep(&mut self, action: ColonyAction, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            if let ColonyBinding::Bound(colony) = self.binding {
                turn.to(colony).send(&action)?;
            }
            Ok(())
        }

        #[tell]
        fn stop_listening(&mut self, _: UnsubscribeColony, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            if let ColonyBinding::Bound(colony) = self.binding {
                turn.to(colony).send(&UnsubscribeColony)?;
            }
            Ok(())
        }
    }

    #[test]
    fn colony_control_ocap_grant_routes_snapshots_actions_and_unsubscribes_directly() -> Result<(), Unheard> {
        // Catches broken ProtocolRef<ColonyControl> capability grants, direct SubscribeColony / ColonyAction /
        // ReadColonySnapshot routing, or lingering deliveries after UnsubscribeColony.
        let engine = Engine::new(NonZeroUsize::MIN, 1 << 16, 0, 1 << 20, 0)
            .with_cycle::<()>()
            .add_root::<TestColony>(&(), TestColonyCfg)?
            .add_root::<TestSubscriber>(&(), TestSubscriberCfg)?
            .ready();
        let mut harness = Harness::<Bench>::bare(engine)?;
        let colony = harness.root::<TestColony>();
        let sub = harness.root::<TestSubscriber>();
        let control = colony.protocol::<ColonyControl>();

        harness.tell(sub, &GrantColony { colony: control })?;
        harness.settle();
        assert_eq!(harness.state(sub)?.snapshots, alloc::vec![0]);

        let keep = ColonyAction::KeepAgent { agent_id: AgentId::new(7) };
        harness.tell(sub, &keep)?;
        harness.settle();
        assert_eq!(harness.state(sub)?.snapshots, alloc::vec![0, 1]);
        assert_eq!(harness.state(colony)?.actions, alloc::vec![keep]);

        let read = harness.ask(colony, &ReadColonySnapshot)?;
        harness.settle();
        assert_eq!(harness.answer(read)?, Answered::Yes(ColonySnapshot { revision: 1, ..ColonySnapshot::default() }));

        harness.tell(sub, &UnsubscribeColony)?;
        harness.settle();
        harness.tell(sub, &ColonyAction::KeepAgent { agent_id: AgentId::new(8) })?;
        harness.settle();
        assert_eq!(harness.state(sub)?.snapshots, alloc::vec![0, 1]);

        Ok(())
    }
}
