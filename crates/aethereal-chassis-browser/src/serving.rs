//! What the chassis serves the renderer each frame: each canvas's surface, which it configures to its window's size,
//! acquires a frame of when the renderer has something to draw, and hands the renderer that frame's texture through its
//! front before the cycle's `Render`, then presents once the renderer asks; and the buffers it asks to have mapped for
//! reading, mapped after the cycle, and word of each pushed onto its source once the GPU has (ADR-0019).

use crate::refresh::Refresh;
use aethereal_actor::{Requests, Time};
use aethereal_render::mapping::{Mapped, Mapping};
use aethereal_render::surface::{Fronting, Present, WindowSurface};
use aethereal_substrate::Feed;
use core::cell::Cell;
use std::rc::Rc;

/// What the chassis serves the engine's renderer each frame, if it has one.
pub enum Serving {
    /// The renderer's: it draws on the canvases.
    Drawing(Box<Drawing>),
    /// Nothing: the engine has no renderer, as a page that draws nothing has.
    Nothing,
}

/// What the chassis keeps for the renderer: each canvas's surface, in the order the canvases were opened, its end of
/// the renderer's controller for presenting each canvas's frame, its ends of the renderer's controller and source for
/// the buffers it maps, and its end of the renderer's front, which it says the frame budget through, as it measures it
/// from the frames' intervals (ADR-0053).
pub struct Drawing {
    pub(crate) surfaces: Vec<Surfaced>,
    pub(crate) presents: Requests<Present>,
    pub(crate) requests: Requests<Mapping>,
    pub(crate) feed: Feed<Mapped>,
    pub(crate) fronting: Fronting,
    pub(crate) refresh: Refresh,
    /// Whether the canvases' frames are still to be acquired for the cycle under way.
    pub(crate) frames: Frames,
}

/// Whether the canvases' frames are still to be acquired for the cycle an animation frame runs.
///
/// A page shows a canvas's texture once it has been acquired, drawn into or not, and one not drawn into is blank; while
/// a canvas whose texture is not acquired goes on showing what was last drawn. So they are acquired only for a `Render`
/// that will draw into them: once the renderer has something to draw, which a turn of the cycle itself may bring, and
/// while the cycle's `Render` is ahead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frames {
    /// They are, while the renderer has taken its frames `takes` times, as it had when the cycle began.
    Due { takes: u64 },
    /// They are not: they were acquired, the cycle's `Render` has run without them, or no cycle runs.
    Settled,
}

impl Frames {
    /// Between two steps, whether to acquire them before the next, and settles them when so, or when the cycle's
    /// `Render` has run: `is_dirty` when the renderer has something to draw, having taken its frames `takes` times.
    pub fn acquires(&mut self, is_dirty: bool, takes: u64) -> bool {
        let Self::Due { takes: began } = *self else {
            return false;
        };
        let is_ahead = takes == began;
        if is_dirty || !is_ahead {
            *self = Self::Settled;
        }

        is_dirty && is_ahead
    }
}

/// A canvas's surface, and its window's size as last pushed, which the surface is configured to.
pub struct Surfaced {
    pub surface: WindowSurface,
    pub size: Rc<Cell<(u32, u32)>>,
}

impl Serving {
    /// Takes in the animation frame at `at` for the display's refresh, and says the budget to the renderer when it
    /// has moved.
    pub(crate) fn measure(&mut self, at: Time) {
        let Self::Drawing(drawing) = self else {
            return;
        };
        if let Some(budget) = drawing.refresh.frame(at.nanos()) {
            drawing.fronting.budget(budget);
        }
    }

    /// Before the cycle: its canvases' frames are due, each canvas to be drawn at its window's size as last pushed. One
    /// resized since is owed a frame though nothing else changed, as configuring its surface clears it, and the
    /// renderer stays dirty until one is drawn, however many acquires its surface fails.
    pub fn due(&mut self) {
        let Self::Drawing(drawing) = self else {
            return;
        };
        for surfaced in &mut drawing.surfaces {
            let (width, height) = surfaced.size.get();
            surfaced.surface.resized(width, height);
            let is_shown = width > 0 && height > 0;
            if is_shown && surfaced.surface.is_resized() {
                drawing.fronting.mark_dirty();
            }
        }
        drawing.frames = Frames::Due { takes: drawing.fronting.takes() };
    }

    /// Between two steps: acquires each canvas's frame once the renderer has something to draw at the cycle's `Render`,
    /// and hands it the frame's texture, which in a browser does not wait. Every canvas's or none's, as the renderer
    /// draws each it is handed.
    pub fn acquire(&mut self) {
        let Self::Drawing(drawing) = self else {
            return;
        };
        let acquires = drawing.frames.acquires(drawing.fronting.is_dirty(), drawing.fronting.takes());
        if !acquires {
            return;
        }
        for surfaced in &mut drawing.surfaces {
            // One that gives no frame, as when it was lost, leaves the renderer dirty, so the next frame asks again.
            let _ = surfaced.surface.acquire();
        }
    }

    /// After the cycle: presents each canvas's frame the renderer drew, once it asks, and starts mapping each buffer it
    /// asked for since the last frame. The page's promise pushes what became of each when the GPU has mapped it, and
    /// nothing waits for it.
    pub(crate) fn serve(&mut self) {
        let Self::Drawing(drawing) = self else {
            return;
        };
        drawing.frames = Frames::Settled;
        let asked = drawing.presents.take();
        for surfaced in &mut drawing.surfaces {
            // The page paces a canvas's frames, and nothing here waits on whether one was presented.
            let _ = surfaced.surface.present(&asked, || {});
        }
        for mapping in drawing.requests.take() {
            let feed = drawing.feed.clone();
            mapping.start(move |mapped| {
                // Refused only once the renderer has gone, and nothing is then owed what it read.
                let _ = feed.push(mapped);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Frames;

    #[test]
    fn a_canvas_is_acquired_once_for_a_render_ahead_that_will_draw_and_for_no_other() {
        // Catches an idle page taking its canvas's texture and leaving it undrawn, which shows the canvas blank; a page
        // whose every cycle changes what it draws acquiring only for what the cycle before changed, so it draws every
        // other frame; and a change that comes after `Render` taking a texture no `Render` is left to draw into.
        let idle = [(false, 7), (false, 7), (false, 8)];
        let changed_before = [(true, 7), (true, 7), (false, 8)];
        let changed_by_the_cycle = [(false, 7), (true, 7), (true, 7), (false, 8)];
        let changed_after = [(false, 7), (false, 8), (true, 8)];

        let acquired = |steps: &[(bool, u64)]| -> Vec<bool> {
            let mut frames = Frames::Due { takes: 7 };
            steps.iter().map(|&(is_dirty, takes)| frames.acquires(is_dirty, takes)).collect()
        };

        assert_eq!(acquired(&idle), [false, false, false]);
        assert_eq!(acquired(&changed_before), [true, false, false]);
        assert_eq!(acquired(&changed_by_the_cycle), [false, true, false, false]);
        assert_eq!(acquired(&changed_after), [false, false, false]);
        assert!(!Frames::Settled.acquires(true, 7), "no cycle runs");
    }
}
