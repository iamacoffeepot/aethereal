//! `bloomery`: the Bloomery desktop omni-application. It opens one window with a hot-reloadable
//! `CorkBoard<(VoidBackdrop, Desk)>` hosting the soft pixel-dithered ground (`Back`), live guest screens a person's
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
//! appends one `Booted` to the journal once the corkboard has pinned its defaults and the tools have settled, so a
//! reactor answers each launch. Its journal and view snapshots are kept in Bloomery's per-user data directory (on Linux
//! `$XDG_DATA_HOME/bloomery`), which `--journal.root` and `--reactors.view-snapshot-dir` move; its secrets vault is
//! kept only where `--secrets.vault-path` names one, sealed by the key `--secrets.kek-file` names.
//! `--sabi.toolchain-dir` names Sabi's toolchain directory, seeding its programs and base layer into the journal
//! (`--sabi.programs-dir` and `--sabi.sysroot-bundle` name either apart, raw or gzipped as Sabi releases them), and
//! `--sabi.libraries-bundle` lays the prebuilt libraries `cargo xtask pack-sabi-base` packs over the sysroot. Each
//! root's flags are named within its section, as `--driver.max-wasm-stack-bytes` and `--reactors.max-wasm-stack-bytes`
//! (ADR-0028).

#![recursion_limit = "256"]
#![allow(clippy::print_stdout, clippy::print_stderr)] // A binary prints how it ended.

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use aethereal_acp::Acp;
    use aethereal_actor::{Beginning, Fault, Prepare, Render, Sleep, Tick, Turn, actor, path};
    use aethereal_bloomery_acp::{AcpSessions, AcpStack};
    use aethereal_bloomery_build::BuildDriver;
    use aethereal_bloomery_effects::https::HttpsEffects;
    use aethereal_bloomery_effects::library::LibraryEffects;
    use aethereal_bloomery_effects::tools::ToolsEffects;
    use aethereal_bloomery_journal::Journal;
    use aethereal_bloomery_program::Driver;
    use aethereal_bloomery_reactor::Reactors;
    use aethereal_bloomery_stage::{StageFrameUpdate, SubscribeFrameBridge};
    use aethereal_chassis_bloomery::runtime::bundle::cli::{self, CliAction};
    use aethereal_chassis_bloomery::runtime::{
        Boot, BuildSandboxTool, BuildTools, BundleTools, MOST_BLOB_BYTES, QueueBridge, RuntimeSettings, SabiSeed,
        SourceTools,
    };
    use aethereal_chassis_bloomery::{Desk, Pong, Sandbox, Scratchpad, StageBus, VoidBackdrop};
    use aethereal_chassis_desktop::{Desktop, WindowSettings, WindowsSettings};
    use aethereal_chassis_headless::Exit;
    use aethereal_chassis_headless::native::{Invocation, Invoked, Launched, NativeLayers};
    use aethereal_data::Plain;
    use aethereal_files::Files;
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
    use aethereal_ui::{BoardPinFilter, CorkBoard, SetActiveBoardPin, SetBoardViewport, UiSandbox};
    use aethereal_wasi::Wasi;
    use aethereal_window::{InputTool, Mode, PickFile, ReadClipboard, WindowTool, Windows, WriteClipboard};
    use core::error::Error;
    use core::num::{NonZeroU32, NonZeroUsize};
    use std::env;
    use std::iter;
    use std::process::ExitCode;
    use std::sync::Arc;
    use std::thread;

    /// The native application's allocator, in place of the system's (the browser chassis keeps its own).
    #[global_allocator]
    static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

    /// The most workers the program runs on.
    const MOST_WORKERS: NonZeroUsize = NonZeroUsize::new(4).expect("4 is not zero");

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

    type StudioBoard = CorkBoard<(VoidBackdrop, Pong, Sandbox, Scratchpad, Desk)>;

    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
    #[kind(name = "bloomery.stage_frame_bridge_config")]
    struct StageFrameBridgeConfig;

    /// Bridges [`StageBus`] viewport and active-stage selection to `CorkBoard`'s `Area::inherit` framing.
    #[derive(Debug, Plain)]
    #[kind(name = "bloomery.stage_frame_bridge")]
    struct StageFrameBridge;

    #[actor(depends(StageBus, StudioBoard))]
    impl StageFrameBridge {
        fn begin(_: StageFrameBridgeConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            turn.to(path::<StageBus>(())).send(&SubscribeFrameBridge)?;
            Ok(Self)
        }

        #[tell]
        #[allow(clippy::unused_self, reason = "actor handler takes &mut self")]
        fn update(&mut self, msg: StageFrameUpdate, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            match msg {
                StageFrameUpdate::SetRect(rect) => {
                    let mapped =
                        rect.map(|r| Rect2 { min: Vec2::new(r.x, r.y), max: Vec2::new(r.x + r.width, r.y + r.height) });
                    turn.to(path::<StudioBoard>(())).send(&SetBoardViewport { rect: mapped })?;
                }
                StageFrameUpdate::SetActivePin(pin) => {
                    let filter = pin.map_or(BoardPinFilter::None, BoardPinFilter::Only);
                    turn.to(path::<StudioBoard>(())).send(&SetActiveBoardPin { filter })?;
                }
            }
            Ok(())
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

    /// Parsed desktop launch arguments after offline `.bloom` CLI dispatch.
    struct LaunchArgs {
        program_name: String,
        open_bloom: Option<String>,
        remaining_args: Vec<String>,
    }

    /// Dispatches offline `.bloom` CLI subcommands (`pack`, `inspect`, `unpack`) or returns desktop launch arguments.
    fn parse_cli_args() -> Result<Option<LaunchArgs>, Box<dyn Error>> {
        let mut argv = env::args();
        let program_name = argv.next().unwrap_or_else(|| String::from("bloomery"));
        let raw_args: Vec<String> = argv.collect();
        match cli::dispatch(&raw_args)? {
            CliAction::Handled(output) => {
                println!("{output}");
                Ok(None)
            }
            CliAction::Launch { open_bloom, remaining_args } => {
                Ok(Some(LaunchArgs { program_name, open_bloom, remaining_args }))
            }
        }
    }

    /// Launches Bloomery: `CorkBoard<(VoidBackdrop, Desk)>` on the desktop chassis with guest WASM runtime, `Library`,
    /// clipboard and sleep guest jobs, its embedded runtime over TCP, an optional hub link, linked only when given a token,
    /// the standard inspection and control tools, and `Boot` last, which journals `Booted` once all of them stand.
    fn run() -> Result<Launched<Exit>, Box<dyn Error>> {
        let Some(LaunchArgs { program_name, open_bloom, remaining_args }) = parse_cli_args()? else {
            return Ok(Launched::Printed);
        };
        let workers = NonZeroU32::try_from(
            thread::available_parallelism().map_or(NonZeroUsize::MIN, |cores| cores.min(MOST_WORKERS)),
        )?;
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
        if let Some(bloom_path) = open_bloom {
            runtime.boot.open_bloom = bloom_path;
        }

        let program = Desktop::program()
            .with_cycle::<(Tick, Prepare, Render)>()
            .with_guests(Arc::new(runtime.guest_runtime()))
            .with_guest_jobs::<(Sleep, ReadClipboard, WriteClipboard, PickFile)>()
            .with_engine(engine)
            .root_with::<Windows>(WindowsSettings(vec![window]))
            .root::<Renderer>()
            .root::<Pacer>()
            .root::<Files>()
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
            .root_with::<AcpStack>(runtime.acp_stack)
            .root_with::<Link>(link)
            .root::<StageBus>()
            .root::<CorkBoard<(VoidBackdrop, Pong, Sandbox, Scratchpad, Desk)>>()
            .root::<UiSandbox>()
            .root::<StageFrameBridge>()
            .root::<Toolbox<
                (
                    (LibraryTool, LogsTool, InputTool, WindowTool, PaceTool),
                    (CaptureTool, RecordTool, TargetTool, StatsTool, BuildSandboxTool),
                    (
                        BuildTools,
                        SourceTools,
                        QueueBridge,
                        BundleTools<(VoidBackdrop, Pong, Sandbox, Scratchpad, Desk)>,
                        EngineStatsTool,
                    ),
                    (RecentStallsTool,),
                ),
                Tools,
            >>()
            .root_with::<Boot<(VoidBackdrop, Pong, Sandbox, Scratchpad, Desk)>>(runtime.boot)
            .draws::<(CorkBoard<(VoidBackdrop, Pong, Sandbox, Scratchpad, Desk)>,)>()
            .flags(|flags| {
                flags
                    .flag("size", 's', WindowsSettings::FIRST_SIZE)
                    .flag("mode", 'm', WindowsSettings::FIRST_MODE)
                    .flag("title", 't', WindowSettings::TITLE.in_element::<WindowsSettings>(0))
            })
            .read("bloomery", Invocation::new(iter::once(program_name).chain(remaining_args), env::vars_os()))?;
        let launched = match program {
            Invoked::Run(ready) => Launched::Ran(ready.run()?),
            Invoked::Help(text) | Invoked::Describe(text) => {
                println!("{text}");
                Launched::Printed
            }
        };

        Ok(launched)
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
