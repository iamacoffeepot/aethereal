//! A worker's tools and its agent: each bundle's manifest read through the driver and every offer checked, the bearer
//! drawn and registered with the root, the tools offered to `Mcp` in the session's scope, and the agent started,
//! initialized, and its session opened (ADR-0070).

use super::colony::{ColonySyncState, ColonyToolsState, LocalAgentSyncState};
use super::stage_tools::{BridgeToolsState, StageSyncState};
use super::tools::{LinkRecycle, StaticToolsSync};
use super::{
    AcpSession, Commit, Describing, DesiredMode, DesiredModel, JoinAttempt, Link, Linking, Minting, Offering,
    Registering, Toolbox, Turning, WorkerExternalSession,
};
use crate::mail::{Register, Registered, SessionConfig};
use crate::permission::SERVER_NAME;
use crate::stream::{AcpStreamEvent, ReportedModels, ReportedModes, StreamEvent};
use crate::{ConfiguredThoughtLevel, Token};
use aethereal_acp::protocol::{
    AgentProfileName, ClientCapabilities, ConfigOptionSet, InitializeParams, Initialized, LoadSessionParams, McpHeader,
    McpServer, NewSessionParams, RequestFailure, RpcError, SessionOpened as AcpSessionOpened,
    SetSessionConfigOptionParams, ToolLoading,
};
use aethereal_acp::{
    Acp, Initialize, LoadSession, NewSession, OpenConnection, OpenRemoteConnection, Opened, SetSessionConfigOption,
};
use aethereal_actor::{Answered, Draw, Drawn, Fault, Turn, path};
use aethereal_bloomery_journal::{Batch, Blob, Cause, Ref};
use aethereal_bloomery_llm::codec::{is_media_result, tool_declarations, validate_offer};
use aethereal_bloomery_llm::{AcpSessionBound, ExternalSessionId, ModeId, ModelId, ToolDeclaration, ToolOffer};
use aethereal_bloomery_program::{BundleDescribed, BundleManifest, DescribeBundle, Driver, unpack};
use aethereal_data::{Budget, Str, text};
use aethereal_mcp::Mcp;
use aethereal_tools::{OfferScoped, Offered, Output, ToolSheet, Tooling};
use std::collections::{BTreeMap, BTreeSet};

/// The most bytes the codec writes for the session's tool declarations.
pub(super) const DECLARATION_BUDGET_BYTES: usize = 1 << 20;

impl AcpSession {
    /// Asks the driver for each of the session's bundles' manifests, once.
    pub(super) fn read_tools(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.toolbox != Toolbox::Unread {
            return Ok(());
        }
        let bundles: BTreeSet<Ref<Blob>> = self.opened.tools.iter().map(|offer| offer.program.bundle).collect();
        self.describe_generation = self.describe_generation.wrapping_add(1);
        let generation = self.describe_generation;
        for bundle in &bundles {
            turn.to(path::<Driver>(()))
                .ask(&DescribeBundle { bundle: *bundle }, &Describing { bundle: *bundle, generation })?;
        }
        let left = u32::try_from(bundles.len()).unwrap_or(u32::MAX);
        self.toolbox = Toolbox::Reading { generation, programs: BTreeMap::new(), left };

        self.tools_read(turn)
    }

    /// A bundle's manifest: its programs kept; once every bundle is read, the offers are checked and declared.
    pub(super) fn take_manifest(
        &mut self,
        bundle: Ref<Blob>,
        generation: u64,
        answered: Answered<BundleDescribed>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Toolbox::Reading { generation: active, programs, left } = &mut self.toolbox else {
            return self.take_static_sync_manifest(bundle, generation, answered, turn);
        };
        if *active != generation {
            return self.take_static_sync_manifest(bundle, generation, answered, turn);
        }
        let manifest = match answered {
            Answered::Yes(BundleDescribed::Found { manifest }) => unpack::<BundleManifest>(turn.read(&manifest))
                .map_err(|error| text!("tool bundle {:?} declares no programs: {error}", bundle.digest())),
            Answered::Yes(BundleDescribed::Invalid { detail }) => {
                Err(text!("tool bundle {:?} is not a bundle of programs: {detail}", bundle.digest()))
            }
            Answered::Yes(_) => Err(text!("the journal keeps no tool bundle {:?}", bundle.digest())),
            Answered::No(unanswered) => Err(text!("the driver did not describe a tool bundle: {unanswered:?}")),
        };
        let manifest = match manifest {
            Ok(manifest) => manifest,
            Err(detail) => return self.fault(detail, turn),
        };
        for offer in self.opened.tools.iter().filter(|offer| offer.program.bundle == bundle) {
            if let Some(program) = manifest.program(&offer.program.name) {
                programs.insert(offer.program, program.clone());
            }
        }
        *left = left.saturating_sub(1);

        self.tools_read(turn)
    }

