//! What each widget listed as its screen last laid it out, kept to list again (ADR-0056: Draws are kept by widget
//! key): a widget that would draw what it drew lists its draws' places and its
//! hit again, and neither draws nor writes anything, as its draws stand kept by its key.
//!
//! A widget draws what it drew when all its listing reads is what it read. Its settings, its style, and what its markup
//! drags and drops are the tree's, and the tree's comparison tells of a node whose any of them changed ([`Relaid`]),
//! which lets go of what it kept. The rest is compared, to the bit: where it is drawn, its state, and how it stands with
//! its screen's input and its surface. Beside them its drawing reads only the fonts' metrics and the UI scale its
//! measures are taken at. The scale is where it is drawn. A font's metrics are read once, as they come or are refused,
//! and a drawing that met a font whose metrics had not come waited for them: a layout that waited sends no draws, and
//! keeps nothing of what it listed, so no listing kept was drawn without the metrics a fresh one would read.
//!
//! ```text
//! compare ──> Relaid: changed, redrawn, entered, left ──> what each widget kept is let go
//! lay out ──> each widget: kept, and reads what it read? ──> its places listed again, its draws stand
//!                                                    else ──> drawn anew, its draws compared and written, and kept
//! ```

#[cfg(test)]
mod tests;

use super::{Slot, Standing, shrink_if_oversized};
use crate::tree::{Flattened, Shape, Stamps, Was};
use crate::widget::{Laid, VisualTransform};
use aethereal_math::Rect2;
use aethereal_render::text::Colour;
use core::mem;

/// Resolved animated paint and visual-transform parameters read when drawing one widget.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Visual {
    pub background: Colour,
    pub border_colour: Option<Colour>,
    pub foreground: Colour,
    pub opacity: f32,
    pub transform: VisualTransform,
    pub outer_clip: Rect2,
    pub custom_animating: bool,
}

impl Visual {
    fn same_bits(&self, other: &Self) -> bool {
        let colour_bits = |c: Colour| [c.red.to_bits(), c.green.to_bits(), c.blue.to_bits(), c.alpha.to_bits()];
        let rect_bits = |r: Rect2| [r.min.x.to_bits(), r.min.y.to_bits(), r.max.x.to_bits(), r.max.y.to_bits()];
        let same_border = match (self.border_colour, other.border_colour) {
            (Some(a), Some(b)) => colour_bits(a) == colour_bits(b),
            (None, None) => true,
            _ => false,
        };

        colour_bits(self.background) == colour_bits(other.background)
            && same_border
            && colour_bits(self.foreground) == colour_bits(other.foreground)
            && self.opacity.to_bits() == other.opacity.to_bits()
            && self.transform.bits() == other.transform.bits()
            && rect_bits(self.outer_clip) == rect_bits(other.outer_clip)
    }
}

/// What each widget listed as its screen last laid it out, in the tree order of the flattening numbered `generation`,
/// with what its listing read; and what is listed in the layout under way, in its flattening's order.
#[derive(Debug, Default)]
pub(super) struct Listings {
    by: Vec<Kept>,
    generation: u64,
    next: Vec<Kept>,
}

/// What one widget listed, if it listed anything: what its listing read beside its tree's node, what it lists, and the
/// build of the tree it was listed from.
#[derive(Debug, Default)]
enum Kept {
    /// Nothing: it was hidden, new, or let go.
    #[default]
    Unlisted,
    Listed(Box<KeptListing>),
}

/// The cached listing entry held by [`Kept::Listed`].
#[derive(Debug)]
struct KeptListing {
    read: Read,
    listed: Listed,
    built: u64,
}

/// What a widget's listing reads beside its tree's node: where it is drawn, its state's bytes, how it stands with its
/// screen's input, and whether its surface is live.
#[derive(Debug)]
struct Read {
    laid: Laid,
    state: Vec<u8>,
    standing: Standing,
    live: bool,
    visual: Visual,
    parent_opacity: f32,
    parent_transform: VisualTransform,
    has_translate_shift: bool,
}

/// What a widget's listing reads beside its tree's node, as a layout finds it: where it is drawn, its state's bytes as
/// its screen's table keeps them, how it stands with its screen's input, and whether its surface is live.
#[derive(Debug, Clone, Copy)]
pub(super) struct Reading<'state> {
    pub laid: Laid,
    pub state: &'state [u8],
    pub standing: Standing,
    pub live: bool,
    pub visual: Visual,
    pub parent_opacity: f32,
    pub parent_transform: VisualTransform,
    pub has_translate_shift: bool,
}

