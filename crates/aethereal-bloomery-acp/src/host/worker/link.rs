//! A worker's tools and its agent: each bundle's manifest read through the driver and every offer checked, the bearer
//! drawn and registered with the root, the tools offered to `Mcp` in the session's scope, and the agent started,
//! initialized, and its session opened (ADR-0070).

use super::{AcpSession, Describing, Link, Linking, Minting, Offering, Registering, Toolbox, Turning};
use crate::Token;
use crate::mail::{Register, Registered};
use crate::permission::SERVER_NAME;
use crate::stream::{AcpStreamEvent, StreamEvent};
use aethereal_acp::protocol::{
    AgentProfileName, ClientCapabilities, ConfigOptionSet, InitializeParams, Initialized, LoadSessionParams, McpHeader,
    McpServer, NewSessionParams, RequestFailure, SessionOpened as AcpSessionOpened, SetSessionConfigOptionParams,
};
use aethereal_acp::{Acp, Initialize, LoadSession, NewSession, OpenConnection, Opened, SetSessionConfigOption};
use aethereal_actor::{Answered, Draw, Drawn, Fault, Turn, path};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_llm::ToolDeclaration;
use aethereal_bloomery_llm::codec::{is_media_result, tool_declarations, validate_offer};
use aethereal_bloomery_program::{BundleDescribed, BundleManifest, DescribeBundle, Driver, unpack};
use aethereal_data::{Budget, Str, text};
use aethereal_mcp::Mcp;
use aethereal_tools::{OfferScoped, Offered, Output, ToolSheet, Tooling};
use std::collections::{BTreeMap, BTreeSet};

/// The most bytes the codec writes for the session's tool declarations.
const DECLARATION_BUDGET_BYTES: usize = 1 << 20;

impl AcpSession {
    /// Asks the driver for each of the session's bundles' manifests, once.
    pub(super) fn read_tools(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.toolbox != Toolbox::Unread {
            return Ok(());
        }
        let bundles: BTreeSet<Ref<Blob>> = self.opened.tools.iter().map(|offer| offer.program.bundle).collect();
        for bundle in &bundles {
            turn.to(path::<Driver>(())).ask(&DescribeBundle { bundle: *bundle }, &Describing { bundle: *bundle })?;
        }
        let left = u32::try_from(bundles.len()).unwrap_or(u32::MAX);
        self.toolbox = Toolbox::Reading { programs: BTreeMap::new(), left };

        self.tools_read(turn)
    }

