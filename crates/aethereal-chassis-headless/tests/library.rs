//! The library on the native host (ADR-0054): `Code` a directory of the echo guest's builds, published as the program
//! starts; defaults asked of the library as a system would; and its tools, asked as a holder would, publishing modules
//! as one group, the echo's second build over running guests, then, once the engine has run, reading who moved and who
//! is still behind.
//! What the library published is read in the engine's heads, and what it answered in the typed mail it answered.
#![cfg(not(target_arch = "wasm32"))]
#![allow(clippy::disallowed_methods, reason = "a test lays out and reads back its files, outside the engine")]

use aethereal_actor::{
    Actor, ActorRef, Answered, Birth, BlobId, BlobType, Bytes, CompileCode, CompiledCode, Declared, Entry, Guests,
    Level, ProtocolRef, Refused, Root, Runs, Table, Unfit,
};
use aethereal_chassis_headless::guest::Runtime;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_chassis_headless::{FileRoots, Headless};
use aethereal_data::{
    ActorPath, Budget, FilePath, Kind, KindId, KindName, PathSegment, Plain, Str, from_bytes, text, to_bytes,
};
use aethereal_files::Files;
use aethereal_guest_echo as echo;
use aethereal_library::{
    Defaulted, Defaults, GuestStanding, GuestWaits, HeadRecord, HolderRecord, Library, LibraryTool, LibraryToolConfig,
    ModulesPublished, Publish, PublishModules, PublishRecord, ReadUpgrades, Unloaded, Upgrading,
};
use aethereal_substrate::harness::{Harness, Jobbed, Unheard};
use aethereal_substrate::{Halted, Head, Host, Lifecycle, Program};
use aethereal_tools::{Call, Called, Caller, Tool, Tooling};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, ThreadId};
use std::{env, fs, process};

/// The echo guest the build script built.
const ECHO: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO"));

/// The echo guest's second build, with its `echo_v2` cfg: its dropper takes no pings.
const ECHO_V2: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO_V2"));

/// The build of the echo's crate that makes the peer alone.
const ECHO_PEER: &[u8] = include_bytes!(env!("AETHEREAL_GUEST_ECHO_PEER"));

/// The most bytes reading a tool's answer takes.
const ANSWER_BYTES: usize = 1 << 20;

/// A directory for a program's files, named for `test`, removed when dropped: `Code` is its `code`, made only once a
/// module is put there.
struct Dir(PathBuf);

impl Dir {
    /// A directory whose `Code` holds `modules`, each a name in it and its bytes: none for a program with no `Code`.
    fn new(test: &str, modules: &[(&str, &[u8])]) -> Self {
        let dir = Self(env::temp_dir().join(format!("aethereal-library-{}-{test}", process::id())));
        assert!(fs::create_dir_all(&dir.0).is_ok(), "the directory is made");
        for (name, bytes) in modules {
            dir.put(name, bytes);
        }

        dir
    }

    /// Writes `bytes` as the module `name` in `Code`.
    fn put(&self, name: &str, bytes: &[u8]) {
        let code = self.0.join("code");
        assert!(fs::create_dir_all(&code).is_ok(), "`Code` is made");
        assert!(fs::write(code.join(name), bytes).is_ok(), "the module is written");
    }

