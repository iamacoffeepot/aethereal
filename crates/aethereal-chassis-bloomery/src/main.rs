//! `bloomery`: the Bloomery desktop omni-application. It opens one window with a hot-reloadable
//! `Screens<(VoidBackdrop, Desk)>` hosting the soft pixel-dithered ground (`Back`), live guest screens a person's
//! requests take form as (`Board`), and the hotel desk (`Top`) (ADR-0054).
//!
//! It runs standalone: started with no hub flags, it opens and runs whole on its own, its link to a hub optional and
//! dialing nothing (ADR-0038). Given `--link.hub-token`, it links to a hub as every engine does, and ends with its link:
//! spawn it through the hub's `spawn_engine`, so it links as a trusted engine with a `Code` directory of its own for
//! `place_modules`, or start it by hand with the arguments the hub's `mint_token` answers. `--size 1280x720` sizes its
//! window, `--mode` shows it so as it opens, and `--title` names it; `--help` lists every flag it reads.
//!
//! Its runtime runs embedded in its own process, needing no hub ([`runtime`](aethereal_chassis_bloomery::runtime)):
//! over its tools, TCP capability, TLS, HTTP, and secrets, then the journal, the WASI root, the Sabi build driver and
//! its seed, the program driver, the reactors, the outbound HTTPS effects, and the effects that list and call
//! Bloomery's own tools and publish to its library; its build tools, `request_build` and `build_status`, and its
//! source tools, `list_branches`, `create_branch`, `merge_branch`, and `publish_build`, which deploys a commit, are
//! among those tools. Last of its roots, [`Boot`](aethereal_chassis_bloomery::runtime::Boot)
//! appends one `Booted` to the journal once `Screens` has pinned its defaults and the tools have settled, so a
//! reactor answers each launch. Its journal and view snapshots are kept in Bloomery's per-user data directory (on Linux
//! `$XDG_DATA_HOME/bloomery`), which `--journal.root` and `--reactors.view-snapshot-dir` move; its secrets vault is
//! kept only where `--secrets.vault-path` names one, sealed by the key `--secrets.kek-file` names.
//! `--sabi.toolchain-dir` names Sabi's toolchain directory, seeding its programs and base layer into the journal
//! (`--sabi.programs-dir` and `--sabi.sysroot-bundle` name either apart, raw or gzipped as Sabi releases them), and
//! `--sabi.libraries-bundle` lays the prebuilt libraries `cargo xtask pack-sabi-base` packs over the sysroot. Each
//! root's flags are named within its section, as `--driver.max-wasm-stack-bytes`, `--reactors.max-wasm-stack-bytes`,
//! `--engine.workers`, and `--running.blocking-workers` (ADR-0028, ADR-0072). By default step
//! workers stay within the first L3 cache group while `BlockingCrew` scales across spare physical cores up to
//! `MOST_BESIDE_THREADS`.

