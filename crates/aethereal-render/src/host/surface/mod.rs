//! The surface of each window the render root draws to, which its chassis keeps, and the one front it hands the render
//! root each window's frame through (ADR-0019, ADR-0021, ADR-0024).
//!
//! A frame of a surface is bound to its host: it is presented by value, and natively it is acquired by waiting for the
//! display to free an image. So the chassis keeps each window's surface and each frame it acquires, and the render root
//! holds a front from boot, a slot for each window the chassis puts the window's frame's texture into, and a controller
//! it asks for each window's frame to be presented through. Each cycle the chassis acquires each shown window's frame
//! in turn on its own thread, [`WindowSurface::acquire`], runs the cycle, whose `Render` takes the textures, draws into
//! each, and pushes [`Present`] for each, and then presents each, [`WindowSurface::present`]. No turn waits on the
//! display, and nothing is made each frame.
//!
//! A window opened or closed while the program runs is the chassis's to make or drop, between steps: it adds the
//! window's slot to the front through its end of it, [`Fronting`], or takes it out, and tells the render root through a
//! source of its own, [`Surfaced`], so the render root knows a window, and its format, before any actor can name it
//! (ADR-0027).

mod front;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub use front::{Front, Fronting, Handing, Present};

use crate::Gpu;
use crate::shape::ColourFormat;
pub use crate::state::Surfaced;
use aethereal_data::Plain;
use aethereal_window::WindowId;
use std::mem;

/// A window the render root draws to, and the format of its surface: what its config names of each window, as its
/// chassis makes it from the window's [`WindowSurface`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct WindowFormat {
    pub window: WindowId,
    pub format: ColourFormat,
}

/// A window's surface, as its chassis keeps it: configured in the format of its own, at the size its window was last
/// heard to be drawn at, `heard`, as the next frame is acquired. It keeps the frame it acquired, and hands the render
/// root its texture through the window's slot in the front.
pub struct WindowSurface {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    drawn: WindowFormat,
    config: wgpu::SurfaceConfiguration,
    heard: (u32, u32),
    configured: Configured,
    front: Handing,
    kept: Kept,
}

/// A frame still kept is let go before the surface it was acquired from, whose fields drop after this: wgpu panics
/// at a surface destroyed with a frame of it out, as when a panic unwinds out of the cycle between the frame's acquire
/// and its present, and that second panic, in a destructor, aborts the program over the first.
impl Drop for WindowSurface {
    fn drop(&mut self) {
        drop(self.release());
    }
}

/// Whether the surface's frames fit it as it is configured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Configured {
    /// They do.
    Fits,
    /// The last frame acquired no longer matched the surface, or an unpresented swapchain image was dropped, so the
    /// surface is configured again before the next acquire.
    Stale,
}

/// Outcome of `wgpu::Surface::get_current_texture` reduced to the surface state transition it implies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AcquireResult {
    /// A texture was handed and the swapchain stays valid.
    Handed,
    /// A texture was handed, but the swapchain must be reconfigured before the next acquire.
    HandedSuboptimal,
    /// No texture was handed; the swapchain was reconfigured immediately.
    ReconfigureNow,
    /// No texture was handed (for example `Timeout`); mark the swapchain stale so the next acquire reconfigures it.
    MarkStale,
    /// No texture was handed (`Occluded` or `Validation`); leave configuration as-is.
    Skipped,
}

impl Configured {
    /// Marks the swapchain stale whenever an acquired swapchain image is dropped without being presented, so Vulkan
    /// never accumulates unreleased swapchain images.
    const fn after_discard(self, dropped_frame: bool) -> Self {
        if dropped_frame {
            Self::Stale
        } else {
            self
        }
    }