    /// Where the file capability finds each namespace.
    fn roots(&self) -> FileRoots {
        let at = |name: &str| self.0.join(name).display().to_string();

        FileRoots { assets: at("assets"), save: at("save"), code: at("code"), cache: at("cache"), readers: 2 }
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A program that runs guests, with `Files` reading `dir`, and the library: its harness, started, before any step.
fn program(dir: &Dir) -> Result<Harness<Headless>, Unheard> {
    let program: Program<Headless, _> =
        Headless::program().with_guests(Arc::new(Runtime::default())).root_with::<Files>(dir.roots()).root::<Library>();

    Harness::of(program)
}

/// Defaults of `modules` asked of the library, each put as a blob: answered with what it took of them.
fn defaults(harness: &mut Harness<Headless>, modules: &[&[u8]]) -> Result<Answered<Defaulted>, Unheard> {
    let library = harness.root::<Library>();
    let modules = modules.iter().map(|module| harness.put(module.to_vec())).collect::<Result<Vec<Bytes>, _>>()?;
    let asked = harness.ask(library, &Defaults { modules })?;

    harness.answer(asked)
}

/// The bytes of the head of the kind `kind`, as of the last step.
fn head(harness: &mut Harness<Headless>, kind: &KindName) -> Option<Vec<u8>> {
    let engine = harness.host().engine();
    let blob = engine.head(kind)?.blob().clone();

    engine.blob(&blob).map(<[u8]>::to_vec)
}

/// The lines the library has logged at `level`, oldest first.
fn library_lines(harness: &mut Harness<Headless>, level: Level) -> Vec<String> {
    let library = harness.root::<Library>().seated();
    let logged = harness.host().engine().log(library);
    let lines = logged.filter_map(|entry| match entry {
        Entry::Line { level: at, text } if *at == level => Some(text.clone()),
        _ => None,
    });

    lines.collect()
}

#[test]
fn every_module_in_code_is_published_as_the_program_starts_and_defaults_asked_meanwhile_replace_none()
-> Result<(), Unheard> {
    // Catches `Code` not read as the program starts, a file in it that is no module taken for one (the guests' host
    // would refuse it, and the program stop), and defaults asked before `Code` was published taking the heads `Code`
    // was to make, as a library that took them as they came would.
    let dir = Dir::new("starts", &[("echo.wasm", ECHO_V2), ("notes.txt", b"not a module")]);
    let mut harness = program(&dir)?;

    let defaulted = defaults(&mut harness, &[ECHO])?;

    let Answered::Yes(Defaulted::Taken { published, kept }) = defaulted else {
        panic!("the defaults are taken: {defaulted:?}");
    };
    assert_eq!(published, 0, "`Code` made every kind's head first");
    assert!(kept > 0);
    assert_eq!(head(&mut harness, &echo::Mover::NAME).as_deref(), Some(ECHO_V2), "`Code`'s module is the head");
    Ok(())
}

#[test]
fn a_default_fills_only_the_kinds_that_have_no_head() -> Result<(), Unheard> {
    // Catches a program with no `Code` that never opens, a default that leaves a kind with no head as it is, and a
    // second default that replaces the first's head.
    let dir = Dir::new("defaults", &[]);
    let mut harness = program(&dir)?;

    let first = defaults(&mut harness, &[ECHO])?;
    let second = defaults(&mut harness, &[ECHO_V2])?;

    let Answered::Yes(Defaulted::Taken { published, kept: 0 }) = first else {
        panic!("the first defaults are taken, keeping no head: {first:?}");
    };
    assert!(published > 0);
    assert_eq!(second, Answered::Yes(Defaulted::Taken { published: 0, kept: published }), "every kind had a head");
    assert_eq!(head(&mut harness, &echo::Mover::NAME).as_deref(), Some(ECHO), "the first default's head stands");
    Ok(())
}

#[test]
fn two_modules_in_code_that_make_one_kind_stop_the_program_naming_both() -> Result<(), Unheard> {
    // Catches one of two modules that make a kind chosen over the other, and a program that runs on without the code
    // it was built with, logging nothing that says which modules clash.
    let dir = Dir::new("clash", &[("a.wasm", ECHO), ("b.wasm", ECHO_V2)]);
    let mut harness = program(&dir)?;

    let defaulted = defaults(&mut harness, &[])?;
    waiting::until(BUDGET, || {
        harness.step();
        harness.host().engine().lifecycle() == Lifecycle::Stopped(Halted::Quit)
    });

    assert_eq!(defaulted, Answered::Yes(Defaulted::Stopped));
    assert_eq!(harness.host().engine().lifecycle(), Lifecycle::Stopped(Halted::Quit), "the program stops");
    let errors = library_lines(&mut harness, Level::Error);
    let names_both = errors.iter().any(|line| line.contains("`a.wasm` and `b.wasm` in `Code` both make"));
    assert!(names_both, "{errors:?}");
    Ok(())
}

#[test]
fn a_module_in_code_the_guests_host_refuses_stops_the_program() -> Result<(), Unheard> {
    // Catches a module that cannot run passed over, so its kinds run no code of `Code`'s and nothing says why.
    let dir = Dir::new("unfit", &[("broken.wasm", b"\0asm, but no module")]);
    let mut harness = program(&dir)?;

    let defaulted = defaults(&mut harness, &[])?;

    assert_eq!(defaulted, Answered::Yes(Defaulted::Stopped));
    let errors = library_lines(&mut harness, Level::Error);
    let names_it = errors.iter().any(|line| line.contains("`broken.wasm` in `Code` is no module this engine runs"));
    assert!(names_it, "{errors:?}");
    Ok(())
}

/// A program whose `Code` holds the echo's first build, with the library's tool, and guests of its kinds made from their
/// heads, as `crew` says. Then the echo's second build is put in `Code` as `echo2.wasm`.
struct Running {
    harness: Harness<Headless>,
    tool: ProtocolRef<Tooling>,
    mover: ActorRef<echo::Mover>,
    _dir: Dir,
}

/// The guests a [`Running`] program makes, every one in the group its second build's publish moves.
#[derive(Clone, Copy)]
enum Crew {
    /// A mover that holds and answers `Later`, which holds the group, and a keeper.
    Waiting,
    /// A mover that does not hold, a keeper, and a stubborn guest whose move fails, which parks the group.
    Parking,
}

/// A program over `dir`, once it has published `Code`, with the library's tool: its harness, and the tool.
fn opened(dir: &Dir) -> Result<(Harness<Headless>, ProtocolRef<Tooling>), Unheard> {
    let mut harness = program(dir)?;
    let opened = defaults(&mut harness, &[])?;
    assert_eq!(opened, Answered::Yes(Defaulted::Taken { published: 0, kept: 0 }));
    harness.add_root::<LibraryTool>(&(), LibraryToolConfig)?;
    let tool = LibraryTool::worker(harness.root::<LibraryTool>());

    Ok((harness, tool))
}

/// The [`Running`] program, named for `test`, with `crew`.
fn running(test: &str, crew: Crew) -> Result<Running, Unheard> {
    let dir = Dir::new(test, &[("echo.wasm", ECHO)]);
    let (mut harness, tool) = opened(&dir)?;
    let Some(code) = harness.host().engine().head(&echo::Mover::NAME).map(|head| head.blob().clone()) else {
        panic!("`Code` made the echo's kinds' heads");
    };
    let holds = matches!(crew, Crew::Waiting);
    let mover = guest::<echo::Mover>(&mut harness, &code, holds)?;
    guest::<echo::Keeper>(&mut harness, &code, false)?;
    match crew {
        Crew::Waiting => {}
        Crew::Parking => {
            guest::<echo::Stubborn>(&mut harness, &code, false)?;
        }
    }
    harness.settle();
    dir.put("echo2.wasm", ECHO_V2);

    Ok(Running { harness, tool, mover, _dir: dir })
}

/// The guest root `A`, made from the blob `code`, holding as `holds` says.
fn guest<A>(harness: &mut Harness<Headless>, code: &Bytes, holds: bool) -> Result<ActorRef<A>, Unheard>
where
    A: Root + Actor<Key = (), Config = echo::MoverConfig>,
{
    harness.host().engine_mut().add_root_from::<A>(code, &(), &echo::MoverConfig { holds })?;

    Ok(harness.root::<A>())
}

/// What the library's worker `worker` answered a call of its tool `tool` with `input`.
fn called<I: Plain>(
    harness: &mut Harness<Headless>,
    worker: ProtocolRef<Tooling>,
    tool: &str,
    input: &I,
) -> Result<Called, Unheard> {
    let input = harness.put(to_bytes(input)?)?;
    let asked = harness.ask(worker, &Call { tool: Str::copy_str(tool), input, caller: Caller::Owner })?;
    let Answered::Yes(called) = harness.answer(asked)? else {
        panic!("`{tool}` is answered");
    };

    Ok(called)
}

/// Calls the library's tool `tool` with `input`, and reads what it answered as `O`.
fn call<I: Plain, O: Plain>(running: &mut Running, tool: &str, input: &I) -> Result<O, Unheard> {
    output(&mut running.harness, running.tool, tool, input)
}

/// Calls the library's tool `tool` of the worker `worker` with `input`, and reads what it answered as `O`.
fn output<I: Plain, O: Plain>(
    harness: &mut Harness<Headless>,
    worker: ProtocolRef<Tooling>,
    tool: &str,
    input: &I,
) -> Result<O, Unheard> {
    let Called::Output(output) = called(harness, worker, tool, input)? else {
        panic!("`{tool}` answers an output");
    };
    let Some(bytes) = harness.read(&output) else {
        panic!("the output's blob is held");
    };
    let Ok(answer) = from_bytes(bytes, &mut Budget::new(ANSWER_BYTES)) else {
        panic!("the output reads as `{tool}`'s answer");
    };

    Ok(answer)
}

/// The number of the publish `record` shows published.
fn numbered(record: &PublishRecord) -> u64 {
    let PublishRecord::Published { publish, .. } = record else {
        panic!("the group is published: {record:?}");
    };

    *publish
}

/// The number of the publish that made the head of the kind `kind`, as of the last step.
fn engine_number(harness: &mut Harness<Headless>, kind: &KindName) -> Option<u64> {
    harness.host().engine().head(kind).map(Head::number)
}

/// The head of the kind `kind` in `upgrading`.
fn head_of<'u>(upgrading: &'u Upgrading, kind: &KindName) -> &'u HeadRecord {
    let Some(found) = upgrading.heads.iter().find(|head| head.kind == *kind) else {
        panic!("`{kind}` has a head");
    };

