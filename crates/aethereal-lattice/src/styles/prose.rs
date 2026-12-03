//! [`prose`]: the style set markdown is built with in the palette (ADR-0056: Markdown), so a reply, a note, or a page
//! of documentation reads as every other text of a screen drawn in it.

use crate::palette::{Ink, Palette, Surface};
use aethereal_render::text::Font;
use aethereal_ui::markdown::{Inks, Prose, Syntax, Tint};
use aethereal_ui::{Border, Style};

/// How large markdown's body text is, in logical pixels: a step above the shared monospace body, as a reply is read at
/// length rather than scanned.
pub const PROSE_PIXELS: f32 = 14.0;

/// How large a code block's language label is, in logical pixels: a caption three steps below the body, so it names
/// the code without competing with it.
pub const CODE_LABEL_PIXELS: f32 = 11.0;

/// The style set markdown is built with in `palette`: the library's, with every text in the monospace face, its body
/// at [`PROSE_PIXELS`]; its text and emphasis in the palette's text ink, its code in the median's over an inset
/// surface under a caption of its language in the faint ink at [`CODE_LABEL_PIXELS`], its tables on the palette's sheet and band surfaces, its links in the link's, its rules and quote bars
/// in the divider ink, and highlighted code in the palette's [`syntax`].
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
        code_label: Style {
            font: Font::Mono,
            font_size: CODE_LABEL_PIXELS,
            colour: palette.ink(Ink::Faint),
            ..inks.code_label
        },
        code_divider: Style { background: divider, ..inks.code_divider },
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
        syntax: syntax(palette),
        ..inks
    })
}

/// How highlighted code is set in `palette`, each role in an ink of its own, so it reads on the theme's ground, dark or
/// light: names in the text ink; keywords bold and markup's tags in the second pass's violet; types in the mark's
/// yellow; functions and headings, bold, in the link's blue; macros and attributes, italic, in the third pass's
/// magenta; strings and added lines in lichen; numbers and constants in the warning's orange; comments, italic, and
/// operators in the dim ink; keys and variables, italic, in the label's blue; and removed lines in the error's red.
#[must_use]
pub fn syntax(palette: &Palette) -> Syntax {
    let tint = |ink: Ink| Tint::new(palette.ink(ink));

    Syntax {
        plain: tint(Ink::Text),
        keyword: tint(Ink::Pass2).bold(),
        type_name: tint(Ink::Mark),
        function: tint(Ink::Link),
        macro_name: tint(Ink::Pass3),
        attribute: tint(Ink::Pass3).italic(),
        string: tint(Ink::Lichen),
        number: tint(Ink::Warn),
        constant: tint(Ink::Warn),
        comment: tint(Ink::Dim).italic(),
        operator: tint(Ink::Dim),
        variable: tint(Ink::Label).italic(),
        property: tint(Ink::Label),
        tag: tint(Ink::Pass2),
        heading: tint(Ink::Link).bold(),
        diff_add: tint(Ink::Lichen),
        diff_del: tint(Ink::Error),
    }
}

#[cfg(test)]
mod tests {
    use super::{CODE_LABEL_PIXELS, PROSE_PIXELS, prose};
    use crate::palette::{Ink, Opacity, Palette, Surface, Theme};
    use aethereal_render::text::{Font, Slant, Weight};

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

    #[test]
    fn a_code_blocks_language_label_is_a_quiet_caption_in_each_palettes_faint_ink() {
        // Catches the label left at the library's dark-panel grey, which is unread on Bloom's light ground and off-key
        // on every theme; a label as loud as the code beneath it; and a label in the body's face rather than the code's.
        for theme in [Theme::Lichen, Theme::Slate, Theme::Stone, Theme::Bloom] {
            let palette = Palette::new(theme);
            let built = prose(&palette);
            let label = &built.inks().code_label;
            assert_eq!(label.colour, palette.ink(Ink::Faint), "{theme:?}");
            assert_ne!(label.colour, built.inks().code.colour, "{theme:?}");
            assert_eq!(label.font, Font::Mono, "{theme:?}");
            assert_eq!(label.font_size, CODE_LABEL_PIXELS, "{theme:?}");
            assert!(label.font_size < PROSE_PIXELS, "{theme:?}");
            assert_eq!(built.inks().code_divider.background, palette.ink(Ink::Divider), "{theme:?}");
        }
    }

    #[test]
    fn highlighted_code_takes_its_tints_from_the_palette_on_a_light_and_a_dark_ground() {
        // Catches the syntax left at the library's dark-panel defaults, so code on Bloom's ground is pale and
        // unread; a role read from another ink; and a keyword or comment that loses its weight or slant in the
        // palette's.
        for theme in [Theme::Bloom, Theme::Slate] {
            let palette = Palette::new(theme);
            let prose = prose(&palette);
            let syntax = prose.inks().syntax;
            let inks = [
                (syntax.plain, Ink::Text),
                (syntax.keyword, Ink::Pass2),
                (syntax.type_name, Ink::Mark),
                (syntax.string, Ink::Lichen),
                (syntax.number, Ink::Warn),
                (syntax.comment, Ink::Dim),
                (syntax.diff_add, Ink::Lichen),
                (syntax.diff_del, Ink::Error),
            ];
            for (tint, ink) in inks {
                assert_eq!(tint.colour, palette.ink(ink), "{theme:?} {ink:?}");
            }
            assert_eq!((syntax.keyword.weight, syntax.keyword.slant), (Weight::Bold, Slant::Upright), "{theme:?}");
            assert_eq!((syntax.comment.weight, syntax.comment.slant), (Weight::Regular, Slant::Italic), "{theme:?}");
        }
        let light = prose(&Palette::new(Theme::Bloom)).inks().syntax;
        let dark = prose(&Palette::new(Theme::Slate)).inks().syntax;

        assert_ne!(light.keyword.colour, dark.keyword.colour);
        assert_ne!(light.plain.colour, dark.plain.colour);
    }
}
