//! A style made by `style!` starts from its base and sets each property by its shape, a style that takes parameters
//! reads them and hands its base what it calls it with, and a colour written in sRGB is read into the linear light the
//! renderer's colours are in.

use super::{Edges, Gap, Space, Style, rgb, rgba};
use aethereal_render::text::Colour;

aethereal_ui::style! {
    pub panel { padding: 8, gap: 4 }
    pub title: panel { font_size: 24, colour: rgb(232, 217, 160) }
    pub cells { background: "#1c1814" }
}

/// The colours a theme hands its styles.
struct Palette {
    accent: Colour,
    ink: Colour,
}

aethereal_ui::style! {
    pub button(p: &Palette) { padding: 4, background: p.accent }
    pub pressed(p: &Palette, depth: f32): button(p) { colour: p.ink, radius: depth }
    pub framed(p: &Palette): panel { background: p.ink }
}

#[test]
fn a_style_starts_from_its_base_and_sets_each_property_by_its_shape() {
    let expected = Style {
        padding: Edges::all(Space::Pixels(8.0)),
        gap: Gap { rows: Space::Pixels(4.0), columns: Space::Pixels(4.0) },
        font_size: 24.0,
        colour: rgb(232, 217, 160),
        ..Style::default()
    };

    assert_eq!(title(), expected);
    assert_eq!(cells().background, rgba(28, 24, 20, 255));
}

#[test]
fn a_style_reads_its_parameters_and_calls_its_base_with_its_arguments() {
    // Catches a base called without the arguments written for it, an argument handed to the wrong parameter, and a
    // parameterized style that starts from one taking nothing losing that base.
    let palette = Palette { accent: rgb(200, 40, 40), ink: rgb(20, 20, 20) };
    let pressed_by_hand = Style {
        padding: Edges::all(Space::Pixels(4.0)),
        background: palette.accent,
        colour: palette.ink,
        radius: 2.0,
        ..Style::default()
    };

    assert_eq!(pressed(&palette, 2.0), pressed_by_hand);
    assert_eq!(framed(&palette), Style { background: palette.ink, ..panel() });
}

#[test]
fn a_colour_in_srgb_is_read_into_linear_light() {
    let grey = rgb(188, 188, 188).red;

    assert_eq!(rgb(255, 255, 255), Colour::WHITE);
    assert!((grey - 0.5).abs() < 0.005, "sRGB 188 is half the light of white, not {grey}");
}

#[test]
fn contrast_ratio_compositing_and_perceptual_distance_follow_wcag_and_srgb() {
    use super::{composite_over, contrast_ratio, perceptual_distance};
    let black = rgb(0, 0, 0);
    let white = rgb(255, 255, 255);
    assert!((contrast_ratio(black, white) - 21.0).abs() < 0.05);
    assert!((contrast_ratio(black, black) - 1.0).abs() < 0.001);

    let rail = rgb(18, 21, 29);
    let popup = rgb(33, 39, 54);
    assert!(perceptual_distance(rail, rail) < 0.0001);
    assert!(perceptual_distance(rail, popup) > 0.1, "elevated dark popup must separate perceptually from rail");

    let half_white = Colour { alpha: 0.5, ..white };
    let blended = composite_over(half_white, black);
    assert!((blended.alpha - 1.0).abs() < 0.001);
    assert!((blended.red - 0.5).abs() < 0.01);
}