    found
}

/// How many actors `upgrading` shows moved onto the head of the kind `kind`, and the fields their old states lacked.
fn moved_onto(upgrading: &Upgrading, kind: &KindName) -> (u64, Vec<Str>) {
    let head = head_of(upgrading, kind);

    (head.moved, head.absent.clone())
}

/// Every group `upgrading` lists, as its guest's path and kind, its publish, and its standing.
fn listed(upgrading: &Upgrading) -> Vec<(Str, KindName, u64, GuestStanding)> {
    let guests = upgrading.guests.iter().map(|guest| {
        let standing = guest.standing.clone();

        (guest.actor.clone(), guest.kind.clone(), guest.publish, standing)
    });

    guests.collect()
}

/// The path the tools name the root `actor` by.
fn spoken<A>(actor: ActorRef<A>, harness: &mut Harness<Headless>) -> Str {
    let Some(path) = harness.host().engine().table().name(actor.seated().id) else {
        panic!("the guest is live");
    };

    Str::from_owned(path.to_string())
}

/// `echo2.wasm` published, then the engine driven until nothing is left to do: its group has been looked at.
fn publish_second(running: &mut Running) -> Result<PublishRecord, Unheard> {
    let record = call(running, "publish", &Publish { paths: vec![FilePath::new("echo2.wasm")] })?;
    running.harness.settle();

    Ok(record)
}

