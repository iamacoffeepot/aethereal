//! A session's worker, [`AcpSession`]: it runs one session's prompts through its agent, keeping its connection across
//! the session's turns, and answers the calls the agent makes of the session's tools, which it offers `Mcp` in its
//! session's scope, by running their programs through the driver, recording each in the journal (ADR-0070).

mod bridge;
mod calls;
mod colony;
mod link;
mod prompt;
mod stage_tools;
mod tools;

use crate::host::locks::SlotLocks;
use crate::mail::{
    AgentToolsWorker, ApplyColonySnapshot, ApplySessionColony, ApplySessionConfig, ApplySessionRemote,
    ApplySessionSlots, ApplySessionStage, ApplySessionTools, ApplyStageTools, ColonySnapshot, InterruptTurn, Prewarm,
    Registered, RemoteEndpointTarget, RunCompact, RunEnded, RunOutcome, RunPrompt, SessionColony, SessionConfig,
    SessionKey, SessionStage, StageToolSnapshot, StopSession, Undriven,
};
use crate::root::Appending;
use crate::telemetry::TurnTrace;
use crate::tools::{FIXED_COLONY_TOOL_NAMES, FIXED_STAGE_TOOL_NAMES};
use crate::{AcpSessions, AcpSessionsSettings, AcpTurnTelemetry, ConfiguredThoughtLevel};
use aethereal_acp::protocol::{
    AcpStopReason, AgentCapabilities, AuthMethod, ConfigOptionSet, Initialized, McpServer, PromptContent, Prompted,
    SessionOpened as AcpSessionOpened,
};
use aethereal_acp::{Acp, AcpConnection, AcpEvent, Opened};
use aethereal_actor::{ActorRef, Answered, Beginning, Drawn, Fault, Held, Level, Reply, Time, Turn, actor, path};
use aethereal_bloomery_journal::{Appended, ArtifactRead, Batch, Blob, ErasedRef, Journal, Landed, Lane, Ref, Seq};
use aethereal_bloomery_llm::{
    AcpDriver, ExternalSessionId, ModeId, ModelId, SessionDriver, SessionOpened, SlotDecl, SlotName, ToolDeclaration,
    ToolName, UserPrompted,
};
use aethereal_bloomery_program::{BundleDescribed, Driver, ProgramManifest, ProgramRef};
use aethereal_data::{Bound, Plain, Str, text, to_bytes};
use aethereal_mcp::Mcp;
use aethereal_tools::{Call, Called, Offered, ToolScope, ToolSheet};
use calls::Pending;
use colony::{ColonySyncState, ColonyToolsState, LocalAgentSyncState, PendingColonyCall};
use core::mem;
use stage_tools::{BridgeToolsState, PendingStageCall, StageSyncState};
use std::collections::BTreeMap;
use tools::{LinkRecycle, StaticToolsSync};

/// What a session's worker is made from: its key beneath the root, the root, the scope the root minted for its tools,
/// the session as it was opened and its slots as they stand, and the peer driver's settings.
#[derive(Debug, Bound)]
#[kind(name = "bloomery.acp.worker_config")]
pub struct WorkerConfig {
    pub key: SessionKey,
    pub root: ActorRef<AcpSessions>,
    pub scope: ToolScope,
    pub stage: SessionStage,
    pub stage_tools: StageToolSnapshot,
    pub colony: SessionColony,
    pub colony_snapshot: ColonySnapshot,
    pub opened: SessionOpened,
    pub bound_external_session: Option<ExternalSessionId>,
    pub slots: BTreeMap<SlotName, SlotDecl>,
    pub settings: AcpSessionsSettings,
    pub desired_configs: Vec<SessionConfig>,
    pub remote: Option<RemoteEndpointTarget>,
}

/// Whether `AcpSession` attempted `session/new` or `session/load` during linking.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.join_attempt")]
enum JoinAttempt {
    NewSession,
    LoadSession(ExternalSessionId),
}

/// Optional provider external session identifier held by `AcpSession`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.worker_external_session")]
enum WorkerExternalSession {
    #[default]
    Unbound,
    Bound(ExternalSessionId),
}

