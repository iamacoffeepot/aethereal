//! `OffscreenViewport`: pure state-machine helper bridging an offscreen `aethereal_render` frame (`Ends::Texture`)
//! into [`Image::whole`] for embedded 3D, SDF, or canvas viewports inside resizable UI panels (such as `SplitPane`).
//!
//! It tracks the desired physical pixel dimensions (derived from logical dimensions and UI scale), the currently
//! displayed `(FrameId, TextureId, width, height)`, and at most one in-flight replacement `CreateFrame` request:
//!
//! - **Resize coalescing:** rapid drag-resizes while a frame creation is in flight only update the desired size and
//!   never spam the GPU or orphan frames. Once the in-flight frame arrives, a single follow-up creation is emitted for
//!   the latest size.
//! - **Zero black flash on resize:** the previously displayed texture stays active in [`OffscreenViewport::image`]
//!   until the replacement frame finishes, returning `Release::Frame(old_frame)` only after the atomic swap.
//! - **Zero leaks across errors and teardown:** refused creations leave the displayed frame intact (tightening the
//!   maximum dimension cap if `FrameRefused::Size` reports a GPU limit), and [`OffscreenViewport::releases`] drains
//!   every live frame while causing any late-arriving in-flight frame to be returned immediately for release.

use crate::widgets::{Image, Texture};
use aethereal_data::Plain;
use aethereal_render::Release;
use aethereal_render::frame::{CreateFrame, Ends, Frame, FrameId, FrameRefused, Framed, PassSpec, Size, TargetSpec};
use aethereal_render::texture::{TextureFormat, TextureId};

/// Default maximum side length in physical pixels for an embedded offscreen viewport.
pub const DEFAULT_MAX_VIEWPORT_PIXELS: u32 = 4096;

/// Physical pixel dimensions of an offscreen viewport (each side at least 1 pixel).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.viewport_pixels")]
pub struct ViewportPixels {
    pub width: u32,
    pub height: u32,
}

impl ViewportPixels {
    /// Converts into an `aethereal_render` [`Size`].
    #[must_use]
    pub const fn to_render_size(self) -> Size {
        Size { width: self.width, height: self.height }
    }
}

/// Logical dimensions and DPI scale reported by a UI layout panel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LogicalViewportSize {
    pub width_pixels: f32,
    pub height_pixels: f32,
    pub scale: f32,
}

/// Currently displayed offscreen GPU frame and texture shown in the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveViewport {
    pub frame: FrameId,
    pub texture: TextureId,
    pub pixels: ViewportPixels,
}

/// Pending `CreateFrame` request currently awaiting a [`Framed`] reply from the renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingViewport {
    pub generation: u64,
    pub pixels: ViewportPixels,
}

/// Action an owning screen or actor should send to `Renderer` after a resize or frame reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewportAction {
    /// Request a new `Ends::Texture` offscreen frame of `size` and `format`, tagged with `generation`.
    Create { generation: u64, size: Size, format: TextureFormat },
    /// Release an obsolete, cancelled, or orphaned offscreen frame.
    Release(Release),
}

impl ViewportAction {
    /// Builds a [`CreateFrame`] spec when this action is [`ViewportAction::Create`].
    #[must_use]
    pub fn into_create_frame(self, targets: Vec<TargetSpec>, passes: Vec<PassSpec>) -> Option<CreateFrame> {
        match self {
            Self::Create { size, format, .. } => {
                Some(CreateFrame { ends: Ends::Texture { size, format }, targets, passes })
            }
            Self::Release(_) => None,
        }
    }
}

/// Outcome of delivering a [`Framed`] renderer reply into [`OffscreenViewport::on_framed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ViewportReply {
    /// Old or unneeded frame that the caller must release via `Renderer`.
    pub release: Option<Release>,
    /// Coalesced follow-up frame creation if the desired size changed while the previous creation was in flight.
    pub next_create: Option<ViewportAction>,
    /// Refusal reason when the renderer rejected the creation request.
    pub refused: Option<FrameRefused>,
}

