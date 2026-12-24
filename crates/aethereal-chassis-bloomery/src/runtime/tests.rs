#![allow(clippy::disallowed_methods, reason = "a test makes and reads back its directory, outside the engine")]

use super::{DEFAULT_ACP_PROFILE, MOST_LOOP_ITERATIONS, Platform, RuntimeSettings, SabiSeed, bloomery_agy_profile};
use aethereal_acp::Acp;
use aethereal_acp::protocol::AgentProfileName;
use aethereal_actor::{Answered, Fault, Tick, Turn, actor, path};
use aethereal_audio::{
    Audio, AudioTelemetry, CreateTrack, NoteOn, SetTransport, SubscribeTelemetry, TrackCreated, TrackId,
    TransportCommand,
};
use aethereal_bloomery_acp::{AcpSessions, AcpStack};
use aethereal_bloomery_build::BuildDriver;
use aethereal_bloomery_effects::https::HttpsEffects;
use aethereal_bloomery_effects::library::LibraryEffects;
use aethereal_bloomery_effects::tools::ToolsEffects;
use aethereal_bloomery_journal::{Append, Appended, Batch, Cause, GetHead, HeadIs, Journal, Seq};
use aethereal_bloomery_program::Driver;
use aethereal_bloomery_reactor::Reactors;
use aethereal_chassis_desktop::{Desktop, WindowSettings, WindowsSettings};
use aethereal_chassis_headless::{FileRoots, Headless};
use aethereal_data::{Plain, Str, text, to_bytes};
use aethereal_files::Files;
use aethereal_http::{Http, HttpSettings};
use aethereal_library::Library;
use aethereal_link::{Link, LinkSettings};
use aethereal_mcp::Mcp;
use aethereal_pace::Pacer;
use aethereal_process::Processes;
use aethereal_render::Renderer;
use aethereal_secrets::Secrets;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, EngineSettings, Halted, Host, Lifecycle, Unbuilt};
use aethereal_tcp::{Interface, Tcp};
use aethereal_tls::Tls;
use aethereal_tools::Tools;
use aethereal_wasi::Wasi;
use aethereal_window::{Mode, Windows};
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
    // the loop limit Bloomery raises left at the reactors' default, and an executor of WebAssembly left keeping its
    // modules apart from the one directory the others share, or in none.
    let settings = RuntimeSettings::kept_in(Path::new("/data/bloomery"));

    assert_eq!(Path::new(&settings.journal.root), Path::new("/data/bloomery/journal"));
    assert_eq!(Path::new(&settings.reactors.view_snapshot_dir), Path::new("/data/bloomery/snapshots"));
    assert_eq!(settings.reactors.most_loop_iterations, MOST_LOOP_ITERATIONS);
    let caches = [&settings.wasi.cache_dir, &settings.driver.cache_dir, &settings.reactors.cache_dir];
    assert_eq!(caches, [&settings.cache_dir; 3], "every executor keeps its modules in the one directory");
    let agy = AgentProfileName::parse(Str::copy_str(DEFAULT_ACP_PROFILE)).expect("default ACP profile name");
    assert_eq!(settings.acp.profile(&agy), Some(&bloomery_agy_profile()));
    assert_eq!(settings.acp_sessions.working_dir.as_str(), "/data/bloomery");
    assert_eq!(settings.acp_stack.interface, Interface::Loopback);
    assert_eq!(settings.acp_stack.port, 0);
}

#[test]
fn a_program_embedding_the_runtime_reads_its_flags_with_none_renamed() {
    // Catches two of the embedded roots' settings suggesting one flag, as the driver's, the reactors', the WASI
    // root's, and the build driver's do, left to collide: Bloomery would then refuse every command line before it opened its window.
    let runtime = RuntimeSettings::kept_in(Path::new("/data"));
    let program = Headless::program()
        .root::<Audio>()
        .root_with::<Files>(files(Path::new("/data")))
        .root::<Library>()
        .root::<Tools>()
        .root::<Tcp>()
        .root::<Tls>()
        .root::<Http>()
        .root::<Secrets>()
        .root_with::<Journal>(runtime.journal)
        .root_with::<Wasi>(runtime.wasi)
        .root_with::<BuildDriver>(runtime.build)
        .root_with::<SabiSeed>(runtime.sabi)
        .root_with::<Driver>(runtime.driver)
        .root_with::<Reactors>(runtime.reactors)
        .root::<HttpsEffects>()
        .root::<ToolsEffects>()
        .root::<LibraryEffects>()
        .root::<Processes>()
        .root_with::<Acp>(runtime.acp)
        .root::<Mcp>()
        .root_with::<AcpSessions>(runtime.acp_sessions)
        .root_with::<AcpStack>(runtime.acp_stack);
    let flags = program.flag_table();

    let Ok(flags) = flags else {
        panic!("the program's flags are read: {flags:?}");
    };
    for long in [
        "audio.sample-rate-hertz",
        "audio.max-voices",
        "audio.max-tracks",
        "audio.assets-dir",
        "journal.root",
        "driver.max-wasm-stack-bytes",
        "reactors.max-wasm-stack-bytes",
        "wasi.max-wasm-stack-bytes",
        "build.max-wasm-stack-bytes",
        "driver.cache-dir",
        "reactors.cache-dir",
        "wasi.cache-dir",
        "sabi.toolchain-dir",
        "sabi.sysroot-bundle",
        "sabi.libraries-bundle",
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
        blob_bytes: 1 << 28,
        ..EngineSettings::default()
    }
}

