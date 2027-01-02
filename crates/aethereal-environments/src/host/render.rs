//! Offscreen shared-GPU render rig (`Windows` + `Pacer` + `Renderer` + offscreen `wgpu::Texture` + synchronous GPU
//! readback mapping drain + live resize/capture) installed into GPU-enabled child `Engine`s (ADR-0077 Phase B & C).

use super::{ProviderError, RawCapturedFrame, SharedGpu};
use aethereal_actor::{ActorRef, Requests, Table};
use aethereal_data::{ActorId, ActorPath, Digest, Kind, PathSegment, Str, text};
use aethereal_pace::{Clockwork, Pace, Pacer, PacerConfig};
use aethereal_render::capture_image;
use aethereal_render::mapping::{Mapped, Mapping};
use aethereal_render::readback::Region;
use aethereal_render::shape::ColourFormat;
use aethereal_render::stats::FrameBudget;
use aethereal_render::surface::{Front, Fronting, Handing, Present, Surfaced, WindowFormat};
use aethereal_render::{Gpu, Renderer, RendererConfig};
use aethereal_substrate::{Engine, Feed};
use aethereal_window::{Event, Hosting, InitialWindow, Mode, Opening, Surface, WindowFeed, WindowId, Windows};
use core::time::Duration;
use std::boxed::Box;
use std::sync::mpsc;
use std::vec;
use std::vec::Vec;

/// Offscreen texture usage flags enabling child rendering, synchronous PNG readback, and zero-copy parent
/// `ViewportTexture` sampling on the shared `wgpu::Device` (ADR-0077 Phase C).
const OFFSCREEN_USAGE: wgpu::TextureUsages = wgpu::TextureUsages::RENDER_ATTACHMENT
    .union(wgpu::TextureUsages::COPY_SRC)
    .union(wgpu::TextureUsages::TEXTURE_BINDING);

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

    /// Returns the live offscreen `wgpu::Texture` when GPU rendering is active.
    pub(crate) fn texture(&self) -> Option<&wgpu::Texture> {
        match self {
            Self::Disabled => None,
            Self::Offscreen(rig) => Some(rig.texture()),
        }
    }
}

/// Host-owned ends for an offscreen shared-GPU child `Engine` (`Windows`, `Pacer`, `Renderer`, offscreen texture, and
/// GPU buffer mapping channels).
pub(crate) struct OffscreenRenderRig {
    device: wgpu::Device,
    queue: wgpu::Queue,
    width_pixels: u32,
    height_pixels: u32,
    scale: f64,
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
    window_feed: WindowFeed,
    _windows_hosting: Hosting,
    _clockwork: Clockwork,
}

impl OffscreenRenderRig {
    /// Installs `Windows`, `Pacer`, and `Renderer` (sharing `gpu`'s `Device` and `Queue`) into `engine` targeting a
    /// `width_pixels` by `height_pixels` offscreen `Bgra8UnormSrgb` texture with
    /// `RENDER_ATTACHMENT | COPY_SRC | TEXTURE_BINDING`.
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
        let gpu_resource = engine.hand(Gpu::new(device.clone(), queue.clone()));
        let (front, fronting) = Front::new(FrameBudget::UNTOLD);
        let handing = fronting.hand(window_id);
        let given_front = engine.hand(front);
        let (presenting, presents) = engine.controller();
        let (mapping, mapping_requests) = engine.controller();
        let (mapped, mapped_feed) = engine.source();
        let (surfaced, surfaced_feed) = engine.source();
        let windows = vec![WindowFormat { window: window_id, format: ColourFormat::Bgra8Srgb }];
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

        let frame = allocate_offscreen_texture(&device, width_pixels, height_pixels);