/// Optional explicit model override held by `AcpSession`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.desired_model")]
enum DesiredModel {
    #[default]
    ProviderDefault,
    Explicit(ModelId),
}

/// Optional explicit mode override held by `AcpSession`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.desired_mode")]
enum DesiredMode {
    #[default]
    ProviderDefault,
    Explicit(ModeId),
}

/// The session's tools, as their bundles declare them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Toolbox {
    /// Not yet asked for.
    Unread,
    /// Each bundle's manifest asked of the driver: those read so far, and how many are still out.
    Reading { generation: u64, programs: BTreeMap<ProgramRef, ProgramManifest>, left: u32 },
    /// Every offer checked against its program's manifest, and declared.
    Ready { manifests: BTreeMap<ProgramRef, ProgramManifest>, declarations: Vec<ToolDeclaration> },
}

/// Where the session's connection to its agent stands.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
enum Link {
    /// None: one is made for the next prompt.
    Closed,
    /// Its bearer is being drawn from the host's randomness.
    Drawing,
    /// Its bearer, `bearer`, is registered with the root, which answers where the stack its tools are served on
    /// listens.
    Registering { bearer: Str },
    /// The session's tools are offered to `Mcp` in its scope, to be told the agent at `url` with `bearer` once held.
    Offering { url: Str, bearer: Str },
    /// Initial secondary tool offers (`StageSync`, `ColonySync`, `LocalAgentSync`) are settling in `Mcp` before the
    /// ACP connection opens with `url` and `bearer`.
    SyncingInitialTools { url: Str, bearer: Str },
    /// The ACP capability starts the agent, to be told of `servers`: the session's tools, or none when it offers none.
    Opening { servers: Vec<McpServer> },
    /// The agent initializes.
    Initializing { servers: Vec<McpServer>, connection: ActorRef<AcpConnection> },
    /// The agent opens its session.
    Joining {
        connection: ActorRef<AcpConnection>,
        capabilities: AgentCapabilities,
        methods: Vec<AuthMethod>,
        /// Whether the agent's session is new or resumed via `session/load`.
        attempt: JoinAttempt,
    },
    /// Applying explicit user config options (`model`, `mode`, `thought_level`) right after opening a session.
    Configuring {
        connection: ActorRef<AcpConnection>,
        external: Str,
        capabilities: AgentCapabilities,
        methods: Vec<AuthMethod>,
        fresh: bool,
        model: Option<Str>,
        mode: Option<Str>,
        applied: SessionConfig,
        remaining: Vec<SessionConfig>,
    },
    /// The agent's session `external` is open; `fresh` while it is a new one that has been sent no prompt yet. Its
    /// `methods` are kept for a login that expires while it is open.
    Ready {
        connection: ActorRef<AcpConnection>,
        external: Str,
        capabilities: AgentCapabilities,
        methods: Vec<AuthMethod>,
        fresh: bool,
        model: Option<Str>,
        mode: Option<Str>,
    },
}

impl Link {
    /// The agent's connection, once there is one.
    const fn connection(&self) -> Option<ActorRef<AcpConnection>> {
        match self {
            Self::Initializing { connection, .. }
            | Self::Joining { connection, .. }
            | Self::Configuring { connection, .. }
            | Self::Ready { connection, .. } => Some(*connection),
            Self::Closed
            | Self::Drawing
            | Self::Registering { .. }
            | Self::Offering { .. }
            | Self::SyncingInitialTools { .. }
            | Self::Opening { .. } => None,
        }
    }

    /// The ways to log in the agent offered as it initialized: none before it has.
    fn methods(&self) -> &[AuthMethod] {
        match self {
            Self::Joining { methods, .. } | Self::Configuring { methods, .. } | Self::Ready { methods, .. } => methods,
            Self::Closed
            | Self::Drawing
            | Self::Registering { .. }
            | Self::Offering { .. }
            | Self::SyncingInitialTools { .. }
            | Self::Opening { .. }
            | Self::Initializing { .. } => &[],
        }
    }
}

/// One attachment of a prompt, read from the journal.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Attachment {
    /// Its blob is being read; its MIME type is `mime_type`.
    Reading { mime_type: Str },
    /// Read, as the agent is sent it.
    Read(PromptContent),
}

