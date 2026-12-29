//! Where a stage's picture is drawn, and the frame that is made there.

use aethereal_data::Plain;
#[cfg(feature = "host")]
use aethereal_render::frame::Ends;
use aethereal_render::frame::{Frame, FrameId, Size};
use aethereal_render::texture::{TextureFormat, TextureId};
use aethereal_window::WindowId;

/// Where a stage draws its picture. It is the same for as long as the stage stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ichor.render.stage_target")]
pub enum StageTarget {
    /// The window's main frame, whose size it follows.
    Window(WindowId),
    /// A texture of its own, of this size and format, which whoever is handed its id places in a picture of theirs
    /// ([`OutputTexture`]). No window is touched. The renderer draws it from the stage's own list alone, so dressing of another
    /// root's shows on a window only. A size the GPU does not make leaves the stage dark.
    Texture { size: Size, format: TextureFormat },
}

/// Asks [`Stage`](crate::Stage) for the texture its picture is drawn into. Answered with [`Output`] once the stage's
/// frames are made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ichor.render.output_texture")]
pub struct OutputTexture;

/// What [`OutputTexture`] is answered with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ichor.render.output")]
pub enum Output {
    /// The texture, drawn anew at every `Render`. Its id stands for as long as the stage does.
    Texture(TextureId),
    /// The stage draws on this window, and into no texture.
    Window(WindowId),
    /// The renderer refused the stage its frames.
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

    #[cfg(feature = "host")]
    pub const fn output(self) -> Output {
        match self {
            Self::Window(window) => Output::Window(window),
            Self::Texture { texture, .. } => Output::Texture(texture),
        }
    }
}

#[cfg(feature = "host")]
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
