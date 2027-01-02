#![allow(clippy::disallowed_methods, reason = "a test makes and reads back its directory, outside the engine")]

use super::{
    CLAUDE_ACP_PROFILE, DEFAULT_ACP_PROFILE, MOST_LOOP_ITERATIONS, Platform, RuntimeSettings, SabiSeed,
    bloomery_agy_profile, bloomery_claude_profile,
};
use crate::host::{NativeAcpSessions, NativeDriver, NativeJournal, NativeReactors};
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
use aethereal_bloomery_journal::harness::head;
use aethereal_bloomery_journal::{Append, Appended, Batch, Cause, Journal, Seq};
use aethereal_bloomery_program::Driver;
use aethereal_bloomery_programs::ReadAgentTranscript;
use aethereal_bloomery_reactor::Reactors;
use aethereal_bloomery_stage::DiffBranch;
use aethereal_chassis_desktop::{Desktop, WindowSettings, WindowsSettings};
use aethereal_chassis_headless::scratch::Scratch;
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
use aethereal_tools::{ToolSheet, Tools, unfit_sheets};
use aethereal_wasi::Wasi;
use aethereal_window::{Mode, Windows};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::{fs, iter};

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

    assert_eq!(Path::new(&settings.files.save), Path::new("/data/bloomery"));
    assert_eq!(Path::new(&settings.journal.root), Path::new("/data/bloomery/journal"));
    assert_eq!(Path::new(&settings.reactors.view_snapshot_dir), Path::new("/data/bloomery/snapshots"));
    assert_eq!(settings.reactors.most_loop_iterations, MOST_LOOP_ITERATIONS);
    assert_eq!(settings.driver.cache_dir, settings.cache_dir);
    if settings.cache_dir.is_empty() {
        assert!(settings.wasi.cache_dir.is_empty());
        assert!(settings.reactors.cache_dir.is_empty());
    } else {
        assert_eq!(Path::new(&settings.files.cache), Path::new(&settings.cache_dir));
        assert_eq!(Path::new(&settings.wasi.cache_dir), Path::new(&settings.cache_dir).join("wasi"));
        assert_eq!(Path::new(&settings.reactors.cache_dir), Path::new(&settings.cache_dir).join("reactors"));
    }
    let agy = AgentProfileName::parse(Str::from_static(DEFAULT_ACP_PROFILE)).expect("default ACP profile name");
    let claude = AgentProfileName::parse(Str::from_static(CLAUDE_ACP_PROFILE)).expect("Claude ACP profile name");
    assert_eq!(settings.acp.profile(&agy), Some(&bloomery_agy_profile()));
    assert_eq!(settings.acp.profile(&claude), Some(&bloomery_claude_profile()));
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
        .root_by::<NativeJournal>(runtime.journal)
        .root_with::<Wasi>(runtime.wasi)
        .root_with::<BuildDriver>(runtime.build)
        .root_with::<SabiSeed>(runtime.sabi)
        .root_by::<NativeDriver>(runtime.driver)
        .root_by::<NativeReactors>(runtime.reactors)
        .root::<HttpsEffects>()
        .root::<ToolsEffects>()
        .root::<LibraryEffects>()
        .root::<Processes>()
        .root_with::<Acp>(runtime.acp)
        .root::<Mcp>()
        .root_by::<NativeAcpSessions>(runtime.acp_sessions)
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

#[test]
fn the_diff_and_transcript_tools_sheets_are_fit_to_offer() {
    // Catches either answering a list that no limit bounds, or that does not say what it left out (ADR-0037).
    let sheets = [ToolSheet::json_spec::<DiffBranch>(), ToolSheet::json_spec::<ReadAgentTranscript>()];

    assert_eq!(unfit_sheets(&sheets, &[]), []);
}

/// An event a person's request might leave.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "test.bloomery.asked")]
struct Asked {
    request: u32,
}

/// Where the file capability finds each mount, beneath `dir`: its `Code` holds no module, so the library opens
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
fn embedded(dir: &Scratch) -> Result<Harness<Headless>, Unheard> {
    let runtime = RuntimeSettings::kept_in(dir.root());
    let program = Headless::program()
        .with_engine(engine())
        .root_with::<Files>(files(dir.root()))
        .root::<Library>()
        .root::<Tools>()
        .root::<Tcp>()
        .root::<Tls>()
        .root::<Http>()
        .root::<Secrets>()
        .root_by::<NativeJournal>(runtime.journal)
        .root_by_default::<NativeDriver>()
        .root_by::<NativeReactors>(runtime.reactors)
        .root::<HttpsEffects>()
        .root::<ToolsEffects>()
        .root::<LibraryEffects>()
        .root::<Processes>()
        .root_with::<Acp>(runtime.acp)
        .root::<Mcp>()
        .root_by::<NativeAcpSessions>(runtime.acp_sessions)
        .root_with::<AcpStack>(runtime.acp_stack);

    Harness::of(program)
}

