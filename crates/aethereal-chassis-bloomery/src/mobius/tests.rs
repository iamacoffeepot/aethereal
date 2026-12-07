#![allow(clippy::disallowed_methods, reason = "a test makes and reads back its directory, outside the engine")]

use super::{DEFAULT_ACP_PROFILE, MOST_LOOP_ITERATIONS, MobiusSettings, Platform};
use aethereal_acp::protocol::AgentProfileName;
use aethereal_acp::{Acp, AgentProfile};
use aethereal_actor::Answered;
use aethereal_chassis_headless::waiting::{self, BUDGET};
use aethereal_chassis_headless::{FileRoots, Headless};
use aethereal_data::{Plain, Str, to_bytes};
use aethereal_files::Files;
use aethereal_http::{Http, HttpSettings};
use aethereal_library::Library;
use aethereal_link::{Link, LinkSettings};
use aethereal_mcp::Mcp;
use aethereal_mobius_acp::{AcpSessions, AcpStack};
use aethereal_mobius_effects::https::HttpsEffects;
use aethereal_mobius_effects::library::LibraryEffects;
use aethereal_mobius_effects::tools::ToolsEffects;
use aethereal_mobius_journal::{Append, Appended, Batch, Cause, GetHead, HeadIs, Journal, Seq};
use aethereal_mobius_program::Driver;
use aethereal_mobius_reactor::Reactors;
use aethereal_process::Processes;
use aethereal_secrets::Secrets;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{EngineSettings, Halted, Host, Lifecycle};
use aethereal_tcp::{Interface, Tcp};
use aethereal_tls::Tls;
use aethereal_tools::Tools;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::{env, fs, iter, process};

