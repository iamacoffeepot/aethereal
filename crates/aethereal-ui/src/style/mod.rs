//! A widget's style, resolved (ADR-0056: Styles are Rust items): every property a style sets, as concrete values.
//! `style!` makes each style a function that starts from one other style, or none, and sets properties over it, and an
//! element names one, or extends one for itself alone; the runtime takes the result as it is: nothing is looked up,
//! cascaded, or inherited here.
//!
//! Sizes are logical pixels. The screen multiplies them by its UI scale as it lays out, so one scale enlarges
//! everything without touching a style.

mod colour;
mod convert;
mod motion;
#[cfg(test)]
mod tests;

pub use colour::{composite_over, contrast_ratio, perceptual_distance, relative_luminance, rgb, rgba};
pub use convert::{Parent, flow};
pub use motion::lerp_f32;
pub use motion::{Cycle, Easing, MAX_SPRING_STEP_SECONDS, Motion, MotionPolicy, Spring, Transition, lerp_colour};

use crate::widgets::Flow;
use aethereal_math::Vec2;
use aethereal_render::text::{Align, Colour, Font, Outline};

/// Every property a widget is styled by: its box, how it lays its children out, where it stands in its parent's grid,
/// how it looks, and its text. Which way a flex container runs is not here: it is the widget, `Row` or `Column`, so a
/// style cannot say otherwise than the element.
#[derive(Debug, Clone, PartialEq)]
pub struct Style {
    pub width: Length,
    pub height: Length,
    pub min_width: Length,
    pub min_height: Length,
    pub max_width: Length,
    pub max_height: Length,
    pub margin: Edges<Length>,
    pub padding: Edges<Space>,
    /// The space between rows, and between columns, of a flex or grid container's children.
    pub gap: Gap,
    /// How much of a flex container's free space this child takes, against its siblings'.
    pub grow: f32,
    /// How much this child gives up when its flex container is short of space, against its siblings'.
    pub shrink: f32,
    /// This child's size along its flex container's axis before it grows or shrinks.
    pub basis: Length,
    /// Whether a flex container's children wrap onto more lines when one is full.
    pub wrap: bool,
    /// How a container shares its free space out along its main axis, a grid's along its rows.
    pub justify_content: Distribute,
    /// How a container's lines share its cross axis, a grid's its columns.
    pub align_content: Distribute,
    /// Where a container sets its children across its cross axis, a grid's in their cells' height.
    pub align_items: Alignment,
    /// Where a grid sets its children in their cells' width.
    pub justify_items: Alignment,
    /// Where this child sets itself across its container's cross axis, over its container's `align_items`.
    pub align_self: SelfAlign,
    /// Where this child sets itself in its grid cell's width, over its grid's `justify_items`.
    pub justify_self: SelfAlign,
    /// A grid's columns, in order.
    pub columns: Vec<Track>,
    /// A grid's rows, in order: rows past them are as tall as their content.
    pub rows: Vec<Track>,
    /// Which of its grid's columns this child stands in.
    pub column: Placed,
    /// Which of its grid's rows this child stands in.
    pub row: Placed,
    /// What fills its box beneath its content: clear for nothing.
    pub background: Colour,
    /// Optional fill drawn in place of `background` while the pointer is over this widget or any descendant (for a
    /// popup, its anchor). `None` leaves hover shading to the widget itself.
    pub hover_background: Option<Colour>,
    /// Optional fill drawn in place of `background` while a main-button press is held on this widget. `None` falls
    /// back to `hover_background` or the widget's own press shading.
    pub press_background: Option<Colour>,
    /// Whether children extending past this box are clipped to its content box.
    pub overflow: Overflow,
    /// A line around its box, inside it: it takes room from the content as padding does.
    pub border: Border,
    /// Optional border along the top edge, overriding `border` on that side when `Some`.
    pub border_top: Option<Border>,
    /// Optional border along the right edge, overriding `border` on that side when `Some`.
    pub border_right: Option<Border>,
    /// Optional border along the bottom edge, overriding `border` on that side when `Some`.
    pub border_bottom: Option<Border>,
    /// Optional border along the left edge, overriding `border` on that side when `Some`.
    pub border_left: Option<Border>,
    /// Optional border drawn while the pointer is over this widget or its subtree.
    pub hover_border: Option<Border>,
    /// Optional border drawn while a main-button press is held on this widget.
    pub press_border: Option<Border>,
    /// How far each corner of its box is rounded, in logical pixels.
    pub radius: f32,
    /// Optional drop shadow cast behind the box: `None` uses the screen's default (no shadow in normal flow, automatic
    /// soft elevation shadow on filled popup and tooltip roots); `Some(Shadow::NONE)` explicitly suppresses shadows.
    pub shadow: Option<Shadow>,
    /// The font its text is laid out in.
    pub font: Font,
    /// The size of its text, in logical pixels to the em.
    pub font_size: f32,
    /// What it draws its content in: its text, a bar's fill, and the tint of an image.
    pub colour: Colour,
    /// Optional content colour drawn in place of `colour` while the pointer is over this widget or an interactive
    /// ancestor covering it.
    pub hover_colour: Option<Colour>,
    /// Optional content colour drawn in place of `colour` while a main-button press is held on this widget or an
    /// interactive ancestor covering it.
    pub press_colour: Option<Colour>,
    /// Where each line of its text is set within its box.
    pub text_align: Align,
    /// Whether its text wraps at spaces to fit its box or stays unbroken on one line.
    pub text_flow: Flow,
    /// A rim around each glyph of its text, or none: it draws outside the glyphs, so the text's box grows by its width.
    pub outline: Outline,
    /// Opacity multiplier cascaded multiplicatively onto this widget and its entire subtree (`0.0..=1.0`, default `1.0`).
    pub opacity: f32,
    /// Visual translation offset applied to this widget and its subtree in logical pixels without re-running layout.
    pub translate: Vec2,
    /// Visual uniform scale factor applied around `transform_origin` without affecting layout or hit-testing.
    pub scale: f32,
    /// Normalized anchor point inside this widget's box (`Vec2::new(0.5, 0.5)` = center) used for visual `scale`.
    pub transform_origin: Vec2,
    /// Optional visual scale multiplier applied while a main-button press is held on this widget (e.g. `Some(0.98)`).
    pub press_scale: Option<f32>,
    /// Declarative timing curve used to animate paint and transform changes on this widget (default [`Motion::Instant`]).
    pub transition: Motion,
}

