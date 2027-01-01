//! Management tools for [`Daemons`] (`list_daemons`, `start_daemon`, `stop_daemon`, `restart_daemon`), mirroring
//! `CorkBoardTools` (ADR-0053, ADR-0075).

use crate::{
    DaemonList, DaemonRestarted, DaemonSpec, DaemonStarted, DaemonStopped, Daemons, DaemonsControl, DaemonsQuery,
    ListDaemons, RestartDaemon, RestartDaemonInput, RestartResult, StartDaemon, StartDaemonInput, StartResult,
    StopDaemon, StopDaemonInput, StopResult,
};
use aethereal_actor::{Answered, Beginning, Fault, Level, ProtocolRef, Reply, Turn, actor, path, path_as};
use aethereal_data::{Bound, Plain, text};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{Called, ForwardedCall, Offer, Offered, Tools, tools};

/// Maximum input payload bytes accepted by a daemon management tool call.
const INPUT_BYTES: usize = 64 * 1024;

/// Context kept while offering [`DaemonsTools`] to `Tools`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.daemons.tools_offering")]
pub struct DaemonsToolsOffering;

/// Configuration for [`DaemonsTools`]: the capability-gated [`ProtocolRef<DaemonsControl>`] provided by
/// `Daemons::bootstrap`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.daemons.tools_config")]
pub struct DaemonsToolsConfig {
    pub control: ProtocolRef<DaemonsControl>,
}

/// Opt-in companion worker offering `list_daemons`, `start_daemon`, `stop_daemon`, and `restart_daemon` to `Tools`.
#[derive(Bound)]
#[kind(name = "aether.daemons.tools")]
pub struct DaemonsTools {
    control: ProtocolRef<DaemonsControl>,
}

#[tools(flagged, async)]
#[actor(depends(Daemons as DaemonsQuery, Tools))]
impl DaemonsTools {
    fn begin(config: DaemonsToolsConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let offer = Offer { tools: Self::tool_sheets(), worker: turn.me().protocol() };
        turn.to(path::<Tools>(())).ask(&offer, &DaemonsToolsOffering)?;

        Ok(Self { control: config.control })
    }

    #[answer]
    fn offered(
        &mut self,
        (answered, _): (Answered<Offered>, DaemonsToolsOffering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match answered {
            Answered::Yes(Offered::Yes) => {}
            Answered::Yes(refused) => turn.log(Level::Warn, text!("Tools refused DaemonsTools offer: {refused:?}")),
            Answered::No(why) => turn.log(Level::Warn, text!("Tools did not answer DaemonsTools offer: {why:?}")),
        }

        Ok(())
    }

    #[answer]
    fn listed(
        &mut self,
        (answered, call): (Answered<DaemonList>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(list) => Ok(list),
            Answered::No(why) => Err(text!("daemons did not answer list_daemons: {why:?}")),
        };

        call.answer(turn, output)
    }

    #[answer]
    fn started(
        &mut self,
        (answered, call): (Answered<StartResult>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(StartResult::Started { path }) => Ok(DaemonStarted { path }),
            Answered::Yes(StartResult::Refused(why)) => Err(text!("start_daemon refused: {why:?}")),
            Answered::No(why) => Err(text!("daemons did not answer start_daemon: {why:?}")),
        };

        call.answer(turn, output)
    }

    #[answer]
    fn stopped(
        &mut self,
        (answered, call): (Answered<StopResult>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(StopResult::Stopped) => Ok(DaemonStopped { stopped: true }),
            Answered::Yes(StopResult::Unresponsive) => Ok(DaemonStopped { stopped: false }),
            Answered::Yes(StopResult::Refused(why)) => Err(text!("stop_daemon refused: {why:?}")),
            Answered::No(why) => Err(text!("daemons did not answer stop_daemon: {why:?}")),
        };

        call.answer(turn, output)
    }

    #[answer]
    fn restarted(
        &mut self,
        (answered, call): (Answered<RestartResult>, ForwardedCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let output = match answered {
            Answered::Yes(RestartResult::Restarted { path }) => Ok(DaemonRestarted { path }),
            Answered::Yes(RestartResult::Refused(why)) => Err(text!("restart_daemon refused: {why:?}")),
            Answered::No(why) => Err(text!("daemons did not answer restart_daemon: {why:?}")),
        };

        call.answer(turn, output)
    }

    #[tool(spec, json, input_bytes = INPUT_BYTES)]
    fn list_daemons(&self, list: ListDaemons, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        ForwardedCall::ask(turn, path_as::<Daemons, DaemonsQuery>(()), &list)
    }

    #[tool(spec, json, input_bytes = INPUT_BYTES)]
    fn start_daemon(&self, input: StartDaemonInput, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let spec: DaemonSpec = input.into();
        ForwardedCall::ask(turn, self.control, &StartDaemon(spec))
    }

    #[tool(spec, json, input_bytes = INPUT_BYTES)]
    fn stop_daemon(&self, input: StopDaemonInput, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let request = StopDaemon { kind: input.kind, key: input.key, mode: input.mode.unwrap_or_default() };
        ForwardedCall::ask(turn, self.control, &request)
    }

    #[tool(spec, json, input_bytes = INPUT_BYTES)]
    fn restart_daemon(&self, input: RestartDaemonInput, turn: &mut Turn<'_, Self>) -> Result<Reply<Called>, Fault> {
        let request = RestartDaemon { kind: input.kind, key: input.key, mode: input.mode.unwrap_or_default() };
        ForwardedCall::ask(turn, self.control, &request)
    }
}

/// Bootstraps [`DaemonsTools`] using the [`ProtocolRef<DaemonsControl>`] provided by [`Daemons`].
impl<H: Host> Bootstrap<H> for DaemonsTools {
    const SECTION: &'static str = "daemons_tools";
    type Settings = ();
    type Needs = (ProtocolRef<DaemonsControl>,);
    type Provides = ();

    async fn bootstrap(
        (): Self::Settings,
        (control,): Self::Needs,
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<Self::Provides, Unbuilt> {
        cx.begin(&(), DaemonsToolsConfig { control })?;

        Ok(())
    }
}
