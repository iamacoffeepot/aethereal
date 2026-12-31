//! The hub spawning and terminating its engines, and placing guest modules in their `Code`, on the native host
//! (ADR-0040, ADR-0036, ADR-0054): a real hub, its store, its processes, and `Engines`, asked through the harness.
//! Each engine spawned is this test binary itself, checked into the store and started from its launch copy with the
//! one test, `program`, picked, and told what to do by a [`Behaviour`], which it reads back from its arguments: one
//! that links runs a real `Link` and `Files` with the arguments the hub appended, and one that publishes runs the
//! library and its tools beside them. An engine started by hand is a real `Link` in a harness of its own.
#![cfg(any(target_os = "linux", target_os = "macos", target_os = "ios"))]
#![allow(clippy::disallowed_methods, reason = "a test lays out and reads back its files, outside the engine")]

use aethereal_actor::{ActorRef, Answered, ProtocolRef};
use aethereal_chassis_headless::Headless;
use aethereal_chassis_headless::guest::Runtime;
use aethereal_chassis_headless::native::{Invocation, Invoked, NativeLayers};
use aethereal_chassis_headless::scratch::Scratch;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_data::Digest;
use aethereal_data::{
    Budget, FilePath, Json, Kind, Plain, Schema, SchemaNodes, Str, from_bytes, from_json, text, to_bytes, to_json,
};
use aethereal_files::Files;
use aethereal_guest_echo as echo;
use aethereal_library::{Library, LibraryTool, Publish, PublishRecord};
use aethereal_link::{
    Down, EngineAnswer, EngineCall, EngineList, EngineListing, EngineTools, EngineToolsConfig, Engines,
    EnginesSettings, ExitedEngine, Link, LinkSettings, ListEngines, MintFor, Minted, Origin, PlaceModules,
    PlacedModules, REVISION, Refusal, Spawn, SpawnEngine, SpawnFor, SpawnedEngine, TerminateEngine, Terminated, Token,
    Trust, Up,
};
use aethereal_process::{ExitStatus, Processes, ProcessesSettings};
use aethereal_store::{Binary, CheckIn, CheckedIn, Store, StoreName, StoreSettings, StoredBinary, module_file};
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{EngineSettings, Halted, Host, Lifecycle, Program};
use aethereal_tcp::Tcp;
use aethereal_tools::{Call, Called, Caller, Done, Toolbox, Tooling, Tools};
use std::io::{self, Read as _, Write as _};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;
use std::{env, fs, iter, process, str};

/// The most bytes of a frame, each way, at both ends.
const MOST_BYTES: u32 = 64 * 1024;

/// The echo guest the build script built.
const ECHO: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO"));

/// The echo guest's second build, with its `echo_v2` cfg.
const ECHO_V2: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO_V2"));

/// The most bytes one walk between JSON and bytes takes.
const WALK_BYTES: usize = 1 << 20;

/// What a spawned program this test starts does: one of a few fixed behaviours, each named by a token among its
/// arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Behaviour {
    /// Runs a real `Link` with the link's arguments the hub appended, so it links, and ends when its link does.
    Links,
    /// Writes [`GAVE_UP`] to its stderr, and exits with code 3, never dialing the hub.
    ExitsEarly,
    /// Runs until something ends it, never dialing the hub.
    Lingers,
    /// Runs a real `Link`, as one that links does, beside guests, the library, and its tools `publish` and `upgrades`.
    Publishes,
}

/// What a program that exits early writes to its stderr.
const GAVE_UP: &str = "the engine gave up before it dialed";

/// What a token among a program's arguments begins with.
const BEHAVES: &str = "aethereal-behaves=";
/// What the argument naming the file a program writes its `--link.hub-token` to begins with.
const TOKEN_FILE: &str = "aethereal-token-file=";
/// The name the tests check this binary into the store under.
const SPAWNEE: &str = "spawnee";

impl Behaviour {
    const ALL: [Self; 4] = [Self::Links, Self::ExitsEarly, Self::Lingers, Self::Publishes];

    /// The name its token carries.
    const fn name(self) -> &'static str {
        match self {
            Self::Links => "links",
            Self::ExitsEarly => "exits-early",
            Self::Lingers => "lingers",
            Self::Publishes => "publishes",
        }
    }

    /// The token that picks it among a program's arguments.
    fn token(self) -> String {
        format!("{BEHAVES}{}", self.name())
    }

    /// The behaviour whose token is among `args`, when one is.
    fn among(args: &[String]) -> Option<Self> {
        Self::ALL.into_iter().find(|behaviour| args.contains(&behaviour.token()))
    }
}

