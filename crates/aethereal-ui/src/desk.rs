//! A desk a test steps a program on, with the roots every screen depends on: a window, and the renderer on a device
//! that draws nothing, drawing it (ADR-0036). A test adds its own roots after them.

use aethereal_data::text;
use aethereal_render::shape::ColourFormat;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::{Front, WindowFormat};
use aethereal_render::{Gpu, Renderer, RendererConfig};
use aethereal_substrate::harness::desk;
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};
use aethereal_window::{InitialWindows, Mode, Opening, Surface, WindowFeed, Windows};
use core::any::Any;

/// The window a desk opens.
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
    ends: Vec<Box<dyn Any>>,
}

/// Opens one window as big as [`SURFACE`], begins the root with it, and provides it with the actor the root made of it.
impl Bootstrap<Desk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = (InitialWindows,);

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Desk, Self>) -> Result<(InitialWindows,), Unbuilt> {
        let mut opening = Opening::new(cx.source(), cx.controller());
        let window = opening.open(text!("screen"), SURFACE, Mode::Windowed, true);
        let (config, hosting) = opening.config();
        cx.begin(&(), config)?;

        let windows = InitialWindows::found(cx, window.window(), &[])?;
        cx.host().windows.push(window);
        cx.host().ends.push(Box::new(hosting));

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
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let gpu = cx.hand(Gpu::new(device, queue));
        let (front, fronting) = Front::new(FrameBudget::UNTOLD);
        let front = cx.hand(front);
        let (presenting, presents) = cx.controller();
        let (mapping, mapping_requests) = cx.controller();
        let (mapped, mapped_feed) = cx.source();
        let (surfaced, surfaced_feed) = cx.source();
        let drawn = vec![WindowFormat { window: windows.first().id(), format: ColourFormat::Bgra8 }];
        let renderer =
            RendererConfig { gpu, front, presenting, windows: drawn, mapping, mapped, surfaced, roots: Vec::new() };
        cx.begin(&(), renderer)?;

        let ends: [Box<dyn Any>; 5] = [
            Box::new(fronting),
            Box::new(presents),
            Box::new(mapping_requests),
            Box::new(mapped_feed),
            Box::new(surfaced_feed),
        ];
        cx.host().ends.extend(ends);

        Ok(())
    }
}