    /// A bundle's manifest: its programs kept; once every bundle is read, the offers are checked and declared.
    pub(super) fn take_manifest(
        &mut self,
        bundle: Ref<Blob>,
        answered: Answered<BundleDescribed>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Toolbox::Reading { programs, left } = &mut self.toolbox else {
            return Ok(());
        };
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
        let Toolbox::Reading { programs, left: 0 } = &self.toolbox else {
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
        if self.opened.tools.is_empty() {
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
            let server = McpServer::Http {
                name: text!("{SERVER_NAME}"),
                url,
                headers: vec![McpHeader { name: text!("Authorization"), value: text!("Bearer {bearer}") }],
            };
            return self.open(vec![server], turn);
        }
        let Toolbox::Ready { manifests, declarations } = &self.toolbox else {
            return Ok(());
        };
        let tools = declarations
            .iter()
            .map(|declaration| {
                let output = self
                    .opened
                    .tools
                    .iter()
                    .find(|offer| offer.tool_name == declaration.name)
                    .and_then(|offer| manifests.get(&offer.program).map(|manifest| (offer, manifest)))
                    .filter(|(offer, manifest)| is_media_result(offer, manifest))
                    .map_or(Output::Json, |_| Output::JsonOrImage);
                sheet(declaration, output)
            })
            .collect();
        let offer = OfferScoped { scope: self.scope, tools, worker: turn.me().protocol::<Tooling>() };
        turn.to(path::<Mcp>(())).ask(&offer, &Offering)?;
        self.link = Link::Offering { url, bearer };

        Ok(())
    }

    /// `Mcp` holds the session's tools: the agent is started, told of them as its MCP server `bloomery`, called with the
    /// session's bearer.
    pub(super) fn take_offered(
        &mut self,
        answered: &Answered<Offered>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Link::Offering { url, bearer } = &self.link else {
            return Ok(());
        };
        match answered {
            Answered::Yes(Offered::Yes) => self.tools_offered = true,
            Answered::Yes(refused) => {
                return self.fault(text!("the MCP root refused the session's tools: {refused:?}"), turn);
            }
            Answered::No(unanswered) => {
                return self.fault(text!("the MCP root did not answer the session's tools: {unanswered:?}"), turn);
            }
        }
        let server = McpServer::Http {
            name: text!("{SERVER_NAME}"),
            url: url.clone(),
            headers: vec![McpHeader { name: text!("Authorization"), value: text!("Bearer {bearer}") }],
        };

        self.open(vec![server], turn)
    }

    /// Starts the agent by its profile, to be told of `servers`.
    fn open(&mut self, servers: Vec<McpServer>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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
            return Ok(());
        };
        let servers = servers.clone();
        let connection = match answered {
            Answered::Yes(Opened::Connected(connection)) => connection,
            Answered::Yes(Opened::Refused(refused)) => {
                return self.fault(text!("the agent {} did not start: {refused:?}", self.agent.agent), turn);
            }
            Answered::No(unanswered) => return self.fault(text!("the agent did not start: {unanswered:?}"), turn),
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
                return self.fault(text!("the agent did not initialize: {}", failed(&failure)), turn);
            }
            Answered::No(unanswered) => return self.fault(text!("the agent did not initialize: {unanswered:?}"), turn),
        };
        let cwd = self.settings.working_dir.clone();
        let resumed = self.agent.external_session_id.clone().filter(|_| result.agent_capabilities.load_session);
        let fresh = resumed.is_none();
        match resumed {
            Some(session_id) => {
                let load = LoadSessionParams { session_id, cwd, mcp_servers };
                turn.to(connection).ask(&LoadSession(load), &Linking)?;
            }
            None => {
                turn.to(connection).ask(&NewSession(NewSessionParams { cwd, mcp_servers }), &Linking)?;
            }
        }
        let (capabilities, methods) = (result.agent_capabilities, result.auth_methods);
        self.link = Link::Joining { connection, capabilities, methods, fresh };

