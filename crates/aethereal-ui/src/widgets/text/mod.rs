//! `Text`: a string in its style's font, size, and colour, wrapped to the width it is given (ADR-0056: Consequences).
//!
//! It measures with its font's metrics, as the renderer lays it out, and draws in exactly the box it measured: a text
//! that fits unbroken is made unwrapped, and one that does not is made to wrap at its measured width, its widest line,
//! so its lines break where they were measured to. A word too long to break measures wider than the width offered; such
//! a text wraps at the offered width, and its box cuts the word. A rim around its glyphs draws outside them, so its box
//! is padded by the rim's width on every side.
//!
//! Its text is shown, and selected within a scroll that selects every text (ADR-0056: Copy and paste).

pub(super) mod read;
#[cfg(test)]
mod tests;

use super::rich::Flow;
use crate::fonts::{Measuring, Unmeasured};
use crate::style::Style;
use crate::widget::{Arrange, Draws, Laid, Offer, Offered, Reads, Stateless, TextDraw, Widget};
use aethereal_data::{Rope, Str};
use aethereal_math::Vec2;
use aethereal_render::text::{Align, Measured, Outline, Run, Wrap};

/// A string, drawn in its style's font, size, and colour.
///
/// Its string is a [`Str`] (ADR-0062), which its runs share as it is laid out, measured, and drawn: a literal or a
/// short readout is never copied to the heap, and longer text is copied once, where it is made. A borrowed `&str` is
/// not taken, so text made at runtime is made a `Str` where it is made, not copied again behind a borrow:
///
/// ```
/// use aethereal_ui::Str;
/// use aethereal_ui::widgets::Text;
///
/// let gold = 42;
/// let _ = Text::new(Str::from_static("Hide chat"));
/// let _ = Text::new(Str::from_args(format_args!("Gold: {gold}")));
/// ```
///
/// ```compile_fail
/// use aethereal_ui::widgets::Text;
///
/// let label = String::from("HIDE CHAT").to_lowercase();
/// let _ = Text::new(&label);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Text {
    pub text: Str,
}

impl Text {
    /// The string `text`.
    #[must_use]
    pub const fn new(text: Str) -> Self {
        Self { text }
    }

    /// Its runs: the string in the style's colour, sharing its storage.
    #[must_use]
    pub fn runs(&self, style: &Style) -> [Run; 1] {
        [Run::new(self.text.clone(), style.colour)]
    }

    /// Its box, as `measuring` lays it out at its style's size within `width` pixels, with the wrap it is made with
    /// to be drawn in that box.
    pub(super) fn fitted(
        &self,
        style: &Style,
        measuring: &mut Measuring<'_>,
        width: Width,
    ) -> Result<(Measured, Wrap), Unmeasured> {
        fitted(&self.runs(style), style, measuring, width, style.text_flow)
    }
}

/// The box of `runs`, as `measuring` lays them out at `style`'s size within `width` pixels, with the wrap they are made
/// with to be drawn in that box.
pub fn fitted(
    runs: &[Run],
    style: &Style,
    measuring: &mut Measuring<'_>,
    width: Width,
    flow: Flow,
) -> Result<(Measured, Wrap), Unmeasured> {
    let size = style.font_size * measuring.scale();
    let mut measured = |wrap| measuring.text(style.font, size, runs, wrap);
    if flow == Flow::Unbroken {
        return measured(Wrap::None).map(|unbroken| (unbroken, Wrap::None));
    }
    let wrap_for = |width| match flow {
        Flow::Wraps => Wrap::At { width },
        Flow::BreakWord => Wrap::BreakWord { width },
        Flow::Ellipsis => Wrap::Ellipsis { width },
        Flow::MiddleEllipsis => Wrap::MiddleEllipsis { width },
        Flow::Unbroken => Wrap::None,
    };
    let ellipsized = matches!(flow, Flow::Ellipsis | Flow::MiddleEllipsis);
    let most = match width {
        Width::Unbounded => return measured(Wrap::None).map(|unbroken| (unbroken, Wrap::None)),
        Width::Narrowest => {
            let narrowest = measured(wrap_for(f32::MIN_POSITIVE))?;
            return Ok((narrowest, wrap_for(narrowest.width.max(f32::MIN_POSITIVE))));
        }
        Width::Within(most) => most.max(0.0),
    };
    let unbroken = measured(Wrap::None)?;
    let fits = unbroken.width <= most && (!ellipsized || unbroken.lines == 1);
    if fits {
        return Ok((unbroken, Wrap::None));
    }
    let offered = most.max(f32::MIN_POSITIVE);
    let wrapped = measured(wrap_for(offered))?;
    let wrap = if ellipsized || wrapped.width > offered {
        offered
    } else {
        wrapped.width.max(f32::MIN_POSITIVE)
    };

    Ok((wrapped, wrap_for(wrap)))
}

/// The width a text is laid out within.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Width {
    /// As wide as it wants: its lines broken only where it breaks them.
    Unbounded,
    /// As narrow as it goes: its widest word.
    Narrowest,
    /// Up to this many pixels.
    Within(f32),
}

/// How wide a text's rim is, in pixels at `scale`: none for a text with no rim.
pub fn rim(style: &Style, scale: f32) -> f32 {
    match style.outline {
        Outline::None => 0.0,
        Outline::Of { width, .. } => width * scale,
    }
}

