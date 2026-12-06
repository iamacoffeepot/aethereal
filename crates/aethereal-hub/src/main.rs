//! The hub: an MCP server whose tools list the engines linked to it, describe an engine's tools, call one, mint a token
//! for an engine started by hand, spawn an engine from its store, place guest modules from its store in the `Code` of
//! an engine it spawned, and terminate one (ADR-0037, ADR-0038, ADR-0040, ADR-0054),
//! and check binaries into its store, list them, and pin them (ADR-0039). It lists `Processes`, which starts each
//! engine it spawns, and `actor_logs`, which reads what its own actors logged (ADR-0044). It runs the Claude sessions
//! its caller opens, each in a Docker container of its own, and offers them as the `session_*` tools (ADR-0057), puts
//! each trusted engine's chat through to them with `ChatToSessions`, and tells them where its repository stands with
//! `GitToSessions`, so a start the repository cannot serve is refused. Its own tool `describe_hub` answers the
//! commit it was built from and the link revision it speaks (ADR-0038). It runs no cycle: its sockets wake it as they
//! are ready (ADR-0033).
//!
//! Each section's flags are named within it, `--engines.most-calls` and `--docker.window`, so no two roots' collide
//! (ADR-0028). The hub gives the ones it is run with bare names of its own: `--link-port` and `--link-most-bytes` for
//! the engines' link, `--root` for the store's directory, `--save` and `--cache` for the files', and
//! `--most-unsent-bytes` for TCP's. Any field is also set by its section and name, `--set engines.most_engines=8`, and
//! by the environment, `AETHEREAL_HUB_LINK_PORT=8892` or `AETHEREAL_HUB_DOCKER_WINDOW=…`. The sessions are set in the
//! section `sessions`, such as `--set sessions.credential=/srv/claude.env`, and Docker's socket in `docker`. The
//! sessions keep their records and transcripts, and `Tickets` its tickets, through `Files`, in the directory `--save`
//! names, and each session's home is a volume Docker keeps. The shared build cache `BuildCache` serves to `sccache`
//! is kept through `Files` too, in the directory `--cache` names, its limits set in the section `sccache`.
//!
//! MCP is served by two stacks of the hub's own (ADR-0035), each its own section, which suggests no flags. The owner's,
//! `LocalStack`, is on the loopback, `local_stack.port`, 8890 unless set otherwise, and every request on it is the
//! owner's. The sessions', `ContainerStack`, is on `container_stack.port`, 8893, bound on `container_stack.interface`,
//! Docker's default bridge gateway unless set otherwise, where the sessions' containers reach it at
//! `sessions.hub_url`; `Sessions` checks the bearer each request there bears, one it minted for a session's container
//! (ADR-0057). Neither `Mcp` nor `Sessions` names the other: the stacks name both.
//!
//! The sessions' port also serves the hub's one repository over git's smart HTTP, under `/git`, through `Git`, which
//! runs `git http-backend` for each request: a session fetches all of it, and pushes only branches under its own
//! name, `sessions/<n>/`, which the hook `Git` names refuses it otherwise. Each session's container clones it, or
//! fetches it, at `sessions.git_url` as it starts. The repository is `git.repository`, made bare
//! as the hub starts when nothing is there, and its hooks `git.hooks`; a repository that cannot be made, or a hook not
//! in place, is logged, and every git request answered `503`, the rest of the hub served without it. The owner moves
//! `main` over ssh: the owner's port has no git route. While the repository is being made, or once it cannot be, a
//! session's start is refused before its container is made, saying so.
//!
//! Build with `cargo build --release -p aethereal-hub`, and run with `aethereal-hub --link-port 8892 --root store`. The
//! store is kept in the directory `--root` names. Then check an engine's binary in, such as the `link_engine` example's,
//! and spawn it with `spawn_engine`, or start one by hand with the arguments `mint_token` answers.
//!
//! It is deployed as the systemd user service `deploy/aethereal-hub.service`, installed unchanged, whose comments say
//! how; a test reads its command line as the hub does, so a change that moves a flag or key updates it.

mod cache;
mod describe;
mod git_to_sessions;
mod stacks;
#[cfg(test)]
mod tests;
mod tickets;

use aethereal_chassis_headless::native::{Launched, NativeLayers};
use aethereal_chassis_headless::{FileRoots, Headless};
use aethereal_files::Files;
use aethereal_git::Git;
use aethereal_http::{Http, HttpSettings};
use aethereal_link::{ChatToSessions, EngineTools, Engines, EnginesSettings};
use aethereal_mcp::Mcp;
use aethereal_process::Processes;
use aethereal_sessions::{Docker, Sessions, SessionsTools};
use aethereal_store::{Store, StoreSettings, StoreTools};
use aethereal_substrate::{EngineSettings, Host, Program};
use aethereal_tcp::{Tcp, TcpSettings};
use aethereal_tools::{LogsTool, Toolbox};
use cache::BuildCache;
use describe::DescribeHubTool;
use git_to_sessions::GitToSessions;
use stacks::{ContainerStack, LocalStack};
use std::process::ExitCode;
use tickets::{Tickets, TicketsToHub, TicketsTools};

/// The program's name, which prefixes its environment's variables.
const NAME: &str = "aethereal_hub";

/// The hub's tools, offered through `Mcp`.
type HubTools = Toolbox<(EngineTools, StoreTools, LogsTool, SessionsTools, TicketsTools, DescribeHubTool), Mcp>;

/// The hub's roots, the last listed first.
type Roots = (
    ContainerStack,
    (
        LocalStack,
        (
            HubTools,
            (
                TicketsToHub,
                (
                    GitToSessions,
                    (
                        ChatToSessions,
                        (
                            Sessions,
                            (
                                Docker,
                                (
                                    Tickets,
                                    (
                                        BuildCache,
                                        (Files, (Git, (Processes, (Store, (Engines, (Mcp, (Http, (Tcp, ())))))))),
                                    ),
                                ),
                            ),
                        ),
                    ),
                ),
            ),
        ),
    ),
);

/// The hub: its roots, the engine's settings they need, and the flags it is run with given bare names of its own.
fn hub() -> Program<Headless, Roots> {
    let http = HttpSettings::default();
    let engines = EnginesSettings::default();
    let (local, container) = (stacks::local(), stacks::container());
    let heads = http.most_read_bytes().max(local.most_read_bytes()).max(container.most_read_bytes());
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
        .root::<Git>()
        .root::<Files>()
        .root::<BuildCache>()
        .root::<Tickets>()
        .root::<Docker>()
        .root::<Sessions>()
        .root::<ChatToSessions>()
        .root::<GitToSessions>()
        .root::<TicketsToHub>()
        .root::<HubTools>()
        .root_with::<LocalStack>(local)
        .root_with::<ContainerStack>(container)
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