    /// Once every bundle is read, checks each offer against its program's manifest and declares the tools: an offer
    /// whose program its bundle does not declare, or that does not fit it, faults the session.
    fn tools_read(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Toolbox::Reading { programs, left: 0, .. } = &self.toolbox else {
            return Ok(());
        };
        let manifests = programs.clone();
        let checked = self.opened.tools.iter().try_for_each(|offer| {
            let tool = &offer.tool_name;
            let manifest = manifests
                .get(&offer.program)
                .ok_or_else(|| text!("tool {tool}: its bundle declares no program {}", offer.program.name))?;
            validate_offer(offer, manifest, &self.slots).map_err(|error| text!("tool {tool}: {error}"))
        });
        let declared = checked.and_then(|()| {
            tool_declarations(&self.opened.tools, &manifests, &mut Budget::new(DECLARATION_BUDGET_BYTES))
                .map_err(|error| text!("{error}"))
        });
        match declared {
            Ok(declarations) => {
                self.toolbox = Toolbox::Ready { manifests, declarations };
                self.advance(turn)
            }
            Err(detail) => self.fault(detail, turn),
        }
    }

    /// Draws the session's bearer, to offer its tools and open its agent once they are declared; a session that offers
    /// no tools opens its agent at once, told of no server.
    pub(super) fn connect(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.opened.tools.is_empty() && !self.stage_scope.is_project() && !self.colony_scope.is_bound() {
            return self.open(Vec::new(), turn);
        }
        turn.run(&Draw, &Minting)?;
        self.link = Link::Drawing;

        Ok(())
    }

    /// The bearer drawn: registered with the root, which lets a request bearing it in as the session's scope.
    pub(super) fn take_bearer(&mut self, answered: &Answered<Drawn>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let token = match answered {
            Answered::Yes(Drawn::Bytes(bytes)) => Token::of(*bytes),
            Answered::Yes(Drawn::Unavailable) => {
                return self
                    .fault(text!("the host serves no randomness, so the session's bearer cannot be drawn"), turn);
            }
            Answered::Yes(Drawn::Unfilled) => {
                return self.fault(text!("the host's randomness filled nothing, so no bearer was drawn"), turn);
            }
            Answered::No(unanswered) => return self.fault(text!("no bearer was drawn: {unanswered:?}"), turn),
        };
        turn.to(self.root).ask(&Register { key: self.key, token }, &Registering)?;
        self.link = Link::Registering { bearer: token.hex() };

        Ok(())
    }

    /// The stack listens: the session's tools are offered to `Mcp` in its scope, each by the JSON Schema of its
    /// arguments, answering JSON, and this worker answering each call of them.
    pub(super) fn take_registration(
        &mut self,
        answered: Answered<Registered>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Link::Registering { bearer } = &self.link else {
            return Ok(());
        };
        let bearer = bearer.clone();
        let url = match answered {
            Answered::Yes(Registered::Ready { url }) => url,
            Answered::Yes(Registered::Unavailable { detail }) => return self.fault(detail, turn),
            Answered::No(unanswered) => {
                return self.fault(text!("the bearer was not registered: {unanswered:?}"), turn);
            }
        };
        if self.tools_offered {
            self.link = Link::SyncingInitialTools { url, bearer };
            return self.maybe_open_after_initial_sync(turn);
        }
        let Toolbox::Ready { manifests, declarations } = &self.toolbox else {
            return Ok(());
        };
        let static_sheets = static_tool_sheets(&self.opened.tools, manifests, declarations);
        let mut tools = static_sheets.clone();
        let (stage_sheets, stage_names, offered_bridge) = self.initial_stage_tool_sheets(turn);
        tools.extend(stage_sheets);
        let (colony_sheets, offered_colony) = self.initial_colony_tool_sheets();
        tools.extend(colony_sheets);
        let offer = OfferScoped { scope: self.scope, tools, worker: turn.me().protocol::<Tooling>() };
        let initial = Offering::Initial { static_sheets, stage_names, offered_bridge, offered_colony };
        turn.to(path::<Mcp>(())).ask(&offer, &initial)?;
        self.link = Link::Offering { url, bearer };

        Ok(())
    }