/// State machine coordinating an embedded offscreen `Frame::Texture` lifecycle with UI layout resizes and
/// [`Image::whole`] presentation.
#[derive(Debug, Clone, PartialEq)]
pub struct OffscreenViewport {
    format: TextureFormat,
    max_dimension_pixels: u32,
    logical_width_pixels: f32,
    logical_height_pixels: f32,
    scale: f32,
    desired: Option<ViewportPixels>,
    displayed: Option<ActiveViewport>,
    pending: Option<PendingViewport>,
    next_generation: u64,
    last_refusal: Option<FrameRefused>,
    torn_down: bool,
}

impl Default for OffscreenViewport {
    fn default() -> Self {
        Self::new(TextureFormat::Rgba8)
    }
}

impl OffscreenViewport {
    /// Creates an empty offscreen viewport manager targeting `format` with the default maximum dimension cap.
    #[must_use]
    pub const fn new(format: TextureFormat) -> Self {
        Self {
            format,
            max_dimension_pixels: DEFAULT_MAX_VIEWPORT_PIXELS,
            logical_width_pixels: 0.0,
            logical_height_pixels: 0.0,
            scale: 1.0,
            desired: None,
            displayed: None,
            pending: None,
            next_generation: 1,
            last_refusal: None,
            torn_down: false,
        }
    }

    /// Sets the maximum physical width and height in pixels (clamped to at least 1).
    #[must_use]
    pub const fn with_max_dimension_pixels(mut self, max_dimension_pixels: u32) -> Self {
        self.max_dimension_pixels = if max_dimension_pixels == 0 {
            1
        } else {
            max_dimension_pixels
        };
        self
    }

    /// The texture format used for created offscreen frames.
    #[must_use]
    pub const fn format(&self) -> TextureFormat {
        self.format
    }

    /// The maximum physical pixel dimension currently enforced on either axis.
    #[must_use]
    pub const fn max_dimension_pixels(&self) -> u32 {
        self.max_dimension_pixels
    }

    /// The most recently requested logical viewport dimensions and UI scale.
    #[must_use]
    pub const fn logical_size(&self) -> LogicalViewportSize {
        LogicalViewportSize {
            width_pixels: self.logical_width_pixels,
            height_pixels: self.logical_height_pixels,
            scale: self.scale,
        }
    }

    /// The desired physical pixel size once clamped, if any non-zero size has been requested.
    #[must_use]
    pub const fn desired_pixels(&self) -> Option<ViewportPixels> {
        self.desired
    }

    /// The currently displayed active frame and texture, if the first frame has finished creating.
    #[must_use]
    pub const fn active(&self) -> Option<ActiveViewport> {
        self.displayed
    }

    /// The currently in-flight frame creation request, if any.
    #[must_use]
    pub const fn pending(&self) -> Option<PendingViewport> {
        self.pending
    }

    /// The most recent refusal returned by the renderer, cleared on the next successful frame creation.
    #[must_use]
    pub const fn last_refusal(&self) -> Option<FrameRefused> {
        self.last_refusal
    }

    /// Whether [`Self::releases`] has been called to tear down this viewport.
    #[must_use]
    pub const fn is_torn_down(&self) -> bool {
        self.torn_down
    }

    /// The currently displayed offscreen [`Frame`] handle for joining placements and compute dispatches.
    #[must_use]
    pub const fn frame(&self) -> Option<Frame> {
        match self.displayed {
            Some(active) => Some(Frame::Texture(active.frame)),
            None => None,
        }
    }

    /// Builds an [`Image::whole`] referencing the currently displayed offscreen texture for direct use in `view!`.
    #[must_use]
    pub const fn image(&self) -> Option<Image> {
        match self.displayed {
            Some(active) => Some(Image::whole(Texture {
                id: active.texture,
                width: active.pixels.width,
                height: active.pixels.height,
            })),
            None => None,
        }
    }

