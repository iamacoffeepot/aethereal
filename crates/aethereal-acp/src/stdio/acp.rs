//! The ACP capability's root: it opens a connection to an agent a trusted profile names, attaches one to a byte
//! stream it is handed, and probes an agent for what it can do and whether it wants a login (ADR-0070).

use super::connection::{AcpConnection, ClaudeLaunchMode, ConnectionConfig, Launch, Plan};
use super::{AcpEvent, AcpEvents, AcpSettings, AgentProfile, AgentProtocol, Close, Initialize};
use crate::protocol::{
    AgentCapabilities, AgentProfileName, AuthMethod, ClientCapabilities, InitializeParams, Initialized,
};
use crate::remote::{OpenRemoteConnection, RemoteEndpoint};
use aethereal_actor::{ActorRef, Answered, Ended, Fault, Held, Level, ProtocolRef, Reply, Spawn, Turn, actor};
use aethereal_data::{Bound, Plain, Str, text};
use aethereal_process::{Environment, StartError, Variable};
use aethereal_substrate::Bootstrap;
use aethereal_tcp::Transport;
use std::collections::BTreeMap;

/// What an actor asks the root to open: a connection to the agent the profile `profile` names, run in `working_dir`
/// or else the profile's own, telling `listener` what the agent says and asks as it runs. The connection, and the
/// agent's program, end when the listener does.
#[derive(Debug, Bound)]
#[kind(name = "aether.acp.open_connection")]
pub struct OpenConnection {
    pub profile: AgentProfileName,
    pub working_dir: Option<Str>,
    pub listener: ProtocolRef<AcpEvents>,
}

/// What an actor asks the root to attach: a connection to an agent at the other end of `transport`, a byte stream
/// that reads and writes as a TCP connection does, as the stdio of an agent in a container, telling `listener` what
/// it says and asks. No program is started.
#[derive(Debug, Bound)]
#[kind(name = "aether.acp.attach_transport")]
pub struct AttachTransport {
    pub transport: Transport,
    pub listener: ProtocolRef<AcpEvents>,
}

/// What an actor asks the root to probe: the agent the profile `profile` names, started, initialized, and ended again,
/// to learn what it can do and how it is logged in to.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.probe_agent")]
pub struct ProbeAgent {
    pub profile: AgentProfileName,
    pub working_dir: Option<Str>,
}

/// Asks [`Acp`] for the names of every configured agent profile in `AcpSettings`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.list_profiles")]
pub struct ListProfiles;

/// The configured agent profile names held by [`Acp`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.profile_list")]
pub struct ProfileList {
    pub profiles: Vec<AgentProfileName>,
}

/// Why an agent was not started.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.start_error")]
pub enum AcpStartError {
    /// No profile of the name asked for is in the settings.
    UnknownProfile,
    /// Nothing runnable is at the profile's program.
    NotFound,
    /// The host may not run it.
    PermissionDenied,
    /// The directory it was to run in is not one.
    InvalidWorkingDir,
    /// The host starts no programs.
    Unsupported,
    /// The host could not start it, or stand its connection up, as `detail` says.
    Failed { detail: Str },
}

impl From<StartError> for AcpStartError {
    fn from(refused: StartError) -> Self {
        match refused {
            StartError::NotFound => Self::NotFound,
            StartError::PermissionDenied => Self::PermissionDenied,
            StartError::InvalidWorkingDir => Self::InvalidWorkingDir,
            StartError::Unsupported => Self::Unsupported,
            StartError::Failed { detail } => Self::Failed { detail },
        }
    }
}

/// What an open or an attach came to.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.acp.opened")]
pub enum Opened {
    /// The connection, beneath the root, its agent running: ask it to [`Initialize`] first.
    Connected(ActorRef<AcpConnection>),
    Refused(AcpStartError),
}

/// What a probe came to. The connection and the agent's program have ended either way.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.probe_result")]
pub enum ProbeResult {
    /// The agent initialized, and offers no way to log in: it is ready for a session.
    Ready { protocol_version: u16, capabilities: AgentCapabilities },
    /// The agent initialized, and offers these ways to log in: it may refuse a session until one has been run, with
    /// `authenticate` or in a terminal.
    AuthRequired { protocol_version: u16, capabilities: AgentCapabilities, methods: Vec<AuthMethod> },
    /// The agent's program was not started.
    Unavailable(AcpStartError),
    /// The agent started, and did not initialize, as `detail` says.
    Failed { detail: Str },
}