/// The test the program runs when spawned: it writes the token the hub started it with to the file its arguments
/// name, then does as its behaviour says and exits, or lingers, never returning to the test harness; in a run of the
/// suite, where no behaviour is named, it does nothing. The hub's own arguments come after `--`, which the test
/// harness takes as filters that match no test.
#[test]
fn program() {
    let args: Vec<String> = env::args().collect();
    let Some(behaviour) = Behaviour::among(&args) else {
        return;
    };
    let link: Vec<String> = args.iter().skip_while(|arg| arg.as_str() != "--").skip(1).cloned().collect();
    let token = link.iter().skip_while(|arg| arg.as_str() != "--link.hub-token").nth(1);
    let file = args.iter().find_map(|arg| arg.strip_prefix(TOKEN_FILE));
    if let (Some(token), Some(file)) = (token, file) {
        let _ = fs::write(file, token);
    }
    match behaviour {
        Behaviour::Links => {
            let ran = link_program(&link).map(|program| program.run().is_ok());
            let failed = ran != Some(true);
            process::exit(i32::from(failed));
        }
        Behaviour::ExitsEarly => {
            let _ = io::stderr().write_all(GAVE_UP.as_bytes());
            process::exit(3);
        }
        Behaviour::Lingers => loop {
            thread::park();
        },
        Behaviour::Publishes => {
            // Guests, the library, and its tools held by `Tools` and handed to the hub, beside the link and `Files`.
            let program = Headless::program()
                .with_engine(engine())
                .with_guests(Arc::new(Runtime::default()))
                .root::<Tcp>()
                .root::<Tools>()
                .root_with::<Link>(link_settings())
                .root::<Files>()
                .root::<Library>()
                .root::<Toolbox<(LibraryTool,), Tools>>();
            let ran = invoked(program, &link).map(|program| program.run().is_ok());
            let failed = ran != Some(true);
            process::exit(i32::from(failed));
        }
    }
}

/// The engine both the hub and each engine run on: it reads a frame whole.
fn engine() -> EngineSettings {
    EngineSettings { read_limit: MOST_BYTES, mail_bytes: 1 << 24, ..EngineSettings::default() }
}

/// A program of a `Link` and `Files`, over `Tools` and `Tcp`: `Files` takes the `--files.code` the hub appends.
type LinkProgram = Program<Headless, (Files, (Link, (Tools, (Tcp, ()))))>;

/// The settings each engine's link is read with.
fn link_settings() -> LinkSettings {
    LinkSettings { most_bytes: MOST_BYTES, ..LinkSettings::default() }
}

/// `program`, read from `args` as a person would type them after its name: `None` when they do not read.
fn invoked<R, D>(program: Program<Headless, R, D>, args: &[impl AsRef<str>]) -> Option<Program<Headless, R, D>> {
    let invocation =
        Invocation::new(iter::once("engine").chain(args.iter().map(AsRef::as_ref)), Vec::<(String, String)>::new());
    let Ok(Invoked::Run(program)) = program.read("engine", invocation) else {
        return None;
    };

    Some(program)
}

/// An engine of a `Link` and `Files` alone, read from `args`: `None` when they do not read.
fn link_program(args: &[impl AsRef<str>]) -> Option<LinkProgram> {
    let program = Headless::program()
        .with_engine(engine())
        .root::<Tcp>()
        .root::<Tools>()
        .root_with::<Link>(link_settings())
        .root::<Files>();

    invoked(program, args)
}

/// A directory for one test, named for it, removed when dropped: the store kept beneath `store/`, and the file a
/// spawned program writes its token to.
struct Dir(Scratch);

impl Dir {
    /// An empty directory for `test`.
    fn new(test: &str) -> Self {
        Self(Scratch::new(test))
    }

    /// The store's settings, kept here, with room for this binary.
    fn store(&self) -> StoreSettings {
        StoreSettings { root: self.0.named("store"), most_bytes: 1 << 36, most_file_bytes: 1 << 34 }
    }

    /// The file a spawned program writes its token to.
    fn token_file(&self) -> PathBuf {
        self.0.path("token")
    }