/// What an append of the worker's is for, which it goes on with once the append lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.commit")]
pub(super) enum Commit {
    /// A tool call's request, numbered `call` by its session.
    Request { call: u64 },
    /// A tool call's settlement.
    Settled { call: u64 },
    /// A prompt's end, or a fault: nothing waits on it.
    Recorded,
}

/// Whether the client explicitly requested an in-flight turn interrupt without ending the durable session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
enum TurnInterrupt {
    #[default]
    Active,
    Interrupted,
}

/// Strategy used when running summary-preserving compaction on a live ACP connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum CompactMode {
    /// Native in-session `/compact` (Claude CLI `stream-json`): compacts in place and keeps the live session bound.
    NativeInPlace,
    /// Generic ACP provider: summarizes live context, preserves summary in `SessionCompacted`, resets the subprocess,
    /// and prepends the summary to the next fresh session.
    SummarizeAndReset,
}

/// Where the session's prompt stands.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Turning {
    /// No prompt runs.
    Idle,
    /// The prompt of the entry `trigger` waits for the session's tools, its agent, and its attachments.
    Starting { trigger: Seq, prompted: UserPrompted, attachments: Vec<Attachment>, started_at: Time },
    /// The prompt runs: what the agent has said of it so far, each `toolCallId`'s programmatic name, and live trace.
    Running {
        trigger: Seq,
        chunks: Vec<Str>,
        tool_names: BTreeMap<Str, Str>,
        trace: TurnTrace,
        interrupted: TurnInterrupt,
    },
    /// Summary-preserving compaction is executing on the live ACP connection.
    Compacting { through_seq: Seq, mode: CompactMode, chunks: Vec<Str> },
    /// The agent ended the prompt, as `stop` says, and the calls it made settle before it is recorded.
    Finishing { trigger: Seq, stop: AcpStopReason, chunks: Vec<Str>, telemetry: AcpTurnTelemetry },
    /// The session ended, cancelled or faulted: the worker ends once what it appends has committed.
    Ending,
}

impl Turning {
    /// The entry the running prompt began at: none when no prompt runs.
    const fn trigger(&self) -> Option<Seq> {
        match self {
            Self::Starting { trigger, .. } | Self::Running { trigger, .. } | Self::Finishing { trigger, .. } => {
                Some(*trigger)
            }
            Self::Idle | Self::Compacting { .. } | Self::Ending => None,
        }
    }
}

/// What the worker keeps for a bundle's manifest it asked the driver for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.describing")]
pub struct Describing {
    bundle: Ref<Blob>,
    generation: u64,
}

/// What the worker keeps for its bearer's draw: nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.minting")]
pub struct Minting;

/// What the worker keeps for its registration with the root: nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.registering")]
pub struct Registering;

/// What the worker keeps for an offer of tools to `Mcp` (initial session setup or mid-session stage hot-reload).
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.offering")]
pub enum Offering {
    Initial { static_sheets: Vec<ToolSheet>, stage_names: Vec<Str>, offered_bridge: bool, offered_colony: bool },
    StaticSync,
    StageSync { names: Vec<Str>, offered_bridge: bool },
    ColonySync,
    LocalAgentSync { names: Vec<Str> },
}

/// What the worker keeps for an in-flight proxied [`Tooling`](aethereal_tools::Tooling) call (bound stage or colony agent).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.proxied_tool_calling")]
pub enum ProxiedToolCalling {
    Stage { number: u64 },
    Colony { number: u64 },
}

/// What the worker keeps for its ask of the ACP capability, and of the agent: which step it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.linking")]
pub struct Linking;

/// What the worker keeps for a read of an artifact: an attachment of the prompt, a call's result, or an image
/// attached to a call's result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.acp.fetching")]
pub enum Fetching {
    /// The prompt's attachment at `index`.
    Attachment { index: u32 },
    /// The result `result` of the call `call`, whose run ended at `at`.
    Result { call: u64, at: Seq, result: ErasedRef },
    /// The PNG blob attached to the settled call `call`.
    ResultImage { call: u64 },
}

