//! Management tools for [`Daemons`] (`list_daemons`, `start_daemon`, `stop_daemon`, `restart_daemon`), listed in a
//! program's [`Toolbox`](aethereal_tools::Toolbox) (ADR-0037, ADR-0053, ADR-0075).

use crate::{
    DaemonList, DaemonRestarted, DaemonSpec, DaemonStarted, DaemonStopped, Daemons, DaemonsControl, DaemonsQuery,
    ListDaemons, RestartDaemon, RestartDaemonInput, RestartResult, StartDaemon, StartDaemonInput, StartResult,
    StopDaemon, StopDaemonInput, StopResult,
};
use aethereal_actor::{ActorRef, Answered, Anywhere, Fault, ProtocolRef, Reply, Turn, actor, path_as};
use aethereal_data::{Bound, text};
use aethereal_tools::{Called, ForwardedCall, Tool, ToolSheet, Tooling, tools};
use alloc::vec::Vec;

/// Maximum input payload bytes accepted by a daemon management tool call.
const INPUT_BYTES: usize = 64 * 1024;

/// Configuration for [`DaemonsTools`]: the capability-gated [`ProtocolRef<DaemonsControl>`] provided by
/// `Daemons::bootstrap`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Bound)]
#[kind(name = "aether.daemons.tools_config")]
pub struct DaemonsToolsConfig {
    pub control: ProtocolRef<DaemonsControl>,
}

/// Companion [`Toolbox`](aethereal_tools::Toolbox) worker offering `list_daemons`, `start_daemon`, `stop_daemon`, and
/// `restart_daemon` using the [`ProtocolRef<DaemonsControl>`] provided by [`Daemons`].
///
/// Listing `DaemonsTools` in a `Toolbox` without listing `Daemons` earlier fails to compile:
///
/// ```compile_fail,E0277
/// use aethereal_daemons::DaemonsTools;
/// use aethereal_substrate::{Bootstraps, Host};
/// use aethereal_tools::{Toolbox, Tools};
///
/// fn assert_bootstraps<H: Host, B: Bootstraps<H, I>, I: 'static>() {}
///
/// fn missing_daemons<H: Host>() {
///     assert_bootstraps::<H, (Toolbox<(DaemonsTools,), Tools>, (Tools, ())), _>();
/// }
/// ```
#[derive(Bound)]
#[kind(name = "aether.daemons.tools")]
pub struct DaemonsTools {
    control: ProtocolRef<DaemonsControl>,
}

#[tools(flagged, async)]
#[actor(parent = Anywhere, depends(Daemons as DaemonsQuery))]
impl DaemonsTools {
    fn begin(config: DaemonsToolsConfig) -> Result<Self, Fault> {
        Ok(Self { control: config.control })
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

impl Tool for DaemonsTools {
    type Needs = (ProtocolRef<DaemonsControl>,);

    fn config((control,): Self::Needs) -> DaemonsToolsConfig {
        DaemonsToolsConfig { control }
    }

    fn sheets() -> Vec<ToolSheet> {
        Self::tool_sheets()
    }

    fn worker(me: ActorRef<Self>) -> ProtocolRef<Tooling> {
        me.protocol()
    }
}