impl Style {
    /// Whether `self` and `other` lay out identically (ignoring paint- and transform-only properties: `background`,
    /// `border.colour`, `radius`, `shadow`, `colour`, `text_align`, `outline` colour, `opacity`, `translate`, `scale`,
    /// `transform_origin`, `press_scale`, and `transition`).
    #[must_use]
    pub fn same_layout(&self, other: &Self) -> bool {
        let Self {
            width,
            height,
            min_width,
            min_height,
            max_width,
            max_height,
            margin,
            padding,
            gap,
            grow,
            shrink,
            basis,
            wrap,
            justify_content,
            align_content,
            align_items,
            justify_items,
            align_self,
            justify_self,
            columns,
            rows,
            column,
            row,
            overflow,
            background: _,
            hover_background: _,
            press_background: _,
            border: _,
            border_top: _,
            border_right: _,
            border_bottom: _,
            border_left: _,
            hover_border: _,
            press_border: _,
            radius: _,
            shadow: _,
            font,
            font_size,
            colour: _,
            hover_colour: _,
            press_colour: _,
            text_align: _,
            text_flow,
            outline,
            opacity: _,
            translate: _,
            scale: _,
            transform_origin: _,
            press_scale: _,
            transition: _,
        } = self;
        let borders = self.border_edges();
        let other_borders = other.border_edges();

        let outline_width = |rim: Outline| match rim {
            Outline::None => 0.0_f32,
            Outline::Of { width, .. } => width,
        };

        width == &other.width
            && height == &other.height
            && min_width == &other.min_width
            && min_height == &other.min_height
            && max_width == &other.max_width
            && max_height == &other.max_height
            && margin == &other.margin
            && padding == &other.padding
            && gap == &other.gap
            && grow.to_bits() == other.grow.to_bits()
            && shrink.to_bits() == other.shrink.to_bits()
            && basis == &other.basis
            && wrap == &other.wrap
            && justify_content == &other.justify_content
            && align_content == &other.align_content
            && align_items == &other.align_items
            && justify_items == &other.justify_items
            && align_self == &other.align_self
            && justify_self == &other.justify_self
            && columns == &other.columns
            && rows == &other.rows
            && column == &other.column
            && row == &other.row
            && overflow == &other.overflow
            && borders.left.width.to_bits() == other_borders.left.width.to_bits()
            && borders.right.width.to_bits() == other_borders.right.width.to_bits()
            && borders.top.width.to_bits() == other_borders.top.width.to_bits()
            && borders.bottom.width.to_bits() == other_borders.bottom.width.to_bits()
            && font == &other.font
            && font_size.to_bits() == other.font_size.to_bits()
            && text_flow == &other.text_flow
            && outline_width(*outline).to_bits() == outline_width(other.outline).to_bits()
    }