    /// `Mcp` holds the session's tools: the agent is started, told of them as its MCP server `bloomery`, called with the
    /// session's bearer.
    pub(super) fn take_offered(
        &mut self,
        answered: &Answered<Offered>,
        static_sheets: Vec<ToolSheet>,
        stage_names: Vec<Str>,
        offered_bridge: bool,
        offered_colony: bool,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Link::Offering { url, bearer } = &self.link else {
            return Ok(());
        };
        let url = url.clone();
        let bearer = bearer.clone();
        match answered {
            Answered::Yes(Offered::Yes) => {
                self.tools_offered = true;
                self.offered_static_sheets =
                    static_sheets.into_iter().map(|sheet| (sheet.name.clone(), sheet)).collect();
                self.offered_stage_tools = stage_names;
                self.bridge_tools = if offered_bridge {
                    BridgeToolsState::Offered
                } else {
                    BridgeToolsState::Unoffered
                };
                self.colony_tools = if offered_colony {
                    ColonyToolsState::Offered
                } else {
                    ColonyToolsState::Unoffered
                };
                if self.static_tools_sync == StaticToolsSync::Dirty {
                    self.sync_static_tools_to_mcp(turn)?;
                }
                if self.stage_sync == StageSyncState::Dirty {
                    self.sync_stage_tools_to_mcp(turn)?;
                }
                if self.colony_sync == ColonySyncState::Dirty {
                    self.sync_colony_tools_to_mcp(turn)?;
                }
                if self.colony_scope.is_bound() || self.local_agent_sync == LocalAgentSyncState::Dirty {
                    self.sync_local_agent_tools_to_mcp(turn)?;
                }
            }
            Answered::Yes(refused) => {
                return self.fault(text!("the MCP root refused the session's tools: {refused:?}"), turn);
            }
            Answered::No(unanswered) => {
                return self.fault(text!("the MCP root did not answer the session's tools: {unanswered:?}"), turn);
            }
        }
        self.link = Link::SyncingInitialTools { url, bearer };

        self.maybe_open_after_initial_sync(turn)
    }

    /// Opens the ACP connection once every initial secondary `OfferScoped` (`StageSync`, `ColonySync`, and
    /// `LocalAgentSync`) has settled in `Mcp`, guaranteeing `tools/list` observes the complete toolset on Turn 1.
    pub(super) fn maybe_open_after_initial_sync(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Link::SyncingInitialTools { url, bearer } = &self.link else {
            return Ok(());
        };
        let static_busy = self.static_tools_sync != StaticToolsSync::Idle;
        let stage_busy = matches!(self.stage_sync, StageSyncState::InFlight | StageSyncState::InFlightDirty);
        let colony_busy = matches!(self.colony_sync, ColonySyncState::InFlight | ColonySyncState::InFlightDirty);
        let local_busy =
            matches!(self.local_agent_sync, LocalAgentSyncState::InFlight | LocalAgentSyncState::InFlightDirty);
        if static_busy || stage_busy || colony_busy || local_busy {
            return Ok(());
        }
        let server = McpServer::Http {
            name: text!("{SERVER_NAME}"),
            url: url.clone(),
            headers: vec![McpHeader { name: text!("Authorization"), value: text!("Bearer {bearer}") }],
            loading: ToolLoading::Upfront,
        };

        self.open(vec![server], turn)
    }