#[test]
fn style_macro_supports_lets_length_spacing_border_and_overflow_shorthands() {
    use super::{Border, Length, Overflow};
    // Catches style! macro regressions in `let` bindings, `fill`, `px(expr)`, `share(expr)`, `xy(x, y)`,
    // `border(width, colour)`, per-side borders, `overflow: Clip`, and `hover_border` / `hover_colour`.
    const HEADER_HEIGHT_PIXELS: f32 = 36.0;

    #[derive(Clone, Copy)]
    struct Tokens {
        rim: Colour,
        accent: Colour,
        ink: Colour,
    }

    crate::style! {
        header(tokens: Tokens) {
            let rim = tokens.rim;
            let accent = tokens.accent;
            width: fill,
            height: px(HEADER_HEIGHT_PIXELS - 1.0),
            max_width: share(0.75),
            padding: xy(12, 4),
            gap: xy(8, 2),
            overflow: Clip,
            border_bottom: border(1, rim),
            hover_border: border(1.5, accent),
            hover_colour: "#ddeeff",
            colour: tokens.ink,
        }

        plain_visible {
            overflow: Visible,
            border: border(2, rgb(10, 20, 30)),
        }
    }

    let tokens = Tokens { rim: rgb(40, 44, 52), accent: rgb(90, 160, 240), ink: rgb(220, 224, 230) };
    let built = header(tokens);

    assert_eq!(built.width, Length::Share(1.0));
    assert_eq!(built.height, Length::Pixels(35.0));
    assert_eq!(built.max_width, Length::Share(0.75));
    assert_eq!(
        built.padding,
        Edges {
            left: Space::Pixels(12.0),
            right: Space::Pixels(12.0),
            top: Space::Pixels(4.0),
            bottom: Space::Pixels(4.0),
        }
    );
    assert_eq!(built.gap, Gap { columns: Space::Pixels(8.0), rows: Space::Pixels(2.0) });
    assert_eq!(built.overflow, Overflow::Clip);
    assert_eq!(built.border, Border::NONE);
    assert_eq!(built.border_bottom, Some(Border::new(1.0, tokens.rim)));
    assert_eq!(built.border_top, None);
    assert_eq!(built.hover_border, Some(Border::new(1.5, tokens.accent)));
    assert_eq!(built.hover_colour, Some(rgba(0xdd, 0xee, 0xff, 0xff)));
    assert!(built.has_border());
    assert!(built.has_hover_style());

    let visible = plain_visible();
    assert_eq!(visible.overflow, Overflow::Visible);
    assert_eq!(visible.border, Border::new(2.0, rgb(10, 20, 30)));

    let paint_only = Style {
        hover_border: Some(Border::new(3.0, tokens.accent)),
        press_border: Some(Border::new(3.0, tokens.rim)),
        hover_colour: Some(tokens.accent),
        press_colour: Some(tokens.rim),
        ..built.clone()
    };
    assert!(built.same_layout(&paint_only), "hover/press border and colour overrides must not invalidate layout");

    let changed_side = Style { border_right: Some(Border::new(1.0, tokens.rim)), ..built.clone() };
    assert!(!built.same_layout(&changed_side), "changing a per-side border width must invalidate layout");

    let changed_overflow = Style { overflow: Overflow::Visible, ..built.clone() };
    assert!(!built.same_layout(&changed_overflow), "changing overflow must invalidate layout");
}

#[test]
fn style_macro_parses_motion_and_transform_properties_without_layout_invalidation() {
    use super::{Length, Motion, Spring, Transition};
    use aethereal_math::Vec2;

    // Catches style! macro parsing regressions for opacity, translate, scale, transform_origin, press_scale, and
    // transition, and verifies none of them invalidate Style::same_layout.
    crate::style! {
        animated_card {
            width: 120,
            height: 64,
            opacity: 0.75,
            translate: xy(4, -8),
            scale: 0.96,
            transform_origin: xy(0.25, 0.75),
            press_scale: 0.98,
            transition: Transition::fast(),
        }

        spring_chip: animated_card {
            press_scale: None,
            transition: Spring::snappy(),
        }
    }

    let card = animated_card();
    assert_eq!(card.opacity, 0.75);
    assert_eq!(card.translate, Vec2::new(4.0, -8.0));
    assert_eq!(card.scale, 0.96);
    assert_eq!(card.transform_origin, Vec2::new(0.25, 0.75));
    assert_eq!(card.press_scale, Some(0.98));
    assert_eq!(card.transition, Motion::Ease(Transition::fast()));

    let chip = spring_chip();
    assert_eq!(chip.press_scale, None);
    assert_eq!(chip.transition, Motion::Spring(Spring::snappy()));

    let plain = Style { width: Length::Pixels(120.0), height: Length::Pixels(64.0), ..Style::default() };
    assert!(plain.same_layout(&card), "motion/transform properties must never invalidate layout");
    assert!(card.same_layout(&chip), "changing transition or press_scale must never invalidate layout");
}
