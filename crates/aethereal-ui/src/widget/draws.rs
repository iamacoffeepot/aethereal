//! What a widget draws: quads, filled or sampled from a texture, marks, and texts, in the order it draws them, a later
//! one over an earlier. The screen keeps each by the widget's key and its place among the widget's draws, and sends only
//! what changed (ADR-0056: Draws are kept by widget key).

use crate::fonts::Measuring;
use crate::pixels::PictureId;
use crate::style::Edges;
use crate::svg::SvgId;
use crate::widget::Selected;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::text::{Align, Colour, Font, Outline, Run, Wrap};
use aethereal_render::texture::TextureId;

/// Where a widget's draws go, in order, with the fonts it measures its text by, whether it has its screen's focus,
/// whether a drag its screen can drop on it is over it, and what part of its text its screen's selection holds.
pub struct Draws<'draws, 'fonts> {
    pieces: &'draws mut Vec<Piece>,
    measuring: &'draws mut Measuring<'fonts>,
    focus: Focused,
    lit: Lit,
    selected: Selected,
    hovered: Hovered,
    backdrop: Colour,
}

/// Whether a widget being drawn has its screen's focus, and whether its focus ring shows: only for focus the person
/// steers by keys, as a browser's `:focus-visible`, so a click leaves no ring behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focused {
    /// It has focus, and the person last steered the screen by keys: its ring shows.
    Visible,
    /// It has focus, and the person last steered the screen by the pointer: no ring shows.
    Quiet,
    No,
}

/// Whether a drag of its own screen's, carrying a payload a widget being drawn takes, is over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lit {
    Yes,
    No,
}

/// Whether the pointer is currently over a widget or any descendant within its subtree (for a popup, its anchor).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hovered {
    Yes,
    No,
}

impl<'draws, 'fonts> Draws<'draws, 'fonts> {
    /// Draws into `pieces`, measuring with `measuring`, of a widget that has its screen's focus or not, as `focus` says,
    /// and that a drag it takes is over or not, as `lit` says.
    pub(crate) const fn new(
        pieces: &'draws mut Vec<Piece>,
        measuring: &'draws mut Measuring<'fonts>,
        focus: Focused,
        lit: Lit,
    ) -> Self {
        Self {
            pieces,
            measuring,
            focus,
            lit,
            selected: Selected::Nothing,
            hovered: Hovered::No,
            backdrop: Colour::CLEAR,
        }
    }

    /// It, for a widget whose text its screen's selection holds as `selected` says.
    #[must_use]
    pub(crate) const fn selecting(self, selected: Selected) -> Self {
        Self { selected, ..self }
    }

    /// It, for a widget whose subtree the pointer stands over as `hovered` says.
    #[must_use]
    pub const fn hovering(self, hovered: Hovered) -> Self {
        Self { hovered, ..self }
    }

    /// It, for a widget drawn over the composited ancestor surface colour `backdrop`.
    #[must_use]
    pub const fn with_backdrop(self, backdrop: Colour) -> Self {
        Self { backdrop, ..self }
    }

    /// The composited surface colour of this widget's ancestors behind its own background.
    #[must_use]
    pub const fn backdrop(&self) -> Colour {
        self.backdrop
    }

    /// What part of the widget's text its screen's selection holds, which a text that reads draws beneath it.
    #[must_use]
    pub const fn selected(&self) -> Selected {
        self.selected
    }

    /// Whether the widget has its screen's focus, as a text input shows its caret only while it has, however the
    /// person steered there.
    #[must_use]
    pub const fn focused(&self) -> bool {
        matches!(self.focus, Focused::Visible | Focused::Quiet)
    }

    /// Whether the widget's focus ring shows: it has focus, and the person last steered its screen by keys, as a
    /// browser's `:focus-visible`. A click on a button gives it focus with no ring, and the next key shows it.
    #[must_use]
    pub fn focus_visible(&self) -> bool {
        self.focus == Focused::Visible
    }

    /// Whether a drag of its own screen's is over it carrying a payload it takes, as a target lights up to say a drop
    /// there lands. A drag from another actor is never told of: its target hears nothing until the drop.
    #[must_use]
    pub fn drop_over(&self) -> bool {
        self.lit == Lit::Yes
    }

    /// Whether the pointer is currently over this widget or any descendant within its subtree (matching CSS `:hover`;
    /// for a popup, only its anchor subtree).
    #[must_use]
    pub fn hovered(&self) -> bool {
        self.hovered == Hovered::Yes
    }

    /// Draws `quad` over what was drawn before it.
    pub fn quad(&mut self, quad: Quad) {
        self.pieces.push(Piece::Quad(quad));
    }

