//! What `read_target` takes and answers.

use crate::readback::Region;
use aethereal_data::Plain;
use aethereal_tools::ToolSpec;
use aethereal_window::WindowId;

/// What the agent asks `read_target` for: what `window`'s main frame drew into its target at `target`, its place in
/// the frame's targets, at the pixel `at` and those within `around` of it, in the window's surface pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.read_target")]
pub struct ReadTarget {
    /// The window, by its number.
    #[flag(position)]
    pub window: WindowId,
    /// The target's place in the frame's targets: 0 for depth on the renderer's own frame.
    #[flag(position)]
    pub target: u32,
    /// The pixel, in the window's surface pixels from the top left: `{"x":0,"y":0}`.
    #[flag(position)]
    pub at: Pixel,
    /// How many pixels around it are read too, 0 to 16: none for the pixel alone.
    #[flag(short = 'a')]
    pub around: Option<u32>,
}

/// A pixel, from the top left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct Pixel {
    pub x: u32,
    pub y: u32,
}

/// What a target held: the region read, in the target's pixels, and its values, row by row from the top.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.render.target_read")]
pub struct TargetRead {
    pub region: Region,
    pub values: Values,
}

/// A target's values, as its kind holds them: four floats a pixel, a whole number, or depth, from 0 at the near plane
/// to 1 at the far, where nothing was drawn.
#[derive(Debug, Clone, PartialEq, Plain)]
pub enum Values {
    Float(Vec<[f32; 4]>),
    Uint(Vec<u32>),
    Depth(Vec<f32>),
}

/// `read_target`.
impl ToolSpec for ReadTarget {
    const NAME: &'static str = "read_target";
    const DOC: &'static str = "Reads the pixels a window's main frame drew into one of its targets. It reads the \
        pixel `at`, in the window's surface pixels from the top left, and the pixels within `around` of it (0 to 16, \
        0 when left out), as the last frame drawn left it: no frame is waited for, so it reads under a held clock the \
        frame a capture just showed. `target` is the target's place in the frame's targets; a program on the \
        renderer's own frame keeps depth at 0. Depth is from 0 at the near plane to 1 at the far, 1 where nothing was \
        drawn; a program that draws ids into a whole-number target is read the same way. The region is answered in \
        the target's pixels, cut to it, row by row. Turning depth into a point in the world needs the program's \
        camera, and is the program's own tool's.";
    type Input = Self;
    type Output = TargetRead;
}
