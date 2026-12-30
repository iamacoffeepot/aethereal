//! Where each widget of a screen's tree stands as a layout lists it, handed on from its parent in tree order: where the
//! scrolls around it slid it and what they cut it to, in the screen's own coordinates, as input and popups find it;
//! where it is drawn and what it is cut to in the coordinates it is listed in; and whether a widget around it blocks
//! the pointer (ADR-0056: Lists and conditions are settings).
//!
//! What a scroll holds is listed within a shift ([`Slot::Shift`]), in the scroll's content's coordinates, where its
//! offset is not counted: the shift moves it back by the offset and cuts it to the scroll's content box, so a row that
//! stays in view is drawn where it was drawn, and only the shift moves as the scroll slides; and it is cut to all the
//! scroll may slide through, which its extent does not bound, so it is drawn where it was as the scroll's content grows.
//!
//! ```text
//! node ──> stand: laid (screen) ── less the shifts around it ──> drawing (listed) ──> its children handed on:
//!          a scroll: each slid by its offset in the screen, drawn as it was laid in its shift, cut to all it slides through
//!          else:     each where it stands
//! ```

use super::{Slot, Standing};
use crate::layout::Boxed;
use crate::style::{Overflow, composite_over};
use crate::tree::{ByPath, Flat, Segment};
use crate::widget::{Arrange, Hovered, Laid, Span, VisualTransform};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::Colour;

/// Where each node of a tree being listed stands, as its parent hands it on in tree order: how far the scrolls around
/// it slid it, and what they cut it to, in the screen's own coordinates; how far the coordinates it is listed in are
/// from the screen's, and what it is cut to in them; how far it is drawn from where it was laid out, which only an open
/// popup's content is; and whether a widget around it blocks the pointer.
#[derive(Debug, Default)]
pub(super) struct Around {
    shifts: Vec<Vec2>,
    clips: Vec<Rect2>,
    moved: Vec<Vec2>,
    cuts: Vec<Rect2>,
    culls: Vec<Rect2>,
    lifted: Vec<Vec2>,
    covered: Vec<bool>,
    backdrops: Vec<Colour>,
    parent_hovered: Vec<bool>,
    parent_pressed: Vec<bool>,
    opacities: Vec<f32>,
    transforms: Vec<VisualTransform>,
}

/// Where a node stands: laid in the screen's own coordinates, as input and popups find it, and as it is drawn in the
/// coordinates it is listed in; and what it does to what is within it.
pub(super) struct Stood {
    pub laid: Laid,
    pub drawing: Laid,
    pub holding: Holding,
}

/// How far a scroll slides what it holds along its axis, in pixels, as its screen settled it at a layout, and where its
/// view stands within what it holds, as its bar shows it: none, and the whole, for any other widget.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Slid {
    pub offset: f32,
    pub bar: Span,
}

impl Slid {
    /// What a widget that is not a scroll slides: nothing.
    pub(super) const NONE: Self = Self { offset: 0.0, bar: Span::WHOLE };
}

/// What a node does to where what is within it stands, in the screen's own coordinates: nothing; or, as a scroll,
/// slides it by `slide` and cuts it to `cut`, its content box within what it is cut to.
#[derive(Debug, Clone, Copy)]
pub(super) enum Holding {
    Flows,
    Slides { slide: Vec2, cut: Rect2 },
}

impl Around {
    /// Resets all per-node scratch arrays in place for `count` nodes in `screen`, reusing existing heap capacities.
    pub fn reset(&mut self, count: usize, screen: Rect2) {
        let cull = grown(screen);
        reset_fill(&mut self.shifts, count, Vec2::ZERO);
        reset_fill(&mut self.clips, count, screen);
        reset_fill(&mut self.moved, count, Vec2::ZERO);
        reset_fill(&mut self.cuts, count, screen);
        reset_fill(&mut self.culls, count, cull);
        reset_fill(&mut self.lifted, count, Vec2::ZERO);
        reset_fill(&mut self.covered, count, false);
        reset_fill(&mut self.backdrops, count, Colour::CLEAR);
        reset_fill(&mut self.parent_hovered, count, false);
        reset_fill(&mut self.parent_pressed, count, false);
        reset_fill(&mut self.opacities, count, 1.0);
        reset_fill(&mut self.transforms, count, VisualTransform::IDENTITY);
    }