        Ok(())
    }

    /// The agent's session opened, and the prompt waiting is sent; or it was refused, as one that wants a sign-in
    /// first is, which subscribers are told so a UI offers it.
    pub(super) fn take_joined(
        &mut self,
        answered: Answered<AcpSessionOpened>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Link::Joining { connection, capabilities, methods, fresh } = &self.link else {
            return Ok(());
        };
        let (connection, capabilities, methods, fresh) = (*connection, *capabilities, methods.clone(), *fresh);
        let failure = match answered {
            Answered::Yes(AcpSessionOpened::Ready(created)) => {
                if let Some(level) = self.desired_thought_level.clone() {
                    let params = SetSessionConfigOptionParams {
                        session_id: created.session_id.clone(),
                        config_id: Str::from_static("thought_level"),
                        value: level,
                    };
                    turn.to(connection).ask(&SetSessionConfigOption(params), &Linking)?;
                    self.link = Link::Configuring {
                        connection,
                        external: created.session_id,
                        capabilities,
                        fresh,
                        model: created.current_model,
                        mode: created.current_mode,
                    };
                    return Ok(());
                }
                self.link = Link::Ready {
                    connection,
                    external: created.session_id,
                    capabilities,
                    fresh,
                    model: created.current_model,
                    mode: created.current_mode,
                };
                return self.advance(turn);
            }
            Answered::Yes(AcpSessionOpened::Failed(failure)) => failure,
            Answered::No(unanswered) => {
                return self.fault(text!("the agent did not open its session: {unanswered:?}"), turn);
            }
        };
        if let RequestFailure::Rpc(error) = &failure
            && error.is_auth_required()
        {
            let detail =
                text!("the agent {} requires sign-in before it opens a session: {}", self.agent.agent, error.message);
            let event = StreamEvent::AuthRequired { methods, detail: detail.clone() };
            turn.to(self.root).send(&AcpStreamEvent { session: self.opened.session.clone(), event })?;
            return self.fault(detail, turn);
        }

        self.fault(text!("the agent did not open its session: {}", failed(&failure)), turn)
    }

    /// Moves into `Ready` once an explicit user `thought_level` config request answers (whether accepted or not).
    pub(super) fn take_configured(
        &mut self,
        answered: &Answered<ConfigOptionSet>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Link::Configuring { connection, external, capabilities, fresh, model, mode } = &self.link else {
            return Ok(());
        };
        let (connection, external, capabilities, fresh, mut model, mode) =
            (*connection, external.clone(), *capabilities, *fresh, model.clone(), mode.clone());
        if matches!(answered, Answered::Yes(ConfigOptionSet::Done))
            && let Some(level) = self.desired_thought_level.as_deref()
            && let Some(current) = model.as_deref()
            && let Some(base) = current
                .strip_suffix("-high")
                .or_else(|| current.strip_suffix("-xhigh"))
                .or_else(|| current.strip_suffix("-medium"))
                .or_else(|| current.strip_suffix("-low"))
        {
            model = Some(text!("{base}-{level}"));
        }
        self.link = Link::Ready { connection, external, capabilities, fresh, model, mode };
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

    /// Stores and (if already connected) applies an explicit user `thought_level` live via `session/set_config_option`.
    pub(super) fn apply_thought_level(&mut self, level: &Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.desired_thought_level = Some(level.clone());
        if let Link::Ready { connection, external, model, .. } = &mut self.link {
            let params = SetSessionConfigOptionParams {
                session_id: external.clone(),
                config_id: Str::from_static("thought_level"),
                value: level.clone(),
            };
            turn.to(*connection).ask(&SetSessionConfigOption(params), &Linking)?;
            if let Some(current) = model.as_deref()
                && let Some(base) = current
                    .strip_suffix("-high")
                    .or_else(|| current.strip_suffix("-xhigh"))
                    .or_else(|| current.strip_suffix("-medium"))
                    .or_else(|| current.strip_suffix("-low"))
            {
                *model = Some(text!("{base}-{level}"));
            }
        }
        Ok(())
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
        if starting {
            return self.send_prompt(turn);
        }

        Ok(())
    }

    /// Closes the agent's connection, when there is one: its program is stopped, and none is left behind.
    pub(super) fn close_link(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(connection) = self.link.connection() {
            turn.to(connection).send(&aethereal_acp::Close)?;
        }
        self.link = Link::Closed;

        Ok(())
    }
}

/// The sheet `Mcp` lists the session's tool `tool` by: its arguments as the JSON Schema the codec wrote of them, which
/// the worker checks a call's against itself, and `output` as what its calls may answer.
fn sheet(tool: &ToolDeclaration, output: Output) -> ToolSheet {
    ToolSheet::raw_json(tool.name.clone().into_text(), tool.description.clone(), tool.input_schema.clone(), output)
}

/// What a failed request of the agent's came to, for a reader.
fn failed(failure: &RequestFailure) -> Str {
    match failure {
        RequestFailure::Rpc(error) => text!("error {}: {}", error.code, error.message),
        RequestFailure::UnsupportedVersion { version } => text!("it speaks protocol version {version}"),
        RequestFailure::Malformed { detail } => text!("its answer was malformed: {detail}"),
        RequestFailure::Disconnected => text!("its connection ended"),
    }
}