#![recursion_limit = "256"]
#![allow(clippy::print_stdout, clippy::print_stderr)] // A binary prints how it ended.

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use aethereal_acp::Acp;
    use aethereal_actor::{Beginning, Fault, Prepare, Render, Sleep, Tick, Turn, actor, path};
    use aethereal_audio::Audio;
    use aethereal_bloomery_acp::AcpStack;
    use aethereal_bloomery_build::BuildDriver;
    use aethereal_bloomery_effects::https::HttpsEffects;
    use aethereal_bloomery_effects::library::LibraryEffects;
    use aethereal_bloomery_effects::tools::ToolsEffects;
    use aethereal_bloomery_journal::JournalSettings;
    use aethereal_bloomery_stage::{StageFrameUpdate, StageId, SubscribeFrameBridge, SubscribeViewers, ViewerSnapshot};
    use aethereal_bloomery_test::TestTools;
    use aethereal_bloomery_tree::git::remote::GitRemote;
    use aethereal_chassis_bloomery::host::{
        NativeAcpSessions, NativeDriver, NativeJournal, NativeReactors, NativeTestRunner,
    };
    use aethereal_chassis_bloomery::runtime::{
        AudioBridgeSettings, AudioOutputBridge, BloomeryEnvironments, BloomeryEnvironmentsSettings, Boot, BuildTools,
        Colony, ColonyRuntime, EnvironmentScreenTools, EnvironmentTools, GitBridge, HostWriteTool, JournalMount,
        JournalMountSettings, MOST_BLOB_BYTES, ProofTools, QueueBridge, ReactorTools, RuntimeSettings, SabiSeed,
        SabiSeedSettings, SourceTools, Viewers, ViewersSettings,
    };
    use aethereal_chassis_bloomery::{AgentBus, BootSplash, Desk, StageBus, VoidBackdrop};
    use aethereal_chassis_desktop::{Desktop, WindowSettings, WindowsSettings};
    use aethereal_chassis_headless::native::{Invocation, Invoked, Launched, NativeLayers};
    use aethereal_chassis_headless::{Exit, FileRoots};
    use aethereal_daemons::{Daemons, DaemonsTools};
    use aethereal_data::config::{ConfigError, Overlay, Parts, RootSettings};
    use aethereal_data::{Plain, Str};
    use aethereal_files::{Files, ListMountsTool, ReadTool};
    use aethereal_http::Http;
    use aethereal_library::{Library, LibraryTool};
    use aethereal_link::{Link, LinkSettings};
    use aethereal_math::{Rect2, Vec2};
    use aethereal_mcp::Mcp;
    use aethereal_pace::{PaceTool, Pacer};
    use aethereal_process::Processes;
    use aethereal_render::{CaptureTool, RecordTool, Renderer, StatsTool, TargetTool};
    use aethereal_secrets::Secrets;
    use aethereal_substrate::{EngineSettings, Host};
    use aethereal_tcp::Tcp;
    use aethereal_tls::Tls;
    use aethereal_tools::{EngineStatsTool, LogsTool, RecentStallsTool, Toolbox, Tools};
    use aethereal_ui::{BoardPinFilter, Screens, ScreensTools, SetActiveBoardPin, SetBoardViewport};
    use aethereal_wasi::Wasi;
    use aethereal_window::{InputTool, Mode, PickFile, ReadClipboard, SaveFile, WindowTool, Windows, WriteClipboard};
    use core::error::Error;
    use core::num::{NonZeroU32, NonZeroUsize};
    use std::env;
    use std::path::Path;
    use std::process::ExitCode;
    use std::sync::Arc;
    use std::thread;

    /// The native application's allocator, in place of the system's (the browser chassis keeps its own).
    #[global_allocator]
    static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

    /// The most step workers Bloomery defaults to, keeping sync steps inside the first L3 cache group while leaving
    /// spare physical cores for `BlockingCrew` blocking actors, rendering, and audio (override with `--engine.workers`
    /// and `--running.blocking-workers`).
    const MOST_STEP_WORKERS: NonZeroUsize = NonZeroUsize::new(4).expect("4 is not zero");

    /// Chooses Bloomery's default step-worker count for a host of `parallelism` hardware threads: capped at
    /// [`MOST_STEP_WORKERS`] so spare cores stay free for `BlockingCrew` workers and real-time audio/rendering.
    fn default_step_workers(parallelism: NonZeroUsize) -> NonZeroU32 {
        let clamped = parallelism.min(MOST_STEP_WORKERS);
        NonZeroU32::try_from(clamped).unwrap_or(NonZeroU32::MAX)
    }

    /// The window's title unless `--title` names another.
    const TITLE: &str = "Bloomery";

    /// The most bytes of a frame on the link: room for an image of a large frame.
    const MOST_LINK_BYTES: u32 = 16 << 20;

    /// Runs `bloomery` and maps its outcome to a process exit code.
    pub fn main() -> ExitCode {
        match run() {
            Ok(Launched::Ran(exit)) => {
                println!("exit={exit:?}");
                exit.status()
            }
            Ok(Launched::Printed) => ExitCode::SUCCESS,
            Err(failed) => {
                eprintln!("{failed}");
                ExitCode::FAILURE
            }
        }
    }

    type StudioPins = (VoidBackdrop, Desk);
    type StudioBoard = Screens<StudioPins>;

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.stage_frame_bridge_config")]
    struct StageFrameBridgeConfig;

    /// Active viewer or standalone stage pin reported directly by [`Viewers`].
    #[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.stage_frame_bridge.viewer_pin")]
    enum ActiveViewerPin {
        #[default]
        None,
        Pinned(aethereal_ui::PinName),
    }

    /// Bridges [`StageBus`] and [`Viewers`] viewport and active-pin selection to `Screens`'s `Area::inherit` framing.
    #[derive(Debug, Plain)]
    #[kind(name = "bloomery.stage_frame_bridge")]
    struct StageFrameBridge {
        stage_pin: StageId,
        viewer_pin: ActiveViewerPin,
    }

    impl StageFrameBridge {
        fn sync_active_pin(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let filter = match &self.viewer_pin {
                ActiveViewerPin::Pinned(pin_name) => BoardPinFilter::Only(Str::copy_str(pin_name.key().as_str())),
                ActiveViewerPin::None => match self.stage_pin {
                    StageId::Void => BoardPinFilter::None,
                    StageId::Project(project) => BoardPinFilter::Only(project.pin_label()),
                },
            };
            turn.to(path::<StudioBoard>(())).send(&SetActiveBoardPin { filter })?;
            Ok(())
        }
    }

    #[actor(depends(StageBus, Viewers<StudioPins>, StudioBoard))]
    impl StageFrameBridge {
        fn begin(_: StageFrameBridgeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            turn.to(path::<StageBus>(())).send(&SubscribeFrameBridge)?;
            turn.to(path::<Viewers<StudioPins>>(())).send(&SubscribeViewers)?;
            Ok(Self { stage_pin: StageId::Void, viewer_pin: ActiveViewerPin::None })
        }

        #[tell]
        fn update(&mut self, msg: StageFrameUpdate, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            match msg {
                StageFrameUpdate::SetRect(rect) => {
                    let mapped =
                        rect.map(|r| Rect2 { min: Vec2::new(r.x, r.y), max: Vec2::new(r.x + r.width, r.y + r.height) });
                    turn.to(path::<StudioBoard>(())).send(&SetBoardViewport { rect: mapped })?;
                }
                StageFrameUpdate::SetActivePin(target) => {
                    self.stage_pin = target;
                    self.sync_active_pin(turn)?;
                }
            }
            Ok(())
        }

        #[tell]
        fn viewer_snapshot(&mut self, snapshot: ViewerSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.viewer_pin = snapshot.active_pin().cloned().map_or(ActiveViewerPin::None, ActiveViewerPin::Pinned);
            self.sync_active_pin(turn)
        }
    }

    impl<H: Host> aethereal_substrate::Bootstrap<H> for StageFrameBridge {
        const SECTION: &'static str = "stage_frame_bridge";
        type Settings = ();
        type Needs = ();
        type Provides = ();

        async fn bootstrap(
            (): (),
            (): (),
            cx: &mut aethereal_substrate::Bootstrapping<'_, H, Self>,
        ) -> Result<(), aethereal_substrate::Unbuilt> {
            cx.begin(&(), StageFrameBridgeConfig)?;
            Ok(())
        }
    }

    /// Launches Bloomery: `Screens<(VoidBackdrop, Desk)>` on the desktop chassis with guest WASM runtime, `Library`,
    /// clipboard and sleep guest jobs, its embedded runtime over TCP, an optional hub link, linked only when given a token,
    /// the standard inspection and control tools, and `Boot` last, which journals `Booted` once all of them stand.
    fn run() -> Result<Launched<Exit>, Box<dyn Error>> {
        let parallelism = thread::available_parallelism().unwrap_or(NonZeroUsize::MIN);
        let workers = default_step_workers(parallelism);
        let link = LinkSettings { optional: true, most_bytes: MOST_LINK_BYTES, ..LinkSettings::default() };
        let engine = EngineSettings {
            workers,
            parts: workers,
            read_limit: MOST_LINK_BYTES,
            mail_bytes: 1 << 24,
            blob_bytes: MOST_BLOB_BYTES,
            ..Default::default()
        };
        let window =
            WindowSettings { title: String::from(TITLE), size: [1280, 720], mode: Mode::Windowed, decorations: false };
        let mut runtime = RuntimeSettings::of_this_user();
        runtime.ensure_acp_agent_profile();
        runtime.acp_sessions.prewarm = true;
        runtime.boot.prewarm_desk = true;

        let program = Desktop::program()
            .with_cycle::<(Tick, Prepare, Render)>()
            .with_guests(Arc::new(runtime.guest_runtime()))
            .with_guest_jobs::<(Sleep, ReadClipboard, WriteClipboard, PickFile, SaveFile)>()
            .with_engine(engine)
            .root_with::<Windows>(WindowsSettings(vec![window]))
            .root::<Renderer>()
            .root::<BootSplash>()
            .root::<Pacer>()
            .root::<Audio>()
            .root_with::<Files>(runtime.files)
            .root::<Library>()
            .root::<Tools>()
            .root::<Daemons>()
            .root::<Tcp>()
            .root::<Tls>()
            .root::<Http>()
            .root::<Secrets>()
            .root_by::<NativeJournal>(runtime.journal)
            .root::<GitRemote>()
            .root_with::<Wasi>(runtime.wasi)
            .root_with::<BuildDriver>(runtime.build)
            .root_with::<SabiSeed>(runtime.sabi)
            .root_by::<NativeTestRunner>(runtime.test_runner)
            .root_by::<NativeDriver>(runtime.driver)
            .root_by::<NativeReactors>(runtime.reactors)
            .root::<HttpsEffects>()
            .root::<ToolsEffects>()
            .root::<LibraryEffects>()
            .root::<Processes>()
            .root_with::<Acp>(runtime.acp)
            .root::<Mcp>()
            .root_by::<NativeAcpSessions>(runtime.acp_sessions)
            .root_with::<AcpStack>(runtime.acp_stack)
            .root_with::<Link>(link)
            .root::<AgentBus>()
            .root::<StageBus>()
            .root::<GitBridge>()
            .root::<Colony>()
            .root::<ColonyRuntime>()
            .root::<StudioBoard>()
            .root_by::<BloomeryEnvironments>(BloomeryEnvironmentsSettings::default())
            .root::<Toolbox<
                (
                    (LibraryTool, LogsTool, InputTool, WindowTool, PaceTool),
                    (CaptureTool, RecordTool, TargetTool, StatsTool),
                    (BuildTools, SourceTools, ProofTools, QueueBridge, EngineStatsTool),
                    (RecentStallsTool, ReactorTools, ReadTool, ListMountsTool),
                    (DaemonsTools, ScreensTools, TestTools, EnvironmentTools, EnvironmentScreenTools),
                ),
                Tools,
            >>()
            .root::<HostWriteTool>()
            .root::<Viewers<StudioPins>>()
            .root::<StageFrameBridge>()
            .root_with::<Boot<StudioPins>>(runtime.boot)
            .draws::<(StudioBoard, BootSplash)>()
            .flags(|flags| {
                flags
                    .flag("size", 's', WindowsSettings::FIRST_SIZE)
                    .flag("mode", 'm', WindowsSettings::FIRST_MODE)
                    .flag("title", 't', WindowSettings::TITLE.in_element::<WindowsSettings>(0))
            })
            .read("bloomery", Invocation::new(env::args(), env::vars_os()))?;
        let launched = match program {
            Invoked::Run(ready) => {
                let parts = ready.parts()?;
                let mut config = ready.configuration()?;
                let files = FileRoots::take(&mut config, "files")?;
                let sabi = SabiSeedSettings::take(&mut config, "sabi")?;
                let under_files = files_defaults_overlay(&parts, &files, &sabi)?;
                let ready = ready.layer(under_files);
                let mut config = ready.configuration()?;
                let journal = JournalSettings::take(&mut config, "journal")?;
                let viewer = ViewersSettings::from_journal(&journal);
                let audio_bridge = AudioBridgeSettings::from_journal(&journal);
                let mut beside_journal = Overlay::new("beside the journal");
                beside_journal.set(&parts, &format!("viewer.prefs_path={}", viewer.prefs_path))?;
                let mount = JournalMountSettings::from_journal(&journal);
                let program = ready
                    .layer(beside_journal)
                    .root_with::<JournalMount>(mount)
                    .root_with::<AudioOutputBridge>(audio_bridge);
                Launched::Ran(program.run()?)
            }
            Invoked::Help(text) | Invoked::Describe(text) => {
                println!("{text}");
                Launched::Printed
            }
        };

        Ok(launched)
    }

    /// Builds a low-priority configuration [`Overlay`] aligning default storage paths beneath the resolved
    /// [`FileRoots`] (`journal.root` under `files.save/journal`; `wasi.cache_dir`, `reactors.cache_dir`, and any
    /// installed `sabi` toolchain under `files.cache/{wasi,reactors,sabi}`).
    ///
    /// Placed via `Program::layer` after command-line, environment, and file layers so explicit overrides such as
    /// `--journal.root`, `--wasi.cache-dir`, `--reactors.cache-dir`, or `--sabi.*` always win.
    #[allow(
        clippy::disallowed_methods,
        reason = "startup overlay probes whether an optional Sabi toolchain exists under files.cache/sabi"
    )]
    fn files_defaults_overlay(
        parts: &Parts,
        files: &FileRoots,
        sabi: &SabiSeedSettings,
    ) -> Result<Overlay, ConfigError> {
        let mut overlay = Overlay::new("under files");
        if !files.save.is_empty() {
            let journal_dir = Path::new(&files.save).join("journal");
            overlay.set(parts, &format!("journal.root={}", journal_dir.display()))?;
        }
        if !files.cache.is_empty() {
            let cache_root = Path::new(&files.cache);
            overlay.set(parts, &format!("wasi.cache_dir={}", cache_root.join("wasi").display()))?;
            overlay.set(parts, &format!("reactors.cache_dir={}", cache_root.join("reactors").display()))?;
            let sabi_unconfigured = sabi.toolchain_dir.is_empty()
                && sabi.programs_dir.is_empty()
                && sabi.sysroot_bundle.is_empty()
                && sabi.libraries_bundle.is_empty();
            let sabi_dir = cache_root.join("sabi");
            if sabi_unconfigured && sabi_dir.join("programs").is_file() {
                overlay.set(parts, &format!("sabi.toolchain_dir={}", sabi_dir.display()))?;
            }
        }
        Ok(overlay)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::ffi::OsString;

        #[test]
        fn default_step_workers_clamps_to_most_step_workers_for_high_core_hosts() {
            // Catches step workers grabbing every core on 16- to 32-core machines, which would starve BlockingCrew
            // caches, rendering, and audio, or clamping below available cores on small hosts.
            let cases = [(1, 1), (2, 2), (4, 4), (16, 4), (32, 4)];

            for (parallelism, expected) in cases {
                let cores = NonZeroUsize::new(parallelism).expect("test parallelism is non-zero");
                assert_eq!(default_step_workers(cores).get(), expected, "parallelism={parallelism}");
            }
        }

        #[test]
        fn bloomery_flags_accept_engine_workers_and_blocking_workers() {
            // Catches CLI flag collisions or parsing regressions for `--engine.workers` and `--running.blocking-workers` on
            // Bloomery's desktop configuration.
            use aethereal_chassis_desktop::RunningSettings;
            use aethereal_data::config::RootSettings;
            use aethereal_substrate::{ENGINE, RUNNING};

            let engine = EngineSettings {
                workers: default_step_workers(NonZeroUsize::new(32).expect("32 is non-zero")),
                ..Default::default()
            };
            let invoked = Desktop::program()
                .with_engine(engine)
                .root::<Windows>()
                .root::<Renderer>()
                .read(
                    "bloomery",
                    Invocation::new(
                        ["bloomery", "--engine.workers", "6", "--running.blocking-workers", "14"],
                        std::iter::empty::<(OsString, OsString)>(),
                    ),
                )
                .expect("worker flags parse cleanly");
            let Invoked::Run(program) = invoked else {
                panic!("expected Invoked::Run");
            };
            let mut config = program.configuration().expect("bloomery config decodes");
            let engine = EngineSettings::take(&mut config, ENGINE).expect("engine section decodes");
            let running = RunningSettings::take(&mut config, RUNNING).expect("running section decodes");

            assert_eq!(engine.workers.get(), 6);
            assert_eq!(running.blocking_workers.map(NonZeroU32::get), Some(14));
        }

        #[test]
        #[allow(
            clippy::disallowed_methods,
            reason = "test creates a temporary files.cache/sabi/programs marker to exercise overlay discovery"
        )]
        fn files_defaults_overlay_aligns_storage_under_file_roots_while_preserving_cli_overrides() {
            // Catches --files.save / --files.cache failing to steer journal/wasi/reactors/sabi defaults, or the
            // low-priority overlay clobbering explicit --journal.root / --wasi.cache-dir / --reactors.cache-dir flags.
            use aethereal_bloomery_reactor::ReactorSettings;
            use aethereal_chassis_headless::scratch::Scratch;
            use aethereal_wasi::WasiSettings;

            let scratch = Scratch::new("bloomery-files-overlay");
            let save_root = scratch.root().join("save");
            let cache_root = scratch.root().join("cache");
            let sabi_dir = cache_root.join("sabi");
            std::fs::create_dir_all(&sabi_dir).expect("create sabi dir");
            std::fs::write(sabi_dir.join("programs"), b"").expect("write sabi programs marker");

            let runtime = RuntimeSettings::kept_in(scratch.root());
            let build_program = |args: &[&str]| {
                let invoked = Desktop::program()
                    .root_with::<Files>(runtime.files.clone())
                    .root_by::<NativeJournal>(runtime.journal.clone())
                    .root_with::<Wasi>(runtime.wasi.clone())
                    .root_with::<SabiSeed>(runtime.sabi.clone())
                    .root_by::<NativeReactors>(runtime.reactors.clone())
                    .read("bloomery", Invocation::new(args.iter().copied(), std::iter::empty::<(OsString, OsString)>()))
                    .expect("flags parse");
                let Invoked::Run(ready) = invoked else {
                    panic!("expected Invoked::Run");
                };
                let parts = ready.parts().expect("parts");
                let mut config = ready.configuration().expect("initial config");
                let files = FileRoots::take(&mut config, "files").expect("files");
                let sabi = SabiSeedSettings::take(&mut config, "sabi").expect("sabi");
                let overlay = files_defaults_overlay(&parts, &files, &sabi).expect("overlay");
                let ready = ready.layer(overlay);
                let mut final_cfg = ready.configuration().expect("final config");
                (
                    JournalSettings::take(&mut final_cfg, "journal").expect("journal"),
                    WasiSettings::take(&mut final_cfg, "wasi").expect("wasi"),
                    ReactorSettings::take(&mut final_cfg, "reactors").expect("reactors"),
                    SabiSeedSettings::take(&mut final_cfg, "sabi").expect("sabi"),
                )
            };

            let save_arg = save_root.to_string_lossy().into_owned();
            let cache_arg = cache_root.to_string_lossy().into_owned();
            let (journal, wasi, reactors, sabi) =
                build_program(&["bloomery", "--files.save", &save_arg, "--files.cache", &cache_arg]);
            assert_eq!(Path::new(&journal.root), save_root.join("journal"));
            assert_eq!(Path::new(&wasi.cache_dir), cache_root.join("wasi"));
            assert_eq!(Path::new(&reactors.cache_dir), cache_root.join("reactors"));
            assert_eq!(Path::new(&sabi.toolchain_dir), sabi_dir);

            let (journal_over, wasi_over, reactors_over, _) = build_program(&[
                "bloomery",
                "--files.save",
                &save_arg,
                "--files.cache",
                &cache_arg,
                "--journal.root",
                "/override/journal",
                "--wasi.cache-dir",
                "",
                "--reactors.cache-dir",
                "/override/reactors",
            ]);
            assert_eq!(journal_over.root, "/override/journal");
            assert_eq!(wasi_over.cache_dir, "");
            assert_eq!(reactors_over.cache_dir, "/override/reactors");
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
use std::process::ExitCode;

#[cfg(not(target_arch = "wasm32"))]
fn main() -> ExitCode {
    native::main()
}

#[cfg(target_arch = "wasm32")]
fn main() {}