/// Bloomery's roots that run with no window, in its order: its files, its library, its tools, the TCP capability, the embedded roots keeping
/// everything in `dir`, and its optional link, given no token, as Bloomery started by hand with no hub flags is: built
/// and started, on an engine that reads a whole frame of the link, as Bloomery's does.
fn standalone(dir: &Scratch) -> Result<Harness<Headless>, Unheard> {
    let link = LinkSettings { optional: true, ..LinkSettings::default() };
    let engine = engine();
    let engine = EngineSettings { read_limit: engine.read_limit.max(link.most_bytes), ..engine };
    let runtime = RuntimeSettings::kept_in(dir.root());
    let program = Headless::program()
        .with_engine(engine)
        .root_with::<Files>(files(dir.root()))
        .root::<Library>()
        .root::<Tools>()
        .root::<Tcp>()
        .root::<Tls>()
        .root::<Http>()
        .root::<Secrets>()
        .root_by::<NativeJournal>(runtime.journal)
        .root_by_default::<NativeDriver>()
        .root_by::<NativeReactors>(runtime.reactors)
        .root::<HttpsEffects>()
        .root::<ToolsEffects>()
        .root::<LibraryEffects>()
        .root::<Processes>()
        .root_with::<Acp>(runtime.acp)
        .root::<Mcp>()
        .root_by::<NativeAcpSessions>(runtime.acp_sessions)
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

#[test]
fn bloomery_s_embedded_runtime_starts_with_no_hub_and_keeps_its_journal_across_a_restart() -> Result<(), Unheard> {
    // Catches an embedded root that cannot bootstrap on its own (one needing a hub, a root listed before what it
    // depends on, or an engine too small for HTTP), the driver, the reactors, the HTTPS, tools, or library effects left
    // unseated, and a journal that does not keep what it committed in the directory its settings name.
    let dir = Scratch::new("restart");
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
    assert!(dir.path("journal").is_dir(), "the journal is kept beneath the data directory");

    Ok(())
}

#[test]
fn bloomery_with_its_optional_link_runs_with_no_hub_token_and_stops_when_asked() -> Result<(), Unheard> {
    // Catches Bloomery's stack refusing to start with no `--link.hub-token`, as a link that is not optional does, and
    // an unlinked link that ends the program anyway, before the journal is asked or once it has committed; and a
    // program that, so linked, does not stop when its host asks it to, as a window closing does.
    let dir = Scratch::new("standalone");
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
        ACTIVE_REACTORS, Boot, BootSettings, DeployedScreenTried, MAIN_SOURCE, RELEASE_HEAD, Release, ReleaseVersion,
        SabiSeed, SourceTools, Stage, TREE_PROGRAMS_KEY, TrialOutcome, UPSTREAM_SOURCE, Viewers,
    };
    use crate::tests::{Bench, run};
    use crate::{Desk, VoidBackdrop};
    use aethereal_acp::Acp;
    use aethereal_actor::{Answered, Entry as LogEntry, Level, Prepare, Render, Services, Tick, WallTime};
    use aethereal_bloomery_acp::AcpSessions;
    use aethereal_bloomery_effects::https::HttpsEffects;
    use aethereal_bloomery_effects::library::LibraryEffects;
    use aethereal_bloomery_effects::lifecycle::Booted;
    use aethereal_bloomery_effects::tools::ToolsEffects;
    use aethereal_bloomery_journal::harness::{artifact, commit as commit_batch, head, log};
    use aethereal_bloomery_journal::memory::Memory;
    use aethereal_bloomery_journal::{Batch, Blob, Entry, HeadBinding, Heads, Journal, Ref, Seq, Vault};
    use aethereal_bloomery_program::{Driver, decode};
    use aethereal_bloomery_reactor::Reactors;
    use aethereal_chassis_headless::guest::Runtime;
    use aethereal_data::Str;
    use aethereal_data::{Budget, FilePath, Kind, Plain, from_bytes, to_bytes};
    use aethereal_files::{Files, FilesConfig, MemoryFile, MemoryMount, MemoryMountConfig, Mount, RegisterMount};
    use aethereal_http::Http;
    use aethereal_library::Library;
    use aethereal_mcp::Mcp;
    use aethereal_process::Processes;
    use aethereal_render::Renderer;
    use aethereal_substrate::harness::{Harness, Steps, Unheard};
    use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Inline, InlineBlocking, Unbuilt};
    use aethereal_tcp::Tcp;
    use aethereal_tools::{EngineStatsTool, LogsTool, RecentStallsTool, Toolbox, Tools};
    use aethereal_ui::{BoardReply, DefaultPin, PinName, Screens, ScreensTools, UnpinScreen};
    use aethereal_window::Windows;
    use std::collections::BTreeMap;
    use std::sync::Arc;

    /// Bloomery's board's bundled defaults.
    type Board = (VoidBackdrop, Desk);

    /// What the files root in memory holds as it starts.
    #[derive(Debug, Default, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.tests.bench_files_settings")]
    #[settings]
    pub struct BenchFilesSettings {
        /// Whether `Code` holds a module, which `Library` compiles and publishes before it opens.
        pub has_code_module: bool,
    }

    /// The files root, over a mount in memory.
    impl Bootstrap<Bench> for Files {
        const SECTION: &'static str = "files";
        type Settings = BenchFilesSettings;
        type Needs = ();
        type Provides = ();

        async fn bootstrap(
            settings: BenchFilesSettings,
            (): (),
            cx: &mut Bootstrapping<'_, Bench, Self>,
        ) -> Result<(), Unbuilt> {
            let mut config = MemoryMountConfig::default();
            if settings.has_code_module {
                let bytes = cx.put_blob(<VoidBackdrop as DefaultPin>::WASM.to_vec())?;
                config =
                    config.holding(MemoryFile { mount: Mount::code(), path: FilePath::new("backdrop.wasm"), bytes });
            }
            let mount = cx.begin_beside::<MemoryMount>(&(), config)?;
            cx.begin(&(), FilesConfig::new(RegisterMount::built_in(mount.protocol())))?;

            Ok(())
        }
    }

    /// One launch of Bloomery's roots, in its order, its wall clock reading `started_millis`, its journal kept in
    /// `vault`: built, and its jobs run inline, but not yet stepped.
    fn launch(vault: Arc<Memory>, started_millis: u64) -> Result<Harness<Bench>, Unheard> {
        launch_with_boot(vault, started_millis, BootSettings::default())
    }

    pub fn launch_with_boot(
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
            .root::<aethereal_audio::Audio>()
            .root::<Library>()
            .root::<Tools>()
            .root::<aethereal_daemons::Daemons>()
            .root::<Tcp>()
            .root::<Http>()
            .root::<Journal>()
            .root::<aethereal_bloomery_tree::git::remote::GitRemote>()
            .root::<aethereal_wasi::Wasi>()
            .root::<SabiSeed>()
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
            .root::<crate::runtime::ReviewQueue>()
            .root::<crate::runtime::GitBridge>()
            .root::<crate::AgentBus>()
            .root::<crate::runtime::Colony>()
            .root::<Screens<Board>>()
            .root::<Toolbox<(LogsTool, EngineStatsTool, RecentStallsTool, SourceTools, ScreensTools), Tools>>()
            .root::<Viewers<Board>>()
            .root_with::<Boot<Board>>(boot_settings)
            .draws::<(Screens<Board>,)>();
        let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
        let mut harness = Harness::over(built)?;
        harness.set_wall_time(WallTime::from_millis(started_millis));
        let services = Services::none().with::<dyn Vault>(vault);
        Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
        // The compilers' blocking turns run inline between steps, as a browser's do (ADR-0072).
        Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

        Ok(harness)
    }

    /// Runs the launch a cycle at a time until `Boot` is done or the wait is spent, checking at every cycle that it has
    /// not left waiting for the board before the board pinned both its defaults, and answers with each stage it was
    /// seen in, in order, each once: the last is where it stood.
    pub fn booted(harness: &mut Harness<Bench>) -> Vec<Stage> {
        let boot = harness.root::<Boot<Board>>();
        let board = harness.root::<Screens<Board>>();
        let mut seen = vec![Stage::WaitingBoard];
        let _ = harness.wait_until(|harness| {
            run(harness, 1);
            let stage = harness.state(boot)?.stage();
            let pinned = harness.state(board)?.screens().len();

            assert!(stage == Stage::WaitingBoard || pinned >= 2, "boot left waiting at {stage:?} with {pinned} pinned");
            if seen.last() != Some(&stage) {
                seen.push(stage);
            }
            Ok((stage == Stage::Done).then_some(()))
        });

        seen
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
        let expected = [
            Stage::WaitingBoard,
            Stage::SyncingTools,
            Stage::ScanningJournal { started_millis: 1_000, since: Seq::ZERO },
            Stage::Appending { started_millis: 1_000 },
            Stage::Done,
        ];
        let mut order = expected.iter();
        assert!(stages.iter().all(|stage| order.any(|next| next == stage)), "stages in order: {stages:?}");
        assert_eq!(boots(&log(&mut harness)?), vec![1_000]);

        let board = harness.root::<Screens<Board>>();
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
    pub fn append(harness: &mut Harness<Bench>, batch: &Batch) -> Result<(), Unheard> {
        commit_batch(harness, batch)?;
        harness.settle();

        Ok(())
    }

    #[test]
    fn the_agent_s_list_screens_reads_the_live_board_through_the_engine_s_tools() -> Result<(), Unheard> {
        // Catches `ManageBoardProgram` left out of the bundle, refused the tools effect it declares, or answering with
        // anything but what the board itself lists: its own path, the window it spans, and each screen's actor path
        // beneath it.
        use aethereal_bloomery_journal::Cause;
        use aethereal_bloomery_program::{Fault, Requested, Transition};
        use aethereal_bloomery_programs::{BoardAction, BoardOutput, ManageBoardInput, ManageBoardProgram};
        use aethereal_data::{ActorPath, PathSegment};
        use aethereal_ui::PinLayer;

        let mut harness = launch(Arc::new(Memory::default()), 1_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));

        let mut batch = Batch::new();
        let wasm = super::super::release::bundled_programs_wasm().expect("the programs bundle is built in");
        let bundle = batch.stage(&Blob(wasm.to_vec()))?;
        let input = batch.stage(&ManageBoardInput { action: BoardAction::List })?;
        batch.event(&Requested::for_program::<ManageBoardProgram>(bundle, input), Cause::Seed)?;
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
                .find_map(|transition| transition.result_for::<ManageBoardProgram>());

            Ok(made)
        });
        let Ok(made) = ran else {
            panic!("the program made no result: {ran:?}");
        };
        let BoardOutput::Listed(listed) = artifact(&mut harness, made)? else {
            panic!("ManageBoardProgram::List must return BoardOutput::Listed");
        };

        let board = harness.root::<Screens<Board>>();
        let board_path = ActorPath::from_root(&PathSegment::new(Screens::<Board>::NAME, &()));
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

    /// Asks the bundled program `P` for `input`, and answers with its result, or the detail of its fault.
    fn ran<P>(harness: &mut Harness<Bench>, input: &P::Input) -> Result<Result<P::Result, Str>, Unheard>
    where
        P: aethereal_bloomery_program::Program,
        P::Input: aethereal_data::Encode<aethereal_bloomery_journal::Journaled>,
        P::Result: aethereal_data::Decode<aethereal_bloomery_journal::Journaled>,
    {
        use aethereal_bloomery_journal::Cause;
        use aethereal_bloomery_program::{Fault, Requested, Transition};

        let since = log(harness)?.last().map_or(Seq::ZERO, |entry| entry.seq);
        let mut batch = Batch::new();
        let wasm = super::super::release::bundled_programs_wasm().expect("the programs bundle is built in");
        let bundle = batch.stage(&Blob(wasm.to_vec()))?;
        let input = batch.stage(input)?;
        batch.event(&Requested::for_program::<P>(bundle, input), Cause::Seed)?;
        append(harness, &batch)?;

        let ended = harness.wait_until(|harness| {
            run(harness, 1);
            let ended = log(harness)?.into_iter().filter(|entry| entry.seq > since).find_map(|entry| {
                if entry.kind_key == Fault::KEY {
                    return decode::<Fault>(&entry.payload).ok().map(Err);
                }
                if entry.kind_key == Transition::KEY {
                    return decode::<Transition>(&entry.payload).ok()?.result_for::<P>().map(Ok);
                }

                None
            });

            Ok(ended)
        })?;

        match ended {
            Ok(result) => Ok(Ok(artifact(harness, result)?)),
            Err(fault) => Ok(Err(fault.detail)),
        }
    }

    #[test]
    fn the_agent_s_reads_reach_a_branch_and_the_link_mounted_on_it() -> Result<(), Unheard> {
        // Catches `ListTreeProgram` or `ReadFileProgram` left out of the bundle or refused the tools effect, a `branch`
        // that reads the workspace all the same, and a link mounted on a branch that the bundled programs stop at.
        use aethereal_bloomery_journal::{Cause, HeadMoved, Symbol};
        use aethereal_bloomery_programs::{ListTreeProgram, ReadFileProgram};
        use aethereal_bloomery_tree::programs::{
            BranchName, DirectoryPath, ListTreeInput, ReadFileInput, ReadFileOutput, ReadFileResult,
        };
        use aethereal_bloomery_tree::{BranchLink, Commit, LinkTarget, Name, Node, Tree, TreePath};
        use aethereal_data::text;

        // Genesis deploys `BranchView`, which `list_branches` reads.
        let settings = BootSettings { seed_empty_genesis: true, ..BootSettings::default() };
        let mut harness = launch_with_boot(Arc::new(Memory::default()), 1_000, settings)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));

        let name = |raw: &str| Name::parse(raw).expect("a name");
        let mut seeded = Batch::new();
        let mesh = seeded.stage(&Blob(b"zephyr mesh".to_vec()))?;
        let assets = seeded.stage(&Tree::new(BTreeMap::from([(name("zephyr.sculpt"), Node::File(mesh))])))?;
        let link = BranchLink {
            target: LinkTarget::Tree(assets),
            head: Symbol::new("branch/zephyr-assets"),
            source_path: None,
            follow: true,
        };
        let mounted = seeded.stage(&Tree::new(BTreeMap::from([(name("zephyr-assets"), Node::Link(link))])))?;
        let commit = seeded.stage(&Commit {
            tree: mounted,
            parents: Vec::new(),
            message: text!("mount the assets"),
            author: None,
        })?;
        let workspace = seeded.stage(&Tree::empty())?;
        seeded.event(&HeadMoved { symbol: Symbol::new("branch/world"), to: commit.erase() }, Cause::Seed)?;
        append(&mut harness, &seeded)?;

        let at = TreePath::parse("zephyr-assets").expect("a path");
        let named = |raw: &str| Some(BranchName::parse(raw).expect("a branch"));
        let listing = |branch: Option<BranchName>| ListTreeInput {
            tree: workspace,
            branch,
            path: Some(DirectoryPath::At(at.clone())),
            recursive: None,
            max_depth: None,
            glob: None,
            max_entries: None,
        };
        let listed = ran::<ListTreeProgram>(&mut harness, &listing(named("world")))?.expect("the branch lists");
        let paths: Vec<&str> = listed.entries.iter().map(|entry| entry.path.as_str()).collect();
        assert_eq!(paths, ["zephyr-assets/zephyr.sculpt"]);

        let reading = ReadFileInput {
            tree: workspace,
            branch: named("world"),
            path: Some(TreePath::parse("zephyr-assets/zephyr.sculpt").expect("a path")),
            paths: None,
            mode: None,
        };
        let read = ran::<ReadFileProgram>(&mut harness, &reading)?.expect("the branch reads");
        assert!(matches!(
            read,
            ReadFileResult::File(ReadFileOutput::Text { content, .. }) if content == "1 | zephyr mesh"
        ));

        let missed = ran::<ListTreeProgram>(&mut harness, &listing(None))?.expect_err("the workspace mounts nothing");
        assert!(missed.contains("nothing is at zephyr-assets"), "{missed}");
        let absent =
            ran::<ListTreeProgram>(&mut harness, &listing(named("absent")))?.expect_err("no such branch is set");
        assert!(absent.contains("no branch `branch/absent` is set") && absent.contains("`branch/world`"), "{absent}");

        Ok(())
    }

    #[test]
    fn the_agent_s_inspect_tools_forward_logs_stats_and_capture_frame() -> Result<(), Unheard> {
        // Catches `ReadDiagnosticsProgram` and `InspectScreenProgram` left out of the programs bundle, mis-wired
        // against `ToolsEffects`, or dropping the PNG blob from `InspectScreenProgram`'s multimodal `MediaResult`.
        use aethereal_bloomery_journal::Cause;
        use aethereal_bloomery_llm::{MediaResult, MediaType};
        use aethereal_bloomery_program::{Fault, Requested, Transition};
        use aethereal_bloomery_programs::{
            DiagnosticsOutput, DiagnosticsQuery, InspectScreenInput, InspectScreenProgram, InspectTarget,
            ReadDiagnosticsInput, ReadDiagnosticsProgram,
        };
        use aethereal_data::text;
        use aethereal_render::Capture;
        use aethereal_tools::{Call, Called, Offer, Offered, ToolSheet, Tooling};

        let mut harness = launch(Arc::new(Memory::default()), 1_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));

        // Offer a stand-in `capture_frame` worker on `Tools` so we verify `InspectScreenProgram`'s PNG staging and
        // `MediaResult` output without needing a hardware GPU adapter.
        let tools = harness.root::<Tools>();
        let worker = harness.protocol::<Tooling>();
        let offer = harness.ask(tools, &Offer { tools: vec![ToolSheet::of_spec::<Capture>()], worker })?;
        assert_eq!(harness.answer(offer)?, Answered::Yes(Offered::Yes));

        let mut batch = Batch::new();
        let wasm = super::super::release::bundled_programs_wasm().expect("the programs bundle is built in");
        let bundle = batch.stage(&Blob(wasm.to_vec()))?;
        let recent_in = batch.stage(&ReadDiagnosticsInput {
            query: DiagnosticsQuery::RecentEvents { since: None, level: None, contains: None, most: Some(5) },
        })?;
        let stats_in = batch.stage(&ReadDiagnosticsInput { query: DiagnosticsQuery::EngineStats { most: Some(4) } })?;
        let stalls_in = batch.stage(&ReadDiagnosticsInput {
            query: DiagnosticsQuery::RecentStalls { order: None, detail: None, most: Some(4), min_millis: None },
        })?;
        let capture_in = batch.stage(&InspectScreenInput {
            target: InspectTarget::Live { screen: None, window: None },
            include_tree: Some(false),
            include_screenshot: Some(true),
            crop: None,
            longest: None,
            focus_path: None,
            include_non_interactive: None,
        })?;
        batch.event(&Requested::for_program::<ReadDiagnosticsProgram>(bundle, recent_in), Cause::Seed)?;
        batch.event(&Requested::for_program::<ReadDiagnosticsProgram>(bundle, stats_in), Cause::Seed)?;
        batch.event(&Requested::for_program::<ReadDiagnosticsProgram>(bundle, stalls_in), Cause::Seed)?;
        batch.event(&Requested::for_program::<InspectScreenProgram>(bundle, capture_in), Cause::Seed)?;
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
            let diag_refs: Vec<_> =
                transitions.iter().filter_map(Transition::result_for::<ReadDiagnosticsProgram>).collect();
            let capture = transitions.iter().find_map(Transition::result_for::<InspectScreenProgram>);

            if diag_refs.len() == 3 {
                Ok(capture.map(|cap| (diag_refs, cap)))
            } else {
                Ok(None)
            }
        });
        let Ok((diag_refs, capture_ref)) = ran else {
            panic!("inspect programs did not settle: {ran:?}");
        };
        let mut saw_recent = false;
        let mut saw_stats = false;
        let mut saw_stalls = false;
        for diag_ref in diag_refs {
            let output: DiagnosticsOutput = artifact(&mut harness, diag_ref)?;
            match output {
                DiagnosticsOutput::RecentEvents(recent) => {
                    assert!(recent.next > 0 || recent.entries.is_empty());
                    saw_recent = true;
                }
                DiagnosticsOutput::EngineStats(stats) => {
                    assert!(stats.blobs.most > 0);
                    saw_stats = true;
                }
                DiagnosticsOutput::RecentStalls(stalls) => {
                    assert!(stalls.recorded_turns > 0);
                    saw_stalls = true;
                }
                other => panic!("unexpected diagnostics output: {other:?}"),
            }
        }
        assert!(saw_recent && saw_stats && saw_stalls, "all 3 diagnostics queries settled");

        let media: MediaResult = artifact(&mut harness, capture_ref)?;
        assert!(media.text.as_str().contains("640x480"), "report JSON carries capture dimensions: {}", media.text);
        assert_eq!(media.attachments.len(), 1);
        assert_eq!(media.attachments[0].media_type, MediaType::ImagePng);
        let stored_png: Blob = artifact(&mut harness, media.attachments[0].data)?;
        assert_eq!(stored_png.0, png_bytes);

        Ok(())
    }

    #[test]
    fn apply_tree_edits_stages_new_tree_durably_in_real_journal_without_malformed_append() -> Result<(), Unheard> {
        // Regression test for the live-benchmark `Yes(Malformed)` bug where `ApplyTreeEditsJob` tried to append an
        // eventless `Batch` to `Journal`. Verifies `apply_tree_edits` succeeds against a real `Journal` + `SourceTools`
        // and that `Journal::ReadArtifact` reads both `new_tree` and the modified file blob immediately afterwards.
        use aethereal_bloomery_journal::{ArtifactRead, ReadArtifact};
        use aethereal_bloomery_programs::{ApplyTreeEdits, FilePatch, TreeEditsApplied};
        use aethereal_bloomery_tree::programs::FileEdit;
        use aethereal_bloomery_tree::{Commit, Name, Node, Tree, TreePath};
        use aethereal_data::{Budget, from_bytes, text, to_bytes};
        use aethereal_tools::{CallTool, Called, Caller, ListTools, ToolSpec};

        let mut harness = launch(Arc::new(Memory::default()), 1_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));

        // Seed a real base tree into the journal so `SourceTools` reads it through `Vault`.
        let mut seed_batch = Batch::new();
        let initial_blob = seed_batch.stage(&Blob(
            b"initial
"
            .to_vec(),
        ))?;
        let initial_tree = seed_batch
            .stage(&Tree::new(BTreeMap::from([(Name::parse("seed.txt").expect("name"), Node::File(initial_blob))])))?;
        let main_commit_ref = seed_batch.stage(&Commit {
            tree: initial_tree,
            parents: Vec::new(),
            message: text!("seed"),
            author: None,
        })?;
        seed_batch.event(
            &aethereal_bloomery_journal::HeadMoved { symbol: MAIN_SOURCE.symbol(), to: main_commit_ref.erase() },
            aethereal_bloomery_journal::Cause::Seed,
        )?;
        append(&mut harness, &seed_batch)?;
        let main_commit: Commit = artifact(&mut harness, main_commit_ref)?;

        let tools = harness.root::<Tools>();
        let list_ask = harness.ask(tools, &ListTools)?;
        let Answered::Yes(sheets) = harness.answer(list_ask)? else {
            panic!("ListTools answered");
        };

        let request = ApplyTreeEdits {
            tree: main_commit.tree,
            edits: vec![FilePatch {
                path: TreePath::from_text(text!("apply_edits_regression.txt")).expect("path"),
                edit: FileEdit::Write { content: text!("hello from real vault staging\n") },
            }],
        };
        let payload = harness.put(to_bytes(&request)?)?;
        let call_ask = harness.ask(
            tools,
            &CallTool {
                revision: sheets.revision,
                tool: Str::from_static(<ApplyTreeEdits as ToolSpec>::NAME),
                input: payload,
                caller: Caller::Owner,
            },
        )?;
        let reply = harness.answer(call_ask)?;
        let Answered::Yes(Called::Output(out_bytes)) = reply else {
            panic!("apply_tree_edits must succeed against a real Journal without Yes(Malformed), got: {reply:?}");
        };
        let raw_out = harness.read(&out_bytes).expect("read output bytes").to_vec();
        let applied: TreeEditsApplied = from_bytes(&raw_out, &mut Budget::new(1 << 20))?;
        assert_eq!(applied.edits_applied, 1);
        assert_ne!(applied.new_tree, main_commit.tree);

        // Verify `Journal::ReadArtifact` reads both `new_tree` and the newly written file blob directly from Vault.
        let journal = harness.root::<Journal>();
        let read_tree = harness.ask(journal, &ReadArtifact { digest: applied.new_tree.digest() })?;
        let Answered::Yes(ArtifactRead::Found { payload: tree_bytes, .. }) = harness.answer(read_tree)? else {
            panic!("Journal must read staged new_tree immediately");
        };
        let tree_raw = harness.read(&tree_bytes).expect("tree bytes").to_vec();
        let tree_val: Tree = decode(&tree_raw).expect("decode new_tree");
        let name = Name::parse("apply_edits_regression.txt").expect("name");
        let Some(Node::File(blob_ref)) = tree_val.get(&name) else {
            panic!("new_tree contains apply_edits_regression.txt");
        };
        let read_blob = harness.ask(journal, &ReadArtifact { digest: blob_ref.digest() })?;
        let Answered::Yes(ArtifactRead::Found { payload: blob_bytes, .. }) = harness.answer(read_blob)? else {
            panic!("Journal must read staged file blob immediately");
        };
        let blob_raw = harness.read(&blob_bytes).expect("blob bytes").to_vec();
        let blob_val: Blob = decode(&blob_raw).expect("decode blob");
        assert_eq!(blob_val.0.as_slice(), b"hello from real vault staging\n");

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
        let active_set: ReactorSet = artifact(harness, reactors_ref)?;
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
                artifact(&mut self.0.borrow_mut(), reference).map_err(|error| format!("{error:?}"))
            }
        }
        impl TreeRead for HarnessStore<'_> {
            type Error = String;
            fn read_tree(&self, reference: Ref<Tree>) -> Result<Tree, Self::Error> {
                artifact(&mut self.0.borrow_mut(), reference).map_err(|error| format!("{error:?}"))
            }
        }

        let dir = super::Scratch::new("genesis");
        let pack_path = dir.path("genesis.pack");
        let export_dir = dir.path("exported");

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
        let release: Release = artifact(&mut harness, release_ref)?;
        assert_eq!(release.version, ReleaseVersion::current());
        assert_eq!(release.source, upstream_ref);
        assert_eq!(release.source, main_ref);
        assert_bundled_genesis(&mut harness, &heads, &release)?;

        let commit: Commit = artifact(&mut harness, main_ref)?;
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

    fn seed_stale_programs_journal(
        vault: &Arc<Memory>,
    ) -> Result<(Release, Ref<Blob>, aethereal_bloomery_llm::SessionOpened), Unheard> {
        use super::super::release::prepare_genesis_from_archive;
        use aethereal_bloomery_journal::{Batch, Cause, Stage as StageArtifact, StagePayload, Staged};
        use aethereal_bloomery_llm::{
            AcpDriver, AgentProfileName, SessionDriver, SessionId, SessionOpened, ToolName, ToolOffer,
        };
        use aethereal_bloomery_program::{Program as _, ProgramRef};
        use aethereal_bloomery_programs::BuildProgram;
        use aethereal_bloomery_tree::archive::TreeArchive;
        use aethereal_data::{FixedStr, text};

        let key = FixedStr::<64>::try_from(TREE_PROGRAMS_KEY).expect("valid tree key");
        let stale_programs = BTreeMap::from([(key, b"stale-pre-upgrade-programs-wasm".to_vec())]);
        let genesis = prepare_genesis_from_archive(
            &TreeArchive::new(),
            ReleaseVersion::current(),
            &stale_programs,
            &BTreeMap::new(),
            &BTreeMap::new(),
            &BTreeMap::new(),
            super::super::release::bundled_views_wasm(),
            super::super::release::bundled_reactors_wasm(),
            1_000,
        )
        .expect("stale genesis prepares");

        let mut harness = launch(Arc::clone(vault), 1_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let journal = harness.root::<Journal>();
        for landed in &genesis.blobs {
            let blob = harness.put(landed.bytes.clone())?;
            let asked = harness.ask(journal, &StageArtifact { payload: StagePayload::Bytes(blob) })?;
            assert!(matches!(harness.answer(asked)?, Answered::Yes(Staged::Stored { .. })));
        }
        commit_batch(&mut harness, &genesis.batch)?;

        let stale_release: Release = artifact(&mut harness, genesis.release)?;
        let stale_prog_ref = *stale_release.programs.get(&key).expect("stale programs recorded on release");
        let opened = SessionOpened {
            session: SessionId::parse("desk-existing").expect("valid session id"),
            driver: SessionDriver::Acp(AcpDriver {
                agent: AgentProfileName::parse("agy").expect("valid profile"),
                model: None,
                mode: None,
                external_session_id: None,
            }),
            system: text!("desk"),
            tools: vec![ToolOffer {
                tool_name: ToolName::parse("build").expect("valid tool"),
                program: ProgramRef { bundle: stale_prog_ref, name: BuildProgram::NAME },
                description: None,
                input_bindings: BTreeMap::new(),
                output_binding: None,
            }],
            slots: BTreeMap::new(),
            max_tool_result_bytes: 8_192,
        };
        let mut session_batch = Batch::new();
        session_batch.event(&opened, Cause::Seed)?;
        commit_batch(&mut harness, &session_batch)?;

        Ok((stale_release, stale_prog_ref, opened))
    }

    #[test]
    fn boot_refreshes_stale_bundled_programs_on_reboot_without_reappending() -> Result<(), Unheard> {
        use super::super::release::bundled_programs_wasm;
        use aethereal_bloomery_journal::{Batch, Cause};
        use aethereal_bloomery_llm::ProgramBundleUpgraded;
        use aethereal_bloomery_program::{
            BundleDescribed, BundleManifest, DescribeBundle, Program as _, Requested, Transition,
        };
        use aethereal_bloomery_programs::{BoardAction, BuildProgram, ManageBoardInput, ManageBoardProgram};
        use aethereal_data::{FixedStr, Kind};

        let vault = Arc::new(Memory::default());
        let key = FixedStr::<64>::try_from(TREE_PROGRAMS_KEY).expect("valid tree key");
        let (stale_release, stale_prog_ref, opened) = seed_stale_programs_journal(&vault)?;

        // Launch 2: reboot with current bundled programs. Boot must refresh RELEASE_HEAD and emit ProgramBundleUpgraded.
        let mut harness = launch(Arc::clone(&vault), 2_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let entries_after = log(&mut harness)?;
        assert_eq!(release_head_moves(&entries_after), 2, "stale Release::programs triggered RELEASE_HEAD refresh");

        let mut heads = Heads::new();
        let mut upgrades = Vec::new();
        for entry in &entries_after {
            heads.apply(entry).expect("fold head");
            if entry.kind_key == ProgramBundleUpgraded::KEY {
                if let Ok(upgraded) = decode::<ProgramBundleUpgraded>(&entry.payload) {
                    upgrades.push(upgraded);
                }
            }
        }
        let HeadBinding::Current(refreshed_release_ref) = heads.get(&RELEASE_HEAD) else {
            panic!("RELEASE_HEAD set after refresh");
        };
        let refreshed_release: Release = artifact(&mut harness, refreshed_release_ref)?;
        assert_eq!(refreshed_release.source, stale_release.source, "refresh preserves user Release::source");
        let refreshed_prog_ref = *refreshed_release.programs.get(&key).expect("refreshed programs key set");
        assert_ne!(refreshed_prog_ref, stale_prog_ref);

        let refreshed_blob: Blob = artifact(&mut harness, refreshed_prog_ref)?;
        let expected_wasm = bundled_programs_wasm().expect("bundled programs wasm compiled");
        assert_eq!(refreshed_blob.0.as_slice(), expected_wasm, "refreshed blob matches current bundled programs");

        assert_eq!(upgrades, vec![ProgramBundleUpgraded { from: stale_prog_ref, to: refreshed_prog_ref }]);
        let mut session_state = aethereal_bloomery_llm::SessionState::opened(opened);
        assert!(session_state.upgrade_program_bundle(stale_prog_ref, refreshed_prog_ref));
        assert_eq!(
            session_state.config().tools[0].program.bundle,
            refreshed_prog_ref,
            "existing open session tool offer upgraded to refreshed bundle"
        );

        // Verify Driver describes BuildProgram and runs ManageBoardProgram directly from the refreshed journal bundle.
        let driver = harness.root::<Driver>();
        let asked = harness.ask(driver, &DescribeBundle { bundle: refreshed_prog_ref })?;
        let Answered::Yes(BundleDescribed::Found { manifest }) = harness.answer(asked)? else {
            panic!("refreshed programs bundle described by Driver");
        };
        let manifest_bytes = harness.read(&manifest).map(<[u8]>::to_vec).unwrap_or_default();
        let manifest: BundleManifest = from_bytes(&manifest_bytes, &mut Budget::new(1 << 20))?;
        assert!(
            manifest.programs.iter().any(|decl| decl.name == BuildProgram::NAME),
            "refreshed bundle declares current BuildProgram"
        );

        let _journal = harness.root::<Journal>();
        let _current_head = entries_after.last().map_or(Seq::ZERO, |entry| entry.seq);
        let mut run_batch = Batch::new();
        let input = run_batch.stage(&ManageBoardInput { action: BoardAction::List })?;
        run_batch.event(&Requested::for_program::<ManageBoardProgram>(refreshed_prog_ref, input), Cause::Seed)?;
        commit_batch(&mut harness, &run_batch)?;

        let ran = harness.wait_until(|harness| {
            run(harness, 1);
            let entries = log(harness)?;
            let result = entries
                .iter()
                .filter(|entry| entry.kind_key == Transition::KEY)
                .filter_map(|entry| decode::<Transition>(&entry.payload).ok())
                .find_map(|transition| Transition::result_for::<ManageBoardProgram>(&transition));
            Ok(result)
        });
        assert!(ran.is_ok(), "refreshed bundled program executed via Driver: {ran:?}");
        drop(harness);

        // Launch 3: reboot again with the same binary; must be a clean no-op (zero extra head moves or upgrades).
        let mut harness = launch(Arc::clone(&vault), 3_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let entries_third = log(&mut harness)?;
        assert_eq!(
            release_head_moves(&entries_third),
            2,
            "subsequent boot with matching bundled programs appends no redundant RELEASE_HEAD move"
        );
        let upgrade_count = entries_third.iter().filter(|entry| entry.kind_key == ProgramBundleUpgraded::KEY).count();
        assert_eq!(upgrade_count, 1, "subsequent boot emits no duplicate ProgramBundleUpgraded");

        Ok(())
    }

    /// `wasm` with a custom section naming it `version`: the same kinds and code, and another module.
    pub fn versioned(wasm: &[u8], version: &str) -> Vec<u8> {
        let name = u8::try_from(version.len()).expect("a short name");
        let mut module = wasm.to_vec();
        module.extend_from_slice(&[0, name + 1, name]);
        module.extend_from_slice(version.as_bytes());

        module
    }

    /// Calls the engine's tool `T`.
    fn call<T>(harness: &mut Harness<Bench>, input: &T) -> Result<Result<T::Output, Str>, Unheard>
    where
        T: aethereal_tools::ToolSpec<Input = T> + Plain,
        T::Output: Plain,
    {
        use aethereal_tools::{CallTool, Called, Caller, ListTools, Sheets};

        let tools = harness.root::<Tools>();
        let asked = harness.ask(tools, &ListTools)?;
        let Answered::Yes(Sheets { revision, .. }) = harness.answer(asked)? else {
            panic!("the tools list");
        };
        let input = harness.put(to_bytes(input)?)?;
        let asked = harness
            .ask(tools, &CallTool { tool: Str::from_static(T::NAME), revision, input, caller: Caller::Owner })?;
        match harness.answer(asked)? {
            Answered::Yes(Called::Output(output)) => {
                let bytes = harness.read(&output).map(<[u8]>::to_vec).unwrap_or_default();
                Ok(Ok(from_bytes::<T::Output>(&bytes, &mut Budget::new(1 << 20))?))
            }
            Answered::Yes(Called::Refused(why)) => Ok(Err(why)),
            other => panic!("the tool answers a value or a refusal, not {other:?}"),
        }
    }

    /// A build journaled, and not deployed.
    struct Built {
        commit: Ref<aethereal_bloomery_tree::Commit>,
        tree: Ref<aethereal_bloomery_tree::Tree>,
        build: Seq,
        wasm: Ref<Blob>,
    }

    /// Journals a build of `target` that came to `module`.
    fn journal_build(harness: &mut Harness<Bench>, target: &'static str, module: Vec<u8>) -> Result<Built, Unheard> {
        use aethereal_bloomery_build::{BaseLayer, BuildCompleted, BuildGraph, BuildRequested, SabiToolchain};
        use aethereal_bloomery_journal::{Cause, Head, Symbol};
        use aethereal_bloomery_tree::{Commit, Name, Node, Tree};
        use aethereal_data::text;

        let mut batch = Batch::new();
        let source = batch.stage(&Blob(module.clone()))?;
        let source_name = Name::parse("source").expect("a name");
        let tree = batch.stage(&Tree::new(BTreeMap::from([(source_name, Node::File(source))])))?;
        let commit = batch.stage(&Commit { tree, parents: Vec::new(), message: text!("a change"), author: None })?;
        let program = batch.stage(&Blob(Vec::new()))?;
        let toolchain = batch.stage(&SabiToolchain { analyse: program, emit: program, link: program })?;
        let base = batch.stage(&BaseLayer {
            triple: text!("wasm32-unknown-unknown"),
            sysroot_libraries: Vec::new(),
            libraries: Vec::new(),
            artifacts: Vec::new(),
            test_harness: aethereal_bloomery_build::TestHarness::Absent,
        })?;
        let target = Str::from_static(target);
        let graph = batch.stage(&BuildGraph { target: target.clone(), crates: Vec::new() })?;
        let moved = Head::<Commit>::new(Symbol::new("branch/user")).move_to(commit).into_event();
        batch.event(&moved, Cause::Seed)?;
        batch.event(&BuildRequested { target: target.clone(), tree, toolchain, base, graph }, Cause::Seed)?;
        append(harness, &batch)?;
        let build = log(harness)?
            .iter()
            .rev()
            .find(|entry| entry.kind_key == BuildRequested::KEY)
            .map(|entry| entry.seq)
            .expect("the request is journaled");

        let mut batch = Batch::new();
        let wasm = batch.stage(&Blob(module))?;
        let completed =
            BuildCompleted { build, target, wasm, diagnostics: Str::empty(), cached_steps: 0, ran_steps: 1 };
        batch.event(&completed, Cause::Entry(build))?;
        append(harness, &batch)?;

        Ok(Built { commit, tree, build, wasm })
    }

    /// Journals a build of `target` that came to `module`, and its deploy, as a session whose library published it would.
    pub fn journal_deploy(
        harness: &mut Harness<Bench>,
        target: &'static str,
        module: Vec<u8>,
        kinds: &[aethereal_data::KindName],
    ) -> Result<(), Unheard> {
        use aethereal_bloomery_journal::Cause;
        use aethereal_bloomery_views::BuildDeployed;

        let Built { commit, tree, build, wasm } = journal_build(harness, target, module)?;
        let deployed = BuildDeployed {
            commit,
            tree,
            builds: vec![build],
            modules: vec![wasm],
            publish: 1,
            kinds: kinds.to_vec(),
            promoted: false,
        };
        let mut batch = Batch::new();
        batch.event(&deployed, Cause::Seed)?;

        append(harness, &batch)
    }

    /// Journals a build of `target` that came to `module`, and deploys it through the engine's `publish_build`, as a merge
    /// of a patch does. Answers the module.
    pub fn deploy_module(
        harness: &mut Harness<Bench>,
        target: &'static str,
        module: Vec<u8>,
    ) -> Result<Ref<Blob>, Unheard> {
        use aethereal_bloomery_programs::{DeployTarget, PublishBuild};

        let Built { commit, build, wasm, .. } = journal_build(harness, target, module)?;
        // Refused until `BuildView` has folded the build.
        let mut refused = Str::empty();
        let published = harness.wait_until(|harness| {
            run(harness, 1);
            let request = PublishBuild { target: DeployTarget::Commit(commit), builds: vec![build], promote: false };
            match call(harness, &request)? {
                Ok(published) => Ok(Some(published)),
                Err(why) => {
                    refused = why;
                    Ok(None)
                }
            }
        });
        let Ok(published) = published else {
            panic!("the build deploys: {refused}");
        };
        assert_eq!(published.modules, [wasm]);
        harness.settle();

        Ok(wasm)
    }

    /// A first launch over an empty journal, or one over the journal `vault` holds, of this one binary, booted.
    pub fn launched(vault: &Arc<Memory>, started_millis: u64) -> Result<Harness<Bench>, Unheard> {
        let settings = BootSettings { seed_empty_genesis: true, ..BootSettings::default() };
        let mut harness = launch_with_boot(Arc::clone(vault), started_millis, settings)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        harness.settle();

        Ok(harness)
    }

    #[test]
    fn a_change_deployed_without_a_pin_is_live_after_a_relaunch() -> Result<(), Unheard> {
        // Catches a restart publishing the module a project was pinned at, or the bundled stage that makes the same
        // kind, over the change deployed last: both `Boot` and `Viewers` publish as a launch starts.
        use aethereal_bloomery_journal::{Cause, ProjectId};
        use aethereal_bloomery_views::{StagePinLayer, StagePinned};
        use aethereal_data::{Digest, KindName};

        let kind = KindName::new("bloomery.pong");
        let live = |harness: &mut Harness<Bench>| {
            let engine = Steps::engine(harness.host());
            engine.head(&kind).and_then(|head| engine.blob(head.blob())).map(Digest::of)
        };
        let [first, second] = ["first", "second"].map(|version| versioned(crate::Pong::WASM, version));
        let changed = Some(Digest::of(&second));

        let vault = Arc::new(Memory::default());
        let mut harness = launched(&vault, 1_000)?;
        let module = deploy_module(&mut harness, "user-screen", first)?;
        let pinned = StagePinned {
            stage: ProjectId::new(1),
            kind: kind.clone(),
            layer: StagePinLayer::Board,
            at: None,
            modules: vec![module],
        };
        let mut batch = Batch::new();
        batch.event(&pinned, Cause::Seed)?;
        append(&mut harness, &batch)?;
        deploy_module(&mut harness, "user-screen", second)?;
        assert!(live(&mut harness) == changed, "the change is live as it is deployed");
        drop(harness);

        let mut harness = launched(&vault, 2_000)?;
        assert!(live(&mut harness) == changed, "the change is live after a relaunch");

        Ok(())
    }

    /// The unsigned number a module's bytes hold at `at`, in LEB128, which is left past it.
    fn leb(wasm: &[u8], at: &mut usize) -> usize {
        let (mut value, mut shift) = (0, 0);
        loop {
            let byte = wasm[*at];
            *at += 1;
            value |= usize::from(byte & 0x7f) << shift;
            shift += 7;
            if byte & 0x80 == 0 {
                return value;
            }
        }
    }

    /// Where the contents of each section `id` of `wasm` start.
    fn section(wasm: &[u8], id: u8) -> usize {
        let mut at = 8;
        loop {
            let found = wasm[at];
            at += 1;
            let size = leb(wasm, &mut at);
            if found == id {
                return at;
            }
            at += size;
        }
    }

    /// The module `wasm`, every turn of whose actors traps: the body of the export a host runs turns with is an
    /// `unreachable`.
    fn trapping(wasm: &[u8]) -> Vec<u8> {
        let mut at = section(wasm, 2);
        let mut imported = 0;
        for _ in 0..leb(wasm, &mut at) {
            for _ in 0..2 {
                let name = leb(wasm, &mut at);
                at += name;
            }
            assert_eq!(wasm[at], 0, "a guest imports functions alone");
            at += 1;
            leb(wasm, &mut at);
            imported += 1;
        }

        let mut at = section(wasm, 7);
        let exports = leb(wasm, &mut at);
        let turns = (0..exports).find_map(|_| {
            let length = leb(wasm, &mut at);
            let name = &wasm[at..at + length];
            at += length + 1;
            let index = leb(wasm, &mut at);
            (name == b"aethereal_turns").then_some(index)
        });
        let turns = turns.expect("a guest exports its turns") - imported;

        let mut at = section(wasm, 10);
        leb(wasm, &mut at);
        for _ in 0..turns {
            let size = leb(wasm, &mut at);
            at += size;
        }
        let size = leb(wasm, &mut at);
        let mut module = wasm.to_vec();
        let body = &mut module[at..at + size];
        // No locals, `unreachable`, `nop`s to the body's length, and `end`.
        body.fill(0x01);
        body[..2].copy_from_slice(&[0x00, 0x00]);
        body[size - 1] = 0x0b;

        module
    }

    /// The module at the head of the desk's kind.
    fn desk_module(harness: &mut Harness<Bench>) -> Option<aethereal_data::Digest> {
        let engine = Steps::engine(harness.host());
        engine.head(&Desk::NAME).and_then(|head| engine.blob(head.blob())).map(aethereal_data::Digest::of)
    }

    /// The outcome of each trial `harness`'s journal holds, in order.
    fn trials(harness: &mut Harness<Bench>) -> Result<Vec<TrialOutcome>, Unheard> {
        let entries = log(harness)?;
        let tried = entries.iter().filter(|entry| entry.kind_key == DeployedScreenTried::KEY);

        Ok(tried.filter_map(|entry| decode::<DeployedScreenTried>(&entry.payload).ok()).map(|it| it.outcome).collect())
    }

    /// Steps `harness` until its journal holds as many trials as `outcomes`, which they are.
    fn until_tried(harness: &mut Harness<Bench>, outcomes: &[TrialOutcome]) -> Result<(), Unheard> {
        let _ = harness.wait_until(|harness| {
            run(harness, 1);
            Ok((trials(harness)?.len() >= outcomes.len()).then_some(()))
        });
        assert_eq!(trials(harness)?, outcomes);

        Ok(())
    }

    #[test]
    fn a_deployed_desk_is_tried_at_each_launch_and_set_aside_by_one_asked_for_the_shipped_guests() -> Result<(), Unheard>
    {
        // Catches a desk that works left out as one that does not stand, and a launch asked for what Bloomery ships that
        // restores the deploy, or that forgets it.
        let vault = Arc::new(Memory::default());
        let mut harness = launched(&vault, 1_000)?;
        let bundled = desk_module(&mut harness);
        let changed = versioned(<Desk as DefaultPin>::WASM, "changed");
        deploy_module(&mut harness, "aethereal-bloomery-desk", changed.clone())?;
        until_tried(&mut harness, &[TrialOutcome::Ready])?;
        let changed = Some(aethereal_data::Digest::of(&changed));
        drop(harness);

        let mut harness = launched(&vault, 2_000)?;
        until_tried(&mut harness, &[TrialOutcome::Ready, TrialOutcome::Begun, TrialOutcome::Ready])?;
        assert!(desk_module(&mut harness) == changed);
        drop(harness);

        let shipped = BootSettings { shipped_guests: true, ..BootSettings::default() };
        let mut harness = launch_with_boot(Arc::clone(&vault), 3_000, shipped)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        harness.settle();
        assert!(desk_module(&mut harness) == bundled, "the desk Bloomery ships");
        assert_eq!(trials(&mut harness)?.len(), 3, "nothing is tried");
        drop(harness);

        let mut harness = launched(&vault, 4_000)?;
        assert!(desk_module(&mut harness) == changed, "the deploy stands");

        Ok(())
    }

    #[aethereal_actor::protocol(
        aethereal_ui::InspectScreen(answers = aethereal_ui::ScreenInspected),
        aethereal_ui::SandboxInput(answers = aethereal_ui::SandboxInputApplied),
    )]
    struct SettingsSandbox;

    fn desk_settings_child_path(harness: &mut Harness<Bench>) -> Result<aethereal_data::ActorPath, Unheard> {
        let board = harness.root::<Screens<Board>>();
        let ask = harness.ask(board, &aethereal_ui::ListScreens)?;
        let Answered::Yes(aethereal_ui::ScreenList { screens, .. }) = harness.answer(ask)? else {
            return Err(Unheard::Program(String::from("Screens did not answer ListScreens")));
        };
        let desk_pin = PinName::new("desk");
        let desk = screens
            .into_iter()
            .find(|screen| screen.name == desk_pin)
            .ok_or_else(|| Unheard::Program(String::from("no pinned desk screen")))?;
        let segment = aethereal_data::PathSegment::new(<crate::Settings as aethereal_data::Kind>::NAME, &1_u64);
        desk.actor.child(&segment).map_err(|err| Unheard::Program(format!("settings child path too deep: {err:?}")))
    }

    fn settings_sandbox_ref(
        harness: &mut Harness<Bench>,
        path: &aethereal_data::ActorPath,
    ) -> Option<aethereal_actor::ProtocolRef<SettingsSandbox>> {
        Steps::engine(harness.host()).table().resolve_concrete(path).map(aethereal_actor::ProtocolRef::found)
    }

    #[test]
    fn boot_grants_daemons_control_directly_to_pinned_wasm_desk_with_zero_idle_subscription() -> Result<(), Unheard> {
        // Catches broken `Boot::board_event` -> `GrantDaemonsControl` delivery to bundled WASM `Desk`, broken on-demand
        // bundled WASM `Settings` child spawning / termination, or leaked `Daemons` subscriptions after close.
        use aethereal_bloomery_desk::{DeskNode, TitlebarNode};
        use aethereal_bloomery_settings::SettingsNode;
        use aethereal_daemons::Daemons;
        use aethereal_ui::{BoardDriveReply, DriveBoardScreen, InspectScreen, SandboxAction, SandboxInput};

        let vault = Arc::new(Memory::default());
        let mut harness = launched(&vault, 1_000)?;
        let daemons = harness.root::<Daemons>();
        let board = harness.root::<Screens<Board>>();

        // Zero Daemons subscribers and zero Settings child actor while Settings is closed.
        assert_eq!(harness.state(daemons)?.subscriber_count(), 0, "bundled WASM Desk must stay unsubscribed at boot");
        let settings_path = desk_settings_child_path(&mut harness)?;
        assert!(settings_sandbox_ref(&mut harness, &settings_path).is_none(), "Settings child must not exist at boot");

        // Advance initial frames so the bundled WASM Desk lays out its titlebar before synthetic input.
        run(&mut harness, 3);
        let desk_pin = PinName::new("desk");
        let prefs_path = DeskNode::Titlebar(TitlebarNode::PrefsBtn).path().format_str();
        let open_ask = harness
            .ask(board, &DriveBoardScreen { name: desk_pin, action: SandboxAction::ClickPath { path: prefs_path } })?;
        let open_reply = harness.answer(open_ask)?;
        assert!(
            matches!(open_reply, Answered::Yes(BoardDriveReply::Applied(ref applied)) if applied.applied),
            "open_reply={open_reply:?}"
        );
        run(&mut harness, 4);
        let settings = settings_sandbox_ref(&mut harness, &settings_path)
            .expect("opening Settings must spawn bundled WASM Settings child actor");
        assert_eq!(
            harness.state(daemons)?.subscriber_count(),
            1,
            "opening Settings on bundled WASM Desk must subscribe Settings child directly to Daemons"
        );

        let tab_path = SettingsNode::SettingsTabDaemonsBtn.path().format_str();
        let tab_ask = harness.ask(settings, &SandboxInput { action: SandboxAction::ClickPath { path: tab_path } })?;
        let tab_reply = harness.answer(tab_ask)?;
        assert!(matches!(tab_reply, Answered::Yes(ref applied) if applied.applied), "tab_reply={tab_reply:?}");
        run(&mut harness, 3);

        // Inspecting Settings -> Daemons confirms Boot granted DaemonsControl (active helper copy, not read-only).
        let inspect_ask = harness.ask(settings, &InspectScreen { focus_path: None, include_non_interactive: true })?;
        let Answered::Yes(inspected) = harness.answer(inspect_ask)? else {
            panic!("InspectScreen on bundled WASM Settings child must succeed");
        };
        assert!(
            inspected.nodes.iter().any(|node| node.text.as_str().contains("shared across projects")),
            "Boot must grant ProtocolRef<DaemonsControl> to Settings child (not ReadOnly)"
        );
        assert!(
            !inspected.nodes.iter().any(|node| node.text.as_str().contains("read-only")),
            "bundled WASM Settings child must not show ReadOnly copy after Boot grants control"
        );

        // Closing Settings terminates the bundled WASM child and drops Daemons subscribers back to zero.
        let close_path = SettingsNode::SettingsCloseBtn.path().format_str();
        let close_ask =
            harness.ask(settings, &SandboxInput { action: SandboxAction::ClickPath { path: close_path } })?;
        let close_reply = harness.answer(close_ask)?;
        assert!(matches!(close_reply, Answered::Yes(ref applied) if applied.applied), "close_reply={close_reply:?}");
        run(&mut harness, 4);
        assert!(
            settings_sandbox_ref(&mut harness, &settings_path).is_none(),
            "closing Settings must terminate the bundled WASM Settings child actor"
        );
        assert_eq!(
            harness.state(daemons)?.subscriber_count(),
            0,
            "closing Settings must drop Daemons subscriber_count back to zero"
        );

        Ok(())
    }

    #[test]
    fn boot_grants_colony_control_directly_to_pinned_wasm_desk_and_viewers() -> Result<(), Unheard> {
        // Catches broken `Colony::bootstrap` -> `Viewers` / `Boot` -> `GrantColony` delivery to bundled WASM `Desk`
        // and its spawned bundled WASM `Settings` child, or broken direct `ColonyAction` dispatch.
        use aethereal_bloomery_agent::{ColonyArchivePolicy, ReadColonySnapshot};
        use aethereal_bloomery_desk::{DeskNode, TitlebarNode};
        use aethereal_bloomery_settings::SettingsNode;
        use aethereal_ui::{BoardDriveReply, DriveBoardScreen, SandboxAction, SandboxInput};

        let vault = Arc::new(Memory::default());
        let mut harness = launched(&vault, 1_000)?;
        let colony = harness.root::<crate::runtime::Colony>();
        let board = harness.root::<Screens<Board>>();
        run(&mut harness, 4);

        assert_eq!(
            harness.state(colony)?.subscriber_count(),
            2,
            "both Viewers and pinned bundled WASM Desk must subscribe directly to the single Colony actor"
        );

        let desk_pin = PinName::new("desk");
        let open_ask = harness.ask(
            board,
            &DriveBoardScreen {
                name: desk_pin,
                action: SandboxAction::ClickPath {
                    path: DeskNode::Titlebar(TitlebarNode::PrefsBtn).path().format_str(),
                },
            },
        )?;
        let open_reply = harness.answer(open_ask)?;
        assert!(
            matches!(open_reply, Answered::Yes(BoardDriveReply::Applied(ref applied)) if applied.applied),
            "open_reply={open_reply:?}"
        );
        run(&mut harness, 4);

        let settings_path = desk_settings_child_path(&mut harness)?;
        let settings = settings_sandbox_ref(&mut harness, &settings_path)
            .expect("opening Settings must spawn bundled WASM Settings child actor");
        for path in [
            SettingsNode::SettingsTabAgentsBtn.path().format_str(),
            SettingsNode::EphemeralArchive1hBtn.path().format_str(),
        ] {
            let ask = harness.ask(settings, &SandboxInput { action: SandboxAction::ClickPath { path } })?;
            let reply = harness.answer(ask)?;
            assert!(matches!(reply, Answered::Yes(ref applied) if applied.applied), "reply={reply:?}");
            run(&mut harness, 4);
        }

        let snap_ask = harness.ask(colony, &ReadColonySnapshot)?;
        run(&mut harness, 2);
        let Answered::Yes(snapshot) = harness.answer(snap_ask)? else {
            panic!("Colony must answer ReadColonySnapshot directly");
        };
        assert_eq!(
            snapshot.ephemeral_auto_archive,
            ColonyArchivePolicy::AfterSeconds(3_600),
            "bundled WASM Settings -> Agents click must update Colony directly over ProtocolRef<ColonyControl>"
        );

        Ok(())
    }

    #[test]
    fn a_deployed_desk_that_faults_is_left_by_the_next_launch() -> Result<(), Unheard> {
        // Catches a desk that faults restored at every launch, which leaves no desk to undo it with: as its session
        // deploys it, and as a launch restores one no session ran.
        for is_run_first in [true, false] {
            let vault = Arc::new(Memory::default());
            let mut harness = launched(&vault, 1_000)?;
            let bundled = desk_module(&mut harness);
            let broken = trapping(<Desk as DefaultPin>::WASM);
            let desk = PinName::new("desk");
            if is_run_first {
                deploy_module(&mut harness, "aethereal-bloomery-desk", broken)?;
                until_tried(&mut harness, &[TrialOutcome::Faulted])?;
                assert!(!pinned_names(&mut harness)?.contains(&desk), "the desk is gone");
                drop(harness);
            } else {
                journal_deploy(&mut harness, "aethereal-bloomery-desk", broken, &[Desk::NAME])?;
                drop(harness);
                let mut harness = launch(Arc::clone(&vault), 2_000)?;
                until_tried(&mut harness, &[TrialOutcome::Begun, TrialOutcome::Faulted])?;
                assert!(!pinned_names(&mut harness)?.contains(&desk), "the desk is gone");
            }

            let tried = 1 + usize::from(!is_run_first);
            for launch in [3_000, 4_000] {
                let mut harness = launched(&vault, launch)?;
                assert!(desk_module(&mut harness) == bundled, "the desk Bloomery ships stands in");
                assert!(pinned_names(&mut harness)?.contains(&desk));
                assert_eq!(trials(&mut harness)?.len(), tried, "the deploy is not tried again");
                let boot = harness.root::<Boot<Board>>();
                let told = Steps::engine(harness.host()).log(boot.seated()).any(|entry| {
                    matches!(entry, LogEntry::Line { level: Level::Warn, text } if text.contains("bloomery.desk"))
                });
                assert_eq!(told, launch == 3_000, "the next launch says so, once");
            }
        }

        Ok(())
    }

    #[test]
    fn boot_restores_deployed_user_stage_and_normalizes_back_layer_on_cold_restart() -> Result<(), Unheard> {
        use super::super::release::DEPLOYED_SOURCE;
        use aethereal_bloomery_journal::{Batch, Cause, Stage as StageArtifact, StagePayload, Staged};
        use aethereal_bloomery_tree::{Commit, Tree};
        use aethereal_bloomery_views::{BuildDeployed, StagePinLayer, StagePinned};
        use aethereal_data::{KindName, text};
        use aethereal_ui::{ListScreens, PinLayer, ScreenList};

        let vault = Arc::new(Memory::default());
        let pong_wasm = crate::Pong::WASM.to_vec();

        // Launch 1: stage a compiled user stage `.wasm`, record BuildDeployed + DEPLOYED_SOURCE + StagePinned (with
        // legacy Back layer to verify Back -> Board normalization).
        let mut harness = launch(Arc::clone(&vault), 1_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let journal = harness.root::<Journal>();
        let staged_blob = harness.put(pong_wasm.clone())?;
        let asked = harness.ask(journal, &StageArtifact { payload: StagePayload::Bytes(staged_blob) })?;
        assert!(matches!(harness.answer(asked)?, Answered::Yes(Staged::Stored { .. })));

        let mut batch = Batch::new();
        let tree = batch.stage(&Tree::new(BTreeMap::new()))?;
        let commit = batch.stage(&Commit {
            tree,
            parents: Vec::new(),
            message: text!("deploy user stage"),
            author: Some(text!("bloomery")),
        })?;
        let wasm_ref = batch.stage(&Blob(pong_wasm))?;
        let kind = KindName::new("bloomery.pong");
        batch.event(
            &BuildDeployed {
                commit,
                tree,
                builds: vec![Seq::new(42)],
                modules: vec![wasm_ref],
                publish: 1,
                kinds: vec![kind.clone()],
                promoted: true,
            },
            Cause::Seed,
        )?;
        batch.event(&DEPLOYED_SOURCE.move_to(commit).into_event(), Cause::Seed)?;
        batch.event(
            &StagePinned {
                stage: aethereal_bloomery_journal::ProjectId::new(1),
                kind: kind.clone(),
                layer: StagePinLayer::Back,
                at: None,
                modules: vec![wasm_ref],
            },
            Cause::Seed,
        )?;
        commit_batch(&mut harness, &batch)?;
        drop(harness);

        // Launch 2: fresh host harness against the same persisted journal must publish & pin stage-1 on Board.
        let mut harness = launch(Arc::clone(&vault), 2_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let board = harness.root::<Screens<Board>>();
        let asked = harness.ask(board, &ListScreens)?;
        let Answered::Yes(ScreenList { screens, .. }) = harness.answer(asked)? else {
            panic!("Screens answers ListScreens");
        };
        let restored = screens
            .iter()
            .find(|screen| screen.name == PinName::new("project-1"))
            .expect("deployed user stage automatically pinned on cold restart");
        assert_eq!(restored.kind, kind);
        assert_eq!(
            restored.layer,
            PinLayer::Board,
            "non-void StagePinLayer::Back must normalize to PinLayer::Board on restore"
        );

        Ok(())
    }

    #[cfg(feature = "bundled")]
    #[test]
    fn host_assigned_project_id_stays_identical_across_cold_restarts_and_drives_bound_guest() -> Result<(), Unheard> {
        // Catches a stage's ProjectId drifting across cold restarts or a guest (Pong) publishing a hardcoded
        // ProjectId(1) instead of its durable host-assigned ProjectId(7).
        use super::super::release::DEPLOYED_SOURCE;
        use aethereal_bloomery_journal::{
            Batch, Cause, ProjectId, Stage as StageArtifact, StageId, StagePayload, Staged,
        };
        use aethereal_bloomery_stage::{ReadStageSnapshot, StageBus, StageBusCommand};
        use aethereal_bloomery_tree::{Commit, Tree};
        use aethereal_bloomery_views::{BuildDeployed, StagePinLayer, StagePinned};
        use aethereal_data::{KindName, Str, text};
        use aethereal_ui::{ListScreens, PinLayer, ScreenList};

        let durable_id = ProjectId::new(7);
        let expected_pin = durable_id.pin_label();
        let vault = Arc::new(Memory::default());
        let pong_wasm = crate::Pong::WASM.to_vec();

        // Launch 1: persist StagePinned at durable host-assigned ProjectId(7) (explicitly NOT 1).
        let mut harness = launch(Arc::clone(&vault), 1_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let journal = harness.root::<Journal>();
        let staged_blob = harness.put(pong_wasm.clone())?;
        let asked = harness.ask(journal, &StageArtifact { payload: StagePayload::Bytes(staged_blob) })?;
        assert!(matches!(harness.answer(asked)?, Answered::Yes(Staged::Stored { .. })));

        let mut batch = Batch::new();
        let tree = batch.stage(&Tree::new(BTreeMap::new()))?;
        let commit = batch.stage(&Commit {
            tree,
            parents: Vec::new(),
            message: text!("deploy pong at project 7"),
            author: Some(text!("bloomery")),
        })?;
        let wasm_ref = batch.stage(&Blob(pong_wasm))?;
        let kind = KindName::new("bloomery.pong");
        batch.event(
            &BuildDeployed {
                commit,
                tree,
                builds: vec![Seq::new(42)],
                modules: vec![wasm_ref],
                publish: 1,
                kinds: vec![kind.clone()],
                promoted: true,
            },
            Cause::Seed,
        )?;
        batch.event(&DEPLOYED_SOURCE.move_to(commit).into_event(), Cause::Seed)?;
        batch.event(
            &StagePinned {
                stage: durable_id,
                kind: kind.clone(),
                layer: StagePinLayer::Board,
                at: None,
                modules: vec![wasm_ref],
            },
            Cause::Seed,
        )?;
        commit_batch(&mut harness, &batch)?;
        drop(harness);

        // Launches 2 & 3: two consecutive cold restarts against the same persisted journal must keep the exact
        // same ProjectId(7), bind Pong's actor to ProjectId(7) without any phantom ProjectId(1), and deliver
        // targeted StageControl commands strictly to ProjectId(7).
        for boot_time in [2_000_u64, 3_000_u64] {
            let mut harness = launch(Arc::clone(&vault), boot_time)?;
            assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
            let board = harness.root::<Screens<Board>>();
            let asked = harness.ask(board, &ListScreens)?;
            let Answered::Yes(ScreenList { screens, .. }) = harness.answer(asked)? else {
                panic!("Screens answers ListScreens");
            };
            let restored = screens
                .iter()
                .find(|screen| screen.name.key().as_str() == expected_pin.as_str())
                .expect("restored stage must keep exact durable pin label across restarts");
            assert_eq!(restored.kind, kind);
            assert_eq!(restored.layer, PinLayer::Board);

            let bus = harness.root::<StageBus>();
            harness.tell(bus, &StageBusCommand::SelectStage(StageId::Project(durable_id)))?;
            harness.tell(
                bus,
                &StageBusCommand::TriggerAction { stage: durable_id, action: Str::from_static("playing") },
            )?;
            harness.tell(bus, &StageBusCommand::StepFrames(4))?;
            for _ in 0..8 {
                harness.step();
            }

            let snap_ask = harness.ask(bus, &ReadStageSnapshot)?;
            let Answered::Yes(snap) = harness.answer(snap_ask)? else {
                panic!("StageBus answers ReadStageSnapshot");
            };
            assert!(!snap.stages.iter().any(|s| s.id == StageId::Project(ProjectId::new(1))));
            let live = snap.stages.iter().find(|s| s.id == StageId::Project(durable_id)).expect("durable ProjectId(7)");
            assert_eq!(live.title.as_str(), "Pong");
            assert!(live.active && live.tick >= 4, "targeted StepFrames advances bound Pong: {live:?}");
            assert!(live.actions.iter().any(|a| a.id.as_str() == "playing" && a.active));
        }

        Ok(())
    }

    #[test]
    fn boot_recovers_legacy_deployed_user_stage_without_stage_pinned_event() -> Result<(), Unheard> {
        use super::super::release::DEPLOYED_SOURCE;
        use aethereal_bloomery_journal::{Batch, Cause, Stage as StageArtifact, StagePayload, Staged};
        use aethereal_bloomery_llm::{AgentProfileName, SessionId};
        use aethereal_bloomery_tree::{Commit, Tree};
        use aethereal_bloomery_views::{
            AgentConfig, AgentCreated, AgentId, AgentModelChoice, AgentRole, AgentScope, AgentThoughtLevel,
            BuildDeployed,
        };
        use aethereal_data::{KindName, text};
        use aethereal_ui::{ListScreens, PinLayer, ScreenList};

        let vault = Arc::new(Memory::default());
        let pong_wasm = crate::Pong::WASM.to_vec();

        // Launch 1: populate journal with legacy BuildDeployed + DEPLOYED_SOURCE + AgentCreated scoped to stage-1,
        // without any StagePinned event.
        let mut harness = launch(Arc::clone(&vault), 1_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let journal = harness.root::<Journal>();
        let staged_blob = harness.put(pong_wasm.clone())?;
        let asked = harness.ask(journal, &StageArtifact { payload: StagePayload::Bytes(staged_blob) })?;
        assert!(matches!(harness.answer(asked)?, Answered::Yes(Staged::Stored { .. })));

        let mut batch = Batch::new();
        let tree = batch.stage(&Tree::new(BTreeMap::new()))?;
        let commit = batch.stage(&Commit {
            tree,
            parents: Vec::new(),
            message: text!("legacy deploy"),
            author: Some(text!("bloomery")),
        })?;
        let wasm_ref = batch.stage(&Blob(pong_wasm))?;
        let kind = KindName::new("bloomery.pong");
        batch.event(
            &AgentCreated {
                agent_id: AgentId(1),
                session: SessionId::parse("agent-1").expect("valid session"),
                generation: 1,
                branch: aethereal_bloomery_journal::HeadRef::DeskAgent(AgentId::new(1)),
                role: AgentRole::Agent,
                scope: AgentScope::Project(aethereal_bloomery_journal::ProjectId::new(1)),
                title: text!("Pong"),
                config: AgentConfig {
                    profile: AgentProfileName::parse("agy").expect("valid profile"),
                    model: AgentModelChoice::ProviderDefault,
                    thought_level: AgentThoughtLevel::Medium,
                },
                initial_prompt: None,
                initial_media: Vec::new(),
                system_prompt: Str::empty(),
            },
            Cause::Seed,
        )?;
        batch.event(
            &BuildDeployed {
                commit,
                tree,
                builds: vec![Seq::new(425)],
                modules: vec![wasm_ref],
                publish: 1,
                kinds: vec![kind.clone()],
                promoted: true,
            },
            Cause::Seed,
        )?;
        batch.event(&DEPLOYED_SOURCE.move_to(commit).into_event(), Cause::Seed)?;
        commit_batch(&mut harness, &batch)?;
        drop(harness);

        // Launch 2: fresh host harness must recover stage-1 from BuildDeployed + AgentScope::Project.
        let mut harness = launch(Arc::clone(&vault), 2_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let board = harness.root::<Screens<Board>>();
        let asked = harness.ask(board, &ListScreens)?;
        let Answered::Yes(ScreenList { screens, .. }) = harness.answer(asked)? else {
            panic!("Screens answers ListScreens");
        };
        let restored = screens
            .iter()
            .find(|screen| screen.name == PinName::new("project-1"))
            .expect("legacy BuildDeployed user stage recovered and pinned on cold restart");
        assert_eq!(restored.kind, kind);
        assert_eq!(restored.layer, PinLayer::Board);

        Ok(())
    }

    #[test]
    fn boot_degrades_gracefully_when_deployed_stage_wasm_fails_to_publish() -> Result<(), Unheard> {
        use aethereal_bloomery_journal::{Batch, Cause, Stage as StageArtifact, StagePayload, Staged};
        use aethereal_bloomery_views::{StagePinLayer, StagePinned};
        use aethereal_data::KindName;
        use aethereal_ui::{ListScreens, PinLayer, ScreenList};

        let vault = Arc::new(Memory::default());
        let corrupt_wasm = b"not-a-valid-wasm-module".to_vec();
        let valid_wasm = crate::Pong::WASM.to_vec();

        // Launch 1: persist one corrupt stage ("stage-1") and one healthy stage ("stage-2").
        let mut harness = launch(Arc::clone(&vault), 1_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let journal = harness.root::<Journal>();
        for payload in [&corrupt_wasm, &valid_wasm] {
            let blob = harness.put(payload.clone())?;
            let asked = harness.ask(journal, &StageArtifact { payload: StagePayload::Bytes(blob) })?;
            assert!(matches!(harness.answer(asked)?, Answered::Yes(Staged::Stored { .. })));
        }

        let mut batch = Batch::new();
        let corrupt_ref = batch.stage(&Blob(corrupt_wasm))?;
        let valid_ref = batch.stage(&Blob(valid_wasm))?;
        batch.event(
            &StagePinned {
                stage: aethereal_bloomery_journal::ProjectId::new(1),
                kind: KindName::new("bloomery.broken"),
                layer: StagePinLayer::Board,
                at: None,
                modules: vec![corrupt_ref],
            },
            Cause::Seed,
        )?;
        batch.event(
            &StagePinned {
                stage: aethereal_bloomery_journal::ProjectId::new(2),
                kind: KindName::new("bloomery.pong"),
                layer: StagePinLayer::Board,
                at: None,
                modules: vec![valid_ref],
            },
            Cause::Seed,
        )?;
        commit_batch(&mut harness, &batch)?;
        drop(harness);

        // Launch 2: Boot must skip the corrupt stage cleanly, keep Desk healthy, and still restore stage-2.
        let mut harness = launch(Arc::clone(&vault), 2_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let board = harness.root::<Screens<Board>>();
        let asked = harness.ask(board, &ListScreens)?;
        let Answered::Yes(ScreenList { screens, .. }) = harness.answer(asked)? else {
            panic!("Screens answers ListScreens");
        };
        assert!(screens.iter().any(|screen| screen.name == PinName::new("desk")), "Desk remains pinned");
        assert!(screens.iter().any(|screen| screen.name == PinName::new("void")), "VoidBackdrop remains pinned");
        assert_eq!(
            screens.len(),
            3,
            "only VoidBackdrop, Desk, and the healthy restored project should be pinned: {screens:?}"
        );
        assert!(
            !screens.iter().any(|screen| screen.name == PinName::new("project-1")),
            "corrupt stage was skipped gracefully"
        );
        let healthy = screens
            .iter()
            .find(|screen| screen.name == PinName::new("project-2"))
            .expect("healthy sibling stage still restored after corrupt stage failed");
        assert_eq!(healthy.kind, KindName::new("bloomery.pong"));
        assert_eq!(healthy.layer, PinLayer::Board);

        Ok(())
    }

    #[derive(Debug, Clone, PartialEq, Eq, aethereal_data::Plain)]
    #[kind(name = "bloomery.test.stub_rebuild_step")]
    pub enum StubRebuildStep {
        Succeed {
            wasm: Ref<Blob>,
            tree: Ref<aethereal_bloomery_tree::Tree>,
            toolchain: Ref<aethereal_bloomery_build::SabiToolchain>,
            base: Ref<aethereal_bloomery_build::BaseLayer>,
            graph: Ref<aethereal_bloomery_build::BuildGraph>,
        },
        Fail {
            failed_crate: Str,
            detail: Str,
            diagnostics: Str,
            tree: Ref<aethereal_bloomery_tree::Tree>,
            toolchain: Ref<aethereal_bloomery_build::SabiToolchain>,
            base: Ref<aethereal_bloomery_build::BaseLayer>,
            graph: Ref<aethereal_bloomery_build::BuildGraph>,
        },
    }

    #[derive(Debug, Clone, PartialEq, Eq, aethereal_data::Plain)]
    #[kind(name = "bloomery.test.rebuild_mode")]
    pub enum StubRebuildMode {
        Succeed {
            wasm: Ref<Blob>,
            tree: Ref<aethereal_bloomery_tree::Tree>,
            toolchain: Ref<aethereal_bloomery_build::SabiToolchain>,
            base: Ref<aethereal_bloomery_build::BaseLayer>,
            graph: Ref<aethereal_bloomery_build::BuildGraph>,
        },
        Fail {
            failed_crate: Str,
            detail: Str,
            diagnostics: Str,
            tree: Ref<aethereal_bloomery_tree::Tree>,
            toolchain: Ref<aethereal_bloomery_build::SabiToolchain>,
            base: Ref<aethereal_bloomery_build::BaseLayer>,
            graph: Ref<aethereal_bloomery_build::BuildGraph>,
        },
        Sequence {
            steps: Vec<StubRebuildStep>,
            cursor: u32,
        },
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, aethereal_data::Plain)]
    #[kind(name = "bloomery.test.rebuild_tool_hit")]
    pub enum RebuildToolHit {
        Plan,
        Request,
        Wait,
    }

    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq, aethereal_data::Plain)]
    #[kind(name = "bloomery.test.boot_probe_config")]
    pub struct BootProbeConfig;

    #[derive(aethereal_data::Bound)]
    #[kind(name = "bloomery.test.boot_probe")]
    pub struct BootProbe {
        faults: Vec<aethereal_bloomery_stage::StageRuntimeFault>,
        upgrades: Vec<aethereal_bloomery_stage::StageUpgradeNotice>,
        hits: Vec<RebuildToolHit>,
    }

    impl BootProbe {
        /// Whether a fault told that the user's guest `name` was built for another binary.
        pub fn told_of(&self, name: &str) -> bool {
            let begins = format!("your `{name}` was built for another");
            self.faults.iter().any(|fault| fault.detail.as_str().starts_with(&begins))
        }
    }

    impl<H: Host> Bootstrap<H> for BootProbe {
        const SECTION: &'static str = "test_boot_probe";
        type Settings = ();
        type Needs = ();
        type Provides = ();

        async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
            cx.begin(&(), BootProbeConfig)?;
            Ok(())
        }
    }

    #[aethereal_actor::actor(depends(crate::StageBus))]
    impl BootProbe {
        fn begin(
            _: BootProbeConfig,
            turn: &mut aethereal_actor::Beginning<'_, Self>,
        ) -> Result<Self, aethereal_actor::Fault> {
            turn.to(aethereal_actor::path::<crate::StageBus>(())).send(&aethereal_bloomery_stage::SubscribeObserver)?;
            Ok(Self { faults: Vec::new(), upgrades: Vec::new(), hits: Vec::new() })
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn on_snapshot(&mut self, _: aethereal_bloomery_stage::StageHubSnapshot) -> Result<(), aethereal_actor::Fault> {
            Ok(())
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn on_fault(
            &mut self,
            fault: aethereal_bloomery_stage::StageRuntimeFault,
        ) -> Result<(), aethereal_actor::Fault> {
            self.faults.push(fault);
            Ok(())
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn on_stage_upgrade(
            &mut self,
            notice: aethereal_bloomery_stage::StageUpgradeNotice,
        ) -> Result<(), aethereal_actor::Fault> {
            self.upgrades.push(notice);
            Ok(())
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn on_hit(&mut self, hit: RebuildToolHit) -> Result<(), aethereal_actor::Fault> {
            self.hits.push(hit);
            Ok(())
        }
    }

    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq, aethereal_data::Plain)]
    #[kind(name = "bloomery.test.rebuild_tools_stub_config")]
    struct RebuildToolsStubConfig;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, aethereal_data::Plain)]
    #[kind(name = "bloomery.test.rebuild_tools_offering")]
    struct RebuildToolsOffering;

    #[derive(aethereal_data::Bound)]
    #[kind(name = "bloomery.test.rebuild_tools_stub")]
    struct RebuildToolsStub {
        mode: Option<StubRebuildMode>,
    }

    impl<H: Host> Bootstrap<H> for RebuildToolsStub {
        const SECTION: &'static str = "test_rebuild_tools_stub";
        type Settings = ();
        type Needs = ();
        type Provides = ();

        async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, H, Self>) -> Result<(), Unbuilt> {
            cx.begin(&(), RebuildToolsStubConfig)?;
            Ok(())
        }
    }

    #[aethereal_actor::actor(depends(Tools, BootProbe))]
    impl RebuildToolsStub {
        fn begin(
            _: RebuildToolsStubConfig,
            turn: &mut aethereal_actor::Beginning<'_, Self>,
        ) -> Result<Self, aethereal_actor::Fault> {
            use aethereal_bloomery_programs::{PlanCrateGraph, RequestBuild, WaitForBuild};
            use aethereal_tools::{Offer, ToolSheet};

            let tools = vec![
                ToolSheet::json_spec::<PlanCrateGraph>(),
                ToolSheet::json_spec::<RequestBuild>(),
                ToolSheet::json_spec::<WaitForBuild>(),
            ];
            let worker = turn.me().protocol();
            turn.to(aethereal_actor::path::<Tools>(())).ask(&Offer { tools, worker }, &RebuildToolsOffering)?;
            Ok(Self { mode: None })
        }

        #[answer]
        #[allow(clippy::unnecessary_wraps, reason = "actor answer handler returns Result")]
        fn offered(
            &mut self,
            _: (Answered<aethereal_tools::Offered>, RebuildToolsOffering),
        ) -> Result<(), aethereal_actor::Fault> {
            Ok(())
        }

        #[tell]
        #[allow(clippy::unnecessary_wraps, reason = "actor tell handler returns Result")]
        fn set_mode(&mut self, mode: StubRebuildMode) -> Result<(), aethereal_actor::Fault> {
            self.mode = Some(mode);
            Ok(())
        }

        #[request]
        fn call(
            &mut self,
            call: aethereal_tools::Call,
            turn: &mut aethereal_actor::Turn<'_, Self>,
        ) -> Result<aethereal_tools::Called, aethereal_actor::Fault> {
            use aethereal_bloomery_build::{
                BuildGraph, BuildRecord, BuildRequested, BuildStatus, CrateNode, CrateType,
            };
            use aethereal_bloomery_programs::{BuildQueued, PlanCrateGraph, RequestBuild, WaitForBuild};
            use aethereal_bloomery_tree::TreePath;
            use aethereal_bloomery_views::{BuildEntry, BuildSnapshot};
            use aethereal_data::text;
            use aethereal_tools::{Called, ToolSpec};

            let Some(mode) = &mut self.mode else {
                return Ok(Called::Refused(Str::from_static("stub rebuild mode not configured")));
            };
            match call.tool.as_str() {
                <PlanCrateGraph as ToolSpec>::NAME => {
                    turn.to(aethereal_actor::path::<BootProbe>(())).send(&RebuildToolHit::Plan)?;
                    let graph = BuildGraph {
                        target: text!("my_pong"),
                        crates: vec![CrateNode {
                            name: text!("my_pong"),
                            crate_type: CrateType::Cdylib,
                            edition: text!("2024"),
                            source_root: TreePath::parse("my_pong").ok(),
                            root_file: TreePath::parse("src/lib.rs").expect("valid root_file"),
                            cfgs: Vec::new(),
                            env: Vec::new(),
                            deps: Vec::new(),
                            extra_args: Vec::new(),
                        }],
                    };
                    Ok(Called::output(turn, to_bytes(&graph)?))
                }
                <RequestBuild as ToolSpec>::NAME => {
                    turn.to(aethereal_actor::path::<BootProbe>(())).send(&RebuildToolHit::Request)?;
                    Ok(Called::output(turn, to_bytes(&BuildQueued { build: Seq::new(900) })?))
                }
                <WaitForBuild as ToolSpec>::NAME => {
                    turn.to(aethereal_actor::path::<BootProbe>(())).send(&RebuildToolHit::Wait)?;
                    let active_step = match mode {
                        StubRebuildMode::Sequence { steps, cursor } => {
                            let idx = usize::try_from(*cursor).unwrap_or(usize::MAX);
                            *cursor = cursor.saturating_add(1);
                            let Some(step) = steps.get(idx).cloned() else {
                                return Ok(Called::Refused(Str::from_static("stub sequence exhausted")));
                            };
                            step
                        }
                        StubRebuildMode::Succeed { wasm, tree, toolchain, base, graph } => StubRebuildStep::Succeed {
                            wasm: *wasm,
                            tree: *tree,
                            toolchain: *toolchain,
                            base: *base,
                            graph: *graph,
                        },
                        StubRebuildMode::Fail { failed_crate, detail, diagnostics, tree, toolchain, base, graph } => {
                            StubRebuildStep::Fail {
                                failed_crate: failed_crate.clone(),
                                detail: detail.clone(),
                                diagnostics: diagnostics.clone(),
                                tree: *tree,
                                toolchain: *toolchain,
                                base: *base,
                                graph: *graph,
                            }
                        }
                    };
                    let (tree, toolchain, base, graph, status) = match active_step {
                        StubRebuildStep::Succeed { wasm, tree, toolchain, base, graph } => (
                            tree,
                            toolchain,
                            base,
                            graph,
                            BuildStatus::Completed { wasm, cached_steps: 0, ran_steps: 3, diagnostics: Str::empty() },
                        ),
                        StubRebuildStep::Fail { failed_crate, detail, diagnostics, tree, toolchain, base, graph } => {
                            (tree, toolchain, base, graph, BuildStatus::Failed { failed_crate, detail, diagnostics })
                        }
                    };
                    let snapshot = BuildSnapshot {
                        toolchain: Some(toolchain),
                        base: Some(base),
                        ended: vec![BuildEntry {
                            build: Seq::new(900),
                            record: BuildRecord {
                                request: BuildRequested { target: text!("my_pong"), tree, toolchain, base, graph },
                                completed_steps: 3,
                                failed_steps: Vec::new(),
                                status,
                            },
                        }],
                        ..BuildSnapshot::default()
                    };
                    Ok(Called::output(turn, to_bytes(&snapshot)?))
                }
                other => Ok(Called::Refused(text!("unexpected stub tool `{other}`"))),
            }
        }
    }

    pub fn launch_with_rebuild_stub(
        vault: Arc<Memory>,
        started_millis: u64,
        boot_settings: BootSettings,
        stub_mode: Option<StubRebuildMode>,
    ) -> Result<Harness<Bench>, Unheard> {
        let program = Bench::program()
            .with_cycle::<(Tick, Prepare, Render)>()
            .with_guests(Arc::new(Runtime::default()))
            .with_engine(engine())
            .root::<Windows>()
            .root::<Renderer>()
            .root::<Files>()
            .root::<aethereal_audio::Audio>()
            .root::<Library>()
            .root::<Tools>()
            .root::<aethereal_daemons::Daemons>()
            .root::<Tcp>()
            .root::<Http>()
            .root::<Journal>()
            .root::<aethereal_bloomery_tree::git::remote::GitRemote>()
            .root::<aethereal_wasi::Wasi>()
            .root::<SabiSeed>()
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
            .root::<crate::runtime::ReviewQueue>()
            .root::<crate::runtime::GitBridge>()
            .root::<crate::AgentBus>()
            .root::<crate::runtime::Colony>()
            .root::<BootProbe>()
            .root::<Screens<Board>>()
            .root::<Toolbox<(LogsTool, EngineStatsTool, RecentStallsTool, ScreensTools), Tools>>();
        if let Some(mode) = stub_mode {
            let built = program
                .root::<RebuildToolsStub>()
                .root::<Viewers<Board>>()
                .root_with::<Boot<Board>>(boot_settings)
                .draws::<(Screens<Board>,)>()
                .build()
                .map_err(|error| Unheard::Program(error.to_string()))?;
            let mut harness = Harness::over(built)?;
            harness.set_wall_time(WallTime::from_millis(started_millis));
            let services = Services::none().with::<dyn Vault>(vault);
            Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
            Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));
            let stub = harness.root::<RebuildToolsStub>();
            harness.tell(stub, &mode)?;
            return Ok(harness);
        }
        let built = program
            .root::<Viewers<Board>>()
            .root_with::<Boot<Board>>(boot_settings)
            .draws::<(Screens<Board>,)>()
            .build()
            .map_err(|error| Unheard::Program(error.to_string()))?;
        let mut harness = Harness::over(built)?;
        harness.set_wall_time(WallTime::from_millis(started_millis));
        let services = Services::none().with::<dyn Vault>(vault);
        Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
        Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

        Ok(harness)
    }

    struct SeededStaleStage {
        tree: Ref<aethereal_bloomery_tree::Tree>,
        toolchain: Ref<aethereal_bloomery_build::SabiToolchain>,
        base: Ref<aethereal_bloomery_build::BaseLayer>,
        graph: Ref<aethereal_bloomery_build::BuildGraph>,
        fresh_pong_ref: Ref<Blob>,
    }

    fn seed_journal_with_stale_stage(
        vault: &Arc<Memory>,
        stale_wasm: Vec<u8>,
        seed_sabi_heads: bool,
    ) -> Result<SeededStaleStage, Unheard> {
        let settings = BootSettings { seed_empty_genesis: true, ..BootSettings::default() };
        let mut harness = launch_with_boot(Arc::clone(vault), 1_000, settings)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));

        seed_stale_stage(harness, stale_wasm, seed_sabi_heads)
    }

    /// Journals a build of a stage that came to `stale_wasm` and its pin, over what `harness`'s journal holds.
    fn seed_stale_stage(
        mut harness: Harness<Bench>,
        stale_wasm: Vec<u8>,
        seed_sabi_heads: bool,
    ) -> Result<SeededStaleStage, Unheard> {
        use aethereal_bloomery_build::{
            BaseLayer, BuildCompleted, BuildGraph, BuildRequested, CrateNode, CrateType, SabiToolchain,
        };
        use aethereal_bloomery_journal::{Batch, Cause, Stage as StageArtifact, StagePayload, Staged};
        use aethereal_bloomery_tree::{Tree, TreePath};
        use aethereal_bloomery_views::{BASE_LAYER, SABI_TOOLCHAIN, StagePinLayer, StagePinned};
        use aethereal_data::{KindName, text};

        let fresh_pong = crate::Pong::WASM.to_vec();
        let journal = harness.root::<Journal>();
        for payload in [&stale_wasm, &fresh_pong] {
            let blob = harness.put(payload.clone())?;
            let asked = harness.ask(journal, &StageArtifact { payload: StagePayload::Bytes(blob) })?;
            assert!(matches!(harness.answer(asked)?, Answered::Yes(Staged::Stored { .. })));
        }

        let mut batch = Batch::new();
        let tree = batch.stage(&Tree::new(BTreeMap::new()))?;
        let analyse = batch.stage(&Blob(b"analyse".to_vec()))?;
        let emit = batch.stage(&Blob(b"emit".to_vec()))?;
        let link = batch.stage(&Blob(b"link".to_vec()))?;
        let toolchain = batch.stage(&SabiToolchain { analyse, emit, link })?;
        let base = batch.stage(&BaseLayer {
            triple: text!("wasm32-unknown-unknown"),
            sysroot_libraries: Vec::new(),
            libraries: Vec::new(),
            test_harness: aethereal_bloomery_build::TestHarness::Absent,
            artifacts: Vec::new(),
        })?;
        let graph = batch.stage(&BuildGraph {
            target: text!("my_pong"),
            crates: vec![CrateNode {
                name: text!("my_pong"),
                crate_type: CrateType::Cdylib,
                edition: text!("2024"),
                source_root: TreePath::parse("my_pong").ok(),
                root_file: TreePath::parse("src/lib.rs").expect("valid root_file"),
                cfgs: Vec::new(),
                env: Vec::new(),
                deps: Vec::new(),
                extra_args: Vec::new(),
            }],
        })?;
        let stale_ref = batch.stage(&Blob(stale_wasm))?;
        let fresh_pong_ref = batch.stage(&Blob(fresh_pong))?;

        if seed_sabi_heads {
            batch.event(&SABI_TOOLCHAIN.move_to(toolchain).into_event(), Cause::Seed)?;
            batch.event(&BASE_LAYER.move_to(base).into_event(), Cause::Seed)?;
        }

        let head = log(&mut harness)?.last().map_or(Seq::ZERO, |entry| entry.seq);
        let build_req_seq = Seq::new(
            head.value()
                + if seed_sabi_heads {
                    3
                } else {
                    1
                },
        );
        batch.event(&BuildRequested { target: text!("my_pong"), tree, toolchain, base, graph }, Cause::Seed)?;
        batch.event(
            &BuildCompleted {
                build: build_req_seq,
                target: text!("my_pong"),
                wasm: stale_ref,
                diagnostics: Str::empty(),
                cached_steps: 0,
                ran_steps: 2,
            },
            Cause::Seed,
        )?;
        batch.event(
            &StagePinned {
                stage: aethereal_bloomery_journal::ProjectId::new(1),
                kind: KindName::new("bloomery.pong"),
                layer: StagePinLayer::Board,
                at: None,
                modules: vec![stale_ref],
            },
            Cause::Seed,
        )?;

        commit_batch(&mut harness, &batch)?;
        drop(harness);

        Ok(SeededStaleStage { tree, toolchain, base, graph, fresh_pong_ref })
    }

    #[test]
    fn boot_auto_rebuilds_incompatible_stage_without_detached_fault_and_persists_pin() -> Result<(), Unheard> {
        // Catches an upgraded Studio emitting a red Detached fault for a stale user-stage `.wasm` that fails Library
        // publish, failing to auto-rebuild & pin it live, or failing to persist a refreshed StagePinned so the next
        // cold restart pins immediately without rebuilding again.
        use aethereal_data::KindName;
        use aethereal_ui::{ListScreens, PinLayer, ScreenList};

        let vault = Arc::new(Memory::default());
        let seeded = seed_journal_with_stale_stage(&vault, b"stale-pre-upgrade-wasm".to_vec(), true)?;

        let mode = StubRebuildMode::Succeed {
            wasm: seeded.fresh_pong_ref,
            tree: seeded.tree,
            toolchain: seeded.toolchain,
            base: seeded.base,
            graph: seeded.graph,
        };
        let mut harness = launch_with_rebuild_stub(Arc::clone(&vault), 2_000, BootSettings::default(), Some(mode))?;
        let stages = booted(&mut harness);
        assert_eq!(stages.last(), Some(&Stage::Done));
        assert!(stages.contains(&Stage::RebuildingStages), "Boot entered background RebuildingStages");

        let probe = harness.root::<BootProbe>();
        assert!(
            harness.state(probe)?.faults.is_empty(),
            "auto-rebuilt stale stage must not emit a red Detached StageRuntimeFault: {:?}",
            harness.state(probe)?.faults
        );
        assert_eq!(
            harness.state(probe)?.hits,
            vec![RebuildToolHit::Plan, RebuildToolHit::Request, RebuildToolHit::Wait],
            "stale stage must be rebuilt exactly once via plan_crate_graph -> request_build -> wait_for_build"
        );
        assert_eq!(
            harness.state(probe)?.upgrades,
            vec![
                aethereal_bloomery_stage::StageUpgradeNotice {
                    state: aethereal_bloomery_stage::StageUpgradeState::Rebuilding {
                        stage: aethereal_bloomery_journal::ProjectId::new(1),
                        kind: Str::from_static("bloomery.pong"),
                        branch: aethereal_bloomery_journal::HeadRef::EngineMain,
                        crate_dir: Str::empty(),
                    },
                },
                aethereal_bloomery_stage::StageUpgradeNotice {
                    state: aethereal_bloomery_stage::StageUpgradeState::Ready {
                        stage: aethereal_bloomery_journal::ProjectId::new(1),
                    },
                },
            ],
            "Boot must emit Rebuilding -> Ready stage-upgrade notices on StageBus"
        );

        let board = harness.root::<Screens<Board>>();
        let asked = harness.ask(board, &ListScreens)?;
        let Answered::Yes(ScreenList { screens, .. }) = harness.answer(asked)? else {
            panic!("Screens answers ListScreens");
        };
        let pinned = screens
            .iter()
            .find(|screen| screen.name == PinName::new("project-1"))
            .expect("rebuilt stage-1 must be pinned live onto Screens");
        assert_eq!(pinned.kind, KindName::new("bloomery.pong"));
        assert_eq!(pinned.layer, PinLayer::Board);
        drop(harness);

        // Cold restart #3 WITHOUT any rebuild tools: must restore directly from the refreshed StagePinned immediately!
        let mut harness = launch_with_rebuild_stub(Arc::clone(&vault), 3_000, BootSettings::default(), None)?;
        let stages = booted(&mut harness);
        assert_eq!(stages.last(), Some(&Stage::Done));
        assert!(
            !stages.contains(&Stage::RebuildingStages),
            "subsequent cold restart must pin directly from refreshed StagePinned without rebuilding"
        );
        let probe = harness.root::<BootProbe>();
        assert!(harness.state(probe)?.faults.is_empty());
        let board = harness.root::<Screens<Board>>();
        let asked = harness.ask(board, &ListScreens)?;
        let Answered::Yes(ScreenList { screens, .. }) = harness.answer(asked)? else {
            panic!("Screens answers ListScreens");
        };
        assert!(screens.iter().any(|screen| screen.name == PinName::new("project-1")));

        Ok(())
    }

    #[test]
    fn boot_auto_rebuilds_when_pin_screen_refuses_compatibility_mismatch() -> Result<(), Unheard> {
        // Catches a stale `.wasm` that passes Library::PublishBytes but fails Screens::PinScreen with a compatibility
        // refusal (NoHead / Missing / Nonconforming / Config) emitting Detached instead of queuing a Sabi rebuild.
        use super::super::release::bundled_views_wasm;
        use aethereal_bloomery_journal::Cause;
        use aethereal_bloomery_reactor::{ReactorSet, View as _, ViewRef};
        use aethereal_bloomery_views::BuildView;
        use aethereal_data::KindName;
        use aethereal_ui::{ListScreens, PinLayer, ScreenList};

        let vault = Arc::new(Memory::default());
        // Sandbox::WASM publishes into Library cleanly, but does not export `bloomery.pong`, so PinScreen refuses
        // with `Refused::NoHead` ("no code is published for `bloomery.pong`"), exercising handle_restore_pinned. The
        // journal has no genesis, whose stages include a Pong, only the view a rebuild asks.
        let mut harness = launch(Arc::clone(&vault), 1_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let mut batch = Batch::new();
        let bundle = batch.stage(&Blob(bundled_views_wasm().expect("bundled views").to_vec()))?;
        let views = BTreeMap::from([(BuildView::NAME, ViewRef { bundle, name: BuildView::NAME })]);
        let set = batch.stage(&ReactorSet { views, ..ReactorSet::default() })?;
        batch.event(&ACTIVE_REACTORS.move_to(set).into_event(), Cause::Seed)?;
        append(&mut harness, &batch)?;
        let seeded = seed_stale_stage(harness, crate::Sandbox::WASM.to_vec(), true)?;

        let mode = StubRebuildMode::Succeed {
            wasm: seeded.fresh_pong_ref,
            tree: seeded.tree,
            toolchain: seeded.toolchain,
            base: seeded.base,
            graph: seeded.graph,
        };
        let mut harness = launch_with_rebuild_stub(Arc::clone(&vault), 2_000, BootSettings::default(), Some(mode))?;
        let stages = booted(&mut harness);
        assert_eq!(stages.last(), Some(&Stage::Done));
        assert!(stages.contains(&Stage::RebuildingStages));

        let probe = harness.root::<BootProbe>();
        assert!(
            harness.state(probe)?.faults.is_empty(),
            "PinScreen compatibility refusal recovered by auto-rebuild must not emit StageRuntimeFault: {:?}",
            harness.state(probe)?.faults
        );
        assert_eq!(
            harness.state(probe)?.hits,
            vec![RebuildToolHit::Plan, RebuildToolHit::Request, RebuildToolHit::Wait]
        );

        let board = harness.root::<Screens<Board>>();
        let asked = harness.ask(board, &ListScreens)?;
        let Answered::Yes(ScreenList { screens, .. }) = harness.answer(asked)? else {
            panic!("Screens answers ListScreens");
        };
        let pinned = screens
            .iter()
            .find(|screen| screen.name == PinName::new("project-1"))
            .expect("stage-1 pinned live after PinScreen refusal triggered auto-rebuild");
        assert_eq!(pinned.kind, KindName::new("bloomery.pong"));
        assert_eq!(pinned.layer, PinLayer::Board);

        Ok(())
    }

    #[test]
    fn boot_auto_rebuild_attempts_at_most_once_and_reports_fault_when_rebuild_fails() -> Result<(), Unheard> {
        // Catches infinite rebuild loops or silent hangs when a stale stage's Sabi auto-rebuild fails to compile.
        use aethereal_data::text;
        use aethereal_ui::{ListScreens, ScreenList};

        let vault = Arc::new(Memory::default());
        let seeded = seed_journal_with_stale_stage(&vault, b"stale-pre-upgrade-wasm".to_vec(), true)?;

        let mode = StubRebuildMode::Fail {
            failed_crate: text!("my_pong"),
            detail: text!("type mismatch after upgrade"),
            diagnostics: text!("error[E0308]: mismatched types in my_pong/src/lib.rs:42"),
            tree: seeded.tree,
            toolchain: seeded.toolchain,
            base: seeded.base,
            graph: seeded.graph,
        };
        let mut harness = launch_with_rebuild_stub(Arc::clone(&vault), 2_000, BootSettings::default(), Some(mode))?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));

        let probe = harness.root::<BootProbe>();
        let hits = harness.state(probe)?.hits.clone();
        assert_eq!(
            hits,
            vec![RebuildToolHit::Plan, RebuildToolHit::Request, RebuildToolHit::Wait],
            "failed auto-rebuild must be attempted at most once per boot"
        );
        assert!(
            harness.state(probe)?.faults.is_empty(),
            "failed auto-rebuild must emit calm StageUpgradeState::Failed instead of loud StageRuntimeFault: {:?}",
            harness.state(probe)?.faults
        );
        let upgrades = harness.state(probe)?.upgrades.clone();
        assert_eq!(upgrades.len(), 2, "expected Rebuilding -> Failed notices: {upgrades:?}");
        assert!(matches!(
            &upgrades[0].state,
            aethereal_bloomery_stage::StageUpgradeState::Rebuilding { stage, .. }
                if *stage == aethereal_bloomery_journal::ProjectId::new(1)
        ));
        match &upgrades[1].state {
            aethereal_bloomery_stage::StageUpgradeState::Failed { stage, kind, branch, crate_dir, diagnostics } => {
                assert_eq!(*stage, aethereal_bloomery_journal::ProjectId::new(1));
                assert_eq!(kind.as_str(), "bloomery.pong");
                assert_eq!(*branch, aethereal_bloomery_journal::HeadRef::EngineMain);
                assert_eq!(crate_dir.as_str(), "my_pong");
                assert!(diagnostics.as_str().contains("type mismatch after upgrade"));
                assert!(diagnostics.as_str().contains("E0308"));
            }
            other => panic!("expected StageUpgradeState::Failed, got {other:?}"),
        }

        let board = harness.root::<Screens<Board>>();
        let asked = harness.ask(board, &ListScreens)?;
        let Answered::Yes(ScreenList { screens, .. }) = harness.answer(asked)? else {
            panic!("Screens answers ListScreens");
        };
        assert!(screens.iter().any(|screen| screen.name == PinName::new("desk")));
        assert!(screens.iter().any(|screen| screen.name == PinName::new("void")));

        Ok(())
    }

    #[test]
    fn boot_falls_back_cleanly_when_sabi_toolchain_is_unseeded() -> Result<(), Unheard> {
        // Catches Boot hanging while waiting for BuildView/SabiSeed in headless or test launches where Sabi is not
        // seeded.
        let vault = Arc::new(Memory::default());
        let seeded = seed_journal_with_stale_stage(&vault, b"stale-pre-upgrade-wasm".to_vec(), false)?;

        let mode = StubRebuildMode::Succeed {
            wasm: seeded.fresh_pong_ref,
            tree: seeded.tree,
            toolchain: seeded.toolchain,
            base: seeded.base,
            graph: seeded.graph,
        };
        let mut harness = launch_with_rebuild_stub(Arc::clone(&vault), 2_000, BootSettings::default(), Some(mode))?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));

        let probe = harness.root::<BootProbe>();
        assert!(
            harness.state(probe)?.hits.is_empty(),
            "must not invoke Sabi build tools when toolchain/BASE_LAYER are unseeded"
        );
        assert!(harness.state(probe)?.faults.is_empty());
        let upgrades = harness.state(probe)?.upgrades.clone();
        assert_eq!(upgrades.len(), 2, "unseeded Sabi fallback must emit Rebuilding -> Failed");
        match &upgrades[1].state {
            aethereal_bloomery_stage::StageUpgradeState::Failed { diagnostics, .. } => {
                assert!(
                    diagnostics.as_str().contains("not seeded"),
                    "failure diagnostics should explain Sabi is not seeded: {diagnostics}"
                );
            }
            other => panic!("expected StageUpgradeState::Failed, got {other:?}"),
        }

        Ok(())
    }

    fn append_second_stale_stage(vault: &Arc<Memory>, seeded: &SeededStaleStage) -> Result<(), Unheard> {
        use aethereal_bloomery_build::{BuildCompleted, BuildRequested};
        use aethereal_bloomery_journal::{Batch, Blob, Cause, Stage as StageArtifact, StagePayload, Staged};
        use aethereal_bloomery_llm::{SessionId, ToolCallInput, ToolCallSettled, ToolName};
        use aethereal_bloomery_views::{StagePinLayer, StagePinned};
        use aethereal_data::{KindName, text};

        let mut seed_harness = launch_with_rebuild_stub(Arc::clone(vault), 1_500, BootSettings::default(), None)?;
        let journal = seed_harness.root::<Journal>();
        let stale2_bytes = seed_harness.put(to_bytes(&Blob(b"stale-stage-2-wasm".to_vec()))?)?;
        let asked = seed_harness.ask(journal, &StageArtifact { payload: StagePayload::Bytes(stale2_bytes) })?;
        let Answered::Yes(Staged::Stored { reference: stale2_any, .. }) = seed_harness.answer(asked)? else {
            panic!("stage-2 stale blob staged");
        };
        let stale2_ref = stale2_any.typed::<Blob>().expect("stage-2 blob ref");

        let build_req_seq = Seq::new(head(&mut seed_harness)?.value() + 1);
        let mut batch = Batch::new();
        batch.event(
            &BuildRequested {
                target: text!("my_pong"),
                tree: seeded.tree,
                toolchain: seeded.toolchain,
                base: seeded.base,
                graph: seeded.graph,
            },
            Cause::Seed,
        )?;
        batch.event(
            &BuildCompleted {
                build: build_req_seq,
                target: text!("my_pong"),
                wasm: stale2_ref,
                diagnostics: Str::empty(),
                cached_steps: 0,
                ran_steps: 1,
            },
            Cause::Seed,
        )?;
        let submit_raw = r#"{"project_id":2,"branch":"branch/desk-stage-2","crate_dir":"crates/stage-2","pin":{"name":"project-2","kind":"bloomery.pong"}}"#;
        let submit_json = aethereal_data::Json::parse(submit_raw, &mut Budget::for_json(submit_raw))
            .expect("valid submit_patch json");
        batch.event(
            &ToolCallSettled {
                session: SessionId::parse("seed-session").expect("valid session id"),
                tool_use_id: Str::from_static("call-submit-stage-2"),
                tool_name: ToolName::parse("submit_patch").expect("valid tool name"),
                input: ToolCallInput::Recorded(submit_json),
                content: Str::empty(),
                attachments: Vec::new(),
                is_error: false,
                slot_updates: BTreeMap::new(),
            },
            Cause::Seed,
        )?;
        batch.event(
            &StagePinned {
                stage: aethereal_bloomery_journal::ProjectId::new(2),
                kind: KindName::new("bloomery.pong"),
                layer: StagePinLayer::Board,
                at: None,
                modules: vec![stale2_ref],
            },
            Cause::Seed,
        )?;
        commit_batch(&mut seed_harness, &batch)?;

        Ok(())
    }

    #[test]
    fn boot_serial_upgrade_rebuild_queue_processes_multiple_stale_stages_one_at_a_time() -> Result<(), Unheard> {
        // Catches concurrent rebuild saturation or queue stalls when multiple stale stages need background upgrades,
        // and verifies branch/crate_dir/diagnostics metadata flows into StageUpgradeState::Failed.
        use aethereal_bloomery_stage::{StageUpgradeNotice, StageUpgradeState};
        use aethereal_data::text;
        use aethereal_ui::{ListScreens, ScreenList};

        let vault = Arc::new(Memory::default());
        let seeded = seed_journal_with_stale_stage(&vault, b"stale-stage-1-wasm".to_vec(), true)?;
        append_second_stale_stage(&vault, &seeded)?;

        let mode = StubRebuildMode::Sequence {
            steps: vec![
                StubRebuildStep::Succeed {
                    wasm: seeded.fresh_pong_ref,
                    tree: seeded.tree,
                    toolchain: seeded.toolchain,
                    base: seeded.base,
                    graph: seeded.graph,
                },
                StubRebuildStep::Fail {
                    failed_crate: text!("stage_2"),
                    detail: text!("API changed"),
                    diagnostics: text!("error[E0425]: cannot find type `OldWidget`"),
                    tree: seeded.tree,
                    toolchain: seeded.toolchain,
                    base: seeded.base,
                    graph: seeded.graph,
                },
            ],
            cursor: 0,
        };
        let mut harness = launch_with_rebuild_stub(Arc::clone(&vault), 2_000, BootSettings::default(), Some(mode))?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));

        let probe = harness.root::<BootProbe>();
        assert_eq!(
            harness.state(probe)?.hits,
            vec![
                RebuildToolHit::Plan,
                RebuildToolHit::Request,
                RebuildToolHit::Wait,
                RebuildToolHit::Plan,
                RebuildToolHit::Request,
                RebuildToolHit::Wait,
            ],
            "background upgrade queue must compile stale stages strictly serially (one stage at a time)"
        );
        assert!(harness.state(probe)?.faults.is_empty());

        let upgrades = harness.state(probe)?.upgrades.clone();
        assert_eq!(upgrades.len(), 4, "expected 2 Rebuilding notices then Ready + Failed: {upgrades:?}");
        assert!(matches!(
            &upgrades[0],
            StageUpgradeNotice { state: StageUpgradeState::Rebuilding { stage, .. } }
                if *stage == aethereal_bloomery_journal::ProjectId::new(1)
        ));
        assert!(matches!(
            &upgrades[1],
            StageUpgradeNotice { state: StageUpgradeState::Rebuilding { stage, branch, crate_dir, .. } }
                if *stage == aethereal_bloomery_journal::ProjectId::new(2)
                    && *branch == aethereal_bloomery_journal::HeadRef::Branch(Str::from_static("desk-stage-2"))
                    && crate_dir.as_str() == "crates/stage-2"
        ));
        assert_eq!(
            upgrades[2],
            StageUpgradeNotice {
                state: StageUpgradeState::Ready { stage: aethereal_bloomery_journal::ProjectId::new(1) }
            }
        );
        match &upgrades[3].state {
            StageUpgradeState::Failed { stage, kind, branch, crate_dir, diagnostics } => {
                assert_eq!(*stage, aethereal_bloomery_journal::ProjectId::new(2));
                assert_eq!(kind.as_str(), "bloomery.pong");
                assert_eq!(*branch, aethereal_bloomery_journal::HeadRef::Branch(Str::from_static("desk-stage-2")));
                assert_eq!(crate_dir.as_str(), "crates/stage-2");
                assert!(diagnostics.as_str().contains("OldWidget"));
            }
            other => panic!("expected Failed for project-2, got {other:?}"),
        }

        let board = harness.root::<Screens<Board>>();
        let asked = harness.ask(board, &ListScreens)?;
        let Answered::Yes(ScreenList { screens, .. }) = harness.answer(asked)? else {
            panic!("Screens answers ListScreens");
        };
        assert!(screens.iter().any(|screen| screen.name == PinName::new("project-1")));
        assert!(!screens.iter().any(|screen| screen.name == PinName::new("project-2")));

        Ok(())
    }

    /// The screens pinned on the launch's board, by name.
    fn pinned_names(harness: &mut Harness<Bench>) -> Result<Vec<PinName>, Unheard> {
        let board = harness.root::<Screens<Board>>();
        let asked = harness.ask(board, &aethereal_ui::ListScreens)?;
        let Answered::Yes(aethereal_ui::ScreenList { screens, .. }) = harness.answer(asked)? else {
            panic!("Screens answers ListScreens");
        };

        Ok(screens.into_iter().map(|screen| screen.name).collect())
    }

    /// The projects `StageBus` lists, Void aside.
    fn listed_projects(harness: &mut Harness<Bench>) -> Result<Vec<aethereal_bloomery_journal::ProjectId>, Unheard> {
        let bus = harness.root::<crate::StageBus>();
        let asked = harness.ask(bus, &aethereal_bloomery_stage::ReadStageSnapshot)?;
        let Answered::Yes(snapshot) = harness.answer(asked)? else {
            panic!("StageBus answers ReadStageSnapshot");
        };

        Ok(snapshot.stages.iter().filter_map(|state| state.id.project()).collect())
    }

    /// Rebuild tools that would build `seeded`'s stage afresh.
    fn rebuilds_fresh(seeded: &SeededStaleStage) -> StubRebuildMode {
        StubRebuildMode::Succeed {
            wasm: seeded.fresh_pong_ref,
            tree: seeded.tree,
            toolchain: seeded.toolchain,
            base: seeded.base,
            graph: seeded.graph,
        }
    }

    #[test]
    fn a_stage_deployed_on_another_binary_is_rebuilt_while_the_bundled_one_stands_in() -> Result<(), Unheard> {
        // Catches an upgrade leaving live a stage the user deployed on the binary before it, which the engine runs, but
        // which was built against kinds of mail that may have changed since; `Boot` restoring it over the bundled one as
        // the last deploy, and as what a project is pinned by; or leaving it out with nothing said.
        use super::super::release::{BUNDLED_GUESTS, BundledGuests, PONG_STAGE_KEY};
        use aethereal_bloomery_build::{BuildCompleted, BuildRequested};
        use aethereal_bloomery_journal::Cause;
        use aethereal_bloomery_stage::{ACTIVE_STAGES, StageSet};
        use aethereal_bloomery_tree::Commit;
        use aethereal_bloomery_views::BuildDeployed;
        use aethereal_data::{Digest, FixedStr, KindName, text};

        let vault = Arc::new(Memory::default());
        let seeded = seed_journal_with_stale_stage(&vault, crate::Pong::WASM.to_vec(), true)?;
        let SeededStaleStage { tree, toolchain, base, graph, fresh_pong_ref } = seeded;
        let key = FixedStr::<64>::try_from(PONG_STAGE_KEY).expect("a key");

        let mut harness = launch(Arc::clone(&vault), 1_500)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let build = Seq::new(log(&mut harness)?.last().map_or(0, |entry| entry.seq.value()) + 1);
        let target = Str::from_static(PONG_STAGE_KEY);
        let mut batch = Batch::new();
        let stale = batch.stage(&Blob(versioned(crate::Pong::WASM, "before")))?;
        batch.event(&BuildRequested { target: target.clone(), tree, toolchain, base, graph }, Cause::Seed)?;
        let diagnostics = Str::empty();
        let completed = BuildCompleted { build, target, wasm: stale, diagnostics, cached_steps: 0, ran_steps: 1 };
        batch.event(&completed, Cause::Seed)?;
        let commit = batch.stage(&Commit { tree, parents: Vec::new(), message: text!("a change"), author: None })?;
        let deployed = BuildDeployed {
            commit,
            tree,
            builds: vec![build],
            modules: vec![stale],
            publish: 1,
            kinds: vec![KindName::new("bloomery.pong")],
            promoted: false,
        };
        batch.event(&deployed, Cause::Seed)?;
        let stages = batch.stage(&StageSet { bundles: BTreeMap::from([(key, stale)]) })?;
        batch.event(&ACTIVE_STAGES.move_to(stages).into_event(), Cause::Seed)?;
        // Nothing of the binary that installed the guests is recorded, so this one is another.
        let installed = batch.stage(&BundledGuests::default())?;
        batch.event(&BUNDLED_GUESTS.move_to(installed).into_event(), Cause::Seed)?;
        append(&mut harness, &batch)?;
        drop(harness);

        let mode = rebuilds_fresh(&seeded);
        let mut harness = launch_with_rebuild_stub(Arc::clone(&vault), 2_000, BootSettings::default(), Some(mode))?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));

        let probe = harness.root::<BootProbe>();
        let hits = [RebuildToolHit::Plan, RebuildToolHit::Request, RebuildToolHit::Wait];
        assert_eq!(harness.state(probe)?.hits, hits, "the user's is rebuilt from the tree it was deployed of");
        assert!(harness.state(probe)?.faults.is_empty(), "{:?}", harness.state(probe)?.faults);
        drop(harness);

        // The stub journals no build, so it is as stale to the next launch, which has nothing to rebuild it with.
        let mut harness = launch_with_rebuild_stub(Arc::clone(&vault), 2_500, BootSettings::default(), None)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let probe = harness.root::<BootProbe>();
        assert!(harness.state(probe)?.told_of("pong"), "{:?}", harness.state(probe)?.faults);
        let engine = Steps::engine(harness.host());
        let live = engine.head(&KindName::new("bloomery.pong")).and_then(|head| engine.blob(head.blob()));
        assert!(live.map(Digest::of) == Some(Digest::of(crate::Pong::WASM)), "the bundled stage stands in");
        let mut heads = Heads::new();
        for entry in &log(&mut harness)? {
            heads.apply(entry).expect("the head folds");
        }
        let HeadBinding::Current(stages) = heads.get(&ACTIVE_STAGES) else {
            panic!("`stages/active` is set");
        };
        let stages: StageSet = artifact(&mut harness, stages)?;
        assert_eq!(stages.bundles[&key], fresh_pong_ref, "the bundled stage stands in");

        Ok(())
    }

    #[test]
    fn boot_restores_only_the_entry_screen_of_a_multi_actor_bundle() -> Result<(), Unheard> {
        // Catches boot pinning each helper actor a guest deploys beside its pinned screen as a project of its own,
        // then showing every one of them as out of date once the board refuses it.
        use super::super::release::DEPLOYED_SOURCE;
        use aethereal_bloomery_journal::{Batch, Cause, ProjectId};
        use aethereal_bloomery_tree::Commit;
        use aethereal_bloomery_views::BuildDeployed;
        use aethereal_data::{KindName, text};

        let vault = Arc::new(Memory::default());
        let seeded = seed_journal_with_stale_stage(&vault, crate::Pong::WASM.to_vec(), true)?;

        let mut harness = launch(Arc::clone(&vault), 1_500)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let mut batch = Batch::new();
        let commit = batch.stage(&Commit {
            tree: seeded.tree,
            parents: Vec::new(),
            message: text!("deploy a screen with its helpers"),
            author: Some(text!("bloomery")),
        })?;
        batch.event(
            &BuildDeployed {
                commit,
                tree: seeded.tree,
                builds: vec![Seq::new(42)],
                modules: vec![seeded.fresh_pong_ref],
                publish: 1,
                kinds: vec![
                    KindName::new("bloomery.pong"),
                    KindName::new("ichor.mesh.bake_worker"),
                    KindName::new("ichor.mesh.baker"),
                    KindName::new("ichor.render.performer"),
                    KindName::new("ichor.render.stage"),
                ],
                promoted: true,
            },
            Cause::Seed,
        )?;
        batch.event(&DEPLOYED_SOURCE.move_to(commit).into_event(), Cause::Seed)?;
        append(&mut harness, &batch)?;
        drop(harness);

        let mode = rebuilds_fresh(&seeded);
        let mut harness = launch_with_rebuild_stub(Arc::clone(&vault), 2_000, BootSettings::default(), Some(mode))?;
        let stages = booted(&mut harness);
        assert_eq!(stages.last(), Some(&Stage::Done));
        assert!(!stages.contains(&Stage::RebuildingStages), "no helper is rebuilt as a stage: {stages:?}");

        let probe = harness.root::<BootProbe>();
        assert!(harness.state(probe)?.upgrades.is_empty(), "{:?}", harness.state(probe)?.upgrades);
        assert!(harness.state(probe)?.faults.is_empty(), "{:?}", harness.state(probe)?.faults);
        assert_eq!(listed_projects(&mut harness)?, vec![ProjectId::new(1)]);
        assert_eq!(pinned_names(&mut harness)?.len(), 3, "the backdrop, the desk, and the one entry screen");

        Ok(())
    }

    #[test]
    fn boot_makes_no_project_of_a_helper_actor_an_old_journal_pinned() -> Result<(), Unheard> {
        // Catches a recorded pin of an actor that is no screen shown as a failed or out-of-date project, when another
        // project is pinned by its bundle's real screen.
        use aethereal_bloomery_journal::{Batch, Cause, ProjectId, Stage as StageArtifact, StagePayload, Staged};
        use aethereal_bloomery_views::{StagePinLayer, StagePinned};
        use aethereal_data::KindName;

        let vault = Arc::new(Memory::default());
        let pong = crate::Pong::WASM.to_vec();
        let greeter = include_bytes!(env!("AETHEREAL_BLOOMERY_RELOAD_WASM")).to_vec();

        let mut harness = launch(Arc::clone(&vault), 1_000)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
        let journal = harness.root::<Journal>();
        let mut batch = Batch::new();
        let mut modules = Vec::new();
        for wasm in [pong, greeter] {
            let blob = harness.put(wasm.clone())?;
            let asked = harness.ask(journal, &StageArtifact { payload: StagePayload::Bytes(blob) })?;
            assert!(matches!(harness.answer(asked)?, Answered::Yes(Staged::Stored { .. })));
            modules.push(batch.stage(&Blob(wasm))?);
        }
        for (project, kind) in [(1, "bloomery.pong"), (2, "bloomery.reload.greeter")] {
            let pinned = StagePinned {
                stage: ProjectId::new(project),
                kind: KindName::new(kind),
                layer: StagePinLayer::Board,
                at: None,
                modules: modules.clone(),
            };
            batch.event(&pinned, Cause::Seed)?;
        }
        append(&mut harness, &batch)?;
        drop(harness);

        let mut harness = launch_with_rebuild_stub(Arc::clone(&vault), 2_000, BootSettings::default(), None)?;
        assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));

        let probe = harness.root::<BootProbe>();
        assert!(harness.state(probe)?.upgrades.is_empty(), "{:?}", harness.state(probe)?.upgrades);
        assert!(harness.state(probe)?.faults.is_empty(), "{:?}", harness.state(probe)?.faults);
        assert_eq!(listed_projects(&mut harness)?, vec![ProjectId::new(1)]);

        Ok(())
    }

    #[test]
    fn boot_leaves_a_project_put_away_alone_until_its_owner_brings_it_back() -> Result<(), Unheard> {
        // Catches boot rebuilding, pinning, or failing the stale stage of an archived or deleted project, handing its
        // id to a new project, and a project brought back staying unmounted until the next launch.
        use aethereal_bloomery_journal::{Batch, Cause, ProjectId};
        use aethereal_bloomery_stage::{
            AllocateProjectId, ProjectRosterChanged, ProjectRosterState, StageUpgradeState,
        };

        let project = ProjectId::new(1);
        for state in [ProjectRosterState::Archived, ProjectRosterState::Deleted] {
            let vault = Arc::new(Memory::default());
            let seeded = seed_journal_with_stale_stage(&vault, b"stale-pre-upgrade-wasm".to_vec(), true)?;
            let mut harness = launch(Arc::clone(&vault), 1_500)?;
            assert_eq!(booted(&mut harness).last(), Some(&Stage::Done));
            let put_away = ProjectRosterChanged { project, state };
            let mut batch = Batch::new();
            batch.event(&put_away, Cause::Seed)?;
            append(&mut harness, &batch)?;
            drop(harness);

            let mode = rebuilds_fresh(&seeded);
            let mut harness = launch_with_rebuild_stub(Arc::clone(&vault), 2_000, BootSettings::default(), Some(mode))?;
            let stages = booted(&mut harness);
            assert_eq!(stages.last(), Some(&Stage::Done));
            assert!(!stages.contains(&Stage::RebuildingStages), "{state:?}: {stages:?}");
            assert!(!stages.contains(&Stage::RestoringStages), "{state:?}: {stages:?}");

            let probe = harness.root::<BootProbe>();
            assert!(harness.state(probe)?.hits.is_empty(), "{state:?} runs no build tool");
            assert!(harness.state(probe)?.upgrades.is_empty(), "{state:?}: {:?}", harness.state(probe)?.upgrades);
            assert!(harness.state(probe)?.faults.is_empty(), "{state:?}: {:?}", harness.state(probe)?.faults);
            assert!(listed_projects(&mut harness)?.is_empty(), "{state:?} is not registered as a live stage");

            let bus = harness.root::<crate::StageBus>();
            let asked = harness.ask(bus, &AllocateProjectId { min_project: project })?;
            assert_eq!(harness.answer(asked)?, Answered::Yes(ProjectId::new(2)), "{state:?} keeps its id");

            let review_queue = harness.root::<crate::runtime::ReviewQueue>();
            let back = ProjectRosterChanged { project, state: ProjectRosterState::Active };
            harness.tell(review_queue, &aethereal_bloomery_stage::ReviewAction::SetProjectRoster(back))?;
            harness.wait_until(|harness| {
                run(harness, 1);
                let upgrades = &harness.state(probe)?.upgrades;
                let ready =
                    upgrades.last().is_some_and(|last| last.state == StageUpgradeState::Ready { stage: project });
                Ok(ready.then_some(()))
            })?;
            assert!(pinned_names(&mut harness)?.contains(&PinName::new("project-1")), "{state:?} mounts once back");
        }

        Ok(())
    }

    #[test]
    fn boot_drives_native_splash_through_startup_phases_and_dismisses_once_desk_is_pinned() -> Result<(), Unheard> {
        // Catches Boot failing to update BootSplash while bundled defaults compile and workspace opens, failing to
        // dismiss and close BootSplash once Desk is pinned, or leaking a splash entry into Screens::list_screens.
        use crate::splash::BootSplash;
        use aethereal_ui::ListScreens;
        use core::time::Duration;

        let vault = Arc::new(Memory::default());
        let program = Bench::program()
            .with_cycle::<(Tick, Prepare, Render)>()
            .with_guests(Arc::new(Runtime::default()))
            .with_engine(engine())
            .root::<Windows>()
            .root::<Renderer>()
            .root::<BootSplash>()
            .root::<Files>()
            .root::<aethereal_audio::Audio>()
            .root::<Library>()
            .root::<Tools>()
            .root::<aethereal_daemons::Daemons>()
            .root::<Tcp>()
            .root::<Http>()
            .root::<Journal>()
            .root::<aethereal_bloomery_tree::git::remote::GitRemote>()
            .root::<aethereal_wasi::Wasi>()
            .root::<SabiSeed>()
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
            .root::<crate::runtime::ReviewQueue>()
            .root::<crate::runtime::GitBridge>()
            .root::<crate::AgentBus>()
            .root::<crate::runtime::Colony>()
            .root::<Screens<Board>>()
            .root::<Toolbox<(LogsTool, EngineStatsTool, RecentStallsTool, ScreensTools), Tools>>()
            .root::<Viewers<Board>>()
            .root_with::<Boot<Board>>(BootSettings::default())
            .draws::<(Screens<Board>, BootSplash)>();
        let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
        let mut harness = Harness::over(built)?;
        harness.set_wall_time(WallTime::from_millis(1_000));
        let services = Services::none().with::<dyn Vault>(vault);
        Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
        Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

        let boot = harness.root::<Boot<Board>>();
        let board = harness.root::<Screens<Board>>();
        let splash = harness.root::<BootSplash>();
        let mut observed_phases: Vec<String> = vec![harness.state(splash)?.state().phase().as_str().to_owned()];

        harness.wait_until(|harness| {
            if harness.step_turns().is_empty() && !harness.pump_one_blocking() {
                harness.advance(Duration::from_millis(16));
            }
            if let Ok(live_splash) = harness.state(splash) {
                let phase = live_splash.state().phase().as_str().to_owned();
                if observed_phases.last() != Some(&phase) {
                    observed_phases.push(phase);
                }
            }
            let boot_done = harness.state(boot)?.stage() == Stage::Done;
            let splash_closed = matches!(harness.state(splash), Err(Unheard::NoState));
            Ok((boot_done && splash_closed).then_some(()))
        })?;

        assert!(
            observed_phases.iter().any(|phase| phase == "Starting Studio runtime…"),
            "expected BootSplash to show compiling phase, saw {observed_phases:?}"
        );
        assert!(
            observed_phases.iter().any(|phase| phase == "Opening workspace…"),
            "expected BootSplash to show opening workspace phase, saw {observed_phases:?}"
        );
        assert!(
            matches!(harness.state(splash), Err(Unheard::NoState)),
            "BootSplash must close cleanly after Desk is pinned and boot finishes"
        );

        let asked = harness.ask(board, &ListScreens)?;
        let Answered::Yes(listed) = harness.answer(asked)? else {
            panic!("Screens did not answer ListScreens");
        };
        let names: Vec<&str> = listed.screens.iter().map(|screen| screen.name.key().as_str()).collect();
        assert_eq!(names, vec!["void", "desk"], "steady-state Screens list_screens must not contain splash");

        Ok(())
    }

    #[test]
    fn boot_halts_with_fatal_splash_when_sabi_base_bundle_has_mismatched_guest_abi() -> Result<(), Unheard> {
        // Catches `Boot` dismissing `BootSplash` and silently starting Bloomery with an ABI-mismatched Sabi libraries
        // bundle instead of halting on a fatal diagnostic splash screen and logging `Level::Error`.
        use super::super::build::{HOST_ABI, SabiSeedSettings, seed_tests};
        use crate::splash::{BootSplash, SplashLifecycle};
        use aethereal_chassis_headless::scratch::Scratch;
        use aethereal_ui::InspectScreen;
        use core::time::Duration;
        use std::fs;

        let dir = Scratch::new("boot-sabi-abi-mismatch");
        let (sysroot_set, sysroot_artifacts) = seed_tests::sysroot();
        let (libraries_set, libraries_artifacts) = seed_tests::prebuilt();
        let sysroot_path = dir.path("sysroot.bundle");
        let libraries_path = dir.path("base.bundle.gz");
        fs::write(&sysroot_path, seed_tests::bundle(sysroot_set, &sysroot_artifacts))
            .unwrap_or_else(|error| panic!("sysroot writes: {error}"));
        fs::write(&libraries_path, seed_tests::gzip(&seed_tests::bundle(libraries_set, &libraries_artifacts)))
            .unwrap_or_else(|error| panic!("libraries write: {error}"));
        let mismatched_hash = HOST_ABI.guest_abi_hash ^ 1;
        let sidecar_path = dir.path("base.bundle.gz.sources.toml");
        fs::write(&sidecar_path, format!("[abi]\nguest_abi_hash = \"0x{mismatched_hash:016x}\"\n"))
            .unwrap_or_else(|error| panic!("sidecar writes: {error}"));
        let sabi_settings = SabiSeedSettings {
            sysroot_bundle: sysroot_path.display().to_string(),
            libraries_bundle: libraries_path.display().to_string(),
            ..SabiSeedSettings::default()
        };

        let vault = Arc::new(Memory::default());
        let program = Bench::program()
            .with_cycle::<(Tick, Prepare, Render)>()
            .with_guests(Arc::new(Runtime::default()))
            .with_engine(engine())
            .root::<Windows>()
            .root::<Renderer>()
            .root::<BootSplash>()
            .root::<Files>()
            .root::<aethereal_audio::Audio>()
            .root::<Library>()
            .root::<Tools>()
            .root::<aethereal_daemons::Daemons>()
            .root::<Tcp>()
            .root::<Http>()
            .root::<Journal>()
            .root::<aethereal_bloomery_tree::git::remote::GitRemote>()
            .root::<aethereal_wasi::Wasi>()
            .root_with::<SabiSeed>(sabi_settings)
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
            .root::<crate::runtime::ReviewQueue>()
            .root::<crate::runtime::GitBridge>()
            .root::<crate::AgentBus>()
            .root::<crate::runtime::Colony>()
            .root::<Screens<Board>>()
            .root::<Toolbox<(LogsTool, EngineStatsTool, RecentStallsTool, ScreensTools), Tools>>()
            .root::<Viewers<Board>>()
            .root_with::<Boot<Board>>(BootSettings::default())
            .draws::<(Screens<Board>, BootSplash)>();
        let built = program.build().map_err(|error| Unheard::Program(error.to_string()))?;
        let mut harness = Harness::over(built)?;
        harness.set_wall_time(WallTime::from_millis(1_000));
        let services = Services::none().with::<dyn Vault>(vault);
        Steps::engine(harness.host()).set_jobs(Arc::new(Inline::new(Arc::new(services))));
        Steps::engine(harness.host()).set_blocking(Arc::new(InlineBlocking));

        let boot = harness.root::<Boot<Board>>();
        let splash = harness.root::<BootSplash>();
        harness.wait_until(|harness| {
            if harness.step_turns().is_empty() && !harness.pump_one_blocking() {
                harness.advance(Duration::from_millis(16));
            }
            let boot_done = harness.state(boot)?.stage() == Stage::Done;
            let splash_failed = harness.state(splash).is_ok_and(|live| live.state().is_failed());
            Ok((boot_done && splash_failed).then_some(()))
        })?;

        // Pump extra frames so Prepare/Render lay out the fatal error card and trailing messages cannot dismiss it.
        for _ in 0..4 {
            let _ = harness.pump_one_blocking();
            crate::tests::pump_step(&mut harness, Duration::from_millis(40));
        }

        let live_splash = harness.state(splash)?;
        assert_eq!(live_splash.state().lifecycle(), SplashLifecycle::Failed);
        let error = live_splash.state().error().expect("fatal BootSplash error recorded");
        let bundle_text = libraries_path.display().to_string();
        for part in [bundle_text.as_str(), "guest_abi_hash", "cargo xtask pack-sabi-base"] {
            assert!(error.detail.as_str().contains(part), "expected `{part}` in `{}`", error.detail);
        }
        assert!(error.recovery.as_str().contains("cargo xtask pack-sabi-base"), "{}", error.recovery);

        let asked = harness.ask(splash, &InspectScreen::default())?;
        let Answered::Yes(report) = harness.answer(asked)? else {
            panic!("BootSplash did not answer InspectScreen");
        };
        assert!(report.findings.is_empty(), "fatal error splash had layout findings: {:?}", report.findings);
        assert!(report.nodes.iter().any(|node| node.name.as_deref() == Some("boot_splash_error_detail")));

        let boot_logged_error = Steps::engine(harness.host()).log(boot.seated()).any(
            |entry| matches!(entry, LogEntry::Line { level: Level::Error, text } if text.contains("guest_abi_hash")),
        );
        assert!(boot_logged_error, "Boot must log Level::Error naming guest_abi_hash");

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
            pin_sources: Vec::new(),
            pin_viewers: Vec::new(),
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
                    actor: ActorPath::new("aether.ui.screens/bloomery.desk:1"),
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
            "- Element :desk/msg_43:\n  actor: aether.ui.screens/bloomery.desk:1\n  screen: desk (bloomery.desk)\n  \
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
        .root_by::<NativeJournal>(runtime.journal)
        .root_with::<Wasi>(runtime.wasi)
        .root_with::<BuildDriver>(runtime.build)
        .root_with::<SabiSeed>(runtime.sabi)
        .root_by::<NativeDriver>(runtime.driver)
        .root_by::<NativeReactors>(runtime.reactors)
        .root::<HttpsEffects>()
        .root::<ToolsEffects>()
        .root::<LibraryEffects>()
        .root::<Processes>()
        .root_with::<Acp>(runtime.acp)
        .root::<Mcp>()
        .root_by::<NativeAcpSessions>(runtime.acp_sessions)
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

    let scratch = Scratch::new("resolve-agent");
    let local_bin = scratch.path(".local").join("bin");
    let cargo_bin = scratch.path(".cargo").join("bin");
    let path_bin = scratch.path("sys-bin");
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
        resolve_agent_program("agy", Some(&empty_path), Some(scratch.root())).as_str(),
        local_agy.to_str().expect("utf8 path"),
        "absent from PATH resolves to $HOME/.local/bin/<cmd>"
    );
    assert_eq!(
        resolve_agent_program("codex", Some(&empty_path), Some(scratch.root())).as_str(),
        cargo_codex.to_str().expect("utf8 path"),
        "falls back to $HOME/.cargo/bin/<cmd> and skips non-executable entries"
    );
    assert_eq!(
        resolve_agent_program("claude", Some(&sys_path), Some(scratch.root())).as_str(),
        "claude",
        "command already executable on PATH stays untouched"
    );
    assert_eq!(
        resolve_agent_program("/opt/custom/agy", Some(&empty_path), Some(scratch.root())).as_str(),
        "/opt/custom/agy",
        "explicit absolute paths are never rewritten"
    );
    assert_eq!(
        resolve_agent_program("./bin/agy", Some(&empty_path), Some(scratch.root())).as_str(),
        "./bin/agy",
        "explicit relative paths are never rewritten"
    );
}