    /// The token a spawned program wrote, once it has.
    fn token(&self) -> Token {
        let file = self.token_file();
        waiting::until(BUDGET, || fs::read_to_string(&file).is_ok_and(|text| text.len() == 32));
        let Ok(text) = fs::read_to_string(&file) else {
            panic!("the program wrote its token");
        };
        let mut bytes = [0; 16];
        for (byte, pair) in bytes.iter_mut().zip(text.as_bytes().chunks_exact(2)) {
            let digits = str::from_utf8(pair).ok().and_then(|pair| u8::from_str_radix(pair, 16).ok());
            let Some(digits) = digits else {
                panic!("the token is written in hexadecimal: {text}");
            };
            *byte = digits;
        }

        Token(bytes)
    }
}

/// This test binary, as a file to check in.
fn this_binary() -> String {
    let Ok(binary) = env::current_exe() else {
        panic!("the test knows its own binary");
    };

    binary.display().to_string()
}

/// The binary the tests check in, by its name.
fn spawnee() -> Binary {
    let Ok(name) = StoreName::parse(SPAWNEE) else {
        panic!("the tests' name conforms");
    };

    Binary::Named(name)
}

/// The arguments that start this binary's `program` test alone, behaving as `behaviour`, writing its token into `dir`,
/// and ending in `--`, so the arguments the hub appends after them are filters that match no test.
fn args(behaviour: Behaviour, dir: &Dir) -> Vec<Str> {
    let mut args = vec![text!("--exact"), text!("program"), text!("--nocapture"), text!("--test-threads=1")];
    args.push(Str::from_owned(behaviour.token()));
    args.push(text!("{TOKEN_FILE}{}", dir.token_file().display()));
    args.push(text!("--"));

    args
}

/// A hub: `Tcp`, the store kept in `dir`, `Processes`, `Engines` on a port of its choosing giving each engine it
/// spawns `link_within_millis` to link, and `EngineTools`; this binary checked in under [`SPAWNEE`]. Its port, and the
/// hash this binary was stored by.
fn hub(dir: &Dir, link_within_millis: u64) -> Result<(Harness<Headless>, u16, Digest), Unheard> {
    let engines = EnginesSettings { port: 0, most_bytes: MOST_BYTES, link_within_millis, ..EnginesSettings::default() };
    let processes = ProcessesSettings { kill_after_millis: 60_000 };
    let program = Headless::program()
        .with_engine(engine())
        .root::<Tcp>()
        .root_with::<Store>(dir.store())
        .root_with::<Processes>(processes)
        .root_with::<Engines>(engines);
    let mut harness = Harness::of(program)?;
    harness.add_root::<EngineTools>(&(), EngineToolsConfig)?;
    let engines = harness.root::<Engines>();
    let port = harness.wait_until(|harness| Ok(harness.state(engines)?.port()))?;

    let store = harness.root::<Store>();
    let Ok(name) = StoreName::parse(SPAWNEE) else {
        panic!("the tests' name conforms");
    };
    let asked = harness.ask(store, &CheckIn { path: Str::from_owned(this_binary()), name })?;
    let Answered::Yes(CheckedIn::Stored(StoredBinary { hash, .. })) = harness.answer(asked)? else {
        panic!("this binary is checked in");
    };

    Ok((harness, port, hash))
}

/// What spawning `binary` with `args` for the owner comes to.
fn spawn(harness: &mut Harness<Headless>, binary: Binary, args: Vec<Str>) -> Result<Spawn, Unheard> {
    spawn_for(harness, Caller::Owner, binary, args)
}

/// What spawning `binary` with `args` for `by` comes to.
fn spawn_for(harness: &mut Harness<Headless>, by: Caller, binary: Binary, args: Vec<Str>) -> Result<Spawn, Unheard> {
    let engines = harness.root::<Engines>();
    let asked = harness.ask(engines, &SpawnFor { spawn: SpawnEngine { binary, args: Some(args) }, by })?;
    let Answered::Yes(spawn) = harness.answer(asked)? else {
        panic!("`Engines` answers a spawn");
    };

    Ok(spawn)
}

/// What terminating engine `engine` comes to.
fn terminate(harness: &mut Harness<Headless>, engine: u32) -> Result<Terminated, Unheard> {
    let engines = harness.root::<Engines>();
    let asked = harness.ask(engines, &TerminateEngine { engine })?;
    let Answered::Yes(terminated) = harness.answer(asked)? else {
        panic!("`Engines` answers a termination");
    };

    Ok(terminated)
}

/// What `Engines` lists.
fn listed(harness: &mut Harness<Headless>) -> Result<EngineList, Unheard> {
    let engines = harness.root::<Engines>();
    let listing = harness.ask(engines, &ListEngines)?;
    let Answered::Yes(list) = harness.answer(listing)? else {
        panic!("`Engines` answers its list");
    };

    Ok(list)
}