    /// Updates swapchain freshness after an acquire attempt and reports whether a texture was handed to the renderer.
    const fn after_acquire(self, result: AcquireResult) -> (Self, bool) {
        match result {
            AcquireResult::Handed => (Self::Fits, true),
            AcquireResult::HandedSuboptimal => (Self::Stale, true),
            AcquireResult::ReconfigureNow => (Self::Fits, false),
            AcquireResult::MarkStale => (Self::Stale, false),
            AcquireResult::Skipped => (self, false),
        }
    }
}

/// The frame the chassis keeps for the cycle it is acquired for, or after it, until it presents it.
enum Kept {
    /// A frame whose texture was handed to the render root, kept to present.
    Frame(wgpu::SurfaceTexture),
    /// A frame the render root drew and asked to be presented, held until the chassis presents it, as when the
    /// compositor has not yet asked for the window's next frame.
    Drawn(wgpu::SurfaceTexture),
    /// None: none was acquired, or the one kept was presented or dropped.
    Nothing,
}

impl WindowSurface {
    /// `surface`, the surface of `window`, drawn to by `gpu`, configured here to `config` in the format it names, with
    /// the window's slot added to the front the render root is handed each window's frame through, by the chassis's
    /// end of it, `front`. The chassis
    /// configures it again whenever its window is resized, and nothing else configures it, so the size wgpu gives its
    /// textures is the size they are.
    ///
    /// # Errors
    ///
    /// When `config` names a format no pass draws into, which it answers with.
    pub fn new(
        surface: wgpu::Surface<'static>,
        gpu: &Gpu,
        window: WindowId,
        config: wgpu::SurfaceConfiguration,
        front: &Fronting,
    ) -> Result<Self, wgpu::TextureFormat> {
        let format = ColourFormat::of(config.format).ok_or(config.format)?;
        surface.configure(gpu.device(), &config);
        let heard = (config.width, config.height);

        Ok(Self {
            surface,
            device: gpu.device().clone(),
            queue: gpu.queue().clone(),
            drawn: WindowFormat { window, format },
            config,
            heard,
            configured: Configured::Fits,
            front: front.hand(window),
            kept: Kept::Nothing,
        })
    }

    /// The window it is the surface of, and its format, as the render root's config names it.
    #[must_use]
    pub const fn drawn(&self) -> WindowFormat {
        self.drawn
    }

    /// Notes that the window is drawn at `width` by `height` of its pixels, for the next frame to be acquired at: what
    /// is heard more than once before then is configured once, at the last size heard. Any frame already kept for the
    /// prior size is dropped when the size differs from the configured surface, so a stale buffer is never presented
    /// after the windowing system resized the window. A side of no pixels acquires no frame until the window is drawn
    /// at a size again, and a side is at most the longest of a texture the device makes.
    pub fn resized(&mut self, width: u32, height: u32) {
        let longest = self.device.limits().max_texture_dimension_2d;
        self.heard = (width.min(longest), height.min(longest));
        if self.is_resized() {
            self.discard();
        }
    }

    /// Whether the size last noted differs from the surface as currently configured.
    #[must_use]
    pub const fn is_resized(&self) -> bool {
        self.heard.0 != self.config.width || self.heard.1 != self.config.height
    }

