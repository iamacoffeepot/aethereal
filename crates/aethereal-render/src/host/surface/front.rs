//! The front the chassis hands the render root each frame through, one for every window, and what the render root asks
//! of each window's frame it drew (ADR-0019, ADR-0021).

use crate::stats::FrameBudget;
use aethereal_actor::Resource;
use aethereal_window::WindowId;
use crossbeam_queue::{ArrayQueue, SegQueue};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// The render root's end of the front its chassis hands it each frame through: a slot for each window, keyed by the
/// window's id, each holding at most one frame, the texture of that window's surface to draw this cycle into (ADR-0019:
/// a value bound to the host stays with the chassis, and the capability holds a front for it). The chassis puts each
/// window's frame in before the cycle, and the render root takes them at `Render`.
///
/// It is one front for every window, and not one for each: a resource the render root keeps leaves it only when it
/// ends, so a front handed for each window would stay kept after its window closed. Its slots come and go as the
/// chassis opens and closes windows, between steps, through its end of the front, [`Fronting`] (ADR-0027).
///
/// It also holds the frame time the program aims at, `budget`, which the chassis knows from how it presents and the
/// display its first window is on, and says again through its end whenever either changes (ADR-0053).
pub struct Front {
    slots: Vec<(WindowId, Slot)>,
    budget: FrameBudget,
    changes: Arc<SegQueue<Change>>,
    /// Cross-thread dirty flag shared with [`Fronting`]: the renderer's turns run on the engine thread while the
    /// chassis polls whether to acquire a swapchain frame on its own event-loop thread, so one-mail-at-a-time does not
    /// bridge them (ADR-0019).
    dirty: Arc<AtomicBool>,
    /// How many times the render root has taken its frames, shared with [`Fronting`] for the reason `dirty` is.
    takes: Arc<AtomicU64>,
}

/// The chassis's end of the front: it adds a window's slot as it makes the window's surface, and takes it out as it
/// drops the surface, each between steps, and says the frame budget as it changes. The render root's end sees each change as it next takes its frames, in
/// the order made, so it never meets a slot half made, and neither end waits on the other.
pub struct Fronting {
    changes: Arc<SegQueue<Change>>,
    dirty: Arc<AtomicBool>,
    takes: Arc<AtomicU64>,
}

/// One window's slot: at most one frame.
type Slot = Arc<ArrayQueue<wgpu::Texture>>;

/// A change the chassis made to the front's slots.
enum Change {
    /// The slot of `window`, added in place of one it had.
    Added(WindowId, Slot),
    /// The slot of `window`, taken out.
    Removed(WindowId),
    /// The frame budget, in place of the one before.
    Budget(FrameBudget),
}

/// The chassis's end of one window's slot in the front, which it puts each frame it acquired of that window into.
pub struct Handing {
    slot: Arc<ArrayQueue<wgpu::Texture>>,
}

/// What the render root asks of the frame of `window` it took from its front, pushed onto a controller it owns once
/// the frame is drawn and submitted: that the chassis present it, after the cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Present {
    window: WindowId,
}

impl Front {
    /// A front with no window's slot in it, aiming at `budget` until the chassis says another, and the chassis's end
    /// of it, which adds each window's slot as the chassis makes the window's surface.
    #[must_use]
    pub fn new(budget: FrameBudget) -> (Self, Fronting) {
        let changes = Arc::new(SegQueue::new());
        let dirty = Arc::new(AtomicBool::new(true));
        let takes = Arc::new(AtomicU64::new(0));
        let front = Self {
            slots: Vec::new(),
            budget,
            changes: Arc::clone(&changes),
            dirty: Arc::clone(&dirty),
            takes: Arc::clone(&takes),
        };

        (front, Fronting { changes, dirty, takes })
    }

    /// Shared dirty flag mirrored into the renderer's kept state so the chassis knows between steps whether visual
    /// state changed since the last rendered frame.
    #[must_use]
    pub fn dirty_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.dirty)
    }

    /// The frame time the program aims at, as the chassis last said it by the last take.
    pub(crate) const fn budget(&self) -> FrameBudget {
        self.budget
    }

    /// The frame of each window to draw this cycle, taken, beside the window, once the slots the chassis added and
    /// took out since the last are added and taken out: none for a window the chassis handed none, as when its
    /// surface gave no texture or it is hidden or of no size.
    pub(crate) fn take(&mut self) -> Vec<(WindowId, wgpu::Texture)> {
        self.takes.fetch_add(1, Ordering::AcqRel);
        // Bounded by what was changed before this began, as a chassis changes the slots only between steps.
        let changed = self.changes.len();
        for change in (0..changed).map_while(|_| self.changes.pop()) {
            match change {
                Change::Added(window, slot) => {
                    self.slots.retain(|(slotted, _)| *slotted != window);
                    self.slots.push((window, slot));
                }
                Change::Removed(window) => self.slots.retain(|(slotted, _)| *slotted != window),
                Change::Budget(budget) => self.budget = budget,
            }
        }

        self.slots.iter().filter_map(|(window, slot)| Some((*window, slot.pop()?))).collect()
    }
}

impl Resource for Front {}

impl Fronting {
    /// The chassis's end of the slot of `window`, added here, in place of one it had. Each slot is shared by the
    /// chassis's thread, which puts a frame between cycles, and the worker that runs the render root's `Render`, so it
    /// is a lock-free queue that holds one: what one mail at a time orders is the render root's turns, not the host's.
    #[must_use]
    pub fn hand(&self, window: WindowId) -> Handing {
        let slot = Arc::new(ArrayQueue::new(1));
        self.changes.push(Change::Added(window, Arc::clone(&slot)));

        Handing { slot }
    }

    /// Takes the slot of `window` out of the front, as the chassis drops the window's surface: the render root is
    /// handed nothing for it from its next take.
    pub fn remove(&self, window: WindowId) {
        self.changes.push(Change::Removed(window));
    }

    /// Says the frame time the program aims at is `budget` now, as the chassis's present mode or its first window's
    /// display changed: the render root reads it from its next take (ADR-0053).
    pub fn budget(&self, budget: FrameBudget) {
        self.changes.push(Change::Budget(budget));
    }

    /// Whether the renderer has pending visual mutations, readbacks, or dispatches that require drawing a frame.
    #[must_use]
    pub fn is_dirty(&self) -> bool {
        self.dirty.load(Ordering::Acquire)
    }

    /// How many times the render root has taken its frames, once at each `Render`: between two steps of a cycle, one
    /// more than as the cycle began says its `Render` has run, and a frame handed now would go undrawn.
    #[must_use]
    pub fn takes(&self) -> u64 {
        self.takes.load(Ordering::Acquire)
    }

    /// Notes from the chassis thread (for example on window resize or exposure) that the next frame must be drawn.
    pub fn mark_dirty(&self) {
        self.dirty.store(true, Ordering::Release);
    }
}

impl Handing {
    /// Puts `frame` in the window's slot, in place of one there that the render root did not take.
    pub fn put(&self, frame: wgpu::Texture) {
        drop(self.slot.force_push(frame));
    }

    /// Takes back a frame the render root did not take, as the chassis drops the frame it kept for it.
    pub fn clear(&self) {
        drop(self.slot.pop());
    }
}

impl Present {
    /// The ask that the chassis present the frame of `window`.
    pub(crate) const fn of(window: WindowId) -> Self {
        Self { window }
    }

    /// Whether any of `asked` is for the frame of `window`.
    pub(crate) fn asked_for(asked: &[Self], window: WindowId) -> bool {
        asked.iter().any(|present| present.window == window)
    }
}