/// What `Engines` lists once `done` holds of it.
fn listed_once(harness: &mut Harness<Headless>, done: impl Fn(&EngineList) -> bool) -> Result<EngineList, Unheard> {
    harness.wait_until(|harness| Ok(Some(listed(harness)?).filter(&done)))
}

/// Whether `list` holds no engine linked, and `exited` engines that have ended.
fn holds_exited(list: &EngineList, exited: usize) -> bool {
    let none_linked = list.engines.is_empty();
    let has_exited = list.exited.len() == exited;

    none_linked && has_exited
}

/// `value` as bytes.
fn bytes_of<T: Plain>(value: &T) -> Vec<u8> {
    let Ok(bytes) = to_bytes(value) else {
        panic!("the value encodes");
    };

    bytes
}

/// Writes `frame` to `stream` as the link frames it: its length, big-endian, then its bytes.
fn send<T: Plain>(stream: &mut TcpStream, frame: &T) {
    let bytes = bytes_of(frame);
    let Ok(length) = u32::try_from(bytes.len()) else {
        panic!("the frame has a length");
    };
    assert!(stream.write_all(&length.to_be_bytes()).is_ok(), "the length writes");
    assert!(stream.write_all(&bytes).is_ok(), "the frame writes");
}

/// The next frame on `stream`, read as `T`.
fn receive<T: Plain>(stream: &mut TcpStream) -> T {
    let mut prefix = [0; 4];
    assert!(stream.read_exact(&mut prefix).is_ok(), "a frame comes within ten seconds");
    let mut bytes = vec![0; usize::try_from(u32::from_be_bytes(prefix)).unwrap_or(usize::MAX)];
    assert!(stream.read_exact(&mut bytes).is_ok(), "the frame comes whole");
    let Ok(frame) = from_bytes(&bytes, &mut Budget::new(1 << 24)) else {
        panic!("the frame reads as what was expected");
    };

    frame
}

/// What `peer` came to, the harness stepping the host until it has.
fn heard<T>(harness: &mut Harness<Headless>, peer: JoinHandle<T>) -> T {
    while !peer.is_finished() {
        harness.step();
    }
    let Ok(heard) = peer.join() else {
        panic!("the socket's side finished");
    };

    heard
}

/// What the hub at `port` answers a `Hello` bringing `token`, and whether it then hangs up, the harness stepping the
/// host until it has.
fn refusal_of(harness: &mut Harness<Headless>, port: u16, token: Token) -> (Down, bool) {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        panic!("the engine's side connects");
    };
    assert!(stream.set_read_timeout(Some(Duration::from_secs(10))).is_ok(), "the read timeout sets");
    send(&mut stream, &Up::Hello { revision: REVISION, name: text!("copy"), token, build: None });
    #[allow(clippy::disallowed_methods)] // The engine's side is a native thread of its own, outside the engine.
    let peer = thread::spawn(move || {
        let down: Down = receive(&mut stream);
        let mut byte = [0];
        let closed = stream.read(&mut byte).is_ok_and(|count| count == 0);

        (down, closed)
    });

    heard(harness, peer)
}

/// Whether the program `harness` steps has stopped, once it has, `hub` stepped alongside it.
fn stops(harness: &mut Harness<Headless>, hub: &mut Harness<Headless>) -> bool {
    waiting::until(BUDGET, || {
        harness.step();
        hub.step();
        harness.host().engine().lifecycle() == Lifecycle::Stopped(Halted::Quit)
    });

    harness.host().engine().lifecycle() == Lifecycle::Stopped(Halted::Quit)
}

#[test]
fn a_spawn_that_links_answers_its_engine_and_lists_it_as_spawned_from_its_binary_and_build() -> Result<(), Unheard> {
    // Catches the link's arguments not appended or built unlike `Minted`'s, so the program could not link; a spawn
    // answered before its engine linked, or with another id; an engine listed as started by hand, or without the
    // binary it was spawned as or the hash of the build it runs; and who asked for the spawn lost on its way to the
    // token, so an engine a session spawned would link trusted (ADR-0057).
    let dir = Dir::new("links");
    let (mut harness, _, hash) = hub(&dir, 60_000)?;

    let by = Caller::Session { session: 4 };
    let spawned = spawn_for(&mut harness, by, spawnee(), args(Behaviour::Links, &dir))?;
    let list = listed_once(&mut harness, |list| list.engines.len() == 1)?;

    assert_eq!(spawned, Spawn::Linked { engine: 0 });
    let origin = Origin::Spawned { binary: spawnee(), hash };
    let trust = Trust::Untrusted { session: 4 };
    assert_eq!(
        list.engines,
        vec![EngineListing {
            engine: 0,
            name: text!("engine"),
            tools: 0,
            link_revision: REVISION,
            build: None,
            origin,
            trust,
            granted: Vec::new()
        }]
    );

    Ok(())
}