/// What a connection tells the root once its program is started, or is not.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.launched")]
pub struct Launched {
    pub key: u64,
    pub outcome: LaunchOutcome,
}

/// Whether a connection's program started.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.launch_outcome")]
pub enum LaunchOutcome {
    /// It runs, and the connection reads and writes it.
    Running,
    /// It did not start, and the connection has ended.
    Refused(AcpStartError),
}

/// What the root keeps for a probe's `initialize`: which probe it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.acp.probing")]
pub struct Probing {
    key: u64,
}

/// A request the root holds until its connection has started its program, or has initialized.
#[derive(Bound)]
enum Waiting {
    /// An open, answered once its connection's program has started.
    Opening { held: Held<Opened>, connection: ActorRef<AcpConnection> },
    /// A probe, whose connection is asked to initialize, offering `capabilities`, once its program has started.
    Starting { held: Held<ProbeResult>, connection: ActorRef<AcpConnection>, capabilities: ClientCapabilities },
    /// A probe whose connection initializes.
    Initializing { held: Held<ProbeResult>, connection: ActorRef<AcpConnection> },
}

impl Waiting {
    /// The connection it waits on.
    const fn connection(&self) -> ActorRef<AcpConnection> {
        match self {
            Self::Opening { connection, .. }
            | Self::Starting { connection, .. }
            | Self::Initializing { connection, .. } => *connection,
        }
    }
}

/// The ACP capability: starts agents the host's settings trust, and speaks to each through an [`AcpConnection`]
/// beneath it, keyed by its count (ADR-0070). An actor asks it to [`OpenConnection`], to [`AttachTransport`], or to
/// [`ProbeAgent`], at its typed path, `path::<Acp>(())`.
///
/// It starts only the programs its settings' profiles name: a caller names a profile, and a name of a profile not
/// listed is refused before anything runs. It needs nothing of its host, so it is bootstrapped for every host; its
/// settings, the section `acp`, are its config. Each connection starts its program beneath `Processes`, which a
/// program lists before it.
#[derive(Bound, Bootstrap)]
#[kind(name = "aether.acp")]
pub struct Acp {
    settings: AcpSettings,
    waiting: BTreeMap<u64, Waiting>,
    next: u64,
}

#[actor(spawns(AcpConnection))]
impl Acp {
    fn begin(settings: AcpSettings) -> Result<Self, Fault> {
        Ok(Self { settings, waiting: BTreeMap::new(), next: 0 })
    }

    /// Lists the names of all trusted agent profiles configured on this host.
    #[request]
    #[allow(clippy::unnecessary_wraps, reason = "actor request handler returns Result")]
    fn list_profiles(&mut self, _: ListProfiles) -> Result<ProfileList, Fault> {
        let mut profiles: Vec<AgentProfileName> =
            self.settings.profiles.iter().map(|named| named.name.clone()).collect();
        for named in &self.settings.remote_profiles {
            if !profiles.contains(&named.name) {
                profiles.push(named.name.clone());
            }
        }
        Ok(ProfileList { profiles })
    }

    /// Starts the profile's agent beneath a new connection, and answers once its program runs.
    #[request]
    fn open_connection(&mut self, open: OpenConnection, turn: &mut Turn<'_, Self>) -> Result<Reply<Opened>, Fault> {
        if let Some(profile) = self.settings.profile(&open.profile) {
            let protocol = profile.protocol;
            let launch = launch(profile, open.working_dir);
            let (key, connection) = match self.spawn(turn, protocol, launch, ClaudeLaunchMode::Session, open.listener) {
                Ok(spawned) => spawned,
                Err(refused) => return Ok(Reply::Now(Opened::Refused(refused))),
            };
            let (held, later) = turn.hold();
            self.waiting.insert(key, Waiting::Opening { held, connection });

            return Ok(Reply::Later(later));
        }
        if let Some(remote) = self.settings.remote_profile(&open.profile).cloned() {
            return Ok(self.spawn_remote_opening(
                turn,
                remote.endpoint.as_str(),
                remote.auth_secret.as_deref(),
                open.listener,
            ));
        }
        Ok(Reply::Now(Opened::Refused(AcpStartError::UnknownProfile)))
    }

