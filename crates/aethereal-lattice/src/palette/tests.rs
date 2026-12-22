use super::{Ink, Oklch, Opacity, Palette, Surface, Theme, linear};
use aethereal_render::text::Colour;
use aethereal_ui::widgets::SELECTION_STRENGTH;
use aethereal_ui::{contrast_ratio, perceptual_distance, relative_luminance};

/// A role's OKLCH comes out as the owner's palette sheet shows it, so a slipped coefficient, a hue in radians, or a
/// channel left unclamped or unencoded is caught.
#[test]
fn roles_come_out_as_the_palette_sheet_shows_them() {
    let sheet = |theme: Theme, surface: Surface| {
        Oklch { lightness: surface.lightness(theme.ground()), chroma: theme.surface_chroma(), hue: theme.hue() }.srgb()
    };

    // Tripwire: the sheet's hex for lichen grey's text and sheet, slate's raised, and warm stone's dim, which carry the
    // theme's hue and its two chromas; and for the input, mark, and error accents, at the greatest chroma.
    assert_eq!(Ink::Text.oklch(Theme::Lichen).srgb(), [0xda, 0xe4, 0xe2]);
    assert_eq!(sheet(Theme::Lichen, Surface::Sheet), [0x1d, 0x25, 0x23]);
    assert_eq!(sheet(Theme::Slate, Surface::Raised), [0x29, 0x2e, 0x34]);
    assert_eq!(Ink::Dim.oklch(Theme::Stone).srgb(), [0x9d, 0x97, 0x8f]);
    assert_eq!(Ink::Input.oklch(Theme::Slate).srgb(), [0xb6, 0xe4, 0xd0]);
    assert_eq!(Ink::Mark.oklch(Theme::Slate).srgb(), [0xd9, 0xba, 0x70]);
    assert_eq!(Ink::Error.oklch(Theme::Slate).srgb(), [0xd0, 0x64, 0x56]);

    // Tripwire: bloom's warm stone sheet and porcelain raised panel, forged-iron text and dim ink, and its
    // lichen, mark, and error accents deepened for a soft light ground.
    assert_eq!(sheet(Theme::Bloom, Surface::Sheet), [0xe4, 0xde, 0xd7]);
    assert_eq!(sheet(Theme::Bloom, Surface::Raised), [0xfa, 0xf3, 0xec]);
    assert_eq!(Ink::Text.oklch(Theme::Bloom).srgb(), [0x1e, 0x1a, 0x15]);
    assert_eq!(Ink::Dim.oklch(Theme::Bloom).srgb(), [0x55, 0x50, 0x4b]);
    assert_eq!(Ink::Lichen.oklch(Theme::Bloom).srgb(), [0x25, 0x71, 0x58]);
    assert_eq!(Ink::Mark.oklch(Theme::Bloom).srgb(), [0xa4, 0x5f, 0x00]);
    assert_eq!(Ink::Error.oklch(Theme::Bloom).srgb(), [0xac, 0x21, 0x20]);
}

/// A palette hands each role back in linear light at its own place and opacity, so a colour sent as its sRGB
/// fraction, too pale on an sRGB surface, or a role read from its neighbour's place, is caught.
#[test]
fn a_palette_answers_each_role_in_linear_light() {
    let palette = Palette::new(Theme::Lichen);
    let text = palette.ink(Ink::Text);
    let sheet = palette.surface(Surface::Sheet);

    // Tripwire: 0xda is 0.7011019 in linear light, and 0x08, on the straight line, 0.0024282.
    assert!((linear(0xda) - 0.701_101_9).abs() < 1e-6);
    assert!((linear(0x08) - 0.002_428_2).abs() < 1e-6);
    assert_eq!([text.red, text.green, text.blue], [0xda, 0xe4, 0xe2].map(linear));
    assert_eq!([sheet.red, sheet.alpha], [linear(0x1d), 0.96]);
    assert_eq!(palette.surface(Surface::Band).alpha, 0.85);
    assert_eq!(palette.ink(Ink::Error), Palette::new(Theme::Stone).ink(Ink::Error));
    assert_ne!(palette.ink(Ink::Dim), Palette::new(Theme::Stone).ink(Ink::Dim));
}

/// How far apart in CIE lightness two colours stand at least for one to be seen on the other. Lightness, unlike a
/// ratio of luminances, is read evenly by the eye from dark to light: a ratio shrinks near white, where a tint at the
/// widget library's selection strength cannot reach the ratio it reaches on a dark ground, though it is plainly seen.
const SEEN_LIGHTNESS: f32 = 8.0;