#[test]
fn a_program_that_exits_before_it_links_answers_exited_and_its_token_goes_with_its_spawn() -> Result<(), Unheard> {
    // Catches an early exit left unanswered until the time to link runs out, or answered without its status or the
    // tail of its stderr; an exit not kept among the exited; and a spawn's token kept once its spawn has ended, which
    // any process that read it from the process list could link with.
    let dir = Dir::new("exits");
    let (mut harness, port, _) = hub(&dir, 60_000)?;

    let spawned = spawn(&mut harness, spawnee(), args(Behaviour::ExitsEarly, &dir))?;
    let list = listed_once(&mut harness, |list| holds_exited(list, 1))?;
    let (down, closed) = refusal_of(&mut harness, port, dir.token());

    let status = ExitStatus::Code(3);
    assert_eq!(spawned, Spawn::Exited { status, stderr: Str::from_static(GAVE_UP) });
    let stderr = Str::from_static(GAVE_UP);
    assert_eq!(list.exited, vec![ExitedEngine { binary: spawnee(), status, stderr, trust: Trust::Trusted }]);
    assert_eq!(down, Down::Refused(Refusal::Token));
    assert!(closed, "the hub hangs up once its refusal is sent");

    Ok(())
}

#[test]
fn a_program_that_never_links_answers_unlinked_and_is_stopped() -> Result<(), Unheard> {
    // Catches a spawn that waits on its program for good, and one answered `Unlinked` that leaves its program running:
    // it lingers, and only a stop ends it within the budget. The hub gives its engines no time at all to link, so the
    // time runs out whatever the machine's speed.
    let dir = Dir::new("unlinked");
    let (mut harness, _, _) = hub(&dir, 0)?;

    let spawned = spawn(&mut harness, spawnee(), args(Behaviour::Lingers, &dir))?;
    let list = listed_once(&mut harness, |list| holds_exited(list, 1))?;

    assert_eq!(spawned, Spawn::Unlinked);
    let status = list.exited.first().map(|exited| exited.status);
    assert_eq!(status, Some(ExitStatus::Signal(libc::SIGTERM)));

    Ok(())
}

#[test]
fn a_binary_the_store_does_not_hold_answers_not_stored() -> Result<(), Unheard> {
    // Catches a spawn the store could not launch answered as refused, or never answered, and a program started anyway.
    let dir = Dir::new("not-stored");
    let (mut harness, _, _) = hub(&dir, 60_000)?;
    let Ok(name) = StoreName::parse("never-checked-in") else {
        panic!("the name conforms");
    };

    let by_name = spawn(&mut harness, Binary::Named(name), args(Behaviour::Links, &dir))?;
    let by_hash = spawn(&mut harness, Binary::Hash(Digest::from_bytes([7; 32])), args(Behaviour::Links, &dir))?;

    assert_eq!(by_name, Spawn::NotStored);
    assert_eq!(by_hash, Spawn::NotStored);
    assert_eq!(listed(&mut harness)?.exited, Vec::new());

    Ok(())
}

#[test]
fn terminating_a_spawned_engine_stops_its_program_and_lists_it_as_exited() -> Result<(), Unheard> {
    // Catches a termination that asks nothing of the spawn, or a spawn that does not stop its process, so the engine
    // stays linked; and an engine that ended after it linked dropped from the list without a trace of how.
    let dir = Dir::new("terminate-spawned");
    let (mut harness, _, _) = hub(&dir, 60_000)?;
    let Spawn::Linked { engine } = spawn(&mut harness, spawnee(), args(Behaviour::Links, &dir))? else {
        panic!("the engine links");
    };

    let terminated = terminate(&mut harness, engine)?;
    let list = listed_once(&mut harness, |list| holds_exited(list, 1))?;

    assert_eq!(terminated, Terminated::Stopping);
    let exited: Vec<(Binary, ExitStatus)> =
        list.exited.into_iter().map(|exited| (exited.binary, exited.status)).collect();
    assert_eq!(exited, vec![(spawnee(), ExitStatus::Signal(libc::SIGTERM))]);

    Ok(())
}