    /// Builds a [`CreateFrame`] specification targeting `Ends::Texture` at `size` in this viewport's texture format.
    #[must_use]
    pub fn create_frame(&self, size: Size, targets: Vec<TargetSpec>, passes: Vec<PassSpec>) -> CreateFrame {
        CreateFrame { ends: Ends::Texture { size, format: self.format }, targets, passes }
    }

    /// Requests a viewport resize in physical pixels.
    ///
    /// Zero dimensions (such as a collapsed panel) are ignored without disturbing the currently displayed texture.
    /// Rapid resize calls while a creation is already in flight coalesce into `desired` and return `None` until the
    /// in-flight frame completes.
    pub fn request_resize(&mut self, width_pixels: u32, height_pixels: u32) -> Option<ViewportAction> {
        if self.torn_down || width_pixels == 0 || height_pixels == 0 {
            return None;
        }
        let clamped = self.clamp_pixels(width_pixels, height_pixels);
        self.desired = Some(clamped);
        let scale = self.scale.max(0.001);
        #[allow(clippy::cast_precision_loss, reason = "viewport dimensions fit well within f32 exact mantissa")]
        {
            self.logical_width_pixels = clamped.width as f32 / scale;
            self.logical_height_pixels = clamped.height as f32 / scale;
        }
        self.maybe_start_create()
    }

    /// Requests a viewport resize from logical panel dimensions and DPI scale factor.
    pub fn request_logical_resize(
        &mut self,
        logical_width_pixels: f32,
        logical_height_pixels: f32,
        scale: f32,
    ) -> Option<ViewportAction> {
        if self.torn_down
            || !logical_width_pixels.is_finite()
            || !logical_height_pixels.is_finite()
            || !scale.is_finite()
            || logical_width_pixels <= 0.0
            || logical_height_pixels <= 0.0
            || scale <= 0.0
        {
            return None;
        }
        self.logical_width_pixels = logical_width_pixels;
        self.logical_height_pixels = logical_height_pixels;
        self.scale = scale;
        let physical_width = rounded_positive_pixels(logical_width_pixels * scale);
        let physical_height = rounded_positive_pixels(logical_height_pixels * scale);
        let clamped = self.clamp_pixels(physical_width, physical_height);
        self.desired = Some(clamped);
        self.maybe_start_create()
    }

    /// Records that the in-flight offscreen frame finished creating.
    ///
    /// Atomically swaps the displayed texture to `(frame_id, texture_id)` and returns `Some(Release::Frame(old))`
    /// only after the replacement is active (zero black flash). If this viewport was torn down while the creation was
    /// in flight, or if the user resized back to the already-displayed size before this obsolete frame arrived, the
    /// unneeded `frame_id` is returned immediately for release so no GPU frame can ever leak.
    pub fn on_frame_ready(&mut self, frame_id: FrameId, texture_id: TextureId) -> Option<Release> {
        let Some(pending) = self.pending.take() else {
            return Some(Release::Frame(frame_id));
        };
        if self.torn_down {
            return Some(Release::Frame(frame_id));
        }
        self.last_refusal = None;

        // If the desired size already reverted to the displayed frame's exact dimensions while this replacement was
        // in flight, keep the displayed frame intact and drop the stale replacement immediately.
        if let Some(current) = self.displayed {
            let reverted = self.desired == Some(current.pixels) && pending.pixels != current.pixels;
            if reverted {
                return Some(Release::Frame(frame_id));
            }
        }

        let previous =
            self.displayed.replace(ActiveViewport { frame: frame_id, texture: texture_id, pixels: pending.pixels });
        previous.map(|old| Release::Frame(old.frame))
    }

    /// Returns a follow-up [`ViewportAction::Create`] if the desired size changed while the previous creation was in
    /// flight and no creation is currently pending.
    pub fn next_pending_resize(&mut self) -> Option<ViewportAction> {
        self.maybe_start_create()
    }

