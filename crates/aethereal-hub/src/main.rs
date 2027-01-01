//! The hub: an MCP server whose tools list the engines linked to it, describe an engine's tools, call one, mint a token
//! for an engine started by hand, spawn an engine from its store, place guest modules from its store in the `Code` of
//! an engine it spawned, and terminate one (ADR-0037, ADR-0038, ADR-0040, ADR-0054),
//! and check binaries into its store, list them, and pin them (ADR-0039). It lists `Processes`, which starts each
//! engine it spawns, and `actor_logs`, which reads what its own actors logged (ADR-0044). Its own tool `describe_hub`
//! answers the commit it was built from and the link revision it speaks (ADR-0038). It runs no cycle: its sockets wake
//! it as they are ready (ADR-0033).
//!
//! Each section's flags are named within it, `--engines.most-calls` and `--http.window`, so no two roots' collide
//! (ADR-0028). The hub gives the ones it is run with bare names of its own: `--link-port` and `--link-most-bytes` for
//! the engines' link, `--root` for the store's directory, `--save` and `--cache` for the files', and
//! `--most-unsent-bytes` for TCP's. Any field is also set by its section and name, `--set engines.most_engines=8`, and
//! by the environment, `AETHEREAL_HUB_LINK_PORT=8892` or `AETHEREAL_HUB_HTTP_WINDOW=…`.
//!
//! MCP is served by one stack of the hub's own (ADR-0035), `LocalStack`, a section that suggests no flags: on the
//! loopback, `local_stack.port`, 8890 unless set otherwise, and every request on it is the owner's.
//!
//! Build with `cargo build --release -p aethereal-hub`, and run with `aethereal-hub --link-port 8892 --root store`. The
//! store is kept in the directory `--root` names. Then check an engine's binary in, such as the `link_engine` example's,
//! and spawn it with `spawn_engine`, or start one by hand with the arguments `mint_token` answers.
//!
//! It is deployed as the systemd user service `deploy/aethereal-hub.service`, installed unchanged, whose comments say
//! how; a test reads its command line as the hub does, so a change that moves a flag or key updates it.

mod describe;
mod stacks;
#[cfg(test)]
mod tests;

use aethereal_chassis_headless::native::{Launched, NativeLayers};
use aethereal_chassis_headless::{FileRoots, Headless};
use aethereal_files::Files;
use aethereal_http::{Http, HttpSettings};
use aethereal_link::{EngineTools, Engines, EnginesSettings};
use aethereal_mcp::Mcp;
use aethereal_process::Processes;
use aethereal_store::{Store, StoreSettings, StoreTools};
use aethereal_substrate::{EngineSettings, Host, Program};
use aethereal_tcp::{Tcp, TcpSettings};
use aethereal_tools::{LogsTool, Toolbox};
use describe::DescribeHubTool;
use stacks::LocalStack;
use std::process::ExitCode;

/// The program's name, which prefixes its environment's variables.
const NAME: &str = "aethereal_hub";

/// The hub's tools, offered through `Mcp`.
type HubTools = Toolbox<(EngineTools, StoreTools, LogsTool, DescribeHubTool), Mcp>;

/// The hub's roots, the last listed first.
type Roots = (LocalStack, (HubTools, (Files, (Processes, (Store, (Engines, (Mcp, (Http, (Tcp, ())))))))));

/// The hub: its roots, the engine's settings they need, and the flags it is run with given bare names of its own.
fn hub() -> Program<Headless, Roots> {
    let http = HttpSettings::default();
    let engines = EnginesSettings::default();
    let local = stacks::local();
    let heads = http.most_read_bytes().max(local.most_read_bytes());
    let read_limit = u32::try_from(heads).unwrap_or(u32::MAX).max(engines.most_bytes);
    let engine = EngineSettings { read_limit, mail_bytes: 1 << 24, blob_bytes: 256 << 20, ..EngineSettings::default() };

    Headless::program()
        .with_engine(engine)
        .root::<Tcp>()
        .root_with::<Http>(http)
        .root::<Mcp>()
        .root_with::<Engines>(engines)
        .root::<Store>()
        .root::<Processes>()
        .root::<Files>()
        .root::<HubTools>()
        .root_with::<LocalStack>(local)
        .flags(|flags| {
            flags
                .rename(EnginesSettings::PORT, "link-port")
                .rename(EnginesSettings::MOST_BYTES, "link-most-bytes")
                .rename(StoreSettings::ROOT, "root")
                .rename(FileRoots::SAVE, "save")
                .rename(FileRoots::CACHE, "cache")
                .rename(TcpSettings::MOST_UNSENT_BYTES, "most-unsent-bytes")
        })
}

/// Runs the hub, and exits as it ended: failing when a root's failure stopped it, so its service restarts it.
#[allow(clippy::print_stderr)] // How the hub ended is written for its service's journal.
fn main() -> ExitCode {
    match hub().launch(NAME) {
        Ok(Launched::Ran(exit)) => {
            eprintln!("exit={exit:?}");
            exit.status()
        }
        Ok(Launched::Printed) => ExitCode::SUCCESS,
        Err(failed) => panic!("the hub runs: {failed:?}"),
    }
}