    /// Current allocated node capacity of the per-node arrays.
    pub fn capacity(&self) -> usize {
        self.shifts.capacity()
    }

    /// Shrinks all per-node arrays down toward `min_capacity` after sustained post-spike downsizing.
    pub fn shrink_to(&mut self, min_capacity: usize) {
        shrink_buf(&mut self.shifts, min_capacity);
        shrink_buf(&mut self.clips, min_capacity);
        shrink_buf(&mut self.moved, min_capacity);
        shrink_buf(&mut self.cuts, min_capacity);
        shrink_buf(&mut self.culls, min_capacity);
        shrink_buf(&mut self.lifted, min_capacity);
        shrink_buf(&mut self.covered, min_capacity);
        shrink_buf(&mut self.backdrops, min_capacity);
        shrink_buf(&mut self.parent_hovered, min_capacity);
        shrink_buf(&mut self.parent_pressed, min_capacity);
        shrink_buf(&mut self.opacities, min_capacity);
        shrink_buf(&mut self.transforms, min_capacity);
    }

    /// Where `flat`, at `at` in tree order, laid out as `boxed` at `scale`, stands, a scroll sliding what it holds as
    /// `slid` says; its children handed on where they stand within it.
    pub(super) fn stand(
        &mut self,
        flat: &Flat<'_>,
        at: usize,
        boxed: &Boxed,
        (slid, scale): (Slid, f32),
        (prev_culls, next_culls): (&ByPath<Rect2>, &mut ByPath<Rect2>),
    ) -> Stood {
        let shift = self.shifts[at];
        let moved = |rect: Rect2| Rect2 { min: rect.min - shift, max: rect.max - shift };
        let clip = self.clips[at];
        let content = moved(boxed.content);
        let rect = moved(boxed.rect);
        let laid = Laid { rect, content, clip, extent: boxed.extent, bar: slid.bar, scale };
        let holding = match flat.node.widget().arrange() {
            Arrange::Scroll(axis) => {
                Holding::Slides { slide: axis.vector(slid.offset), cut: clip.intersection(content) }
            }
            Arrange::Flex(_) | Arrange::Grid | Arrange::Stack | Arrange::Leaf | Arrange::Popup(_) => Holding::Flows,
        };
        let lifted = self.lifted[at];
        let drawn = |rect: Rect2| Rect2 { min: rect.min - lifted, max: rect.max - lifted };
        let drawing = Laid { rect: drawn(boxed.rect), content: drawn(boxed.content), clip: self.cuts[at], ..laid };
        let (slide, cut, region, cull) = match holding {
            Holding::Flows => {
                if flat.node.style().overflow == Overflow::Clip {
                    (
                        Vec2::ZERO,
                        clip.intersection(content),
                        self.cuts[at].intersection(drawing.content),
                        self.culls[at],
                    )
                } else {
                    (Vec2::ZERO, clip, self.cuts[at], self.culls[at])
                }
            }
            Holding::Slides { slide, cut } => {
                let child_moved = self.moved[at] + slide;
                let has_area = cut.max.x > cut.min.x && cut.max.y > cut.min.y;
                let view = if has_area {
                    Rect2 { min: cut.min + child_moved, max: cut.max + child_moved }
                } else {
                    Rect2::EMPTY
                };
                let window = cull_window(prev_culls.get(flat.path).copied(), view);
                next_culls.insert(flat.path.clone(), window);

                (slide, cut, scrolled(&drawing), window)
            }
        };
        let surface = composite_over(flat.node.style().background, self.backdrops[at]);
        for child in flat.children {
            self.shifts[*child] = shift + slide;
            self.clips[*child] = cut;
            self.moved[*child] = self.moved[at] + slide;
            self.cuts[*child] = region;
            self.culls[*child] = cull;
            self.lifted[*child] = lifted;
            self.backdrops[*child] = surface;
        }

        Stood { laid, drawing, holding }
    }