/// One session an external agent drives, beneath [`AcpSessions`], keyed by the root's count (ADR-0070).
///
/// On its session's first prompt it reads its tools' manifests through the driver and checks each offer against its
/// program's, draws its bearer and registers it with the root, offers the tools to `Mcp` in the scope the root minted
/// for it, each by the JSON Schema of its arguments, starts the session's agent by its profile through the ACP
/// capability, initializes it, and opens the agent's session, told of the stack the tools are served on as its MCP
/// server `bloomery`; a session that offers no tools is told of no server, and draws no bearer. Later prompts reuse the
/// agent and its session. It then sends the prompt, with the session's system prompt ahead of the first, and the
/// prompt's image attachments read from the journal in Base64. As the agent runs, it gathers the agent's message,
/// tells the root every update and stderr line for the session's subscribers, answers the agent's permission requests
/// by the settings' policy, and answers each [`Call`] `Mcp` forwards from the agent by running the tool's program
/// through the driver, each slot written by one call at a time, recording each as `ToolCallSettled`. Once the agent
/// ends the prompt and its calls have settled, it records `TurnCompleted`; when anything fails, `SessionFaulted`, and
/// it ends, and `Mcp` drops its tools.
#[derive(Bound)]
#[kind(name = "bloomery.acp.session")]
pub struct AcpSession {
    key: SessionKey,
    root: ActorRef<AcpSessions>,
    scope: ToolScope,
    opened: SessionOpened,
    agent: AcpDriver,
    remote: Option<RemoteEndpointTarget>,
    settings: AcpSessionsSettings,
    bound_external_session: WorkerExternalSession,
    pending_compaction_summary: Str,
    desired_thought_level: ConfiguredThoughtLevel,
    desired_model: DesiredModel,
    desired_mode: DesiredMode,
    prewarming: bool,
    tools_offered: bool,
    describe_generation: u64,
    offered_static_sheets: BTreeMap<Str, ToolSheet>,
    static_tools_sync: StaticToolsSync,
    link_recycle: LinkRecycle,
    closing_links: u32,
    stage_scope: SessionStage,
    stage_tools: StageToolSnapshot,
    offered_stage_tools: Vec<Str>,
    bridge_tools: BridgeToolsState,
    stage_sync: StageSyncState,
    colony_scope: SessionColony,
    colony_snapshot: ColonySnapshot,
    colony_tools: ColonyToolsState,
    colony_sync: ColonySyncState,
    offered_local_agent_tools: Vec<Str>,
    offered_local_agent_sheets: Vec<ToolSheet>,
    offered_local_agent_worker: AgentToolsWorker,
    local_agent_sync: LocalAgentSyncState,
    slots: BTreeMap<SlotName, SlotDecl>,
    toolbox: Toolbox,
    link: Link,
    turning: Turning,
    calls: BTreeMap<u64, Pending>,
    stage_calls: BTreeMap<u64, PendingStageCall>,
    colony_calls: BTreeMap<u64, PendingColonyCall>,
    locks: SlotLocks,
    /// The ends of runs told before their requests' appends were answered.
    early: BTreeMap<Seq, RunOutcome>,
    lane: Lane<Commit>,
    next: u64,
}

