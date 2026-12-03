//! [`prose`]: the style set markdown is built with in the palette (ADR-0056: Markdown), so a reply, a note, or a page
//! of documentation reads as every other text of a screen drawn in it.

use crate::palette::{Ink, Palette, Surface};
use aethereal_render::text::Font;
use aethereal_ui::markdown::{Inks, Prose};
use aethereal_ui::{Border, Style};

/// How large markdown's body text is, in logical pixels: a step above the shared monospace body, as a reply is read at
/// length rather than scanned.
pub const PROSE_PIXELS: f32 = 14.0;

/// The style set markdown is built with in `palette`: the library's, with every text in the monospace face, its body
/// at [`PROSE_PIXELS`]; its text and emphasis in the palette's text ink, its code in the median's over an inset
/// surface, its tables on the palette's sheet and band surfaces, its links in the link's, and its rules and quote
/// bars in the divider ink.
#[must_use]
pub fn prose(palette: &Palette) -> Prose {
    let inks = Inks::default();
    let text = palette.ink(Ink::Text);
    let body = |style: Style| Style { font: Font::Mono, font_size: PROSE_PIXELS, colour: text, ..style };
    let heading = |style: Style| Style { font: Font::Mono, colour: text, ..style };
    let [first, second, third] = inks.headings;
    let code = palette.ink(Ink::Median);
    let divider = palette.ink(Ink::Divider);
    let inset = palette.surface(Surface::Inset);
    let band = palette.surface(Surface::Band);
    let sheet = palette.surface(Surface::Sheet);

    Prose::new(Inks {
        paragraph: body(inks.paragraph),
        headings: [heading(first), heading(second), heading(third)],
        code_panel: Style { background: inset, border: Border { width: 1.0, colour: divider }, ..inks.code_panel },
        code: Style { colour: code, ..body(inks.code) },
        marker: Style { shrink: 0.0, ..body(inks.marker) },
        table: Style { background: divider, border: Border { width: 1.0, colour: divider }, ..inks.table },
        head_cell: Style { background: band, ..body(inks.head_cell) },
        cell: Style { background: sheet, ..body(inks.cell) },
        rule: Style { background: divider, ..inks.rule },
        quote_bar: Style { background: divider, ..inks.quote_bar },
        strong: text,
        emphasis: text,
        inline_code: code,
        link: palette.ink(Ink::Link),
        ..inks
    })
}

#[cfg(test)]
mod tests {
    use super::prose;
    use crate::palette::{Ink, Opacity, Palette, Surface, Theme};

    #[test]
    fn prose_derives_emphasis_and_surfaces_from_light_and_dark_palettes() {
        for theme in [Theme::Slate, Theme::Bloom] {
            let palette = Palette::of(theme, Opacity::Solid);
            let built = prose(&palette);
            let inks = built.inks();
            assert_eq!(inks.strong, palette.ink(Ink::Text));
            assert_eq!(inks.emphasis, palette.ink(Ink::Text));
            assert_eq!(inks.code_panel.background, palette.surface(Surface::Inset));
            assert_eq!(inks.head_cell.background, palette.surface(Surface::Band));
            assert_eq!(inks.cell.background, palette.surface(Surface::Sheet));
        }
    }
}
