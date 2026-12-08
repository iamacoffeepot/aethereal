//! What `capture_frame` takes and answers (ADR-0043).

use crate::readback::Region;
use aethereal_data::Plain;
use aethereal_tools::{ToolImage, ToolSpec};
use aethereal_window::WindowId;

/// Maximum time `capture_frame` waits under a running clock for the compositor to draw a frame before reporting
/// `Unshown` (bounded below any tighter ADR-0041 caller deadline). It bounds the wait alone: reading the frame back and
/// writing its image follow it, so a caller's deadline leaves room past it for those.
pub const CAPTURE_WAIT_NANOS: u64 = 2_000_000_000;

/// What the agent asks `capture_frame` for: the next frame drawn onto `window`, cut by `crop`, its longer side at most
/// `longest` pixels. The tool reads a field left out as its fallback, which the field's doc names.
#[derive(Debug, Clone, Copy, Plain)]
#[kind(name = "aether.render.capture")]
pub struct Capture {
    /// The window, by its number.
    #[flag(position)]
    pub window: WindowId,
    /// What of the frame is sent: none for `whole`.
    #[flag(short = 'c')]
    pub crop: Option<Crop>,
    /// The most pixels of the image's longer side: none for the frame's own size.
    #[flag(short = 'l')]
    pub longest: Option<u32>,
}

/// What of a frame is sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.crop")]
pub enum Crop {
    /// All of it.
    Whole,
    /// The part `width` by `height` whose top left is at `x`, `y`, in the frame's pixels from its top left.
    Region { x: u32, y: u32, width: u32, height: u32 },
}

impl Crop {
    /// The region of a frame `width` by `height` this cuts.
    #[must_use]
    pub const fn region(self, frame_width: u32, frame_height: u32) -> Region {
        match self {
            Self::Whole => Region::whole(frame_width, frame_height),
            Self::Region { x, y, width, height } => Region { x, y, width, height },
        }
    }
}

/// `capture_frame`.
impl ToolSpec for Capture {
    const NAME: &'static str = "capture_frame";
    const DOC: &'static str = "Captures the next frame drawn onto a window as a PNG image. The window is numbered \
        from 0, and a line with the image gives the frame's size, the crop, and the image's size. Under a held clock \
        it captures the last frame drawn, as no frame is drawn until the clock is advanced. `longest` bounds the \
        image's longer side: a larger image is shrunk to keep its shape, and a smaller one is never enlarged; left \
        out, the frame is sent at its own size. An image costs about width × height / 750 tokens, so a whole frame at \
        1024 is about a thousand. `crop` cuts a region of the frame, in its pixels from the top left, before \
        shrinking: crop to look closely at part of a frame. Left out, the whole frame is sent.";
    type Input = Self;
    type Output = ToolImage;
}