    /// Acquires the frame for the next cycle, before it runs, and puts its texture in the render root's front: on the
    /// chassis's thread, where natively it waits until the display frees an image, which is what paces the cycles. A
    /// frame kept and not presented, held drawn or not, is dropped first. The surface is configured first to the size last heard when it
    /// is not configured to it, or when the last frame no longer matched it.
    ///
    /// Nothing is handed for a window of no size, or when the surface gives no frame: when it timed out, the window
    /// is hidden, or the surface is outdated or lost, which configures it again for the next. A frame that no longer
    /// matches the surface is handed, and the surface configured again before the next. Answers whether a texture was
    /// handed to the render root.
    pub fn acquire(&mut self) -> bool {
        self.discard();
        let (width, height) = self.heard;
        let empty = width == 0 || height == 0;
        if empty {
            return false;
        }
        let resized = self.is_resized();
        let stale = self.configured == Configured::Stale;
        if resized || stale {
            self.configure();
        }

        let result = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => {
                self.hand(frame);
                AcquireResult::Handed
            }
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                self.hand(frame);
                AcquireResult::HandedSuboptimal
            }
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.configure();
                AcquireResult::ReconfigureNow
            }
            wgpu::CurrentSurfaceTexture::Timeout => AcquireResult::MarkStale,
            wgpu::CurrentSurfaceTexture::Occluded | wgpu::CurrentSurfaceTexture::Validation => AcquireResult::Skipped,
        };
        let (configured, handed) = self.configured.after_acquire(result);
        self.configured = configured;

        handed
    }

    /// After the cycle, presents the frame kept when the render root asked, among `asked`, what it asked of the
    /// cycle's frames, for this window's to be presented, calling `before` just before it does, as winit asks of a
    /// chassis that would hear when the compositor wants the next frame: a frame it did not draw, or drew in a turn that
    /// failed before it asked, is dropped, and a texture it did not take is taken back from its front. What it asked
    /// for another window's frame is that window's. Answers whether a frame was presented.
    pub fn present(&mut self, asked: &[Present], before: impl FnOnce()) -> bool {
        let Kept::Drawn(frame) = self.drawn_of(asked) else {
            return false;
        };
        before();
        self.queue.present(frame);

        true
    }

    /// After the cycle, holds the frame kept when the render root asked, among `asked`, for this window's to be
    /// presented, as [`present`](Self::present) would present it, for the chassis to present later with
    /// [`present_held`](Self::present_held): a frame drawn ahead of the compositor's ask for it. A frame not asked for
    /// is dropped, as there. Answers whether a frame is held.
    pub fn hold(&mut self, asked: &[Present]) -> bool {
        self.kept = self.drawn_of(asked);

        matches!(self.kept, Kept::Drawn(_))
    }

    /// Presents the frame held, calling `before` just before it does, as [`present`](Self::present) does. Answers
    /// whether one was held, and so presented.
    pub fn present_held(&mut self, before: impl FnOnce()) -> bool {
        let kept = self.release();
        let Kept::Drawn(frame) = kept else {
            self.configured = self.configured.after_discard(!matches!(kept, Kept::Nothing));
            return false;
        };
        before();
        self.queue.present(frame);

        true
    }

    /// The frame kept, no longer kept, as drawn to present when the render root asked for it among `asked`, and
    /// nothing otherwise: a frame it did not draw, or drew in a turn that failed before it asked, is dropped and marks
    /// the surface stale so Vulkan never exhausts its swapchain with unpresented images.
    fn drawn_of(&mut self, asked: &[Present]) -> Kept {
        let asked = Present::asked_for(asked, self.drawn.window);
        let kept = self.release();
        match kept {
            Kept::Frame(frame) if asked => Kept::Drawn(frame),
            Kept::Frame(_) | Kept::Drawn(_) => {
                self.configured = self.configured.after_discard(true);
                Kept::Nothing
            }
            Kept::Nothing => Kept::Nothing,
        }
    }

    /// Drops any kept unpresented frame and marks the surface stale so the next acquire reconfigures cleanly.
    fn discard(&mut self) {
        let dropped_frame = !matches!(self.release(), Kept::Nothing);
        self.configured = self.configured.after_discard(dropped_frame);
    }

    /// Configures the surface to the size last heard.
    fn configure(&mut self) {
        (self.config.width, self.config.height) = self.heard;
        self.surface.configure(&self.device, &self.config);
        self.configured = Configured::Fits;
    }

    /// Keeps `frame`, and puts its texture in the render root's front.
    fn hand(&mut self, frame: wgpu::SurfaceTexture) {
        self.front.put(frame.texture.clone());
        self.kept = Kept::Frame(frame);
    }

    /// The frame kept, no longer kept, its texture taken back from the front if the render root did not take it.
    fn release(&mut self) -> Kept {
        self.front.clear();

        mem::replace(&mut self.kept, Kept::Nothing)
    }
}
