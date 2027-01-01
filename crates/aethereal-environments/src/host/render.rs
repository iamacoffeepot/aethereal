//! Offscreen shared-GPU render rig (`Windows` + `Pacer` + `Renderer` + offscreen `wgpu::Texture` + synchronous GPU
//! readback mapping drain) installed into GPU-enabled child `Engine`s (ADR-0077 Phase B).

use super::{ProviderError, SharedGpu};
use aethereal_actor::{ActorRef, Requests, Table};
use aethereal_data::{ActorId, ActorPath, Kind, PathSegment, Str, text};
use aethereal_pace::{Clockwork, Pace, Pacer, PacerConfig};
use aethereal_render::mapping::{Mapped, Mapping};
use aethereal_render::shape::ColourFormat;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::{Front, Fronting, Handing, Present, Surfaced, WindowFormat};
use aethereal_render::{Gpu, Renderer, RendererConfig};
use aethereal_substrate::{Engine, Feed};
use aethereal_window::{Hosting, InitialWindow, Mode, Opening, Surface, WindowFeed, WindowId, Windows};
use core::time::Duration;
use std::boxed::Box;
use std::vec;
use std::vec::Vec;

/// Explicit offscreen render rig attachment on a child `Engine` runner (Rule 7: no `Option<OffscreenRenderRig>`).
pub(crate) enum ActiveRenderRig {
    /// CPU-only child `Engine` with no `Renderer`, `Windows`, or `Pacer`.
    Disabled,
    /// Shared-GPU offscreen render rig active on this child `Engine`.
    Offscreen(Box<OffscreenRenderRig>),
}

impl ActiveRenderRig {
    /// Hands the offscreen target texture to `Renderer` for the next cycle, if active.
    pub(crate) fn put_frame(&self) {
        if let Self::Offscreen(rig) = self {
            rig.put_frame();
        }
    }

    /// Drains any pending `Present` requests emitted by `Renderer`, if active.
    pub(crate) fn drain_presents(&self) {
        if let Self::Offscreen(rig) = self {
            rig.drain_presents();
        }
    }

    /// Starts and polls any pending GPU readback buffer mappings, returning how many mappings were drained.
    pub(crate) fn pump_mappings(&self) -> usize {
        match self {
            Self::Disabled => 0,
            Self::Offscreen(rig) => rig.pump_mappings(),
        }
    }
}

/// Host-owned ends for an offscreen shared-GPU child `Engine` (`Windows`, `Pacer`, `Renderer`, offscreen texture, and
/// GPU buffer mapping channels).
pub(crate) struct OffscreenRenderRig {
    device: wgpu::Device,
    window_id: WindowId,
    renderer: ActorRef<Renderer>,
    initial_window: InitialWindow,
    frame: wgpu::Texture,
    handing: Handing,
    _fronting: Fronting,
    presents: Requests<Present>,
    mapping_requests: Requests<Mapping>,
    mapped_feed: Feed<Mapped>,
    _surfaced_feed: Feed<Surfaced>,
    _window_feed: WindowFeed,
    _windows_hosting: Hosting,
    _clockwork: Clockwork,
}

