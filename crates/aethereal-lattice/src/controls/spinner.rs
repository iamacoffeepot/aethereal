//! [`Spinner`]: a self-animating circular loading indicator driven by [`Draws::animate_cycle`].
//!
//! Renders [`Icon::Spinner`] (a 270-degree circular arc) fitted to a fixed non-shrinking square slot sized by
//! [`SpinnerSize`] and tinted by a [`Palette`] role or explicit [`Colour`]. Rotation runs directly on `aethereal-ui`'s
//! targeted animation fast path (`900 ms` per revolution under `MotionPolicy::Full`, static at `0.0` under `Reduced`
//! and `Instant`) with zero actor `Tick` subscription and zero layout reflows.

use crate::icons::Icon;
use crate::palette::{Ink, Palette, Theme};
use aethereal_math::Vec2;
use aethereal_render::text::Colour;
use aethereal_ui::svg::SvgSource;
use aethereal_ui::widgets::{PictureFit, Svg};
use aethereal_ui::{
    Arrange, Composite, Cycle, Draws, Element, Laid, Length, Measuring, Node, Offer, Segment, Stateless, Style, Widget,
};
use core::f32::consts::TAU;
use std::sync::LazyLock;

/// Default full revolution period of a [`Spinner`], in milliseconds.
pub const SPINNER_PERIOD_MILLIS: u32 = 900;

/// Extra-small spinner square side length, in logical pixels.
const SPINNER_XS_PIXELS: f32 = 11.0;

/// Small (default) spinner square side length, in logical pixels.
const SPINNER_SM_PIXELS: f32 = 12.0;

/// Medium spinner square side length, in logical pixels.
const SPINNER_MD_PIXELS: f32 = 16.0;

/// Large spinner square side length, in logical pixels.
const SPINNER_LG_PIXELS: f32 = 24.0;

/// Minimum allowed explicit spinner side length, in logical pixels.
const SPINNER_MIN_PIXELS: f32 = 1.0;

/// Cached default tint colour (`Palette::new(Theme::default()).ink(Ink::Dim)`) so `Spinner::default()` never recomputes
/// OKLCH palette tables on hot `view!` renders.
static DEFAULT_SPINNER_COLOUR: LazyLock<Colour> = LazyLock::new(|| Palette::new(Theme::default()).ink(Ink::Dim));

/// Standard visual sizes for [`Spinner`], in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum SpinnerSize {
    /// Extra-small (`11px`): compact inline chips, triggers, and metadata rows.
    Xs,
    /// Small (`12px`, default): inline loading indicators and busy action buttons.
    #[default]
    Sm,
    /// Medium (`16px`): standalone row loaders and card headers.
    Md,
    /// Large (`24px`): panel-level and empty-state loading indicators.
    Lg,
    /// Explicit square side length in logical pixels (clamped to at least `1.0`, falling back to `Sm` if non-finite).
    Pixels(f32),
}

impl SpinnerSize {
    /// Square side length of this spinner size, in logical pixels.
    #[must_use]
    pub fn pixels(self) -> f32 {
        match self {
            Self::Xs => SPINNER_XS_PIXELS,
            Self::Md => SPINNER_MD_PIXELS,
            Self::Lg => SPINNER_LG_PIXELS,
            Self::Pixels(pixels) if pixels.is_finite() => pixels.max(SPINNER_MIN_PIXELS),
            Self::Sm | Self::Pixels(_) => SPINNER_SM_PIXELS,
        }
    }
}

/// Reusable self-animating loading spinner rendered from [`Icon::Spinner`].
///
/// Defaults to [`SpinnerSize::Sm`] (`12px`), [`Ink::Dim`] of [`Theme::default()`], and [`SPINNER_PERIOD_MILLIS`]
/// (`900` milliseconds per revolution). Passing `period_millis: 0` renders the arc static at angle `0.0` with zero
/// animation ticks.
///
/// When placed in `view!` without `style:`, the spinner lays out as a non-shrinking square matching `size`. When a
/// caller supplies `style:`, outer properties such as margin or alignment are preserved while `Auto` width/height
/// inherit `size` and `colour` tints the mark.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spinner {
    pub size: SpinnerSize,
    pub colour: Colour,
    pub period_millis: u32,
}

