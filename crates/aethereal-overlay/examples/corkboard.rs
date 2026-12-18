//! A desktop engine hosting [`CorkBoard`] beneath the dev [`Overlay`], linked to a hub with guest WASM execution,
//! `Library` (`publish` / `upgrades`), clipboard and sleep guest jobs, and chat relay (ADR-0054, ADR-0056, ADR-0057,
//! ADR-0059).
//!
//! Spawn this binary through the hub's `spawn_engine` so it links as a `Trusted` engine with its own `Code` directory
//! for `place_modules`, then grant a Claude session access with `grant_session` in the overlay console (backtick) or
//! `grant_engine` on the hub. The session can then `check_in` a `wasm32-unknown-unknown` `aethereal-ui::view!` guest,
//! call `place_modules`, `publish`, and `pin_screen <name> <kind>` to display and hot-reload live screens in the
//! window.

#![allow(clippy::print_stdout, clippy::print_stderr)] // An example prints how it ended.

use aethereal_actor::{Prepare, Render, Sleep, Tick};
use aethereal_chassis_desktop::{Desktop, WindowSettings, WindowsSettings};
use aethereal_chassis_headless::Exit;
use aethereal_chassis_headless::guest::Runtime;
use aethereal_chassis_headless::native::{Launched, NativeLayers};
use aethereal_files::Files;
use aethereal_library::{Library, LibraryTool};
use aethereal_link::{Link, LinkSettings};
use aethereal_overlay::{ChatRelay, Overlay, TicketBar, TicketsRelay};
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
const TITLE: &str = "Aethereal CorkBoard (press backtick for console)";

/// The most bytes of a frame on the link: room for an image of a large frame.
const MOST_LINK_BYTES: u32 = 16 << 20;

fn main() -> ExitCode {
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

/// Launches the desktop `CorkBoard` with the dev overlay on top, guest WASM runtime and `Library`, clipboard and sleep
/// guest jobs, hub link + chat relay, and the standard inspection/control tools.
fn run() -> Result<Launched<Exit>, Box<dyn Error>> {
    let workers = NonZeroU32::try_from(
        thread::available_parallelism().map_or(NonZeroUsize::MIN, |cores| cores.min(MOST_WORKERS)),
    )?;
    let link = LinkSettings { most_bytes: MOST_LINK_BYTES, ..LinkSettings::default() };
    let engine = EngineSettings {
        workers,
        parts: workers,
        read_limit: MOST_LINK_BYTES,
        mail_bytes: 1 << 24,
        blob_bytes: 1 << 28,
        ..Default::default()
    };
    let window =
        WindowSettings { title: String::from(TITLE), size: [1280, 720], mode: Mode::Windowed, decorations: true };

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
        .root_with::<Link>(link)
        .root::<ChatRelay>()
        .root::<TicketsRelay>()
        .root::<CorkBoard<(Overlay, TicketBar)>>()
        .root::<Toolbox<
            (
                (LibraryTool, LogsTool, InputTool, WindowTool, PaceTool),
                (CaptureTool, RecordTool, TargetTool, StatsTool),
            ),
            Tools,
        >>()
        .draws::<(CorkBoard<(Overlay, TicketBar)>,)>()
        .flags(|flags| {
            flags.flag("size", 's', WindowsSettings::FIRST_SIZE).flag("mode", 'm', WindowsSettings::FIRST_MODE).flag(
                "title",
                't',
                WindowSettings::TITLE.in_element::<WindowsSettings>(0),
            )
        })
        .launch("corkboard")?)
}
