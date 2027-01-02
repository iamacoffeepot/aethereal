//! Editable baseline `#[agent]` actor (`DefaultAgent`, Bloomery ADR-0005 §2.9).
//!
//! Fresh chat agents start on [`DefaultAgent`] instead of a non-WASM wrapper so any agent can immediately read its
//! own source file, add deterministic `0`-token reflexes (`on_mail`, `on_event`, `on_timer`, `on_build_event`),
//! durable state, or typed `#[tool]` actions, spawn and terminate child `#[agent]` actors directly beneath itself via
//! native Aethereal `turn.spawn_named::<AgentActor>` and `turn.terminate_child`, compile on its `codeBranch` via
//! `build`, and switch its live code source via its own `Caller`-guarded `set_code_source` tool.

use crate::medic::{BuildMedic, BuildMedicConfig};
use aethereal_actor::{Anywhere, Beginning, Fault, Level, Portability, Turn, Upgrades, actor};
use aethereal_bloomery_agent::{
    AgentActor, AgentControl, AgentEvent, AgentIdentity, AgentMail, AgentStateRestore, AgentStatus, CodeSource,
    CompactionPolicy, HeadRef, MAX_AGENT_STATE_BYTES, MailAttachment, PatchProposal, PromptRequest, TimerToken,
    TurnDone, agent, colony_human_path, colony_supervisor,
};
use aethereal_bloomery_journal::Seq;
use aethereal_data::{ActorPath, Budget, Kind, KindName, Migrate, PathSegment, Plain, Str, from_envelope_bytes, text};
use aethereal_tools::{Caller, ToolError, ToolSpec, tools};

/// Base token offset reserving internal idle-hibernation timer tokens away from user-scheduled timer tokens.
const IDLE_HIBERNATE_TIMER_BASE: u64 = 0x4944_4c45_0000_0000;

/// Source of [`DefaultAgent`]'s active compaction and idle-hibernation policy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agents.policy_source")]
pub enum PolicySource {
    /// Inherit the host's `(provider, model)` defaults delivered through [`AgentIdentity`].
    #[default]
    HostDefault,
    /// Explicitly overridden in actor configuration or via `set_compaction_policy`.
    Custom,
}

/// Optional compaction/idle policy override supplied in [`DefaultAgentConfig`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.policy_override")]
pub enum PolicyOverride {
    /// Use the host `(provider, model)` defaults delivered in [`AgentIdentity`].
    #[default]
    InheritFromHost,
    /// Pin an explicit actor-owned compaction and idle-hibernation policy.
    Custom(CompactionPolicy),
}

/// Armed state of [`DefaultAgent`]'s programmable idle-hibernation timer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.idle_timer_state")]
pub enum IdleTimerState {
    /// No idle hibernation timer is currently armed.
    #[default]
    Inactive,
    /// Idle hibernation timer armed for activity generation `generation` under `token`.
    Armed { generation: u64, token: TimerToken },
}

/// Target reviewer selector for [`DefaultAgent`]'s session-local, `Caller`-guarded `send_patch` tool.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.patch_reviewer")]
pub enum PatchReviewer {
    /// Route to this agent's direct supervising parent (when nested) or to `.../human` (when a root agent).
    #[default]
    DefaultSupervisor,
    /// Route directly to `.../human`.
    Human,
    /// Route to an explicit logical or concrete reviewer [`ActorPath`].
    Path(ActorPath),
}

/// Startup configuration for [`DefaultAgent`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.default_agent_config")]
pub struct DefaultAgentConfig {
    /// Initial durable note persisted in actor state and inspectable at `0` LLM tokens.
    pub note: Str,
    /// When `true`, handles simple `"ping"` mail at `0` LLM tokens with a `"pong"` reply instead of waking the cortex.
    pub auto_reply_enabled: bool,
    /// Optional explicit compaction and idle-hibernation policy overriding host `(provider, model)` defaults.
    pub policy: PolicyOverride,
}

/// Typed build notification handled by [`DefaultAgent::on_build_event`] at `0` LLM tokens.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.default_build_event")]
pub struct DefaultBuildEvent {
    /// Branch whose Sabi build completed or failed.
    pub branch: HeadRef,
    /// Journal sequence number of the build request.
    pub build_seq: Seq,
    /// Whether the build succeeded.
    pub succeeded: bool,
    /// Concise build summary or diagnostic line.
    pub summary: Str,
}

/// Input payload for [`DefaultAgent`]'s `read_self_state` tool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.read_self_state_in")]
#[tool(
    name = "read_self_state",
    output = ReadSelfStateOut,
    doc = "Reads this agent's durable counters, note, code source, and 0-token reflex settings without waking \
           its LLM cortex.",
)]
pub struct ReadSelfStateIn {}

