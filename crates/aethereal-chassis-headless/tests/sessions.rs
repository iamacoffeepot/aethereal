//! The sessions capability on the native host (ADR-0057): a Docker daemon faked by a Unix socket whose containers run
//! a Claude the test speaks for, the sessions' files kept through `Files` in the test's directory, and, run by hand,
//! the build host's own daemon and Claude Code.
#![cfg(unix)]
#![allow(clippy::disallowed_methods, reason = "a test lays out and reads back its files, outside the engine")]

use aethereal_actor::{
    ActorRef, Answered, Entry as Logged, Fault, Held, Later, Level, Reply, Sleep, Slept, Turn, actor, path,
};
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_chassis_headless::{DirectoriesConfig, DirectoriesMount, FileRoots, Headless};
use aethereal_data::{Bound, Budget, FilePath, Plain, Schema, SchemaNodes, Str, from_bytes, text, to_bytes};
use aethereal_files::{
    Assets, Cache, Code, EntriesListed, FileRead, FileRemoved, FileStat, FileWritten, Files, FilesConfig, FilesListed,
    ListEntries, ListFiles, MountCapabilities, MountCommitStaged, MountDiscardStaged, MountOpenStaged,
    MountWriteStaged, RangeRead, ReadFile, ReadRange, RegisterMount, RemoveFile, Save, StatFile, WriteFile, Writes,
};
use aethereal_git::{Git, GitSettings, Readiness};
use aethereal_http::stack::{LayerForm, StackSettings};
use aethereal_http::{Http, HttpSettings, Method, Route, Router, Routes, Unroutable};
use aethereal_link::{
    ChatTo, ChatToSessions, Down, Engine, Engines, EnginesSettings, HearTrusted, ListEngines, MintFor, Minted,
    REVISION, TrustedEngine, Up,
};
use aethereal_mcp::Mcp;
use aethereal_sessions::{
    Archive, Archived, AwakeSession, BOOTSTRAP_FAILED, Bearer, Chat, Chatted, Connection as Housed, Conversation,
    Docker, DockerSettings, Effort, Ended, Entry, Hibernate, Hibernated, Index, Interrupt, Interrupted, Joined,
    ListSessions, MOST_READ, NewSession, Note, Numbered, Opened, ReadTranscript, Record, Refusal, Repository, Said,
    Say, SessionRow, Sessions, SessionsListed, SessionsSettings, SessionsShown, SessionsTools, ShowAsk, ShowDeclined,
    ShowEvents, ShowSessions, Speaker, Standing, State, Transcribed, Transcript, Unbootstrapped, Unfound, Wake,
};
use aethereal_store::{Store, StoreSettings};
use aethereal_substrate::harness::{Budget as HarnessBudget, Harness, Unheard};
use aethereal_substrate::{Boot, Bootstrap, Bootstrapping, EngineSettings, Halted, Host, Lifecycle, Unbuilt};
use aethereal_tcp::{Interface, Tcp};
use aethereal_tools::{Call, Called, Caller as By, Offer, Offered, Output, ToolInput, ToolSheet, Toolbox, Tooling};
use core::fmt::Write as _;
use core::mem;
use core::time::Duration;
use std::collections::BTreeMap;
use std::io::{ErrorKind, Read as _, Write as _};
use std::net::TcpStream;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path as FsPath, PathBuf};
use std::process::Command;
use std::{env, fs, process, thread};

mod git_client;
mod stacks;

use aethereal_process::Processes;
use git_client::{git, has_git, image, searched};
use stacks::{bound, stack};

// The sessions' port's stack, as the hub's: `Sessions` lets in each request by the bearer it bears, and it goes to `Mcp`
// on `POST /mcp`, or to `Git` on git's routes.
stack!(
    ContainerStack,
    "test.sessions.container_stack",
    "container_stack",
    (Sessions, ContainerRoutes),
    [By],
    depends(Sessions, Mcp, Git)
);

/// The routes of the sessions' port, as the hub's: `POST /mcp` to `Mcp`, and git's smart HTTP to `Git`.
struct ContainerRoutes;

impl LayerForm for ContainerRoutes {
    type Form = Router<Self>;
}

impl Routes for ContainerRoutes {
    type Attached = By;
    type Handlers = (Route<Mcp, ()>, Route<Git, ()>);

    fn routes(router: Router<Self>) -> Result<Router<Self>, Unroutable> {
        router
            .route(Method::Post, "/mcp", |()| path::<Mcp>(()))?
            .route(Method::Get, "/git/info/refs", |()| path::<Git>(()))?
            .route(Method::Post, "/git/git-upload-pack", |()| path::<Git>(()))?
            .route(Method::Post, "/git/git-receive-pack", |()| path::<Git>(()))
    }
}

/// The session id Claude names its conversation by in these tests.
const CONVERSATION: &str = "0f4c2a9e-5b1d-4e3f-8a7b-6c5d4e3f2a1b";

/// What the test tells its caller to ask of the sessions.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.sessions.order")]
enum Order {
    New(NewSession),
    Say(Say),
    Read(ReadTranscript),
    List(ListSessions),
    Interrupt(Interrupt),
    Hibernate(Hibernate),
    Wake(Wake),
    Archive(Archive),
    /// Tells the sessions where the hub's repository stands, as the hub's own root that hears it from `Git` does.
    Repository(Repository),
}

/// What the caller is begun from: nothing.
#[derive(Plain)]
#[kind(name = "aether.test.sessions.unset")]
struct Unset;

/// What the caller keeps for an ask: nothing, as each answer kind says which it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.sessions.asked")]
struct Asked;

/// A root that asks the sessions what the test orders, and keeps every answer, in order: as the hub's tools do. A new
/// session and a wake are each answered `Opened`.
#[derive(Bound)]
#[kind(name = "aether.test.sessions.caller")]
struct Caller {
    opened: Vec<Opened>,
    said: Vec<Said>,
    read: Vec<Transcribed>,
    listed: Vec<SessionsListed>,
    interrupted: Vec<Interrupted>,
    hibernated: Vec<Hibernated>,
    archived: Vec<Archived>,
}

#[actor(depends(Sessions))]
impl Caller {
    fn begin(_: Unset) -> Result<Self, Fault> {
        Ok(Self {
            opened: Vec::new(),
            said: Vec::new(),
            read: Vec::new(),
            listed: Vec::new(),
            interrupted: Vec::new(),
            hibernated: Vec::new(),
            archived: Vec::new(),
        })
    }

    #[tell]
    fn order(&mut self, order: Order, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let sessions = path::<Sessions>(());
        match order {
            Order::New(new) => turn.to(sessions).ask(&new, &Asked)?,
            Order::Say(say) => turn.to(sessions).ask(&say, &Asked)?,
            Order::Read(read) => turn.to(sessions).ask(&read, &Asked)?,
            Order::List(list) => turn.to(sessions).ask(&list, &Asked)?,
            Order::Interrupt(interrupt) => turn.to(sessions).ask(&interrupt, &Asked)?,
            Order::Hibernate(hibernate) => turn.to(sessions).ask(&hibernate, &Asked)?,
            Order::Wake(wake) => turn.to(sessions).ask(&wake, &Asked)?,
            Order::Archive(archive) => turn.to(sessions).ask(&archive, &Asked)?,
            Order::Repository(repository) => turn.to(sessions).send(&repository)?,
        };

        Ok(())
    }

    #[answer]
    fn opened(&mut self, (answered, Asked): (Answered<Opened>, Asked)) -> Result<(), Fault> {
        let Answered::Yes(answer) = answered else {
            panic!("the sessions answer: {answered:?}");
        };
        self.opened.push(answer);

        Ok(())
    }

    #[answer]
    fn said(&mut self, (answered, Asked): (Answered<Said>, Asked)) -> Result<(), Fault> {
        let Answered::Yes(answer) = answered else {
            panic!("the sessions answer: {answered:?}");
        };
        self.said.push(answer);

        Ok(())
    }

    #[answer]
    fn transcribed(&mut self, (answered, Asked): (Answered<Transcribed>, Asked)) -> Result<(), Fault> {
        let Answered::Yes(answer) = answered else {
            panic!("the sessions answer: {answered:?}");
        };
        self.read.push(answer);

        Ok(())
    }

    #[answer]
    fn sessions_listed(&mut self, (answered, Asked): (Answered<SessionsListed>, Asked)) -> Result<(), Fault> {
        let Answered::Yes(answer) = answered else {
            panic!("the sessions answer: {answered:?}");
        };
        self.listed.push(answer);

        Ok(())
    }

    #[answer]
    fn interrupted(&mut self, (answered, Asked): (Answered<Interrupted>, Asked)) -> Result<(), Fault> {
        let Answered::Yes(answer) = answered else {
            panic!("the sessions answer: {answered:?}");
        };
        self.interrupted.push(answer);

        Ok(())
    }

    #[answer]
    fn hibernated(&mut self, (answered, Asked): (Answered<Hibernated>, Asked)) -> Result<(), Fault> {
        let Answered::Yes(answer) = answered else {
            panic!("the sessions answer: {answered:?}");
        };
        self.hibernated.push(answer);

        Ok(())
    }

    #[answer]
    fn archived(&mut self, (answered, Asked): (Answered<Archived>, Asked)) -> Result<(), Fault> {
        let Answered::Yes(answer) = answered else {
            panic!("the sessions answer: {answered:?}");
        };
        self.archived.push(answer);

        Ok(())
    }
}

impl Bootstrap<Headless> for Caller {
    const SECTION: &'static str = "caller";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Headless, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), Unset)?;

        Ok(())
    }
}

/// A container the fake daemon made.
struct Container {
    name: String,
    /// The body of the create that made it.
    body: String,
    /// Whether it was ever started: one made and never started is `created`, as Docker lists and inspects it.
    started: bool,
    running: bool,
    /// The code its process exited with, once it has: 0 until then.
    code: i64,
    /// Everything its process wrote, in Docker's frames.
    output: Vec<u8>,
    /// Everything written to its stdin.
    stdin: Vec<u8>,
}

/// What a connection to the fake daemon is.
enum Role {
    /// It asks a request, not yet whole.
    Asking,
    /// An attach: what comes on it is the container's stdin.
    Attach(String),
    /// A container's logs, followed: how many bytes of its output were written on it.
    Logs { id: String, sent: usize },
    /// The events: how many were written on it.
    Events { sent: usize },
    /// A request the daemon holds, and never answers.
    Held,
    /// Answered, or hung up.
    Done,
}

/// Which of the hub's requests about a Claude Code container the fake daemon takes and never answers, as a daemon a
/// killed hub left mid-request. A bootstrap container's are each answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hold {
    /// None: it answers each.
    Nothing,
    /// Each create: no container is made.
    Create,
    /// Each start: a container made is never started.
    Start,
}

/// Which of the hub's requests the fake daemon refuses with a daemon's error, a bootstrap container's among them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refuse {
    /// None: it does each.
    Nothing,
    /// Each create: no container is made.
    Create,
    /// Each start: a container made is never started.
    Start,
}

/// What a bootstrap container the fake daemon starts does, as the session image's start script would.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bootstraps {
    /// It exits 0 as it starts, having said nothing, as the script does once the tree is ready.
    Readying,
    /// It runs until the test writes what it says and ends it.
    Running,
}

/// How the fake daemon answers a list of the containers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lists {
    /// With every container it holds.
    Containers,
    /// With a daemon's error: it could not list them.
    Failing,
}

/// One connection to the fake daemon.
struct Connection {
    peer: UnixStream,
    read: Vec<u8>,
    role: Role,
}

/// A Docker daemon faked on a Unix socket in a directory named for the test, removed when dropped, whose containers'
/// output the test writes as Claude would.
struct Daemon {
    dir: Scratch,
    listener: UnixListener,
    connections: Vec<Connection>,
    containers: BTreeMap<String, Container>,
    /// The ids of the containers made, in the order made.
    made: Vec<String>,
    /// The names of the containers made, in the order made.
    names: Vec<String>,
    /// The body of the create that made each container, by its id, kept once it is removed.
    bodies: BTreeMap<String, String>,
    /// The bodies of the volumes made, by name.
    volumes: BTreeMap<String, String>,
    /// Every event, a JSON line each.
    events: Vec<String>,
    /// Which requests it takes and never answers.
    hold: Hold,
    /// Which requests it refuses.
    refuses: Refuse,
    /// How it answers a list of the containers.
    lists: Lists,
    /// What each bootstrap container it starts does.
    bootstraps: Bootstraps,
}

impl Daemon {
    fn new(test: &str) -> Self {
        let dir = Scratch::new(test);
        let Ok(listener) = UnixListener::bind(dir.path("docker.sock")) else {
            panic!("the test binds its socket");
        };
        assert!(listener.set_nonblocking(true).is_ok(), "the listener's accepts return at once");
        assert!(fs::write(dir.path("claude.env"), "# the test's\nCLAUDE_CODE_OAUTH_TOKEN=not-a-token\n").is_ok());

        Self {
            dir,
            listener,
            connections: Vec::new(),
            containers: BTreeMap::new(),
            made: Vec::new(),
            names: Vec::new(),
            bodies: BTreeMap::new(),
            volumes: BTreeMap::new(),
            events: Vec::new(),
            hold: Hold::Nothing,
            refuses: Refuse::Nothing,
            lists: Lists::Containers,
            bootstraps: Bootstraps::Readying,
        }
    }

    fn docker(&self) -> DockerSettings {
        DockerSettings { socket: self.dir.named("docker.sock"), ..DockerSettings::default() }
    }

    /// The sessions' settings: kept in the test's directory, each container's limit and idle time as `most_running`
    /// and `idle_secs` say.
    fn sessions(&self, most_running: u32, idle_secs: u32) -> SessionsSettings {
        SessionsSettings {
            credential: Str::from_owned(self.dir.named("claude.env")),
            label: text!("test"),
            labels: vec![text!("aethereal.test=1")],
            most_running,
            idle_secs,
            ..SessionsSettings::default()
        }
    }

    /// The store's settings: kept in the test's directory, where each session's drop box is made.
    fn store(&self) -> StoreSettings {
        StoreSettings { root: self.dir.named("store"), ..StoreSettings::default() }
    }

    /// The repository's settings: made in the test's directory, with the crate's own hooks.
    fn git(&self) -> GitSettings {
        GitSettings { repository: Str::from_owned(self.dir.named("repository.git")), ..GitSettings::default() }
    }

    /// `Files`' settings: each mount a directory in the test's.
    fn files(&self) -> FileRoots {
        let directory = |name: &str| self.dir.named(name);

        FileRoots {
            assets: directory("assets"),
            save: directory("save"),
            code: directory("code"),
            cache: directory("cache"),
            readers: 2,
        }
    }

    /// Where the file at `path` in `Files`' `Save` is on the disk.
    fn saved(&self, path: &str) -> PathBuf {
        self.dir.path("save").join(path)
    }

    /// Accepts what dials, reads what came, answers each request whole, and writes each stream what it has to.
    fn pump(&mut self) {
        while let Ok((peer, _)) = self.listener.accept() {
            assert!(peer.set_nonblocking(true).is_ok(), "the peer's calls return at once");
            self.connections.push(Connection { peer, read: Vec::new(), role: Role::Asking });
        }
        let mut connections = mem::take(&mut self.connections);
        for connection in &mut connections {
            self.serve(connection);
        }
        connections.retain(|connection| !matches!(connection.role, Role::Done));
        self.connections = connections;
    }

    /// Serves one connection.
    fn serve(&mut self, connection: &mut Connection) {
        let mut chunk = [0; 4096];
        match connection.peer.read(&mut chunk) {
            Ok(0) => connection.role = Role::Done,
            Ok(count) => connection.read.extend_from_slice(&chunk[..count]),
            Err(error) if error.kind() == ErrorKind::WouldBlock => {}
            Err(_) => connection.role = Role::Done,
        }
        match &mut connection.role {
            Role::Asking => {
                if let Some((head, body)) = split(&connection.read) {
                    connection.read.clear();
                    connection.role = self.answer(&mut connection.peer, &head, &body);
                }
            }
            Role::Attach(id) => {
                if let Some(container) = self.containers.get_mut(id) {
                    container.stdin.append(&mut connection.read);
                }
            }
            Role::Logs { id, sent } => {
                let Some(container) = self.containers.get(id) else {
                    write(&mut connection.peer, b"0\r\n\r\n");
                    connection.role = Role::Done;
                    return;
                };
                let more = &container.output[*sent..];
                if !more.is_empty() {
                    write(&mut connection.peer, &chunk_of(more));
                    *sent = container.output.len();
                }
                if !container.running {
                    write(&mut connection.peer, b"0\r\n\r\n");
                    connection.role = Role::Done;
                }
            }
            Role::Events { sent } => {
                for event in &self.events[*sent..] {
                    write(&mut connection.peer, &chunk_of(format!("{event}\n").as_bytes()));
                }
                *sent = self.events.len();
            }
            Role::Held | Role::Done => {}
        }
    }