impl Default for Spinner {
    fn default() -> Self {
        Self { size: SpinnerSize::Sm, colour: *DEFAULT_SPINNER_COLOUR, period_millis: SPINNER_PERIOD_MILLIS }
    }
}

impl Spinner {
    /// A spinner tinted with [`Ink::Dim`] from `palette` at [`SpinnerSize::Sm`] (`12px`).
    #[must_use]
    pub const fn new(palette: Palette) -> Self {
        Self::in_ink(palette, Ink::Dim)
    }

    /// A spinner tinted with semantic `ink` from `palette` at [`SpinnerSize::Sm`] (`12px`).
    #[must_use]
    pub const fn in_ink(palette: Palette, ink: Ink) -> Self {
        Self { size: SpinnerSize::Sm, colour: palette.ink(ink), period_millis: SPINNER_PERIOD_MILLIS }
    }

    /// A spinner tinted with an explicit RGBA `colour` at [`SpinnerSize::Sm`] (`12px`).
    #[must_use]
    pub const fn with_colour(colour: Colour) -> Self {
        Self { size: SpinnerSize::Sm, colour, period_millis: SPINNER_PERIOD_MILLIS }
    }

    /// Sets this spinner's visual size.
    #[must_use]
    pub const fn size(self, size: SpinnerSize) -> Self {
        Self { size, ..self }
    }

    /// Sets this spinner's tint colour from `palette` and semantic `ink`.
    #[must_use]
    pub const fn ink(self, palette: Palette, ink: Ink) -> Self {
        Self { colour: palette.ink(ink), ..self }
    }

    /// Sets this spinner's explicit RGBA tint colour.
    #[must_use]
    pub const fn colour(self, colour: Colour) -> Self {
        Self { colour, ..self }
    }

    /// Sets this spinner's full revolution period in milliseconds (`0` renders static at angle `0.0`).
    #[must_use]
    pub const fn period_millis(self, period_millis: u32) -> Self {
        Self { period_millis, ..self }
    }

    /// Default non-shrinking square style for this spinner.
    fn default_style(&self) -> Style {
        let pixels = self.size.pixels();

        Style {
            width: Length::Pixels(pixels),
            height: Length::Pixels(pixels),
            colour: self.colour,
            shrink: 0.0,
            ..Style::default()
        }
    }

    /// Merges this spinner's size defaults and colour into a caller-supplied `style`.
    fn resolved_style(&self, mut style: Style) -> Style {
        let pixels = self.size.pixels();
        if style.width == Length::Auto {
            style.width = Length::Pixels(pixels);
        }
        if style.height == Length::Auto {
            style.height = Length::Pixels(pixels);
        }
        style.colour = self.colour;

        style
    }
}

impl Composite for Spinner {}

impl Element for Spinner {
    fn node(self, segment: Segment, children: Vec<Node>) -> Node {
        let style = self.default_style();

        Element::styled(self, segment, style, children)
    }

    fn styled(self, segment: Segment, style: Style, _children: Vec<Node>) -> Node {
        let resolved = self.resolved_style(style);
        let mark = SpinnerMark {
            source: Icon::Spinner.source(),
            size_pixels: self.size.pixels(),
            period_millis: self.period_millis,
        };

        Element::styled(mark, segment, resolved, Vec::new())
    }
}

/// Leaf [`Widget`] drawing a rotating [`Icon::Spinner`] mark via [`Draws::animate_cycle`].
#[derive(Debug, Clone, PartialEq)]
struct SpinnerMark {
    source: SvgSource,
    size_pixels: f32,
    period_millis: u32,
}

impl Widget for SpinnerMark {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn same_layout(&self, other: &Self) -> bool {
        self.source == other.source && self.size_pixels == other.size_pixels
    }

    fn svg_source(&self) -> Option<&SvgSource> {
        Some(&self.source)
    }

    fn measure(&self, _: &Style, measuring: &mut Measuring<'_>, _offer: Offer) -> Vec2 {
        Vec2::splat(self.size_pixels * measuring.scale())
    }