/// What became of probing the mover: the version of the code that answered.
fn probed_version(running: &mut Running) -> Result<u64, Unheard> {
    let probed = running.harness.ask(running.mover, &echo::Probe)?;
    let Answered::Yes(report) = running.harness.answer(probed)? else {
        panic!("the mover answers its probe");
    };
    running.harness.settle();

    Ok(report.version)
}

#[test]
fn upgrades_shows_the_guest_a_waiting_group_waits_on_and_what_the_group_moved_once_it_has() -> Result<(), Unheard> {
    // Catches a move not counted on its head, or the field its old state lacked lost; a waiting group left out, put
    // under another guest, kind or publish, or the steps it waits not counted; a group that moved still listed; and a
    // publish number that drifts from the engine's, which would read another publish's head as this one's.
    let mut running = running("publish", Crew::Waiting)?;

    let record = publish_second(&mut running)?;
    let waiting: Upgrading = call(&mut running, "upgrades", &ReadUpgrades {})?;
    let held_version = probed_version(&mut running)?;
    let waited: Upgrading = call(&mut running, "upgrades", &ReadUpgrades {})?;
    running.harness.tell(running.mover, &echo::LetGo)?;
    running.harness.settle();
    let moved_version = probed_version(&mut running)?;
    let moved: Upgrading = call(&mut running, "upgrades", &ReadUpgrades {})?;

    for kind in [echo::Mover::NAME, echo::Keeper::NAME] {
        let publish = numbered(&record);
        let engine = engine_number(&mut running.harness, &kind);
        assert_eq!(Some(publish), engine, "the engine's number for the publish of `{kind}`");
        assert_eq!(head_of(&waiting, &kind).publish, publish, "`upgrades` shows the head `publish` made");
        assert_eq!(moved_onto(&waiting, &kind), (0, Vec::new()), "the group waits on the mover");
    }
    let mover_path = spoken(running.mover, &mut running.harness);
    let publish = numbered(&record);
    let (waiting, waited) = (listed(&waiting), listed(&waited));
    let [(path, kind, number, GuestStanding::Waiting { on: GuestWaits::Later, steps: first })] = waiting.as_slice()
    else {
        panic!("one group waits: {waiting:?}");
    };
    let [(_, _, _, GuestStanding::Waiting { on: GuestWaits::Later, steps: then })] = waited.as_slice() else {
        panic!("the group still waits: {waited:?}");
    };
    assert_eq!((path, kind, *number), (&mover_path, &echo::Mover::NAME, publish), "on the mover, under its publish");
    assert!(then > first, "the steps it waits are counted: {first}, then {then}");
    assert_eq!((held_version, moved_version), (1, 2), "the mover moved once it let go");
    let lacked = vec![text!("first_move")];
    assert_eq!(moved_onto(&moved, &echo::Mover::NAME), (1, lacked), "its move counted, with what it lacked");
    assert_eq!(moved_onto(&moved, &echo::Keeper::NAME), (1, Vec::new()), "the keeper moved with it");
    assert_eq!(listed(&moved), Vec::new(), "the group that moved is not listed");
    Ok(())
}