    /// Records that the in-flight frame creation was refused by `Renderer`.
    ///
    /// Preserves the currently displayed texture so an allocation failure never flashes black. When `why` is
    /// [`FrameRefused::Size`] with a positive GPU limit `most`, tightens the viewport's dimension cap and returns a
    /// clamped retry action if the clamped size differs from the currently displayed texture.
    pub fn on_frame_refused(&mut self, why: FrameRefused) -> Option<ViewportAction> {
        let _ = self.pending.take();
        self.last_refusal = Some(why);
        if self.torn_down {
            return None;
        }
        if let FrameRefused::Size { most, .. } = why {
            if most > 0 {
                self.max_dimension_pixels = self.max_dimension_pixels.min(most);
                if let Some(desired) = self.desired {
                    let clamped = self.clamp_pixels(desired.width, desired.height);
                    self.desired = Some(clamped);
                    return self.maybe_start_create();
                }
            }
        }
        None
    }

    /// Processes a renderer [`Framed`] reply in one call, handling atomic texture swap, old-frame release, coalesced
    /// follow-up resize dispatch, and refusal recovery.
    pub fn on_framed(&mut self, framed: Framed) -> ViewportReply {
        match framed {
            Framed::Texture { frame, texture } => {
                let release = self.on_frame_ready(frame, texture);
                let next_create = self.next_pending_resize();
                ViewportReply { release, next_create, refused: None }
            }
            Framed::Made(frame) => {
                let _ = self.pending.take();
                ViewportReply { release: Some(Release::Frame(frame)), next_create: None, refused: None }
            }
            Framed::Refused(why) => {
                let next_create = self.on_frame_refused(why);
                ViewportReply { release: None, next_create, refused: Some(why) }
            }
        }
    }

    /// Tears down the viewport and returns every currently held GPU [`Release`] order.
    ///
    /// Any in-flight frame that completes later via [`Self::on_frame_ready`] or [`Self::on_framed`] is returned
    /// immediately as a [`Release::Frame`] so zero frames are leaked across asynchronous shutdown.
    pub fn releases(&mut self) -> Vec<Release> {
        self.torn_down = true;
        self.desired = None;
        self.pending = None;
        let mut orders = Vec::new();
        if let Some(active) = self.displayed.take() {
            orders.push(Release::Frame(active.frame));
        }
        orders
    }

    fn clamp_pixels(&self, width_pixels: u32, height_pixels: u32) -> ViewportPixels {
        ViewportPixels {
            width: width_pixels.clamp(1, self.max_dimension_pixels),
            height: height_pixels.clamp(1, self.max_dimension_pixels),
        }
    }

    fn maybe_start_create(&mut self) -> Option<ViewportAction> {
        if self.torn_down || self.pending.is_some() {
            return None;
        }
        let desired = self.desired?;
        if self.displayed.is_some_and(|active| active.pixels == desired) {
            return None;
        }
        let generation = self.next_generation;
        self.next_generation = self.next_generation.saturating_add(1);
        self.pending = Some(PendingViewport { generation, pixels: desired });
        Some(ViewportAction::Create { generation, size: desired.to_render_size(), format: self.format })
    }
}

