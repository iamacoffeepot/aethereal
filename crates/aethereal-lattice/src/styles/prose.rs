//! [`prose`]: the style set markdown is built with in the palette (ADR-0056: Markdown), so a reply, a note, or a page
//! of documentation reads as every other text of a screen drawn in it.

use crate::palette::{Ink, Palette};
use aethereal_render::text::Font;
use aethereal_ui::Style;
use aethereal_ui::markdown::{Inks, Prose};

/// How large markdown's body text is, in logical pixels: a step above the shared monospace body, as a reply is read at
/// length rather than scanned.
pub const PROSE_PIXELS: f32 = 14.0;

/// The style set markdown is built with in `palette`: the library's, with every text in the monospace face, its body
/// at [`PROSE_PIXELS`]; its text in the palette's text ink, its code in the median's, its links in the link's, and its
/// rules and quote bars in the divider ink.
#[must_use]
pub fn prose(palette: &Palette) -> Prose {
    let inks = Inks::default();
    let text = palette.ink(Ink::Text);
    let body = |style: Style| Style { font: Font::Mono, font_size: PROSE_PIXELS, colour: text, ..style };
    let heading = |style: Style| Style { font: Font::Mono, colour: text, ..style };
    let [first, second, third] = inks.headings;
    let code = palette.ink(Ink::Median);
    let divider = palette.ink(Ink::Divider);

    Prose::new(Inks {
        paragraph: body(inks.paragraph),
        headings: [heading(first), heading(second), heading(third)],
        code: Style { colour: code, ..body(inks.code) },
        marker: body(inks.marker),
        head_cell: body(inks.head_cell),
        cell: body(inks.cell),
        rule: Style { background: divider, ..inks.rule },
        quote_bar: Style { background: divider, ..inks.quote_bar },
        inline_code: code,
        link: palette.ink(Ink::Link),
        ..inks
    })
}
