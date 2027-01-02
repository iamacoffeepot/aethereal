//! Guest-addressable [`Acp`] root marker and narrow [`AcpProfiles`] protocol (ADR-0006, ADR-0059, ADR-0070).
//!
//! Under `mail` without `stdio`, guests such as `Desk` declare `depends(Acp as AcpProfiles)` and ask
//! `path_as::<Acp, AcpProfiles>(())` with [`ListProfiles`] to read configured agent profiles directly without linking
//! process, HTTP, TCP, secrets, or substrate dependencies. Under `stdio`, [`Acp`] runs as a host root with the exact
//! same [`KindId`](aethereal_data::KindId).

use crate::protocol::AgentProfileName;
use aethereal_actor::{actor, protocol};
use aethereal_data::{Bound, Ephemeral, Plain};

#[cfg(feature = "stdio")]
use {
    crate::protocol::Initialized,
    crate::remote::OpenRemoteConnection,
    crate::stdio::{
        AcpConnection, AcpEvent, AcpSettings, AttachTransport, Launched, OpenConnection, Opened, ProbeAgent,
        ProbeResult, Probing, Waiting,
    },
    aethereal_actor::{Answered, Ended, Fault, Reply, Turn},
    aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt},
    std::collections::BTreeMap,
};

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

/// Narrow guest-facing protocol exposing only read-only configured profile discovery on [`Acp`].
#[protocol(ListProfiles(answers = ProfileList))]
pub struct AcpProfiles;

#[cfg(feature = "stdio")]
#[derive(Default)]
pub struct AcpHost {
    pub settings: AcpSettings,
    pub waiting: BTreeMap<u64, Waiting>,
    pub next: u64,
}

#[cfg(not(feature = "stdio"))]
#[derive(Default)]
pub struct AcpHost;

/// The ACP capability: starts agents the host's settings trust, and speaks to each through an `AcpConnection` beneath
/// it, keyed by its count (ADR-0070). An actor asks it to open a connection, attach a transport, probe an agent, or
/// list configured profiles at its typed path, `path::<Acp>(())`.
///
/// Under `mail` without `stdio`, this struct carries the identical `KindId` so WASM guests can address [`AcpProfiles`]
/// without linking host runtime dependencies.
#[derive(Bound)]
#[kind(name = "aether.acp")]
pub struct Acp {
    pub host: Ephemeral<AcpHost>,
}

#[actor(spawns(AcpConnection), run(with = "stdio"))]
impl Acp {
    fn begin(settings: AcpSettings) -> Result<Self, Fault> {
        Ok(Self { host: Ephemeral::new(AcpHost { settings, waiting: BTreeMap::new(), next: 0 }) })
    }

    /// Lists the names of all trusted agent profiles configured on this host.
    #[request]
    fn list_profiles(&mut self, _: ListProfiles) -> Result<ProfileList, Fault> {
        self.handle_list_profiles()
    }

    /// Starts the profile's agent beneath a new connection, and answers once its program runs.
    #[cfg(feature = "stdio")]
    #[request]
    fn open_connection(&mut self, open: OpenConnection, turn: &mut Turn<'_, Self>) -> Result<Reply<Opened>, Fault> {
        self.handle_open_connection(open, turn)
    }

    /// Opens a remote Streamable HTTP/WebSocket ACP connection directly using the shared sans-I/O `AcpMachine`.
    #[cfg(feature = "stdio")]
    #[request]
    fn open_remote_connection(
        &mut self,
        open: OpenRemoteConnection,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<Opened>, Fault> {
        self.handle_open_remote_connection(open, turn)
    }

    /// Stands a connection up over `transport`, at once.
    #[cfg(feature = "stdio")]
    #[request]
    fn attach_transport(&mut self, attach: AttachTransport, turn: &mut Turn<'_, Self>) -> Result<Opened, Fault> {
        self.handle_attach_transport(attach, turn)
    }

    /// Starts the profile's agent beneath a new connection that tells the root what it hears, to initialize it once
    /// its program runs.
    #[cfg(feature = "stdio")]
    #[request]
    fn probe_agent(&mut self, probe: ProbeAgent, turn: &mut Turn<'_, Self>) -> Result<Reply<ProbeResult>, Fault> {
        self.handle_probe_agent(probe, turn)
    }

    /// A connection's program started, or did not: an open is answered, and a probe's connection asked to
    /// initialize.
    #[cfg(feature = "stdio")]
    #[tell]
    fn launched(&mut self, launched: Launched, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_launched(launched, turn)
    }

    /// A probe's agent initialized, or did not: its connection is closed, ending its program, and the probe answered
    /// with what the agent said.
    #[answer]
    fn initialized(
        &mut self,
        answered: (Answered<Initialized>, Probing),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_initialized(answered, turn)
    }

    /// What a probe's agent says as it runs: only its stderr is of use, and is logged.
    #[cfg(feature = "stdio")]
    #[tell]
    fn event(&mut self, event: AcpEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_event(event, turn)
    }

    /// A connection the root waits on has ended before it answered: its request is answered so.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_ended(ended, turn)
    }
}

#[cfg(feature = "stdio")]
impl<H: Host> Bootstrap<H> for Acp {
    const SECTION: &'static str = "acp";
    type Settings = AcpSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: AcpSettings, (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), settings)?;

        Ok(())
    }
}
