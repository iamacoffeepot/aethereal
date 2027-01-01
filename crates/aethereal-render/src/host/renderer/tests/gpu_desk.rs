//! The desk a test that reads back what the renderer drew steps it on, with no window open: the renderer on the
//! machine's GPU, or, where a run may go on without one, on a device that draws nothing, where the test ends early.

use crate::Renderer;
use crate::harness::{RendererEnds, begin_on, gpu};
use aethereal_substrate::harness::{Harness, desk};
use aethereal_substrate::{Bootstrap, Bootstrapping, Unbuilt};
use aethereal_window::harness::open_none;
use aethereal_window::{Hosting, Windows};

desk!(
    pub struct GpuDesk(GpuKept);
);

/// The ends the roots' bootstraps kept, and whether the renderer draws.
#[derive(Default)]
pub struct GpuKept {
    draws: bool,
    hostings: Vec<Hosting>,
    ends: Vec<RendererEnds>,
}

impl GpuKept {
    /// Whether the renderer is on a GPU: a test that looks at pixels ends early where it is not.
    pub const fn draws(&self) -> bool {
        self.draws
    }
}

impl Bootstrap<GpuDesk> for Windows {
    const SECTION: &'static str = "windows";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, GpuDesk, Self>) -> Result<(), Unbuilt> {
        let hosting = open_none(cx)?;
        cx.host().hostings.push(hosting);

        Ok(())
    }
}

impl Bootstrap<GpuDesk> for Renderer {
    const SECTION: &'static str = "renderer";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, GpuDesk, Self>) -> Result<(), Unbuilt> {
        let opened = gpu::primary("the renderer's pixels").map(|(device, queue, _)| (device, queue));
        cx.host().draws = opened.is_some();
        let ends = begin_on(cx, opened.unwrap_or_else(gpu::noop), Vec::new())?;
        cx.host().ends.push(ends);

        Ok(())
    }
}

/// Maps what the renderer asked to read back, and settles what hears of it.
pub fn pump_mappings(harness: &mut Harness<GpuDesk>) {
    for ends in &harness.host().kept().ends {
        ends.map();
    }
    harness.settle();
}