/// An environment of `vars` alone, as [`Platform::data_directory`] reads one.
fn environment<'vars>(vars: &'vars [(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + 'vars {
    move |name| vars.iter().find(|(set, _)| *set == name).map(|(_, value)| OsString::from(value))
}

#[test]
fn each_platform_keeps_bloomery_where_its_convention_says() {
    // Catches a platform reading another's variable, or joining the wrong directory beneath the one it reads.
    let home = [("HOME", "/home/someone"), ("APPDATA", "/roaming"), ("XDG_DATA_HOME", "/data")];

    assert_eq!(
        Platform::MacOs.data_directory(environment(&home)),
        Some(PathBuf::from("/home/someone/Library/Application Support/Bloomery"))
    );
    assert_eq!(Platform::Windows.data_directory(environment(&home)), Some(PathBuf::from("/roaming/Bloomery")));
    assert_eq!(Platform::Unix.data_directory(environment(&home)), Some(PathBuf::from("/data/bloomery")));
}

#[test]
fn a_unix_data_home_unset_empty_or_relative_falls_back_to_the_home_directory() {
    // Catches an empty or relative `XDG_DATA_HOME` taken as set, which the XDG specification says to ignore: an empty
    // one would keep the journal in the directory Bloomery happened to start in.
    let fallback = Some(PathBuf::from("/home/someone/.local/share/bloomery"));

    for data_home in [None, Some(""), Some("relative/data")] {
        let vars: Vec<(&str, &str)> =
            iter::once(("HOME", "/home/someone")).chain(data_home.map(|data| ("XDG_DATA_HOME", data))).collect();
        assert_eq!(Platform::Unix.data_directory(environment(&vars)), fallback, "XDG_DATA_HOME={data_home:?}");
    }
}

#[test]
fn a_platform_whose_variables_are_missing_or_empty_names_no_data_directory() {
    // Catches an empty `HOME` or `APPDATA` joined into a path relative to wherever Bloomery started.
    for platform in [Platform::MacOs, Platform::Windows, Platform::Unix] {
        assert_eq!(platform.data_directory(environment(&[])), None, "{platform:?} with nothing set");
        let empty = [("HOME", ""), ("APPDATA", ""), ("XDG_DATA_HOME", "")];
        assert_eq!(platform.data_directory(environment(&empty)), None, "{platform:?} with everything empty");
    }
}

#[test]
fn the_journal_and_the_view_snapshots_are_kept_apart_beneath_the_data_directory() {
    // Catches the snapshots written into the journal's own directory, or either one kept outside the data directory,
    // and the loop limit Bloomery raises left at the reactors' default.
    let settings = MobiusSettings::kept_in(Path::new("/data/bloomery"));

    assert_eq!(Path::new(&settings.journal.root), Path::new("/data/bloomery/journal"));
    assert_eq!(Path::new(&settings.reactors.view_snapshot_dir), Path::new("/data/bloomery/snapshots"));
    assert_eq!(settings.reactors.most_loop_iterations, MOST_LOOP_ITERATIONS);
    let agy = AgentProfileName::parse(Str::copy_str(DEFAULT_ACP_PROFILE)).expect("default ACP profile name");
    assert_eq!(settings.acp.profile(&agy), Some(&AgentProfile::agy(None)));
    assert_eq!(settings.acp_sessions.working_dir.as_str(), "/data/bloomery");
    assert_eq!(settings.acp_stack.interface, Interface::Loopback);
    assert_eq!(settings.acp_stack.port, 0);
}

#[test]
fn a_program_embedding_mobius_reads_its_flags_with_none_renamed() {
    // Catches two of the embedded roots' settings suggesting one flag, as the driver's and the reactors' do, left to
    // collide: Bloomery would then refuse every command line before it opened its window.
    let mobius = MobiusSettings::kept_in(Path::new("/data"));
    let program = Headless::program()
        .root_with::<Files>(files(Path::new("/data")))
        .root::<Library>()
        .root::<Tools>()
        .root::<Tcp>()
        .root::<Tls>()
        .root::<Http>()
        .root::<Secrets>()
        .root_with::<Journal>(mobius.journal)
        .root::<Driver>()
        .root_with::<Reactors>(mobius.reactors)
        .root::<HttpsEffects>()
        .root::<ToolsEffects>()
        .root::<LibraryEffects>()
        .root::<Processes>()
        .root_with::<Acp>(mobius.acp)
        .root::<Mcp>()
        .root_with::<AcpSessions>(mobius.acp_sessions)
        .root_with::<AcpStack>(mobius.acp_stack);
    let flags = program.flag_table();

    let Ok(flags) = flags else {
        panic!("the program's flags are read: {flags:?}");
    };
    for long in [
        "journal.root",
        "driver.max-wasm-stack-bytes",
        "reactors.max-wasm-stack-bytes",
        "secrets.vault-path",
        "acp.max-line-bytes",
        "mcp.most-tools",
    ] {
        assert!(flags.long(long).is_some(), "--{long} is a flag");
    }
}

/// A directory for one test, named for it, removed when dropped.
struct Dir(PathBuf);

impl Dir {
    /// An empty directory for `test`.
    fn new(test: &str) -> Self {
        let root = env::temp_dir().join(format!("aethereal-bloomery-{}-{test}", process::id()));
        let _ = fs::remove_dir_all(&root);

        Self(root)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// An event a person's request might leave.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.bloomery.asked")]
struct Asked {
    request: u32,
}

/// Where the file capability finds each namespace, beneath `dir`: its `Code` holds no module, so the library opens
/// with none.
fn files(dir: &Path) -> FileRoots {
    let at = |name: &str| dir.join(name).display().to_string();

    FileRoots { assets: at("assets"), save: at("save"), code: at("code"), cache: at("cache"), readers: 2 }
}

/// An engine large enough for HTTP's reads and blobs.
fn engine() -> EngineSettings {
    let http = HttpSettings::default();

    EngineSettings {
        read_limit: http.most_read_bytes().try_into().unwrap_or(u32::MAX),
        blob_bytes: http.most_blob_bytes().try_into().unwrap_or(u64::MAX),
        ..EngineSettings::default()
    }
}

/// Bloomery's embedded roots over its files, its library, its tools, and the TCP capability, on the headless host, keeping everything in `dir`,
/// with no hub: built and started.
fn embedded(dir: &Dir) -> Result<Harness<Headless>, Unheard> {
    let mobius = MobiusSettings::kept_in(&dir.0);
    let program = Headless::program()
        .with_engine(engine())
        .root_with::<Files>(files(&dir.0))
        .root::<Library>()
        .root::<Tools>()
        .root::<Tcp>()
        .root::<Tls>()
        .root::<Http>()
        .root::<Secrets>()
        .root_with::<Journal>(mobius.journal)
        .root::<Driver>()
        .root_with::<Reactors>(mobius.reactors)
        .root::<HttpsEffects>()
        .root::<ToolsEffects>()
        .root::<LibraryEffects>()
        .root::<Processes>()
        .root_with::<Acp>(mobius.acp)
        .root::<Mcp>()
        .root_with::<AcpSessions>(mobius.acp_sessions)
        .root_with::<AcpStack>(mobius.acp_stack);

    Harness::of(program)
}

/// Bloomery's roots that run with no window, in its order: its files, its library, its tools, the TCP capability, the embedded roots keeping
/// everything in `dir`, and its optional link, given no token, as Bloomery started by hand with no hub flags is: built
/// and started, on an engine that reads a whole frame of the link, as Bloomery's does.
fn standalone(dir: &Dir) -> Result<Harness<Headless>, Unheard> {
    let link = LinkSettings { optional: true, ..LinkSettings::default() };
    let engine = engine();
    let engine = EngineSettings { read_limit: engine.read_limit.max(link.most_bytes), ..engine };
    let mobius = MobiusSettings::kept_in(&dir.0);
    let program = Headless::program()
        .with_engine(engine)
        .root_with::<Files>(files(&dir.0))
        .root::<Library>()
        .root::<Tools>()
        .root::<Tcp>()
        .root::<Tls>()
        .root::<Http>()
        .root::<Secrets>()
        .root_with::<Journal>(mobius.journal)
        .root::<Driver>()
        .root_with::<Reactors>(mobius.reactors)
        .root::<HttpsEffects>()
        .root::<ToolsEffects>()
        .root::<LibraryEffects>()
        .root::<Processes>()
        .root_with::<Acp>(mobius.acp)
        .root::<Mcp>()
        .root_with::<AcpSessions>(mobius.acp_sessions)
        .root_with::<AcpStack>(mobius.acp_stack)
        .root_with::<Link>(link);

    Harness::of(program)
}

/// Commits the event a person's first request leaves to an empty journal, and answers whether it was.
fn commit_first(harness: &mut Harness<Headless>) -> Result<Answered<Appended>, Unheard> {
    let mut batch = Batch::new();
    batch.event(&Asked { request: 1 }, Cause::Seed)?;
    let journal = harness.root::<Journal>();
    let bytes = harness.put(to_bytes(&batch)?)?;
    let asked = harness.ask(journal, &Append { expect_head: Seq::ZERO, batch: bytes })?;

    harness.answer(asked)
}

/// Where the program `harness` steps stands.
fn lifecycle(harness: &mut Harness<Headless>) -> Lifecycle {
    harness.host().engine().lifecycle()
}

/// The journal's head, as it answers it.
fn head(harness: &mut Harness<Headless>) -> Result<Seq, Unheard> {
    let journal = harness.root::<Journal>();
    let asked = harness.ask(journal, &GetHead)?;
    let Answered::Yes(HeadIs { head }) = harness.answer(asked)? else {
        panic!("the journal answers its head");
    };

    Ok(head)
}

#[test]
fn bloomery_s_embedded_mobius_starts_with_no_hub_and_keeps_its_journal_across_a_restart() -> Result<(), Unheard> {
    // Catches an embedded root that cannot bootstrap on its own (one needing a hub, a root listed before what it
    // depends on, or an engine too small for HTTP), the driver, the reactors, the HTTPS, tools, or library effects left
    // unseated, and a journal that does not keep what it committed in the directory its settings name.
    let dir = Dir::new("restart");
    let mut harness = embedded(&dir)?;
    let _ = (
        harness.root::<Driver>(),
        harness.root::<Reactors>(),
        harness.root::<HttpsEffects>(),
        harness.root::<ToolsEffects>(),
        harness.root::<LibraryEffects>(),
        harness.root::<Processes>(),
        harness.root::<Acp>(),
        harness.root::<Mcp>(),
        harness.root::<AcpSessions>(),
        harness.root::<AcpStack>(),
    );
    let committed = Answered::Yes(Appended::Committed { first: Seq::new(1), head: Seq::new(1) });
    assert_eq!(commit_first(&mut harness)?, committed);
    drop(harness);

    let mut harness = embedded(&dir)?;
    assert_eq!(head(&mut harness)?, Seq::new(1), "the committed event is read back after the restart");
    assert!(dir.0.join("journal").is_dir(), "the journal is kept beneath the data directory");

    Ok(())
}

#[test]
fn bloomery_with_its_optional_link_runs_with_no_hub_token_and_stops_when_asked() -> Result<(), Unheard> {
    // Catches Bloomery's stack refusing to start with no `--link.hub-token`, as a link that is not optional does, and
    // an unlinked link that ends the program anyway, before the journal is asked or once it has committed; and a
    // program that, so linked, does not stop when its host asks it to, as a window closing does.
    let dir = Dir::new("standalone");
    let mut harness = standalone(&dir)?;
    let committed = Answered::Yes(Appended::Committed { first: Seq::new(1), head: Seq::new(1) });

    assert_eq!(commit_first(&mut harness)?, committed);
    assert_eq!(lifecycle(&mut harness), Lifecycle::Running, "the program runs on with no hub");

    harness.host().engine_mut().quit();
    waiting::until(BUDGET, || {
        harness.step();
        lifecycle(&mut harness) == Lifecycle::Stopped(Halted::Quit)
    });
    assert_eq!(lifecycle(&mut harness), Lifecycle::Stopped(Halted::Quit), "the program stops when asked");
    drop(harness);

    let mut harness = embedded(&dir)?;
    assert_eq!(head(&mut harness)?, Seq::new(1), "the committed event is kept once the program has stopped");

    Ok(())
}

/// [`Boot`](super::Boot) on Bloomery's own board, over its bundled defaults, its tools, and the embedded roots, on the
/// crate's test desk: its journal over a vault in memory a second launch is handed what the first kept, its code
/// directory in memory, and its jobs run inline, so each step is the test's own.
#[cfg(feature = "bundled")]
mod booting {
    use super::engine;
    use crate::mobius::{
        Boot, BootSettings, MAIN_SOURCE, RELEASE_HEAD, Release, ReleaseVersion, Stage, UPSTREAM_SOURCE,
    };
    use crate::tests::{Bench, run};
    use crate::{Desk, VoidBackdrop};
    use aethereal_actor::{Answered, Prepare, Render, Services, Spares, Tick, WallTime};
    use aethereal_chassis_headless::guest::Runtime;
    use aethereal_chassis_headless::waiting::{self, BUDGET};
    use aethereal_data::{Budget, FilePath, Kind, Plain, from_bytes};
    use aethereal_files::{
        ByteRange, Files, FilesConfig, Listing, ListingEntries, Namespace, Read, ReadPart, Reading, ReadingPart,
        Removing, Stat, Stating, Storage, Unlisted, Unread, Unremoved, Unwritten, Writing,
    };
    use aethereal_http::Http;
    use aethereal_library::Library;
    use aethereal_mobius_effects::https::HttpsEffects;
    use aethereal_mobius_effects::library::LibraryEffects;
    use aethereal_mobius_effects::lifecycle::Booted;
    use aethereal_mobius_effects::tools::ToolsEffects;
    use aethereal_mobius_journal::memory::Memory;
    use aethereal_mobius_journal::{
        ArtifactRead, Blob, EntriesRead, Entry, HeadBinding, Heads, Journal, JournalSettings, ReadArtifact,
        ReadEntries, Ref, Seq, Vault,
    };
    use aethereal_mobius_program::{Driver, DriverSettings, decode};
    use aethereal_mobius_reactor::{ReactorSettings, Reactors};
    use aethereal_render::Renderer;
    use aethereal_substrate::harness::{Harness, Steps, Unheard};
    use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Inline, Unbuilt};
    use aethereal_tcp::{Tcp, TcpSettings};
    use aethereal_tools::{LogsTool, Toolbox, Tools};
    use aethereal_ui::{BoardReply, CorkBoard, PinName, UnpinScreen};
    use aethereal_window::Windows;
    use core::future;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex, PoisonError};

    /// Bloomery's board's bundled defaults.
    type Board = (VoidBackdrop, Desk);

    /// The files root, its code directory served by the jobs the test runs.
    impl Bootstrap<Bench> for Files {
        const SECTION: &'static str = "files";
        type Settings = ();
        type Needs = ();
        type Provides = ();

        async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Bench, Self>) -> Result<(), Unbuilt> {
            cx.begin(&(), FilesConfig)?;

            Ok(())
        }
    }

    /// The TCP capability, which nothing here dials.
    impl Bootstrap<Bench> for Tcp {
        const SECTION: &'static str = "tcp";
        type Settings = TcpSettings;
        type Needs = ();
        type Provides = ();

        async fn bootstrap(
            settings: TcpSettings,
            (): (),
            cx: &mut Bootstrapping<'_, Bench, Self>,
        ) -> Result<(), Unbuilt> {
            let config = settings.config().map_err(|why| Unbuilt::Failed(Box::new(why)))?;
            cx.begin(&(), config)?;

            Ok(())
        }
    }

    /// The journal, its vault served by the jobs the test runs.
    impl Bootstrap<Bench> for Journal {
        const SECTION: &'static str = "journal";
        type Settings = JournalSettings;
        type Needs = ();
        type Provides = ();

        async fn bootstrap(
            settings: JournalSettings,
            (): (),
            cx: &mut Bootstrapping<'_, Bench, Self>,
        ) -> Result<(), Unbuilt> {
            cx.begin(&(), settings.config())?;

            Ok(())
        }
    }

    /// The driver, which runs no program here, so is served no executor.
    impl Bootstrap<Bench> for Driver {
        const SECTION: &'static str = "driver";
        type Settings = DriverSettings;
        type Needs = ();
        type Provides = ();

        async fn bootstrap(
            settings: DriverSettings,
            (): (),
            cx: &mut Bootstrapping<'_, Bench, Self>,
        ) -> Result<(), Unbuilt> {
            let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
            cx.begin(&(), config)?;

            Ok(())
        }
    }

    /// The reactors, none deployed here, so served no executor.
    impl Bootstrap<Bench> for Reactors {
        const SECTION: &'static str = "reactors";
        type Settings = ReactorSettings;
        type Needs = ();
        type Provides = ();

        async fn bootstrap(
            settings: ReactorSettings,
            (): (),
            cx: &mut Bootstrapping<'_, Bench, Self>,
        ) -> Result<(), Unbuilt> {
            let config = settings.config().map_err(|unfit| Unbuilt::Failed(Box::new(unfit)))?;
            cx.begin(&(), config)?;

            Ok(())
        }
    }

    /// A code directory in memory, served to the files root's jobs: it holds what the library writes, as a disk would.
    #[derive(Default)]
    struct MemoryCode {
        /// Locked as the files root's storage is reached through `&self` from the jobs that read and write it.
        files: Mutex<BTreeMap<FilePath, Vec<u8>>>,
    }

    impl Storage for MemoryCode {
        fn read<'a>(&'a self, _: Namespace, path: &'a FilePath, lent: Spares) -> Reading<'a> {
            let bytes =
                self.files.lock().unwrap_or_else(PoisonError::into_inner).get(path).cloned().ok_or(Unread::Missing);

            Box::pin(future::ready(Read { bytes, lent }))
        }

        fn read_range<'a>(
            &'a self,
            _: Namespace,
            path: &'a FilePath,
            range: ByteRange,
            lent: Spares,
        ) -> ReadingPart<'a> {
            let part =
                self.files.lock().unwrap_or_else(PoisonError::into_inner).get(path).map(|file| range.part_of(file));
            let part = part.ok_or(Unread::Missing);

            Box::pin(future::ready(ReadPart { part, lent }))
        }

        fn stat<'a>(&'a self, _: Namespace, path: &'a FilePath) -> Stating<'a> {
            let bytes = self.files.lock().unwrap_or_else(PoisonError::into_inner).get(path).map(Vec::len);
            let stat = bytes.map(|bytes| Stat { bytes: u64::try_from(bytes).unwrap_or(u64::MAX), modified: None });
            let stat = stat.ok_or(Unread::Missing);

            Box::pin(future::ready(stat))
        }

        fn write<'a>(&'a self, _: Namespace, path: &'a FilePath, bytes: Vec<u8>) -> Writing<'a> {
            self.files.lock().unwrap_or_else(PoisonError::into_inner).insert(path.clone(), bytes);

            Box::pin(future::ready(Ok(())))
        }

        fn append<'a>(&'a self, _: Namespace, path: &'a FilePath, bytes: Vec<u8>) -> Writing<'a> {
            self.files.lock().unwrap_or_else(PoisonError::into_inner).entry(path.clone()).or_default().extend(bytes);

            Box::pin(future::ready(Ok(())))
        }

        fn remove<'a>(&'a self, _: Namespace, path: &'a FilePath) -> Removing<'a> {
            let removed = self.files.lock().unwrap_or_else(PoisonError::into_inner).remove(path);

            Box::pin(future::ready(removed.map(drop).ok_or(Unremoved::Missing)))
        }

        fn open_staged<'a>(&'a self, _: u64, _: Namespace, _: &'a FilePath) -> Writing<'a> {
            Box::pin(future::ready(Err(Unwritten::Unavailable)))
        }

        fn write_staged(&self, _: u64, _: Vec<u8>) -> Writing<'_> {
            Box::pin(future::ready(Err(Unwritten::Unavailable)))
        }

        fn commit_staged(&self, _: u64) -> Writing<'_> {
            Box::pin(future::ready(Err(Unwritten::Unavailable)))
        }

        fn discard_staged(&self, _: u64) -> Writing<'_> {
            Box::pin(future::ready(Err(Unwritten::Unavailable)))
        }

        fn list(&self, _: Namespace) -> Listing<'_> {
            let paths = self.files.lock().unwrap_or_else(PoisonError::into_inner).keys().cloned().collect();

            Box::pin(future::ready(Ok(paths)))
        }

        /// It lists no entries, which nothing here asks for.
        fn list_entries<'a>(&'a self, _: Namespace, _: Option<&'a FilePath>) -> ListingEntries<'a> {
            Box::pin(future::ready(Err(Unlisted::Unavailable)))
        }
    }

    /// One launch of Bloomery's roots, in its order, its wall clock reading `started_millis`, its journal kept in
    /// `vault`: built, and its jobs run inline, but not yet stepped.
    fn launch(vault: Arc<Memory>, started_millis: u64) -> Result<Harness<Bench>, Unheard> {
        launch_with_boot(vault, started_millis, BootSettings::default())
    }

    fn launch_with_boot(
        vault: Arc<Memory>,
        started_millis: u64,
        boot_settings: BootSettings,
    ) -> Result<Harness<Bench>, Unheard> {
        let program = Bench::program()
            .with_cycle::<(Tick, Prepare, Render)>()
            .with_guests(Arc::new(Runtime::default()))
            .with_engine(engine())
            .root::<Windows>()
            .root::<Renderer>()
            .root::<Files>()
            .root::<Library>()
            .root::<Tools>()
            .root::<Tcp>()
            .root::<Http>()
            .root::<Journal>()
            .root::<Driver>()
            .root::<Reactors>()
            .root::<HttpsEffects>()
            .root::<ToolsEffects>()
            .root::<LibraryEffects>()
            .root::<CorkBoard<Board>>()
            .root::<Toolbox<(LogsTool,), Tools>>()
            .root_with::<Boot<Board>>(boot_settings)
            .draws::<(CorkBoard<Board>,)>();
        let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
        let mut harness = Harness::over(built)?;
        harness.set_wall_time(WallTime::from_millis(started_millis));
        let services = Services::none().with::<dyn Storage>(Arc::new(MemoryCode::default())).with::<dyn Vault>(vault);
        Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));

        Ok(harness)
    }

    /// Runs the launch a cycle at a time until `Boot` is done or the wait is spent, checking at every cycle that it has
    /// not left waiting for the board before the board pinned both its defaults, and answers with each stage it was
    /// seen in, in order, each once: the last is where it stood.
    fn booted(harness: &mut Harness<Bench>) -> Vec<Stage> {
        let boot = harness.root::<Boot<Board>>();
        let board = harness.root::<CorkBoard<Board>>();
        let mut seen = vec![Stage::WaitingBoard];
        waiting::until(BUDGET, || {
            run(harness, 1);
            let (Ok(stage), Ok(pinned)) =
                (harness.state(boot).map(Boot::stage), harness.state(board).map(|board| board.screens().len()))
            else {
                return false;
            };

            assert!(stage == Stage::WaitingBoard || pinned == 2, "boot left waiting at {stage:?} with {pinned} pinned");
            if seen.last() != Some(&stage) {
                seen.push(stage);
            }
            stage == Stage::Done
        });

        seen
    }

    /// Every entry of the launch's log.
    fn log(harness: &mut Harness<Bench>) -> Result<Vec<Entry>, Unheard> {
        let journal = harness.root::<Journal>();
        let mut entries: Vec<Entry> = Vec::new();
        loop {
            let since = entries.last().map_or(Seq::ZERO, |entry| entry.seq);
            let asked = harness.ask(journal, &ReadEntries { since, limit: 64 })?;
            let Answered::Yes(EntriesRead::Read { entries: page, .. }) = harness.answer(asked)? else {
                panic!("the journal reads its log");
            };
            let bytes = harness.read(&page).map(<[u8]>::to_vec).unwrap_or_default();
            let page = from_bytes::<Vec<Entry>>(&bytes, &mut Budget::new(1 << 22))?;
            if page.is_empty() {
                return Ok(entries);
            }
            entries.extend(page);
        }
    }

    /// The moment of each [`Booted`] in `entries`, in order.
    fn boots(entries: &[Entry]) -> Vec<u64> {
        entries
            .iter()
            .filter(|entry| entry.kind_key == Booted::KEY)
            .filter_map(|entry| decode::<Booted>(&entry.payload).ok())
            .map(|booted| booted.started_millis)
            .collect()
    }

    #[test]
    fn boot_journals_booted_once_after_the_board_is_ready_and_the_tools_have_listed() -> Result<(), Unheard> {
        // Catches `Boot` appending before the board has pinned its defaults or before the tools answered their list,
        // stopping short of the journal, appending at a moment other than the launch's, and appending again as the
        // board goes on telling it of changes once it is done.
        let mut harness = launch(Arc::new(Memory::default()), 1_000)?;

        let stages = booted(&mut harness);
        assert_eq!(stages.last(), Some(&Stage::Done), "boot finished: {stages:?}");
        let expected =
            [Stage::WaitingBoard, Stage::SyncingTools, Stage::Appending { started_millis: 1_000 }, Stage::Done];
        let mut order = expected.iter();
        assert!(stages.iter().all(|stage| order.any(|next| next == stage)), "stages in order: {stages:?}");
        assert_eq!(boots(&log(&mut harness)?), vec![1_000]);

        let board = harness.root::<CorkBoard<Board>>();
        let asked = harness.ask(board, &UnpinScreen { name: PinName::new("desk") })?;
        assert_eq!(harness.answer(asked)?, Answered::Yes(BoardReply::Done));
        harness.settle();
        assert_eq!(boots(&log(&mut harness)?), vec![1_000], "a change after booting journals nothing");

        Ok(())
    }

    #[test]
    fn each_launch_over_the_same_journal_journals_its_own_booted() -> Result<(), Unheard> {
        // Catches a relaunch whose `Booted` is refused because the journal already holds entries (appended against an
        // empty log's head and never retried at the one the journal says), or one appended twice.
        let mut harness = launch(Arc::new(Memory::default()), 1_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let first = log(&mut harness)?;
        drop(harness);

        let mut harness = launch(Arc::new(Memory::holding(first)), 2_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));

        assert_eq!(boots(&log(&mut harness)?), vec![1_000, 2_000]);

        Ok(())
    }

    /// Reads a typed artifact out of `Journal` by its `Ref<K>`.
    fn read_artifact<K: Plain>(harness: &mut Harness<Bench>, reference: Ref<K>) -> Result<K, Unheard> {
        let journal = harness.root::<Journal>();
        let asked = harness.ask(journal, &ReadArtifact { digest: reference.digest() })?;
        let Answered::Yes(ArtifactRead::Found { payload, .. }) = harness.answer(asked)? else {
            panic!("artifact {reference:?} is kept in the journal");
        };
        let bytes = harness.read(&payload).map(<[u8]>::to_vec).unwrap_or_default();

        Ok(from_bytes::<K>(&bytes, &mut Budget::new(bytes.len().saturating_mul(4).max(65_536)))?)
    }

    #[test]
    fn boot_seeds_genesis_release_once_and_skips_on_second_launch() -> Result<(), Unheard> {
        use aethereal_mobius_tree::archive::{
            ArchiveEntry, TreeArchive, default_workspace_filter, export_archive, materialize_archive, pack_archive,
            snapshot_directory,
        };
        use aethereal_mobius_tree::{BlobRead, Commit, Tree, TreePath, TreeRead};
        use core::cell::RefCell;
        use std::fs;

        struct HarnessStore<'harness>(RefCell<&'harness mut Harness<Bench>>);
        impl BlobRead for HarnessStore<'_> {
            type Error = String;
            fn read_blob(&self, reference: Ref<Blob>) -> Result<Blob, Self::Error> {
                read_artifact(&mut self.0.borrow_mut(), reference).map_err(|error| format!("{error:?}"))
            }
        }
        impl TreeRead for HarnessStore<'_> {
            type Error = String;
            fn read_tree(&self, reference: Ref<Tree>) -> Result<Tree, Self::Error> {
                read_artifact(&mut self.0.borrow_mut(), reference).map_err(|error| format!("{error:?}"))
            }
        }

        let dir = super::Dir::new("genesis");
        fs::create_dir_all(&dir.0).expect("create temp dir");
        let pack_path = dir.0.join("genesis.pack");
        let export_dir = dir.0.join("exported");

        let mut sample = TreeArchive::new();
        sample.entries.insert(
            TreePath::parse("Cargo.toml").expect("valid path"),
            ArchiveEntry::File(b"[workspace]\nmembers = [\"crates/demo\"]\n".to_vec()),
        );
        sample.entries.insert(
            TreePath::parse("crates/demo/src/lib.rs").expect("valid path"),
            ArchiveEntry::File(b"pub const MAGIC: u32 = 7;\n".to_vec()),
        );
        sample.entries.insert(
            TreePath::parse("scripts/build.sh").expect("valid path"),
            ArchiveEntry::Executable(b"#!/bin/sh\necho build\n".to_vec()),
        );
        fs::write(&pack_path, pack_archive(&sample).expect("pack")).expect("write pack");

        let settings =
            BootSettings { source_pack: pack_path.to_string_lossy().into_owned(), source_dir: String::new() };
        let vault = Arc::new(Memory::default());

        let mut harness = launch_with_boot(Arc::clone(&vault), 1_000, settings.clone())?;
        let stages = booted(&mut harness);
        assert_eq!(stages.last(), Some(&Stage::Done), "first launch completed: {stages:?}");

        let entries = log(&mut harness)?;
        assert_eq!(boots(&entries), vec![1_000]);

        let mut heads = Heads::new();
        for entry in &entries {
            heads.apply(entry).expect("fold head");
        }
        let HeadBinding::Current(release_ref) = heads.get(&RELEASE_HEAD) else {
            panic!("RELEASE_HEAD was set at genesis");
        };
        let HeadBinding::Current(upstream_ref) = heads.get(&UPSTREAM_SOURCE) else {
            panic!("UPSTREAM_SOURCE was set at genesis");
        };
        let HeadBinding::Current(main_ref) = heads.get(&MAIN_SOURCE) else {
            panic!("MAIN_SOURCE was set at genesis");
        };
        let release: Release = read_artifact(&mut harness, release_ref)?;
        assert_eq!(release.version, ReleaseVersion::current());
        assert_eq!(release.source, upstream_ref);
        assert_eq!(release.source, main_ref);
        #[cfg(feature = "bundled")]
        assert!(release.screens.contains_key("bloomery"), "bundled default shell screen recorded on Release");

        let commit: Commit = read_artifact(&mut harness, main_ref)?;
        assert!(commit.parents.is_empty());

        let exported = export_archive(&HarnessStore(RefCell::new(&mut harness)), commit.tree).expect("export tree");
        materialize_archive(&exported, &export_dir).expect("materialize exported workspace");
        let re_snapped = snapshot_directory(&export_dir, default_workspace_filter).expect("re-snapshot");
        assert_eq!(re_snapped, sample, "exported engine/main matches packed genesis workspace byte-for-byte");

        let first_count = entries.len();
        drop(harness);

        let mut harness = launch_with_boot(Arc::clone(&vault), 2_000, settings)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let entries_after = log(&mut harness)?;
        assert_eq!(boots(&entries_after), vec![1_000, 2_000]);
        assert_eq!(
            entries_after.len(),
            first_count + 1,
            "second launch appends only Booted, not a second genesis batch"
        );

        Ok(())
    }
}
