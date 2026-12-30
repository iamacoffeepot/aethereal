//! An MCP server on this machine with three tools, `list_mounts`, `read_file`, and `write_file`, for a client or a
//! measure to reach (ADR-0037, ADR-0039). It serves MCP through a stack of its own on the loopback (ADR-0035), every request on it the
//! owner's. It runs no cycle: its sockets wake it as they are ready, and it sleeps between requests (ADR-0033).
//!
//! Run with `cargo run --release -p aethereal-chassis-headless --example mcp_server -- --set mcp_stack.port=8890
//! --files.assets DIR --files.save DIR`.

use aethereal_actor::{Answer, Answered, Fault, Level, Receives, Turn};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::native::{Launched, NativeLayers};
use aethereal_data::Bound;
use aethereal_files::{Files, ListMountsTool, ReadTool, WriteTool};
use aethereal_http::stack::{Binding, Listened, Serving, StackSettings};
use aethereal_mcp::{MarkOwner, Mcp, McpRoutes};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Host, Unbuilt};
use aethereal_tcp::{Interface, Listening, Tcp};
use aethereal_tools::Toolbox;
use std::process::ExitCode;

/// The stack's layers: every request is the owner's, and goes to `Mcp` on `POST /mcp`.
type McpLayers = (MarkOwner, McpRoutes);

/// The server's stack (ADR-0035): on the loopback, whatever its section, `mcp_stack`, names, so only this machine's
/// programs reach it, and every request on it is the owner's. A port it cannot listen on stops the server as it boots.
#[derive(Bound)]
#[kind(name = "aether.mcp_server.mcp_stack")]
struct McpStack {
    serving: Serving<Self, McpLayers>,
}

impl<H: Host> Bootstrap<H> for McpStack {
    const SECTION: &'static str = "mcp_stack";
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

aethereal_http::stack!(McpStack, McpLayers, [], depends(Mcp));

/// With no port, the server has nothing to serve: it quits, and as its listen rides the boot, it does not start
/// (ADR-0020).
impl Receives<Answer<Listening, Binding>> for McpStack {
    fn handle(&mut self, listening: (Answered<Listening>, Binding), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let listened = self.serving.listened(listening, turn)?;
        if let Listened::Refused(_) | Listened::Unanswered(_) = listened {
            turn.log(Level::Error, format_args!("no port to serve on, so the server stops: {listened:?}"));
            turn.quit();
        }

        Ok(())
    }
}

#[allow(clippy::print_stderr)] // How the server ended is written for whoever started it.
fn main() -> ExitCode {
    let stack = StackSettings { port: 8890, interface: Interface::Loopback, ..StackSettings::default() };
    let read_limit = u32::try_from(stack.most_read_bytes()).unwrap_or(u32::MAX);
    let engine = EngineSettings { read_limit, mail_bytes: 1 << 24, ..EngineSettings::default() };
    let launched = Headless::program()
        .with_engine(engine)
        .root::<Tcp>()
        .root::<Mcp>()
        .root::<Files>()
        .root::<Toolbox<(ListMountsTool, ReadTool, WriteTool), Mcp>>()
        .root_with::<McpStack>(stack)
        .launch("aethereal_mcp");
    match launched {
        Ok(Launched::Ran(exit)) => {
            eprintln!("exit={exit:?}");
            exit.status()
        }
        Ok(Launched::Printed) => ExitCode::SUCCESS,
        Err(failed) => panic!("the server runs: {failed:?}"),
    }
}