    /// Hands on `content`, a piece of an open popup's content, placed `shift` from where it was laid out, in the screen's
    /// top layer: drawn in the screen's own coordinates, and cut to `screen` alone.
    pub(super) fn lift(&mut self, content: usize, shift: Vec2, screen: Rect2) {
        self.shifts[content] = shift;
        self.clips[content] = screen;
        self.moved[content] = Vec2::ZERO;
        self.cuts[content] = screen;
        self.culls[content] = grown(screen);
        self.lifted[content] = shift;
        self.backdrops[content] = Colour::CLEAR;
        self.parent_hovered[content] = false;
        self.parent_pressed[content] = false;
        self.opacities[content] = 1.0;
        self.transforms[content] = VisualTransform::IDENTITY;
    }

    /// The clip rectangle for `at` in listed coordinates (used as the outer clip for visual scale and translate shifts).
    pub fn cut(&self, at: usize) -> Rect2 {
        self.cuts[at]
    }

    /// The cascaded opacity inherited by the node at `at` from its ancestors (`1.0` at the root).
    pub fn opacity(&self, at: usize) -> f32 {
        self.opacities[at]
    }

    /// The cascaded visual uniform-scale transform inherited by the node at `at` from its ancestors.
    pub fn transform(&self, at: usize) -> VisualTransform {
        self.transforms[at]
    }