    /// Opens a remote Streamable HTTP/WebSocket ACP connection directly using the shared sans-I/O `AcpMachine`.
    #[request]
    #[allow(clippy::unnecessary_wraps, reason = "actor request handler returns Result")]
    fn open_remote_connection(
        &mut self,
        open: OpenRemoteConnection,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Opened>, Fault> {
        Ok(self.spawn_remote_opening(turn, open.endpoint.as_str(), open.auth_secret.as_deref(), open.listener))
    }

    /// Stands a connection up over `transport`, at once.
    #[request]
    fn attach_transport(&mut self, attach: AttachTransport, turn: &mut Turn<'_, Self>) -> Result<Opened, Fault> {
        let key = self.next;
        self.next += 1;
        let config = ConnectionConfig {
            key,
            plan: Plan::Attach(attach.transport),
            listener: attach.listener,
            max_line_bytes: self.settings.max_line_bytes,
        };
        let opened = match turn.spawn::<AcpConnection>(&key, config) {
            Ok(connection) => Opened::Connected(connection),
            Err(refused) => Opened::Refused(AcpStartError::Failed { detail: text!("{refused:?}") }),
        };

        Ok(opened)
    }

    /// Starts the profile's agent beneath a new connection that tells the root what it hears, to initialize it once
    /// its program runs.
    #[request]
    fn probe_agent(&mut self, probe: ProbeAgent, turn: &mut Turn<'_, Self>) -> Result<Reply<ProbeResult>, Fault> {
        let Some(profile) = self.settings.profile(&probe.profile) else {
            return Ok(Reply::Now(ProbeResult::Unavailable(AcpStartError::UnknownProfile)));
        };
        let protocol = profile.protocol;
        let capabilities = profile.client_capabilities;
        let launch = launch(profile, probe.working_dir);
        let listener = turn.me().protocol();
        let (key, connection) = match self.spawn(turn, protocol, launch, ClaudeLaunchMode::Probe, listener) {
            Ok(spawned) => spawned,
            Err(refused) => return Ok(Reply::Now(ProbeResult::Unavailable(refused))),
        };
        let (held, later) = turn.hold();
        self.waiting.insert(key, Waiting::Starting { held, connection, capabilities });

        Ok(Reply::Later(later))
    }

    /// A connection's program started, or did not: an open is answered, and a probe's connection asked to
    /// initialize.
    #[tell]
    fn launched(&mut self, Launched { key, outcome }: Launched, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(waiting) = self.waiting.remove(&key) else {
            return Ok(());
        };
        match (waiting, outcome) {
            (Waiting::Opening { held, connection }, LaunchOutcome::Running) => {
                turn.answer(held, &Opened::Connected(connection))?;
            }
            (Waiting::Opening { held, .. }, LaunchOutcome::Refused(refused)) => {
                turn.answer(held, &Opened::Refused(refused))?;
            }
            (Waiting::Starting { held, connection, capabilities }, LaunchOutcome::Running) => {
                let initialize = Initialize(InitializeParams::new(capabilities));
                turn.to(connection).ask(&initialize, &Probing { key })?;
                self.waiting.insert(key, Waiting::Initializing { held, connection });
            }
            (Waiting::Starting { held, .. } | Waiting::Initializing { held, .. }, LaunchOutcome::Refused(refused)) => {
                turn.answer(held, &ProbeResult::Unavailable(refused))?;
            }
            (waiting @ Waiting::Initializing { .. }, LaunchOutcome::Running) => {
                self.waiting.insert(key, waiting);
            }
        }

        Ok(())
    }

    /// A probe's agent initialized, or did not: its connection is closed, ending its program, and the probe answered
    /// with what the agent said.
    #[answer]
    fn initialized(
        &mut self,
        (answered, Probing { key }): (Answered<Initialized>, Probing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(Waiting::Initializing { held, connection }) = self.waiting.remove(&key) else {
            return Ok(());
        };
        turn.to(connection).send(&Close)?;
        let probed = match answered {
            Answered::Yes(Initialized::Ready(result)) if result.auth_methods.is_empty() => ProbeResult::Ready {
                protocol_version: result.protocol_version,
                capabilities: result.agent_capabilities,
            },
            Answered::Yes(Initialized::Ready(result)) => ProbeResult::AuthRequired {
                protocol_version: result.protocol_version,
                capabilities: result.agent_capabilities,
                methods: result.auth_methods,
            },
            Answered::Yes(Initialized::Failed(failure)) => ProbeResult::Failed { detail: text!("{failure:?}") },
            Answered::No(unanswered) => ProbeResult::Failed { detail: text!("{unanswered:?}") },
        };
        turn.answer(held, &probed)?;

        Ok(())
    }

    /// What a probe's agent says as it runs: only its stderr is of use, and is logged.
    #[tell]
    fn event(&mut self, event: AcpEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let AcpEvent::StderrLine(line) = event {
            turn.log(Level::Debug, format_args!("a probed agent's stderr: {line}"));
        }

        Ok(())
    }

    /// A connection the root waits on has ended before it answered: its request is answered so.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let found = self.waiting.iter().find(|(_, waiting)| waiting.connection().id() == ended.actor().id());
        let Some((&key, _)) = found else {
            return Ok(());
        };
        let Some(waiting) = self.waiting.remove(&key) else {
            return Ok(());
        };
        let detail = text!("the connection ended before its agent was ready");
        match waiting {
            Waiting::Opening { held, .. } => turn.answer(held, &Opened::Refused(AcpStartError::Failed { detail }))?,
            Waiting::Starting { held, .. } | Waiting::Initializing { held, .. } => {
                turn.answer(held, &ProbeResult::Failed { detail })?;
            }
        }

        Ok(())
    }
}

impl Acp {
    /// Spawns a connection, keyed by the root's next count, that starts `launch` using `protocol` and tells `listener`,
    /// watching it until ready.
    fn spawn(
        &mut self,
        turn: &mut Turn<'_, Self>,
        protocol: AgentProtocol,
        launch: Launch,
        mode: ClaudeLaunchMode,
        listener: ProtocolRef<AcpEvents>,
    ) -> Result<(u64, ActorRef<AcpConnection>), AcpStartError> {
        let key = self.next;
        self.next += 1;
        let plan = match protocol {
            AgentProtocol::Acp => Plan::Launch { launch, root: turn.me() },
            AgentProtocol::ClaudeStreamJson => Plan::Claude { launch, root: turn.me(), mode },
        };
        let config = ConnectionConfig { key, plan, listener, max_line_bytes: self.settings.max_line_bytes };
        let connection = turn
            .spawn::<AcpConnection>(&key, config)
            .map_err(|refused| AcpStartError::Failed { detail: text!("{refused:?}") })?;
        turn.watch(connection);

        Ok((key, connection))
    }