#[test]
fn upgrades_shows_a_parked_group_by_the_guest_that_did_not_move_and_why() -> Result<(), Unheard> {
    // Catches a parked group left out, put under another guest than the one whose move failed, or its reason lost; and
    // a guest of a parked group counted as moved.
    let mut running = running("upgrades", Crew::Parking)?;

    let record = publish_second(&mut running)?;
    let upgrading: Upgrading = call(&mut running, "upgrades", &ReadUpgrades {})?;

    let stubborn = running.harness.root::<echo::Stubborn>();
    let stubborn_path = spoken(stubborn, &mut running.harness);
    let publish = numbered(&record);
    let reason = text!("the old state has no `answered`");
    let parked = (stubborn_path, echo::Stubborn::NAME, publish, GuestStanding::Parked { reason });
    assert_eq!(listed(&upgrading), vec![parked]);
    for kind in [echo::Mover::NAME, echo::Keeper::NAME, echo::Stubborn::NAME] {
        assert_eq!(moved_onto(&upgrading, &kind), (0, Vec::new()), "no guest of the parked group moved");
    }
    Ok(())
}

/// The path of the root of the type `K` under `key`.
fn root_path<K: Kind>(key: u64) -> ActorPath {
    ActorPath::from_root(&PathSegment::new(K::NAME, &key))
}

/// The blob that is the head of the kind `kind`, as of the last step.
fn head_blob(harness: &mut Harness<Headless>, kind: &KindName) -> Bytes {
    let Some(head) = harness.host().engine().head(kind) else {
        panic!("`{kind}` has a head");
    };

    head.blob().clone()
}

#[test]
fn modules_published_in_one_call_move_as_one_group_under_one_number() -> Result<(), Unheard> {
    // Catches each module of a call published as a publish of its own, under a number of its own, so one could move
    // while the other is refused; a module whose kinds' heads do not move; and a record that gives a module another's
    // hash or kinds, or the number another publish made.
    let dir = Dir::new("group", &[("echo.wasm", ECHO)]);
    let (mut harness, tool) = opened(&dir)?;
    dir.put("echo2.wasm", ECHO_V2);
    dir.put("peer.wasm", ECHO_PEER);

    let paths = vec![FilePath::new("echo2.wasm"), FilePath::new("peer.wasm")];
    let record: PublishRecord = output(&mut harness, tool, "publish", &Publish { paths: paths.clone() })?;
    harness.settle();

    let PublishRecord::Published { publish, modules } = record else {
        panic!("the group is published: {record:?}");
    };
    let recorded: Vec<FilePath> = modules.iter().map(|module| module.path.clone()).collect();
    assert_eq!(recorded, paths, "each module, in the order named");
    for (module, bytes) in modules.iter().zip([ECHO_V2, ECHO_PEER]) {
        assert_eq!(module.blob, blake3::hash(bytes).to_hex().to_string(), "`{}`'s hash", module.path);
        for kind in &module.kinds {
            assert_eq!(engine_number(&mut harness, kind), Some(publish), "`{kind}` moved under the group's number");
            assert_eq!(head(&mut harness, kind).as_deref(), Some(bytes), "`{kind}`'s head is `{}`", module.path);
        }
    }
    assert!(modules[0].kinds.contains(&echo::Mover::NAME), "the echo's kinds are its second build's: {modules:?}");
    assert!(modules[1].kinds.contains(&echo::Peer::NAME), "the peer's kind is the peer's module's: {modules:?}");
    Ok(())
}

#[test]
fn a_path_not_read_refuses_the_whole_group_and_publishes_none_of_it() -> Result<(), Unheard> {
    // Catches a group published without a module it named that could not be read, so a guest of the read module would
    // move onto code that relies on the other's kinds as it was before; and a refusal that does not name the path.
    let dir = Dir::new("unread", &[("echo.wasm", ECHO)]);
    let (mut harness, tool) = opened(&dir)?;
    dir.put("echo2.wasm", ECHO_V2);

    let paths = vec![FilePath::new("echo2.wasm"), FilePath::new("absent.wasm")];
    let called = called(&mut harness, tool, "publish", &Publish { paths })?;
    harness.settle();

    let Called::Refused(why) = called else {
        panic!("the group is refused: {called:?}");
    };
    assert!(why.contains("`absent.wasm`"), "{why}");
    assert_eq!(head(&mut harness, &echo::Mover::NAME).as_deref(), Some(ECHO), "the module read is not published");
    Ok(())
}