#[actor(key = u64, parent = AcpSessions, depends(Journal, Driver, Acp, Mcp))]
impl AcpSession {
    fn begin(config: WorkerConfig, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let SessionDriver::Acp(agent) = config.opened.driver.clone() else {
            return Err(Fault::new(&Undriven { session: config.opened.session })?);
        };

        let bound_external_session = config
            .bound_external_session
            .or_else(|| agent.external_session_id.as_deref().and_then(|raw| ExternalSessionId::parse(raw).ok()))
            .map_or(WorkerExternalSession::Unbound, WorkerExternalSession::Bound);
        let mut desired_thought_level = ConfiguredThoughtLevel::ProviderDefault;
        let mut desired_model = DesiredModel::ProviderDefault;
        let mut desired_mode = DesiredMode::ProviderDefault;
        for item in config.desired_configs {
            match item {
                SessionConfig::ThoughtLevel(level) => desired_thought_level = ConfiguredThoughtLevel::Explicit(level),
                SessionConfig::Model(model) => desired_model = DesiredModel::Explicit(model),
                SessionConfig::Mode(mode) => desired_mode = DesiredMode::Explicit(mode),
            }
        }

        Ok(Self {
            key: config.key,
            root: config.root,
            scope: config.scope,
            opened: config.opened,
            agent,
            remote: config.remote,
            settings: config.settings,
            bound_external_session,
            pending_compaction_summary: Str::empty(),
            desired_thought_level,
            desired_model,
            desired_mode,
            prewarming: false,
            tools_offered: false,
            describe_generation: 0,
            offered_static_sheets: BTreeMap::new(),
            static_tools_sync: StaticToolsSync::Idle,
            link_recycle: LinkRecycle::Current,
            closing_links: 0,
            stage_scope: config.stage,
            stage_tools: config.stage_tools,
            offered_stage_tools: Vec::new(),
            bridge_tools: BridgeToolsState::Unoffered,
            stage_sync: StageSyncState::Idle,
            colony_scope: config.colony,
            colony_snapshot: config.colony_snapshot,
            colony_tools: ColonyToolsState::Unoffered,
            colony_sync: ColonySyncState::Idle,
            offered_local_agent_tools: Vec::new(),
            offered_local_agent_sheets: Vec::new(),
            offered_local_agent_worker: AgentToolsWorker::Absent,
            local_agent_sync: LocalAgentSyncState::Idle,
            slots: config.slots,
            toolbox: Toolbox::Unread,
            link: Link::Closed,
            turning: Turning::Idle,
            calls: BTreeMap::new(),
            stage_calls: BTreeMap::new(),
            colony_calls: BTreeMap::new(),
            locks: SlotLocks::default(),
            early: BTreeMap::new(),
            lane: Lane::default(),
            next: 0,
        })
    }

    /// Eagerly opens and initializes the ACP session ahead of the first prompt.
    #[tell]
    fn prewarm(&mut self, _: Prewarm, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.start_prewarm(turn)
    }

    /// Applies an explicit typed [`SessionConfig`] change live (or stores it until the session opens).
    #[tell]
    fn apply_session_config(&mut self, apply: ApplySessionConfig, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.apply_config(&apply.config, turn)
    }

    /// Merges newly declared slots into this worker after `SessionSlotsAdded`.
    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
    fn apply_session_slots_msg(&mut self, apply: ApplySessionSlots) -> Result<(), Fault> {
        self.apply_session_slots(apply);
        Ok(())
    }

    /// Replaces this worker's static offered tool list after `SessionToolsUpdated`.
    #[tell]
    fn apply_session_tools_msg(&mut self, apply: ApplySessionTools, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.apply_session_tools(apply, turn)
    }

    /// Updates this worker's bound stage and live stage tool snapshot.
    #[tell]
    fn apply_session_remote(&mut self, apply: ApplySessionRemote) -> Result<(), Fault> {
        self.remote = apply.remote;
        Ok(())
    }

    #[tell]
    fn apply_session_stage_msg(&mut self, apply: ApplySessionStage, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.apply_session_stage(apply, turn)
    }

    /// Pushes an updated live stage tool snapshot for this worker's bound stage.
    #[tell]
    fn apply_stage_tools_msg(&mut self, apply: ApplyStageTools, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.apply_stage_tools(apply, turn)
    }

    /// Updates this worker's bound colony agent identity and colony snapshot.
    #[tell]
    fn apply_session_colony_msg(&mut self, apply: ApplySessionColony, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.apply_session_colony(apply, turn)
    }

    /// Updates this worker's in-memory colony snapshot without churning `Mcp` schemas.
    #[tell]
    fn apply_colony_snapshot_msg(
        &mut self,
        apply: ApplyColonySnapshot,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.apply_colony_snapshot(apply, turn)
    }

    /// Runs the prompt its session took.
    #[tell]
    fn run_prompt(&mut self, run: RunPrompt, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.start_prompt(run, turn)
    }

    /// Runs summary-preserving compaction on this idle worker's live ACP connection.
    #[tell]
    fn run_compact(&mut self, compact: RunCompact, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.start_compact(compact.through_seq, turn)
    }