    /// Resolved border on each side, with any per-side `border_*` overriding the uniform `border`.
    #[must_use]
    pub const fn border_edges(&self) -> Edges<Border> {
        let left = match self.border_left {
            Some(border) => border,
            None => self.border,
        };
        let right = match self.border_right {
            Some(border) => border,
            None => self.border,
        };
        let top = match self.border_top {
            Some(border) => border,
            None => self.border,
        };
        let bottom = match self.border_bottom {
            Some(border) => border,
            None => self.border,
        };

        Edges { left, right, top, bottom }
    }

    /// Whether any side of this box has a non-zero border width.
    #[must_use]
    pub fn has_border(&self) -> bool {
        let edges = self.border_edges();

        edges.left.width > 0.0 || edges.right.width > 0.0 || edges.top.width > 0.0 || edges.bottom.width > 0.0
    }

    /// Whether this style specifies any hover-triggered paint override.
    #[must_use]
    pub const fn has_hover_style(&self) -> bool {
        self.hover_background.is_some() || self.hover_border.is_some() || self.hover_colour.is_some()
    }
}

impl Default for Style {
    /// The initial value of every property, as CSS gives it where CSS has one: a box sized by its content, no space
    /// around it, a child that shrinks but does not grow, nothing drawn behind it, and white text in the renderer's
    /// own proportional font at sixteen pixels.
    fn default() -> Self {
        Self {
            width: Length::Auto,
            height: Length::Auto,
            min_width: Length::Auto,
            min_height: Length::Auto,
            max_width: Length::Auto,
            max_height: Length::Auto,
            margin: Edges::all(Length::Pixels(0.0)),
            padding: Edges::all(Space::Pixels(0.0)),
            gap: Gap { rows: Space::Pixels(0.0), columns: Space::Pixels(0.0) },
            grow: 0.0,
            shrink: 1.0,
            basis: Length::Auto,
            wrap: false,
            justify_content: Distribute::Normal,
            align_content: Distribute::Normal,
            align_items: Alignment::Normal,
            justify_items: Alignment::Normal,
            align_self: SelfAlign::Auto,
            justify_self: SelfAlign::Auto,
            columns: Vec::new(),
            rows: Vec::new(),
            column: Placed::Auto,
            row: Placed::Auto,
            overflow: Overflow::Visible,
            background: Colour::CLEAR,
            hover_background: None,
            press_background: None,
            border: Border::NONE,
            border_top: None,
            border_right: None,
            border_bottom: None,
            border_left: None,
            hover_border: None,
            press_border: None,
            radius: 0.0,
            shadow: None,
            font: Font::Sans,
            font_size: 16.0,
            colour: Colour::WHITE,
            hover_colour: None,
            press_colour: None,
            text_align: Align::Left,
            text_flow: Flow::Wraps,
            outline: Outline::None,
            opacity: 1.0,
            translate: Vec2::ZERO,
            scale: 1.0,
            transform_origin: Vec2::new(0.5, 0.5),
            press_scale: None,
            transition: Motion::Instant,
        }
    }
}

/// A size or a margin: worked out by layout, a length, or a share of the parent's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Length {
    Auto,
    /// Logical pixels.
    Pixels(f32),
    /// A share of the parent's content box, from 0 to 1.
    Share(f32),
}

/// A padding or a gap: a length, or a share of the parent's content box's width.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Space {
    /// Logical pixels.
    Pixels(f32),
    /// A share of the parent's content box's width, from 0 to 1.
    Share(f32),
}