/// Read-only snapshot of a previously listed node used by the targeted animation-only repaint fast path.
#[derive(Debug, Clone, Copy)]
pub struct ListingSnapshot<'state> {
    pub laid: Laid,
    pub state: &'state [u8],
    pub standing: Standing,
    pub visual: Visual,
    pub parent_opacity: f32,
    pub parent_transform: VisualTransform,
    pub has_translate_shift: bool,
    pub draw_count: usize,
    pub has_later: bool,
}

/// What a widget lists: its places in its screen's list, those listed where it stands and those listed over its anchor,
/// and whether it blocks the pointer from what is within it.
#[derive(Debug)]
pub(super) struct Listed {
    pub now: Vec<Slot>,
    pub later: Vec<Slot>,
    pub blocks: bool,
}

/// What a widget lists, as a layout reads it: its places where it stands and over its anchor, and whether it blocks
/// the pointer from what is within it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Listing<'listed> {
    pub now: &'listed [Slot],
    pub later: &'listed [Slot],
    pub blocks: bool,
}

impl Listed {
    /// It, as a layout reads it.
    pub(super) fn listing(&self) -> Listing<'_> {
        Listing { now: &self.now, later: &self.later, blocks: self.blocks }
    }
}

impl Kept {
    /// Whether it holds for a node stamped `stamps` whose listing reads what `reading` finds: its node has drawn as it
    /// did since the build it was listed from, and it reads the same.
    fn holds(&self, stamps: Stamps, reading: Reading<'_>) -> bool {
        match self {
            Self::Listed(entry) => {
                let drawn = stamps.drawn <= entry.built;
                drawn && entry.read.is(reading)
            }
            Self::Unlisted => false,
        }
    }

    /// What it lists, as a layout reads it: nothing, unlisted.
    fn listing(&self) -> Listing<'_> {
        match self {
            Self::Listed(entry) => entry.listed.listing(),
            Self::Unlisted => Listing { now: &[], later: &[], blocks: false },
        }
    }
}

impl Read {
    /// What a listing reads as `reading` finds it, kept.
    fn of(reading: Reading<'_>) -> Self {
        let Reading { laid, state, standing, live, visual, parent_opacity, parent_transform, has_translate_shift } =
            reading;

        Self {
            laid,
            state: state.to_vec(),
            standing,
            live,
            visual,
            parent_opacity,
            parent_transform,
            has_translate_shift,
        }
    }

    /// Whether it is what a listing reads as `reading` finds it: where it is drawn compared to the bit, so a widget is
    /// never drawn as it was at a place a fresh drawing would write otherwise.
    fn is(&self, reading: Reading<'_>) -> bool {
        if reading.visual.custom_animating {
            return false;
        }
        let placed = bits(&self.laid) == bits(&reading.laid);
        let stated = self.state == reading.state;
        let stood = self.standing == reading.standing;
        let surfaced = self.live == reading.live;
        let visual = self.visual.same_bits(&reading.visual);
        let parent_visual = self.parent_opacity.to_bits() == reading.parent_opacity.to_bits()
            && self.parent_transform.bits() == reading.parent_transform.bits()
            && self.has_translate_shift == reading.has_translate_shift;

        placed && stated && stood && surfaced && visual && parent_visual
    }
}

/// The bits of each figure of `laid`.
fn bits(laid: &Laid) -> [u32; 17] {
    let Laid { rect, content, clip, extent, bar, scale } = *laid;

    [
        rect.min.x,
        rect.min.y,
        rect.max.x,
        rect.max.y,
        content.min.x,
        content.min.y,
        content.max.x,
        content.max.y,
        clip.min.x,
        clip.min.y,
        clip.max.x,
        clip.max.y,
        extent.x,
        extent.y,
        bar.start,
        bar.shown,
        scale,
    ]
    .map(f32::to_bits)
}

impl Listings {
    /// Whether this cache's entries align 1-to-1 with `shape`.
    pub fn matches_shape(&self, shape: &Shape) -> bool {
        self.generation == shape.generation() && self.by.len() == shape.len()
    }