    /// Draws `text` over what was drawn before it.
    pub fn text(&mut self, text: TextDraw) {
        self.pieces.push(Piece::Text(text));
    }

    /// Draws `mark` over what was drawn before it.
    pub fn mark(&mut self, mark: MarkDraw) {
        self.pieces.push(Piece::Mark(mark));
    }

    /// Draws an analytical anti-aliased rounded line segment `capsule` over what was drawn before it.
    pub fn capsule(&mut self, capsule: Capsule) {
        self.pieces.push(Piece::Capsule(capsule));
    }

    /// Draws an analytical soft drop shadow behind a rounded box.
    pub fn shadow(&mut self, shadow: ShadowDraw) {
        self.pieces.push(Piece::Shadow(shadow));
    }

    /// The fonts the screen measures text by, as layout measured it: a widget that draws text lays it out as it
    /// measured it.
    pub const fn measuring(&mut self) -> &mut Measuring<'fonts> {
        self.measuring
    }
}

/// One thing a widget draws.
#[derive(Debug, Clone, PartialEq)]
pub enum Piece {
    Quad(Quad),
    Capsule(Capsule),
    Shadow(ShadowDraw),
    Mark(MarkDraw),
    Text(TextDraw),
}

/// An analytical soft rounded-box drop shadow, in its screen's physical pixels, cut to `clip`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowDraw {
    pub rect: Rect2,
    pub clip: Rect2,
    pub colour: Colour,
    pub radius: f32,
    pub blur: f32,
}

/// An analytical anti-aliased rounded line segment from `start` to `end` with half-width `radius`, in its screen's
/// pixels, filled with `colour` and cut to `clip`. When `start == end`, draws a sub-pixel anti-aliased circle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Capsule {
    pub start: Vec2,
    pub end: Vec2,
    pub radius: f32,
    pub colour: Colour,
    pub clip: Rect2,
}

/// A box, in its screen's pixels, filled with `colour` or with a texture tinted by it, rounded at its corners by
/// `radius` pixels, with a line `border_width` pixels wide inside its edge in `border_colour`, and cut to `clip`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quad {
    pub rect: Rect2,
    pub clip: Rect2,
    pub colour: Colour,
    pub border_width: f32,
    pub border_colour: Colour,
    pub radius: f32,
    pub sample: Sample,
}

/// What fills a quad.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sample {
    /// Its colour alone.
    Solid,
    /// The part `uv` of `texture`, from 0 to 1 across and down, its edges kept as `slices` says, tinted by its colour.
    Texture { texture: TextureId, uv: Rect2, slices: Slices },
    /// The part `uv` of the texture its screen makes of the picture `picture`, as `Texture` samples its texture: what
    /// a [`Picture`](crate::widgets::Picture) draws.
    Picture { picture: PictureId, uv: Rect2, slices: Slices },
}

/// How a sampled quad keeps the edges of what it samples: each side's band, `inset` pixels of the quad drawn from
/// `uv` of the texture's width or height, unstretched as the quad grows, its corners unscaled either way, and the middle
/// stretched over what is left. No bands stretch the whole.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Slices {
    pub inset: Edges<f32>,
    pub uv: Edges<f32>,
}

impl Slices {
    /// No bands: the whole is stretched.
    pub const NONE: Self = Self { inset: Edges::all(0.0), uv: Edges::all(0.0) };
}

/// A mark (ADR-0061), drawn from the field its screen has the renderer make of the document `svg`: the field's quad
/// `rect`, in its screen's pixels, at whatever fraction of a pixel it lies, of which `view_box`, from 0 to 1 across and
/// down, is the document's `viewBox` and the rest is cut away; turned by `angle` radians clockwise on the screen about
/// `pivot`; its field reaching from 0 to 1 across `span` texels; filled with `colour`, and cut to `clip`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MarkDraw {
    pub svg: SvgId,
    pub rect: Rect2,
    pub view_box: Rect2,
    pub pivot: Vec2,
    pub angle: f32,
    pub span: f32,
    pub clip: Rect2,
    pub colour: Colour,
}

/// A text, laid out as the renderer lays out [`CreateText`](aethereal_render::text::CreateText): `runs` in `font` at
/// `size` pixels to the em, its lines broken as `wrap` says and set as `align` says, with a rim as `outline` says; its
/// first line's top left at `at`, in its screen's pixels, and cut to `clip`.
#[derive(Debug, Clone, PartialEq)]
pub struct TextDraw {
    pub at: Vec2,
    pub clip: Rect2,
    pub font: Font,
    pub size: f32,
    pub wrap: Wrap,
    pub align: Align,
    pub outline: Outline,
    pub runs: Vec<Run>,
}