    /// Propagates effective `opacity` and `transform` from `node` to its non-lifted children.
    pub fn propagate_visual(
        &mut self,
        (node, at): (&Flat<'_>, usize),
        flat: &[Flat<'_>],
        opacity: f32,
        transform: VisualTransform,
        open: bool,
    ) {
        let _ = at;
        let anchored = node.node.widget().anchored();
        for child in node.children {
            let held = anchored && flat[*child].path.segments().last() == Some(&Segment::Place(0));
            let lifted = open && !held;
            if lifted {
                self.opacities[*child] = 1.0;
                self.transforms[*child] = VisualTransform::IDENTITY;
            } else {
                self.opacities[*child] = opacity;
                self.transforms[*child] = transform;
            }
        }
    }

    /// Whether a widget drawn at `rect` (in its listed coordinates) lies within the culling window of the node at
    /// `at` (its visible clip grown by a half-view margin).
    pub(super) fn lists_in(&self, at: usize, rect: Rect2) -> bool {
        let cull = self.culls[at];

        !cull.is_empty() && rect.intersects(cull)
    }

    /// The shift what the scroll at `at` holds is listed within, the scroll sliding it by `slide` and cutting it to
    /// `cut`, in the screen's own coordinates: moved back by its offset, and cut to its content box, in the coordinates
    /// the scroll is listed in.
    pub(super) fn shift(&self, at: usize, slide: Vec2, cut: Rect2) -> Slot {
        let moved = self.moved[at];

        Slot::Shift { origin: -slide, clip: Rect2 { min: cut.min + moved, max: cut.max + moved } }
    }

    /// Whether a widget around the node at `at` blocks the pointer.
    pub(super) fn covered(&self, at: usize) -> bool {
        self.covered[at]
    }

    /// The composited surface colour of the ancestors behind the node at `at`.
    pub fn backdrop(&self, at: usize) -> Colour {
        self.backdrops[at]
    }

    /// Whether an enclosing interactive widget covering the node at `at` is hovered or pressed.
    pub fn parent_interaction(&self, at: usize) -> (bool, bool) {
        (self.parent_hovered[at], self.parent_pressed[at])
    }

    /// Hands on interactive hover and press state from `node` to its passive descendants (so `hover_colour` and
    /// `press_colour` on a `Button`'s child `Text` or `Svg` respond to the `Button`'s hover and press).
    pub fn propagate_interaction(
        &mut self,
        (node, at): (&Flat<'_>, usize),
        flat: &[Flat<'_>],
        state: &[u8],
        standing: Standing,
        open: bool,
    ) {
        let widget = node.node.widget();
        let (hovered, pressed) = if widget.draws_hover() && !widget.disabled() {
            (standing.hovered == Hovered::Yes, standing.pressed)
        } else if widget.pointer(state) != Pointer::Ignores {
            (false, false)
        } else {
            (self.parent_hovered[at], self.parent_pressed[at])
        };
        let anchored = widget.anchored();
        for child in node.children {
            let held = anchored && flat[*child].path.segments().last() == Some(&Segment::Place(0));
            let lifted = open && !held;
            if lifted {
                self.parent_hovered[*child] = false;
                self.parent_pressed[*child] = false;
            } else {
                self.parent_hovered[*child] = hovered;
                self.parent_pressed[*child] = pressed;
            }
        }
    }

    /// Hands on to the children of `node`, at `at` among `flat`, whether a widget around them blocks the pointer: one
    /// around `node` does, or `node` does, as it `blocks`; but for the content of a popup `open`, which stands in the top
    /// layer, out of what blocks around its anchor.
    pub(super) fn cover(&mut self, (node, at): (&Flat<'_>, usize), flat: &[Flat<'_>], blocks: bool, open: bool) {
        let covers = self.covered[at] || blocks;
        let anchored = node.node.widget().anchored();
        for child in node.children {
            let held = anchored && flat[*child].path.segments().last() == Some(&Segment::Place(0));
            let lifted = open && !held;
            self.covered[*child] = covers && !lifted;
        }
    }
}

/// What is within a scroll drawn at `drawing` is cut to, in its content's coordinates, where its offset is not counted:
/// all it may slide through, as far each way from its content box's top left as its base may move its window, and as
/// a screen could hold past that. The shift its content is listed in cuts its children to its content box, so this
/// cuts nothing that shows; it reads neither its extent nor where it stands, so a row stays drawn as it was while what
/// the scroll holds grows past it, as a log or a transcript does with each line added, and as the window moves past
/// other rows.
fn scrolled(drawing: &Laid) -> Rect2 {
    Rect2 { min: drawing.content.min - Vec2::splat(UNCUT), max: drawing.content.min + Vec2::splat(UNCUT) }
}

/// How far what a scroll holds may reach each way from its content box's top left, in pixels: past any window's base
/// and any screen, and a whole number an `f32` holds exactly.
const UNCUT: f32 = 16_777_216.0;

/// Clears `buf` and fills it with `count` copies of `value`, preserving allocated capacity.
fn reset_fill<T: Copy>(buf: &mut Vec<T>, count: usize, value: T) {
    buf.clear();
    buf.resize(count, value);
}

/// Clears `buf` and shrinks its allocation toward `min_capacity`.
fn shrink_buf<T>(buf: &mut Vec<T>, min_capacity: usize) {
    buf.clear();
    buf.shrink_to(min_capacity);
}

/// `rect` grown by half its size on each side (the culling margin): empty when `rect` is empty.
fn grown(rect: Rect2) -> Rect2 {
    if rect.is_empty() {
        return Rect2::EMPTY;
    }
    let margin = (rect.max - rect.min) * 0.5;

    Rect2 { min: rect.min - margin, max: rect.max + margin }
}

/// The culling window in content coordinates for a scroll whose visible clip in content coordinates is `view`: keeps
/// `prev` unchanged while `prev` still contains `view` and is within four times `view`'s size (so small scrolls inside
/// the margin re-list nothing but the `Shift`), and re-centers at `grown(view)` otherwise.
fn cull_window(prev: Option<Rect2>, view: Rect2) -> Rect2 {
    if view.is_empty() {
        return Rect2::EMPTY;
    }
    if let Some(kept) = prev {
        let covers = !kept.is_empty()
            && view.min.x >= kept.min.x
            && view.min.y >= kept.min.y
            && view.max.x <= kept.max.x
            && view.max.y <= kept.max.y;
        let view_size = view.max - view.min;
        let kept_size = kept.max - kept.min;
        let fits_scale = kept_size.x <= view_size.x.mul_add(4.0, 1.0) && kept_size.y <= view_size.y.mul_add(4.0, 1.0);
        let keep = covers && fits_scale;
        if keep {
            return kept;
        }
    }

    grown(view)
}