/// Converts a positive finite floating-point pixel count to a non-zero `u32`.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "input is clamped to 1.0..=u32::MAX before conversion"
)]
fn rounded_positive_pixels(pixels: f32) -> u32 {
    pixels.round().clamp(1.0, 16_777_216.0) as u32
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{OffscreenViewport, ViewportAction, ViewportPixels};
    use aethereal_render::Release;
    use aethereal_render::frame::{Frame, FrameId, FrameRefused, Framed, Size};
    use aethereal_render::texture::{TextureFormat, TextureId};

    #[test]
    fn initial_mount_and_atomic_swap_prevent_black_flash_and_release_old_frame_only_after_ready() {
        // Catches releasing the displayed frame before its replacement arrives (causing a black flash) or leaking the
        // old FrameId after swapping in the new texture.
        let mut viewport = OffscreenViewport::new(TextureFormat::Rgba8);
        assert_eq!(viewport.image(), None);
        assert_eq!(viewport.frame(), None);

        let create_first = viewport.request_resize(640, 480);
        assert_eq!(
            create_first,
            Some(ViewportAction::Create {
                generation: 1,
                size: Size { width: 640, height: 480 },
                format: TextureFormat::Rgba8,
            })
        );
        assert_eq!(viewport.image(), None);

        let frame_1 = FrameId::for_test(10);
        let tex_1 = TextureId::for_test(100);
        assert_eq!(viewport.on_frame_ready(frame_1, tex_1), None);
        assert_eq!(viewport.frame(), Some(Frame::Texture(frame_1)));
        let image_1 = viewport.image().expect("displayed image after first frame");
        assert_eq!(image_1.texture.id, tex_1);
        assert_eq!((image_1.texture.width, image_1.texture.height), (640, 480));

        let create_second = viewport.request_resize(800, 600);
        assert_eq!(
            create_second,
            Some(ViewportAction::Create {
                generation: 2,
                size: Size { width: 800, height: 600 },
                format: TextureFormat::Rgba8,
            })
        );
        // Old texture must stay displayed while replacement is in flight.
        assert_eq!(viewport.image().map(|img| img.texture.id), Some(tex_1));

        let frame_2 = FrameId::for_test(20);
        let tex_2 = TextureId::for_test(200);
        let release = viewport.on_frame_ready(frame_2, tex_2);
        assert_eq!(release, Some(Release::Frame(frame_1)));
        assert_eq!(viewport.frame(), Some(Frame::Texture(frame_2)));
        let image_2 = viewport.image().expect("swapped image");
        assert_eq!(image_2.texture.id, tex_2);
        assert_eq!((image_2.texture.width, image_2.texture.height), (800, 600));
        assert_eq!(viewport.next_pending_resize(), None);
    }

    #[test]
    fn rapid_drag_resizes_coalesce_to_latest_dimensions_and_never_orphan_frames() {
        // Catches emitting overlapping CreateFrame requests during drag-resizes or dropping the final resize target.
        let mut viewport = OffscreenViewport::new(TextureFormat::Rgba8);

        let first = viewport.request_resize(300, 200);
        assert!(matches!(first, Some(ViewportAction::Create { generation: 1, .. })));

        // Rapid drag sequence while generation 1 is still pending.
        assert_eq!(viewport.request_resize(320, 200), None);
        assert_eq!(viewport.request_resize(450, 260), None);
        assert_eq!(viewport.request_resize(900, 520), None);
        assert_eq!(viewport.desired_pixels(), Some(ViewportPixels { width: 900, height: 520 }));

        let frame_1 = FrameId::for_test(1);
        let tex_1 = TextureId::for_test(11);
        let reply_1 = viewport.on_framed(Framed::Texture { frame: frame_1, texture: tex_1 });
        assert_eq!(reply_1.release, None);
        assert_eq!(
            reply_1.next_create,
            Some(ViewportAction::Create {
                generation: 2,
                size: Size { width: 900, height: 520 },
                format: TextureFormat::Rgba8,
            })
        );
        assert_eq!(viewport.image().map(|img| (img.texture.width, img.texture.height)), Some((300, 200)));

        let frame_2 = FrameId::for_test(2);
        let tex_2 = TextureId::for_test(22);
        let reply_2 = viewport.on_framed(Framed::Texture { frame: frame_2, texture: tex_2 });
        assert_eq!(reply_2.release, Some(Release::Frame(frame_1)));
        assert_eq!(reply_2.next_create, None);
        assert_eq!(viewport.image().map(|img| (img.texture.width, img.texture.height)), Some((900, 520)));
    }

    #[test]
    fn reverting_to_displayed_size_mid_flight_discards_stale_frame_without_extra_allocation() {
        // Catches swapping to a stale intermediate size and issuing a redundant third CreateFrame when the user
        // dragged back to the already-displayed size before the intermediate frame completed.
        let mut viewport = OffscreenViewport::new(TextureFormat::Rgba8);
        let _ = viewport.request_resize(500, 400);
        let frame_1 = FrameId::for_test(1);
        let tex_1 = TextureId::for_test(10);
        let _ = viewport.on_frame_ready(frame_1, tex_1);

        assert!(viewport.request_resize(700, 400).is_some());
        assert_eq!(viewport.request_resize(500, 400), None);

        let frame_stale = FrameId::for_test(2);
        let tex_stale = TextureId::for_test(20);
        let reply = viewport.on_framed(Framed::Texture { frame: frame_stale, texture: tex_stale });
        assert_eq!(reply.release, Some(Release::Frame(frame_stale)));
        assert_eq!(reply.next_create, None);
        assert_eq!(viewport.frame(), Some(Frame::Texture(frame_1)));
    }

    #[test]
    fn refused_size_tightens_dimension_cap_and_recovers_without_losing_displayed_frame() {
        // Catches losing the displayed frame or getting stuck in a pending state after FrameRefused::Size.
        let mut viewport = OffscreenViewport::new(TextureFormat::Rgba8);
        let _ = viewport.request_resize(400, 300);
        let frame_1 = FrameId::for_test(1);
        let tex_1 = TextureId::for_test(10);
        let _ = viewport.on_frame_ready(frame_1, tex_1);

        let _ = viewport.request_resize(4096, 2048);
        let reply = viewport.on_framed(Framed::Refused(FrameRefused::Size { width: 4096, height: 2048, most: 2048 }));
        assert_eq!(reply.refused, Some(FrameRefused::Size { width: 4096, height: 2048, most: 2048 }));
        assert_eq!(viewport.max_dimension_pixels(), 2048);
        assert_eq!(
            reply.next_create,
            Some(ViewportAction::Create {
                generation: 3,
                size: Size { width: 2048, height: 2048 },
                format: TextureFormat::Rgba8,
            })
        );
        assert_eq!(viewport.image().map(|img| img.texture.id), Some(tex_1));
    }

    #[test]
    fn teardown_releases_active_frame_and_immediately_releases_late_inflight_frames() {
        // Catches leaking an active or in-flight GPU FrameId when a panel closes before Renderer replies.
        let mut viewport = OffscreenViewport::new(TextureFormat::Rgba8);
        let _ = viewport.request_logical_resize(320.0, 240.0, 2.0);
        assert_eq!(viewport.desired_pixels(), Some(ViewportPixels { width: 640, height: 480 }));

        let frame_1 = FrameId::for_test(1);
        let tex_1 = TextureId::for_test(10);
        let _ = viewport.on_frame_ready(frame_1, tex_1);

        // Start a second frame, then tear down before it finishes.
        assert!(viewport.request_resize(800, 600).is_some());
        let releases = viewport.releases();
        assert_eq!(releases, vec![Release::Frame(frame_1)]);
        assert!(viewport.is_torn_down());
        assert_eq!(viewport.image(), None);
        assert_eq!(viewport.request_resize(900, 600), None);

        // Late-arriving in-flight frame must be returned for immediate release, never stored.
        let frame_late = FrameId::for_test(2);
        let tex_late = TextureId::for_test(20);
        let late_reply = viewport.on_framed(Framed::Texture { frame: frame_late, texture: tex_late });
        assert_eq!(late_reply.release, Some(Release::Frame(frame_late)));
        assert_eq!(late_reply.next_create, None);
        assert_eq!(viewport.image(), None);
    }

    #[test]
    fn zero_or_invalid_dimensions_are_ignored_safely() {
        // Catches collapsed panes (0 width/height) or NaN logical dimensions triggering invalid 0px CreateFrame asks.
        let mut viewport = OffscreenViewport::new(TextureFormat::Rgba8);
        assert_eq!(viewport.request_resize(0, 480), None);
        assert_eq!(viewport.request_resize(640, 0), None);
        assert_eq!(viewport.request_logical_resize(f32::NAN, 200.0, 1.0), None);
        assert_eq!(viewport.request_logical_resize(200.0, 100.0, 0.0), None);
        assert_eq!(viewport.pending(), None);
    }
}
