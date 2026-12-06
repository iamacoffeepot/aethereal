//! `bloomery`: the Bloomery desktop omni-application. It opens one window with a hot-reloadable
//! `CorkBoard<(VoidBackdrop, Desk)>` hosting the soft pixel-dithered ground (`Back`), live guest screens a person's
//! requests take form as (`Board`), and the hotel desk (`Top`) (ADR-0054).
//!
//! It runs standalone: started with no hub flags, it opens and runs whole on its own, its link to a hub optional and
//! dialing nothing (ADR-0038). Given `--hub-token`, it links to a hub as every engine does, and ends with its link:
//! spawn it through the hub's `spawn_engine`, so it links as a trusted engine with a `Code` directory of its own for
//! `place_modules`, or start it by hand with the arguments the hub's `mint_token` answers. `--size 1280x720` sizes its
//! window, `--mode` shows it so as it opens, and `--title` names it; `--help` lists every flag it reads.
//!
//! Mobius runs embedded in its own process, needing no hub ([`mobius`](aethereal_chassis_bloomery::mobius)): over its
//! TCP capability, TLS, HTTP, and secrets, then the journal, the program driver, the reactors, and the outbound HTTPS
//! effects. Its journal and view snapshots are kept in Bloomery's per-user data directory (on Linux
//! `$XDG_DATA_HOME/bloomery`), which `--journal-root` and `--view-snapshot-dir` move; its secrets vault is kept only
//! where `--vault-path` names one, sealed by the key `--kek-file` names. The driver's and the reactors' flags of the
//! same names are prefixed with their sections, as `--driver-max-wasm-stack-bytes`.

#![allow(clippy::print_stdout, clippy::print_stderr)] // A binary prints how it ended.

#[cfg(not(target_arch = "wasm32"))]
mod native {
    use aethereal_actor::{Prepare, Render, Sleep, Tick};
    use aethereal_chassis_bloomery::mobius::{Mobius, MobiusSettings};
    use aethereal_chassis_bloomery::{Desk, VoidBackdrop};
    use aethereal_chassis_desktop::{Desktop, WindowSettings, WindowsSettings};
    use aethereal_chassis_headless::Exit;
    use aethereal_chassis_headless::guest::Runtime;
    use aethereal_chassis_headless::native::{Launched, NativeLayers};
    use aethereal_files::Files;
    use aethereal_library::{Library, LibraryTool};
    use aethereal_link::{Link, LinkSettings};
    use aethereal_pace::{PaceTool, Pacer};
    use aethereal_render::{CaptureTool, RecordTool, Renderer, StatsTool, TargetTool};
    use aethereal_substrate::{EngineSettings, Host};
    use aethereal_tcp::Tcp;
    use aethereal_tools::{LogsTool, Toolbox, Tools};
    use aethereal_ui::CorkBoard;
    use aethereal_window::{InputTool, Mode, ReadClipboard, WindowTool, Windows, WriteClipboard};
    use core::error::Error;
    use core::num::{NonZeroU32, NonZeroUsize};
    use std::process::ExitCode;
    use std::sync::Arc;
    use std::thread;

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

    /// Launches Bloomery: `CorkBoard<(VoidBackdrop, Desk)>` on the desktop chassis with guest WASM runtime, `Library`,
    /// clipboard and sleep guest jobs, Mobius embedded over TCP, an optional hub link, linked only when given a token,
    /// and the standard inspection and control tools.
    fn run() -> Result<Launched<Exit>, Box<dyn Error>> {
        let workers = NonZeroU32::try_from(
            thread::available_parallelism().map_or(NonZeroUsize::MIN, |cores| cores.min(MOST_WORKERS)),
        )?;
        let link = LinkSettings { optional: true, most_bytes: MOST_LINK_BYTES, ..LinkSettings::default() };
        let engine = EngineSettings {
            workers,
            parts: workers,
            read_limit: MOST_LINK_BYTES,
            mail_bytes: 1 << 24,
            blob_bytes: 1 << 28,
            ..Default::default()
        };
        let window = WindowSettings { title: String::from(TITLE), size: [1280, 720], mode: Mode::Windowed };

        Ok(Desktop::program()
            .with_cycle::<(Tick, Prepare, Render)>()
            .with_guests(Arc::new(Runtime::default()))
            .with_guest_jobs::<(Sleep, ReadClipboard, WriteClipboard)>()
            .with_engine(engine)
            .root_with::<Windows>(WindowsSettings(vec![window]))
            .root::<Renderer>()
            .root::<Pacer>()
            .root::<Files>()
            .root::<Library>()
            .root::<Tools>()
            .root::<Tcp>()
            .with_mobius(MobiusSettings::of_this_user())
            .root_with::<Link>(link)
            .root::<CorkBoard<(VoidBackdrop, Desk)>>()
            .root::<Toolbox<
                (
                    (LibraryTool, LogsTool, InputTool, WindowTool, PaceTool),
                    (CaptureTool, RecordTool, TargetTool, StatsTool),
                ),
                Tools,
            >>()
            .draws::<(CorkBoard<(VoidBackdrop, Desk)>,)>()
            .flags(|flags| {
                flags
                    .flag("size", 's', WindowsSettings::FIRST_SIZE)
                    .flag("mode", 'm', WindowsSettings::FIRST_MODE)
                    .flag("title", 't', WindowSettings::TITLE.in_element::<WindowsSettings>(0))
            })
            .launch("bloomery")?)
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