/// An engine of a `Link` alone, started with `args`, in a harness of its own.
fn started(args: &[Str]) -> Result<Harness<Headless>, Unheard> {
    let Some(program) = link_program(args) else {
        panic!("the engine reads the arguments it was started with");
    };

    Harness::of(program)
}

#[test]
fn terminating_an_engine_started_by_hand_shuts_its_link_and_it_ends() -> Result<(), Unheard> {
    // Catches a termination of an engine the hub holds no process of answered as though nothing could be done, or
    // answered `Stopping` without its link shut, so the engine runs on.
    let dir = Dir::new("terminate-external");
    let (mut hub, _, _) = hub(&dir, 60_000)?;
    let engines = hub.root::<Engines>();
    let minting = hub.ask(engines, &MintFor { by: Caller::Owner })?;
    let Answered::Yes(Minted { args, .. }) = hub.answer(minting)? else {
        panic!("`Engines` mints a token");
    };
    let mut engine = started(&args)?;
    waiting::until(BUDGET, || {
        engine.step();
        listed(&mut hub).is_ok_and(|list| list.engines.len() == 1)
    });

    let terminated = terminate(&mut hub, 0)?;

    assert_eq!(terminated, Terminated::Stopping);
    assert!(stops(&mut engine, &mut hub), "the engine stops once its link is shut");
    assert_eq!(listed_once(&mut hub, |list| list.engines.is_empty())?.engines, Vec::new());

    Ok(())
}

#[test]
fn terminating_an_id_no_engine_is_linked_under_answers_not_linked() -> Result<(), Unheard> {
    // Catches a termination answered `Stopping` for an engine that is not there, and one of a connection that has not
    // proven itself with a token, which would let the agent shut connections the hub has not placed.
    let dir = Dir::new("not-linked");
    let (mut harness, port, _) = hub(&dir, 60_000)?;
    let _unproven = TcpStream::connect(("127.0.0.1", port));
    let engines = harness.root::<Engines>();
    harness.wait_until(|harness| Ok(harness.state(engines)?.engine(0)))?;

    let unproven = terminate(&mut harness, 0)?;
    let unknown = terminate(&mut harness, 7)?;

    assert_eq!(unproven, Terminated::NotLinked);
    assert_eq!(unknown, Terminated::NotLinked);

    Ok(())
}

#[test]
fn a_spawns_token_links_its_engine_once_and_is_refused_after() -> Result<(), Unheard> {
    // Catches a spawn's token left in the table once its engine linked, which a process that read it from the process
    // list could link with in the engine's place.
    let dir = Dir::new("token-reused");
    let (mut harness, port, _) = hub(&dir, 60_000)?;
    let spawned = spawn(&mut harness, spawnee(), args(Behaviour::Links, &dir))?;

    let (down, closed) = refusal_of(&mut harness, port, dir.token());

    assert_eq!(spawned, Spawn::Linked { engine: 0 });
    assert_eq!(down, Down::Refused(Refusal::Token));
    assert!(closed, "the hub hangs up once its refusal is sent");
    assert_eq!(listed(&mut harness)?.engines.len(), 1);

    Ok(())
}

/// The hub's tools, as the worker a holder would ask.
fn tools(harness: &mut Harness<Headless>) -> ProtocolRef<Tooling> {
    let tools: ActorRef<EngineTools> = harness.root::<EngineTools>();

    tools.protocol()
}

/// What the hub's tools answer the owner's call of `tool` with `input`.
fn called<T: Plain>(harness: &mut Harness<Headless>, tool: &str, input: &T) -> Result<Answered<Called>, Unheard> {
    called_by(harness, Caller::Owner, tool, input)
}

/// What the hub's tools answer `caller`'s call of `tool` with `input`.
fn called_by<T: Plain>(
    harness: &mut Harness<Headless>,
    caller: Caller,
    tool: &str,
    input: &T,
) -> Result<Answered<Called>, Unheard> {
    let worker = tools(harness);
    let input = harness.put(bytes_of(input))?;
    let asked = harness.ask(worker, &Call { tool: Str::copy_str(tool), input, caller })?;

    harness.answer(asked)
}

/// The output `called` holds, read out of its blob in `harness` as `T`.
fn output<T: Plain>(harness: &mut Harness<Headless>, called: Answered<Called>) -> T {
    let Answered::Yes(Called::Output(bytes)) = called else {
        panic!("the tool answers an output: {called:?}");
    };
    let Some(bytes) = harness.read(&bytes) else {
        panic!("the output's blob is held");
    };
    let Ok(output) = from_bytes(bytes, &mut Budget::new(1 << 20)) else {
        panic!("the output reads as the tool's output kind");
    };

    output
}