    fn spawn_remote_opening(
        &mut self,
        turn: &mut Turn<'_, Self>,
        endpoint_raw: &str,
        auth_secret: Option<&str>,
        listener: ProtocolRef<AcpEvents>,
    ) -> Reply<Opened> {
        let endpoint = match RemoteEndpoint::parse(endpoint_raw, auth_secret) {
            Ok(endpoint) => endpoint,
            Err(error) => {
                return Reply::Now(Opened::Refused(AcpStartError::Failed { detail: text!("{error}") }));
            }
        };
        let key = self.next;
        self.next += 1;
        let config = ConnectionConfig {
            key,
            plan: Plan::Remote { endpoint, root: turn.me() },
            listener,
            max_line_bytes: self.settings.max_line_bytes,
        };
        let connection = match turn.spawn::<AcpConnection>(&key, config) {
            Ok(connection) => connection,
            Err(refused) => {
                return Reply::Now(Opened::Refused(AcpStartError::Failed { detail: text!("{refused:?}") }));
            }
        };
        turn.watch(connection);
        let (held, later) = turn.hold();
        self.waiting.insert(key, Waiting::Opening { held, connection });

        Reply::Later(later)
    }
}

/// What starting `profile`'s agent in `working_dir`, or else the profile's own, takes: its program and arguments, and
/// the host's environment less what the profile removes, with what it sets.
fn launch(profile: &AgentProfile, working_dir: Option<Str>) -> Launch {
    let set =
        profile.env_set.iter().map(|variable| Variable { name: variable.name.clone(), value: variable.value.clone() });

    Launch {
        program: profile.program.clone(),
        args: profile.args.clone(),
        working_dir: working_dir.or_else(|| profile.working_dir.clone()),
        environment: Environment::InheritedWith { set: set.collect(), remove: profile.env_remove.clone() },
    }
}