    /// Returns a read-only snapshot of the previously listed node at flat index `at`, if currently listed.
    pub fn snapshot(&self, at: usize) -> Option<ListingSnapshot<'_>> {
        let Kept::Listed(entry) = self.by.get(at)? else {
            return None;
        };
        let draw_count = entry.listed.now.iter().filter(|slot| slot.draws().is_some()).count();

        Some(ListingSnapshot {
            laid: entry.read.laid,
            state: entry.read.state.as_slice(),
            standing: entry.read.standing,
            visual: entry.read.visual,
            parent_opacity: entry.read.parent_opacity,
            parent_transform: entry.read.parent_transform,
            has_translate_shift: entry.read.has_translate_shift,
            draw_count,
            has_later: !entry.listed.later.is_empty(),
        })
    }

    /// Updates cached visual state for the listed node at `at` after an in-place targeted animation repaint.
    pub fn update_visual(&mut self, at: usize, visual: Visual, parent_opacity: f32, parent_transform: VisualTransform) {
        if let Some(Kept::Listed(entry)) = self.by.get_mut(at) {
            entry.read.visual = visual;
            entry.read.parent_opacity = parent_opacity;
            entry.read.parent_transform = parent_transform;
        }
    }

    /// Begins a layout's pass over `flattened`: what each widget kept follows it to where it stands, and what was kept
    /// in the order of any flattening but the last is let go.
    pub(super) fn begin(&mut self, flattened: &Flattened<'_>) {
        let following = self.generation + 1 == flattened.generation;
        let reshaped = !following;
        if reshaped {
            self.by.clear();
        }
        self.generation = flattened.generation;
        self.next.clear();
        self.next.resize_with(flattened.nodes.len(), Kept::default);
    }

    /// What the widget at `at` in the flattening, which stood at `was` in the last, and whose node's stamps are
    /// `stamps`, lists as its listing reads what `reading` finds, from the tree of the build `built`: what it listed
    /// last, when it kept that, its node has drawn as it did since, and it reads the same; otherwise what `list` lists.
    /// Either way kept for the next layout.
    pub(super) fn list(
        &mut self,
        (at, was, stamps): (usize, Was, Stamps),
        reading: Reading<'_>,
        built: u64,
        has_layers: impl FnOnce(Listing<'_>) -> bool,
        list: impl FnOnce() -> Listed,
    ) -> Listing<'_> {
        let kept = match was {
            Was::At(old) if old < self.by.len() => mem::take(&mut self.by[old]),
            Was::At(_) | Was::New => Kept::Unlisted,
        };
        let holds = kept.holds(stamps, reading) && has_layers(kept.listing());
        let kept = match kept {
            Kept::Listed(mut entry) if holds => {
                entry.built = built;
                Kept::Listed(entry)
            }
            Kept::Listed(mut entry) => {
                *entry = KeptListing { read: Read::of(reading), listed: list(), built };
                Kept::Listed(entry)
            }
            Kept::Unlisted => Kept::Listed(Box::new(KeptListing { read: Read::of(reading), listed: list(), built })),
        };
        self.next[at] = kept;

        self.next[at].listing()
    }

    /// Carries any prior listing from `was` into `at` without redrawing, so an off-screen widget whose GPU layer stays
    /// dormant can reuse its cached listing immediately if it re-enters the culling margin before eviction.
    pub(super) fn carry(&mut self, at: usize, was: Was) {
        if let Was::At(old) = was
            && old < self.by.len()
        {
            self.next[at] = mem::take(&mut self.by[old]);
        }
    }

    /// Ends the layout's pass: what a widget it did not list kept is let go, and, when it `waited` for a font's metrics
    /// and so sends no draws, everything is, as what it listed was never drawn.
    pub(super) fn end(&mut self, waited: bool) {
        mem::swap(&mut self.by, &mut self.next);
        self.next.clear();
        if waited {
            self.by.clear();
        }
        shrink_if_oversized(&mut self.by);
        shrink_if_oversized(&mut self.next);
    }

    /// Lets go of what the widget at `at` in the last flattening kept, as its draws were not made.
    pub(super) fn forget(&mut self, at: usize) {
        if let Some(kept) = self.by.get_mut(at) {
            *kept = Kept::Unlisted;
        }
    }
}
