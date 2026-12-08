//! The port the sessions' tools are served on (ADR-0035, ADR-0070): one stack on the loopback, on a port `Tcp` picks,
//! shared by every session an agent drives, so any number of sessions take one port. [`AcpSessions`] lets each request
//! in as the scope of the session whose bearer it bears, and `Mcp` answers it from that scope's tools alone.

use crate::AcpSessions;
use crate::mail::McpListening;
use aethereal_actor::{Answer, Answered, Fault, Level, Receives, Turn, path};
use aethereal_data::{Bound, text};
use aethereal_http::stack::{Binding, Listened, Serving, StackSettings};
use aethereal_mcp::{Mcp, McpRoutes};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tcp::{Interface, Listening};
use aethereal_tools::Caller;

/// The stack's layers: [`AcpSessions`] lets in a request from no page or this machine's that bears one of its
/// sessions' bearers, as that session's scope, and [`McpRoutes`] hands each `POST /mcp` to `Mcp`.
type AcpLayers = (AcpSessions, McpRoutes);

/// The stack the sessions' tools are served on (ADR-0035, ADR-0070): on the loopback, whatever its section names, on
/// the port its section names, `0` for any `Tcp` picks. It tells [`AcpSessions`] where it listens, which tells each
/// session's agent.
#[derive(Bound)]
#[kind(name = "bloomery.acp.stack")]
pub struct AcpStack {
    serving: Serving<Self, AcpLayers>,
}

aethereal_http::stack!(AcpStack, AcpLayers, [Caller], depends(AcpSessions, Mcp));

/// Its section, `acp_stack`, is bound on the loopback whatever it names: only this machine's agents reach it.
impl<H: Host> Bootstrap<H> for AcpStack {
    const SECTION: &'static str = "acp_stack";
    type Settings = StackSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(settings: StackSettings, (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        let settings = StackSettings { interface: Interface::Loopback, ..settings };
        settings.fit(cx)?;

        cx.begin(&(), settings)?;

        Ok(())
    }
}

impl Receives<Answer<Listening, Binding>> for AcpStack {
    /// Tells the root where it listens, or that it serves nothing, which the root tells each session as it registers.
    fn handle(&mut self, listening: (Answered<Listening>, Binding), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let listened = self.serving.listened(listening, turn)?;
        let told = match listened {
            Listened::Bound { port } => McpListening::Bound { port },
            refused @ (Listened::Refused(_) | Listened::Unanswered(_)) => {
                turn.log(Level::Error, format_args!("the sessions' MCP stack serves nothing: {refused:?}"));
                McpListening::Refused { detail: text!("the sessions' MCP stack did not listen: {refused:?}") }
            }
        };
        turn.to(path::<AcpSessions>(())).send(&told)?;

        Ok(())
    }
}

/// The stack's defaults: any free port, on the loopback.
#[must_use]
pub fn defaults() -> StackSettings {
    StackSettings { port: 0, interface: Interface::Loopback, ..StackSettings::default() }
}