/// Bloomery's embedded roots over its files, its library, its tools, and the TCP capability, on the headless host, keeping everything in `dir`,
/// with no hub: built and started.
fn embedded(dir: &Dir) -> Result<Harness<Headless>, Unheard> {
    let runtime = RuntimeSettings::kept_in(&dir.0);
    let program = Headless::program()
        .with_engine(engine())
        .root_with::<Files>(files(&dir.0))
        .root::<Library>()
        .root::<Tools>()
        .root::<Tcp>()
        .root::<Tls>()
        .root::<Http>()
        .root::<Secrets>()
        .root_with::<Journal>(runtime.journal)
        .root::<Driver>()
        .root_with::<Reactors>(runtime.reactors)
        .root::<HttpsEffects>()
        .root::<ToolsEffects>()
        .root::<LibraryEffects>()
        .root::<Processes>()
        .root_with::<Acp>(runtime.acp)
        .root::<Mcp>()
        .root_with::<AcpSessions>(runtime.acp_sessions)
        .root_with::<AcpStack>(runtime.acp_stack);

    Harness::of(program)
}

/// Bloomery's roots that run with no window, in its order: its files, its library, its tools, the TCP capability, the embedded roots keeping
/// everything in `dir`, and its optional link, given no token, as Bloomery started by hand with no hub flags is: built
/// and started, on an engine that reads a whole frame of the link, as Bloomery's does.
fn standalone(dir: &Dir) -> Result<Harness<Headless>, Unheard> {
    let link = LinkSettings { optional: true, ..LinkSettings::default() };
    let engine = engine();
    let engine = EngineSettings { read_limit: engine.read_limit.max(link.most_bytes), ..engine };
    let runtime = RuntimeSettings::kept_in(&dir.0);
    let program = Headless::program()
        .with_engine(engine)
        .root_with::<Files>(files(&dir.0))
        .root::<Library>()
        .root::<Tools>()
        .root::<Tcp>()
        .root::<Tls>()
        .root::<Http>()
        .root::<Secrets>()
        .root_with::<Journal>(runtime.journal)
        .root::<Driver>()
        .root_with::<Reactors>(runtime.reactors)
        .root::<HttpsEffects>()
        .root::<ToolsEffects>()
        .root::<LibraryEffects>()
        .root::<Processes>()
        .root_with::<Acp>(runtime.acp)
        .root::<Mcp>()
        .root_with::<AcpSessions>(runtime.acp_sessions)
        .root_with::<AcpStack>(runtime.acp_stack)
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
fn bloomery_s_embedded_runtime_starts_with_no_hub_and_keeps_its_journal_across_a_restart() -> Result<(), Unheard> {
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
    let stopped =
        harness.wait_until(|harness| Ok((lifecycle(harness) == Lifecycle::Stopped(Halted::Quit)).then_some(())));
    assert!(stopped.is_ok(), "the program stops when asked: {:?}", lifecycle(&mut harness));
    drop(harness);

    let mut harness = embedded(&dir)?;
    assert_eq!(head(&mut harness)?, Seq::new(1), "the committed event is kept once the program has stopped");

    Ok(())
}

/// [`Boot`](super::Boot) on Bloomery's own board, over its bundled defaults, its tools, and the embedded roots, on the
/// crate's test desk: its journal over a vault in memory a second launch is handed what the first kept, its code
/// directory in memory, and its jobs run inline, so each step is the test's own.
#[cfg(feature = "bundled")]
pub mod booting {
    use super::engine;
    use crate::runtime::{
        ACTIVE_REACTORS, Boot, BootSettings, MAIN_SOURCE, RELEASE_HEAD, Release, ReleaseVersion, Stage,
        TREE_PROGRAMS_KEY, UPSTREAM_SOURCE,
    };
    use crate::tests::{Bench, run};
    use crate::{Desk, VoidBackdrop};
    use aethereal_acp::Acp;
    use aethereal_actor::{Answered, Prepare, Render, ServiceFuture, Services, Spares, Tick, WallTime};
    use aethereal_bloomery_acp::AcpSessions;
    use aethereal_bloomery_effects::https::HttpsEffects;
    use aethereal_bloomery_effects::library::LibraryEffects;
    use aethereal_bloomery_effects::lifecycle::Booted;
    use aethereal_bloomery_effects::tools::ToolsEffects;
    use aethereal_bloomery_journal::memory::Memory;
    use aethereal_bloomery_journal::{
        Append, ArtifactRead, Batch, Blob, EntriesRead, Entry, GetHead, HeadBinding, HeadIs, Heads, Journal,
        ReadArtifact, ReadEntries, Ref, Seq, Vault,
    };
    use aethereal_bloomery_program::{Driver, decode};
    use aethereal_bloomery_reactor::Reactors;
    use aethereal_chassis_headless::guest::Runtime;
    use aethereal_data::{Budget, FilePath, Kind, Plain, from_bytes, to_bytes};
    use aethereal_files::{
        ByteRange, Files, FilesConfig, Listing, ListingEntries, Namespace, Read, ReadPart, Reading, ReadingPart,
        Removing, Stat, Stating, Storage, Unlisted, Unread, Unremoved, Unwritten, Writing,
    };
    use aethereal_http::Http;
    use aethereal_library::Library;
    use aethereal_mcp::Mcp;
    use aethereal_process::Processes;
    use aethereal_render::Renderer;
    use aethereal_substrate::harness::{Harness, Steps, Unheard};
    use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Inline, InlineBlocking, Unbuilt};
    use aethereal_tcp::{Tcp, TcpSettings};
    use aethereal_tools::{EngineStatsTool, LogsTool, RecentStallsTool, Toolbox, Tools};
    use aethereal_ui::{BoardReply, CorkBoard, PinName, UnpinScreen};
    use aethereal_window::Windows;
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

    /// A code directory in memory, served to the files root's jobs: it holds what the library writes, as a disk would.
    #[derive(Default)]
    pub struct MemoryCode {
        /// Locked as the files root's storage is reached through `&self` from the jobs that read and write it.
        files: Mutex<BTreeMap<FilePath, Vec<u8>>>,
    }

    impl Storage for MemoryCode {
        fn read<'a>(&'a self, _: Namespace, path: &'a FilePath, lent: Spares) -> Reading<'a> {
            let bytes =
                self.files.lock().unwrap_or_else(PoisonError::into_inner).get(path).cloned().ok_or(Unread::Missing);

            ServiceFuture::ready(Read { bytes, lent })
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

            ServiceFuture::ready(ReadPart { part, lent })
        }

        fn stat<'a>(&'a self, _: Namespace, path: &'a FilePath) -> Stating<'a> {
            let bytes = self.files.lock().unwrap_or_else(PoisonError::into_inner).get(path).map(Vec::len);
            let stat = bytes.map(|bytes| Stat { bytes: u64::try_from(bytes).unwrap_or(u64::MAX), modified: None });
            let stat = stat.ok_or(Unread::Missing);

            ServiceFuture::ready(stat)
        }

        fn write<'a>(&'a self, _: Namespace, path: &'a FilePath, bytes: Vec<u8>) -> Writing<'a> {
            self.files.lock().unwrap_or_else(PoisonError::into_inner).insert(path.clone(), bytes);

            ServiceFuture::ready(Ok(()))
        }

        fn append<'a>(&'a self, _: Namespace, path: &'a FilePath, bytes: Vec<u8>) -> Writing<'a> {
            self.files.lock().unwrap_or_else(PoisonError::into_inner).entry(path.clone()).or_default().extend(bytes);

            ServiceFuture::ready(Ok(()))
        }

        fn remove<'a>(&'a self, _: Namespace, path: &'a FilePath) -> Removing<'a> {
            let removed = self.files.lock().unwrap_or_else(PoisonError::into_inner).remove(path);

            ServiceFuture::ready(removed.map(drop).ok_or(Unremoved::Missing))
        }

        fn open_staged<'a>(&'a self, _: u64, _: Namespace, _: &'a FilePath) -> Writing<'a> {
            ServiceFuture::ready(Err(Unwritten::Unavailable))
        }

        fn write_staged(&self, _: u64, _: Vec<u8>) -> Writing<'_> {
            ServiceFuture::ready(Err(Unwritten::Unavailable))
        }

        fn commit_staged(&self, _: u64) -> Writing<'_> {
            ServiceFuture::ready(Err(Unwritten::Unavailable))
        }

        fn discard_staged(&self, _: u64) -> Writing<'_> {
            ServiceFuture::ready(Err(Unwritten::Unavailable))
        }

        fn list(&self, _: Namespace) -> Listing<'_> {
            let paths = self.files.lock().unwrap_or_else(PoisonError::into_inner).keys().cloned().collect();

            ServiceFuture::ready(Ok(paths))
        }

        /// It lists no entries, which nothing here asks for.
        fn list_entries<'a>(&'a self, _: Namespace, _: Option<&'a FilePath>) -> ListingEntries<'a> {
            ServiceFuture::ready(Err(Unlisted::Unavailable))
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
            .root::<Processes>()
            .root::<Acp>()
            .root::<Mcp>()
            .root::<AcpSessions>()
            .root::<crate::StageBus>()
            .root::<CorkBoard<Board>>()
            .root::<Toolbox<(LogsTool, EngineStatsTool, RecentStallsTool), Tools>>()
            .root_with::<Boot<Board>>(boot_settings)
            .draws::<(CorkBoard<Board>,)>();
        let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
        let mut harness = Harness::over(built)?;
        harness.set_wall_time(WallTime::from_millis(started_millis));
        let services = Services::none().with::<dyn Storage>(Arc::new(MemoryCode::default())).with::<dyn Vault>(vault);
        Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
        // The compilers' blocking turns run inline between steps, as a browser's do (ADR-0072).
        Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

        Ok(harness)
    }

    /// Runs the launch a cycle at a time until `Boot` is done or the wait is spent, checking at every cycle that it has
    /// not left waiting for the board before the board pinned both its defaults, and answers with each stage it was
    /// seen in, in order, each once: the last is where it stood.
    fn booted(harness: &mut Harness<Bench>) -> Vec<Stage> {
        let boot = harness.root::<Boot<Board>>();
        let board = harness.root::<CorkBoard<Board>>();
        let mut seen = vec![Stage::WaitingBoard];
        let _ = harness.wait_until(|harness| {
            run(harness, 1);
            let stage = harness.state(boot)?.stage();
            let pinned = harness.state(board)?.screens().len();

            assert!(stage == Stage::WaitingBoard || pinned == 2, "boot left waiting at {stage:?} with {pinned} pinned");
            if seen.last() != Some(&stage) {
                seen.push(stage);
            }
            Ok((stage == Stage::Done).then_some(()))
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

    /// Counts how many `HeadMoved` entries in `entries` move `RELEASE_HEAD`.
    fn release_head_moves(entries: &[Entry]) -> usize {
        use aethereal_bloomery_journal::HeadMoved;

        entries
            .iter()
            .filter(|entry| entry.kind_key == HeadMoved::KEY)
            .filter_map(|entry| decode::<HeadMoved>(&entry.payload).ok())
            .filter(|moved| moved.symbol == RELEASE_HEAD.symbol())
            .count()
    }

    /// Appends `batch` to the launch's journal at its head, and settles what it set going.
    fn append(harness: &mut Harness<Bench>, batch: &Batch) -> Result<(), Unheard> {
        let journal = harness.root::<Journal>();
        let asked = harness.ask(journal, &GetHead)?;
        let Answered::Yes(HeadIs { head }) = harness.answer(asked)? else {
            panic!("the journal answers its head");
        };
        let bytes = harness.put(to_bytes(batch)?)?;
        let asked = harness.ask(journal, &Append { expect_head: head, batch: bytes })?;
        let Answered::Yes(_) = harness.answer(asked)? else {
            panic!("the journal appends at its head");
        };
        harness.settle();

        Ok(())
    }

    #[test]
    fn the_agent_s_list_screens_reads_the_live_board_through_the_engine_s_tools() -> Result<(), Unheard> {
        // Catches `BoardScreens` left out of the bundle, refused the tools effect it declares, or answering with
        // anything but what the board itself lists: its own path, the window it spans, and each screen's actor path
        // beneath it.
        use aethereal_bloomery_journal::Cause;
        use aethereal_bloomery_program::{Fault, Requested, Transition};
        use aethereal_bloomery_programs::BoardScreens;
        use aethereal_data::{ActorPath, PathSegment};
        use aethereal_ui::{ListScreens, PinLayer, ScreenList};

        let mut harness = launch(Arc::new(Memory::default()), 1_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));

        let mut batch = Batch::new();
        let wasm = super::super::release::bundled_programs_wasm().expect("the programs bundle is built in");
        let bundle = batch.stage(&Blob(wasm.to_vec()))?;
        let input = batch.stage(&ListScreens)?;
        batch.event(&Requested::for_program::<BoardScreens>(bundle, input), Cause::Seed)?;
        append(&mut harness, &batch)?;

        let ran = harness.wait_until(|harness| {
            run(harness, 1);
            let entries = log(harness)?;
            let faulted = entries
                .iter()
                .filter(|entry| entry.kind_key == Fault::KEY)
                .find_map(|entry| decode::<Fault>(&entry.payload).ok());
            assert_eq!(faulted, None, "the program ran");
            let made = entries
                .iter()
                .filter(|entry| entry.kind_key == Transition::KEY)
                .filter_map(|entry| decode::<Transition>(&entry.payload).ok())
                .find_map(|transition| transition.result_for::<BoardScreens>());

            Ok(made)
        });
        let Ok(made) = ran else {
            panic!("the program made no result: {ran:?}");
        };
        let listed: ScreenList = read_artifact(&mut harness, made)?;

        let board = harness.root::<CorkBoard<Board>>();
        let board_path = ActorPath::from_root(&PathSegment::new(CorkBoard::<Board>::NAME, &()));
        assert_eq!(listed.board, board_path);
        assert_eq!(listed.viewport, harness.state(board)?.viewport());
        assert_eq!(listed.screens, harness.state(board)?.screens());
        let named: Vec<(String, PinLayer)> =
            listed.screens.iter().map(|screen| (screen.name.to_string(), screen.layer)).collect();
        assert_eq!(named, [(String::from("void"), PinLayer::Back), (String::from("desk"), PinLayer::Top)]);
        for screen in &listed.screens {
            assert_eq!(screen.actor.parent(), Some(board_path.clone()), "{screen:?} stands beneath the board");
            assert_eq!(screen.actor.last().kind(), &screen.kind);
        }

        Ok(())
    }

    #[test]
    fn the_agent_s_inspect_tools_forward_logs_stats_and_capture_frame() -> Result<(), Unheard> {
        // Catches `ReadRecentProgram`, `EngineStatsProgram`, and `CaptureFrameProgram` left out of the programs
        // bundle, mis-wired against `ToolsEffects`, or dropping the PNG blob from `CaptureFrameProgram`'s
        // `MediaResult`.
        use aethereal_bloomery_journal::Cause;
        use aethereal_bloomery_llm::{MediaResult, MediaType};
        use aethereal_bloomery_program::{Fault, Requested, Transition};
        use aethereal_bloomery_programs::{
            CaptureFrameProgram, EngineStatsProgram, ReadRecentProgram, RecentStallsProgram,
        };
        use aethereal_data::{Budget, Schema as _, SchemaNodes, from_bytes, from_json, text};
        use aethereal_render::Capture;
        use aethereal_tools::{
            Call, Called, EngineFigures, Offer, Offered, ReadEngineStats, ReadRecent, ReadRecentStalls, RecentLog,
            RecentStallsReport, ToolSheet, Tooling,
        };

        let mut harness = launch(Arc::new(Memory::default()), 1_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));

        // Offer a stand-in `capture_frame` worker on `Tools` so we verify `CaptureFrameProgram`'s PNG staging and
        // `MediaResult` output without needing a hardware GPU adapter.
        let tools_root = harness.root::<Tools>();
        let worker = harness.protocol::<Tooling>();
        let offered = harness.ask(tools_root, &Offer { tools: vec![ToolSheet::of_spec::<Capture>()], worker })?;
        assert_eq!(harness.answer(offered)?, Answered::Yes(Offered::Yes));

        let capture_bytes =
            from_json(&SchemaNodes::of(&Capture::SHAPE), r#"{"window":"0","longest":256}"#, &mut Budget::new(1024))
                .unwrap_or_else(|error| panic!("capture input encodes from JSON: {error}"));
        let capture_input: Capture = from_bytes(&capture_bytes, &mut Budget::new(1024))
            .unwrap_or_else(|error| panic!("capture input decodes from bytes: {error}"));

        let mut batch = Batch::new();
        let wasm = super::super::release::bundled_programs_wasm().expect("the programs bundle is built in");
        let bundle = batch.stage(&Blob(wasm.to_vec()))?;
        let recent_in = batch.stage(&ReadRecent { since: None, level: None, contains: None, most: Some(5) })?;
        let stats_in = batch.stage(&ReadEngineStats { most: Some(4) })?;
        let stalls_in =
            batch.stage(&ReadRecentStalls { order: None, detail: None, most: Some(4), min_millis: None })?;
        let capture_in = batch.stage(&capture_input)?;
        batch.event(&Requested::for_program::<ReadRecentProgram>(bundle, recent_in), Cause::Seed)?;
        batch.event(&Requested::for_program::<EngineStatsProgram>(bundle, stats_in), Cause::Seed)?;
        batch.event(&Requested::for_program::<RecentStallsProgram>(bundle, stalls_in), Cause::Seed)?;
        batch.event(&Requested::for_program::<CaptureFrameProgram>(bundle, capture_in), Cause::Seed)?;
        append(&mut harness, &batch)?;

        let png_bytes = b"\x89PNG-test-frame".to_vec();
        let call = harness.asked::<Call>()?;
        assert_eq!(call.request.tool, "capture_frame");
        let png = harness.put(png_bytes.clone())?;
        harness.reply(call, &Called::Image { png, text: text!("640x480") })?;

        let ran = harness.wait_until(|harness| {
            run(harness, 1);
            let entries = log(harness)?;
            let faulted = entries
                .iter()
                .filter(|entry| entry.kind_key == Fault::KEY)
                .find_map(|entry| decode::<Fault>(&entry.payload).ok());
            assert_eq!(faulted, None, "every inspect program runs without faulting");
            let transitions: Vec<Transition> = entries
                .iter()
                .filter(|entry| entry.kind_key == Transition::KEY)
                .filter_map(|entry| decode::<Transition>(&entry.payload).ok())
                .collect();
            let recent = transitions.iter().find_map(Transition::result_for::<ReadRecentProgram>);
            let stats = transitions.iter().find_map(Transition::result_for::<EngineStatsProgram>);
            let stalls = transitions.iter().find_map(Transition::result_for::<RecentStallsProgram>);
            let capture = transitions.iter().find_map(Transition::result_for::<CaptureFrameProgram>);

            Ok(recent.zip(stats).zip(stalls).zip(capture).map(|(((r, s), st), c)| (r, s, st, c)))
        });
        let Ok((recent_ref, stats_ref, stalls_ref, capture_ref)) = ran else {
            panic!("inspect programs did not settle: {ran:?}");
        };
        let recent: RecentLog = read_artifact(&mut harness, recent_ref)?;
        assert!(recent.next > 0 || recent.entries.is_empty());
        let stats: EngineFigures = read_artifact(&mut harness, stats_ref)?;
        assert!(stats.blobs.most > 0);
        let stalls: RecentStallsReport = read_artifact(&mut harness, stalls_ref)?;
        assert!(stalls.recorded_turns > 0);
        let media: MediaResult = read_artifact(&mut harness, capture_ref)?;
        assert_eq!(media.text, text!("640x480"));
        assert_eq!(media.attachments.len(), 1);
        assert_eq!(media.attachments[0].media_type, MediaType::ImagePng);
        let stored_png: Blob = read_artifact(&mut harness, media.attachments[0].data)?;
        assert_eq!(stored_png.0, png_bytes);

        Ok(())
    }

    fn assert_bundled_genesis(harness: &mut Harness<Bench>, heads: &Heads, release: &Release) -> Result<(), Unheard> {
        use aethereal_bloomery_llm::{SessionReactor, SessionView};
        use aethereal_bloomery_reactor::{Reactor as _, ReactorSet, View as _};
        use aethereal_bloomery_reactors::DeskReactor;
        use aethereal_bloomery_views::GenesisView;

        assert!(release.screens.contains_key("bloomery"), "bundled default shell screen recorded on Release");
        assert!(
            release.screens.contains_key("backdrop"),
            "bundled back layer recorded on Release as a module of its own"
        );
        assert!(release.programs.contains_key(TREE_PROGRAMS_KEY), "bundled tree programs module recorded on Release");
        let HeadBinding::Current(reactors_ref) = heads.get(&ACTIVE_REACTORS) else {
            panic!("ACTIVE_REACTORS was set at genesis");
        };
        assert_eq!(reactors_ref, release.reactors);
        let active_set: ReactorSet = read_artifact(harness, reactors_ref)?;
        assert!(active_set.views.contains_key(&SessionView::NAME));
        assert!(active_set.views.contains_key(&GenesisView::NAME));
        assert!(active_set.reactors.contains_key(&SessionReactor::NAME));
        assert!(active_set.reactors.contains_key(&DeskReactor::NAME));

        Ok(())
    }

    #[test]
    fn boot_seeds_genesis_release_once_and_skips_on_second_launch() -> Result<(), Unheard> {
        use aethereal_bloomery_tree::archive::{
            ArchiveEntry, TreeArchive, default_workspace_filter, export_archive, materialize_archive, pack_archive,
            snapshot_directory,
        };
        use aethereal_bloomery_tree::{BlobRead, Commit, Tree, TreePath, TreeRead};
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
            BootSettings { source_pack: pack_path.to_string_lossy().into_owned(), ..BootSettings::default() };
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
        assert_bundled_genesis(&mut harness, &heads, &release)?;

        let commit: Commit = read_artifact(&mut harness, main_ref)?;
        assert!(commit.parents.is_empty());

        let exported = export_archive(&HarnessStore(RefCell::new(&mut harness)), commit.tree).expect("export tree");
        materialize_archive(&exported, &export_dir).expect("materialize exported workspace");
        let re_snapped = snapshot_directory(&export_dir, default_workspace_filter).expect("re-snapshot");
        assert_eq!(re_snapped, sample, "exported engine/main matches packed genesis workspace byte-for-byte");

        assert_eq!(release_head_moves(&entries), 1);
        drop(harness);

        let mut harness = launch_with_boot(Arc::clone(&vault), 2_000, settings)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let entries_after = log(&mut harness)?;
        assert_eq!(boots(&entries_after), vec![1_000, 2_000]);
        assert_eq!(release_head_moves(&entries_after), 1, "second launch appends Booted without re-seeding genesis");

        Ok(())
    }

    #[test]
    fn boot_seeds_empty_genesis_once_when_enabled_with_no_pack() -> Result<(), Unheard> {
        let settings = BootSettings { seed_empty_genesis: true, ..BootSettings::default() };
        let vault = Arc::new(Memory::default());

        let mut harness = launch_with_boot(Arc::clone(&vault), 1_000, settings.clone())?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let entries = log(&mut harness)?;
        let mut heads = Heads::new();
        for entry in &entries {
            heads.apply(entry).expect("fold head");
        }
        assert!(matches!(heads.get(&RELEASE_HEAD), HeadBinding::Current(_)));
        assert!(matches!(heads.get(&MAIN_SOURCE), HeadBinding::Current(_)));
        assert!(matches!(heads.get(&ACTIVE_REACTORS), HeadBinding::Current(_)));
        assert_eq!(release_head_moves(&entries), 1);
        drop(harness);

        let mut harness = launch_with_boot(Arc::clone(&vault), 2_000, settings)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let entries_after = log(&mut harness)?;
        assert_eq!(boots(&entries_after), vec![1_000, 2_000]);
        assert_eq!(release_head_moves(&entries_after), 1);

        Ok(())
    }
}

/// The desk's request markup as the agent reads it: the prompt text [`format_desk_prompt`] makes of a [`DeskRequested`].
mod desk_prompt {
    use aethereal_bloomery_views::{
        DeskId, DeskRequested, DeskSession, InspectedElement, PickPin, PinTarget, ScreenOf, Stroke,
        format_attachment_badge, format_desk_prompt,
    };
    use aethereal_data::{ActorPath, KindName, Str, text};
    use aethereal_math::{Rect2, Vec2};

    /// A request of `text` over a 1280 by 800 viewport, carrying `strokes` and `pins`.
    fn requested(text_body: &'static str, strokes: Vec<Stroke>, pins: Vec<PickPin>) -> DeskRequested {
        DeskRequested {
            session: DeskSession::first(DeskId(text!("desk"))),
            text: Str::from_static(text_body),
            viewport: Vec2::new(1280.0, 800.0),
            strokes,
            pins,
            media: Vec::new(),
        }
    }

    /// The desk's 43rd message bubble, inspected where the desk stands beneath the board.
    fn message_bubble() -> PickPin {
        PickPin {
            id: 2,
            label: Str::from_static(":desk/msg_43:"),
            at: Vec2::new(500.0, 240.0),
            target: PinTarget::Element(InspectedElement {
                screen: ScreenOf {
                    name: Some(Str::from_static("desk")),
                    kind: KindName::new("bloomery.desk"),
                    actor: ActorPath::new("aether.ui.cork_board/bloomery.desk:1"),
                },
                key: Str::from_static("desk/msg_43"),
                role: Str::from_static("UserBubble"),
                detail: Str::from_static("User #43: fix the header"),
                bounds: Rect2 { min: Vec2::new(412.0, 220.0), max: Vec2::new(780.0, 268.0) },
            }),
        }
    }

    #[test]
    fn the_badge_counts_each_attachment_in_its_own_word() {
        // Catches a singular and a plural swapped, or a part with nothing to count shown as zero.
        assert_eq!(format_attachment_badge(0, 0, 0).as_str(), "");
        assert_eq!(format_attachment_badge(1, 0, 0).as_str(), "1 stroke");
        assert_eq!(format_attachment_badge(2, 1, 3).as_str(), "2 strokes · 1 ref · 3 images");
    }

    #[test]
    fn prose_without_markup_is_sent_as_typed() {
        // Catches an empty markup section appended to a prompt that has nothing drawn or pinned.
        assert_eq!(format_desk_prompt(&requested("Just prose", Vec::new(), Vec::new())).as_str(), "Just prose");
    }

    #[test]
    fn strokes_and_a_spot_pin_are_summarised_in_logical_pixels() {
        // Catches a stroke's bounds or ink misread, or the viewport the coordinates are in left unsaid.
        let spot =
            PickPin { id: 1, label: Str::from_static(":pin_1:"), at: Vec2::new(120.0, 240.0), target: PinTarget::Spot };
        let strokes = vec![
            Stroke::Arrow { ink: 0, start: Vec2::new(10.0, 20.0), end: Vec2::new(80.0, 90.0) },
            Stroke::Box { ink: 3, start: Vec2::new(100.0, 50.0), end: Vec2::new(220.0, 140.0) },
            Stroke::Pen { ink: 1, points: vec![Vec2::new(5.0, 6.0), Vec2::new(15.0, 26.0)] },
        ];
        let rendered = format_desk_prompt(&requested("Fix :pin_1: alignment", strokes, vec![spot]));
        let text = rendered.as_str();

        assert!(text.starts_with("Fix :pin_1: alignment\n\n[Viewport markup] (logical pixels of a 1280x800 viewport)"));
        assert!(text.contains("\n- Pin :pin_1: at (120, 240)"), "{text}");
        assert!(text.contains("Arrow (Sakura Rose) from (10, 20) to (80, 90)"), "{text}");
        assert!(text.contains("Box (Forge Amber) bounds (100, 50)..(220, 140)"), "{text}");
        assert!(text.contains("Pen (Hanko Plum) from (5, 6) to (15, 26) bounds (5, 6)..(15, 26)"), "{text}");
    }

    #[test]
    fn the_prose_keeps_the_short_token_and_the_markup_expands_the_element_it_names() {
        // Catches the composer's short token replaced in the person's prose, or an inspected element sent without the
        // actor path, screen, key, role, or bounds the inspector read as it was picked.
        let rendered =
            format_desk_prompt(&requested("Why is :desk/msg_43: clipped?", Vec::new(), vec![message_bubble()]));
        let text = rendered.as_str();

        let (prose, markup) = text.split_once("\n\n").expect("the markup follows the prose");
        assert_eq!(prose, "Why is :desk/msg_43: clipped?");
        let expanded = markup.split_once('\n').map(|(_, items)| items).expect("the markup lists the pin");
        assert_eq!(
            expanded,
            "- Element :desk/msg_43:\n  actor: aether.ui.cork_board/bloomery.desk:1\n  screen: desk (bloomery.desk)\n  \
         key: desk/msg_43\n  role: UserBubble\n  detail: User #43: fix the header\n  \
         bounds: (412, 220)..(780, 268), 368x48\n  picked at: (500, 240)"
        );
    }

    #[test]
    fn a_backdrop_reference_says_nothing_was_laid_out_beneath_it() {
        // Catches a reference to the backdrop described as a spatial pin, or given an element it was not dropped on.
        let backdrop = PickPin {
            id: 3,
            label: Str::from_static(":void/sky:"),
            at: Vec2::new(40.0, 30.0),
            target: PinTarget::Backdrop,
        };
        let rendered = format_desk_prompt(&requested("", Vec::new(), vec![backdrop]));

        assert_eq!(
            rendered.as_str(),
            "[Viewport markup] (logical pixels of a 1280x800 viewport)\n- Backdrop :void/sky: at (40, 30), beyond every \
         laid-out element"
        );
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.bloomery.audio_probe_config")]
struct AudioProbeConfig;

#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "test.bloomery.audio_probe_play")]
struct PlayProbeNote {
    pitch_midi: u8,
    velocity: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "test.bloomery.audio_probe_creating")]
struct CreatingProbeTrack {
    pitch_midi: u8,
    velocity: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.bloomery.audio_probe_state")]
struct AudioProbe {
    created_tracks: u32,
    telemetry_frames: u32,
    last_active_voices: u16,
    last_transport_playing: bool,
    last_track_id: u32,
}

#[actor(depends(Audio))]
impl AudioProbe {
    fn begin(_: AudioProbeConfig) -> Result<Self, Fault> {
        Ok(Self {
            created_tracks: 0,
            telemetry_frames: 0,
            last_active_voices: 0,
            last_transport_playing: false,
            last_track_id: 0,
        })
    }

    #[tell]
    fn play(&mut self, order: PlayProbeNote, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let mut audio = turn.to(path::<Audio>(()));
        audio.send(&SubscribeTelemetry)?;
        audio.ask(
            &CreateTrack { name: text!("Piano"), instrument: None },
            &CreatingProbeTrack { pitch_midi: order.pitch_midi, velocity: order.velocity },
        )?;

        Ok(())
    }

    #[answer]
    fn track_created(
        &mut self,
        (answered, pending): (Answered<TrackCreated>, CreatingProbeTrack),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(TrackCreated { track }) = answered else {
            return Ok(());
        };
        self.created_tracks += 1;
        self.last_track_id = track.0;

        let mut audio = turn.to(path::<Audio>(()));
        audio.send(&SetTransport { state: TransportCommand::Play })?;
        audio.send(&NoteOn {
            track: TrackId(track.0),
            pitch_midi: pending.pitch_midi,
            velocity: pending.velocity,
            offset_frames: 0,
        })?;

        Ok(())
    }

    #[tell]
    fn telemetry(&mut self, snapshot: AudioTelemetry) -> Result<(), Fault> {
        self.telemetry_frames += 1;
        self.last_active_voices = snapshot.active_voices;
        self.last_transport_playing = snapshot.transport_playing;

        Ok(())
    }
}

impl<H: Host> Bootstrap<H> for AudioProbe {
    const SECTION: &'static str = "audio_probe";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), AudioProbeConfig)?;

        Ok(())
    }
}

#[test]
fn bloomery_desktop_program_includes_audio_root_flags_without_collision() {
    // Catches missing `Audio` root wiring on Bloomery's `Desktop::program()` or flag collisions between `Audio`
    // (`audio.*`) and Bloomery's window, renderer, pacer, and embedded runtime roots.
    let runtime = RuntimeSettings::kept_in(Path::new("/data"));
    let window =
        WindowSettings { title: String::from("Bloomery"), size: [1280, 720], mode: Mode::Windowed, decorations: false };
    let program = Desktop::program()
        .root_with::<Windows>(WindowsSettings(vec![window]))
        .root::<Renderer>()
        .root::<Pacer>()
        .root::<Audio>()
        .root_with::<Files>(files(Path::new("/data")))
        .root::<Library>()
        .root::<Tools>()
        .root::<Tcp>()
        .root::<Tls>()
        .root::<Http>()
        .root::<Secrets>()
        .root_with::<Journal>(runtime.journal)
        .root_with::<Wasi>(runtime.wasi)
        .root_with::<BuildDriver>(runtime.build)
        .root_with::<SabiSeed>(runtime.sabi)
        .root_with::<Driver>(runtime.driver)
        .root_with::<Reactors>(runtime.reactors)
        .root::<HttpsEffects>()
        .root::<ToolsEffects>()
        .root::<LibraryEffects>()
        .root::<Processes>()
        .root_with::<Acp>(runtime.acp)
        .root::<Mcp>()
        .root_with::<AcpSessions>(runtime.acp_sessions)
        .root_with::<AcpStack>(runtime.acp_stack);

    let flags = program.flag_table();
    let Ok(flags) = flags else {
        panic!("Bloomery desktop program flags failed with Audio root: {flags:?}");
    };
    assert!(flags.long("audio.sample-rate-hertz").is_some(), "--audio.sample-rate-hertz is exposed");
    assert!(flags.long("audio.assets-dir").is_some(), "--audio.assets-dir is exposed");
}

#[test]
fn bloomery_headless_audio_root_handles_track_note_transport_telemetry_and_renders_stereo() -> Result<(), Unheard> {
    // Catches `Headless` failing to serve `AudioSink` / `MemoryAudioAssetStore` or `Audio` failing to bridge
    // `CreateTrack`, `SetTransport`, `NoteOn`, and `AudioTelemetry` from a guest-style actor depending on `Audio`.
    let mut harness = Harness::of(Headless::program().with_cycle::<(Tick,)>().root::<Audio>().root::<AudioProbe>())?;
    let probe = harness.root::<AudioProbe>();
    harness.tell(probe, &PlayProbeNote { pitch_midi: 60, velocity: 0.85 })?;

    harness.wait_until(|harness| {
        let state = harness.state(probe)?;
        Ok((state.created_tracks == 1).then_some(()))
    })?;
    // Deliver the `SetTransport` and `NoteOn` mail sent from `AudioProbe::track_created` into `Audio`'s bridge.
    harness.step();

    // Drain audio commands on the real-time sink and verify finite non-silent stereo PCM output.
    let mut stereo = vec![0.0_f32; 512 * 2];
    {
        let Some(sink) = harness.host().audio_sink() else {
            return Err(Unheard::Program(String::from("Headless did not expose AudioSink")));
        };
        sink.process_block(&mut stereo);
    }

    assert!(stereo.iter().all(|sample| sample.is_finite()), "rendered stereo buffer must be finite");
    let peak = stereo.iter().map(|sample| sample.abs()).fold(0.0_f32, f32::max);
    assert!(peak > 1e-4, "NoteOn on Audio root should produce audible non-silent stereo PCM, peak={peak}");

    // Pump another cycle so `Audio` drains the mixer telemetry snapshot and publishes `AudioTelemetry` to `AudioProbe`.
    let telemetry = harness.wait_until(|harness| {
        let state = harness.state(probe)?;
        Ok((state.telemetry_frames > 0 && state.last_transport_playing).then_some(*state))
    })?;
    assert!(telemetry.last_active_voices >= 1, "expected active voice in AudioTelemetry: {telemetry:?}");
    assert!(telemetry.last_transport_playing, "expected playing transport in AudioTelemetry: {telemetry:?}");

    Ok(())
}

#[test]
fn resolve_agent_program_falls_back_to_user_local_and_cargo_bin_and_preserves_explicit_paths() {
    // Catches systemd/hub launches lacking `~/.local/bin` or `~/.cargo/bin` in `PATH` failing with `NotFound` for
    // bare-name ACP binaries (`agy`, `claude`, `codex`), while ensuring `PATH` precedence and explicit paths win.
    use super::resolve_agent_program;
    use std::ffi::OsString;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt as _;

    let scratch = env::temp_dir().join(format!("bloomery-resolve-agent-{}", process::id()));
    let _ = fs::remove_dir_all(&scratch);
    let local_bin = scratch.join(".local").join("bin");
    let cargo_bin = scratch.join(".cargo").join("bin");
    let path_bin = scratch.join("sys-bin");
    fs::create_dir_all(&local_bin).expect("create .local/bin");
    fs::create_dir_all(&cargo_bin).expect("create .cargo/bin");
    fs::create_dir_all(&path_bin).expect("create sys-bin");

    let make_exec = |file: &Path| {
        fs::write(file, b"#!/bin/sh\nexit 0\n").expect("write stub bin");
        #[cfg(unix)]
        fs::set_permissions(file, fs::Permissions::from_mode(0o755)).expect("chmod +x");
    };

    let local_agy = local_bin.join("agy");
    make_exec(&local_agy);

    let cargo_codex = cargo_bin.join("codex");
    make_exec(&cargo_codex);

    // Non-executable file in .local/bin must be skipped in favor of executable in .cargo/bin.
    let non_exec_codex = local_bin.join("codex");
    fs::write(&non_exec_codex, b"not executable").expect("write non-exec file");
    #[cfg(unix)]
    fs::set_permissions(&non_exec_codex, fs::Permissions::from_mode(0o644)).expect("chmod -x");

    let path_claude = path_bin.join("claude");
    make_exec(&path_claude);
    let local_claude = local_bin.join("claude");
    make_exec(&local_claude);

    let empty_path = OsString::new();
    let sys_path = OsString::from(path_bin.as_os_str());

    assert_eq!(
        resolve_agent_program("agy", Some(&empty_path), Some(&scratch)).as_str(),
        local_agy.to_str().expect("utf8 path"),
        "absent from PATH resolves to $HOME/.local/bin/<cmd>"
    );
    assert_eq!(
        resolve_agent_program("codex", Some(&empty_path), Some(&scratch)).as_str(),
        cargo_codex.to_str().expect("utf8 path"),
        "falls back to $HOME/.cargo/bin/<cmd> and skips non-executable entries"
    );
    assert_eq!(
        resolve_agent_program("claude", Some(&sys_path), Some(&scratch)).as_str(),
        "claude",
        "command already executable on PATH stays untouched"
    );
    assert_eq!(
        resolve_agent_program("/opt/custom/agy", Some(&empty_path), Some(&scratch)).as_str(),
        "/opt/custom/agy",
        "explicit absolute paths are never rewritten"
    );
    assert_eq!(
        resolve_agent_program("./bin/agy", Some(&empty_path), Some(&scratch)).as_str(),
        "./bin/agy",
        "explicit relative paths are never rewritten"
    );

    let _ = fs::remove_dir_all(&scratch);
}