    /// Closes an idle (or pre-send starting) ACP connection when the session's `Mcp` toolset changed after the
    /// connection opened so the next prompt reconnects with a fresh `tools/list` snapshot. When a turn is already
    /// running, marks [`LinkRecycle::PendingOnIdle`] so the connection recycles as soon as the turn finishes.
    pub(super) fn recycle_idle_link_for_tool_change(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match self.turning {
            Turning::Running { .. } | Turning::Finishing { .. } => {
                self.link_recycle = LinkRecycle::PendingOnIdle;
                return Ok(());
            }
            Turning::Ending => return Ok(()),
            Turning::Idle | Turning::Starting { .. } => {}
        }
        self.link_recycle = LinkRecycle::Current;
        if matches!(
            self.link,
            Link::Opening { .. }
                | Link::Initializing { .. }
                | Link::Joining { .. }
                | Link::Configuring { .. }
                | Link::Ready { .. }
        ) {
            self.close_link(turn)?;
        }
        if matches!(self.turning, Turning::Starting { .. }) {
            self.advance(turn)?;
        }

        Ok(())
    }

    /// Starts the agent by its remote endpoint (if bound) or local profile, to be told of `servers`.
    fn open(&mut self, servers: Vec<McpServer>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(remote) = &self.remote {
            let open = OpenRemoteConnection {
                endpoint: remote.endpoint.clone(),
                auth_secret: remote.auth_secret.clone(),
                listener: turn.me().protocol(),
            };
            turn.to(path::<Acp>(())).ask(&open, &Linking)?;
            self.link = Link::Opening { servers };
            return Ok(());
        }
        let Ok(profile) = AgentProfileName::parse(Str::copy_str(self.agent.agent.as_str())) else {
            return self.fault(text!("the session's agent {} is no profile's name", self.agent.agent), turn);
        };
        let open = OpenConnection {
            profile,
            working_dir: Some(self.settings.working_dir.clone()),
            listener: turn.me().protocol(),
        };
        turn.to(path::<Acp>(())).ask(&open, &Linking)?;
        self.link = Link::Opening { servers };

        Ok(())
    }

    /// The agent runs: it is initialized, offered none of the client's methods, so it reads and writes nothing of the
    /// host's but through the session's tools.
    pub(super) fn take_connection(
        &mut self,
        answered: Answered<Opened>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Link::Opening { servers } = &self.link else {
            if let Answered::Yes(Opened::Connected(connection)) = answered {
                turn.to(connection).send(&aethereal_acp::Close)?;
            }
            return Ok(());
        };
        let servers = servers.clone();
        let connection = match answered {
            Answered::Yes(Opened::Connected(connection)) => connection,
            Answered::Yes(Opened::Refused(refused)) => {
                let detail = text!("the agent {} did not start: {refused:?}", self.agent.agent);
                let event =
                    StreamEvent::ProviderUnavailable { profile: self.agent.agent.clone(), detail: detail.clone() };
                turn.to(self.root).send(&AcpStreamEvent { session: self.opened.session.clone(), event })?;
                return self.fault(detail, turn);
            }
            Answered::No(unanswered) => {
                let detail = text!("the agent did not start: {unanswered:?}");
                let event =
                    StreamEvent::ProviderUnavailable { profile: self.agent.agent.clone(), detail: detail.clone() };
                turn.to(self.root).send(&AcpStreamEvent { session: self.opened.session.clone(), event })?;
                return self.fault(detail, turn);
            }
        };
        turn.to(connection).ask(&Initialize(InitializeParams::new(ClientCapabilities::default())), &Linking)?;
        self.link = Link::Initializing { servers, connection };

        Ok(())
    }

    /// The agent initialized: its session is opened, the agent's own loaded again when the session names one and the
    /// agent can, told of the servers it was started for.
    pub(super) fn take_initialized(
        &mut self,
        answered: Answered<Initialized>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Link::Initializing { servers, connection } = &self.link else {
            return Ok(());
        };
        let (mcp_servers, connection) = (servers.clone(), *connection);
        let result = match answered {
            Answered::Yes(Initialized::Ready(result)) => result,
            Answered::Yes(Initialized::Failed(failure)) => {
                let detail = text!("the agent did not initialize: {failure}");
                let event =
                    StreamEvent::ProviderUnavailable { profile: self.agent.agent.clone(), detail: detail.clone() };
                turn.to(self.root).send(&AcpStreamEvent { session: self.opened.session.clone(), event })?;
                return self.fault(detail, turn);
            }
            Answered::No(unanswered) => {
                let detail = text!("the agent did not initialize: {unanswered:?}");
                let event =
                    StreamEvent::ProviderUnavailable { profile: self.agent.agent.clone(), detail: detail.clone() };
                turn.to(self.root).send(&AcpStreamEvent { session: self.opened.session.clone(), event })?;
                return self.fault(detail, turn);
            }
        };
        let cwd = self.settings.working_dir.clone();
        let attempt = match &self.bound_external_session {
            WorkerExternalSession::Bound(id) if result.agent_capabilities.load_session => {
                let load = LoadSessionParams { session_id: Str::copy_str(id.as_str()), cwd, mcp_servers };
                turn.to(connection).ask(&LoadSession(load), &Linking)?;
                JoinAttempt::LoadSession(id.clone())
            }
            WorkerExternalSession::Bound(_) | WorkerExternalSession::Unbound => {
                turn.to(connection).ask(&NewSession(NewSessionParams { cwd, mcp_servers }), &Linking)?;
                JoinAttempt::NewSession
            }
        };
        let (capabilities, methods) = (result.agent_capabilities, result.auth_methods);
        self.link = Link::Joining { connection, capabilities, methods, attempt };

        Ok(())
    }