/// Whether `called` is a refusal whose reason says `says`.
fn refuses(called: &Answered<Called>, says: &str) -> bool {
    matches!(called, Answered::Yes(Called::Refused(why)) if why.contains(says))
}

#[test]
fn spawn_engine_answers_the_linked_engine_and_terminate_engine_answers_done_or_refuses() -> Result<(), Unheard> {
    // Catches the tools asking `Engines` nothing or something else, a linked spawn's id lost or answered as a refusal,
    // a failed spawn answered as an output or with a reason that does not say how it failed, a termination of no
    // engine answered as done, and a session's spawn asked of `Engines` as the owner's, whose engine would be trusted
    // (ADR-0057).
    let dir = Dir::new("tools");
    let (mut harness, _, _) = hub(&dir, 60_000)?;
    let Ok(missing) = StoreName::parse("never-checked-in") else {
        panic!("the name conforms");
    };

    let linking = called_by(
        &mut harness,
        Caller::Session { session: 4 },
        "spawn_engine",
        &SpawnEngine { binary: spawnee(), args: Some(args(Behaviour::Links, &dir)) },
    )?;
    let linked: SpawnedEngine = output(&mut harness, linking);
    let trusts: Vec<Trust> = listed(&mut harness)?.engines.iter().map(|listed| listed.trust).collect();
    let not_stored = called(&mut harness, "spawn_engine", &SpawnEngine { binary: Binary::Named(missing), args: None })?;
    let exited = called(
        &mut harness,
        "spawn_engine",
        &SpawnEngine { binary: spawnee(), args: Some(args(Behaviour::ExitsEarly, &dir)) },
    )?;
    let unknown = called(&mut harness, "terminate_engine", &TerminateEngine { engine: 7 })?;
    let terminating = called(&mut harness, "terminate_engine", &TerminateEngine { engine: linked.engine })?;
    let done: Done = output(&mut harness, terminating);

    assert_eq!(linked, SpawnedEngine { engine: 0 });
    assert_eq!(trusts, vec![Trust::Untrusted { session: 4 }]);
    assert!(refuses(&not_stored, "no binary"), "{not_stored:?}");
    assert!(refuses(&exited, "with code 3"), "{exited:?}");
    assert!(refuses(&exited, GAVE_UP), "{exited:?}");
    assert!(refuses(&unknown, "no engine 7"), "{unknown:?}");
    assert_eq!(done, Done {});

    Ok(())
}

/// Checks `bytes` into the hub's store under `name`, written first as a file in `dir`: the hash it was stored by.
fn check_in(harness: &mut Harness<Headless>, dir: &Dir, name: &str, bytes: &[u8]) -> Result<Digest, Unheard> {
    let file = dir.0.path(name);
    assert!(fs::write(&file, bytes).is_ok(), "the module is written");
    let Ok(name) = StoreName::parse(name) else {
        panic!("the module's name conforms");
    };
    let store = harness.root::<Store>();
    let asked = harness.ask(store, &CheckIn { path: Str::from_owned(file.display().to_string()), name })?;
    let Answered::Yes(CheckedIn::Stored(StoredBinary { hash, .. })) = harness.answer(asked)? else {
        panic!("the module is checked in");
    };

    Ok(hash)
}

/// The path in `Code` of a stored module with hash `hash`.
fn hash_path(hash: Digest) -> FilePath {
    let Ok(path) = FilePath::parse(module_file(hash)) else {
        panic!("a store hash followed by `.wasm` conforms as a `FilePath`");
    };

    path
}

/// What `publish`, called on engine `engine` through the hub's `call_tool`, answers of `paths` in its `Code` once its
/// library has opened: its record, read back from the JSON the hub converted it to.
fn published(harness: &mut Harness<Headless>, engine: u32, paths: Vec<FilePath>) -> Result<PublishRecord, Unheard> {
    let budget = &mut Budget::new(WALK_BYTES);
    let publish = Publish { paths };
    let written = to_json(&SchemaNodes::of(&Publish::SHAPE), &bytes_of(&publish), budget)
        .and_then(|text| Json::parse(text, budget));
    let Ok(input) = written else {
        panic!("the publish writes as JSON");
    };
    let call = EngineCall { engine, tool: text!("publish"), input };
    let mut calling = called(harness, "call_tool", &call);
    // An engine links before it has sent its tools, and before its library has read its `Code`: until both are done the
    // publish is refused.
    waiting::until(BUDGET, || {
        let is_opening = calling.as_ref().is_ok_and(|calling| {
            refuses(calling, "has not sent its tools yet") || refuses(calling, "still publishing `Code`")
        });
        if is_opening {
            calling = called(harness, "call_tool", &call);
        }

        !is_opening
    });
    let EngineAnswer { output } = output(harness, calling?);
    let read = from_json(&SchemaNodes::of(&PublishRecord::SHAPE), output.as_str(), &mut Budget::new(WALK_BYTES));
    let record = read.ok().and_then(|bytes| from_bytes(&bytes, &mut Budget::new(WALK_BYTES)).ok());
    let Some(record) = record else {
        panic!("the engine's answer reads as a publish's record");
    };

    Ok(record)
}