#[test]
fn publish_names_each_holder_outside_the_group_and_the_kinds_it_relies_on_that_the_group_drops() -> Result<(), Unheard>
{
    // Catches a refusal for dependents answered with no holder, another actor than the one that relies, or kinds other
    // than those the group drops, so the agent could not tell whose module to name; and a refused group that moves a
    // head.
    let dir = Dir::new("dependents", &[("echo.wasm", ECHO), ("peer.wasm", ECHO_PEER)]);
    let (mut harness, tool) = opened(&dir)?;
    let (first, peer_code) =
        (head_blob(&mut harness, &echo::Dropper::NAME), head_blob(&mut harness, &echo::Peer::NAME));
    let engine = harness.host().engine_mut();
    engine.add_root_from::<echo::Dropper>(&first, &1, &echo::MoverConfig { holds: false })?;
    engine.add_root_from::<echo::Peer>(&peer_code, &1, &echo::RelyingOn { at: root_path::<echo::Dropper>(1) })?;
    let peer_path = root_path::<echo::Peer>(1);
    let Some(peer) = Table::resolve(harness.host().engine().table(), &peer_path) else {
        panic!("the peer is live");
    };
    harness.tell(ActorRef::<echo::Peer>::found(peer), &echo::Rely)?;
    harness.settle();
    dir.put("echo2.wasm", ECHO_V2);

    let paths = vec![FilePath::new("echo2.wasm")];
    let record: PublishRecord = output(&mut harness, tool, "publish", &Publish { paths })?;
    harness.settle();

    let holder =
        HolderRecord { actor: Str::from_owned(peer_path.to_string()), kinds: vec![KindId::of::<echo::Ping>()] };
    assert_eq!(record, PublishRecord::Refused { holders: vec![holder] });
    assert_eq!(head(&mut harness, &echo::Dropper::NAME).as_deref(), Some(ECHO), "the refused group moves no head");
    Ok(())
}

/// A `Send + Sync` [`Guests`] seam wrapper over [`Runtime`] that can pause `compile` for a chosen module's bytes and
/// reports seam-level calls (`compile` threads, `commit` count, `load` count) because the `Guests` compile/commit seam
/// itself is the subject under test.
struct GatedGuests {
    inner: Runtime,
    gate: Mutex<GateState>,
    changed: Condvar,
}

/// Synchronization and seam-call observations for [`GatedGuests`].
struct GateState {
    gated_bytes: Option<Vec<u8>>,
    entered: bool,
    released: bool,
    compile_threads: Vec<ThreadId>,
    compiles_finished: usize,
    commits: usize,
    loads: usize,
}

impl GatedGuests {
    /// Wraps a fresh [`Runtime`] with a compile gate paused on `gated_bytes`, or unpaused when `None`.
    fn new(gated_bytes: Option<&[u8]>) -> Self {
        let state = GateState {
            gated_bytes: gated_bytes.map(<[u8]>::to_vec),
            entered: false,
            released: gated_bytes.is_none(),
            compile_threads: Vec::new(),
            compiles_finished: 0,
            commits: 0,
            loads: 0,
        };

        Self { inner: Runtime::default(), gate: Mutex::new(state), changed: Condvar::new() }
    }

    /// Whether a `compile` call for the gated module has entered and is waiting on the gate.
    fn has_entered(&self) -> bool {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner).entered
    }

    /// How many `compile` calls have finished so far.
    fn compiles_finished(&self) -> usize {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner).compiles_finished
    }

    /// Releases the compile gate so the waiting job thread proceeds.
    fn release(&self) {
        let mut state = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        state.released = true;
        drop(state);
        self.changed.notify_all();
    }

    /// A guard that releases the gate on drop, so a panicking assertion never leaves a job thread blocked while the
    /// harness joins its runner pool.
    fn guard(self: &Arc<Self>) -> ReleaseGate {
        ReleaseGate(Arc::clone(self))
    }

    /// How many `commit` calls have occurred so far.
    fn commits(&self) -> usize {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner).commits
    }

    /// How many synchronous `load` calls have occurred so far.
    fn loads(&self) -> usize {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner).loads
    }

    /// The thread ids that ran `compile`.
    fn compile_threads(&self) -> Vec<ThreadId> {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner).compile_threads.clone()
    }
}

impl Guests for GatedGuests {
    fn compile(&self, bytes: &[u8]) -> Result<CompiledCode, Unfit> {
        let mut state = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        state.compile_threads.push(thread::current().id());
        let matches = state.gated_bytes.as_deref() == Some(bytes);
        if matches {
            state.entered = true;
            self.changed.notify_all();
            while !state.released {
                state = self.changed.wait(state).unwrap_or_else(PoisonError::into_inner);
            }
        }
        drop(state);

        let compiled = self.inner.compile(bytes);
        self.gate.lock().unwrap_or_else(PoisonError::into_inner).compiles_finished += 1;

        compiled
    }

    fn commit(&self, code: BlobId, bytes: &[u8], compiled: CompiledCode) -> Result<(), Unfit> {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner).commits += 1;