/// Output payload returned by [`DefaultAgent`]'s `read_self_state` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.read_self_state_out")]
pub struct ReadSelfStateOut {
    /// Completed LLM cortex turns observed through `on_turn_done`.
    pub turn_count: u32,
    /// Deterministic `0`-token reflex invocations handled in Rust without waking the LLM.
    pub reflex_count: u32,
    /// Delayed non-blocking timer wakeups observed through `on_timer`.
    pub timer_count: u32,
    /// Subscribed [`AgentEvent`] notifications observed through `on_event`.
    pub event_count: u32,
    /// Incoming [`AgentMail`] messages received and handled through `on_mail`.
    pub mail_count: u32,
    /// Durable scratch note stored in actor state.
    pub last_note: Str,
    /// Whether the built-in `0`-token `"ping"` -> `"pong"` reflex is currently active.
    pub auto_reply_enabled: bool,
    /// Whether this agent is currently paused.
    pub paused: bool,
    /// Current live code source requested by this agent (`Inherit` or `Branch(HeadRef)`).
    pub code_source: CodeSource,
    /// Active compaction and idle-hibernation policy owned by this actor.
    pub policy: CompactionPolicy,
    /// Number of transcript compactions triggered by this actor.
    pub compaction_count: u32,
    /// Number of idle hibernations triggered by this actor.
    pub hibernation_count: u32,
}

/// Tri-state update for [`DefaultAgent`]'s built-in `0`-token `"ping"` -> `"pong"` reflex.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.auto_reply_update")]
pub enum AutoReplyUpdate {
    /// Leave the current `auto_reply_enabled` setting unchanged.
    #[default]
    Keep,
    /// Enable the built-in `0`-token `"ping"` -> `"pong"` reflex.
    Enabled,
    /// Disable the built-in `0`-token `"ping"` -> `"pong"` reflex.
    Disabled,
}

/// Whether [`DefaultAgent`] has received its authoritative host [`AgentIdentity`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.identity_binding")]
pub enum IdentityBinding {
    /// Host identity has not been delivered yet.
    #[default]
    Unbound,
    /// Authoritative host identity and unforgeable session scopes are bound.
    Bound(AgentIdentity),
}

/// Input payload for [`DefaultAgent`]'s `set_self_note` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.set_self_note_in")]
#[tool(
    name = "set_self_note",
    output = SetSelfNoteOut,
    doc = "Updates this agent's durable scratch note and sets or keeps the built-in `0`-token `ping` reflex.",
)]
pub struct SetSelfNoteIn {
    /// New durable note persisted in actor state.
    pub note: Str,
    /// Whether to keep, enable, or disable the `0`-token `"ping"` -> `"pong"` mail reflex.
    pub auto_reply: AutoReplyUpdate,
}

/// Output payload returned by [`DefaultAgent`]'s `set_self_note` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.set_self_note_out")]
pub struct SetSelfNoteOut {
    /// Previous durable note before this update.
    pub previous_note: Str,
    /// Active durable note after this update.
    pub current_note: Str,
    /// Active `auto_reply_enabled` flag after this update.
    pub auto_reply_enabled: bool,
}

/// Input payload for [`DefaultAgent`]'s `Caller`-guarded `set_code_source` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.set_code_source_in")]
#[tool(
    name = "set_code_source",
    output = SetCodeSourceOut,
    doc = "Switches this agent's live `#[agent]` WASM code source to `\"Inherit\"` (nearest ancestor or \
           `ACTIVE_AGENTS`) or `{\"Branch\": <HeadRef>}` (for example `{\"Branch\":{\"DeskAgent\":1}}` or \
           `{\"Branch\":{\"Branch\":\"my-branch\"}}`). Authorized strictly for the host owner, this agent's own ACP \
           session, or its direct supervising parent."
)]
pub struct SetCodeSourceIn {
    /// Target code source (`CodeSource::Inherit` or `CodeSource::Branch(HeadRef)`).
    pub source: CodeSource,
}

/// Output payload returned by [`DefaultAgent`]'s `set_code_source` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.set_code_source_out")]
pub struct SetCodeSourceOut {
    /// Newly requested code source sent over `AgentGuest::SetCodeSource`.
    pub source: CodeSource,
}

/// Input payload for [`DefaultAgent`]'s session-local, `Caller`-guarded `send_mail` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.send_mail_in")]
#[tool(
    name = "send_mail",
    output = SendMailOut,
    doc = "Sends asynchronous colony mail uniformly to a target colony-relative path (`human`, `default_agent:1`, \
           `default_agent:1/build_medic:2`) or full logical/concrete `ActorPath` (peer, parent, child, `human`, or \
           self). Authorized strictly for the host owner, this agent's own ACP session, or its direct supervising \
           parent.",
)]
pub struct SendMailIn {
    /// Target logical or concrete [`ActorPath`].
    pub to: ActorPath,
    /// Concise prose message body.
    pub body: Str,
    /// Optional typed ADR-0063 data links attached to this message.
    pub attachments: Vec<MailAttachment>,
}

/// Output payload returned by [`DefaultAgent`]'s `send_mail` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.send_mail_out")]
pub struct SendMailOut {
    /// Target [`ActorPath`] the mail was sent to over `AgentGuest::SendMail`.
    pub to: ActorPath,
}