    /// Interrupts the active turn cleanly without ending the durable session.
    #[tell]
    fn interrupt_turn(&mut self, _: InterruptTurn, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.interrupt(turn)
    }

    /// The session was cancelled.
    #[tell]
    fn stop_session(&mut self, _: StopSession, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.stop(turn)
    }

    /// A run a call requested ended.
    #[tell]
    fn run_ended(&mut self, ended: RunEnded, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.take_run_end(ended, turn)
    }

    /// The agent calls a tool of the session's, forwarded by `Mcp`.
    #[request]
    fn call(&mut self, call: Call, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        self.take_call(&call, turn)
    }

    /// What the agent says and asks as it runs, from its connection.
    #[tell]
    fn event(&mut self, event: AcpEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.take_event(event, turn)
    }

    /// A bundle's manifest, read by the driver.
    #[answer]
    fn described(
        &mut self,
        (answered, Describing { bundle, generation }): (Answered<BundleDescribed>, Describing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.take_manifest(bundle, generation, answered, turn)
    }

    /// The bearer drawn.
    #[answer]
    fn drawn(
        &mut self,
        (answered, Minting): (Answered<Drawn>, Minting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.take_bearer(&answered, turn)
    }

    /// The root registered the bearer, or the stack serves nothing.
    #[answer]
    fn registered(
        &mut self,
        (answered, Registering): (Answered<Registered>, Registering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.take_registration(answered, turn)
    }

    /// `Mcp` holds the session's initial or hot-reloaded stage tools, or refused them.
    #[answer]
    fn offered(
        &mut self,
        (answered, offering): (Answered<Offered>, Offering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match offering {
            Offering::Initial { static_sheets, stage_names, offered_bridge, offered_colony } => {
                self.take_offered(&answered, static_sheets, stage_names, offered_bridge, offered_colony, turn)
            }
            Offering::StaticSync => self.take_static_sync_offered(&answered, turn),
            Offering::StageSync { names, offered_bridge } => {
                self.take_stage_sync_offered(&answered, names, offered_bridge, turn)
            }
            Offering::ColonySync => self.take_colony_sync_offered(&answered, turn),
            Offering::LocalAgentSync { names } => self.take_local_agent_sync_offered(&answered, names, turn),
        }
    }

    /// A live stage or colony agent actor answered a proxied [`Tooling`](aethereal_tools::Tooling) call.
    #[answer]
    fn proxied_tool_answered(
        &mut self,
        (answered, calling): (Answered<Called>, ProxiedToolCalling),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match calling {
            ProxiedToolCalling::Stage { number } => self.take_stage_tool_answered(number, answered, turn),
            ProxiedToolCalling::Colony { number } => self.take_colony_tool_answered(number, answered, turn),
        }
    }

    /// The agent's connection opened, or did not.
    #[answer]
    fn opened(
        &mut self,
        (answered, Linking): (Answered<Opened>, Linking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.take_connection(answered, turn)
    }

    /// The agent initialized, or did not.
    #[answer]
    fn initialized(
        &mut self,
        (answered, Linking): (Answered<Initialized>, Linking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.take_initialized(answered, turn)
    }

    /// The agent's session opened, or did not.
    #[answer]
    fn joined(
        &mut self,
        (answered, Linking): (Answered<AcpSessionOpened>, Linking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.take_joined(answered, turn)
    }

    /// Explicit user `thought_level` config option settled.
    #[answer]
    fn configured(
        &mut self,
        (answered, Linking): (Answered<ConfigOptionSet>, Linking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.take_configured(&answered, turn)
    }

    /// The agent ended the prompt, or the prompt failed.
    #[answer]
    fn prompted(
        &mut self,
        (answered, Linking): (Answered<Prompted>, Linking),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.take_prompted(answered, turn)
    }

    /// An artifact read: an attachment, or a call's result.
    #[answer]
    fn fetched(
        &mut self,
        (answered, fetching): (Answered<ArtifactRead>, Fetching),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match fetching {
            Fetching::Attachment { index } => self.take_attachment(index, answered, turn),
            Fetching::Result { call, at, result } => self.take_result(call, at, result, answered, turn),
            Fetching::ResultImage { call } => self.take_result_image(call, answered, turn),
        }
    }

    /// An append of the worker's was answered.
    #[answer]
    fn appended(
        &mut self,
        (answered, Appending): (Answered<Appended>, Appending),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let appended = match answered {
            Answered::Yes(appended) => appended,
            Answered::No(unanswered) => {
                turn.log(Level::Error, format_args!("the journal did not answer an append: {unanswered:?}"));
                Appended::Failed
            }
        };
        match self.lane.landed(appended) {
            Landed::Committed { commit, first } => self.committed(commit, first, turn)?,
            Landed::Refused { commit, appended } => self.refused(commit, &appended, turn)?,
            Landed::Retried | Landed::Unasked => {}
        }

        self.pump(turn)
    }
}

impl AcpSession {
    /// Queues the batch `batch` for `commit`, and sends the lane's next append: a call whose batch the engine has no
    /// room for fails, as one the journal refused does.
    fn record(&mut self, batch: &Batch, commit: Commit, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match turn.put(to_bytes(batch)?) {
            Ok(batch) => self.lane.push(batch, commit),
            Err(refused) => {
                turn.log(Level::Error, format_args!("the engine had no room for the session's append: {refused:?}"));
                self.unrecorded(commit, text!("the engine had no room for the call's record"), turn)?;
            }
        }

        self.pump(turn)
    }

    /// Sends the lane's next append when none is out; once the session is ending and nothing is left to append, ends.
    fn pump(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(append) = self.lane.next_append() else {
            if self.turning == Turning::Ending && self.lane.is_idle() {
                turn.close();
            }
            return Ok(());
        };
        turn.to(path::<Journal>(())).ask(&append, &Appending)?;

        Ok(())
    }

    /// An append committed, its first entry at `first`.
    fn committed(&mut self, commit: Commit, first: Seq, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match commit {
            Commit::Request { call } => self.requested(call, first, turn),
            Commit::Settled { call } => self.settled(call, turn),
            Commit::Recorded => Ok(()),
        }
    }

    /// An append was refused: a call whose request or settlement the journal refused fails; anything else is logged.
    fn refused(&mut self, commit: Commit, appended: &Appended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.log(Level::Error, format_args!("the journal refused the session's append: {appended:?}"));

        self.unrecorded(commit, text!("the journal refused the call: {appended:?}"), turn)
    }

    /// An append for `commit` was not recorded, as `detail` says: the call it was for fails.
    fn unrecorded(&mut self, commit: Commit, detail: Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match commit {
            Commit::Request { call } | Commit::Settled { call } => self.answer_call(call, detail, true, turn),
            Commit::Recorded => Ok(()),
        }
    }

    /// The tools the session offers, by name (static program tools plus live stage-scoped tools).
    fn offered(&self) -> Vec<ToolName> {
        let programs = self.opened.tools.iter().map(|offer| offer.tool_name.clone());
        let mut fixed: Vec<&str> = Vec::new();
        if self.stage_scope.is_project() {
            fixed.extend(FIXED_STAGE_TOOL_NAMES);
            fixed.extend(self.live_stage_tools().map(|sheet| sheet.name.as_str()));
        }
        let local_agent = if self.colony_scope.is_bound() {
            fixed.extend(FIXED_COLONY_TOOL_NAMES);
            self.live_local_agent_tools()
        } else {
            Vec::new()
        };

        programs
            .chain(fixed.into_iter().filter_map(|name| ToolName::parse(name).ok()))
            .chain(local_agent.into_iter().filter_map(|sheet| ToolName::parse(sheet.name.as_str()).ok()))
            .collect()
    }

    /// Refuses each held call with `text`, and forgets it: the session ends, and no call of it settles.
    fn drop_calls(&mut self, text: &Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        for (_, call) in mem::take(&mut self.calls) {
            let held: Held<Called> = call.into_held();
            turn.answer(held, &Called::Refused(text.clone()))?;
        }
        self.fail_stage_calls(text, turn)?;
        self.fail_colony_calls(text, turn)?;
        self.withdraw_local_agent_tools_from_mcp(turn)?;
        self.locks = SlotLocks::default();

        Ok(())
    }
}