#[test]
fn default_runtime_settings_register_both_agy_and_claude_profiles_and_probe_missing_claude_cleanly()
-> Result<(), Unheard> {
    // Catches default Studio ACP settings dropping either `agy` or `claude`, wiring the wrong protocol dialect, or
    // crashing/breaking `agy` when the `claude` CLI is absent on a host.
    use aethereal_acp::{AcpStartError, AgentProtocol, ListProfiles, ProbeAgent, ProbeResult, ProfileList};
    use aethereal_process::ProcessesSettings;

    let scratch = Scratch::new("acp-default-profiles");
    let mut settings = RuntimeSettings::kept_in(scratch.root());
    let agy_name = AgentProfileName::parse(Str::from_static(DEFAULT_ACP_PROFILE)).expect("valid agy profile");
    let claude_name = AgentProfileName::parse(Str::from_static(CLAUDE_ACP_PROFILE)).expect("valid claude profile");

    let agy_profile = settings.acp.profile(&agy_name).expect("agy registered by default");
    assert_eq!(agy_profile.protocol, AgentProtocol::Acp);
    assert_eq!(agy_profile.program.as_str(), "agy");

    let claude_profile = settings.acp.profile(&claude_name).expect("claude registered by default");
    assert_eq!(claude_profile.protocol, AgentProtocol::ClaudeStreamJson);
    assert_eq!(claude_profile.program.as_str(), "claude");
    assert_eq!(claude_profile.args, vec![text!("--tools"), text!("")]);

    // Point `claude` to a nonexistent binary so ProbeAgent exercises the uninstalled-CLI path deterministically.
    for named in &mut settings.acp.profiles {
        if named.name == claude_name {
            named.profile.program = text!("/nonexistent/bloomery-test-claude-binary");
        }
    }

    let mut harness = Harness::of(
        Headless::program()
            .root_with::<Processes>(ProcessesSettings { kill_after_millis: 5_000 })
            .root_with::<Acp>(settings.acp),
    )?;
    let acp = harness.root::<Acp>();

    let listed = harness.ask(acp, &ListProfiles)?;
    let Answered::Yes(ProfileList { profiles }) = harness.answer(listed)? else {
        panic!("Acp::ListProfiles must answer");
    };
    assert_eq!(profiles, vec![agy_name, claude_name.clone()]);

    let probed = harness.ask(acp, &ProbeAgent { profile: claude_name, working_dir: None })?;
    let Answered::Yes(result) = harness.answer(probed)? else {
        panic!("Acp::ProbeAgent must answer");
    };
    assert_eq!(result, ProbeResult::Unavailable(AcpStartError::NotFound));

    Ok(())
}