/// Input payload for [`DefaultAgent`]'s session-local, `Caller`-guarded `send_patch` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.send_patch_in")]
#[tool(
    name = "send_patch",
    output = SendPatchOut,
    doc = "Sends a typed `PatchProposal` via colony mail to a reviewer actor (`DefaultSupervisor` routes to this \
           agent's direct parent or `.../human`, `Human` routes to `.../human`, or `{\"Path\": ...}` targets an \
           explicit reviewer `ActorPath`). Receiver-side verification checks the `(tree, crate)` Sabi build, \
           computes unified diff and Sabi evidence, and either delivers an enriched `Patch` into the reviewer's \
           inbox or bounces compile diagnostics back at 0 tokens. Authorized strictly for the host owner, this \
           agent's own ACP session, or its direct supervising parent.",
)]
pub struct SendPatchIn {
    /// Target reviewer (`DefaultSupervisor`, `Human`, or explicit `Path(ActorPath)`).
    pub reviewer: PatchReviewer,
    /// Typed patch proposal to mail for receiver-owned verification.
    pub proposal: PatchProposal,
}

/// Output payload returned by [`DefaultAgent`]'s `send_patch` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.send_patch_out")]
pub struct SendPatchOut {
    /// Logical [`ActorPath`] of the reviewer actor that received the `PatchProposal`.
    pub reviewer: ActorPath,
    /// Source branch carried by the sent proposal.
    pub branch: HeadRef,
}

/// Input payload for [`DefaultAgent`]'s session-local, `Caller`-guarded `set_compaction_policy` tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.set_compaction_policy_in")]
#[tool(
    name = "set_compaction_policy",
    output = SetCompactionPolicyOut,
    doc = "Updates this agent's own compaction token threshold and idle-hibernation timeout policy in Rust. \
           Authorized strictly for the host owner, this agent's own ACP session, or its direct supervising parent.",
)]
pub struct SetCompactionPolicyIn {
    /// Explicit policy to pin, or `InheritFromHost` to follow host `(provider, model)` defaults.
    pub policy: PolicyOverride,
}

/// Output payload returned by [`DefaultAgent`]'s `set_compaction_policy` tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.set_compaction_policy_out")]
pub struct SetCompactionPolicyOut {
    /// Active compaction and idle-hibernation policy after the update.
    pub policy: CompactionPolicy,
    /// Whether the policy now tracks host defaults or a custom override.
    pub source: PolicySource,
}

/// Startup configuration selector for [`DefaultAgent`]'s `spawn_child` tool.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.child_spawn_config")]
pub enum ChildSpawnConfig {
    /// Default startup configuration for the requested starter archetype (or empty plain bytes for custom unit-config
    /// archetypes).
    #[default]
    Default,
    /// Explicit startup configuration when spawning a child [`DefaultAgent`].
    DefaultAgent(DefaultAgentConfig),
    /// Explicit startup configuration when spawning a child [`BuildMedic`].
    BuildMedic(BuildMedicConfig),
}

/// Input payload for [`DefaultAgent`]'s session-local, `Caller`-guarded `spawn_child` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.spawn_child_in")]
#[tool(
    name = "spawn_child",
    output = SpawnChildOut,
    doc = "Spawns a replaceable child `#[agent]` actor directly beneath this agent via native Aethereal \
           `turn.spawn_named::<AgentActor>` at logical slot `key`. Authorized strictly for the host owner, this \
           agent's own ACP session, or its direct supervising parent.",
)]
pub struct SpawnChildIn {
    /// Qualified Aethereal actor kind name of the published `#[agent]` archetype to spawn.
    pub archetype: KindName,
    /// Logical child key (`u64`) beneath this agent's `ActorPath`.
    pub key: u64,
    /// Startup configuration for the spawned child.
    pub config: ChildSpawnConfig,
}

/// Output payload returned by [`DefaultAgent`]'s `spawn_child` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.spawn_child_out")]
pub struct SpawnChildOut {
    /// Child logical path beneath this agent's concrete path (`<self>/<archetype>:<key>`).
    pub child_path: ActorPath,
    /// Qualified archetype spawned.
    pub archetype: KindName,
    /// Logical child key allocated beneath this agent.
    pub key: u64,
}

/// Input payload for [`DefaultAgent`]'s session-local, `Caller`-guarded `terminate_child` tool.
#[derive(Debug, Clone, PartialEq, Eq, Plain, ToolSpec)]
#[kind(name = "bloomery.agents.terminate_child_in")]
#[tool(
    name = "terminate_child",
    output = TerminateChildOut,
    doc = "Forcefully terminates a direct child `#[agent]` actor (and its entire subtree) at `(archetype, key)` \
           via native Aethereal `turn.terminate_child`, automatically unbinding the logical slot for respawn. \
           Authorized strictly for the host owner, this agent's own ACP session, or its direct supervising parent.",
)]
pub struct TerminateChildIn {
    /// Qualified actor kind of the direct child to terminate.
    pub archetype: KindName,
    /// Logical child key (`u64`) beneath this agent.
    pub key: u64,
}