    fn draw(&self, _: &Stateless, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let angle = if self.period_millis == 0 {
            0.0
        } else {
            let cycle = Cycle::new(self.period_millis);
            draws.animate_cycle(cycle).map_or(0.0, |phase| phase * TAU)
        };

        Svg::draw_mark(&self.source, PictureFit::Contain, angle, style, laid, draws);
    }
}

#[cfg(test)]
mod tests {
    use super::{SPINNER_PERIOD_MILLIS, Spinner, SpinnerSize};
    use crate::palette::{Ink, Palette, Theme};
    use crate::styles::margin;
    use aethereal_render::text::Colour;
    use aethereal_ui::{Length, Style};

    #[test]
    fn spinner_size_resolves_standard_steps_and_clamps_invalid_pixel_inputs() {
        // Catches drifted size tokens, zero/negative custom sizes collapsing layout, or NaN/infinity poisoning Taffy.
        assert_eq!(SpinnerSize::default(), SpinnerSize::Sm);
        assert_eq!(SpinnerSize::Xs.pixels(), 11.0);
        assert_eq!(SpinnerSize::Sm.pixels(), 12.0);
        assert_eq!(SpinnerSize::Md.pixels(), 16.0);
        assert_eq!(SpinnerSize::Lg.pixels(), 24.0);
        assert_eq!(SpinnerSize::Pixels(14.0).pixels(), 14.0);
        assert_eq!(SpinnerSize::Pixels(0.0).pixels(), 1.0);
        assert_eq!(SpinnerSize::Pixels(-8.0).pixels(), 1.0);
        assert_eq!(SpinnerSize::Pixels(f32::NAN).pixels(), 12.0);
        assert_eq!(SpinnerSize::Pixels(f32::INFINITY).pixels(), 12.0);
    }

    #[test]
    fn spinner_defaults_and_builders_resolve_theme_ink_and_non_shrinking_square_style() {
        // Catches default theme/ink drift, builders dropping size/colour/period settings, or default style allowing
        // flex rows to squash the spinner out of its square box.
        let default_palette = Palette::new(Theme::default());
        let default_spinner = Spinner::default();
        assert_eq!(default_spinner.size, SpinnerSize::Sm);
        assert_eq!(default_spinner.colour, default_palette.ink(Ink::Dim));
        assert_eq!(default_spinner.period_millis, SPINNER_PERIOD_MILLIS);

        let default_style = default_spinner.default_style();
        assert_eq!(default_style.width, Length::Pixels(12.0));
        assert_eq!(default_style.height, Length::Pixels(12.0));
        assert_eq!(default_style.shrink, 0.0);
        assert_eq!(default_style.colour, default_palette.ink(Ink::Dim));

        let bloom = Palette::new(Theme::Bloom);
        let accent = Spinner::new(bloom).ink(bloom, Ink::Lichen).size(SpinnerSize::Md).period_millis(600);
        assert_eq!(accent.colour, bloom.ink(Ink::Lichen));
        assert_eq!(accent.size, SpinnerSize::Md);
        assert_eq!(accent.period_millis, 600);

        let custom = Colour { red: 0.4, green: 0.6, blue: 0.8, alpha: 1.0 };
        let with_custom = Spinner::with_colour(custom).size(SpinnerSize::Xs);
        assert_eq!(with_custom.colour, custom);
        assert_eq!(with_custom.default_style().width, Length::Pixels(11.0));

        let caller_style = Style { margin: margin(4.0, 0.0, 0.0, 0.0), ..Style::default() };
        let merged = with_custom.resolved_style(caller_style);
        assert_eq!(merged.margin, margin(4.0, 0.0, 0.0, 0.0));
        assert_eq!(merged.width, Length::Pixels(11.0));
        assert_eq!(merged.height, Length::Pixels(11.0));
        assert_eq!(merged.colour, custom);

        let explicit_box = Style { width: Length::Pixels(20.0), height: Length::Pixels(20.0), ..Style::default() };
        let preserved = with_custom.resolved_style(explicit_box);
        assert_eq!(preserved.width, Length::Pixels(20.0));
        assert_eq!(preserved.height, Length::Pixels(20.0));
        assert_eq!(preserved.colour, custom);
    }
}
