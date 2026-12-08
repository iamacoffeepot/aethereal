//! What the chassis tells the renderer through its sources (ADR-0019, ADR-0027): kinds of every build, as the
//! renderer's state holds a source of each.

use crate::shape::ColourFormat;
use aethereal_data::Plain;
use aethereal_window::WindowId;

/// What became of a buffer the renderer asked its host to map, brought from its source to itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.mapped")]
pub enum Mapped {
    /// The buffer of the read `read` is mapped, and its bytes can be read.
    Ready { read: u64 },
    /// The GPU did not map it: its device was lost, or it was dropped.
    Failed { read: u64 },
}

/// What the chassis tells the render root of a window it opened or closed while the program runs, through the render
/// root's source, between steps (ADR-0027).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.surfaced")]
pub enum Surfaced {
    /// The window's surface is made, in this format, and its slot added to the front.
    Opened { window: WindowId, format: ColourFormat },
    /// The window's surface is dropped, and its slot taken out of the front: the render root drops its main frame.
    Closed { window: WindowId },
    /// The window is shown again, at a size, and will be handed frames to draw.
    Shown { window: WindowId },
    /// The window is hidden, minimised, covered whole, or of no size: it is handed no frame, and frame reads of it are
    /// refused `Unshown` until it is shown again.
    Hidden { window: WindowId },
}