/// Output payload returned by [`DefaultAgent`]'s `terminate_child` tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.agents.terminate_child_out")]
pub struct TerminateChildOut {
    /// Whether a live direct child existed at `(archetype, key)` and termination was staged.
    pub terminated: bool,
}

/// Durable state checkpoint of [`DefaultAgent`] persisted as an ADR-0063 envelope across Bloomery restarts.
///
/// Whether it is paused is not among it: the colony holds that, and tells each actor that comes to stand for the agent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.agents.default_agent_state")]
pub struct DefaultAgentState {
    /// Completed LLM cortex turns recorded by `on_turn_done`.
    #[migrate(default = 0)]
    pub turn_count: u32,
    /// Deterministic `0`-token reflex invocations handled in Rust.
    #[migrate(default = 0)]
    pub reflex_count: u32,
    /// Delayed non-blocking timer wakeups recorded by `on_timer`.
    #[migrate(default = 0)]
    pub timer_count: u32,
    /// Subscribed journal or stage events recorded by `on_event`.
    #[migrate(default = 0)]
    pub event_count: u32,
    /// Incoming colony mail messages handled by `on_mail`.
    #[migrate(default = 0)]
    pub mail_count: u32,
    /// Durable scratch note stored in actor state.
    #[migrate(default = Str::empty())]
    pub last_note: Str,
    /// Whether the built-in `0`-token `"ping"` -> `"pong"` reflex is active.
    #[migrate(default = false)]
    pub auto_reply_enabled: bool,
    /// Last live code source requested through `set_code_source`.
    #[migrate(default = CodeSource::Inherit)]
    pub code_source: CodeSource,
    /// Active compaction and idle-hibernation policy owned by this actor.
    #[migrate(default = CompactionPolicy::default())]
    pub policy: CompactionPolicy,
    /// Whether `policy` tracks host defaults or an explicit custom override.
    #[migrate(default = PolicySource::HostDefault)]
    pub policy_source: PolicySource,
    /// Number of transcript compactions triggered by this actor.
    #[migrate(default = 0)]
    pub compaction_count: u32,
    /// Number of idle hibernations triggered by this actor.
    #[migrate(default = 0)]
    pub hibernation_count: u32,
}

/// Real editable baseline `#[agent]` WASM actor for general Bloomery chat agents (Bloomery ADR-0005 §2.9).
///
/// Edit this file on your `codeBranch` to specialize reflexes, timers, durable state, or offered `#[tool]` methods,
/// compile via `build`, and switch your live code source via your session-local `set_code_source` tool.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain, Portability, Upgrades)]
#[kind(name = "bloomery.agents.default_agent")]
pub struct DefaultAgent {
    turn_count: u32,
    reflex_count: u32,
    timer_count: u32,
    #[upgrade(default = 0)]
    event_count: u32,
    #[upgrade(default = 0)]
    mail_count: u32,
    last_note: Str,
    auto_reply_enabled: bool,
    paused: bool,
    identity: IdentityBinding,
    code_source: CodeSource,
    #[upgrade(default = CompactionPolicy::default())]
    policy: CompactionPolicy,
    #[upgrade(default = PolicySource::HostDefault)]
    policy_source: PolicySource,
    #[upgrade(default = 0)]
    idle_generation: u64,
    #[upgrade(default = IdleTimerState::Inactive)]
    idle_timer: IdleTimerState,
    #[upgrade(default = 0)]
    compaction_count: u32,
    #[upgrade(default = 0)]
    hibernation_count: u32,
}

impl DefaultAgent {
    /// Number of completed LLM cortex turns recorded by `on_turn_done`.
    #[must_use]
    pub const fn turn_count(&self) -> u32 {
        self.turn_count
    }

    /// Number of `0`-token Rust reflex invocations handled without waking the LLM cortex.
    #[must_use]
    pub const fn reflex_count(&self) -> u32 {
        self.reflex_count
    }

    /// Number of delayed timer wakeups handled by `on_timer`.
    #[must_use]
    pub const fn timer_count(&self) -> u32 {
        self.timer_count
    }

    /// Number of subscribed journal [`AgentEvent`] notifications handled by `on_event`.
    #[must_use]
    pub const fn event_count(&self) -> u32 {
        self.event_count
    }

    /// Number of incoming [`AgentMail`] messages handled by `on_mail`.
    #[must_use]
    pub const fn mail_count(&self) -> u32 {
        self.mail_count
    }

    /// Current durable scratch note stored in actor state.
    #[must_use]
    pub const fn last_note(&self) -> &Str {
        &self.last_note
    }

    /// Whether the built-in `0`-token `"ping"` -> `"pong"` reflex is enabled.
    #[must_use]
    pub const fn auto_reply_enabled(&self) -> bool {
        self.auto_reply_enabled
    }

    /// Whether this agent is currently paused.
    #[must_use]
    pub const fn is_paused(&self) -> bool {
        self.paused
    }

    /// Last authoritative colony identity and unforgeable session scopes delivered by the host.
    #[must_use]
    pub const fn identity(&self) -> &IdentityBinding {
        &self.identity
    }

