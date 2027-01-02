//! The renderer bootstrapped on a desk (ADR-0036): one bootstrap for every test that runs it, whatever its desk.

use crate::mapping::{Mapped, Mapping};
use crate::stats::FrameBudget;
use crate::surface::{Front, Fronting, Present, Surfaced, WindowFormat};
use crate::{Gpu, Renderer, RendererConfig};
use aethereal_actor::Requests;
use aethereal_substrate::{Bootstrapping, Feed, Host, Unbuilt};

/// The chassis's ends of a renderer bootstrapped by [`begin_on`], which the test keeps while its program runs.
pub struct RendererEnds {
    device: wgpu::Device,
    fronting: Fronting,
    presents: Requests<Present>,
    mappings: Requests<Mapping>,
    mapped: Feed<Mapped>,
    surfaced: Feed<Surfaced>,
}

/// Begins the renderer on the GPU of `device` and `queue`, drawing `windows` and the program's root list, as a chassis
/// does.
///
/// # Errors
///
/// [`Unbuilt::Refused`] when the renderer was refused as it began.
pub fn begin_on<H: Host>(
    cx: &mut Bootstrapping<'_, H, Renderer>,
    (device, queue): (wgpu::Device, wgpu::Queue),
    windows: Vec<WindowFormat>,
) -> Result<RendererEnds, Unbuilt> {
    let gpu = cx.hand(Gpu::new(device.clone(), queue));
    let (front, fronting) = Front::new(FrameBudget::UNTOLD);
    let front = cx.hand(front);
    let (presenting, presents) = cx.controller();
    let (mapping, mappings) = cx.controller();
    let (mapped, mapped_feed) = cx.source();
    let (surfaced, surfaced_feed) = cx.source();
    let roots = cx.root_list();
    cx.begin(&(), RendererConfig { gpu, front, presenting, windows, mapping, mapped, surfaced, roots })?;

    Ok(RendererEnds { device, fronting, presents, mappings, mapped: mapped_feed, surfaced: surfaced_feed })
}

impl RendererEnds {
    /// The device the renderer draws on.
    #[must_use]
    pub const fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The chassis's end of the front, which hands the slot each window's frames are put in.
    #[must_use]
    pub const fn fronting(&self) -> &Fronting {
        &self.fronting
    }

    /// What the renderer asks to have presented.
    #[must_use]
    pub const fn presents(&self) -> &Requests<Present> {
        &self.presents
    }

    /// What the renderer asks to have mapped, for a test that reads the requests rather than maps them.
    #[must_use]
    pub const fn mappings(&self) -> &Requests<Mapping> {
        &self.mappings
    }

    /// The feed the test says what became of a window's surface on.
    #[must_use]
    pub const fn surfaced(&self) -> &Feed<Surfaced> {
        &self.surfaced
    }

    /// Maps what the renderer asked to read back since the last take, waits for the GPU to finish it, and answers with
    /// how many it mapped: the renderer hears of each at its next step.
    ///
    /// # Panics
    ///
    /// Panics when the GPU is lost.
    pub fn map(&self) -> usize {
        let asked = self.mappings.take();
        let count = asked.len();
        for mapping in asked {
            let mapped = self.mapped.clone();
            mapping.start(move |done| {
                let _ = mapped.push(done);
            });
        }
        let polled = self.device.poll(wgpu::PollType::wait_indefinitely());
        polled.unwrap_or_else(|error| panic!("the GPU goes on: {error}"));

        count
    }
}