#[test]
fn a_module_placed_in_a_spawned_engines_code_is_published_by_its_returned_path_and_a_rebuild_replaces_its_head()
-> Result<(), Unheard> {
    // Catches a spawned engine started without `--files.code` naming the `Code` the store made for it, so it reads
    // another directory and finds nothing at the path; a module copied under a name other than `<hash>.wasm` or not
    // whole; a module placed by its name or its hash resolved to another build; a rebuild overwriting the earlier
    // build's file or failing to replace its kind's head when published under its new `<hash>.wasm` path; and a batch
    // with a missing binary placing the other modules instead of refusing all or none.
    let dir = Dir::new("place");
    let (mut harness, _, _) = hub(&dir, 60_000)?;
    let first = check_in(&mut harness, &dir, "echo", ECHO)?;
    let second = check_in(&mut harness, &dir, "echo-v2", ECHO_V2)?;
    let linking = called(
        &mut harness,
        "spawn_engine",
        &SpawnEngine { binary: spawnee(), args: Some(args(Behaviour::Publishes, &dir)) },
    )?;
    let SpawnedEngine { engine } = output(&mut harness, linking);
    let Ok(echo) = StoreName::parse("echo") else {
        panic!("the name conforms");
    };
    let Ok(missing) = StoreName::parse("never-checked-in") else {
        panic!("the name conforms");
    };

    let by_name = PlaceModules { engine, modules: vec![Binary::Named(echo.clone())] };
    let placing = called(&mut harness, "place_modules", &by_name)?;
    let placed_first: PlacedModules = output(&mut harness, placing);
    let published_first = published(&mut harness, engine, placed_first.paths.clone())?;
    let by_hash = PlaceModules { engine, modules: vec![Binary::Hash(second)] };
    let placing = called(&mut harness, "place_modules", &by_hash)?;
    let placed_second: PlacedModules = output(&mut harness, placing);
    let published_second = published(&mut harness, engine, placed_second.paths.clone())?;
    let partial = called(
        &mut harness,
        "place_modules",
        &PlaceModules { engine, modules: vec![Binary::Named(echo), Binary::Named(missing)] },
    )?;
    let unknown_engine =
        called(&mut harness, "place_modules", &PlaceModules { engine: 99, modules: vec![Binary::Hash(first)] })?;

    let first_path = hash_path(first);
    let second_path = hash_path(second);
    assert_eq!(placed_first.paths, vec![first_path.clone()]);
    assert_eq!(placed_second.paths, vec![second_path.clone()]);
    let PublishRecord::Published { modules: first_modules, .. } = published_first else {
        panic!("the first publish succeeds: {published_first:?}");
    };
    assert_eq!(first_modules.len(), 1);
    assert_eq!(first_modules[0].path, first_path);
    assert_eq!(first_modules[0].blob, first.to_string());
    assert!(first_modules[0].kinds.contains(&echo::Mover::NAME), "{first_modules:?}");
    let PublishRecord::Published { modules: second_modules, .. } = published_second else {
        panic!("the second publish succeeds: {published_second:?}");
    };
    assert_eq!(second_modules.len(), 1);
    assert_eq!(second_modules[0].path, second_path);
    assert_eq!(second_modules[0].blob, second.to_string());
    assert!(second_modules[0].kinds.contains(&echo::Mover::NAME), "{second_modules:?}");
    let code = dir.0.path("store").join("code").join("0");
    assert!(code.join(module_file(first)).is_file(), "the first build stays untouched beside the second");
    assert!(code.join(module_file(second)).is_file(), "the second build is placed under its own hash");
    assert!(refuses(&partial, "no binary is stored by never-checked-in"), "{partial:?}");
    assert!(refuses(&unknown_engine, "not one this hub spawned"), "{unknown_engine:?}");

    Ok(())
}