impl OffscreenRenderRig {
    /// Installs `Windows`, `Pacer`, and `Renderer` (sharing `gpu`'s `Device` and `Queue`) into `engine` targeting a
    /// `width_pixels` by `height_pixels` offscreen `Bgra8UnormSrgb` texture with `RENDER_ATTACHMENT | COPY_SRC`.
    pub(crate) fn install(
        engine: &mut Engine,
        gpu: &SharedGpu,
        width_pixels: u32,
        height_pixels: u32,
        drawn_roots: Vec<ActorId>,
    ) -> Result<Self, ProviderError> {
        let win_source = engine.source();
        let win_control = engine.controller();
        let mut opening = Opening::new(win_source, win_control);
        let surface = Surface { width: width_pixels, height: height_pixels, scale: 1.0 };
        let window_feed = opening.open(Str::from_static("env-offscreen"), surface, Mode::Windowed, true);
        let window_id = window_feed.window();
        let (windows_config, windows_hosting) = opening.config();
        engine
            .add_root::<Windows>(&(), windows_config)
            .map_err(|refused| ProviderError::Failed(text!("could not start child Windows root: {refused:?}")))?;
        let Some(initial_window) = InitialWindow::from_table(engine.table(), window_id) else {
            return Err(ProviderError::Failed(text!("child Windows root did not seat primary window actor")));
        };

        let pacer_source = engine.source();
        let pacer_control = engine.controller();
        let (pacer_config, clockwork) =
            PacerConfig::paired(pacer_source, pacer_control, Pace::Real, Duration::from_millis(16));
        engine
            .add_root::<Pacer>(&(), pacer_config)
            .map_err(|refused| ProviderError::Failed(text!("could not start child Pacer root: {refused:?}")))?;

        let device = gpu.device().clone();
        let queue = gpu.queue().clone();
        let gpu_resource = engine.hand(Gpu::new(device.clone(), queue));
        let (front, fronting) = Front::new(FrameBudget::UNTOLD);
        let handing = fronting.hand(window_id);
        let given_front = engine.hand(front);
        let (presenting, presents) = engine.controller();
        let (mapping, mapping_requests) = engine.controller();
        let (mapped, mapped_feed) = engine.source();
        let (surfaced, surfaced_feed) = engine.source();
        let windows = vec![WindowFormat { window: window_id, format: ColourFormat::Bgra8 }];
        let config = RendererConfig {
            gpu: gpu_resource,
            front: given_front,
            presenting,
            windows,
            mapping,
            mapped,
            surfaced,
            roots: drawn_roots,
        };
        engine
            .add_root::<Renderer>(&(), config)
            .map_err(|refused| ProviderError::Failed(text!("could not start child Renderer root: {refused:?}")))?;
        let renderer_path = ActorPath::from_root(&PathSegment::new(Renderer::NAME, &()));
        let Some(renderer_seated) = Table::resolve(engine.table(), &renderer_path) else {
            return Err(ProviderError::Failed(text!("child Renderer root was not seated in table")));
        };
        let renderer = ActorRef::<Renderer>::found(renderer_seated);

        let frame = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("aethereal-env-offscreen"),
            size: wgpu::Extent3d { width: width_pixels, height: height_pixels, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: ColourFormat::Bgra8.wgpu(),
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        Ok(Self {
            device,
            window_id,
            renderer,
            initial_window,
            frame,
            handing,
            _fronting: fronting,
            presents,
            mapping_requests,
            mapped_feed,
            _surfaced_feed: surfaced_feed,
            _window_feed: window_feed,
            _windows_hosting: windows_hosting,
            _clockwork: clockwork,
        })
    }

    /// Primary virtual window id opened for this offscreen environment.
    pub(crate) const fn window_id(&self) -> WindowId {
        self.window_id
    }

    /// Reference to the child `Engine`'s `Renderer` root.
    pub(crate) const fn renderer(&self) -> ActorRef<Renderer> {
        self.renderer
    }

    /// Primary virtual [`InitialWindow`] handed to custom providers (such as UI boards) installed after `Windows`.
    pub(crate) const fn initial_window(&self) -> InitialWindow {
        self.initial_window
    }

    /// Supplies the offscreen color texture to `Renderer` before starting a cycle.
    pub(crate) fn put_frame(&self) {
        self.handing.put(self.frame.clone());
    }

    /// Drains any `Present` requests emitted during a cycle.
    pub(crate) fn drain_presents(&self) {
        let _ = self.presents.take();
    }

    /// Starts all queued GPU readback buffer mappings and waits for the shared device to finish mapping them.
    pub(crate) fn pump_mappings(&self) -> usize {
        let requests = self.mapping_requests.take();
        let count = requests.len();
        if count == 0 {
            return 0;
        }
        for mapping in requests {
            let feed = self.mapped_feed.clone();
            mapping.start(move |done| {
                let _ = feed.push(done);
            });
        }
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());

        count
    }
}