/// How far apart text stands at least from the panel it lies on to be read at length: WCAG's enhanced ratio.
const READ_CONTRAST: f32 = 7.0;

/// How far apart a label in a secondary ink stands at least from its panel: WCAG's ratio for body text.
const LABEL_CONTRAST: f32 = 4.5;

/// How far apart an accent, a dot, an edge, or a short status word, stands at least from its panel: WCAG's ratio for
/// what is not body text.
const ACCENT_CONTRAST: f32 = 3.0;

/// The luminance of `colour`'s red, green, and blue, in linear light, with WCAG's flare.
fn luminance(colour: Colour) -> f32 {
    0.0722f32.mul_add(colour.blue, 0.2126f32.mul_add(colour.red, 0.7152 * colour.green)) + 0.05
}

/// How far apart `one` and `other` stand: the ratio of the lighter's luminance to the darker's, whichever is drawn on
/// which, so a dark ink on a light ground reads as a light ink on a dark one does.
fn contrast(one: Colour, other: Colour) -> f32 {
    let (one, other) = (luminance(one), luminance(other));

    one.max(other) / one.min(other)
}

/// The CIE lightness of `colour`, from 0 for black to 100 for white: the cube root of its luminance, a straight line
/// near black.
fn lightness(colour: Colour) -> f32 {
    let luminance = luminance(colour) - 0.05;
    if luminance <= 0.008_856 {
        return 903.3 * luminance;
    }

    116.0f32.mul_add(luminance.cbrt(), -16.0)
}

/// `over` at `alpha` laid on `under`, in linear light, as the renderer blends.
fn laid_on(over: Colour, alpha: f32, under: Colour) -> Colour {
    let mix = |above: f32, below: f32| alpha.mul_add(above, (1.0 - alpha) * below);

    Colour::opaque(mix(over.red, under.red), mix(over.green, under.green), mix(over.blue, under.blue))
}

/// The selection, faded as the widget library fades it, stands apart from the sheet and from the raised band of the
/// owner's lines in every theme, dark or light, so a selection is seen wherever a selectable line lies.
#[test]
fn a_selection_is_seen_on_every_surface_a_selectable_line_lies_on_in_every_theme() {
    // Catches a selection drawn in an ink, or faded so far, that it all but vanishes on one of the surfaces, as a dark
    // ink on the raised band would.
    for theme in Theme::ALL {
        let palette = Palette::new(theme);
        for surface in [Surface::Sheet, Surface::Raised] {
            let under = palette.surface(surface);
            let selected = laid_on(palette.selection(), SELECTION_STRENGTH, under);
            let apart = (lightness(selected) - lightness(under)).abs();

            assert!(apart >= SEEN_LIGHTNESS, "{theme:?} on {surface:?}: {apart}");
        }
    }
}

/// Each ink reads on every panel a control or a text lies on, in every theme, light or dark: the text and the line
/// typed at length, the dim ink as a label, and the accents as a dot, an edge, or a status word, so a light theme
/// left with a dark ground's pale inks, or an accent too faint on white, is caught.
#[test]
fn every_ink_reads_on_every_panel_in_every_theme() {
    let least = [
        (Ink::Text, READ_CONTRAST),
        (Ink::Input, READ_CONTRAST),
        (Ink::Dim, LABEL_CONTRAST),
        (Ink::Lichen, ACCENT_CONTRAST),
        (Ink::Mark, ACCENT_CONTRAST),
        (Ink::Warn, ACCENT_CONTRAST),
        (Ink::Error, ACCENT_CONTRAST),
    ];
    for theme in Theme::ALL {
        let palette = Palette::of(theme, Opacity::Solid);
        for surface in [Surface::Inset, Surface::Sheet, Surface::Raised] {
            for (ink, least) in least {
                let contrast = contrast(palette.ink(ink), palette.surface(surface));

                assert!(contrast >= least, "{theme:?} {ink:?} on {surface:?}: {contrast}");
            }
        }
    }
}