    /// The agent's session opened, and the prompt waiting is sent; or it was refused, as one that wants a sign-in
    /// first is, which subscribers are told so a UI offers it.
    pub(super) fn take_joined(
        &mut self,
        answered: Answered<AcpSessionOpened>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Link::Joining { connection, capabilities, methods, attempt } = &self.link else {
            return Ok(());
        };
        let (connection, capabilities, methods, attempt) =
            (*connection, *capabilities, methods.clone(), attempt.clone());
        let fresh = matches!(attempt, JoinAttempt::NewSession);
        let failure = match answered {
            Answered::Yes(AcpSessionOpened::Ready(created)) => {
                if let Ok(external_id) = ExternalSessionId::parse(created.session_id.as_str()) {
                    if fresh {
                        let bound = AcpSessionBound {
                            session: self.opened.session.clone(),
                            external_session_id: external_id.clone(),
                        };
                        let mut batch = Batch::new();
                        let cause = self.turning.trigger().map_or(Cause::Seed, Cause::Entry);
                        if batch.event(&bound, cause).is_ok() {
                            self.record(&batch, Commit::Recorded, turn)?;
                        }
                    }
                    self.bound_external_session = WorkerExternalSession::Bound(external_id.clone());
                    let event = StreamEvent::SessionConnected {
                        profile: self.agent.agent.clone(),
                        external_session_id: external_id,
                        models: build_reported_models(created.current_model.as_deref(), &created.available_models),
                        modes: build_reported_modes(created.current_mode.as_deref(), &created.available_modes),
                    };
                    turn.to(self.root).send(&AcpStreamEvent { session: self.opened.session.clone(), event })?;
                }

                let mut pending = self.initial_configs();
                if !pending.is_empty() {
                    let first = pending.remove(0);
                    let params = SetSessionConfigOptionParams {
                        session_id: created.session_id.clone(),
                        config_id: Str::from_static(first.config_id()),
                        value: first.wire_value(),
                    };
                    turn.to(connection).ask(&SetSessionConfigOption(params), &Linking)?;
                    self.link = Link::Configuring {
                        connection,
                        external: created.session_id,
                        capabilities,
                        methods,
                        fresh,
                        model: created.current_model,
                        mode: created.current_mode,
                        applied: first,
                        remaining: pending,
                    };
                    return Ok(());
                }
                self.link = Link::Ready {
                    connection,
                    external: created.session_id,
                    capabilities,
                    methods,
                    fresh,
                    model: created.current_model,
                    mode: created.current_mode,
                };
                return self.advance(turn);
            }
            Answered::Yes(AcpSessionOpened::Failed(RequestFailure::Rpc(error))) if error.is_auth_required() => {
                return self.require_sign_in(&error, turn);
            }
            Answered::Yes(AcpSessionOpened::Failed(failure)) => failure,
            Answered::No(unanswered) => {
                let detail = text!("the agent did not open its session: {unanswered:?}");
                let event =
                    StreamEvent::ProviderUnavailable { profile: self.agent.agent.clone(), detail: detail.clone() };
                turn.to(self.root).send(&AcpStreamEvent { session: self.opened.session.clone(), event })?;
                return self.fault(detail, turn);
            }
        };
        let detail = text!("the agent did not open its session: {failure}");
        let event = match attempt {
            JoinAttempt::LoadSession(external_session_id) => {
                StreamEvent::SessionDetached { external_session_id, detail: detail.clone() }
            }
            JoinAttempt::NewSession => {
                StreamEvent::ProviderUnavailable { profile: self.agent.agent.clone(), detail: detail.clone() }
            }
        };
        turn.to(self.root).send(&AcpStreamEvent { session: self.opened.session.clone(), event })?;
        self.fault(detail, turn)
    }