        self.inner.commit(code, bytes, compiled)
    }

    fn load(&self, code: BlobId, bytes: &[u8]) -> Result<(), Unfit> {
        self.gate.lock().unwrap_or_else(PoisonError::into_inner).loads += 1;

        self.inner.load(code, bytes)
    }

    fn unload(&self, code: BlobId) {
        self.inner.unload(code);
    }

    fn made(&self, code: BlobId, declared: &'static Declared) -> Option<&'static BlobType> {
        self.inner.made(code, declared)
    }

    fn named(&self, code: BlobId, kind: &KindName) -> Option<&'static BlobType> {
        self.inner.named(code, kind)
    }

    fn kinds(&self, code: BlobId) -> Vec<KindName> {
        self.inner.kinds(code)
    }

    fn types(&self, code: BlobId) -> Option<Arc<[&'static Declared]>> {
        self.inner.types(code)
    }

    fn begin(
        &self,
        code: &Bytes,
        made: &'static BlobType,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        self.inner.begin(code, made, config, birth)
    }

    fn begin_linked(
        &self,
        declared: &'static Declared,
        config: &[u8],
        birth: Birth<'_>,
    ) -> Result<Box<dyn Runs>, Refused> {
        self.inner.begin_linked(declared, config, birth)
    }
}

/// Releases a [`GatedGuests`] compile gate when dropped so unwinding never deadlocks `Runners::drop`.
struct ReleaseGate(Arc<GatedGuests>);

impl Drop for ReleaseGate {
    fn drop(&mut self) {
        self.0.release();
    }
}

/// A program over `dir` using `guests`, started and settled past `Code` open.
fn program_with_guests(dir: &Dir, guests: Arc<dyn Guests>) -> Result<Harness<Headless>, Unheard> {
    let program: Program<Headless, _> =
        Headless::program().with_guests(guests).root_with::<Files>(dir.roots()).root::<Library>();

    Harness::of(program)
}

#[test]
fn publish_compiles_modules_on_a_compute_job_while_steps_keep_running() -> Result<(), Unheard> {
    // Catches `Library::publish_modules` compiling synchronously on the step thread (stalling frames and Wayland ping
    // handling), or failing to commit and publish once the background `CompileCode` job finishes.
    let dir = Dir::new("off-thread-publish", &[("echo.wasm", ECHO)]);
    let guests = Arc::new(GatedGuests::new(Some(ECHO_V2)));
    let mut harness = program_with_guests(&dir, Arc::clone(&guests) as Arc<dyn Guests>)?;
    let _release = guests.guard();
    harness.host().engine_mut().record_jobs();
    let opened = defaults(&mut harness, &[])?;
    assert_eq!(opened, Answered::Yes(Defaulted::Taken { published: 0, kept: 0 }));

    let first = head_blob(&mut harness, &echo::Mover::NAME);
    let mover = guest::<echo::Mover>(&mut harness, &first, false)?;
    harness.settle();
    dir.put("echo2.wasm", ECHO_V2);

    let step_thread = thread::current().id();
    let library = harness.root::<Library>();
    let asked = harness.ask(library, &PublishModules { paths: vec![FilePath::new("echo2.wasm")] })?;

    let mut saw_compile_job = false;
    waiting::until(BUDGET, || {
        harness.step();
        let started = harness
            .host()
            .engine_mut()
            .take_jobbed()
            .into_iter()
            .any(|jobbed| matches!(jobbed, Jobbed::Started { kind, .. } if kind == KindId::of::<CompileCode>()));
        saw_compile_job |= started;
        guests.has_entered()
    });
    assert!(saw_compile_job, "publish runs a `CompileCode` job");
    assert_eq!(guests.commits(), 1, "only startup `echo.wasm` has committed while `echo2.wasm` is still compiling");

    // While `echo2.wasm` is blocked inside `Guests::compile` on a compute worker, steps keep running and actors answer.
    let probed = harness.ask(mover, &echo::Probe)?;
    let Answered::Yes(report) = harness.answer(probed)? else {
        panic!("the mover answers while a publish is compiling off-thread");
    };
    assert_eq!(report.version, 1, "mover stays on v1 while v2 is compiling");

    guests.release();
    let Answered::Yes(ModulesPublished::Published { .. }) = harness.answer(asked)? else {
        panic!("publish completes once compilation finishes");
    };
    assert_eq!(head(&mut harness, &echo::Mover::NAME).as_deref(), Some(ECHO_V2));
    assert_eq!(guests.loads(), 0, "neither startup nor publish uses synchronous `Guests::load`");
    assert!(
        guests.compile_threads().iter().all(|&thread_id| thread_id != step_thread),
        "all compiles ran off the step thread"
    );
    Ok(())
}

