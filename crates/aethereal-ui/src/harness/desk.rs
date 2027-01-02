//! A desk a test steps a program on, with the roots every screen depends on: a window, and the renderer on a device
//! that draws nothing, drawing it (ADR-0036). A test adds its own roots after them.

use aethereal_data::Plain;
use aethereal_render::Renderer;
use aethereal_render::harness::{RendererEnds, begin_on, gpu};
use aethereal_render::shape::ColourFormat;
use aethereal_render::surface::WindowFormat;
use aethereal_substrate::harness::desk;
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};
use aethereal_window::harness::open_one;
use aethereal_window::{Hosting, InitialWindows, Surface, WindowFeed, Windows};

/// The window a desk opens unless told otherwise.
pub const SURFACE: Surface = Surface { width: 1280, height: 720, scale: 1.0 };

desk!(
    /// A desk that keeps what the roots' bootstraps kept on it, while the test steps it.
    pub struct Desk(Kept);
);

/// What the roots' bootstraps kept on the desk, so the chassis's ends of the window and the renderer stay open while the
/// program runs: the window's feed, and the rest, none of which is read.
#[derive(Default)]
pub struct Kept {
    windows: Vec<WindowFeed>,
    hostings: Vec<Hosting>,
    ends: Vec<RendererEnds>,
}

impl Kept {
    /// The window the desk opened, by the feed its events are pushed onto.
    ///
    /// # Panics
    ///
    /// Panics when the program lists no window root.
    #[must_use]
    pub fn feed(&self) -> &WindowFeed {
        self.windows.first().expect("the program lists the window root")
    }
}

/// The size of the window a desk opens, in pixels: [`SURFACE`]'s unless a test sets its own.
#[derive(Plain, Debug, Clone)]
#[kind(name = "aether.ui.harness.opened")]
#[settings]
pub struct Opened {
    pub width: u32,
    pub height: u32,
}

impl Default for Opened {
    fn default() -> Self {
        Self { width: SURFACE.width, height: SURFACE.height }
    }
}

/// Opens one window as big as its settings say, begins the root with it, and provides it with the actor the root made
/// of it.
impl Bootstrap<Desk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = Opened;
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap(
        Opened { width, height }: Opened,
        (): (),
        cx: &mut Bootstrapping<'_, Desk, Self>,
    ) -> Result<(InitialWindows,), Unbuilt> {
        let (windows, window, hosting) = open_one(cx, Surface { width, height, ..SURFACE })?;
        cx.host().windows.push(window);
        cx.host().hostings.push(hosting);

        Ok((windows,))
    }
}

/// The renderer on a device that draws nothing, drawing the window the window root opened.
impl Bootstrap<Desk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, Desk, Self>,
    ) -> Result<(), Unbuilt> {
        let drawn = vec![WindowFormat { window: windows.first().id(), format: ColourFormat::Bgra8 }];
        let ends = begin_on(cx, gpu::noop(), drawn)?;
        cx.host().ends.push(ends);

        Ok(())
    }
}