    /// Ends the session on a request its agent refused with `error` until it is logged in: one to open its session, or
    /// a prompt once its login has expired. Subscribers are told so, with the methods it offers, so a UI offers a
    /// sign-in.
    pub fn require_sign_in(&mut self, error: &RpcError, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let detail = text!("the agent {} requires sign-in: {}", self.agent.agent, error.message);
        let event = StreamEvent::AuthRequired { methods: self.link.methods().to_vec(), detail: detail.clone() };
        turn.to(self.root).send(&AcpStreamEvent { session: self.opened.session.clone(), event })?;

        self.fault(detail, turn)
    }

    /// Moves through any pending initial [`SessionConfig`] options into `Ready`.
    pub(super) fn take_configured(
        &mut self,
        answered: &Answered<ConfigOptionSet>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Link::Configuring { connection, external, capabilities, methods, fresh, model, mode, applied, remaining } =
            &self.link
        else {
            return Ok(());
        };
        let (connection, external, capabilities, methods, fresh, mut model, mut mode, applied, mut remaining) = (
            *connection,
            external.clone(),
            *capabilities,
            methods.clone(),
            *fresh,
            model.clone(),
            mode.clone(),
            applied.clone(),
            remaining.clone(),
        );
        if matches!(answered, Answered::Yes(ConfigOptionSet::Done)) {
            apply_config_metadata(&applied, &mut model, &mut mode);
        }
        if !remaining.is_empty() {
            let next = remaining.remove(0);
            let params = SetSessionConfigOptionParams {
                session_id: external.clone(),
                config_id: Str::from_static(next.config_id()),
                value: next.wire_value(),
            };
            turn.to(connection).ask(&SetSessionConfigOption(params), &Linking)?;
            self.link = Link::Configuring {
                connection,
                external,
                capabilities,
                methods,
                fresh,
                model,
                mode,
                applied: next,
                remaining,
            };
            return Ok(());
        }
        self.link = Link::Ready { connection, external, capabilities, methods, fresh, model, mode };
        self.advance(turn)
    }

    /// Starts reading tools and opening the ACP subprocess ahead of the first prompt.
    pub(super) fn start_prewarm(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !matches!(self.link, Link::Closed) {
            return Ok(());
        }
        self.prewarming = true;
        self.read_tools(turn)?;
        self.advance(turn)
    }

    /// Stores and (if already connected) applies a typed [`SessionConfig`] live via `session/set_config_option`.
    pub fn apply_config(&mut self, config: &SessionConfig, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match config {
            SessionConfig::ThoughtLevel(level) => self.desired_thought_level = ConfiguredThoughtLevel::Explicit(*level),
            SessionConfig::Model(model) => self.desired_model = DesiredModel::Explicit(model.clone()),
            SessionConfig::Mode(mode) => self.desired_mode = DesiredMode::Explicit(mode.clone()),
        }
        if let Link::Ready { connection, external, model, mode, .. } = &mut self.link {
            let params = SetSessionConfigOptionParams {
                session_id: external.clone(),
                config_id: Str::from_static(config.config_id()),
                value: config.wire_value(),
            };
            turn.to(*connection).ask(&SetSessionConfigOption(params), &Linking)?;
            apply_config_metadata(config, model, mode);
        }
        Ok(())
    }

    fn initial_configs(&self) -> Vec<SessionConfig> {
        let mut out = Vec::new();
        if let DesiredModel::Explicit(model) = &self.desired_model {
            out.push(SessionConfig::Model(model.clone()));
        }
        if let DesiredMode::Explicit(mode) = &self.desired_mode {
            out.push(SessionConfig::Mode(mode.clone()));
        }
        if let ConfiguredThoughtLevel::Explicit(level) = self.desired_thought_level {
            out.push(SessionConfig::ThoughtLevel(level));
        }
        out
    }