/// A light theme's ladder is laid toward the light: its raised panels lighter than its sheet, and its sheet than the
/// inset controls set into it, as a dark theme's raised panels are lighter than its sheet too; and its text darker than
/// every surface, so a light ground handed a dark ladder, or a ladder inverted, is caught.
#[test]
fn a_light_theme_floats_white_panels_over_its_ground_and_writes_in_dark_ink() {
    let palette = Palette::of(Theme::Bloom, Opacity::Solid);
    let lit = |surface| luminance(palette.surface(surface));

    assert!(lit(Surface::Raised) > lit(Surface::Sheet));
    assert!(lit(Surface::Sheet) > lit(Surface::Inset));
    assert!(lit(Surface::Inset) > lit(Surface::Deepest));
    for surface in Surface::ALL {
        assert!(luminance(palette.ink(Ink::Text)) < lit(surface), "{surface:?}");
    }
}

#[test]
fn surface_opacity_presets_scale_alphas_and_preserve_theme_across_switches() {
    // Catches solid opacity leaving a semi-transparent surface, clear failing to be lighter than translucent, or
    // switching theme/opacity resetting the other setting.
    let translucent = Palette::of(Theme::Slate, Opacity::Translucent);
    let clear = Palette::of(Theme::Slate, Opacity::Clear);
    let solid = Palette::of(Theme::Slate, Opacity::Solid);

    assert_eq!(translucent.surface(Surface::Band).alpha, 0.85);
    assert_eq!(translucent.surface(Surface::Sheet).alpha, 0.96);
    assert!(clear.surface(Surface::Band).alpha < translucent.surface(Surface::Band).alpha);
    assert!(clear.surface(Surface::Sheet).alpha < translucent.surface(Surface::Sheet).alpha);
    for surface in Surface::ALL {
        assert_eq!(solid.surface(surface).alpha, 1.0, "{surface:?} must be opaque under Solid");
    }

    let rethemed = solid.with_theme(Theme::Stone);
    assert_eq!(rethemed.theme(), Theme::Stone);
    assert_eq!(rethemed.opacity(), Opacity::Solid);
    assert_eq!(rethemed.surface(Surface::Band).alpha, 1.0);

    let reopacitied = rethemed.with_opacity(Opacity::Clear);
    assert_eq!(reopacitied.theme(), Theme::Stone);
    assert_eq!(reopacitied.opacity(), Opacity::Clear);
}

#[test]
fn popover_surface_is_always_opaque_and_separates_from_every_base_surface() {
    // Catches popovers/context menus/modals blending into the base chrome beneath them or turning semi-transparent
    // under Translucent/Clear presets across any theme.
    for theme in Theme::ALL {
        for opacity in Opacity::ALL {
            let palette = Palette::of(theme, opacity);
            let popover = palette.surface(Surface::Popover);
            assert_eq!(popover.alpha, 1.0, "{theme:?}/{opacity:?}: Surface::Popover must always be opaque");

            for base in
                [Surface::Deepest, Surface::Hover, Surface::Inset, Surface::Band, Surface::Sheet, Surface::Raised]
            {
                let base_colour = palette.surface(base);
                let fill_delta = perceptual_distance(popover, base_colour);
                let border_delta = perceptual_distance(palette.ink(Ink::Faint), base_colour);
                assert!(
                    fill_delta >= 0.025 || border_delta >= 0.12,
                    "{theme:?}/{opacity:?}: Popover must separate from {base:?} (fill_delta={fill_delta:.3}, border_delta={border_delta:.3})",
                );
            }

            let text_contrast = contrast_ratio(palette.ink(Ink::Text), popover);
            assert!(
                text_contrast >= 4.5,
                "{theme:?}/{opacity:?}: Ink::Text on Surface::Popover contrast {text_contrast:.2} < 4.5",
            );
            let dim_contrast = contrast_ratio(palette.ink(Ink::Dim), popover);
            assert!(
                dim_contrast >= 4.0,
                "{theme:?}/{opacity:?}: Ink::Dim on Surface::Popover contrast {dim_contrast:.2} < 4.0",
            );
            for accent in [Ink::Lichen, Ink::Mark, Ink::Warn, Ink::Error] {
                let accent_contrast = contrast_ratio(palette.ink(accent), popover);
                assert!(
                    accent_contrast >= 3.0,
                    "{theme:?}/{opacity:?}: {accent:?} on Surface::Popover contrast {accent_contrast:.2} < 3.0",
                );
            }
            assert!(
                relative_luminance(popover) != relative_luminance(palette.surface(Surface::Sheet)),
                "{theme:?}/{opacity:?}: Popover must differ in luminance from Sheet",
            );
        }
    }
}