    /// Answers the request of `head` and `body`, and answers what the connection is then.
    fn answer(&mut self, peer: &mut UnixStream, head: &str, body: &[u8]) -> Role {
        let line = head.lines().next().unwrap_or_default();
        let mut words = line.split(' ');
        let (method, target) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
        let target = target.strip_prefix("/v1.44").unwrap_or(target);
        let (route, query) = target.split_once('?').unwrap_or((target, ""));
        let parts: Vec<&str> = route.trim_start_matches('/').split('/').collect();
        let name = query.strip_prefix("name=").unwrap_or_default();
        let starts_claude = parts.get(1).is_some_and(|id| self.containers.get(*id).is_some_and(Container::is_claude));
        let holds_create = !is_bootstrap(name) && self.hold == Hold::Create;
        let holds_start = starts_claude && self.hold == Hold::Start;
        match (method, parts.as_slice()) {
            ("POST", ["containers", "create"]) if holds_create => return Role::Held,
            ("POST", ["containers", _, "start"]) if holds_start => return Role::Held,
            ("POST", ["containers", "create"]) if self.refuses == Refuse::Create => {
                respond(peer, "500 Internal Server Error", r#"{"message":"the daemon could not make it"}"#);
            }
            ("POST", ["containers", _, "start"]) if self.refuses == Refuse::Start => {
                respond(peer, "500 Internal Server Error", r#"{"message":"the daemon could not start it"}"#);
            }
            ("POST", ["containers", "create"]) => self.create(peer, name, body),
            ("POST", ["volumes", "create"]) => {
                let body = String::from_utf8_lossy(body).into_owned();
                let name = body.split(r#""Name":""#).nth(1).and_then(|rest| rest.split('"').next()).unwrap_or_default();
                self.volumes.entry(name.to_owned()).or_insert_with(|| body.clone());
                respond(peer, "201 Created", &format!(r#"{{"Name":"{name}"}}"#));
            }
            ("POST", ["containers", id, "start"]) => {
                self.start(id);
                write(peer, b"HTTP/1.1 204 No Content\r\n\r\n");
            }
            ("POST", ["containers", id, "attach"]) => {
                write(peer, b"HTTP/1.1 101 UPGRADED\r\nContent-Type: application/vnd.docker.multiplexed-stream\r\nConnection: Upgrade\r\nUpgrade: tcp\r\n\r\n");
                return Role::Attach((*id).to_owned());
            }
            ("GET", ["containers", id, "logs"]) => {
                write(peer, b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n");
                return Role::Logs { id: (*id).to_owned(), sent: 0 };
            }
            ("GET", ["events"]) => {
                write(peer, b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n");
                return Role::Events { sent: self.events.len() };
            }
            ("GET", ["containers", "json"]) if self.lists == Lists::Failing => {
                respond(peer, "500 Internal Server Error", r#"{"message":"the daemon could not list them"}"#);
            }
            ("GET", ["containers", "json"]) => {
                let listed: Vec<String> = self
                    .containers
                    .iter()
                    .map(|(id, container)| {
                        let (name, state, labels) = (&container.name, container.state(), container.labels());
                        format!(r#"{{"Id":"{id}","Names":["/{name}"],"State":"{state}","Labels":{labels}}}"#)
                    })
                    .collect();
                respond(peer, "200 OK", &format!("[{}]", listed.join(",")));
            }
            ("GET", ["containers", id, "json"]) => {
                let inspected =
                    self.containers.get(*id).map(|container| (container.state(), container.code, container.env()));
                match inspected {
                    Some((status, code, env)) => {
                        let state = format!(r#"{{"Status":"{status}","ExitCode":{code},"OOMKilled":false}}"#);
                        respond(peer, "200 OK", &format!(r#"{{"State":{state},"Config":{{"Env":{env}}}}}"#));
                    }
                    None => respond(peer, "404 Not Found", r#"{"message":"No such container"}"#),
                }
            }
            ("POST", ["containers", id, "stop"]) => {
                self.stop(id);
                write(peer, b"HTTP/1.1 204 No Content\r\n\r\n");
            }
            ("DELETE", ["containers", id]) => {
                self.stop(id);
                let removed = self.containers.remove(*id).is_some();
                if removed {
                    write(peer, b"HTTP/1.1 204 No Content\r\n\r\n");
                } else {
                    respond(peer, "404 Not Found", r#"{"message":"No such container"}"#);
                }
            }
            _ => respond(peer, "500 Internal Server Error", r#"{"message":"the fake does not serve this"}"#),
        }

        Role::Done
    }

    /// Makes a container named `name` from the create's `body`, never started, and answers its id.
    fn create(&mut self, peer: &mut UnixStream, name: &str, body: &[u8]) {
        let body = String::from_utf8_lossy(body).into_owned();
        let id = format!("{:064x}", self.made.len() + 1);
        self.made.push(id.clone());
        self.names.push(name.to_owned());
        self.bodies.insert(id.clone(), body.clone());
        let container = Container {
            name: name.to_owned(),
            body,
            started: false,
            running: false,
            code: 0,
            output: Vec::new(),
            stdin: Vec::new(),
        };
        self.containers.insert(id.clone(), container);
        respond(peer, "201 Created", &format!(r#"{{"Id":"{id}","Warnings":[]}}"#));
    }

    /// Starts the container `id`: its process runs, and a bootstrap container's does as `bootstraps` says.
    fn start(&mut self, id: &str) {
        let Some(container) = self.containers.get_mut(id) else {
            return;
        };
        container.started = true;
        container.running = true;
        let readies = !container.is_claude() && self.bootstraps == Bootstraps::Readying;
        self.events.push(event(id, "start", ""));
        if readies {
            self.exit(id, 0);
        }
    }

    /// Stops the container `id`, if it runs: its process dies.
    fn stop(&mut self, id: &str) {
        self.exit(id, 0);
    }

    /// Ends the container `id`'s process with `code`, if it runs.
    fn exit(&mut self, id: &str, code: i64) {
        let Some(container) = self.containers.get_mut(id) else {
            return;
        };
        if container.running {
            container.running = false;
            container.code = code;
            self.events.push(event(id, "die", &code.to_string()));
        }
    }

    /// Writes `line` as the container `id`'s process writes a line to stdout.
    fn emit(&mut self, id: &str, line: &str) {
        self.write_line(id, 1, line);
    }

    /// Writes `line` as the container `id`'s process writes a line to stderr.
    fn warn(&mut self, id: &str, line: &str) {
        self.write_line(id, 2, line);
    }

    /// Writes `line` as the container `id`'s process writes a line to the stream Docker numbers `stream`.
    fn write_line(&mut self, id: &str, stream: u8, line: &str) {
        let Some(container) = self.containers.get_mut(id) else {
            panic!("the container {id} is there to write");
        };
        let payload = format!("{line}\n");
        let size = u32::try_from(payload.len()).unwrap_or(u32::MAX).to_be_bytes();
        container.output.extend([&[stream, 0, 0, 0][..], &size, payload.as_bytes()].concat());
    }

    /// The lines written to the container `id`'s stdin.
    fn stdin(&self, id: &str) -> Vec<String> {
        let written = self.containers.get(id).map(|container| container.stdin.clone()).unwrap_or_default();

        String::from_utf8_lossy(&written).lines().map(String::from).collect()
    }

    /// Whether it holds a request it will never answer.
    fn holds(&self) -> bool {
        self.connections.iter().any(|connection| matches!(connection.role, Role::Held))
    }

    /// Whether the container `id` runs.
    fn running(&self, id: &str) -> bool {
        self.containers.get(id).is_some_and(|container| container.running)
    }

    /// The ids of the Claude Code containers made, or of the bootstrap containers made when `bootstrap`, in the order
    /// made.
    fn made_of(&self, bootstrap: bool) -> Vec<String> {
        let made = self.made.iter().zip(&self.names);

        made.filter(|(_, name)| is_bootstrap(name) == bootstrap).map(|(id, _)| id.clone()).collect()
    }

    /// The id of the `nth` Claude Code container made, from 0.
    fn claude(&self, nth: usize) -> String {
        self.made_of(false).get(nth).cloned().unwrap_or_else(|| panic!("a Claude Code container {nth} was made"))
    }

    /// How many Claude Code containers were made.
    fn claudes(&self) -> usize {
        self.made_of(false).len()
    }

    /// The id of the `nth` bootstrap container made, from 0.
    fn bootstrap(&self, nth: usize) -> String {
        self.made_of(true).get(nth).cloned().unwrap_or_else(|| panic!("a bootstrap container {nth} was made"))
    }

    /// Whether the `nth` bootstrap container made, from 0, runs: not when none was made.
    fn bootstrap_runs(&self, nth: usize) -> bool {
        self.made_of(true).get(nth).is_some_and(|id| self.running(id))
    }

    /// Whether the `nth` Claude Code container made, from 0, runs: not when none was made.
    fn claude_runs(&self, nth: usize) -> bool {
        self.made_of(false).get(nth).is_some_and(|id| self.running(id))
    }

    /// The create body of the container `id`, removed or not.
    fn body(&self, id: &str) -> String {
        self.bodies.get(id).cloned().unwrap_or_default()
    }

    /// Rewrites the environment of the container `id`, as Docker inspects it, to say it is `session`'s.
    fn claims(&mut self, id: &str, session: u32) {
        let Some(container) = self.containers.get_mut(id) else {
            panic!("the container {id} is there to rewrite");
        };
        let said = container.variable("AETHEREAL_SESSION");
        container.body = container.body.replace(&said, &format!(r#""AETHEREAL_SESSION={session}""#));
    }

    /// Takes the bearer out of the environment of the container `id`, as Docker inspects it, as though it were made
    /// with none.
    fn unbears(&mut self, id: &str) {
        let Some(container) = self.containers.get_mut(id) else {
            panic!("the container {id} is there to rewrite");
        };
        let said = container.variable("AETHEREAL_HUB_BEARER");
        container.body = container.body.replace(&format!(",{said}"), "");
    }
}

impl Container {
    /// Whether it is a Claude Code container, not a bootstrap container, by its name.
    fn is_claude(&self) -> bool {
        !is_bootstrap(&self.name)
    }

    /// Its state, as Docker lists and inspects it.
    const fn state(&self) -> &'static str {
        if self.running {
            "running"
        } else if self.started {
            "exited"
        } else {
            "created"
        }
    }

    /// Its labels, as its create's body wrote them, a JSON object.
    fn labels(&self) -> &str {
        let labels = self.body.split(r#""Labels":"#).nth(1).and_then(|rest| rest.split_inclusive('}').next());

        labels.unwrap_or("{}")
    }

    /// Its environment, as its create's body wrote it, a JSON array of `NAME=value`: `null`, as Docker writes it, when
    /// it was made with none.
    fn env(&self) -> &str {
        let env = self.body.split(r#""Env":"#).nth(1).and_then(|rest| rest.split_inclusive(']').next());

        env.unwrap_or("null")
    }

    /// The variable `name` its environment sets, as its create's body wrote it: `"NAME=value"`, quoted.
    fn variable(&self, name: &str) -> String {
        let named = format!(r#""{name}="#);
        let Some(value) = self.body.split(&named).nth(1).and_then(|rest| rest.split('"').next()) else {
            panic!("the container's environment sets {name}");
        };

        format!(r#"{named}{value}""#)
    }
}

/// Whether the container named `name` is a session's bootstrap container, as the hub names one.
fn is_bootstrap(name: &str) -> bool {
    name.ends_with("-bootstrap")
}

/// A docker event line of `action` for the container `id`.
fn event(id: &str, action: &str, code: &str) -> String {
    format!(
        r#"{{"Type":"container","Action":"{action}","Actor":{{"ID":"{id}","Attributes":{{"exitCode":"{code}"}}}}}}"#
    )
}

/// The head and body `read` holds, once both have come.
fn split(read: &[u8]) -> Option<(String, Vec<u8>)> {
    let end = read.windows(4).position(|window| window == b"\r\n\r\n")? + 4;
    let head = String::from_utf8_lossy(&read[..end]).into_owned();
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .map_or(Some(0), |length| length.trim().parse::<usize>().ok())?;
    let body = read.get(end..end + length)?.to_vec();

    Some((head, body))
}

/// Writes `bytes` to the peer, whose socket holds far more than any test writes this way.
fn write(peer: &mut UnixStream, bytes: &[u8]) {
    let _ = peer.write_all(bytes);
}

/// Answers a JSON `body` of `status`.
fn respond(peer: &mut UnixStream, status: &str, body: &str) {
    let length = body.len();
    write(
        peer,
        format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {length}\r\n\r\n{body}")
            .as_bytes(),
    );
}

/// `bytes` as one chunk of a chunked body.
fn chunk_of(bytes: &[u8]) -> Vec<u8> {
    [format!("{:x}\r\n", bytes.len()).as_bytes(), bytes, b"\r\n"].concat()
}

/// A hub of `Tcp`, `Http`, `Mcp`, `Files` in the test's directory, the Docker client on the fake's socket, the sessions
/// as `sessions` say with their tools, the repository in the test's directory, the sessions' port served on the
/// loopback, and the caller.
fn hub(daemon: &Daemon, sessions: SessionsSettings) -> Result<Harness<Headless>, Unheard> {
    withholding_hub(daemon, sessions, Withhold::Nothing)
}

/// A hub as [`hub`] makes, whose mount of the saves keeps from landing what `withhold` says.
fn withholding_hub(
    daemon: &Daemon,
    sessions: SessionsSettings,
    withhold: Withhold,
) -> Result<Harness<Headless>, Unheard> {
    let program = Headless::program()
        .with_engine(engine())
        .root::<Tcp>()
        .root_with::<Http>(HttpSettings::default())
        .root::<Mcp>()
        .root_with::<Store>(daemon.store())
        .root_by::<KeptFiles>(KeeperSettings { roots: daemon.files(), withhold, append_millis: 0 })
        .root_with::<Docker>(daemon.docker())
        .root_with::<Sessions>(sessions)
        .root::<Toolbox<(SessionsTools,), Mcp>>()
        .root::<Processes>()
        .root_with::<Git>(daemon.git())
        .root_with::<ContainerStack>(StackSettings {
            port: 0,
            interface: Interface::Loopback,
            ..StackSettings::default()
        })
        .root::<Caller>();

    Harness::of(program)
}

/// The engine's settings for a hub: it reads whatever `Http` and the sessions' port read whole.
fn engine() -> EngineSettings {
    let heads = HttpSettings::default().most_read_bytes().max(StackSettings::default().most_read_bytes());
    let read_limit = heads.try_into().unwrap_or(u32::MAX);

    EngineSettings { read_limit, ..EngineSettings::default() }
}

/// Steps the hub and the fake daemon until `done` holds of them, or the wait is spent.
fn until(harness: &mut Harness<Headless>, daemon: &mut Daemon, mut done: impl FnMut(&Caller, &Daemon) -> bool) {
    let caller = harness.root::<Caller>();
    waiting::until(BUDGET, || {
        harness.step();
        daemon.pump();

        harness.state(caller).is_ok_and(|state| done(state, daemon))
    });
}

/// Tells the caller `order`.
fn order(harness: &mut Harness<Headless>, order: &Order) -> Result<(), Unheard> {
    let caller: ActorRef<Caller> = harness.root::<Caller>();

    harness.tell(caller, order)
}

/// The caller's state.
fn caller(harness: &mut Harness<Headless>) -> Result<&Caller, Unheard> {
    let caller = harness.root::<Caller>();

    harness.state(caller)
}

/// Opens a session named `name`, and answers its number once it runs.
fn open(harness: &mut Harness<Headless>, daemon: &mut Daemon, name: &str) -> Result<u32, Unheard> {
    let before = caller(harness)?.opened.len();
    order(harness, &Order::New(NewSession { name: Str::copy_str(name), effort: None }))?;
    until(harness, daemon, |caller, _| caller.opened.len() > before);
    let Some(Opened::Open(session)) = caller(harness)?.opened.last().cloned() else {
        panic!("the session opens: {:?}", caller(harness)?.opened);
    };

    Ok(session.session)
}

/// Says `text` to `session`, and answers the number of its transcript's entry.
fn say(harness: &mut Harness<Headless>, daemon: &mut Daemon, session: u32, text: &str) -> Result<u64, Unheard> {
    let before = caller(harness)?.said.len();
    order(harness, &Order::Say(Say { session, text: Str::copy_str(text) }))?;
    until(harness, daemon, |caller, _| caller.said.len() > before);
    let Some(Said::Taken { number }) = caller(harness)?.said.last().cloned() else {
        panic!("the line is taken: {:?}", caller(harness)?.said);
    };

    Ok(number)
}

/// The entries of `session`'s transcript after `after`.
fn read(
    harness: &mut Harness<Headless>,
    daemon: &mut Daemon,
    session: u32,
    after: u64,
) -> Result<Vec<Numbered>, Unheard> {
    let before = caller(harness)?.read.len();
    order(harness, &Order::Read(ReadTranscript { session, after: Some(after), before: None, most: Some(MOST_READ) }))?;
    until(harness, daemon, |caller, _| caller.read.len() > before);
    let Some(Transcribed::Entries { entries, .. }) = caller(harness)?.read.last().cloned() else {
        panic!("the transcript is read: {:?}", caller(harness)?.read);
    };

    Ok(entries)
}

/// Asks the sessions to hibernate `session`, and answers what it came to.
fn hibernate(harness: &mut Harness<Headless>, daemon: &mut Daemon, session: u32) -> Result<Hibernated, Unheard> {
    let before = caller(harness)?.hibernated.len();
    order(harness, &Order::Hibernate(Hibernate { session }))?;
    until(harness, daemon, |caller, _| caller.hibernated.len() > before);
    let Some(hibernated) = caller(harness)?.hibernated.last().cloned() else {
        panic!("the hibernate is answered");
    };

    Ok(hibernated)
}

/// Asks the sessions to wake `session`, and answers what it came to.
fn wake(harness: &mut Harness<Headless>, daemon: &mut Daemon, session: u32) -> Result<Opened, Unheard> {
    let before = caller(harness)?.opened.len();
    order(harness, &Order::Wake(Wake { session }))?;
    until(harness, daemon, |caller, _| caller.opened.len() > before);
    let Some(opened) = caller(harness)?.opened.last().cloned() else {
        panic!("the wake is answered");
    };

    Ok(opened)
}

/// The row `session` is listed as.
fn row(harness: &mut Harness<Headless>, daemon: &mut Daemon, session: u32) -> Result<SessionRow, Unheard> {
    let before = caller(harness)?.listed.len();
    order(harness, &Order::List(ListSessions::all()))?;
    until(harness, daemon, |caller, _| caller.listed.len() > before);
    let listed = caller(harness)?.listed.last().cloned();
    let found = listed.and_then(|listed| listed.sessions.into_iter().find(|listed| listed.session == session));
    let Some(found) = found else {
        panic!("the session is listed");
    };

    Ok(found)
}

/// The state `session` is listed in.
fn state(harness: &mut Harness<Headless>, daemon: &mut Daemon, session: u32) -> Result<State, Unheard> {
    Ok(row(harness, daemon, session)?.state)
}

/// Waits until `session` is listed in `wanted`.
fn until_state(
    harness: &mut Harness<Headless>,
    daemon: &mut Daemon,
    session: u32,
    wanted: State,
) -> Result<State, Unheard> {
    let mut seen = state(harness, daemon, session)?;
    waiting::until(BUDGET, || {
        seen = state(harness, daemon, session).unwrap_or(seen);

        seen == wanted
    });

    Ok(seen)
}

/// The lines of the container `id`'s stdin once it holds `count` of them.
fn stdin(harness: &mut Harness<Headless>, daemon: &mut Daemon, id: &str, count: usize) -> Vec<String> {
    until(harness, daemon, |_, daemon| daemon.stdin(id).len() >= count);

    daemon.stdin(id)
}

/// Claude's events of one turn it ends, as stream-json writes them.
fn turn_lines(text: &str) -> [String; 3] {
    [
        format!(r#"{{"type":"system","subtype":"init","session_id":"{CONVERSATION}"}}"#),
        format!(
            r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"{text}"}}]}},"session_id":"{CONVERSATION}"}}"#
        ),
        format!(r#"{{"type":"result","subtype":"success","session_id":"{CONVERSATION}"}}"#),
    ]
}

/// Writes a turn of Claude's in the container `id`.
fn answer_turn(daemon: &mut Daemon, id: &str, text: &str) {
    for line in turn_lines(text) {
        daemon.emit(id, &line);
    }
}

/// The entries of `session`'s transcript once it holds `events` of Claude's.
fn transcript_with(
    harness: &mut Harness<Headless>,
    daemon: &mut Daemon,
    session: u32,
    events: usize,
) -> Result<Vec<Numbered>, Unheard> {
    let mut entries = read(harness, daemon, session, 0)?;
    waiting::until(BUDGET, || {
        entries = read(harness, daemon, session, 0).unwrap_or_default();

        claude_events(&entries) >= events
    });

    Ok(entries)
}

/// How many lines of `entries` are Claude's events.
fn claude_events(entries: &[Numbered]) -> usize {
    entries.iter().filter(|numbered| matches!(numbered.entry, Entry::Claude(_))).count()
}

#[test]
fn a_transcript_numbers_every_line_in_order_and_keeps_a_turn_the_hub_did_not_start() -> Result<(), Unheard> {
    // Catches a container made from what the caller asked, a line not written to stdin as a user's message, a
    // transcript whose numbers skip or repeat or which a read `after` misses, and a turn Claude starts by itself (a
    // background agent finishing) dropped because no line began it.
    let mut daemon = Daemon::new("transcript");
    let mut harness = hub(&daemon, daemon.sessions(4, 3600))?;
    let hostile = "evil\",\"Binds\":[\"/:/host\"],\"x\":\"";
    let session = open(&mut harness, &mut daemon, hostile)?;
    let id = daemon.claude(0);
    for made in [daemon.bootstrap(0), id.clone()] {
        let body = daemon.body(&made);
        assert!(!body.contains("evil") && !body.contains("/host"), "nothing of the name reaches a container: {body}");
        assert!(body.contains(r#""aethereal.session":"1""#), "{body}");
    }
    let body = daemon.body(&id);
    let prompt = format!(r#""--append-system-prompt","{}""#, SessionsSettings::default().prompt.replace('\n', "\\n"));
    assert!(body.contains(&prompt), "the settings' prompt is appended: {body}");
    let volumes: Vec<&String> = daemon.volumes.keys().collect();
    assert_eq!(volumes, ["aethereal-cargo-test", "aethereal-session-test-1", "aethereal-session-test-1-target"]);
    assert!(daemon.volumes.values().all(|volume| !volume.contains("evil")), "nothing of the name reaches a volume");

    let number = say(&mut harness, &mut daemon, session, "hello")?;
    let written = stdin(&mut harness, &mut daemon, &id, 1);
    assert_eq!(written, [r#"{"type":"user","message":{"role":"user","content":"hello"}}"#]);
    answer_turn(&mut daemon, &id, "hi");
    answer_turn(&mut daemon, &id, "my background agent finished");
    let entries = transcript_with(&mut harness, &mut daemon, session, 6)?;

    let numbers: Vec<u64> = entries.iter().map(|numbered| numbered.number).collect();
    assert_eq!(numbers, (1..=9).collect::<Vec<u64>>(), "every entry is numbered in order");
    assert_eq!(entries[0].entry, Entry::Hub(Note::Bootstrapping { run: 1 }), "{entries:?}");
    assert_eq!(entries[1].entry, Entry::Hub(Note::Started { run: 1, resumed: false }), "{entries:?}");
    assert_eq!(entries[2].entry, Entry::Said { by: Speaker::Caller, text: text!("hello") });
    assert_eq!(number, 3);
    assert_eq!(claude_events(&entries), 6, "the turn nobody started is kept as any other");
    let after = read(&mut harness, &mut daemon, session, 5)?;
    assert_eq!(after.first().map(|numbered| numbered.number), Some(6));
    assert_eq!(after.len(), 4);

    Ok(())
}

#[test]
fn a_session_or_a_wake_past_the_most_awake_is_refused_naming_the_awake_sessions_and_a_hibernating_one_counts_none()
-> Result<(), Unheard> {
    // Catches a limit not kept, so sessions take the build host past its share; a refusal that does not name the awake
    // sessions, so the owner cannot tell which to hibernate; a hibernating session still counted, so hibernating one
    // makes no room; a wake not held to the limit; and an awake session hibernated to make room.
    let mut daemon = Daemon::new("limit");
    let mut harness = hub(&daemon, daemon.sessions(1, 3600))?;
    let first = open(&mut harness, &mut daemon, "first")?;
    order(&mut harness, &Order::New(NewSession { name: text!("second"), effort: None }))?;
    until(&mut harness, &mut daemon, |caller, _| caller.opened.len() == 2);
    let refused = caller(&mut harness)?.opened.last().cloned();
    let awake = |session: u32, name: &str| vec![AwakeSession { session, name: Str::copy_str(name) }];
    assert_eq!(refused, Some(Opened::Refused(Refusal::Full { most: 1, awake: awake(first, "first") })));
    assert_eq!(daemon.made.len(), 2, "no container is made for a session refused");

    assert_eq!(hibernate(&mut harness, &mut daemon, first)?, Hibernated::WindingDown);
    until_state(&mut harness, &mut daemon, first, State::Hibernating)?;
    let second = open(&mut harness, &mut daemon, "second")?;
    let woken = wake(&mut harness, &mut daemon, first)?;

    assert_eq!(woken, Opened::Refused(Refusal::Full { most: 1, awake: awake(second, "second") }));
    assert_eq!(state(&mut harness, &mut daemon, second)?, State::Idle, "the awake session is left awake");
    assert_eq!(daemon.made.len(), 4, "no container is made for a wake refused");

    Ok(())
}

#[test]
fn a_hibernate_waits_for_a_turn_and_an_ask_and_winds_the_session_down_as_an_idle_one_and_a_wake_resumes_it()
-> Result<(), Unheard> {
    // Catches a hibernate that cuts a running turn or the owner's compaction short or leaves an ask unanswered, or
    // refuses without saying which as the list shows it;
    // one that stops a session with something new to compact without its notice and its compaction; one asked again
    // that does not answer as the session stands; and a wake that does not resume its conversation in a new container.
    let mut daemon = Daemon::new("hibernate");
    let mut harness = hub(&daemon, daemon.sessions(4, 3600))?;
    let session = open(&mut harness, &mut daemon, "hibernate")?;
    let id = daemon.claude(0);
    say(&mut harness, &mut daemon, session, "work")?;
    stdin(&mut harness, &mut daemon, &id, 1);
    assert_eq!(hibernate(&mut harness, &mut daemon, session)?, Hibernated::Refused(Refusal::Working));
    daemon.emit(&id, r#"{"type":"system","subtype":"status","status":"compacting"}"#);
    until_state(&mut harness, &mut daemon, session, State::Compacting)?;
    assert_eq!(hibernate(&mut harness, &mut daemon, session)?, Hibernated::Refused(Refusal::Compacting));

    answer_turn(&mut daemon, &id, "done");
    until_state(&mut harness, &mut daemon, session, State::Idle)?;
    assert_eq!(hibernate(&mut harness, &mut daemon, session)?, Hibernated::WindingDown);
    let written = stdin(&mut harness, &mut daemon, &id, 2);
    assert!(written[1].contains("will be compacted and hibernated next"), "the notice comes first: {written:?}");
    assert_eq!(hibernate(&mut harness, &mut daemon, session)?, Hibernated::WindingDown, "it is winding down");
    answer_turn(&mut daemon, &id, "my loose threads");
    let written = stdin(&mut harness, &mut daemon, &id, 3);
    assert_eq!(written[2], r#"{"type":"user","message":{"role":"user","content":"/compact"}}"#);
    daemon.emit(&id, r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"manual"}}"#);
    daemon.emit(&id, r#"{"type":"result","subtype":"success"}"#);
    until_state(&mut harness, &mut daemon, session, State::Hibernating)?;
    assert_eq!(hibernate(&mut harness, &mut daemon, session)?, Hibernated::Hibernating);
    let entries = read(&mut harness, &mut daemon, session, 0)?;
    let hibernated = Entry::Hub(Note::Stopped { run: 1, why: Ended::Hibernated });
    assert!(entries.iter().any(|numbered| numbered.entry == hibernated), "{entries:?}");

    let Opened::Open(woken) = wake(&mut harness, &mut daemon, session)? else {
        panic!("the session wakes");
    };
    assert_eq!((woken.session, woken.container), (session, Housed::Attached));
    let next = daemon.claude(1);
    let body = daemon.body(&next);
    assert!(body.contains(&format!(r#""--resume","{CONVERSATION}""#)), "{body}");
    let request = r#"{"type":"control_request","request_id":"r-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{}}}"#;
    daemon.emit(&next, request);
    until_state(&mut harness, &mut daemon, session, State::Waiting)?;
    assert_eq!(hibernate(&mut harness, &mut daemon, session)?, Hibernated::Refused(Refusal::Waiting));

    Ok(())
}

#[test]
fn a_compaction_is_listed_as_compacting_whoever_asked_for_it_until_it_ends() -> Result<(), Unheard> {
    // Catches a compaction the owner's `/compact` began listed as working, as the hub listed only the compactions its
    // own wind-down asked for, so an engine had to read the transcript to show it; and one still listed as compacting
    // once Claude Code wrote its boundary.
    let mut daemon = Daemon::new("compacting");
    let mut harness = hub(&daemon, daemon.sessions(4, 3600))?;
    let session = open(&mut harness, &mut daemon, "compacting")?;
    let id = daemon.claude(0);
    say(&mut harness, &mut daemon, session, "/compact")?;
    stdin(&mut harness, &mut daemon, &id, 1);
    daemon.emit(&id, &turn_lines("")[0]);
    daemon.emit(&id, r#"{"type":"system","subtype":"status","status":"compacting"}"#);
    let compacting = until_state(&mut harness, &mut daemon, session, State::Compacting)?;
    daemon.emit(&id, r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"manual"}}"#);
    daemon.emit(&id, r#"{"type":"system","subtype":"status","status":null}"#);
    let compacted = until_state(&mut harness, &mut daemon, session, State::Working)?;
    daemon.emit(&id, r#"{"type":"result","subtype":"success"}"#);

    assert_eq!(compacting, State::Compacting);
    assert_eq!(compacted, State::Working, "the compaction's turn runs on until its result");
    assert_eq!(until_state(&mut harness, &mut daemon, session, State::Idle)?, State::Idle);

    Ok(())
}

#[test]
fn an_idle_session_with_no_turn_since_its_compaction_hibernates_at_once_and_a_line_wakes_it() -> Result<(), Unheard> {
    // Catches an idle session left running, one told it is about to be compacted when it has nothing new to compact,
    // one the hub hibernated listed as lost, and a line to a hibernating session lost rather than waking it in a new
    // container.
    let mut daemon = Daemon::new("idle");
    let mut harness = hub(&daemon, daemon.sessions(4, 0))?;
    let session = open(&mut harness, &mut daemon, "idle")?;
    let first = daemon.claude(0);
    assert_eq!(until_state(&mut harness, &mut daemon, session, State::Hibernating)?, State::Hibernating);
    assert_eq!(row(&mut harness, &mut daemon, session)?.container, Housed::None, "the hub ended its container");
    assert!(daemon.stdin(&first).is_empty(), "nothing is written to a session with nothing to compact");
    assert!(!daemon.containers.contains_key(&first), "its container is removed");

    say(&mut harness, &mut daemon, session, "back again")?;
    until(&mut harness, &mut daemon, |_, daemon| daemon.claudes() == 2);
    let second = daemon.claude(1);
    let written = stdin(&mut harness, &mut daemon, &second, 1);
    assert_eq!(written, [r#"{"type":"user","message":{"role":"user","content":"back again"}}"#]);
    let entries = read(&mut harness, &mut daemon, session, 0)?;
    let hibernated =
        entries.iter().any(|numbered| numbered.entry == Entry::Hub(Note::Stopped { run: 1, why: Ended::Hibernated }));
    assert!(hibernated, "{entries:?}");

    Ok(())
}

#[test]
fn an_idle_session_is_told_it_will_be_compacted_then_compacted_then_hibernates_and_resumes_its_conversation()
-> Result<(), Unheard> {
    // Catches the notice or `/compact` not written, or written as the caller's; a session hibernated before its
    // compaction ends; and a resumed session that starts a new conversation rather than resuming Claude's.
    let mut daemon = Daemon::new("compact");
    let mut harness = hub(&daemon, daemon.sessions(4, 0))?;
    let session = open(&mut harness, &mut daemon, "compact")?;
    until_state(&mut harness, &mut daemon, session, State::Hibernating)?;
    say(&mut harness, &mut daemon, session, "work")?;
    until(&mut harness, &mut daemon, |_, daemon| daemon.claudes() == 2);
    let id = daemon.claude(1);
    stdin(&mut harness, &mut daemon, &id, 1);

    answer_turn(&mut daemon, &id, "done");
    let written = stdin(&mut harness, &mut daemon, &id, 2);
    assert!(
        written[1].contains("will be compacted and hibernated next"),
        "the notice follows the idle turn: {written:?}"
    );
    answer_turn(&mut daemon, &id, "my loose threads");
    let written = stdin(&mut harness, &mut daemon, &id, 3);
    assert_eq!(written[2], r#"{"type":"user","message":{"role":"user","content":"/compact"}}"#);
    daemon.emit(&id, r#"{"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"manual"}}"#);
    daemon.emit(&id, r#"{"type":"result","subtype":"success"}"#);
    until_state(&mut harness, &mut daemon, session, State::Hibernating)?;

    let entries = read(&mut harness, &mut daemon, session, 0)?;
    let hub_lines =
        entries.iter().filter(|numbered| matches!(numbered.entry, Entry::Said { by: Speaker::Hub, .. })).count();
    assert_eq!(hub_lines, 2, "the notice and the compaction are the hub's lines");
    say(&mut harness, &mut daemon, session, "again")?;
    until(&mut harness, &mut daemon, |_, daemon| daemon.claudes() == 3);
    let body = daemon.body(&daemon.claude(2));
    assert!(body.contains(&format!(r#""--resume","{CONVERSATION}""#)), "{body}");

    Ok(())
}

#[test]
fn a_line_said_while_the_notice_runs_makes_the_session_active_and_nothing_is_compacted() -> Result<(), Unheard> {
    // Catches a winding-down that goes on to compact and hibernate a session its owner has spoken to meanwhile.
    let mut daemon = Daemon::new("notice");
    let mut harness = hub(&daemon, daemon.sessions(4, 0))?;
    let session = open(&mut harness, &mut daemon, "notice")?;
    until_state(&mut harness, &mut daemon, session, State::Hibernating)?;
    say(&mut harness, &mut daemon, session, "work")?;
    until(&mut harness, &mut daemon, |_, daemon| daemon.claudes() == 2);
    let id = daemon.claude(1);
    stdin(&mut harness, &mut daemon, &id, 1);
    answer_turn(&mut daemon, &id, "done");
    stdin(&mut harness, &mut daemon, &id, 2);
    assert_eq!(state(&mut harness, &mut daemon, session)?, State::Working, "the notice's turn is work");

    say(&mut harness, &mut daemon, session, "wait, one more thing")?;
    assert_eq!(state(&mut harness, &mut daemon, session)?, State::Working);
    // Claude answers the notice and the line it queued in one turn.
    answer_turn(&mut daemon, &id, "my loose threads, and the one more thing");
    let written = stdin(&mut harness, &mut daemon, &id, 4);
    assert!(
        written[3].contains("will be compacted and hibernated next"),
        "the session idles again, and is noticed again: {written:?}"
    );
    assert!(written.iter().all(|line| !line.contains("/compact")), "nothing is compacted: {written:?}");
    assert!(daemon.containers.contains_key(&id), "its container runs");

    Ok(())
}

/// A response the sessions' port answered: its status, and its head's and body's text.
#[derive(Debug)]
struct Heard {
    status: u16,
    head: String,
    body: String,
}

/// A `POST /mcp` of the JSON-RPC `method`, with `fields` in its params beside `_meta`, naming the tool `tool` for a
/// call, and bearing the `Authorization` header `authorization`: none sends no such header.
fn rpc(method: &str, tool: Option<&str>, fields: &str, authorization: Option<&str>) -> String {
    let meta =
        r#"{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}"#;
    let body = format!(r#"{{"jsonrpc":"2.0","id":1,"method":"{method}","params":{{{fields}"_meta":{meta}}}}}"#);
    let mut request = format!(
        "POST /mcp HTTP/1.1\r\nConnection: close\r\nContent-Length: {}\r\nMCP-Protocol-Version: 2026-07-28\r\n\
         Mcp-Method: {method}\r\n",
        body.len()
    );
    if let Some(tool) = tool {
        let _ = write!(request, "Mcp-Name: {tool}\r\n");
    }
    if let Some(authorization) = authorization {
        let _ = write!(request, "Authorization: {authorization}\r\n");
    }
    request.push_str("\r\n");
    request.push_str(&body);

    request
}

/// A `tools/list` bearing `authorization`.
fn list_tools(authorization: Option<&str>) -> String {
    rpc("tools/list", None, "", authorization)
}

/// A client on a thread of its own, outside the engine, which sends `request` to the hub's sessions' port and reads to
/// the close.
fn sent(harness: &mut Harness<Headless>, request: String) -> thread::JoinHandle<Heard> {
    let port = bound(harness, |stack: &ContainerStack| stack.serving.port());
    #[allow(clippy::disallowed_methods)] // The client is a native thread of its own, outside the engine.
    thread::spawn(move || {
        let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
            panic!("the client connects to the sessions' port");
        };
        assert!(stream.set_read_timeout(Some(Duration::from_secs(10))).is_ok(), "the read timeout sets");
        assert!(stream.write_all(request.as_bytes()).is_ok(), "the client writes");
        let mut whole = Vec::new();
        assert!(stream.read_to_end(&mut whole).is_ok(), "a response comes within ten seconds");
        let text = String::from_utf8_lossy(&whole).into_owned();
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            panic!("a whole response: {text}");
        };
        let Some(status) = head.split(' ').nth(1).and_then(|status| status.parse().ok()) else {
            panic!("a status: {head}");
        };

        Heard { status, head: String::from(head), body: String::from(body) }
    })
}

/// What `client` heard, the hub and the daemon stepped until it has.
fn heard_by(harness: &mut Harness<Headless>, daemon: &mut Daemon, client: thread::JoinHandle<Heard>) -> Heard {
    while !client.is_finished() {
        harness.step();
        daemon.pump();
    }
    let Ok(heard) = client.join() else {
        panic!("the client finished");
    };

    heard
}

/// What the hub's sessions' port answers `request` with.
fn routed(harness: &mut Harness<Headless>, daemon: &mut Daemon, request: String) -> Heard {
    let client = sent(harness, request);

    heard_by(harness, daemon, client)
}

/// The bearer the container `id` was given in its environment.
fn bearer_of(daemon: &Daemon, id: &str) -> String {
    let body = daemon.body(id);
    let bearer = body.split("\"AETHEREAL_HUB_BEARER=").nth(1).and_then(|rest| rest.split('"').next());
    let Some(bearer) = bearer else {
        panic!("the container's environment holds its bearer: {body}");
    };
    assert_eq!(body.matches(bearer).count(), 1, "the bearer is in the environment alone");

    String::from(bearer)
}

/// The `Authorization` header the container `id` was given in its environment, as its MCP config sends it.
fn authorization_of(daemon: &Daemon, id: &str) -> String {
    format!("Bearer {}", bearer_of(daemon, id))
}

/// Whether `heard` is the sessions' refusal of a request with no bearer they hold: `401`, with the challenge a client
/// answers with its bearer, which only `Sessions` writes, as `Mcp` answers no request `401`.
fn challenged(heard: &Heard) -> bool {
    let is_unauthorized = heard.status == 401;
    let challenges = heard.head.contains("www-authenticate: Basic realm=\"aethereal\"");

    is_unauthorized && challenges
}

#[test]
fn a_session_s_container_bears_a_bearer_its_port_lets_in_until_its_container_is_removed() -> Result<(), Unheard> {
    // Catches a container given a bearer `Sessions` does not hold, so the session reaches none of the hub's tools; the
    // bearer written into the container's command, where every process list and `docker inspect` show it; a request
    // bearing no bearer, or one never minted, let on to `Mcp`, or refused without the challenge a client answers; a
    // bearer still let in once its container is gone, the run's bootstrap container's among them; and one bearer
    // given to both of a run's containers, so the bootstrap's reaches the hub's tools as Claude Code's (ADR-0057).
    let mut daemon = Daemon::new("bearer");
    let mut harness = hub(&daemon, daemon.sessions(4, 3600))?;
    let session = open(&mut harness, &mut daemon, "bearer")?;
    let authorization = authorization_of(&daemon, &daemon.claude(0));
    let bootstrapped = authorization_of(&daemon, &daemon.bootstrap(0));
    let stranger = format!("Bearer {}", "5a".repeat(16));

    let held = routed(&mut harness, &mut daemon, list_tools(Some(&authorization)));
    let unborne = routed(&mut harness, &mut daemon, list_tools(None));
    let unminted = routed(&mut harness, &mut daemon, list_tools(Some(&stranger)));
    let removed = routed(&mut harness, &mut daemon, list_tools(Some(&bootstrapped)));

    assert_eq!(held.status, 200, "{held:?}");
    assert!(challenged(&unborne), "{unborne:?}");
    assert!(challenged(&unminted), "{unminted:?}");
    assert_ne!(bootstrapped, authorization, "each of a run's containers is given a bearer of its own");
    assert!(challenged(&removed), "the bootstrap container's bearer is let go of once it is removed: {removed:?}");

    order(&mut harness, &Order::Archive(Archive { session }))?;
    until(&mut harness, &mut daemon, |caller, _| !caller.archived.is_empty());
    let dismissed = routed(&mut harness, &mut daemon, list_tools(Some(&authorization)));

    assert!(challenged(&dismissed), "{dismissed:?}");

    Ok(())
}

/// What the hub tells a session whose last container was lost as it wakes, in these tests.
const LOST: &str = "The hub: your last container was lost.";

#[test]
fn a_container_that_ends_by_itself_leaves_its_session_lost_until_it_wakes_to_the_hub_s_line_before_the_owner_s()
-> Result<(), Unheard> {
    // Catches a container whose process exited listed as one the hub wound down, so the owner is not told its last
    // turn may have been cut short; a session woken from it still listed as lost; and the hub's line to it missing, or
    // written after the line that woke it, on its stdin or in its transcript, so Claude carries on before it is told
    // its last turn and its tree may have been cut short.
    let mut daemon = Daemon::new("lost");
    let settings = SessionsSettings { lost: Str::from_static(LOST), ..daemon.sessions(4, 3600) };
    let mut harness = hub(&daemon, settings)?;
    let session = open(&mut harness, &mut daemon, "lost")?;
    let first = daemon.claude(0);
    daemon.stop(&first);
    until_state(&mut harness, &mut daemon, session, State::Hibernating)?;

    assert_eq!(row(&mut harness, &mut daemon, session)?.container, Housed::Lost);
    say(&mut harness, &mut daemon, session, "back again")?;
    let mut container = Housed::Lost;
    waiting::until(BUDGET, || {
        if let Ok(row) = row(&mut harness, &mut daemon, session) {
            container = row.container;
        }
        container == Housed::Attached
    });
    assert_eq!(container, Housed::Attached);

    let second = daemon.claude(1);
    let written = stdin(&mut harness, &mut daemon, &second, 2);
    let said: Vec<Entry> = read(&mut harness, &mut daemon, session, 0)?
        .into_iter()
        .map(|numbered| numbered.entry)
        .filter(|entry| matches!(entry, Entry::Said { .. }))
        .collect();

    assert_eq!(
        written,
        [
            r#"{"type":"user","message":{"role":"user","content":"The hub: your last container was lost."}}"#,
            r#"{"type":"user","message":{"role":"user","content":"back again"}}"#,
        ]
    );
    assert_eq!(
        said,
        [
            Entry::Said { by: Speaker::Hub, text: Str::from_static(LOST) },
            Entry::Said { by: Speaker::Caller, text: text!("back again") },
        ]
    );

    Ok(())
}

/// The line of stream-json the hub writes to a session's stdin to say `text`, which holds nothing JSON escapes.
fn user_message(text: &str) -> String {
    format!(r#"{{"type":"user","message":{{"role":"user","content":"{text}"}}}}"#)
}

/// The lines said to `session`, as its transcript notes them.
fn said_lines(harness: &mut Harness<Headless>, daemon: &mut Daemon, session: u32) -> Result<Vec<Entry>, Unheard> {
    let said = read(harness, daemon, session, 0)?
        .into_iter()
        .map(|numbered| numbered.entry)
        .filter(|entry| matches!(entry, Entry::Said { .. }))
        .collect();

    Ok(said)
}

/// What the caller said, `text`, as its session's transcript notes it.
fn by_caller(text: &str) -> Entry {
    Entry::Said { by: Speaker::Caller, text: Str::copy_str(text) }
}

/// The hub's notes in `session`'s transcript, in order.
fn notes(harness: &mut Harness<Headless>, daemon: &mut Daemon, session: u32) -> Result<Vec<Note>, Unheard> {
    let noted = read(harness, daemon, session, 0)?
        .into_iter()
        .filter_map(|numbered| match numbered.entry {
            Entry::Hub(note) => Some(note),
            _ => None,
        })
        .collect();

    Ok(noted)
}

/// What a start script that failed says as the last thing before it ends, in these tests.
const FAILED: &str = "aethereal-session-start: the fetch of origin failed with exit code 128";

/// What a start script says, in these tests, of a lock it removed.
const UNLOCKED: &str = "aethereal-session-start: removed /session/home/work/.git/index.lock, a lock no git holds";

/// The refusal a start whose bootstrap container [`fail_bootstrap`] ended is answered with: its code, and the lines it
/// said, for the owner to read.
fn failed() -> Refusal {
    let said = vec![Str::from_static(UNLOCKED), Str::from_static(FAILED)];

    Refusal::Unbootstrapped(Unbootstrapped { ended: Ended::Exited { code: BOOTSTRAP_FAILED }, said })
}

/// Ends the bootstrap container `id` as a start script whose bootstrap failed ends it: saying it removed a lock, then
/// [`FAILED`], then exiting with its code.
fn fail_bootstrap(daemon: &mut Daemon, id: &str) {
    daemon.warn(id, UNLOCKED);
    daemon.warn(id, FAILED);
    daemon.exit(id, BOOTSTRAP_FAILED);
}

/// The answers to every new session and wake the caller asked for.
fn opened(harness: &mut Harness<Headless>) -> Result<Vec<Opened>, Unheard> {
    Ok(caller(harness)?.opened.clone())
}

/// Waits until `session` is listed with its container as `wanted`, once the hub lists its sessions at all, and answers
/// how it was last listed.
fn until_housed(
    harness: &mut Harness<Headless>,
    daemon: &mut Daemon,
    session: u32,
    wanted: &Housed,
) -> Result<Housed, Unheard> {
    // A list is answered at once, before the sessions are read back: it is asked again until they are.
    waiting::until(BUDGET, || listed(harness, daemon).is_ok_and(|sessions| !sessions.is_empty()));
    let mut seen = row(harness, daemon, session)?.container;
    waiting::until(BUDGET, || {
        if let Ok(row) = row(harness, daemon, session) {
            seen = row.container;
        }
        seen == *wanted
    });

    Ok(seen)
}

#[test]
fn a_wake_runs_its_bootstrap_container_first_and_claude_code_s_only_once_that_one_exits_0() -> Result<(), Unheard> {
    // Catches Claude Code's container made before its run's bootstrap container has ended, or beside one that has not
    // exited 0, so Claude Code works on a tree half set up; a waker answered that its session runs while its bootstrap
    // runs, so a start that then fails reads as one that ran; a line written before Claude Code's container is
    // attached, or lost; a bootstrap container given the credential, a stdin, or a command beyond the start script,
    // which would start Claude Code in it; one left once Claude Code runs; and a session that bootstraps shown as
    // anything but starting.
    let mut daemon = Daemon::new("bootstrap");
    let mut harness = hub(&daemon, daemon.sessions(4, 3600))?;
    daemon.bootstraps = Bootstraps::Running;
    order(&mut harness, &Order::New(NewSession { name: text!("bootstrap"), effort: None }))?;
    until(&mut harness, &mut daemon, |_, daemon| daemon.bootstrap_runs(0));
    let bootstrap = daemon.bootstrap(0);
    let number = say(&mut harness, &mut daemon, 1, "early")?;
    let bootstrapping = read(&mut harness, &mut daemon, 1, 0)?;
    let listed = row(&mut harness, &mut daemon, 1)?;
    let body = daemon.body(&bootstrap);

    assert_eq!(opened(&mut harness)?, [], "no one is answered while the bootstrap container runs");
    assert_eq!(daemon.claudes(), 0, "no Claude Code container is made while it runs");
    assert_eq!((listed.state, listed.container), (State::Working, Housed::Starting), "it starts, a line waiting");
    assert!(bootstrapping.iter().any(|numbered| numbered.number == number), "{bootstrapping:?}");
    assert!(body.contains(r#""Cmd":["/usr/local/bin/aethereal-session-start"],"#), "the script alone: {body}");
    assert!(body.contains(r#""OpenStdin":false"#), "nothing is written to it: {body}");
    assert!(!body.contains("CLAUDE_CODE_OAUTH_TOKEN"), "the credential is not given to it: {body}");
    assert!(body.contains(r#""aethereal.bootstrap":"1""#), "it carries the bootstrap label: {body}");

    daemon.exit(&bootstrap, 0);
    until(&mut harness, &mut daemon, |caller, _| !caller.opened.is_empty());
    let claude = daemon.claude(0);
    let written = stdin(&mut harness, &mut daemon, &claude, 1);
    let Some(Opened::Open(open)) = opened(&mut harness)?.first().cloned() else {
        panic!("the session opens once its bootstrap container exited 0: {:?}", opened(&mut harness)?);
    };

    assert_eq!((open.session, open.container), (1, Housed::Attached));
    assert_eq!(written, [user_message("early")]);
    assert!(!daemon.containers.contains_key(&bootstrap), "the bootstrap container is removed");
    let body = daemon.body(&claude);
    assert!(body.contains(r#""Cmd":["/usr/bin/claude","-p","#), "Claude Code is its command alone: {body}");
    assert!(!body.contains("aethereal.bootstrap"), "it carries no bootstrap label: {body}");

    Ok(())
}

#[test]
fn a_bootstrap_container_that_exits_with_any_other_code_is_a_failed_start_holding_its_lines() -> Result<(), Unheard> {
    // Catches a start whose bootstrap container did not exit 0 taken as one that ran, so Claude Code's container is
    // made on a tree half set up; one listed as lost, so a failed start reads as lost work, or as an ordinary
    // hibernation, so the owner cannot tell it failed, why, or that it holds lines; its waker not answered, or
    // answered without its code and what it said last; what it wrote not kept in the transcript; its container left;
    // its lines dropped, written after the line that starts the next run, out of order, or noted again; and a start
    // that is tried again by itself.
    let mut daemon = Daemon::new("unbootstrapped");
    let settings = SessionsSettings { lost: Str::from_static(LOST), ..daemon.sessions(4, 3600) };
    let mut harness = hub(&daemon, settings)?;
    daemon.bootstraps = Bootstraps::Running;
    order(&mut harness, &Order::New(NewSession { name: text!("unbootstrapped"), effort: None }))?;
    until(&mut harness, &mut daemon, |_, daemon| daemon.bootstrap_runs(0));
    let first = daemon.bootstrap(0);
    say(&mut harness, &mut daemon, 1, "one")?;
    say(&mut harness, &mut daemon, 1, "two")?;
    fail_bootstrap(&mut daemon, &first);
    until(&mut harness, &mut daemon, |caller, _| !caller.opened.is_empty());
    until_state(&mut harness, &mut daemon, 1, State::Hibernating)?;

    let why = text!("{}", failed());
    assert_eq!(opened(&mut harness)?, [Opened::Refused(failed())]);
    assert!(why.contains("code 78") && why.contains(FAILED), "the refusal shows the code and the reason: {why}");
    assert_eq!(row(&mut harness, &mut daemon, 1)?.container, Housed::Unstarted { why: why.clone(), holding: 2 });
    assert!(!daemon.containers.contains_key(&first), "the bootstrap container is removed");
    assert_eq!(daemon.claudes(), 0, "no Claude Code container is made");
    let entries = read(&mut harness, &mut daemon, 1, 0)?;
    let kept = entries.iter().any(|numbered| matches!(&numbered.entry, Entry::Stderr { text, .. } if text == FAILED));
    assert!(kept, "what the bootstrap container wrote is in the transcript: {entries:?}");
    assert_eq!(notes(&mut harness, &mut daemon, 1)?, [Note::Bootstrapping { run: 1 }, Note::Unstarted { run: 1, why }]);
    assert_eq!(daemon.made.len(), 1, "nothing starts it again by itself");

    daemon.bootstraps = Bootstraps::Readying;
    say(&mut harness, &mut daemon, 1, "three")?;
    until(&mut harness, &mut daemon, |_, daemon| daemon.claudes() == 1);
    let claude = daemon.claude(0);
    let written = stdin(&mut harness, &mut daemon, &claude, 3);

    assert_eq!(written, [user_message("one"), user_message("two"), user_message("three")]);
    assert_eq!(said_lines(&mut harness, &mut daemon, 1)?, [by_caller("one"), by_caller("two"), by_caller("three")]);
    assert_eq!(row(&mut harness, &mut daemon, 1)?.container, Housed::Attached);

    Ok(())
}

#[test]
fn a_bootstrap_container_docker_cannot_make_or_start_is_a_failed_start_and_makes_no_claude_code_container()
-> Result<(), Unheard> {
    // Catches a bootstrap container Docker refused to make, or made and refused to start, taken as one that ran, so
    // Claude Code's container is made on a tree never readied; its waker not answered, or answered without Docker's
    // error; the session listed as anything but a failed start; and the container that never started left behind.
    for (test, refuse) in [("bootstrap-unmade", Refuse::Create), ("bootstrap-unstarted", Refuse::Start)] {
        let mut daemon = Daemon::new(test);
        daemon.refuses = refuse;
        let mut harness = hub(&daemon, daemon.sessions(4, 3600))?;
        order(&mut harness, &Order::New(NewSession { name: Str::copy_str(test), effort: None }))?;
        until(&mut harness, &mut daemon, |caller, _| !caller.opened.is_empty());
        until_state(&mut harness, &mut daemon, 1, State::Hibernating)?;

        let refused = opened(&mut harness)?;
        assert!(matches!(refused.as_slice(), [Opened::Refused(Refusal::Docker(_))]), "{test}: {refused:?}");
        let Housed::Unstarted { why, holding } = row(&mut harness, &mut daemon, 1)?.container else {
            panic!("{test}: the session is listed as a failed start");
        };
        assert!(why.starts_with("Docker"), "{test}: {why}");
        assert_eq!(holding, 0, "{test}");
        assert_eq!(daemon.claudes(), 0, "{test}: no Claude Code container is made");
        until(&mut harness, &mut daemon, |_, daemon| daemon.containers.is_empty());
        assert!(daemon.containers.is_empty(), "{test}: no container is left");
    }

    Ok(())
}

#[test]
fn a_lost_session_whose_wake_fails_its_bootstrap_is_told_once_at_the_next_wake() -> Result<(), Unheard> {
    // Catches the hub's line to a lost session dropped with a start whose bootstrap failed, so Claude never learns its
    // last turn may have been cut short; and the line written twice, as the session is still taken as lost and given
    // another.
    let mut daemon = Daemon::new("lost-unbootstrapped");
    let settings = SessionsSettings { lost: Str::from_static(LOST), ..daemon.sessions(4, 3600) };
    let mut harness = hub(&daemon, settings)?;
    let session = open(&mut harness, &mut daemon, "lost-unbootstrapped")?;
    let first = daemon.claude(0);
    daemon.stop(&first);
    until_state(&mut harness, &mut daemon, session, State::Hibernating)?;
    daemon.bootstraps = Bootstraps::Running;
    say(&mut harness, &mut daemon, session, "back again")?;
    until(&mut harness, &mut daemon, |_, daemon| daemon.bootstrap_runs(1));
    let second = daemon.bootstrap(1);
    fail_bootstrap(&mut daemon, &second);
    let unstarted = Housed::Unstarted { why: text!("{}", failed()), holding: 2 };
    let shown = until_housed(&mut harness, &mut daemon, session, &unstarted)?;

    assert_eq!(shown, unstarted, "a failed start is not lost");

    daemon.bootstraps = Bootstraps::Readying;
    say(&mut harness, &mut daemon, session, "third time")?;
    until(&mut harness, &mut daemon, |_, daemon| daemon.claudes() == 2);
    let third = daemon.claude(1);
    let written = stdin(&mut harness, &mut daemon, &third, 3);
    let lost = Entry::Said { by: Speaker::Hub, text: Str::from_static(LOST) };

    assert_eq!(written, [user_message(LOST), user_message("back again"), user_message("third time")]);
    assert_eq!(
        said_lines(&mut harness, &mut daemon, session)?,
        [lost, by_caller("back again"), by_caller("third time")]
    );

    Ok(())
}

#[test]
fn a_failed_start_and_the_lines_it_held_are_kept_and_shown_while_the_hub_starts_again() -> Result<(), Unheard> {
    // Catches why a start failed, and the lines it held, kept only in the hub's memory, so a hub that starts again
    // while the session hibernates shows it as an ordinary hibernation, and its next container is never written them.
    let mut daemon = Daemon::new("unread");
    let settings = daemon.sessions(4, 3600);
    let mut harness = hub(&daemon, settings.clone())?;
    daemon.bootstraps = Bootstraps::Running;
    order(&mut harness, &Order::New(NewSession { name: text!("unread"), effort: None }))?;
    until(&mut harness, &mut daemon, |_, daemon| daemon.bootstrap_runs(0));
    let first = daemon.bootstrap(0);
    let number = say(&mut harness, &mut daemon, 1, "one")?;
    fail_bootstrap(&mut daemon, &first);
    let why = text!("{}", failed());
    let unread = Standing::Unstarted { unread: vec![number], why: why.clone() };
    until(&mut harness, &mut daemon, |_, daemon| kept(daemon, 1).as_ref() == Some(&unread));
    drop(harness);
    daemon.connections.clear();

    daemon.bootstraps = Bootstraps::Readying;
    let mut harness = hub(&daemon, settings)?;
    let holding = Housed::Unstarted { why, holding: 1 };
    let shown = until_housed(&mut harness, &mut daemon, 1, &holding)?;

    assert_eq!(shown, holding);
    assert_eq!(state(&mut harness, &mut daemon, 1)?, State::Hibernating);

    say(&mut harness, &mut daemon, 1, "two")?;
    until(&mut harness, &mut daemon, |_, daemon| daemon.claudes() == 1);
    let claude = daemon.claude(0);
    let written = stdin(&mut harness, &mut daemon, &claude, 2);

    assert_eq!(written, [user_message("one"), user_message("two")]);

    Ok(())
}

#[test]
fn a_session_holding_unread_lines_whose_next_start_fails_before_it_runs_holds_them_for_the_start_after()
-> Result<(), Unheard> {
    // Catches a start that fails before its container runs, as Docker refuses to start its bootstrap container,
    // dropping the lines that waited for it, among them the lines held from a failed bootstrap, so Claude never reads
    // them; why it failed kept as the earlier start's; its container left behind; and the start after it never written
    // them, or written them after the line that wakes it.
    let mut daemon = Daemon::new("unstarted");
    let settings = daemon.sessions(4, 3600);
    let mut harness = hub(&daemon, settings)?;
    daemon.bootstraps = Bootstraps::Running;
    order(&mut harness, &Order::New(NewSession { name: text!("unstarted"), effort: None }))?;
    until(&mut harness, &mut daemon, |_, daemon| daemon.bootstrap_runs(0));
    let first = daemon.bootstrap(0);
    let one = say(&mut harness, &mut daemon, 1, "one")?;
    fail_bootstrap(&mut daemon, &first);
    until_state(&mut harness, &mut daemon, 1, State::Hibernating)?;
    daemon.bootstraps = Bootstraps::Readying;
    daemon.refuses = Refuse::Start;
    let two = say(&mut harness, &mut daemon, 1, "two")?;
    let held = |kept: Option<&Standing>| {
        let Some(Standing::Unstarted { unread, why }) = kept else {
            return false;
        };
        let holds = *unread == [one, two];
        let refused = why.starts_with("Docker");

        holds && refused
    };
    until(&mut harness, &mut daemon, |_, daemon| held(kept(daemon, 1).as_ref()));

    assert!(held(kept(&daemon, 1).as_ref()), "{:?}", kept(&daemon, 1));
    assert_eq!(daemon.made.len(), 2, "the refused start made a bootstrap container");
    assert!(!daemon.containers.contains_key(&daemon.bootstrap(1)), "the container that never started is removed");

    daemon.refuses = Refuse::Nothing;
    say(&mut harness, &mut daemon, 1, "three")?;
    until(&mut harness, &mut daemon, |_, daemon| daemon.claudes() == 1);
    let claude = daemon.claude(0);
    let written = stdin(&mut harness, &mut daemon, &claude, 3);

    assert_eq!(written, [user_message("one"), user_message("two"), user_message("three")]);

    Ok(())
}

#[test]
fn a_claude_code_container_that_ends_by_itself_is_lost_whatever_its_code() -> Result<(), Unheard> {
    // Catches Claude Code's own exit with the bootstrap's code taken for a failed start: its session not listed as
    // lost, so the owner is not told its last turn may have been cut short; the hub's line to it never written; and
    // the lines it read written again to its next container, so Claude answers them twice.
    let mut daemon = Daemon::new("printed");
    let settings = SessionsSettings { lost: Str::from_static(LOST), ..daemon.sessions(4, 3600) };
    let mut harness = hub(&daemon, settings)?;
    let session = open(&mut harness, &mut daemon, "printed")?;
    let first = daemon.claude(0);
    say(&mut harness, &mut daemon, session, "one")?;
    stdin(&mut harness, &mut daemon, &first, 1);
    daemon.exit(&first, BOOTSTRAP_FAILED);
    until_state(&mut harness, &mut daemon, session, State::Hibernating)?;

    let stopped = Note::Stopped { run: 1, why: Ended::Exited { code: BOOTSTRAP_FAILED } };
    let started = Note::Started { run: 1, resumed: false };

    assert_eq!(row(&mut harness, &mut daemon, session)?.container, Housed::Lost);
    assert_eq!(notes(&mut harness, &mut daemon, session)?, [Note::Bootstrapping { run: 1 }, started, stopped]);

    say(&mut harness, &mut daemon, session, "two")?;
    until(&mut harness, &mut daemon, |_, daemon| daemon.claudes() == 2);
    let second = daemon.claude(1);
    let written = stdin(&mut harness, &mut daemon, &second, 2);

    assert_eq!(written, [user_message(LOST), user_message("two")]);

    Ok(())
}

/// What becomes of a bootstrap container while no hub runs, after the hub that made it was killed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Away {
    /// It runs on.
    Runs,
    /// It exits 0, its tree readied.
    Readies,
    /// It fails its bootstrap, as [`fail_bootstrap`] ends it.
    Fails,
    /// It is removed, by someone other than the hub.
    Goes,
}

#[test]
fn a_session_s_own_effort_reaches_each_of_its_containers_through_a_hub_that_starts_again() -> Result<(), Unheard> {
    // Catches an effort `new_session` names that never reaches Claude Code's command, so the session spends the
    // settings'; one not kept in the session's record, so a hub that starts again wakes it on the settings'; and a
    // session opened with none that does not spend the settings'.
    let mut daemon = Daemon::new("effort");
    let settings = SessionsSettings { effort: Some(Effort::Low), ..daemon.sessions(4, 3600) };
    let mut harness = hub(&daemon, settings.clone())?;
    order(&mut harness, &Order::New(NewSession { name: text!("own"), effort: Some(Effort::Max) }))?;
    until(&mut harness, &mut daemon, |caller, _| !caller.opened.is_empty());
    let first = daemon.claude(0);
    let body = daemon.body(&first);
    assert!(body.contains(r#""--effort","max""#), "its own effort: {body}");
    let other = open(&mut harness, &mut daemon, "settings")?;
    let body = daemon.body(&daemon.claude(1));
    assert!(body.contains(r#""--effort","low""#), "the settings' effort: {body}");
    until(&mut harness, &mut daemon, |_, daemon| matches!(kept(daemon, other), Some(Standing::Awake { run: 1, .. })));
    drop(harness);
    daemon.connections.clear();
    daemon.containers.remove(&first);

    let mut harness = hub(&daemon, settings)?;
    let Opened::Open(woken) = wake(&mut harness, &mut daemon, 1)? else {
        panic!("the session wakes");
    };
    assert_eq!((woken.session, woken.container), (1, Housed::Attached));
    let body = daemon.body(&daemon.claude(2));
    assert!(body.contains(r#""--effort","max""#), "its own effort, kept in its record: {body}");
    assert!(!body.contains(r#""--effort","low""#), "{body}");
    assert_eq!(other, 2);

    Ok(())
}

/// Kills a hub while the bootstrap container of a new session's first run runs, once its record names it on disk, and
/// does with that container what `away` says while no hub runs: answers a hub started again on what the killed one
/// left, the fake daemon, and the bootstrap container's id.
fn killed_bootstrapping(test: &str, away: Away) -> Result<(Harness<Headless>, Daemon, String), Unheard> {
    let mut daemon = Daemon::new(test);
    let settings = daemon.sessions(4, 3600);
    let mut harness = hub(&daemon, settings.clone())?;
    daemon.bootstraps = Bootstraps::Running;
    order(&mut harness, &Order::New(NewSession { name: text!("killed"), effort: None }))?;
    until(&mut harness, &mut daemon, |_, daemon| daemon.bootstrap_runs(0));
    let bootstrap = daemon.bootstrap(0);
    let recorded = |daemon: &Daemon| matches!(kept(daemon, 1), Some(Standing::Bootstrapping { run: 1, .. }));
    until(&mut harness, &mut daemon, |_, daemon| recorded(daemon));
    assert!(recorded(&daemon), "the record names the bootstrap container: {:?}", kept(&daemon, 1));
    drop(harness);
    daemon.connections.clear();

    match away {
        Away::Runs => {}
        Away::Readies => daemon.exit(&bootstrap, 0),
        Away::Fails => fail_bootstrap(&mut daemon, &bootstrap),
        Away::Goes => {
            daemon.containers.remove(&bootstrap);
        }
    }
    let harness = hub(&daemon, settings)?;

    Ok((harness, daemon, bootstrap))
}

#[test]
fn a_hub_that_starts_again_follows_a_bootstrap_container_that_runs_to_its_end_and_then_runs_claude_code()
-> Result<(), Unheard> {
    // Catches a running bootstrap container a restarted hub takes for Claude Code's container, attaching to it and
    // writing to it, or for a stray, so it is never judged and the session never starts; one judged before it ends,
    // so Claude Code's container is made beside a bootstrap still readying the tree; and one that then exits 0 left
    // with no Claude Code container made after it.
    let (mut harness, mut daemon, bootstrap) = killed_bootstrapping("restart-bootstrapping", Away::Runs)?;
    let starting = until_housed(&mut harness, &mut daemon, 1, &Housed::Starting)?;

    assert_eq!(starting, Housed::Starting, "it is followed, still starting");
    assert_eq!(daemon.claudes(), 0, "no Claude Code container is made while it runs");
    assert_eq!(caller(&mut harness)?.listed.last().map(|listed| listed.strays.len()), Some(0), "no stray");

    daemon.exit(&bootstrap, 0);
    let attached = until_housed(&mut harness, &mut daemon, 1, &Housed::Attached)?;

    assert_eq!(attached, Housed::Attached);
    assert_eq!(daemon.claudes(), 1);
    assert!(!daemon.containers.contains_key(&bootstrap), "the bootstrap container is removed");
    until(&mut harness, &mut daemon, |_, daemon| matches!(kept(daemon, 1), Some(Standing::Awake { run: 1, .. })));

    Ok(())
}

#[test]
fn a_hub_that_starts_again_judges_a_bootstrap_container_that_ended_by_its_code_alone() -> Result<(), Unheard> {
    // Catches a bootstrap container that ended while no hub ran taken as lost, or left as it is, so its session never
    // starts or never says why; one that exited 0 taken as a failed start, or one that did not taken as ready, so
    // Claude Code works on a tree half set up; its refusal without its code or what it wrote while the hub was away;
    // and its container left behind.
    let (mut harness, mut daemon, readied) = killed_bootstrapping("restart-readied", Away::Readies)?;
    let attached = until_housed(&mut harness, &mut daemon, 1, &Housed::Attached)?;

    assert_eq!(attached, Housed::Attached, "exit 0 runs Claude Code");
    assert_eq!(daemon.claudes(), 1);
    assert!(!daemon.containers.contains_key(&readied), "the bootstrap container is removed");
    drop(harness);
    drop(daemon);

    let (mut harness, mut daemon, failed_bootstrap) = killed_bootstrapping("restart-failed", Away::Fails)?;
    let unstarted = Housed::Unstarted { why: text!("{}", failed()), holding: 0 };
    let shown = until_housed(&mut harness, &mut daemon, 1, &unstarted)?;

    assert_eq!(shown, unstarted, "any other code is a failed start, saying it and what the script said");
    assert_eq!(daemon.claudes(), 0, "no Claude Code container is made");
    until(&mut harness, &mut daemon, |_, daemon| daemon.containers.is_empty());
    assert!(!daemon.containers.contains_key(&failed_bootstrap), "the bootstrap container is removed");
    let unread = Standing::Unstarted { unread: Vec::new(), why: text!("{}", failed()) };
    until(&mut harness, &mut daemon, |_, daemon| kept(daemon, 1).as_ref() == Some(&unread));
    assert_eq!(kept(&daemon, 1), Some(unread));

    Ok(())
}

#[test]
fn a_hub_that_starts_again_takes_a_bootstrap_container_that_is_gone_for_a_failed_start() -> Result<(), Unheard> {
    // Catches a bootstrap container its record names that Docker no longer lists taken as Claude Code's, so the
    // session is told its last turn was cut short when Claude Code never ran, or as running, so the session never
    // starts again; and a Claude Code container made after it.
    let (mut harness, mut daemon, _) = killed_bootstrapping("restart-gone", Away::Goes)?;
    let why = text!("{}", Refusal::Unbootstrapped(Unbootstrapped { ended: Ended::Lost, said: Vec::new() }));
    let unstarted = Housed::Unstarted { why: why.clone(), holding: 0 };
    let shown = until_housed(&mut harness, &mut daemon, 1, &unstarted)?;

    assert_eq!(shown, unstarted);
    assert_eq!(daemon.claudes(), 0, "no Claude Code container is made");
    let unread = Standing::Unstarted { unread: Vec::new(), why };
    until(&mut harness, &mut daemon, |_, daemon| kept(daemon, 1).as_ref() == Some(&unread));
    assert_eq!(kept(&daemon, 1), Some(unread));

    Ok(())
}

#[test]
fn a_start_the_hub_s_repository_cannot_serve_is_refused_before_any_container_is_made() -> Result<(), Unheard> {
    // Catches a container made and started while the hub's repository is not served, whose bootstrap must fail; a
    // refusal that does not say why; the lines said meanwhile dropped; and a start refused once the repository is
    // served.
    let mut daemon = Daemon::new("unserved");
    let settings = SessionsSettings { git_url: text!("http://127.0.0.1:9/git"), ..daemon.sessions(4, 3600) };
    let mut harness = hub(&daemon, settings)?;
    order(&mut harness, &Order::Repository(Repository::Unmade))?;
    order(&mut harness, &Order::New(NewSession { name: text!("unserved"), effort: None }))?;
    until(&mut harness, &mut daemon, |caller, _| !caller.opened.is_empty());
    until_state(&mut harness, &mut daemon, 1, State::Hibernating)?;

    let why = text!("{}", Refusal::RepositoryUnmade);
    assert_eq!(opened(&mut harness)?, [Opened::Refused(Refusal::RepositoryUnmade)]);
    assert_eq!(row(&mut harness, &mut daemon, 1)?.container, Housed::Unstarted { why: why.clone(), holding: 0 });
    let noted = notes(&mut harness, &mut daemon, 1)?;
    assert_eq!(noted, [Note::Unstarted { run: 1, why: why.clone() }]);

    say(&mut harness, &mut daemon, 1, "one")?;
    let holding = Housed::Unstarted { why, holding: 1 };
    let mut shown = Housed::None;
    waiting::until(BUDGET, || {
        if let Ok(row) = row(&mut harness, &mut daemon, 1) {
            shown = row.container;
        }
        shown == holding
    });

    assert_eq!(shown, holding, "the line said meanwhile is held");
    assert_eq!(daemon.made.len(), 0, "no container is made");

    order(&mut harness, &Order::Repository(Repository::Ready))?;
    let Opened::Open(woken) = wake(&mut harness, &mut daemon, 1)? else {
        panic!("the session starts once the repository is served");
    };
    let first = daemon.claude(0);
    let written = stdin(&mut harness, &mut daemon, &first, 1);

    assert_eq!(woken.container, Housed::Attached);
    assert_eq!(written, [user_message("one")]);

    Ok(())
}

#[test]
fn a_session_s_calls_bear_only_its_latest_container_s_bearer() -> Result<(), Unheard> {
    // Catches a session's bearer of a container it no longer runs still let in once its next container's is minted,
    // and the next container's bearer not held, so a session that wakes reaches none of the hub's tools (ADR-0057).
    let mut daemon = Daemon::new("rebearer");
    let mut harness = hub(&daemon, daemon.sessions(4, 0))?;
    let session = open(&mut harness, &mut daemon, "rebearer")?;
    let older = authorization_of(&daemon, &daemon.claude(0));
    assert_eq!(until_state(&mut harness, &mut daemon, session, State::Hibernating)?, State::Hibernating);

    say(&mut harness, &mut daemon, session, "back again")?;
    until(&mut harness, &mut daemon, |_, daemon| daemon.claudes() == 2);
    let newer = authorization_of(&daemon, &daemon.claude(1));
    let refused = routed(&mut harness, &mut daemon, list_tools(Some(&older)));
    let held = routed(&mut harness, &mut daemon, list_tools(Some(&newer)));

    assert_ne!(older, newer, "each container is given a bearer of its own");
    assert!(challenged(&refused), "{refused:?}");
    assert_eq!(held.status, 200, "{held:?}");

    Ok(())
}

/// Kills `harness` once the record of each of `sessions` says it is awake in a container, as a hub is killed: what it
/// held in memory, its bearers among it, goes with it, and the containers run on.
fn kill_awake(mut harness: Harness<Headless>, daemon: &mut Daemon, sessions: &[u32]) {
    let is_awake = |daemon: &Daemon, session: u32| matches!(kept(daemon, session), Some(Standing::Awake { .. }));
    until(&mut harness, daemon, |_, daemon| sessions.iter().all(|&session| is_awake(daemon, session)));
    assert!(sessions.iter().all(|&session| is_awake(daemon, session)), "each record says its session is awake");
    drop(harness);
    daemon.connections.clear();
}

/// git's client as a session's container runs it, in `dir`: the image's system config, whose credential helper answers
/// the hub's challenge for the repository at `url` with `bearer`, read from the environment as git asks, never an
/// argument.
fn container_git(dir: &FsPath, url: &str, bearer: &str, args: &[&str]) -> Command {
    let mut command = git(dir, args);
    command
        .env_remove("GIT_CONFIG_NOSYSTEM")
        .env("GIT_CONFIG_SYSTEM", image().join("gitconfig"))
        .env("PATH", searched())
        .env("AETHEREAL_GIT_URL", url)
        .env("AETHEREAL_HUB_BEARER", bearer);

    command
}

/// What git's client, run as a container bearing `bearer` runs it, came to as it lists the hub's repository's refs,
/// once the repository is made: git asks for them as a fetch first does.
fn listed_as(harness: &mut Harness<Headless>, daemon: &mut Daemon, bearer: &str) -> process::Output {
    let repository = harness.root::<Git>();
    waiting::until(BUDGET, || {
        harness.step();
        daemon.pump();

        harness.state(repository).is_ok_and(|git| git.readiness() != Readiness::Making)
    });
    let port = bound(harness, |stack: &ContainerStack| stack.serving.port());
    let url = format!("http://127.0.0.1:{port}/git");
    let listing = container_git(daemon.dir.root(), &url, bearer, &["ls-remote", &url]);

    git_served(harness, daemon, listing)
}

/// The lines the sessions logged at `level`.
fn sessions_logged(harness: &mut Harness<Headless>, level: Level) -> Vec<String> {
    let sessions = harness.root::<Sessions>().seated();
    let logged = harness.host().engine().log(sessions);
    let lines = logged.filter_map(|entry| match entry {
        Logged::Line { level: at, text } if *at == level => Some(text.clone()),
        _ => None,
    });

    lines.collect()
}

/// Whether anything the hub's roots a bearer passes through logged holds `text`: the sessions, the Docker client,
/// `Tcp`, `Http`, `Mcp`, `Git`, and the sessions' port's stack, each line and each fault.
fn logs_hold(harness: &mut Harness<Headless>, text: &str) -> bool {
    let seats = [
        harness.root::<Sessions>().seated(),
        harness.root::<Docker>().seated(),
        harness.root::<Tcp>().seated(),
        harness.root::<Http>().seated(),
        harness.root::<Mcp>().seated(),
        harness.root::<Git>().seated(),
        harness.root::<ContainerStack>().seated(),
    ];
    let engine = harness.host().engine();

    seats.into_iter().flat_map(|seat| engine.log(seat)).any(|entry| format!("{entry:?}").contains(text))
}

/// Whether any file `Files` keeps in `Save`, the sessions' index, records, and transcripts, holds `bytes`.
fn saves_hold(daemon: &Daemon, bytes: &[u8]) -> bool {
    let mut directories = vec![daemon.dir.path("save")];
    let mut files = Vec::new();
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                directories.push(path);
            } else {
                files.push(path);
            }
        }
    }
    let read = files.into_iter().map(|file| fs::read(file).unwrap_or_default());

    read.into_iter().any(|read| read.windows(bytes.len()).any(|window| window == bytes))
}

/// Whether `bearer`, as its hex digits or its bytes, is anywhere the hub writes or logs.
fn written_anywhere(harness: &mut Harness<Headless>, daemon: &Daemon, bearer: &str) -> bool {
    let Some(Bearer(bytes)) = Bearer::of_token(bearer) else {
        panic!("a container's bearer is 32 hex digits");
    };
    let logged = logs_hold(harness, bearer);
    let saved = saves_hold(daemon, bearer.as_bytes()) || saves_hold(daemon, &bytes);

    logged || saved
}

#[test]
fn a_hub_that_starts_again_lets_in_the_bearer_of_each_container_it_adopts_as_the_session_its_record_names()
-> Result<(), Unheard> {
    // Catches a restarted hub that holds no bearer of a Claude Code container it adopts, so the session's every call
    // and its git's every fetch is refused until it hibernates; the bearer held for the session the container's
    // environment names rather than the one its record names; a bearer held of a container removed while no hub ran,
    // of a run's bootstrap container long gone, or one never minted; and the bearer written to a log, a record, or a
    // transcript as it is read back (ADR-0057).
    let mut daemon = Daemon::new("adopted-bearer");
    let settings = daemon.sessions(4, 3600);
    let mut harness = hub(&daemon, settings.clone())?;
    let session = open(&mut harness, &mut daemon, "adopted")?;
    let other = open(&mut harness, &mut daemon, "removed")?;
    let (adopted, removed) = (daemon.claude(0), daemon.claude(1));
    let bearer = bearer_of(&daemon, &adopted);
    let unlisted = authorization_of(&daemon, &removed);
    let bootstrapped = authorization_of(&daemon, &daemon.bootstrap(0));
    let stranger = format!("Bearer {}", "5a".repeat(16));
    kill_awake(harness, &mut daemon, &[session, other]);

    daemon.containers.remove(&removed);
    daemon.claims(&adopted, other);
    let mut harness = hub(&daemon, settings)?;
    // The container is attached only once its bearer is held, in the same step.
    let attached = until_housed(&mut harness, &mut daemon, session, &Housed::Attached)?;

    assert_eq!(attached, Housed::Attached);
    let held = routed(&mut harness, &mut daemon, list_tools(Some(&format!("Bearer {bearer}"))));
    assert_eq!(held.status, 200, "{held:?}");
    for refused in [unlisted, bootstrapped, stranger] {
        let heard = routed(&mut harness, &mut daemon, list_tools(Some(&refused)));
        assert!(challenged(&heard), "{heard:?}");
    }

    let (mcp, worker) = (harness.root::<Mcp>(), harness.protocol::<Tooling>());
    let offering = harness.ask(mcp, &Offer { tools: vec![sheet()], worker })?;
    assert_eq!(harness.answer(offering)?, Answered::Yes(Offered::Yes));
    let call = rpc("tools/call", Some("nothing"), r#""name":"nothing","#, Some(&format!("Bearer {bearer}")));
    let calling = sent(&mut harness, call);
    let call = harness.asked::<Call>()?;
    let named = call.request.caller;
    harness.reply(call, &Called::Refused(text!("heard")))?;
    let called = heard_by(&mut harness, &mut daemon, calling);

    assert_eq!(named, By::Session { session }, "the session its record names, not the one its environment says");
    assert!(called.body.contains("heard"), "{called:?}");

    if has_git() {
        let listed = listed_as(&mut harness, &mut daemon, &bearer);
        assert!(listed.status.success(), "its git is let in: {}", String::from_utf8_lossy(&listed.stderr));
    }
    assert!(!written_anywhere(&mut harness, &daemon, &bearer), "the bearer is logged, recorded, or transcribed");

    Ok(())
}

#[test]
fn a_hub_that_starts_again_mid_bootstrap_lets_in_the_bootstrap_container_s_bearer_until_it_is_removed()
-> Result<(), Unheard> {
    // Catches a restarted hub that holds no bearer of the bootstrap container it adopts, so its git's fetch is refused
    // and the session's start fails; that bearer still let in once the container is removed and Claude Code's made;
    // and Claude Code's container then made with a bearer the hub does not hold (ADR-0057).
    let (mut harness, mut daemon, bootstrap) = killed_bootstrapping("adopted-bootstrap-bearer", Away::Runs)?;
    let bearer = bearer_of(&daemon, &bootstrap);
    // The container is followed only once its bearer is held, in the same step.
    let starting = until_housed(&mut harness, &mut daemon, 1, &Housed::Starting)?;

    assert_eq!(starting, Housed::Starting);
    let held = routed(&mut harness, &mut daemon, list_tools(Some(&format!("Bearer {bearer}"))));
    assert_eq!(held.status, 200, "{held:?}");
    if has_git() {
        let listed = listed_as(&mut harness, &mut daemon, &bearer);
        assert!(listed.status.success(), "its git is let in: {}", String::from_utf8_lossy(&listed.stderr));
    }

    daemon.exit(&bootstrap, 0);
    let attached = until_housed(&mut harness, &mut daemon, 1, &Housed::Attached)?;
    let authorization = authorization_of(&daemon, &daemon.claude(0));
    let dismissed = routed(&mut harness, &mut daemon, list_tools(Some(&format!("Bearer {bearer}"))));
    let claude = routed(&mut harness, &mut daemon, list_tools(Some(&authorization)));

    assert_eq!(attached, Housed::Attached);
    assert!(challenged(&dismissed), "the bootstrap container's bearer is let go of once it is removed: {dismissed:?}");
    assert_eq!(claude.status, 200, "{claude:?}");
    assert!(!written_anywhere(&mut harness, &daemon, &bearer), "the bearer is logged, recorded, or transcribed");

    Ok(())
}

#[test]
fn a_container_adopted_with_no_bearer_in_its_environment_runs_on_and_its_calls_are_refused() -> Result<(), Unheard> {
    // Catches a restarted hub that leaves a container whose environment holds no bearer unadopted, or holds up every
    // ask waiting for its bearer; one that lets in a bearer that container was never given in its environment; and
    // the missing bearer not logged, or logged with what Docker answered of the environment, the credential in it.
    let mut daemon = Daemon::new("unborne");
    let settings = daemon.sessions(4, 3600);
    let mut harness = hub(&daemon, settings.clone())?;
    let session = open(&mut harness, &mut daemon, "unborne")?;
    let id = daemon.claude(0);
    let bearer = bearer_of(&daemon, &id);
    kill_awake(harness, &mut daemon, &[session]);

    daemon.unbears(&id);
    let mut harness = hub(&daemon, settings)?;
    let attached = until_housed(&mut harness, &mut daemon, session, &Housed::Attached)?;
    let refused = routed(&mut harness, &mut daemon, list_tools(Some(&format!("Bearer {bearer}"))));
    say(&mut harness, &mut daemon, session, "still there?")?;
    let written = stdin(&mut harness, &mut daemon, &id, 1);

    assert_eq!(attached, Housed::Attached, "it is adopted");
    assert!(challenged(&refused), "{refused:?}");
    assert_eq!(written, [user_message("still there?")], "it runs on");
    let unborne = sessions_logged(&mut harness, Level::Warn);
    let said = unborne.iter().filter(|line| line.contains("adopted with no bearer")).count();
    assert_eq!(said, 1, "{unborne:?}");
    assert!(!logs_hold(&mut harness, "not-a-token"), "nothing Docker answered of the environment is logged");

    Ok(())
}

/// What git's client, run as `command` on a thread of its own outside the engine, came to, the hub and the daemon
/// stepped meanwhile.
fn git_served(harness: &mut Harness<Headless>, daemon: &mut Daemon, mut command: Command) -> process::Output {
    #[allow(clippy::disallowed_methods)] // git's client runs on a native thread of its own, outside the engine.
    let running = thread::spawn(move || command.output());
    waiting::until(BUDGET, || {
        harness.step();
        daemon.pump();

        running.is_finished()
    });
    assert!(running.is_finished(), "git's client finishes within the wait");
    let Ok(Ok(output)) = running.join() else {
        panic!("git's client runs");
    };

    output
}

#[test]
fn git_s_client_answers_the_sessions_challenge_with_a_session_s_bearer_and_a_stranger_s_is_refused()
-> Result<(), Unheard> {
    // Catches the sessions challenging in a scheme git's client does not answer, so a session's git, holding its bearer
    // as the password of its remote, never reaches the repository; and a `Basic` password let in that is no bearer the
    // sessions hold (ADR-0057).
    if !has_git() {
        return Ok(());
    }
    let mut daemon = Daemon::new("git");
    let mut harness = hub(&daemon, daemon.sessions(4, 3600))?;
    open(&mut harness, &mut daemon, "git")?;
    let bearer = bearer_of(&daemon, &daemon.claude(0));
    let port = bound(&mut harness, |stack: &ContainerStack| stack.serving.port());
    let repository = harness.root::<Git>();
    waiting::until(BUDGET, || {
        harness.step();
        daemon.pump();

        harness.state(repository).is_ok_and(|git| git.readiness() != Readiness::Making)
    });
    let remote = |password: &str| format!("http://session:{password}@127.0.0.1:{port}/git");
    let listing = git(daemon.dir.root(), &["ls-remote", &remote(&bearer)]);
    let impostor = git(daemon.dir.root(), &["ls-remote", &remote(&"5a".repeat(16))]);

    let listed = git_served(&mut harness, &mut daemon, listing);
    let refused = git_served(&mut harness, &mut daemon, impostor);

    assert!(listed.status.success(), "the session's git is let in: {}", String::from_utf8_lossy(&listed.stderr));
    assert!(!refused.status.success(), "a password that is no bearer held is refused");
    let why = String::from_utf8_lossy(&refused.stderr);
    assert!(why.contains("Authentication failed"), "git is told its credentials are refused: {why}");

    Ok(())
}

#[test]
fn a_session_s_call_reaches_its_tool_as_that_session_s_and_a_session_tool_refuses_it() -> Result<(), Unheard> {
    // Catches the session `Sessions` names for a bearer not handed on to `Mcp`, or `Mcp` forwarding a call on the
    // sessions' port as the owner's or another session's, so a session could mint a trusted engine or drive another
    // session; and a session's call of a session tool carried out (ADR-0057).
    let mut daemon = Daemon::new("caller");
    let mut harness = hub(&daemon, daemon.sessions(4, 3600))?;
    let session = open(&mut harness, &mut daemon, "caller")?;
    let authorization = authorization_of(&daemon, &daemon.claude(0));
    let (mcp, worker) = (harness.root::<Mcp>(), harness.protocol::<Tooling>());
    let offering = harness.ask(mcp, &Offer { tools: vec![sheet()], worker })?;
    assert_eq!(harness.answer(offering)?, Answered::Yes(Offered::Yes));

    let calling = sent(&mut harness, rpc("tools/call", Some("nothing"), r#""name":"nothing","#, Some(&authorization)));
    let call = harness.asked::<Call>()?;
    let named = call.request.caller;
    harness.reply(call, &Called::Refused(text!("heard")))?;
    let called = heard_by(&mut harness, &mut daemon, calling);
    let fields = r#""name":"list_sessions","arguments":{},"#;
    let refused =
        routed(&mut harness, &mut daemon, rpc("tools/call", Some("list_sessions"), fields, Some(&authorization)));

    assert_eq!(named, By::Session { session });
    assert!(called.body.contains("heard"), "{called:?}");
    assert!(refused.body.contains("\"isError\":true"), "{refused:?}");
    assert!(refused.body.contains("the session tools are the owner's"), "{refused:?}");

    Ok(())
}

#[test]
fn an_interrupt_is_written_as_claude_s_control_request_and_an_archive_leaves_no_container() -> Result<(), Unheard> {
    // Catches an interrupt written as a user's message, which Claude would read as text, and an archive that leaves
    // the container running or the session still resumable.
    let mut daemon = Daemon::new("interrupt");
    let mut harness = hub(&daemon, daemon.sessions(4, 3600))?;
    let session = open(&mut harness, &mut daemon, "interrupt")?;
    let id = daemon.claude(0);
    say(&mut harness, &mut daemon, session, "count to a million")?;
    daemon.emit(&id, &turn_lines("")[0]);
    order(&mut harness, &Order::Interrupt(Interrupt { session }))?;
    until(&mut harness, &mut daemon, |caller, _| !caller.interrupted.is_empty());
    let Some(Interrupted::Sent { number }) = caller(&mut harness)?.interrupted.first().cloned() else {
        panic!("the interrupt is sent");
    };
    let written = stdin(&mut harness, &mut daemon, &id, 2);
    let expected = format!(
        r#"{{"type":"control_request","request_id":"interrupt-{number}","request":{{"subtype":"interrupt"}}}}"#
    );
    assert_eq!(written[1], expected);

    order(&mut harness, &Order::Archive(Archive { session }))?;
    until(&mut harness, &mut daemon, |caller, _| !caller.archived.is_empty());
    assert_eq!(caller(&mut harness)?.archived, [Archived::Done]);
    assert!(daemon.containers.is_empty(), "no container of it is left");
    let before = caller(&mut harness)?.said.len();
    order(&mut harness, &Order::Say(Say { session, text: text!("hello?") }))?;
    until(&mut harness, &mut daemon, |caller, _| caller.said.len() > before);
    assert_eq!(caller(&mut harness)?.said.last(), Some(&Said::Refused(Refusal::Archived)));

    Ok(())
}

#[test]
fn a_hub_that_starts_again_reattaches_to_a_running_session_reads_only_what_it_missed_and_reports_strays()
-> Result<(), Unheard> {
    // Catches a restarted hub that loses its sessions, records again what its transcript held, misses what the
    // container wrote while it was away, or removes a container it has no record of.
    let mut daemon = Daemon::new("reconcile");
    let settings = daemon.sessions(4, 3600);
    let mut harness = hub(&daemon, settings.clone())?;
    let session = open(&mut harness, &mut daemon, "kept")?;
    let id = daemon.claude(0);
    let hello = say(&mut harness, &mut daemon, session, "hello")?;
    // A line is taken before its container's stdin is attached, and written once it is: Claude reads it first.
    stdin(&mut harness, &mut daemon, &id, 1);
    answer_turn(&mut daemon, &id, "before");
    transcript_with(&mut harness, &mut daemon, session, 3)?;
    let file = daemon.saved("sessions/1/transcript");
    // Whether the record after these entries has landed or not, it names the container, so the next hub finds it. The
    // last entry is the last of the three lines of Claude's turn, which follow the line that began it.
    until(&mut harness, &mut daemon, |_, _| Transcript::read(&fs::read(&file).unwrap_or_default()).last() == hello + 3);
    drop(harness);
    daemon.connections.clear();

    answer_turn(&mut daemon, &id, "while the hub was away");
    let stray = Container {
        name: String::from("someone-elses"),
        body: String::new(),
        started: true,
        running: true,
        code: 0,
        output: Vec::new(),
        stdin: Vec::new(),
    };
    daemon.containers.insert(format!("{:064x}", 99), stray);
    let mut harness = hub(&daemon, settings)?;
    let entries = transcript_with(&mut harness, &mut daemon, session, 6)?;

    assert_eq!(claude_events(&entries), 6, "each event once, the missed ones after the others: {entries:?}");
    let numbers: Vec<u64> = entries.iter().map(|numbered| numbered.number).collect();
    assert_eq!(numbers, (1..=9).collect::<Vec<u64>>());
    order(&mut harness, &Order::List(ListSessions::all()))?;
    until(&mut harness, &mut daemon, |caller, _| !caller.listed.is_empty());
    let listed = caller(&mut harness)?.listed.last().cloned();
    assert_eq!(listed.map(|listed| listed.strays), Some(vec![text!("someone-elses")]));
    assert!(daemon.containers.contains_key(&format!("{:064x}", 99)), "a stray is never removed");
    say(&mut harness, &mut daemon, session, "still there?")?;
    let written = stdin(&mut harness, &mut daemon, &id, 2);
    assert_eq!(written[1], r#"{"type":"user","message":{"role":"user","content":"still there?"}}"#);

    Ok(())
}

/// The bytes of the sessions' index and of `session`'s record and transcript on the disk, each empty when missing.
fn saved_bytes(daemon: &Daemon, session: u32) -> [Vec<u8>; 3] {
    let files = [
        String::from("sessions/index"),
        format!("sessions/{session}/record"),
        format!("sessions/{session}/transcript"),
    ];

    files.map(|file| fs::read(daemon.saved(&file)).unwrap_or_default())
}

#[test]
fn a_hub_that_starts_again_and_cannot_list_its_containers_fails_and_leaves_every_record_as_it_was()
-> Result<(), Unheard> {
    // Catches a list Docker failed read as no containers: each recorded session noted lost and its record saying it
    // stopped, while its container still runs, for the next hub to report as a stray.
    let mut daemon = Daemon::new("unlisted");
    let settings = daemon.sessions(4, 3600);
    let mut harness = hub(&daemon, settings.clone())?;
    let session = open(&mut harness, &mut daemon, "kept")?;
    let id = daemon.claude(0);
    say(&mut harness, &mut daemon, session, "hello")?;
    answer_turn(&mut daemon, &id, "before");
    transcript_with(&mut harness, &mut daemon, session, 3)?;
    until(&mut harness, &mut daemon, |_, daemon| matches!(kept(daemon, session), Some(Standing::Awake { run: 1, .. })));
    drop(harness);
    daemon.connections.clear();

    let before = saved_bytes(&daemon, session);
    daemon.lists = Lists::Failing;
    let mut harness = hub(&daemon, settings)?;
    let mut lifecycle = harness.host().engine().lifecycle();
    waiting::until(BUDGET, || {
        harness.step();
        daemon.pump();
        lifecycle = harness.host().engine().lifecycle();

        matches!(lifecycle, Lifecycle::Stopped(_) | Lifecycle::Unbooted(_))
    });
    let Lifecycle::Stopped(Halted::Failed(_, fault)) = lifecycle else {
        panic!("the hub stops as its sessions failed: {lifecycle:?}");
    };
    assert_eq!(fault.read::<Unfound>(&mut Budget::new(64)), Ok(Some(Unfound::Unlisted)));
    drop(harness);

    assert_eq!(saved_bytes(&daemon, session), before, "every record and transcript is as it was");
    assert!(daemon.running(&id), "the session's container still runs");

    Ok(())
}

/// Every session listed, the newest first, by number, with its name and state.
fn listed(harness: &mut Harness<Headless>, daemon: &mut Daemon) -> Result<Vec<(u32, Str, State)>, Unheard> {
    let before = caller(harness)?.listed.len();
    order(harness, &Order::List(ListSessions::all()))?;
    until(harness, daemon, |caller, _| caller.listed.len() > before);
    let listed = caller(harness)?.listed.last().cloned().map(|listed| listed.sessions).unwrap_or_default();

    Ok(listed.into_iter().map(|session| (session.session, session.name, session.state)).collect())
}

/// Where the record of `session` says it stood, once it is there.
fn kept(daemon: &Daemon, session: u32) -> Option<Standing> {
    let bytes = fs::read(daemon.saved(&format!("sessions/{session}/record"))).ok()?;

    from_bytes::<Record>(&bytes, &mut Budget::new(4096)).ok().map(|record| record.kept)
}

/// The sessions' index as `Files` keeps it, once it is there.
fn index(daemon: &Daemon) -> Vec<u32> {
    let bytes = fs::read(daemon.saved("sessions/index")).unwrap_or_default();

    from_bytes::<Index>(&bytes, &mut Budget::new(4096)).map(|index| index.sessions).unwrap_or_default()
}

#[test]
fn a_hub_that_starts_again_reads_its_sessions_back_through_files_by_the_index_with_the_same_numbers()
-> Result<(), Unheard> {
    // Catches an index not written as a session is added, or not read back, so a restarted hub loses its sessions or
    // numbers a new one over an old; an archived session left out as the hub reads its sessions back, so it no longer
    // reads; a record or transcript read from the wrong file; a container run before a
    // session's own, as the step that gave a home to its user once was; a session's volumes named apart from its
    // session's, which no later container would find; and a cargo home made per session, not shared.
    let mut daemon = Daemon::new("index");
    let settings = daemon.sessions(4, 3600);
    let mut harness = hub(&daemon, settings.clone())?;
    let first = open(&mut harness, &mut daemon, "first")?;
    let second = open(&mut harness, &mut daemon, "second")?;
    order(&mut harness, &Order::Archive(Archive { session: second }))?;
    until(&mut harness, &mut daemon, |caller, _| !caller.archived.is_empty());
    let hello = say(&mut harness, &mut daemon, first, "hello")?;
    until(&mut harness, &mut daemon, |_, daemon| index(daemon) == [1, 2]);
    until(&mut harness, &mut daemon, |_, daemon| kept(daemon, second) == Some(Standing::Archived));
    let file = daemon.saved("sessions/1/transcript");
    // A line is taken once noted and lands later: the hub stops only once the transcript on disk holds it.
    until(&mut harness, &mut daemon, |_, _| Transcript::read(&fs::read(&file).unwrap_or_default()).last() == hello);
    drop(harness);
    daemon.connections.clear();

    let mut harness = hub(&daemon, settings)?;
    // A list is answered at once, before the sessions are read back: it is asked again until they are.
    let mut sessions = Vec::new();
    waiting::until(BUDGET, || {
        sessions = listed(&mut harness, &mut daemon).unwrap_or_default();

        sessions.len() == 2
    });
    let names: Vec<(u32, Str)> = sessions.iter().map(|(number, name, _)| (*number, name.clone())).collect();
    assert_eq!(names, [(2, text!("second")), (1, text!("first"))]);
    assert_eq!(sessions[0].2, State::Archived);
    let archived = read(&mut harness, &mut daemon, second, 0)?;
    assert!(!archived.is_empty(), "an archived session reads with no container");
    let number = say(&mut harness, &mut daemon, first, "again")?;
    assert_eq!(number, hello + 1, "the transcript goes on from its last number");
    let third = open(&mut harness, &mut daemon, "third")?;
    assert_eq!(third, 3, "a new session is numbered after every one read back");
    until(&mut harness, &mut daemon, |_, daemon| index(daemon) == [1, 2, 3]);

    let volumes: Vec<&String> = daemon.volumes.keys().collect();
    let expected = [
        "aethereal-cargo-test",
        "aethereal-session-test-1",
        "aethereal-session-test-1-target",
        "aethereal-session-test-2",
        "aethereal-session-test-2-target",
        "aethereal-session-test-3",
        "aethereal-session-test-3-target",
    ];
    assert_eq!(volumes, expected, "each session's own volumes, and one cargo home they share");
    let names = [
        "aethereal-session-test-1-1-bootstrap",
        "aethereal-session-test-1-1",
        "aethereal-session-test-2-1-bootstrap",
        "aethereal-session-test-2-1",
        "aethereal-session-test-3-1-bootstrap",
        "aethereal-session-test-3-1",
    ];
    assert_eq!(daemon.names, names, "every container made is a session's, its bootstrap's first: none runs as root");
    let body = daemon.body(&daemon.claude(0));
    assert!(body.contains(r#""Type":"volume","Source":"aethereal-session-test-1""#), "{body}");
    assert!(daemon.volumes.values().all(|body| body.contains(r#""aethereal.test":"1""#)));

    Ok(())
}

#[test]
fn with_no_index_there_are_no_sessions_whatever_else_save_holds() -> Result<(), Unheard> {
    // Catches a hub that finds its sessions by what lies in `Save` rather than by the index, which `Files` does not
    // list, and one that fails to start when there is no index, as on its first run.
    let mut daemon = Daemon::new("no-index");
    let record = Record {
        name: text!("orphan"),
        conversation: Conversation::Unbegun,
        runs: 1,
        kept: Standing::Hibernating,
        effort: None,
    };
    let Ok(bytes) = to_bytes(&record) else {
        panic!("a record encodes");
    };
    let orphan = daemon.saved("sessions/1/record");
    let written = orphan.parent().map(fs::create_dir_all).transpose().and_then(|_| fs::write(&orphan, bytes));
    assert!(written.is_ok(), "the test writes a record no index lists");
    let mut harness = hub(&daemon, daemon.sessions(4, 3600))?;

    // A new session is answered only once the sessions are read back, so the list after it shows what was read.
    let session = open(&mut harness, &mut daemon, "fresh")?;
    assert_eq!(session, 1);
    let names: Vec<Str> = listed(&mut harness, &mut daemon)?.into_iter().map(|(_, name, _)| name).collect();
    assert_eq!(names, ["fresh"], "no session is read without the index");
    until(&mut harness, &mut daemon, |_, daemon| index(daemon) == [1]);

    Ok(())
}

#[test]
fn a_list_shows_the_sessions_asked_for_the_newest_first_a_page_at_a_time() -> Result<(), Unheard> {
    // Catches archived sessions listed when none are asked for, or not when they are; one hibernating listed as awake;
    // the oldest listed first, so what is being worked on is left out; and a page that repeats or passes over a
    // session, or counts wrongly how many are left.
    let mut daemon = Daemon::new("list-page");
    let standings = [Standing::Hibernating, Standing::Archived, Standing::Hibernating, Standing::Hibernating];
    let mut files = vec![(daemon.saved("sessions/index"), to_bytes(&Index { sessions: vec![1, 2, 3, 4] })?)];
    for (number, kept) in (1..).zip(standings) {
        let conversation = Conversation::Unbegun;
        let record = Record { name: text!("kept"), conversation, runs: 1, kept, effort: None };
        files.push((daemon.saved(&format!("sessions/{number}/record")), to_bytes(&record)?));
    }
    for (file, bytes) in files {
        let written = file.parent().map(fs::create_dir_all).transpose().and_then(|_| fs::write(&file, bytes));
        assert!(written.is_ok(), "the test writes what a hub before left");
    }
    let mut harness = hub(&daemon, daemon.sessions(4, 3600))?;
    // Answered only once the sessions are read back.
    assert_eq!(open(&mut harness, &mut daemon, "fresh")?, 5);

    let mut list = |list: ListSessions| -> Result<(Vec<u32>, u32), Unheard> {
        let before = caller(&mut harness)?.listed.len();
        order(&mut harness, &Order::List(list))?;
        until(&mut harness, &mut daemon, |caller, _| caller.listed.len() > before);
        let Some(listed) = caller(&mut harness)?.listed.last().cloned() else {
            panic!("the list is answered");
        };

        Ok((listed.sessions.iter().map(|row| row.session).collect(), listed.omitted))
    };
    let show = |show| ListSessions { show: Some(show), ..ListSessions::default() };

    assert_eq!(list(ListSessions::default())?, (vec![5, 4, 3, 1], 0));
    assert_eq!(list(show(SessionsShown::Awake))?, (vec![5], 0));
    assert_eq!(list(show(SessionsShown::Archived))?, (vec![2], 0));
    assert_eq!(list(ListSessions::all())?, (vec![5, 4, 3, 2, 1], 0));
    let page = |skip| ListSessions { limit: Some(2), skip: Some(skip), show: None };
    assert_eq!(list(page(0))?, (vec![5, 4], 2));
    assert_eq!(list(page(2))?, (vec![3, 1], 0));
    assert_eq!(list(page(9))?, (vec![], 0));

    Ok(())
}

/// Steps the hub and the fake daemon until `done` holds of what the hub's [`Keeper`] has kept.
fn until_kept(harness: &mut Harness<Headless>, daemon: &mut Daemon, done: impl Fn(&[Kept]) -> bool) {
    let keeper = harness.root::<Keeper>();
    waiting::until(BUDGET, || {
        harness.step();
        daemon.pump();

        harness.state(keeper).is_ok_and(|state| done(&state.kept))
    });
}

/// The test's path `path`, which conforms.
fn checked(path: &str) -> FilePath {
    let Ok(path) = FilePath::parse(path) else {
        panic!("the test's path conforms");
    };

    path
}

#[test]
fn a_transcript_s_append_is_answered_before_its_record_is_written_and_one_write_runs_at_a_time() -> Result<(), Unheard>
{
    // Catches the record's write sent beside the transcript's append, which `Files` may land first, so a crash leaves
    // a record ahead of its transcript; and two appends to one transcript in flight at once, which may land out of
    // order.
    let mut daemon = Daemon::new("order");
    let program = Headless::program()
        .with_engine(engine())
        .root::<Tcp>()
        .root_with::<Http>(HttpSettings::default())
        .root::<Mcp>()
        .root_with::<Store>(daemon.store())
        .root_by::<KeptFiles>(KeeperSettings { roots: daemon.files(), withhold: Withhold::Nothing, append_millis: 50 })
        .root_with::<Docker>(daemon.docker())
        .root_with::<Sessions>(daemon.sessions(4, 3600))
        .root::<Caller>();
    let mut harness = Harness::of(program)?;
    let session = open(&mut harness, &mut daemon, "ordered")?;
    let id = daemon.claude(0);
    let (keeper, transcript) = (harness.root::<Keeper>(), checked("sessions/1/transcript"));
    say(&mut harness, &mut daemon, session, "one")?;
    // The first append finishes before the next line is said, so that line is a second append rather than one batched
    // beside the first.
    let appended = Kept::Done { path: transcript.clone() };
    until_kept(&mut harness, &mut daemon, |kept| kept.contains(&appended));
    let two = say(&mut harness, &mut daemon, session, "two")?;
    answer_turn(&mut daemon, &id, "three");
    let file = daemon.saved("sessions/1/transcript");
    // The last entry is the last of the three lines of Claude's turn, which follow the line that began it.
    until(&mut harness, &mut daemon, |_, _| Transcript::read(&fs::read(&file).unwrap_or_default()).last() == two + 3);
    let record = daemon.saved("sessions/1/record");
    let recorded = Kept::Done { path: checked("sessions/1/record") };
    until_kept(&mut harness, &mut daemon, |kept| kept.last() == Some(&recorded));

    let kept = harness.state(keeper)?.kept.clone();
    let mut running = 0_u32;
    for end in &kept {
        match end {
            Kept::Begun { path } => {
                assert_eq!(running, 0, "nothing else runs as `{path}` begins: {kept:?}");
                running += 1;
            }
            Kept::Done { .. } => running = running.saturating_sub(1),
        }
    }
    let begun = Kept::Begun { path: transcript };
    let appends = kept.iter().filter(|end| **end == begun).count();
    assert!(appends >= 2, "the transcript was appended to at least twice: {kept:?}");
    assert!(record.exists());

    Ok(())
}

/// What a [`Keeper`] keeps from landing, told by what a write holds.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.sessions.withhold")]
enum Withhold {
    /// Nothing: every write lands.
    #[default]
    Nothing,
    /// A record saying the session's run `run` runs is begun and never answered, so no write after it is sent.
    StallRunning { run: u32 },
    /// A record saying the session's run `run` runs is refused, and each write after it lands.
    RefuseRunning { run: u32 },
    /// An append whose first entry notes that the run `run` started is begun and never answered.
    StallStarted { run: u32 },
}

/// What becomes of one write a [`Keeper`] is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    /// It is written.
    Lands,
    /// It is begun and never answered.
    Stalled,
    /// It is answered failed, and nothing is written.
    Refused,
}

impl Withhold {
    /// What becomes of `bytes` written whole.
    fn whole(self, bytes: &[u8]) -> Fate {
        let standing = from_bytes::<Record>(bytes, &mut Budget::new(4096)).map(|record| record.kept);
        let Ok(Standing::Awake { run: running, .. }) = standing else {
            return Fate::Lands;
        };

        match self {
            Self::StallRunning { run } if run == running => Fate::Stalled,
            Self::RefuseRunning { run } if run == running => Fate::Refused,
            Self::Nothing | Self::StallRunning { .. } | Self::RefuseRunning { .. } | Self::StallStarted { .. } => {
                Fate::Lands
            }
        }
    }

    /// What becomes of `bytes` appended.
    fn appended(self, bytes: &[u8]) -> Fate {
        let Self::StallStarted { run } = self else {
            return Fate::Lands;
        };
        let first = Transcript::read(bytes).after(0, 1);
        if noted(&first, run) > 0 {
            return Fate::Stalled;
        }

        Fate::Lands
    }
}

/// How a [`Keeper`] keeps the saves: the directories of the native host's mount it stands before, what it keeps from
/// landing in them, and how long after an append has landed it is answered.
#[derive(Debug, Default, Plain)]
#[kind(name = "aether.test.sessions.keeper_settings")]
#[settings]
struct KeeperSettings {
    roots: FileRoots,
    withhold: Withhold,
    append_millis: u64,
}

/// What a [`Keeper`] is made from.
#[derive(Debug, Bound)]
#[kind(name = "aether.test.sessions.keeper_config")]
struct KeeperConfig {
    directories: ActorRef<DirectoriesMount>,
    withhold: Withhold,
    append_millis: u64,
}

/// One end of a write of a save whole or at its end, in the order the [`Keeper`] saw them.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Kept {
    /// It was asked.
    Begun { path: FilePath },
    /// It was answered.
    Done { path: FilePath },
}

/// The mount of the saves, which stands before the native host's: it hands each request on to it and answers what it
/// answered, but for a write its settings keep from landing, and an append, which it answers only some time after it
/// has landed, so a writer that does not wait for it sends the next meanwhile. It keeps what became of every write.
#[derive(Bound)]
#[kind(name = "aether.test.sessions.keeper")]
struct Keeper {
    directories: ActorRef<DirectoriesMount>,
    withhold: Withhold,
    append_millis: u64,
    kept: Vec<Kept>,
    /// The writes it never answers.
    stalled: Vec<Held<FileWritten>>,
}

/// What a [`Keeper`] keeps for a read it handed on, and in the kinds below for each other request that changes
/// nothing or removes a file.
#[derive(Bound)]
#[kind(name = "aether.test.sessions.passing_read")]
struct PassingRead(Held<FileRead>);

#[derive(Bound)]
#[kind(name = "aether.test.sessions.passing_range")]
struct PassingRange(Held<RangeRead>);

#[derive(Bound)]
#[kind(name = "aether.test.sessions.passing_stat")]
struct PassingStat(Held<FileStat>);

#[derive(Bound)]
#[kind(name = "aether.test.sessions.passing_removal")]
struct PassingRemoval(Held<FileRemoved>);

#[derive(Bound)]
#[kind(name = "aether.test.sessions.passing_list")]
struct PassingList(Held<FilesListed>);

#[derive(Bound)]
#[kind(name = "aether.test.sessions.passing_entries")]
struct PassingEntries(Held<EntriesListed>);

/// What a [`Keeper`] keeps for a write it handed on, or for one that has landed and is still to be answered.
#[derive(Bound)]
#[kind(name = "aether.test.sessions.passing_write")]
struct PassingWrite {
    held: Held<FileWritten>,
    of: Passing,
}

/// What a [`Keeper`] hands on that is answered as written.
#[derive(Debug, Bound)]
enum Passing {
    /// A write of the whole file at `path`.
    Whole { path: FilePath },
    /// An append to the file at `path`.
    Append { path: FilePath },
    /// A step of a staged write.
    Staged,
}

/// What a [`Keeper`] keeps for an append that has landed, while it waits to answer it.
#[derive(Bound)]
#[kind(name = "aether.test.sessions.answering_append")]
struct AnsweringAppend {
    held: Held<FileWritten>,
    path: FilePath,
    written: FileWritten,
}

#[actor(depends(DirectoriesMount))]
impl Keeper {
    fn begin(config: KeeperConfig) -> Result<Self, Fault> {
        let KeeperConfig { directories, withhold, append_millis } = config;

        Ok(Self { directories, withhold, append_millis, kept: Vec::new(), stalled: Vec::new() })
    }

    #[request]
    fn read(&mut self, read: ReadFile, turn: &mut Turn<'_, Self>) -> Result<Later<FileRead>, Fault> {
        let (held, later) = turn.hold();
        turn.to(self.directories).ask(&read, &PassingRead(held))?;

        Ok(later)
    }

    #[request]
    fn read_range(&mut self, read: ReadRange, turn: &mut Turn<'_, Self>) -> Result<Later<RangeRead>, Fault> {
        let (held, later) = turn.hold();
        turn.to(self.directories).ask(&read, &PassingRange(held))?;

        Ok(later)
    }

    #[request]
    fn stat(&mut self, stat: StatFile, turn: &mut Turn<'_, Self>) -> Result<Later<FileStat>, Fault> {
        let (held, later) = turn.hold();
        turn.to(self.directories).ask(&stat, &PassingStat(held))?;

        Ok(later)
    }

    #[request]
    fn write(&mut self, write: WriteFile, turn: &mut Turn<'_, Self>) -> Result<Reply<FileWritten>, Fault> {
        let path = write.path.clone();
        self.kept.push(Kept::Begun { path: path.clone() });
        let bytes = turn.read(&write.bytes);
        let (fate, of) = match write.how {
            Writes::Whole => (self.withhold.whole(bytes), Passing::Whole { path }),
            Writes::Append => (self.withhold.appended(bytes), Passing::Append { path }),
        };
        if fate == Fate::Refused {
            return Ok(Reply::Now(FileWritten::Failed));
        }
        let (held, later) = turn.hold();
        if fate == Fate::Stalled {
            self.stalled.push(held);
            return Ok(Reply::Later(later));
        }
        turn.to(self.directories).ask(&write, &PassingWrite { held, of })?;

        Ok(Reply::Later(later))
    }

    #[request]
    fn remove(&mut self, remove: RemoveFile, turn: &mut Turn<'_, Self>) -> Result<Later<FileRemoved>, Fault> {
        let (held, later) = turn.hold();
        turn.to(self.directories).ask(&remove, &PassingRemoval(held))?;

        Ok(later)
    }

    #[request]
    fn list(&mut self, list: ListFiles, turn: &mut Turn<'_, Self>) -> Result<Later<FilesListed>, Fault> {
        let (held, later) = turn.hold();
        turn.to(self.directories).ask(&list, &PassingList(held))?;

        Ok(later)
    }

    #[request]
    fn list_entries(&mut self, list: ListEntries, turn: &mut Turn<'_, Self>) -> Result<Later<EntriesListed>, Fault> {
        let (held, later) = turn.hold();
        turn.to(self.directories).ask(&list, &PassingEntries(held))?;

        Ok(later)
    }

    #[request]
    fn open_staged(&mut self, open: MountOpenStaged, turn: &mut Turn<'_, Self>) -> Result<Later<FileWritten>, Fault> {
        let (held, later) = turn.hold();
        turn.to(self.directories).ask(&open, &PassingWrite { held, of: Passing::Staged })?;

        Ok(later)
    }

    #[request]
    fn write_staged(&mut self, part: MountWriteStaged, turn: &mut Turn<'_, Self>) -> Result<Later<FileWritten>, Fault> {
        let (held, later) = turn.hold();
        turn.to(self.directories).ask(&part, &PassingWrite { held, of: Passing::Staged })?;

        Ok(later)
    }

    #[request]
    fn commit_staged(
        &mut self,
        commit: MountCommitStaged,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<FileWritten>, Fault> {
        let (held, later) = turn.hold();
        turn.to(self.directories).ask(&commit, &PassingWrite { held, of: Passing::Staged })?;

        Ok(later)
    }

    #[request]
    fn discard_staged(
        &mut self,
        discard: MountDiscardStaged,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Later<FileWritten>, Fault> {
        let (held, later) = turn.hold();
        turn.to(self.directories).ask(&discard, &PassingWrite { held, of: Passing::Staged })?;

        Ok(later)
    }

    #[answer]
    fn was_read(
        &mut self,
        (answered, PassingRead(held)): (Answered<FileRead>, PassingRead),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.answer(held, &answer_or(answered, FileRead::Failed))?;

        Ok(())
    }

    #[answer]
    fn was_read_range(
        &mut self,
        (answered, PassingRange(held)): (Answered<RangeRead>, PassingRange),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.answer(held, &answer_or(answered, RangeRead::Failed))?;

        Ok(())
    }

    #[answer]
    fn was_stated(
        &mut self,
        (answered, PassingStat(held)): (Answered<FileStat>, PassingStat),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.answer(held, &answer_or(answered, FileStat::Failed))?;

        Ok(())
    }

    #[answer]
    fn was_removed(
        &mut self,
        (answered, PassingRemoval(held)): (Answered<FileRemoved>, PassingRemoval),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.answer(held, &answer_or(answered, FileRemoved::Failed))?;

        Ok(())
    }

    #[answer]
    fn was_listed(
        &mut self,
        (answered, PassingList(held)): (Answered<FilesListed>, PassingList),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.answer(held, &answer_or(answered, FilesListed::Failed))?;

        Ok(())
    }

    #[answer]
    fn were_entries_listed(
        &mut self,
        (answered, PassingEntries(held)): (Answered<EntriesListed>, PassingEntries),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        turn.answer(held, &answer_or(answered, EntriesListed::Failed))?;

        Ok(())
    }

    #[answer]
    fn was_written(
        &mut self,
        (answered, PassingWrite { held, of }): (Answered<FileWritten>, PassingWrite),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let written = answer_or(answered, FileWritten::Failed);
        match of {
            Passing::Whole { path } => {
                self.kept.push(Kept::Done { path });
                turn.answer(held, &written)?;
            }
            Passing::Append { path } => {
                let until = turn.now() + Duration::from_millis(self.append_millis);
                turn.run(&Sleep { until }, &AnsweringAppend { held, path, written })?;
            }
            Passing::Staged => {
                turn.answer(held, &written)?;
            }
        }

        Ok(())
    }

    #[answer]
    fn has_waited(
        &mut self,
        (_, AnsweringAppend { held, path, written }): (Answered<Slept>, AnsweringAppend),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.kept.push(Kept::Done { path });
        turn.answer(held, &written)?;

        Ok(())
    }
}

/// What the native host's mount answered, or `failed` when it answered nothing.
fn answer_or<A>(answered: Answered<A>, failed: A) -> A {
    match answered {
        Answered::Yes(answer) => answer,
        Answered::No(_) => failed,
    }
}

/// Bootstraps `Files` with its saves mounted through a [`Keeper`], and every other mount on the native host's mount
/// alone.
struct KeptFiles;

impl Boot<Headless> for KeptFiles {
    type Root = Files;
    const SECTION: &'static str = "files";
    type Settings = KeeperSettings;
    type Needs = ();
    type Provides = ();

    async fn bootstrap(
        settings: KeeperSettings,
        (): (),
        cx: &mut Bootstrapping<'_, Headless, Files>,
    ) -> Result<(), Unbuilt> {
        let KeeperSettings { roots, withhold, append_millis } = settings;
        let config = DirectoriesConfig::new(&roots, cx.blob_bytes());
        let directories = cx.begin_beside::<DirectoriesMount>(&(), config)?;
        let keeper = cx.begin_beside::<Keeper>(&(), KeeperConfig { directories, withhold, append_millis })?;
        let mounts = vec![
            RegisterMount::of::<Assets>(MountCapabilities::READ_ONLY, directories.protocol()),
            RegisterMount::of::<Save>(MountCapabilities::WRITTEN, keeper.protocol()),
            RegisterMount::of::<Code>(MountCapabilities::LISTED, directories.protocol()),
            RegisterMount::of::<Cache>(MountCapabilities::WRITTEN, directories.protocol()),
        ];
        cx.begin(&(), FilesConfig::new(mounts))?;

        Ok(())
    }
}

/// Where a hub is killed as it starts a session's second container: each point between its record saying the run
/// starts, the run's container made and started, the run's first entries landing, and its record saying it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kill {
    /// The record says the run starts, and Docker, asked to make its container, never answers.
    Creating,
    /// The record says the run starts, and Docker made its container and, asked to start it, never answers.
    Launching,
    /// The record says the run starts, the container runs, and nothing of the run has landed.
    Started,
    /// The record says the run starts, and the run's first entries have landed, with a turn of Claude's.
    Appended,
    /// The record says the container runs, and nothing of the run is in the transcript.
    Recorded,
}

impl Kill {
    /// What the fake daemon takes and never answers.
    const fn hold(self) -> Hold {
        match self {
            Self::Creating => Hold::Create,
            Self::Launching => Hold::Start,
            Self::Started | Self::Appended | Self::Recorded => Hold::Nothing,
        }
    }

    /// What the hub's storage keeps from landing.
    const fn withhold(self) -> Withhold {
        match self {
            Self::Creating => Withhold::Nothing,
            Self::Launching | Self::Started => Withhold::StallRunning { run: 2 },
            Self::Appended => Withhold::RefuseRunning { run: 2 },
            Self::Recorded => Withhold::StallStarted { run: 2 },
        }
    }

    /// Whether the hub has come to this point, as the daemon and the disk show.
    fn reached(self, daemon: &Daemon, session: u32) -> bool {
        match self {
            Self::Creating | Self::Launching => daemon.holds(),
            Self::Started => daemon.claude_runs(1),
            Self::Appended => claude_events(&on_disk(daemon, session)) == 6,
            Self::Recorded => {
                let recorded = matches!(kept(daemon, session), Some(Standing::Awake { run: 2, .. }));

                recorded && daemon.claude_runs(1)
            }
        }
    }

    /// Whether the killed hub left on disk what this point leaves: `record`, and the second run noted started
    /// `started` times.
    fn left(self, record: Option<&Standing>, started: usize) -> bool {
        let starting = record == Some(&Standing::Starting { run: 2 });
        let running = matches!(record, Some(Standing::Awake { run: 2, .. }));
        match self {
            Self::Creating | Self::Launching | Self::Started => starting && started == 0,
            Self::Appended => starting && started == 1,
            Self::Recorded => running && started == 0,
        }
    }
}

/// The entries of `session`'s transcript on disk.
fn on_disk(daemon: &Daemon, session: u32) -> Vec<Numbered> {
    let bytes = fs::read(daemon.saved(&format!("sessions/{session}/transcript"))).unwrap_or_default();

    Transcript::read(&bytes).after(0, usize::MAX)
}

/// How many of `entries` note that the run `run` started.
fn noted(entries: &[Numbered], run: u32) -> usize {
    entries
        .iter()
        .filter(|numbered| matches!(numbered.entry, Entry::Hub(Note::Started { run: started, .. }) if started == run))
        .count()
}

/// The text of each of Claude's messages in `entries`, in order.
fn messages(entries: &[Numbered]) -> Vec<String> {
    let texts = entries.iter().filter_map(|numbered| match &numbered.entry {
        Entry::Claude(json) => json.as_str().split(r#""text":""#).nth(1)?.split('"').next().map(String::from),
        _ => None,
    });

    texts.collect()
}

/// Kills a hub at `kill` as it starts the second container of a session whose first ran a turn and ended, Claude
/// writes a turn in that container while no hub runs, and a hub starts again on what the killed one left: answers it,
/// the fake daemon, and the session's number.
fn killed_at(test: &str, kill: Kill) -> Result<(Harness<Headless>, Daemon, u32), Unheard> {
    let mut daemon = Daemon::new(test);
    let settings = daemon.sessions(4, 3600);
    let mut harness = withholding_hub(&daemon, settings.clone(), kill.withhold())?;
    let session = open(&mut harness, &mut daemon, "killed")?;
    let first = daemon.claude(0);
    say(&mut harness, &mut daemon, session, "hello")?;
    answer_turn(&mut daemon, &first, "before");
    transcript_with(&mut harness, &mut daemon, session, 3)?;
    daemon.stop(&first);
    until_state(&mut harness, &mut daemon, session, State::Hibernating)?;

    daemon.hold = kill.hold();
    say(&mut harness, &mut daemon, session, "again")?;
    if kill == Kill::Appended {
        until(&mut harness, &mut daemon, |_, daemon| daemon.claude_runs(1));
        let second = daemon.claude(1);
        answer_turn(&mut daemon, &second, "during");
    }
    until(&mut harness, &mut daemon, |_, daemon| kill.reached(daemon, session));
    drop(harness);
    daemon.connections.clear();
    daemon.hold = Hold::Nothing;

    let record = kept(&daemon, session);
    let started = noted(&on_disk(&daemon, session), 2);
    assert!(kill.left(record.as_ref(), started), "killed at {kill:?}: {record:?}, run 2 noted started {started} times");
    if daemon.claude_runs(1) {
        let second = daemon.claude(1);
        answer_turn(&mut daemon, &second, "while the hub was away");
    }
    let harness = hub(&daemon, settings)?;

    Ok((harness, daemon, session))
}

/// Waits until the hub has left `session` hibernating, its container lost and its record saying so, and answers its
/// transcript.
fn left_lost(harness: &mut Harness<Headless>, daemon: &mut Daemon, session: u32) -> Result<Vec<Numbered>, Unheard> {
    // The record says the session was lost only once the hub has read its sessions back, before which none is listed.
    until(harness, daemon, |_, daemon| kept(daemon, session) == Some(Standing::Lost));
    until_state(harness, daemon, session, State::Hibernating)?;

    read(harness, daemon, session, 0)
}

/// Kills a hub at `kill`, after which the session's second container runs, and checks that the next hub adopts it:
/// Claude's messages, `said`, each in the transcript once and in order, the run noted started once, and the record
/// saying the container runs.
fn adopts(test: &str, kill: Kill, said: &[&str]) -> Result<(), Unheard> {
    let (mut harness, mut daemon, session) = killed_at(test, kill)?;
    let entries = transcript_with(&mut harness, &mut daemon, session, said.len() * 3)?;

    assert_eq!(messages(&entries), said, "each of Claude's messages once, in order: {entries:?}");
    assert_eq!(noted(&entries, 2), 1, "the second run is noted started once: {entries:?}");
    until(&mut harness, &mut daemon, |_, daemon| matches!(kept(daemon, session), Some(Standing::Awake { run: 2, .. })));

    Ok(())
}

#[test]
fn a_hub_killed_before_docker_makes_a_run_s_container_leaves_a_failed_start_that_wakes_with_no_lost_line()
-> Result<(), Unheard> {
    // Catches a container asked for before the record naming it lands; a hub that starts again and leaves a session
    // whose record says its run starts, of which no container is listed, as it found it, or takes it for lost, so it
    // is shown lost and its next wake tells Claude a turn was cut short in a run where Claude Code never ran; and a
    // session so left that does not wake again.
    let (mut harness, mut daemon, session) = killed_at("kill-creating", Kill::Creating)?;
    // The record says why the start failed only once the hub has read its sessions back and listed their containers.
    let unstarted = |daemon: &Daemon| matches!(kept(daemon, session), Some(Standing::Unstarted { .. }));
    until(&mut harness, &mut daemon, |_, daemon| unstarted(daemon));
    let Some(Standing::Unstarted { unread, why }) = kept(&daemon, session) else {
        panic!("the record says the start failed: {:?}", kept(&daemon, session));
    };

    assert!(unread.is_empty(), "it holds no line, as what waited for the run went with the hub before: {unread:?}");
    assert_eq!(daemon.claudes(), 1, "no Claude Code container of the run is made");
    let listed = row(&mut harness, &mut daemon, session)?;
    let failed = Housed::Unstarted { why: why.clone(), holding: 0 };
    assert_eq!((listed.state, listed.container), (State::Hibernating, failed), "a failed start, not lost");
    let last = notes(&mut harness, &mut daemon, session)?.pop();
    assert_eq!(last, Some(Note::Unstarted { run: 2, why }), "the transcript says the start did not finish");

    let before = said_lines(&mut harness, &mut daemon, session)?;
    say(&mut harness, &mut daemon, session, "next")?;
    until(&mut harness, &mut daemon, |_, daemon| daemon.claudes() == 2);
    let third = daemon.claude(1);
    let written = stdin(&mut harness, &mut daemon, &third, 1);

    assert_eq!(written, [user_message("next")], "no lost line is written before the owner's");
    assert_eq!(said_lines(&mut harness, &mut daemon, session)?, [before, vec![by_caller("next")]].concat());
    let attached = until_housed(&mut harness, &mut daemon, session, &Housed::Attached)?;
    assert_eq!(attached, Housed::Attached, "it wakes as any hibernating session");

    Ok(())
}

#[test]
fn a_hub_killed_before_a_run_s_container_starts_removes_it_and_leaves_its_session_lost() -> Result<(), Unheard> {
    // Catches a container that does not run, found by the name a record of a starting run gives it, left in place, or
    // the session's record saying it stopped while the container is still there.
    let (mut harness, mut daemon, session) = killed_at("kill-launching", Kill::Launching)?;
    let second = daemon.claude(1);
    let entries = left_lost(&mut harness, &mut daemon, session)?;

    assert!(!daemon.containers.contains_key(&second), "the run's container is removed");
    let last = entries.last().map(|numbered| &numbered.entry);
    assert_eq!(last, Some(&Entry::Hub(Note::Stopped { run: 2, why: Ended::Lost })));

    Ok(())
}

#[test]
fn a_hub_killed_once_a_run_s_container_runs_and_before_anything_of_the_run_lands_adopts_it() -> Result<(), Unheard> {
    // Catches a running container whose record says only that its run starts treated as a stray, and one adopted
    // with the transcript still counting the first run's output, which skips the start of the second's.
    adopts("kill-started", Kill::Started, &["before", "while the hub was away"])
}

#[test]
fn a_hub_killed_after_a_run_s_first_entries_and_before_its_record_says_it_runs_adopts_it() -> Result<(), Unheard> {
    // Catches a run noted started twice, or what the transcript already holds of it read again, when the record still
    // says the run starts.
    adopts("kill-appended", Kill::Appended, &["before", "during", "while the hub was away"])
}

#[test]
fn a_hub_killed_after_a_run_s_record_says_it_runs_and_before_its_first_entry_adopts_it() -> Result<(), Unheard> {
    // Catches a container adopted by its record's id with the transcript still counting the first run's output, which
    // skips the start of the second's.
    adopts("kill-recorded", Kill::Recorded, &["before", "while the hub was away"])
}

/// How long the live run waits on Claude: a container's start and a model's turn take far longer than the fake's.
const LIVE_BUDGET: Duration = Duration::from_mins(4);

/// What `check` answers once it answers one, the harness waiting on it under `budget` and its own restored after.
fn within<T>(
    harness: &mut Harness<Headless>,
    budget: Duration,
    check: impl FnMut(&mut Harness<Headless>) -> Result<Option<T>, Unheard>,
) -> Result<T, Unheard> {
    let before = harness.budget();
    harness.set_budget(HarnessBudget::Real(budget));
    let waited = harness.wait_until(check);
    harness.set_budget(before);

    waited
}

/// What a step of the live run found, written for whoever runs it.
#[allow(clippy::print_stderr)] // A run by hand against a real daemon and Claude reports what it saw, for a person.
fn report(step: &str, found: &str) {
    eprintln!("{step}: {found}");
}

/// Removes every container and then every volume that carries the live run's label, and the run's directory, with
/// requests of its own written by hand on Docker's socket, whatever became of the run: nothing the run made outlives
/// it, the home an archive keeps among it.
struct Cleanup {
    label: String,
    root: PathBuf,
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let listed = raw(&listing("containers/json?all=1&", &self.label));
        for id in listed.split(r#""Id":""#).skip(1).filter_map(|rest| rest.get(..64)) {
            raw(&format!("DELETE /v1.44/containers/{id}?force=1&v=1"));
        }
        for name in volumes(&self.label) {
            raw(&format!("DELETE /v1.44/volumes/{name}"));
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// The request that lists from `endpoint`, a path and the start of a query, everything carrying the live run's
/// `label`.
fn listing(endpoint: &str, label: &str) -> String {
    let filters = format!(r#"{{"label":["aethereal.sessions={label}"]}}"#);
    let encoded = filters.bytes().fold(String::new(), |mut encoded, byte| {
        let _ = write!(encoded, "%{byte:02X}");
        encoded
    });

    format!("GET /v1.44/{endpoint}filters={encoded}")
}

/// The names of the volumes carrying the live run's `label`.
fn volumes(label: &str) -> Vec<String> {
    let listed = raw(&listing("volumes?", label));
    let names = listed.split(r#""Name":""#).skip(1).filter_map(|rest| rest.split('"').next());

    names.map(String::from).collect()
}

/// What Docker answers `request`, a method and a target, on its own socket.
fn raw(request: &str) -> String {
    let Ok(mut socket) = UnixStream::connect("/var/run/docker.sock") else {
        return String::new();
    };
    let _ = socket.write_all(format!("{request} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n").as_bytes());
    let mut answer = Vec::new();
    let _ = socket.read_to_end(&mut answer);

    String::from_utf8_lossy(&answer).into_owned()
}

/// The live run's setting `name`, from the environment.
fn live(name: &str) -> Str {
    Str::from_owned(env::var(format!("AETHEREAL_SESSIONS_LIVE_{name}")).unwrap_or_default())
}

/// The live run's hub: `Files` in the run's directory `root`, this machine's daemon, and the sessions on Haiku, as the
/// environment names their image and credential, every container and volume labelled `label`.
fn live_hub(root: &FsPath, label: &str) -> Result<Harness<Headless>, Unheard> {
    let files = FileRoots {
        assets: root.join("assets").display().to_string(),
        save: root.join("save").display().to_string(),
        code: root.join("code").display().to_string(),
        cache: root.join("cache").display().to_string(),
        readers: 2,
    };
    let settings = SessionsSettings {
        credential: live("CREDENTIAL"),
        image: live("IMAGE"),
        model: text!("haiku"),
        hub_url: Str::empty(),
        git_url: Str::empty(),
        label: Str::copy_str(label),
        labels: vec![text!("aethereal.test=1")],
        ..SessionsSettings::default()
    };
    let program = Headless::program()
        .with_engine(engine())
        .root::<Tcp>()
        .root_with::<Http>(HttpSettings::default())
        .root::<Mcp>()
        .root_with::<Store>(StoreSettings {
            root: root.join("store").display().to_string(),
            ..StoreSettings::default()
        })
        .root_with::<Files>(files)
        .root_with::<Docker>(DockerSettings::default())
        .root_with::<Sessions>(settings)
        .root::<Caller>();

    Harness::of(program)
}

/// How many of `entries` are Claude's events whose text holds `marker`.
fn holding(entries: &[Numbered], marker: &str) -> usize {
    let held = entries.iter().filter(|numbered| match &numbered.entry {
        Entry::Claude(json) => json.as_str().contains(marker),
        _ => false,
    });

    held.count()
}

/// How many of `entries` are the results of a tool that printed cargo's version and `42written`, which the live run's
/// first command prints only once its `touch` of the home, the target directory, and the cargo home has succeeded and
/// cargo has run. Claude's own words may hold them too, so only a tool's result that is not an error counts.
fn wrote_home(entries: &[Numbered]) -> usize {
    let wrote = entries.iter().filter(|numbered| match &numbered.entry {
        Entry::Claude(json) => {
            let text = json.as_str();
            let is_result = text.contains(r#""type":"tool_result""#);
            let printed = text.contains("42written");
            let cargo_ran = text.contains("cargo 1.");
            let failed = text.contains(r#""is_error":true"#);

            is_result && printed && cargo_ran && !failed
        }
        _ => false,
    });

    wrote.count()
}

/// Reports each entry of `entries`: Claude's events by their type and subtype, the others whole.
fn report_transcript(entries: &[Numbered]) {
    for numbered in entries {
        let line = match &numbered.entry {
            Entry::Claude(json) => {
                let member = |name: &str| {
                    let marker = format!(r#""{name}":""#);
                    let after = json.as_str().split(marker.as_str()).nth(1);
                    after.and_then(|rest| rest.split('"').next()).unwrap_or_default().to_owned()
                };
                let (kind, subtype) = (member("type"), member("subtype"));
                format!("claude {kind} {subtype}")
            }
            other => format!("{other:?}"),
        };
        report(&format!("  {}", numbered.number), &line);
    }
}

#[test]
#[ignore = "runs Claude Code in a container on this machine's Docker, on the owner's subscription: run by hand with \
            --ignored, naming the run's directory, the session image, and the credential's file in \
            AETHEREAL_SESSIONS_LIVE_ROOT, _IMAGE, and _CREDENTIAL"]
fn a_session_runs_on_the_machines_own_daemon_and_claude() -> Result<(), Unheard> {
    // Catches what a fake cannot: Claude Code reading the lines the hub writes, writing what the hub reads, taking the
    // interrupt, the container made from the settings running at all, and its volumes, which Docker makes root's,
    // written by the session's user, as the session image holds their directories owned by that user, with the
    // image's cargo on the shared cargo home.
    let root = PathBuf::from(live("ROOT").as_str());
    let label = format!("live-{}", process::id());
    let _cleanup = Cleanup { label: label.clone(), root: root.clone() };
    let mut harness = live_hub(&root, &label)?;
    let caller_ref = harness.root::<Caller>();
    let wait = |harness: &mut Harness<Headless>, done: &mut dyn FnMut(&Caller) -> bool| {
        within(harness, LIVE_BUDGET, |harness| Ok(done(harness.state(caller_ref)?).then_some(())))
    };

    harness.tell(caller_ref, &Order::New(NewSession { name: text!("live"), effort: None }))?;
    wait(&mut harness, &mut |caller| !caller.opened.is_empty())?;
    let opened = caller(&mut harness)?.opened.clone();
    report("new_session", &format!("{opened:?}"));
    let Some(Opened::Open(session)) = opened.first().cloned() else {
        panic!("the session opens");
    };
    let session = session.session;
    let mut entries = Vec::new();
    let read_until =
        |harness: &mut Harness<Headless>, entries: &mut Vec<Numbered>, done: &dyn Fn(&[Numbered]) -> bool| {
            within(harness, LIVE_BUDGET, |harness| {
                let before = caller(harness)?.read.len();
                harness.tell(
                    caller_ref,
                    &Order::Read(ReadTranscript { session, after: None, before: None, most: Some(MOST_READ) }),
                )?;
                within(harness, BUDGET, |harness| Ok((harness.state(caller_ref)?.read.len() > before).then_some(())))?;
                let last = caller(harness)?.read.last().cloned();
                if let Some(Transcribed::Entries { entries: read, .. }) = last {
                    *entries = read;
                }

                Ok(done(entries).then_some(()))
            })
        };

    let text = "Run the shell command `touch ~/written \"$CARGO_TARGET_DIR/written\" \"$CARGO_HOME/written\" && cargo \
                --version && echo $((6 * 7))written`, then reply with the word ok.";
    harness.tell(caller_ref, &Order::Say(Say { session, text: Str::copy_str(text) }))?;
    read_until(&mut harness, &mut entries, &|entries| holding(entries, r#""type":"result""#) >= 1)?;
    let wrote_home = wrote_home(&entries);
    report("the session's user writes its volumes", &format!("{wrote_home} tool results hold what the touch printed"));
    assert!(wrote_home >= 1, "the session's user wrote its home, its target, and the cargo home, and cargo ran");
    let answered: Vec<&str> = entries
        .iter()
        .filter_map(|numbered| match &numbered.entry {
            Entry::Claude(json) if json.as_str().contains(r#""type":"assistant""#) => Some(json.as_str()),
            _ => None,
        })
        .collect();
    report("message_session, then read_session", &format!("{} entries; Claude answered {answered:?}", entries.len()));
    assert_eq!(holding(&entries, r#""type":"result""#), 1, "the turn ends");

    let text = "Run the shell command `sleep 60`, then reply with the word done.";
    harness.tell(caller_ref, &Order::Say(Say { session, text: Str::copy_str(text) }))?;
    read_until(&mut harness, &mut entries, &|entries| holding(entries, r#""type":"tool_use""#) >= 1)?;
    harness.tell(caller_ref, &Order::Interrupt(Interrupt { session }))?;
    read_until(&mut harness, &mut entries, &|entries| holding(entries, r#""type":"result""#) >= 2)?;
    let ended = entries.iter().rev().find_map(|numbered| match &numbered.entry {
        Entry::Claude(json) if json.as_str().contains(r#""type":"result""#) => Some(json.as_str().to_owned()),
        _ => None,
    });
    report(
        "interrupt_session",
        &format!(
            "{:?}, the turn ended {:?}",
            caller(&mut harness)?.interrupted,
            ended.as_deref().map(|json| &json[..json.len().min(120)])
        ),
    );
    assert!(ended.is_some_and(|json| json.contains("error_during_execution")), "the interrupted turn ends as an error");

    harness.tell(caller_ref, &Order::Archive(Archive { session }))?;
    wait(&mut harness, &mut |caller| !caller.archived.is_empty())?;
    report("archive_session", &format!("{:?}", caller(&mut harness)?.archived));
    let left = raw(&listing("containers/json?all=1&", &label));
    let containers = left.rsplit("\r\n\r\n").next().unwrap_or_default().trim().to_owned();
    report("containers left with the run's label", &containers);
    assert!(!left.contains(r#""Id":""#), "no container of the session is left, the home's owner's among them");
    let kept = volumes(&label);
    report("volumes left with the run's label, removed as the run ends", &format!("{kept:?}"));
    let mut kept = kept;
    kept.sort();
    let volumes = [
        format!("aethereal-cargo-{label}"),
        format!("aethereal-session-{label}-1"),
        format!("aethereal-session-{label}-1-target"),
    ];
    assert_eq!(kept, volumes, "the archive keeps the session's volumes and the shared cargo home");
    report_transcript(&entries);

    Ok(())
}

/// The most bytes of a link's frame in the chat's hubs.
const LINK_BYTES: u32 = 1 << 16;

/// What the test tells the impostor to do: send the sessions what engine `engine` would, tell engine `engine` its chat
/// goes to the sessions, or hear of the engines the hub trusts.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.sessions.pose")]
enum Pose {
    Join { engine: u32 },
    Say { engine: u32, session: u32, text: Str },
    Point { engine: u32 },
    Hear,
}

/// A root that takes everything an engine is shown, as an `Engine` does, but is none: it joins and chats as whichever
/// engine the test tells it, counts what it is shown, points an engine's chat at the sessions, as any actor may, and
/// keeps each trusted engine it is told of, in order, once it hears of them.
#[derive(Bound)]
#[kind(name = "aether.test.sessions.impostor")]
struct Impostor {
    shown: u32,
    heard: Vec<ActorRef<Engine>>,
}

#[actor(depends(Sessions, Engines))]
impl Impostor {
    fn begin(_: Unset) -> Result<Self, Fault> {
        Ok(Self { shown: 0, heard: Vec::new() })
    }

    #[tell]
    fn pose(&mut self, pose: Pose, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let sessions = path::<Sessions>(());
        match pose {
            Pose::Join { engine } => {
                turn.to(sessions).send(&Joined { engine })?;
            }
            Pose::Say { engine, session, text } => {
                turn.to(sessions).send(&Chatted { engine, chat: Chat::Say { session, text } })?;
            }
            Pose::Point { engine } => {
                let Some(to) = turn.found(&sessions) else {
                    panic!("the sessions are live");
                };
                turn.to(path::<Engine>(u64::from(engine))).send(&ChatTo { to: to.protocol() })?;
            }
            Pose::Hear => {
                turn.to(path::<Engines>(())).send(&HearTrusted)?;
            }
        }

        Ok(())
    }

    #[tell]
    fn show_sessions(&mut self, _: ShowSessions) -> Result<(), Fault> {
        self.shown += 1;

        Ok(())
    }

    #[tell]
    fn show_declined(&mut self, _: ShowDeclined) -> Result<(), Fault> {
        self.shown += 1;

        Ok(())
    }

    #[tell]
    fn show_events(&mut self, _: ShowEvents) -> Result<(), Fault> {
        self.shown += 1;

        Ok(())
    }

    #[tell]
    fn show_ask(&mut self, _: ShowAsk) -> Result<(), Fault> {
        self.shown += 1;

        Ok(())
    }

    #[tell]
    fn trusted_engine(&mut self, trusted: TrustedEngine) -> Result<(), Fault> {
        self.heard.push(trusted.engine);

        Ok(())
    }
}

impl Bootstrap<Headless> for Impostor {
    const SECTION: &'static str = "impostor";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Headless, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), Unset)?;

        Ok(())
    }
}

/// Tells the impostor `pose`, and steps until the engine has nothing left to run of it.
fn pose(harness: &mut Harness<Headless>, pose: &Pose) -> Result<(), Unheard> {
    let impostor: ActorRef<Impostor> = harness.root::<Impostor>();
    harness.tell(impostor, pose)?;
    harness.settle();

    Ok(())
}

/// The trusted engines the impostor was told of, in order.
fn impostor_heard(harness: &mut Harness<Headless>) -> Result<Vec<ActorRef<Engine>>, Unheard> {
    let impostor: ActorRef<Impostor> = harness.root::<Impostor>();

    Ok(harness.state(impostor)?.heard.clone())
}

/// How many frames the impostor has been shown.
fn impostor_shown(harness: &mut Harness<Headless>) -> Result<u32, Unheard> {
    let impostor: ActorRef<Impostor> = harness.root::<Impostor>();

    Ok(harness.state(impostor)?.shown)
}

/// A hub as `hub` makes one, with `Engines` too, on a port of its choosing, and the root that puts each trusted
/// engine's chat through to the sessions, so engines link and chat over the real link (ADR-0057), and the impostor.
fn chat_hub(daemon: &Daemon) -> Result<Harness<Headless>, Unheard> {
    let engines = EnginesSettings { port: 0, most_bytes: LINK_BYTES, ..EnginesSettings::default() };
    let program = Headless::program()
        .with_engine(engine())
        .root::<Tcp>()
        .root_with::<Http>(HttpSettings::default())
        .root::<Mcp>()
        .root_with::<Store>(daemon.store())
        .root_with::<Files>(daemon.files())
        .root_with::<Docker>(daemon.docker())
        .root_with::<Engines>(engines)
        .root::<Processes>()
        .root_with::<Sessions>(daemon.sessions(4, 3600))
        .root::<ChatToSessions>()
        .root::<Caller>()
        .root::<Impostor>();

    Harness::of(program)
}

/// Writes `frame` to `stream` as the link frames it: its length, big-endian, then its bytes.
fn send_frame<T: Plain>(stream: &mut TcpStream, frame: &T) {
    let Ok(bytes) = to_bytes(frame) else {
        panic!("the frame encodes");
    };
    let Ok(length) = u32::try_from(bytes.len()) else {
        panic!("the frame has a length");
    };
    assert!(stream.write_all(&length.to_be_bytes()).is_ok(), "the length writes");
    assert!(stream.write_all(&bytes).is_ok(), "the frame writes");
}

/// The frames the hub writes on `stream` until one `ends` reads, each read on a thread of the engine's side, the hub
/// and the daemon stepped meanwhile; and the stream.
fn downs_until(
    harness: &mut Harness<Headless>,
    daemon: &mut Daemon,
    stream: TcpStream,
    ends: impl Fn(&Down) -> bool + Send + 'static,
) -> (Vec<Down>, TcpStream) {
    #[allow(clippy::disallowed_methods)] // The engine's side is a native thread of its own, outside the engine.
    let peer = thread::spawn(move || {
        let mut stream = stream;
        let mut downs = Vec::new();
        loop {
            let mut prefix = [0; 4];
            assert!(stream.read_exact(&mut prefix).is_ok(), "a frame comes within ten seconds");
            let mut bytes = vec![0; usize::try_from(u32::from_be_bytes(prefix)).unwrap_or(usize::MAX)];
            assert!(stream.read_exact(&mut bytes).is_ok(), "the frame comes whole");
            let Ok(down) = from_bytes::<Down>(&bytes, &mut Budget::new(1 << 24)) else {
                panic!("the frame reads as a `Down`");
            };
            let is_last = ends(&down);
            downs.push(down);
            if is_last {
                return (downs, stream);
            }
        }
    });
    while !peer.is_finished() {
        harness.step();
        daemon.pump();
    }
    let Ok(heard) = peer.join() else {
        panic!("the engine's side finished");
    };

    heard
}

/// An engine's side linked to the hub with a token minted for `by`, named `name` and holding no tools, once `Engines`
/// lists `count` engines.
fn linked_as(
    harness: &mut Harness<Headless>,
    daemon: &mut Daemon,
    by: By,
    name: &str,
    count: usize,
) -> Result<TcpStream, Unheard> {
    let engines = harness.root::<Engines>();
    let minting = harness.ask(engines, &MintFor { by })?;
    let Answered::Yes(Minted { token, .. }) = harness.answer(minting)? else {
        panic!("`Engines` mints a token");
    };
    let Some(port) = harness.state(engines)?.port() else {
        panic!("`Engines` listens");
    };
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        panic!("the engine's side connects");
    };
    assert!(stream.set_read_timeout(Some(Duration::from_secs(10))).is_ok(), "the read timeout sets");
    send_frame(&mut stream, &Up::Hello { revision: REVISION, name: Str::copy_str(name), token, build: None });
    send_frame(&mut stream, &Up::Sheets { revision: 0, tools: Vec::new() });
    let mut listed = 0;
    waiting::until(BUDGET, || {
        harness.step();
        daemon.pump();
        listed = engines_listed(harness);
        listed >= count
    });
    assert_eq!(listed, count, "the engine is listed");

    Ok(stream)
}

/// How many engines `Engines` lists.
fn engines_listed(harness: &mut Harness<Headless>) -> usize {
    let engines = harness.root::<Engines>();
    let Ok(listing) = harness.ask(engines, &ListEngines) else {
        return 0;
    };
    let Ok(Answered::Yes(list)) = harness.answer(listing) else {
        return 0;
    };

    list.engines.len()
}

/// Whether `down` shows `session`'s events up to the one numbered `last`.
fn shows_through(down: &Down, session: u32, last: u64) -> bool {
    let Down::Show { session: shown, events } = down else {
        return false;
    };
    let reaches = events.last().is_some_and(|numbered| numbered.number >= last);

    *shown == session && reaches
}

/// Whether `down` shows `session`'s line said at engine `engine`.
fn shows_said_at(down: &Down, session: u32, engine: u32) -> bool {
    let Down::Show { session: shown, events } = down else {
        return false;
    };
    let by = Speaker::Engine { engine };
    let said_there =
        events.iter().any(|numbered| matches!(&numbered.entry, Entry::Said { by: said, .. } if *said == by));

    *shown == session && said_there
}

#[test]
fn an_untrusted_engine_s_chat_is_dropped_and_it_is_shown_none_of_it() -> Result<(), Unheard> {
    // Catches a chat frame from an engine a session started acted on, so code a session just wrote could type to a
    // real session, and such an engine joined to be shown the sessions, all over the real link (ADR-0057), even once
    // an actor tells it that its chat goes to the sessions, which any actor may.
    let mut daemon = Daemon::new("chat-untrusted");
    let mut harness = chat_hub(&daemon)?;
    let session = open(&mut harness, &mut daemon, "chat")?;
    let id = daemon.claude(0);
    let _trusted = linked_as(&mut harness, &mut daemon, By::Owner, "owner's", 1)?;
    let mut untrusted = linked_as(&mut harness, &mut daemon, By::Session { session }, "session's", 2)?;
    pose(&mut harness, &Pose::Point { engine: 1 })?;

    send_frame(&mut untrusted, &Up::Say { session, text: text!("from code a session wrote") });
    send_frame(&mut untrusted, &Up::Interrupt { session });
    send_frame(&mut untrusted, &Up::New { name: text!("another") });
    send_frame(&mut untrusted, &Up::Sheets { revision: 1, tools: vec![sheet()] });
    waiting::until(BUDGET, || {
        harness.step();
        daemon.pump();
        tools_of(&mut harness, 1) == 1
    });

    let sessions = harness.root::<Sessions>();
    assert_eq!(harness.state(sessions)?.joined(), vec![0], "only the owner's engine is shown the chat");
    let entries = read(&mut harness, &mut daemon, session, 0)?;
    let said =
        entries.iter().filter(|numbered| matches!(numbered.entry, Entry::Said { .. } | Entry::Interrupted { .. }));
    assert_eq!(said.count(), 0, "nothing the untrusted engine sent reached the session: {entries:?}");
    assert_eq!(daemon.stdin(&id), Vec::<String>::new());
    let listed = caller(&mut harness)?.listed.len();
    order(&mut harness, &Order::List(ListSessions::all()))?;
    until(&mut harness, &mut daemon, |caller, _| caller.listed.len() > listed);
    let sessions_listed = caller(&mut harness)?.listed.last().map(|listed| listed.sessions.len());
    assert_eq!(sessions_listed, Some(1), "no session was made");

    Ok(())
}

#[test]
fn a_trusted_engine_is_shown_the_sessions_and_its_lines_and_commands_reach_claude_tagged_each_its_own()
-> Result<(), Unheard> {
    // Catches a trusted engine not shown the sessions as it links, a tab opened from `after` that misses or repeats its
    // backlog, a command run in `!` mode held back rather than written as a line of its own, without what it printed
    // or its `!`, a line written to Claude untagged, and either kept in the transcript as anyone's but the engine's,
    // over the real link (ADR-0057).
    let mut daemon = Daemon::new("chat-trusted");
    let mut harness = chat_hub(&daemon)?;
    let session = open(&mut harness, &mut daemon, "chat")?;
    let id = daemon.claude(0);
    let stream = linked_as(&mut harness, &mut daemon, By::Owner, "owner's", 1)?;

    let (downs, mut stream) =
        downs_until(&mut harness, &mut daemon, stream, |down| matches!(down, Down::Sessions { .. }));
    let Some(Down::Sessions { list, .. }) = downs.last() else {
        panic!("the engine is shown the sessions");
    };
    let tabs: Vec<(u32, &str)> = list.iter().map(|tab| (tab.session, tab.name.as_str())).collect();
    assert_eq!(tabs, vec![(session, "chat")]);
    say(&mut harness, &mut daemon, session, "hello")?;
    answer_turn(&mut daemon, &id, "hello to you");
    until_state(&mut harness, &mut daemon, session, State::Idle)?;
    let backlog = read(&mut harness, &mut daemon, session, 0)?;
    let last = backlog.last().map_or(0, |numbered| numbered.number);
    assert!(last > 2, "the session has a backlog to show: {backlog:?}");
    send_frame(&mut stream, &Up::Open { session, after: 1 });
    let (downs, mut stream) =
        downs_until(&mut harness, &mut daemon, stream, move |down| shows_through(down, session, last));
    let shown: Vec<u64> = downs
        .iter()
        .filter_map(|down| match down {
            Down::Show { events, .. } => Some(events.iter().map(|numbered| numbered.number)),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(shown, (2..=last).collect::<Vec<u64>>(), "the backlog after event 1, once each");

    send_frame(&mut stream, &Up::Ran { session, line: text!("capture"), printed: text!("a frame\n") });
    send_frame(&mut stream, &Up::Say { session, text: text!("what do you see?") });
    let written = stdin(&mut harness, &mut daemon, &id, 3);
    let (downs, _stream) = downs_until(&mut harness, &mut daemon, stream, move |down| shows_said_at(down, session, 0));

    let expected = [
        r#"{"type":"user","message":{"role":"user","content":"[0] !capture\na frame"}}"#,
        r#"{"type":"user","message":{"role":"user","content":"[0] what do you see?"}}"#,
    ];
    assert_eq!(written[1..3], expected);
    let ran = downs.iter().any(|down| {
        matches!(down, Down::Show { events, .. } if events.iter().any(|numbered| matches!(&numbered.entry, Entry::Ran { engine: 0, .. })))
    });
    assert!(ran, "the command is shown where it was run: {downs:?}");

    Ok(())
}

#[test]
fn a_chat_frame_the_hub_cannot_do_is_declined_to_its_engine_with_the_refusal_the_tools_answer() -> Result<(), Unheard> {
    // Catches a refused chat frame only logged, so its owner never learns it went nowhere, whether it is refused as it
    // comes or once the ask it makes is answered; and a decline whose refusal is not the one the hub's tools answer
    // the same ask (ADR-0057).
    let mut daemon = Daemon::new("chat-declined");
    let mut harness = chat_hub(&daemon)?;
    let session = open(&mut harness, &mut daemon, "chat")?;
    order(&mut harness, &Order::Archive(Archive { session }))?;
    until(&mut harness, &mut daemon, |caller, _| !caller.archived.is_empty());
    let stream = linked_as(&mut harness, &mut daemon, By::Owner, "owner's", 1)?;
    let (_, mut stream) = downs_until(&mut harness, &mut daemon, stream, |down| matches!(down, Down::Sessions { .. }));

    let said = Chat::Say { session, text: text!("anyone there?") };
    let archived = Chat::Archive { session: session + 1 };
    let hibernated = Chat::Hibernate { session };
    let woken = Chat::Wake { session: session + 1 };
    send_frame(&mut stream, &Up::from(said.clone()));
    send_frame(&mut stream, &Up::from(archived.clone()));
    send_frame(&mut stream, &Up::from(hibernated.clone()));
    send_frame(&mut stream, &Up::from(woken.clone()));
    let ends = |down: &Down| matches!(down, Down::Declined { chat: Chat::Wake { .. }, .. });
    let (downs, _stream) = downs_until(&mut harness, &mut daemon, stream, ends);

    let declined: Vec<(Chat, Refusal)> = downs
        .into_iter()
        .filter_map(|down| match down {
            Down::Declined { chat, why } => Some((chat, why)),
            _ => None,
        })
        .collect();
    let expected = [
        (said, Refusal::Archived),
        (archived, Refusal::NoSuchSession),
        (hibernated, Refusal::Archived),
        (woken, Refusal::NoSuchSession),
    ];
    assert_eq!(declined, expected);

    Ok(())
}

#[test]
fn an_ask_of_claude_s_is_shown_to_trusted_engines_and_their_answer_is_written_as_its_control_response()
-> Result<(), Unheard> {
    // Catches Claude Code's `can_use_tool` request never shown to the owner, so its turn waits for good, and an answer
    // written for another request, or not as the control response Claude Code reads (ADR-0057).
    let mut daemon = Daemon::new("chat-ask");
    let mut harness = chat_hub(&daemon)?;
    let session = open(&mut harness, &mut daemon, "ask")?;
    let id = daemon.claude(0);
    let stream = linked_as(&mut harness, &mut daemon, By::Owner, "owner's", 1)?;
    let (_, stream) = downs_until(&mut harness, &mut daemon, stream, |down| matches!(down, Down::Sessions { .. }));

    let request = r#"{"type":"control_request","request_id":"r-9","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"}}}"#;
    daemon.emit(&id, request);
    let (downs, mut stream) = downs_until(&mut harness, &mut daemon, stream, |down| matches!(down, Down::Ask { .. }));
    let Some(Down::Ask { ask, session: asking, what }) = downs.last().cloned() else {
        panic!("the ask is shown");
    };
    assert_eq!((asking, what.as_str()), (session, r#"Bash {"command":"ls"}"#));
    send_frame(&mut stream, &Up::Answer { ask, allow: true });
    let written = stdin(&mut harness, &mut daemon, &id, 1);

    let expected = concat!(
        r#"{"type":"control_response","response":{"subtype":"success","request_id":"r-9","#,
        r#""response":{"behavior":"allow","updatedInput":{"command":"ls"}}}}"#
    );
    assert_eq!(written, vec![String::from(expected)]);

    Ok(())
}

#[test]
fn an_actor_that_hears_of_trusted_engines_is_told_those_linked_before_it_and_each_after_and_no_untrusted_one()
-> Result<(), Unheard> {
    // Catches an engine the hub trusted before the sessions' root heard of trusted engines left out, so its chat never
    // reaches the sessions; an untrusted engine told as trusted, which would then be pointed at the sessions; an engine
    // trusted after it heard not told; and one told twice (ADR-0057).
    let mut daemon = Daemon::new("chat-hear");
    let mut harness = chat_hub(&daemon)?;
    let _owner_s = linked_as(&mut harness, &mut daemon, By::Owner, "owner's", 1)?;
    let _session_s = linked_as(&mut harness, &mut daemon, By::Session { session: 1 }, "session's", 2)?;

    pose(&mut harness, &Pose::Hear)?;
    let before = impostor_heard(&mut harness)?;
    let _after = linked_as(&mut harness, &mut daemon, By::Owner, "owner's after", 3)?;
    harness.settle();

    let engines = harness.root::<Engines>();
    let first = harness.state(engines)?.engine(0);
    let after = harness.state(engines)?.engine(2);
    let heard = impostor_heard(&mut harness)?;
    assert_eq!(before.first().copied(), first, "the engine trusted before it heard is told as it hears");
    assert_eq!(before.len(), 1, "the untrusted engine is not told: {before:?}");
    assert_eq!(heard.last().copied(), after, "the engine trusted after is told as its token is taken");
    assert_eq!(heard.len(), 2, "each trusted engine is told once: {heard:?}");

    Ok(())
}

#[test]
fn an_actor_that_joins_as_a_joined_engine_takes_nothing_of_its_place() -> Result<(), Unheard> {
    // Catches a `Joined` that names an engine another actor joined as replacing it: the impostor would be shown the
    // engine's tabs and asks in its place, the engine shown none, and a chat frame the impostor sends as the engine
    // taken as the engine's owner's (#585).
    let mut daemon = Daemon::new("chat-impostor");
    let mut harness = chat_hub(&daemon)?;
    let session = open(&mut harness, &mut daemon, "chat")?;
    let id = daemon.claude(0);
    let stream = linked_as(&mut harness, &mut daemon, By::Owner, "owner's", 1)?;
    let (_, stream) = downs_until(&mut harness, &mut daemon, stream, |down| matches!(down, Down::Sessions { .. }));

    pose(&mut harness, &Pose::Join { engine: 0 })?;
    let request = r#"{"type":"control_request","request_id":"r-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"}}}"#;
    daemon.emit(&id, request);
    let (downs, _stream) = downs_until(&mut harness, &mut daemon, stream, |down| matches!(down, Down::Ask { .. }));
    pose(&mut harness, &Pose::Say { engine: 0, session, text: text!("as the owner") })?;

    let sessions = harness.root::<Sessions>();
    assert_eq!(harness.state(sessions)?.joined(), vec![0]);
    assert!(matches!(downs.last(), Some(Down::Ask { .. })), "the engine is still shown the ask: {downs:?}");
    assert_eq!(impostor_shown(&mut harness)?, 0, "the impostor is shown nothing");
    let entries = read(&mut harness, &mut daemon, session, 0)?;
    let said = entries.iter().filter(|numbered| matches!(numbered.entry, Entry::Said { .. }));
    assert_eq!(said.count(), 0, "nothing the impostor said reached the session: {entries:?}");

    Ok(())
}

#[test]
fn an_actor_joined_as_one_engine_does_not_join_as_another() -> Result<(), Unheard> {
    // Catches one actor holding two engines' numbers, so it is shown everything twice and its chat frames are taken
    // as either engine's.
    let daemon = Daemon::new("chat-twice");
    let mut harness = chat_hub(&daemon)?;

    pose(&mut harness, &Pose::Join { engine: 7 })?;
    let shown = impostor_shown(&mut harness)?;
    pose(&mut harness, &Pose::Join { engine: 8 })?;

    let sessions = harness.root::<Sessions>();
    assert_eq!(harness.state(sessions)?.joined(), vec![7]);
    assert_eq!(shown, 1, "joined, it is shown the tabs");
    assert_eq!(impostor_shown(&mut harness)?, shown, "joining again as another engine shows it nothing more");

    Ok(())
}

#[test]
fn an_engine_that_ends_is_let_go_and_one_linked_after_it_joins() -> Result<(), Unheard> {
    // Catches an engine joined without being watched, whose entry outlives it, so the sessions show and take frames
    // as a gone engine, and an engine that links after one ended refused or shown nothing.
    let mut daemon = Daemon::new("chat-rejoin");
    let mut harness = chat_hub(&daemon)?;
    open(&mut harness, &mut daemon, "chat")?;
    let stream = linked_as(&mut harness, &mut daemon, By::Owner, "first", 1)?;
    let (_, stream) = downs_until(&mut harness, &mut daemon, stream, |down| matches!(down, Down::Sessions { .. }));

    drop(stream);
    let sessions = harness.root::<Sessions>();
    let mut joined = vec![0];
    waiting::until(BUDGET, || {
        harness.step();
        daemon.pump();
        joined = harness.state(sessions).map(Sessions::joined).unwrap_or_default();
        joined.is_empty()
    });
    assert_eq!(joined, Vec::<u32>::new(), "the engine that ended is let go");
    let stream = linked_as(&mut harness, &mut daemon, By::Owner, "second", 1)?;
    let (downs, _stream) = downs_until(&mut harness, &mut daemon, stream, |down| matches!(down, Down::Sessions { .. }));

    assert!(matches!(downs.last(), Some(Down::Sessions { .. })), "the engine linked after is shown the sessions");
    assert_eq!(harness.state(sessions)?.joined(), vec![1]);

    Ok(())
}

/// The sheet of a tool an engine's side holds: what it is is nothing to the chat.
fn sheet() -> ToolSheet {
    let shape = SchemaNodes::of(&ListSessions::SHAPE);

    ToolSheet {
        name: text!("nothing"),
        description: text!("Does nothing"),
        input: ToolInput::Schema(shape.clone()),
        flags: Vec::new(),
        output: Output::Value(shape),
    }
}

/// How many tools `Engines` lists engine `engine` holding: 0 for one it does not list.
fn tools_of(harness: &mut Harness<Headless>, engine: u32) -> u32 {
    let engines = harness.root::<Engines>();
    let Ok(listing) = harness.ask(engines, &ListEngines) else {
        return 0;
    };
    let Ok(Answered::Yes(list)) = harness.answer(listing) else {
        return 0;
    };

    list.engines.iter().find(|listed| listed.engine == engine).map_or(0, |listed| listed.tools)
}
