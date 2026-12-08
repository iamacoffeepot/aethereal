//! The renderer's state (ADR-0021, ADR-0006): one layout in every build of the crate, so `Renderer`'s kind, which its
//! name and its state's layout make, is the same to a guest that lists it in its `depends` as to the host that runs
//! it. What it holds of the GPU is behind `Handle`s, whose layout is their ticket whatever they hold, so without `host`
//! it holds the same tickets of resources it never opens, and links no `wgpu`.
//!
//! The data here is read and written only by the host's renderer, which also says what each part means.

#[cfg(test)]
mod tests;
mod told;

pub use told::{Mapped, Surfaced};

use crate::dispatch::DispatchRan;
use crate::mark::Marked;
use crate::readback::{Pixels, StorageContents, TargetPixels};
use crate::stats::{FrameStats, GpuTimes};
use crate::text::{GlyphAtlasMade, TextMade};
use crate::timing::Timed;
use aethereal_actor::{Controller, Handle, Held, ProtocolRef, Source, Subscribers};
use aethereal_data::{ActorId, Bound};
use aethereal_window::WindowId;

#[cfg(not(feature = "host"))]
use crate::guest::{Front, Gpu, Kept, Mapping, Present};
#[cfg(feature = "host")]
use crate::host::{Gpu, mapping::Mapping, renderer::Kept, surface::Front, surface::Present};

/// The renderer's state: the GPU, what it made of it, and the front it draws each window's frame into, each its
/// resource; the controllers and sources it speaks with its chassis through; what it owes its askers; and who it tells
/// of each frame and of the GPU's time.
#[derive(Bound)]
pub struct State {
    pub(crate) gpu: Handle<Gpu>,
    pub(crate) kept: Handle<Kept>,
    pub(crate) front: Handle<Front>,
    pub(crate) presenting: Handle<Controller<Present>>,
    pub(crate) mapping: Handle<Controller<Mapping>>,
    /// Held so the chassis's word of what it mapped is brought here; nothing opens it.
    pub(crate) mapped: Handle<Source<Mapped>>,
    /// Held so the chassis's word of each window it opened or closed while the program runs is brought here; nothing
    /// opens it.
    pub(crate) surfaced: Handle<Source<Surfaced>>,
    pub(crate) owed: Owed,
    /// Who is sent each frame's statistics, and what is counted for them meanwhile (ADR-0053).
    pub(crate) watch: Watch,
    /// Who is sent the GPU's time over each frame's passes (ADR-0053).
    pub(crate) timed: Subscribers<(GpuTimes,)>,
}

/// The reads, timings, texts, marks, and dispatches the renderer owes: those of the next frame, each read under the
/// window it reads, those copied and waiting on their buffer's map, each under the read the buffer is kept by: pixels,
/// storage's bytes, and timings; each new text whose glyphs are still to come, under its id; each mark whose field is
/// being made; and the maker to tell of each dispatch that runs once and has not, under its id.
#[derive(Bound)]
pub struct Owed {
    pub(crate) texts: Vec<(u64, Held<TextMade>)>,
    /// Each mark whose field is being made, by the number its ask was given, with the actor that asked for it.
    pub(crate) marks: Vec<(u64, ActorId, Held<Marked>)>,
    /// Each standalone glyph atlas whose glyphs are being generated off-turn, by serial and maker.
    pub(crate) atlases: Vec<(u64, ActorId, Held<GlyphAtlasMade>)>,
    pub(crate) frames: Vec<(WindowId, OwedFrame)>,
    pub(crate) timings: Vec<Held<Timed>>,
    pub(crate) reading: Vec<(u64, Held<Pixels>)>,
    pub(crate) targets: Vec<(u64, Held<TargetPixels>)>,
    pub(crate) storing: Vec<(u64, Held<StorageContents>)>,
    pub(crate) timing: Vec<(u64, Held<Timed>)>,
    pub(crate) dispatches: Vec<(u64, ProtocolRef<(DispatchRan,)>)>,
}

/// A frame readback held by the renderer until a window draws or is refused.
#[derive(Bound)]
pub struct OwedFrame {
    pub(crate) held: Held<Pixels>,
    pub(crate) wait: FrameWait,
}

/// Whether an owed frame read must be satisfied on the very next `Render` cycle or waits across undrawn cycles until
/// drawn or its ADR-0041 deadline expires.
#[derive(Bound, Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameWait {
    /// Refused `Unshown` on the first `Render` cycle that does not draw this window.
    ThisCycle,
    /// Buffered across undrawn cycles until the window draws, is hidden/closed, or `held.due()` passes.
    UntilDrawn,
}

/// Who is sent each frame's statistics, and what is counted for them between frames.
#[derive(Bound)]
pub enum Watch {
    /// No one: nothing is counted.
    Unwatched,
    /// These subscribers, never none, and the bytes written to the GPU since the last frame drawn, or since the first
    /// subscribed.
    Watched { subscribers: Subscribers<(FrameStats,)>, uploaded_bytes: u64 },
}