    /// Current code source last requested through `set_code_source`.
    #[must_use]
    pub const fn code_source(&self) -> &CodeSource {
        &self.code_source
    }

    fn is_authorized_caller(&self, caller: Caller) -> bool {
        match caller {
            Caller::Owner => true,
            Caller::Scoped { scope } => match &self.identity {
                IdentityBinding::Bound(identity) => identity.is_authorized_controller(Caller::Scoped { scope }),
                IdentityBinding::Unbound => false,
            },
            Caller::Session { .. } => false,
        }
    }

    /// Active compaction and idle-hibernation policy owned by this actor.
    #[must_use]
    pub const fn policy(&self) -> CompactionPolicy {
        self.policy
    }

    /// Number of transcript compactions triggered by this actor.
    #[must_use]
    pub const fn compaction_count(&self) -> u32 {
        self.compaction_count
    }

    /// Number of idle hibernations triggered by this actor.
    #[must_use]
    pub const fn hibernation_count(&self) -> u32 {
        self.hibernation_count
    }

    fn sender_logical_path(&self, turn: &Turn<'_, Self>) -> ActorPath {
        match &self.identity {
            IdentityBinding::Bound(identity) => identity.path.clone(),
            IdentityBinding::Unbound => turn.path().clone(),
        }
    }

    fn resolve_patch_reviewer(&self, reviewer: PatchReviewer, turn: &Turn<'_, Self>) -> ActorPath {
        let sender = self.sender_logical_path(turn);
        match reviewer {
            PatchReviewer::Path(path) => path,
            PatchReviewer::Human => colony_human_path(&sender),
            PatchReviewer::DefaultSupervisor => {
                let supervisor = colony_supervisor(&sender);
                match sender.parent() {
                    Some(parent) if parent != supervisor => parent,
                    _ => colony_human_path(&sender),
                }
            }
        }
    }

    fn disarm_idle_timer(&mut self) {
        self.idle_generation = self.idle_generation.saturating_add(1);
        self.idle_timer = IdleTimerState::Inactive;
    }

    fn durable_state(&self) -> DefaultAgentState {
        DefaultAgentState {
            turn_count: self.turn_count,
            reflex_count: self.reflex_count,
            timer_count: self.timer_count,
            event_count: self.event_count,
            mail_count: self.mail_count,
            last_note: self.last_note.clone(),
            auto_reply_enabled: self.auto_reply_enabled,
            code_source: self.code_source.clone(),
            policy: self.policy,
            policy_source: self.policy_source,
            compaction_count: self.compaction_count,
            hibernation_count: self.hibernation_count,
        }
    }

    fn persist_state(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        agent::save_state(turn, &self.durable_state())
    }
}

#[aethereal_bloomery_agent::agent(
    label = "DefaultAgent",
    prompt = "Help the human build, verify, and evolve Bloomery stages or agents. Read your own source file from \
              [Self: ...], edit on your branch, compile via `build`, call your session-local `set_code_source` tool \
              to preview live on your branch, and send a typed `PatchProposal` via your session-local `send_patch` \
              tool for receiver-side verification and review.",
    bundle = false
)]
#[tools]
#[actor(parent = Anywhere, key = u64)]
impl DefaultAgent {
    fn begin(config: DefaultAgentConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        agent::begin(turn)?;
        agent::offer_tools(turn, Self::tool_sheets(), turn.me().protocol())?;
        let (policy, policy_source) = match config.policy {
            PolicyOverride::InheritFromHost => (CompactionPolicy::default(), PolicySource::HostDefault),
            PolicyOverride::Custom(custom) => (custom, PolicySource::Custom),
        };
        Ok(Self {
            turn_count: 0,
            reflex_count: 0,
            timer_count: 0,
            event_count: 0,
            mail_count: 0,
            last_note: config.note,
            auto_reply_enabled: config.auto_reply_enabled,
            paused: false,
            identity: IdentityBinding::Unbound,
            code_source: CodeSource::Inherit,
            policy,
            policy_source,
            idle_generation: 0,
            idle_timer: IdleTimerState::Inactive,
            compaction_count: 0,
            hibernation_count: 0,
        })
    }

    /// Returns this agent's durable counters, note, code source, and reflex state at `0` LLM tokens.
    #[tool(spec)]
    fn read_self_state(&mut self, _: ReadSelfStateIn) -> ReadSelfStateOut {
        ReadSelfStateOut {
            turn_count: self.turn_count,
            reflex_count: self.reflex_count,
            timer_count: self.timer_count,
            event_count: self.event_count,
            mail_count: self.mail_count,
            last_note: self.last_note.clone(),
            auto_reply_enabled: self.auto_reply_enabled,
            paused: self.paused,
            code_source: self.code_source.clone(),
            policy: self.policy,
            compaction_count: self.compaction_count,
            hibernation_count: self.hibernation_count,
        }
    }