    /// Moves prewarm or the prompt waiting on: once the tools are declared it draws the bearer; once the agent's
    /// session is open and the prompt's attachments are read, it sends the prompt.
    pub(super) fn advance(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let starting = matches!(self.turning, Turning::Starting { .. });
        if !starting && !self.prewarming {
            return Ok(());
        }
        let Toolbox::Ready { .. } = self.toolbox else {
            return Ok(());
        };
        if self.link == Link::Closed {
            self.prewarming = false;
            return self.connect(turn);
        }
        if self.static_tools_sync != StaticToolsSync::Idle {
            return Ok(());
        }
        if starting {
            return self.send_prompt(turn);
        }

        Ok(())
    }

    /// Closes the agent's connection, when there is one: its program is stopped, and none is left behind.
    pub(super) fn close_link(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(connection) = self.link.connection() {
            turn.to(connection).send(&aethereal_acp::Close)?;
            self.closing_links = self.closing_links.saturating_add(1);
        }
        self.link = Link::Closed;
        self.link_recycle = LinkRecycle::Current;

        Ok(())
    }
}

/// Builds the `Mcp` [`ToolSheet`] list for `declarations` from `offers` and `manifests`.
pub(super) fn static_tool_sheets(
    offers: &[ToolOffer],
    manifests: &BTreeMap<aethereal_bloomery_program::ProgramRef, aethereal_bloomery_program::ProgramManifest>,
    declarations: &[ToolDeclaration],
) -> Vec<ToolSheet> {
    declarations
        .iter()
        .map(|declaration| {
            let output = offers
                .iter()
                .find(|offer| offer.tool_name == declaration.name)
                .and_then(|offer| manifests.get(&offer.program).map(|manifest| (offer, manifest)))
                .filter(|(offer, manifest)| is_media_result(offer, manifest))
                .map_or(Output::Json, |_| Output::JsonOrImage);
            sheet(declaration, output)
        })
        .collect()
}

/// The sheet `Mcp` lists the session's tool `tool` by: its arguments as the JSON Schema the codec wrote of them, which
/// the worker checks a call's against itself, and `output` as what its calls may answer.
fn sheet(tool: &ToolDeclaration, output: Output) -> ToolSheet {
    ToolSheet::raw_json(tool.name.clone().into_text(), tool.description.clone(), tool.input_schema.clone(), output)
}

fn apply_config_metadata(config: &SessionConfig, model: &mut Option<Str>, mode: &mut Option<Str>) {
    match config {
        SessionConfig::ThoughtLevel(level) => {
            if let Some(current) = model.as_deref() {
                if let Some(base) = current
                    .strip_suffix("-high")
                    .or_else(|| current.strip_suffix("-xhigh"))
                    .or_else(|| current.strip_suffix("-medium"))
                    .or_else(|| current.strip_suffix("-low"))
                {
                    *model = Some(text!("{base}-{}", level.as_acp_value()));
                }
            }
        }
        SessionConfig::Model(next_model) => {
            *model = Some(Str::copy_str(next_model.as_str()));
        }
        SessionConfig::Mode(next_mode) => {
            *mode = Some(Str::copy_str(next_mode.as_str()));
        }
    }
}

fn build_reported_models(current: Option<&str>, available: &[Str]) -> ReportedModels {
    let mut parsed: Vec<ModelId> = available.iter().filter_map(|raw| ModelId::parse(raw.as_str()).ok()).collect();
    let current_id = current.and_then(|raw| ModelId::parse(raw).ok()).or_else(|| parsed.first().cloned());
    let Some(current_id) = current_id else {
        return ReportedModels::Unspecified;
    };
    if !parsed.contains(&current_id) {
        parsed.insert(0, current_id.clone());
    }
    ReportedModels::Known { current: current_id, available: parsed }
}

fn build_reported_modes(current: Option<&str>, available: &[Str]) -> ReportedModes {
    let mut parsed: Vec<ModeId> = available.iter().filter_map(|raw| ModeId::parse(raw.as_str()).ok()).collect();
    let current_id = current.and_then(|raw| ModeId::parse(raw).ok()).or_else(|| parsed.first().cloned());
    let Some(current_id) = current_id else {
        return ReportedModes::Unspecified;
    };
    if !parsed.contains(&current_id) {
        parsed.insert(0, current_id.clone());
    }
    ReportedModes::Known { current: current_id, available: parsed }
}