        Ok(Self {
            device,
            queue,
            width_pixels,
            height_pixels,
            scale: 1.0,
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
            window_feed,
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

    /// Live offscreen color texture (`RENDER_ATTACHMENT | COPY_SRC | TEXTURE_BINDING`).
    pub(crate) const fn texture(&self) -> &wgpu::Texture {
        &self.frame
    }

    /// Current offscreen framebuffer dimensions `(width_pixels, height_pixels)`.
    pub(crate) const fn dimensions(&self) -> (u32, u32) {
        (self.width_pixels, self.height_pixels)
    }

    /// Supplies the offscreen color texture to `Renderer` before starting a cycle.
    pub(crate) fn put_frame(&self) {
        self.handing.put(self.frame.clone());
    }

    /// Drains any `Present` requests emitted during a cycle.
    pub(crate) fn drain_presents(&self) {
        let _ = self.presents.take();
    }

    /// Pushes one virtual window event into the child `Windows` root.
    pub(crate) fn push_window_event(&self, event: Event) {
        let _ = self.window_feed.push(event);
    }

    /// Reallocates the offscreen texture at `width_pixels` by `height_pixels` and notifies the child virtual window.
    pub(crate) fn resize(&mut self, width_pixels: u32, height_pixels: u32) -> wgpu::Texture {
        let next = allocate_offscreen_texture(&self.device, width_pixels, height_pixels);
        self.width_pixels = width_pixels;
        self.height_pixels = height_pixels;
        self.frame = next.clone();
        self.push_window_event(Event::Resized(Surface {
            width: width_pixels,
            height: height_pixels,
            scale: self.scale,
        }));

        next
    }

    /// Updates the logical UI scale factor reported on the child virtual window.
    pub(crate) fn set_scale(&mut self, scale: f64) {
        self.scale = scale;
        self.push_window_event(Event::Resized(Surface { width: self.width_pixels, height: self.height_pixels, scale }));
    }

    /// Synchronously reads back the current offscreen `Bgra8UnormSrgb` texture as tightly-packed RGBA8 bytes, computes its
    /// BLAKE3 digest, and encodes a PNG image without advancing simulation frames.
    pub(crate) fn capture_png(&self, label: Str) -> Result<RawCapturedFrame, Str> {
        let width_pixels = self.width_pixels;
        let height_pixels = self.height_pixels;
        let tight_row_bytes = width_pixels.saturating_mul(4);
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_row_bytes = tight_row_bytes.div_ceil(align).saturating_mul(align);
        let buffer_bytes = u64::from(padded_row_bytes).saturating_mul(u64::from(height_pixels));

        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("aethereal-env-session-readback"),
            size: buffer_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("aethereal-env-session-readback-encoder"),
        });
        encoder.copy_texture_to_buffer(
            self.frame.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_row_bytes),
                    rows_per_image: Some(height_pixels),
                },
            },
            wgpu::Extent3d { width: width_pixels, height: height_pixels, depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);

        let slice = staging.slice(..);
        let (tx, rx) = mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        match rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(err)) => return Err(text!("GPU readback buffer mapping failed: {err:?}")),
            Err(_) => return Err(text!("GPU readback buffer mapping channel closed")),
        }

        let mapped = slice.get_mapped_range().map_err(|err| text!("GPU mapped range failed: {err:?}"))?;
        let tight = tight_row_bytes as usize;
        let padded = padded_row_bytes as usize;
        let mut rgba = Vec::with_capacity(tight.saturating_mul(height_pixels as usize));
        for row in mapped.chunks_exact(padded).take(height_pixels as usize) {
            for px in row[..tight].chunks_exact(4) {
                // Convert Bgra8UnormSrgb -> Rgba8.
                rgba.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
            }
        }
        drop(mapped);
        staging.unmap();

        let rgba_digest = Digest::of(&rgba);
        let region = Region { x: 0, y: 0, width: width_pixels, height: height_pixels };
        let rgb = capture_image::cut(&rgba, width_pixels, region);
        let png = capture_image::png(&rgb, width_pixels, height_pixels, Vec::new())
            .map_err(|err| text!("PNG encoding failed: {err}"))?;

        Ok(RawCapturedFrame { label, width_pixels, height_pixels, png, rgba_digest })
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

/// Allocates a 2D `Bgra8UnormSrgb` offscreen texture usable for child rendering, synchronous readback, and parent
/// `ViewportTexture` sampling.
fn allocate_offscreen_texture(device: &wgpu::Device, width_pixels: u32, height_pixels: u32) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("aethereal-env-offscreen"),
        size: wgpu::Extent3d { width: width_pixels, height: height_pixels, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: ColourFormat::Bgra8Srgb.wgpu(),
        usage: OFFSCREEN_USAGE,
        view_formats: &[],
    })
}