    /// Updates this agent's durable note and optional `auto_reply_enabled` flag at `0` LLM tokens.
    #[tool(spec)]
    fn set_self_note(&mut self, input: SetSelfNoteIn, turn: &mut Turn<'_, Self>) -> Result<SetSelfNoteOut, ToolError> {
        let previous_note = core::mem::replace(&mut self.last_note, input.note);
        match input.auto_reply {
            AutoReplyUpdate::Keep => {}
            AutoReplyUpdate::Enabled => self.auto_reply_enabled = true,
            AutoReplyUpdate::Disabled => self.auto_reply_enabled = false,
        }
        self.reflex_count = self.reflex_count.saturating_add(1);
        self.persist_state(turn)?;
        Ok(SetSelfNoteOut {
            previous_note,
            current_note: self.last_note.clone(),
            auto_reply_enabled: self.auto_reply_enabled,
        })
    }

    /// Switches this agent's live `#[agent]` WASM code source (`Inherit` or `Branch(head)`), strictly allowing only
    /// `Caller::Owner`, this agent's own ACP session `ToolScope`, or its direct supervising parent's `ToolScope`.
    #[tool(spec)]
    fn set_code_source(
        &mut self,
        input: SetCodeSourceIn,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<SetCodeSourceOut, ToolError> {
        if !self.is_authorized_caller(caller) {
            return Err(ToolError::refused(Str::from_static(
                "unauthorized caller: only the host owner, this agent's own session, or its direct parent may call                  `set_code_source`",
            )));
        }
        agent::set_code_source(turn, input.source.clone())?;
        self.code_source = input.source.clone();
        self.reflex_count = self.reflex_count.saturating_add(1);
        self.persist_state(turn)?;
        Ok(SetCodeSourceOut { source: input.source })
    }

    /// Sends asynchronous colony mail uniformly to a logical or concrete [`ActorPath`] over `AgentGuest::SendMail`,
    /// strictly allowing only `Caller::Owner`, this agent's own ACP session, or its direct supervising parent.
    #[tool(spec)]
    fn send_mail(
        &mut self,
        input: SendMailIn,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<SendMailOut, ToolError> {
        if !self.is_authorized_caller(caller) {
            return Err(ToolError::refused(Str::from_static(
                "unauthorized caller: only the host owner, this agent's own session, or its direct parent may call                  `send_mail`",
            )));
        }
        let mut mail = AgentMail::new(self.sender_logical_path(turn), input.body);
        mail.attachments = input.attachments;
        agent::send_mail(turn, input.to.clone(), mail)?;
        self.reflex_count = self.reflex_count.saturating_add(1);
        self.persist_state(turn)?;
        Ok(SendMailOut { to: input.to })
    }

    /// Sends a typed [`PatchProposal`] via colony mail to the selected reviewer actor (`DefaultSupervisor`, `Human`,
    /// or explicit `Path`), strictly allowing only `Caller::Owner`, this agent's own ACP session, or its direct
    /// supervising parent.
    #[tool(spec)]
    fn send_patch(
        &mut self,
        input: SendPatchIn,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<SendPatchOut, ToolError> {
        if !self.is_authorized_caller(caller) {
            return Err(ToolError::refused(Str::from_static(
                "unauthorized caller: only the host owner, this agent's own session, or its direct parent may call `send_patch`",
            )));
        }
        let reviewer = self.resolve_patch_reviewer(input.reviewer, turn);
        let branch = input.proposal.branch.clone();
        let mail = AgentMail::patch_proposal(self.sender_logical_path(turn), input.proposal);
        agent::send_mail(turn, reviewer.clone(), mail)?;
        self.reflex_count = self.reflex_count.saturating_add(1);
        self.persist_state(turn)?;
        Ok(SendPatchOut { reviewer, branch })
    }

    /// Updates this agent's own programmable compaction threshold and idle-hibernation timeout policy.
    #[tool(spec)]
    fn set_compaction_policy(
        &mut self,
        input: SetCompactionPolicyIn,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<SetCompactionPolicyOut, ToolError> {
        if !self.is_authorized_caller(caller) {
            return Err(ToolError::refused(Str::from_static(
                "unauthorized caller: only the host owner, this agent's own session, or its direct parent may call `set_compaction_policy`",
            )));
        }
        match input.policy {
            PolicyOverride::InheritFromHost => {
                self.policy_source = PolicySource::HostDefault;
                if let IdentityBinding::Bound(identity) = &self.identity {
                    self.policy = identity.policy;
                }
            }
            PolicyOverride::Custom(custom) => {
                self.policy_source = PolicySource::Custom;
                self.policy = custom;
            }
        }
        self.reflex_count = self.reflex_count.saturating_add(1);
        self.persist_state(turn)?;
        Ok(SetCompactionPolicyOut { policy: self.policy, source: self.policy_source })
    }

    /// Spawns a replaceable child `#[agent]` directly beneath this agent via native Aethereal
    /// `turn.spawn_named::<AgentActor>`, strictly allowing only `Caller::Owner`, this agent's own ACP session, or its
    /// direct supervising parent.
    #[tool(spec)]
    fn spawn_child(
        &mut self,
        input: SpawnChildIn,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<SpawnChildOut, ToolError> {
        if !self.is_authorized_caller(caller) {
            return Err(ToolError::refused(Str::from_static(
                "unauthorized caller: only the host owner, this agent's own session, or its direct parent may call                  `spawn_child`",
            )));
        }

        let spawn_result = if input.archetype == BuildMedic::NAME {
            let cfg = match input.config {
                ChildSpawnConfig::Default => BuildMedicConfig::default(),
                ChildSpawnConfig::BuildMedic(cfg) => cfg,
                ChildSpawnConfig::DefaultAgent(_) => {
                    return Err(ToolError::refused(Str::from_static(
                        "DefaultAgentConfig cannot be used to spawn BuildMedic",
                    )));
                }
            };
            turn.spawn_named::<AgentActor>(&input.archetype, &input.key, &cfg)
        } else if input.archetype == Self::NAME {
            let cfg = match input.config {
                ChildSpawnConfig::Default => DefaultAgentConfig::default(),
                ChildSpawnConfig::DefaultAgent(cfg) => cfg,
                ChildSpawnConfig::BuildMedic(_) => {
                    return Err(ToolError::refused(Str::from_static(
                        "BuildMedicConfig cannot be used to spawn DefaultAgent",
                    )));
                }
            };
            turn.spawn_named::<AgentActor>(&input.archetype, &input.key, &cfg)
        } else {
            if !matches!(input.config, ChildSpawnConfig::Default) {
                return Err(ToolError::refused(Str::from_static(
                    "custom archetypes must use ChildSpawnConfig::Default",
                )));
            }
            let segment = PathSegment::new(input.archetype.clone(), &input.key);
            turn.spawn_named_raw::<AgentActor>(&input.archetype, segment.key(), &[])
        };

        if let Err(refused) = spawn_result {
            return Err(ToolError::refused(text!("spawn_child refused for `{}`: {refused:?}", input.archetype)));
        }

        let segment = PathSegment::new(input.archetype.clone(), &input.key);
        let Ok(child_path) = turn.path().child(&segment) else {
            return Err(ToolError::refused(Str::from_static("child actor path exceeds max depth")));
        };
        self.reflex_count = self.reflex_count.saturating_add(1);
        self.persist_state(turn)?;
        Ok(SpawnChildOut { child_path, archetype: input.archetype, key: input.key })
    }

    /// Forcefully terminates a direct child `#[agent]` (and its entire subtree) at `(archetype, key)` via native
    /// Aethereal `turn.terminate_child`, automatically unbinding the logical slot for immediate respawn.
    #[tool(spec)]
    fn terminate_child(
        &mut self,
        input: TerminateChildIn,
        caller: Caller,
        turn: &mut Turn<'_, Self>,
    ) -> Result<TerminateChildOut, ToolError> {
        if !self.is_authorized_caller(caller) {
            return Err(ToolError::refused(Str::from_static(
                "unauthorized caller: only the host owner, this agent's own session, or its direct parent may call                  `terminate_child`",
            )));
        }

        let segment = PathSegment::new(input.archetype, &input.key);
        let Ok(logical) = turn.path().child(&segment) else {
            return Ok(TerminateChildOut { terminated: false });
        };
        let Some(child) = turn.resolve(&logical) else {
            return Ok(TerminateChildOut { terminated: false });
        };
        let terminated = agent::terminate_child(turn, child);
        if terminated {
            self.reflex_count = self.reflex_count.saturating_add(1);
            self.persist_state(turn)?;
        }
        Ok(TerminateChildOut { terminated })
    }

    /// Handles a build notification at `0` LLM tokens, recording status without waking the cortex.
    #[tell]
    fn on_build_event(&mut self, event: DefaultBuildEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.reflex_count = self.reflex_count.saturating_add(1);
        self.persist_state(turn)?;
        if self.paused {
            return Ok(());
        }
        let outcome = if event.succeeded {
            "ok"
        } else {
            "failed"
        };
        let detail = if event.summary.is_empty() {
            text!("build {} on {} {outcome}", event.build_seq.value(), event.branch)
        } else {
            text!("build {} on {} {outcome}: {}", event.build_seq.value(), event.branch, event.summary)
        };
        agent::report_status(turn, AgentStatus::Reflex, detail)
    }

    #[agent]
    fn on_mail(&mut self, mail: AgentMail, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.paused {
            return Ok(());
        }
        self.disarm_idle_timer();
        self.mail_count = self.mail_count.saturating_add(1);
        if self.auto_reply_enabled && mail.body.as_str().trim().eq_ignore_ascii_case("ping") {
            self.reflex_count = self.reflex_count.saturating_add(1);
            self.persist_state(turn)?;
            agent::report_status(turn, AgentStatus::Reflex, Str::from_static("0-token ping reflex"))?;
            let reply = AgentMail::new(self.sender_logical_path(turn), Str::from_static("pong"));
            return agent::send_mail(turn, mail.sender, reply);
        }
        self.persist_state(turn)?;
        agent::prompt_with(turn, PromptRequest { text: mail.body, attachments: mail.attachments })
    }

    #[agent]
    fn on_event(&mut self, event: AgentEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.event_count = self.event_count.saturating_add(1);
        self.reflex_count = self.reflex_count.saturating_add(1);
        self.persist_state(turn)?;
        if self.paused {
            return Ok(());
        }
        agent::report_status(
            turn,
            AgentStatus::Reflex,
            text!("event seq {} (#{})", event.seq.value(), self.event_count),
        )
    }

    #[agent]
    fn on_turn_done(&mut self, done: TurnDone, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.turn_count = self.turn_count.saturating_add(1);
        if done.succeeded() && self.policy.should_compact(done.context_tokens) {
            agent::compact(turn)?;
            self.compaction_count = self.compaction_count.saturating_add(1);
        }
        let idle_millis = self.policy.idle_hibernate_millis();
        if idle_millis > 0 && !self.paused {
            self.idle_generation = self.idle_generation.saturating_add(1);
            let token = TimerToken::new(IDLE_HIBERNATE_TIMER_BASE.wrapping_add(self.idle_generation));
            self.idle_timer = IdleTimerState::Armed { generation: self.idle_generation, token };
            agent::schedule_after(turn, idle_millis, token)?;
        }
        self.persist_state(turn)?;
        if self.paused {
            return Ok(());
        }
        let status = if done.succeeded() {
            AgentStatus::Resting
        } else {
            AgentStatus::Error
        };
        agent::report_status(turn, status, done.summary)
    }

    #[agent]
    fn on_timer(&mut self, token: TimerToken, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if matches!(self.idle_timer, IdleTimerState::Armed { token: armed, .. } if armed == token) {
            self.idle_timer = IdleTimerState::Inactive;
            if self.paused {
                return Ok(());
            }
            if self.policy.compact_before_hibernate {
                agent::compact(turn)?;
                self.compaction_count = self.compaction_count.saturating_add(1);
            }
            agent::hibernate(turn)?;
            self.hibernation_count = self.hibernation_count.saturating_add(1);
            self.reflex_count = self.reflex_count.saturating_add(1);
            self.persist_state(turn)?;
            return agent::report_status(turn, AgentStatus::Resting, Str::from_static("hibernated after idle timeout"));
        }
        if token.raw() >= IDLE_HIBERNATE_TIMER_BASE {
            return Ok(());
        }
        self.timer_count = self.timer_count.saturating_add(1);
        self.reflex_count = self.reflex_count.saturating_add(1);
        self.persist_state(turn)?;
        if self.paused {
            return Ok(());
        }
        agent::report_status(turn, AgentStatus::Reflex, text!("timer {} fired (#{})", token.raw(), self.timer_count))
    }

    #[agent]
    fn on_control(&mut self, control: AgentControl, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match control {
            AgentControl::Pause => {
                self.paused = true;
                agent::interrupt(turn)?;
                agent::report_status(turn, AgentStatus::Paused, Str::from_static("agent paused"))
            }
            // The colony says so of an agent it does not hold paused, and its status stands.
            AgentControl::Resume if !self.paused => Ok(()),
            AgentControl::Resume | AgentControl::Wake => {
                self.paused = false;
                self.disarm_idle_timer();
                agent::report_status(turn, AgentStatus::Resting, Str::from_static("ready"))
            }
            AgentControl::StopTurn => agent::interrupt(turn),
            AgentControl::Archive => {
                self.paused = true;
                self.persist_state(turn)?;
                agent::interrupt(turn)?;
                agent::withdraw_tools(turn)?;
                agent::report_status(turn, AgentStatus::Done, Str::from_static("agent archived"))?;
                turn.close();
                Ok(())
            }
        }
    }

    #[agent]
    fn on_identity(&mut self, identity: AgentIdentity, _turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.policy_source == PolicySource::HostDefault {
            self.policy = identity.policy;
        }
        self.identity = IdentityBinding::Bound(identity);
        Ok(())
    }

    #[agent]
    fn on_restore_state(&mut self, restore: AgentStateRestore, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let raw = turn.read(&restore.state_envelope);
        let restored = match from_envelope_bytes::<DefaultAgentState>(raw, &mut Budget::new(MAX_AGENT_STATE_BYTES)) {
            Ok(state) => state,
            Err(error) => {
                turn.log(Level::Warn, format_args!("DefaultAgent ignored unreadable state checkpoint: {error}"));
                return Ok(());
            }
        };
        self.turn_count = restored.turn_count;
        self.reflex_count = restored.reflex_count;
        self.timer_count = restored.timer_count;
        self.event_count = restored.event_count;
        self.mail_count = restored.mail_count;
        self.last_note = restored.last_note;
        self.auto_reply_enabled = restored.auto_reply_enabled;
        self.code_source = restored.code_source;
        self.policy_source = restored.policy_source;
        self.policy = match restored.policy_source {
            PolicySource::Custom => restored.policy,
            PolicySource::HostDefault => match &self.identity {
                IdentityBinding::Bound(identity) => identity.policy,
                IdentityBinding::Unbound => restored.policy,
            },
        };
        self.compaction_count = restored.compaction_count;
        self.hibernation_count = restored.hibernation_count;
        Ok(())
    }
}