/// One value for each side of a box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edges<T> {
    pub left: T,
    pub right: T,
    pub top: T,
    pub bottom: T,
}

impl<T: Copy> Edges<T> {
    /// `value` on every side.
    pub const fn all(value: T) -> Self {
        Self { left: value, right: value, top: value, bottom: value }
    }
}

/// The space between a container's rows of children, and between its columns.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gap {
    pub rows: Space,
    pub columns: Space,
}

/// How a container shares out the space its children leave along an axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Distribute {
    /// The layout's own default: packed at the start, and lines stretched across a flex container.
    Normal,
    Start,
    End,
    Center,
    Stretch,
    SpaceBetween,
    SpaceAround,
    SpaceEvenly,
}

/// Where children are set within the space they are given along an axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alignment {
    /// The layout's own default: stretched, where the child has no size of its own along the axis.
    Normal,
    Start,
    End,
    Center,
    Baseline,
    Stretch,
}

/// Where a child sets itself: as its container says, or its own way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelfAlign {
    Auto,
    Own(Alignment),
}

/// One track of a grid: its columns' or its rows' sizes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Track {
    /// Logical pixels.
    Pixels(f32),
    /// A share of the grid's content box, from 0 to 1.
    Share(f32),
    /// A part of the space the other tracks leave, against the other tracks' parts.
    Fraction(f32),
    /// As wide as its content, within the space there is.
    Auto,
    /// As narrow as its content goes.
    MinContent,
    /// As wide as its content wants.
    MaxContent,
}

/// Which of its grid's columns or rows a child stands in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placed {
    /// The next free cell, one track across.
    Auto,
    /// From the line `line`, counted from 1 at the start, or from -1 at the end, across `span` tracks.
    At { line: i16, span: u16 },
    /// The next free cells, `span` tracks across.
    Span(u16),
}

/// Whether a container's children may draw and receive hits outside its box.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Overflow {
    /// Children are not clipped to this box.
    #[default]
    Visible,
    /// Children are clipped to this box's content area for both drawing and pointer hits.
    Clip,
}

/// A line around a box, inside it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Border {
    /// Logical pixels.
    pub width: f32,
    pub colour: Colour,
}

impl Border {
    /// No border.
    pub const NONE: Self = Self { width: 0.0, colour: Colour::CLEAR };

    /// A border `width` logical pixels wide in `colour`.
    #[must_use]
    pub const fn new(width: f32, colour: Colour) -> Self {
        Self { width, colour }
    }
}

impl Default for Border {
    fn default() -> Self {
        Self::NONE
    }
}

/// Analytical drop shadow cast behind a widget's box, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow {
    /// Horizontal and vertical offset from the widget's box, in logical pixels.
    pub offset: Vec2,
    /// Gaussian blur radius, in logical pixels (`0.0` produces a crisp shadow edge).
    pub blur: f32,
    /// Expansion (positive) or contraction (negative) of the shadow box before blur, in logical pixels.
    pub spread: f32,
    /// Shadow tint and peak opacity.
    pub colour: Colour,
}

impl Shadow {
    /// No shadow; passing `Some(Shadow::NONE)` on a popup or tooltip root suppresses automatic elevation shadows.
    pub const NONE: Self = Self { offset: Vec2::ZERO, blur: 0.0, spread: 0.0, colour: Colour::CLEAR };

    /// Default elevation shadow applied automatically to filled [`Popup`](crate::widgets::Popup) content surfaces.
    pub const POPUP: Self = Self {
        offset: Vec2::new(0.0, 6.0),
        blur: 18.0,
        spread: 0.0,
        colour: Colour { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.44 },
    };

    /// Default elevation shadow applied automatically to filled [`Tooltip`](crate::widgets::Tooltip) content surfaces.
    pub const TOOLTIP: Self = Self {
        offset: Vec2::new(0.0, 4.0),
        blur: 12.0,
        spread: 0.0,
        colour: Colour { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.36 },
    };

    /// Whether this shadow emits any visible pixels.
    #[must_use]
    pub fn is_visible(self) -> bool {
        self.colour.alpha > 0.0 && (self.blur > 0.0 || self.spread != 0.0 || self.offset != Vec2::ZERO)
    }
}

impl Default for Shadow {
    fn default() -> Self {
        Self::NONE
    }
}