impl Widget for Text {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn measure(&self, style: &Style, measuring: &mut Measuring<'_>, offer: Offer) -> Vec2 {
        let pad = rim(style, measuring.scale()) * 2.0;
        let width = match offer.width {
            Offered::Exactly(width) | Offered::AtMost(width) => Width::Within(width - pad),
            Offered::MinContent => Width::Narrowest,
            Offered::MaxContent => Width::Unbounded,
        };
        let Ok((measured, _)) = self.fitted(style, measuring, width) else {
            return Vec2::ZERO;
        };

        Vec2::new((measured.width + pad).ceil(), (measured.height + pad).ceil())
    }

    /// One line of it, as tall as its font's line at its size, within its rim: nothing before its font's metrics come.
    fn least(&self, style: &Style, measuring: &mut Measuring<'_>) -> Vec2 {
        let scale = measuring.scale();
        let pad = rim(style, scale) * 2.0;
        let Ok(line) = measuring.line(style.font, style.font_size * scale) else {
            return Vec2::ZERO;
        };

        Vec2::new(0.0, (line + pad).ceil())
    }

    /// The part of it its screen's selection holds, beneath it, then it.
    fn draw(&self, _: &Stateless, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let runs = self.runs(style);
        read::highlight(&runs, style.text_flow, (style, laid), draws);
        let pad = rim(style, laid.scale);
        let width = pad.mul_add(-2.0, laid.content.width());
        let Ok((measured, wrap)) = self.fitted(style, draws.measuring(), Width::Within(width)) else {
            return;
        };
        let set = wrap.width().unwrap_or(measured.width);
        let shift = match style.text_align {
            Align::Left => 0.0,
            Align::Centre => (width - set) / 2.0,
            Align::Right => width - set,
        };
        draws.text(TextDraw {
            at: laid.content.min + Vec2::new(pad + shift, pad),
            clip: laid.clip.intersection(laid.content),
            font: style.font,
            size: style.font_size * laid.scale,
            wrap,
            align: style.text_align,
            outline: scaled(style.outline, laid.scale),
            runs: Vec::from(runs),
        });
    }

    fn reads(&self) -> Reads {
        Reads::Shown
    }

    fn read(&self) -> String {
        String::from(self.text.as_str())
    }

    fn boundary(&self, at: Vec2, style: &Style, laid: &Laid, measuring: &mut Measuring<'_>) -> u32 {
        read::boundary(&self.runs(style), style.text_flow, at, (style, laid), measuring)
    }
}

/// `outline`, its width at `scale`.
pub fn scaled(outline: Outline, scale: f32) -> Outline {
    match outline {
        Outline::None => Outline::None,
        Outline::Of { width, colour } => Outline::Of { width: width * scale, colour },
    }
}

/// Chunked retained text ([`Rope`], ADR-0062), drawn in its style's font, size, and colour without flattening.
///
/// Each frozen chunk in `text` becomes a [`Run`] sharing its `Arc<str>` storage directly, so raw streaming replies,
/// logs, and large multi-line views pass a `Rope` into `view!` in O(1) without calling `Str::copy_str`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RopeText {
    pub text: Rope,
}

impl RopeText {
    /// The chunked text `text`.
    #[must_use]
    pub const fn new(text: Rope) -> Self {
        Self { text }
    }

    /// Its runs: one run per chunk in the style's colour, sharing every frozen chunk's storage with zero flatten.
    #[must_use]
    pub fn runs(&self, style: &Style) -> Vec<Run> {
        self.text.strs().map(|chunk| Run::new(chunk, style.colour)).collect()
    }
}

impl Widget for RopeText {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn measure(&self, style: &Style, measuring: &mut Measuring<'_>, offer: Offer) -> Vec2 {
        let pad = rim(style, measuring.scale()) * 2.0;
        let width = match offer.width {
            Offered::Exactly(width) | Offered::AtMost(width) => Width::Within(width - pad),
            Offered::MinContent => Width::Narrowest,
            Offered::MaxContent => Width::Unbounded,
        };
        let runs = self.runs(style);
        let Ok((measured, _)) = fitted(&runs, style, measuring, width, style.text_flow) else {
            return Vec2::ZERO;
        };

        Vec2::new((measured.width + pad).ceil(), (measured.height + pad).ceil())
    }

    fn least(&self, style: &Style, measuring: &mut Measuring<'_>) -> Vec2 {
        let scale = measuring.scale();
        let pad = rim(style, scale) * 2.0;
        let Ok(line) = measuring.line(style.font, style.font_size * scale) else {
            return Vec2::ZERO;
        };

        Vec2::new(0.0, (line + pad).ceil())
    }

    fn draw(&self, _: &Stateless, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        let runs = self.runs(style);
        read::highlight(&runs, style.text_flow, (style, laid), draws);
        let pad = rim(style, laid.scale);
        let width = pad.mul_add(-2.0, laid.content.width());
        let Ok((measured, wrap)) = fitted(&runs, style, draws.measuring(), Width::Within(width), style.text_flow)
        else {
            return;
        };
        let set = wrap.width().unwrap_or(measured.width);
        let shift = match style.text_align {
            Align::Left => 0.0,
            Align::Centre => (width - set) / 2.0,
            Align::Right => width - set,
        };
        draws.text(TextDraw {
            at: laid.content.min + Vec2::new(pad + shift, pad),
            clip: laid.clip.intersection(laid.content),
            font: style.font,
            size: style.font_size * laid.scale,
            wrap,
            align: style.text_align,
            outline: scaled(style.outline, laid.scale),
            runs,
        });
    }

    fn reads(&self) -> Reads {
        Reads::Shown
    }

    fn read(&self) -> String {
        self.text.to_string()
    }
}
