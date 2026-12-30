//! Where a stage's picture is drawn, and the frame that is made there.

use aethereal_data::Plain;
use aethereal_render::frame::{Ends, Frame, FrameId, Size};
use aethereal_render::texture::{TextureFormat, TextureId};
use aethereal_window::WindowId;

/// Where a stage draws its picture: on the same window, or in a texture of the same format, for as long as it stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.stage_target")]
pub enum StageTarget {
    /// The window's main frame, whose size it follows.
    Window(WindowId),
    /// A texture of its own, of this size until a [`Resize`] and of this format, which whoever is handed its id places in a picture of theirs
    /// ([`OutputTexture`]). No window is touched. The renderer draws it from the stage's own list alone, so dressing of another
    /// root's shows on a window only. A size the GPU does not make leaves the stage dark.
    Texture { size: Size, format: TextureFormat },
}

/// Asks [`Stage`](crate::Stage) for the texture its picture is drawn into. Answered with [`Output`] once the stage's
/// frames are made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.output_texture")]
pub struct OutputTexture;

/// Asks [`Stage`](crate::Stage) to draw its picture into a texture of `size`. Answered with [`Output`]: the new texture,
/// once all that stands is drawn there. The last is drawn until then, and after it stays as it was last drawn wherever
/// it is placed, so whoever shows it changes to the new with no frame of nothing between.
///
/// While one size is made ready the last asked for alone waits after it, and whoever asked for one between is answered
/// with the texture of the last. A size of no pixels, or one the renderer refuses, is answered with
/// [`Output::Renderer`], and the picture stays as it was. A stage on a window follows its window's size, and answers
/// with the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.resize")]
pub struct Resize {
    pub size: Size,
}

/// What [`OutputTexture`] and [`Resize`] are answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "ichor.render.output")]
pub enum Output {
    /// The texture, drawn anew at every `Render`. Its id stands until a [`Resize`] is answered with another.
    Texture(TextureId),
    /// The stage draws on this window, and into no texture.
    Window(WindowId),
    /// The renderer refused the stage its frames, or a [`Resize`] its size.
    Renderer,
}

impl Output {
    /// The texture, where there is one.
    #[must_use]
    pub const fn texture(self) -> Option<TextureId> {
        match self {
            Self::Texture(texture) => Some(texture),
            Self::Window(_) | Self::Renderer => None,
        }
    }
}

/// The stage's main frame, once it is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Screen {
    Window(WindowId),
    Texture { frame: FrameId, texture: TextureId },
}

impl Screen {
    /// The frame that placements join.
    pub const fn frame(self) -> Frame {
        match self {
            Self::Window(window) => Frame::Main(window),
            Self::Texture { frame, .. } => Frame::Texture(frame),
        }
    }

    /// The frame that is the stage's own to pause and to release: a window's is drawn whenever the window is.
    pub const fn offscreen(self) -> Option<FrameId> {
        match self {
            Self::Window(_) => None,
            Self::Texture { frame, .. } => Some(frame),
        }
    }

    pub const fn output(self) -> Output {
        match self {
            Self::Window(window) => Output::Window(window),
            Self::Texture { texture, .. } => Output::Texture(texture),
        }
    }
}

impl StageTarget {
    /// What the main frame ends on.
    #[must_use]
    pub const fn ends(self) -> Ends {
        match self {
            Self::Window(window) => Ends::Window(window),
            Self::Texture { size, format } => Ends::Texture { size, format },
        }
    }
}