#[test]
fn an_unfit_module_in_a_group_commits_none_of_its_siblings_and_leaves_heads_untouched() -> Result<(), Unheard> {
    // Catches `Library` committing modules one by one as compile jobs finish rather than waiting until every module in
    // the group has compiled, which would commit valid siblings of an unfit module with nothing published.
    let broken = b"\0asm, but no module";
    let dir = Dir::new("atomic-commit", &[("echo.wasm", ECHO)]);
    let guests = Arc::new(GatedGuests::new(Some(broken)));
    let mut harness = program_with_guests(&dir, Arc::clone(&guests) as Arc<dyn Guests>)?;
    let _release = guests.guard();
    let opened = defaults(&mut harness, &[])?;
    assert_eq!(opened, Answered::Yes(Defaulted::Taken { published: 0, kept: 0 }));
    let commits_before = guests.commits();
    assert_eq!(commits_before, 1, "startup committed `echo.wasm`");

    dir.put("good.wasm", ECHO_V2);
    dir.put("broken.wasm", broken);
    let library = harness.root::<Library>();
    let asked = harness
        .ask(library, &PublishModules { paths: vec![FilePath::new("good.wasm"), FilePath::new("broken.wasm")] })?;

    // Wait until `good.wasm` has finished compiling and `broken.wasm` is paused at the gate, then step so `Library`
    // takes in `good.wasm`'s `CompiledCode` before `broken.wasm` fails.
    waiting::until(BUDGET, || {
        harness.step();
        guests.compiles_finished() >= 2 && guests.has_entered()
    });
    harness.settle();
    assert_eq!(guests.commits(), commits_before, "`good.wasm` is held, not committed, while `broken.wasm` compiles");

    guests.release();
    let answered = harness.answer(asked)?;

    let Answered::Yes(ModulesPublished::Unloaded { path, why }) = answered else {
        panic!("the group with an unfit sibling is refused: {answered:?}");
    };
    assert_eq!((path, why), (FilePath::new("broken.wasm"), Unloaded::Unfit));
    assert_eq!(guests.commits(), commits_before, "no sibling of an unfit module is committed");
    assert_eq!(head(&mut harness, &echo::Mover::NAME).as_deref(), Some(ECHO), "existing head is untouched");

    // Defaults with an unfit sibling commits none of its modules either.
    let bad_defaults = defaults(&mut harness, &[ECHO_V2, broken])?;
    assert_eq!(bad_defaults, Answered::Yes(Defaulted::Unfit { module: 1 }));
    assert_eq!(guests.commits(), commits_before, "no sibling of an unfit default is committed");

    // A subsequent valid publish still works cleanly after cancelling and discarding the failed group.
    let asked_ok = harness.ask(library, &PublishModules { paths: vec![FilePath::new("good.wasm")] })?;
    let Answered::Yes(ModulesPublished::Published { .. }) = harness.answer(asked_ok)? else {
        panic!("subsequent valid publish succeeds");
    };
    assert_eq!(guests.commits(), commits_before + 1);
    assert_eq!(head(&mut harness, &echo::Mover::NAME).as_deref(), Some(ECHO_V2));
    Ok(())
}

#[test]
fn defaults_compile_off_thread_and_preserve_arrival_order_when_queued() -> Result<(), Unheard> {
    // Catches `Defaults` compiling synchronously on the step thread, or concurrent `Defaults` requests racing so a
    // faster second request takes heads ahead of an earlier one.
    let dir = Dir::new("defaults-order", &[]);
    let guests = Arc::new(GatedGuests::new(Some(ECHO)));
    let mut harness = program_with_guests(&dir, Arc::clone(&guests) as Arc<dyn Guests>)?;
    let _release = guests.guard();
    let opened = defaults(&mut harness, &[])?;
    assert_eq!(opened, Answered::Yes(Defaulted::Taken { published: 0, kept: 0 }));

    let library = harness.root::<Library>();
    let first_blob = harness.put(ECHO.to_vec())?;
    let second_blob = harness.put(ECHO_V2.to_vec())?;
    let first = harness.ask(library, &Defaults { modules: vec![first_blob] })?;
    let second = harness.ask(library, &Defaults { modules: vec![second_blob] })?;

    waiting::until(BUDGET, || {
        harness.step();
        guests.has_entered()
    });
    assert_eq!(guests.commits(), 0, "neither defaults batch has committed while the first is compiling");

    guests.release();
    let Answered::Yes(Defaulted::Taken { published, kept: 0 }) = harness.answer(first)? else {
        panic!("first defaults batch takes all heads");
    };
    assert!(published > 0);
    assert_eq!(harness.answer(second)?, Answered::Yes(Defaulted::Taken { published: 0, kept: published }));
    assert_eq!(head(&mut harness, &echo::Mover::NAME).as_deref(), Some(ECHO), "first defaults wins in arrival order");
    Ok(())
}
