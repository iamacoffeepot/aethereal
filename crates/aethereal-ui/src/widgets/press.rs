//! What a widget pressed like a button keeps and shows: whether the pointer is over it and whether a press on it is
//! held, a click as a press and a release of the main button both on it, and a tint over its box for each and a ring
//! for focus, and for a drag it takes over it. `Button`, `Toggle`, and `Popup` are pressed so.

use crate::input::Pointing;
use crate::style::{Style, composite_over, lerp_colour, relative_luminance};
use crate::widget::{Draws, Laid, Quad, Sample};
use aethereal_data::Plain;
use aethereal_render::text::Colour;
use aethereal_window::Button;

/// The keys that press a widget pressed like a button while it has focus.
use aethereal_window::KeyCode;

pub(super) const PRESSES: &[&str] = &[KeyCode::Enter.as_str(), KeyCode::NumpadEnter.as_str(), KeyCode::Space.as_str()];

/// The tint over a dark widget the pointer is over: a subtle linear-RGB lift (~16% sRGB over dark chrome).
pub(super) const HOVERED: Colour = Colour { red: 1.0, green: 1.0, blue: 1.0, alpha: 0.025 };

/// The tint over a light widget the pointer is over: a subtle warm darkening so hover reads crisply on light surfaces.
const HOVERED_LIGHT: Colour = Colour { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.055 };

/// The tint over a dark widget pressed: a little darker.
const PRESSED: Colour = Colour { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.2 };

/// The tint over a light widget pressed.
const PRESSED_LIGHT: Colour = Colour { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.13 };

/// The ring inside the edge of a dark widget with focus.
pub(super) const RING: Colour = Colour { red: 1.0, green: 1.0, blue: 1.0, alpha: 0.7 };

/// The ring inside the edge of a light widget with focus: dark ink so it never erases a light button's border.
const RING_LIGHT: Colour = Colour { red: 0.04, green: 0.025, blue: 0.035, alpha: 0.45 };

/// How wide the focus ring is on a dark surface, in logical pixels.
pub(super) const RING_WIDTH: f32 = 2.0;

/// How wide the focus ring is on a light surface, in logical pixels.
const RING_WIDTH_LIGHT: f32 = 1.5;

/// High-numbered custom animation slots for hover/press overlay tint crossfades (never colliding with widget slots).
const SHADE_HOVER_SLOT: u16 = 0xFF01;
const SHADE_PRESS_SLOT: u16 = 0xFF02;

/// Whether `surface` is a predominantly opaque light surface (linear luminance >= 0.25) where white overlays would
/// wash out borders and hover contrast.
fn is_light_surface(surface: Colour) -> bool {
    surface.alpha >= 0.5 && relative_luminance(surface) >= 0.25
}

/// Whether the pointer is over a widget pressed like a button, and whether a press of the main button on it is held,
/// wherever the pointer has gone since.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "aether.ui.press")]
pub struct Press {
    pub hovered: bool,
    pub pressed: bool,
}

impl Press {
    /// Takes in `pointing`, and answers whether it ended a click: a release of the main button over the widget after a
    /// press on it. A release elsewhere ends the press without one.
    pub fn pointed(&mut self, pointing: Pointing) -> bool {
        match pointing {
            Pointing::Entered => self.hovered = true,
            Pointing::Left => self.hovered = false,
            Pointing::Down { button: Button::Main, .. } => self.pressed = true,
            Pointing::Up { button: Button::Main, over, .. } => {
                let clicked = self.pressed && over;
                self.pressed = false;
                return clicked;
            }
            Pointing::Moved { .. } | Pointing::Down { .. } | Pointing::Up { .. } => {}
        }

        false
    }

    /// The tint over the widget as it stands: darker while pressed, contrasted on hover, and none otherwise.
    const fn tint(self, light: bool) -> Colour {
        if self.pressed {
            if light {
                PRESSED_LIGHT
            } else {
                PRESSED
            }
        } else if self.hovered {
            if light {
                HOVERED_LIGHT
            } else {
                HOVERED
            }
        } else {
            Colour::CLEAR
        }
    }
}

/// Draws over a widget `laid` and styled `style`, as `press` stands and its focus is: the tint (skipped when
/// `style.hover_background` or `style.press_background` already controls the widget's interactive fill behind its
/// children), and the focus ring, which a drag it takes over it shows as well.
pub fn shade(press: Press, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
    if style.hover_background.is_some() || style.press_background.is_some() {
        ring(style, laid, draws);
        return;
    }
    let radius = style.radius * laid.scale;
    let effective = Press { hovered: press.hovered || draws.hovered(), pressed: press.pressed };
    let surface = composite_over(style.background, draws.backdrop());
    let light = is_light_surface(surface);
    let (tint, keep_layer) = if style.transition.is_instant() {
        let settled = effective.tint(light);
        (settled, settled.alpha > 0.0)
    } else {
        let hover_target = if effective.hovered && !effective.pressed {
            1.0
        } else {
            0.0
        };
        let press_target = if effective.pressed {
            1.0
        } else {
            0.0
        };
        let hover_mix = draws.animate_scalar(SHADE_HOVER_SLOT, hover_target, style.transition).clamp(0.0, 1.0);
        let press_mix = draws.animate_scalar(SHADE_PRESS_SLOT, press_target, style.transition).clamp(0.0, 1.0);
        let hover_colour = if light {
            HOVERED_LIGHT
        } else {
            HOVERED
        };
        let press_colour = if light {
            PRESSED_LIGHT
        } else {
            PRESSED
        };
        let hovered_tint = lerp_colour(Colour::CLEAR, hover_colour, hover_mix);
        let blended = lerp_colour(hovered_tint, press_colour, press_mix);
        (blended, blended.alpha > 0.0 || effective.hovered || effective.pressed)
    };
    if keep_layer {
        draws.quad(Quad {
            rect: laid.rect,
            clip: laid.clip,
            colour: tint,
            border_width: 0.0,
            border_colour: tint,
            radius,
            sample: Sample::Solid,
        });
    }
    ring(style, laid, draws);
}

/// Draws the focus ring inside the edge of a widget `laid` and styled `style`, while it has focus the person steered to
/// by keys ([`Draws::focus_visible`]), or while a drag of its screen's carrying a payload it takes is over it, so a
/// target lights up where a drop would land.
pub fn ring(style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
    ring_shown(style, laid, draws, draws.focus_visible() || draws.drop_over());
}

/// Draws only the drop-target ring inside the edge of a widget `laid` and styled `style` when a compatible drag is
/// over it, suppressing any keyboard focus ring (used by disabled controls).
pub fn drop_ring(style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
    ring_shown(style, laid, draws, draws.drop_over());
}

/// Draws a contrast-adapted ring inside the edge of `laid` when `shows` is true.
fn ring_shown(style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>, shows: bool) {
    if !shows {
        return;
    }
    let surface = composite_over(style.background, draws.backdrop());
    let light = is_light_surface(surface);
    let ring_width = if light {
        RING_WIDTH_LIGHT
    } else {
        RING_WIDTH
    };
    let border_colour = if light {
        RING_LIGHT
    } else {
        RING
    };
    draws.quad(Quad {
        rect: laid.rect,
        clip: laid.clip,
        colour: Colour::CLEAR,
        border_width: ring_width * laid.scale,
        border_colour,
        radius: style.radius * laid.scale,
        sample: Sample::Solid,
    });
}

#[cfg(test)]
mod tests {
    use super::{
        HOVERED, HOVERED_LIGHT, PRESSED, PRESSED_LIGHT, Press, RING, RING_LIGHT, drop_ring, is_light_surface, shade,
    };
    use crate::fonts::{Fonts, Texts};
    use crate::style::Style;
    use crate::widget::{Draws, Focused, Hovered, Laid, Lit, Piece, Span};
    use aethereal_math::{Rect2, Vec2};
    use aethereal_render::text::Colour;

    fn unit_laid() -> Laid {
        let rect = Rect2::from_origin_size(Vec2::ZERO, Vec2::new(64.0, 28.0));
        Laid { rect, content: rect, clip: rect, extent: Vec2::ZERO, bar: Span::WHOLE, scale: 1.0 }
    }

    fn shade_quads(press: Press, style: &Style, backdrop: Colour) -> Vec<(Colour, Colour)> {
        let fonts = Fonts::default();
        let mut texts = Texts::default();
        let mut measuring = fonts.measuring(&mut texts, 1.0);
        let mut pieces = Vec::new();
        let mut draws = Draws::new(&mut pieces, &mut measuring, Focused::Visible, Lit::No)
            .hovering(Hovered::Yes)
            .with_backdrop(backdrop);
        shade(press, style, &unit_laid(), &mut draws);
        pieces
            .into_iter()
            .filter_map(|piece| match piece {
                Piece::Quad(quad) => Some((quad.colour, quad.border_colour)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn light_surface_detection_distinguishes_opaque_light_from_dark_and_transparent() {
        assert!(is_light_surface(Colour::opaque(0.95, 0.92, 0.88)));
        assert!(!is_light_surface(Colour::opaque(0.05, 0.05, 0.06)));
        assert!(!is_light_surface(Colour { red: 1.0, green: 1.0, blue: 1.0, alpha: 0.2 }));
        assert!(!is_light_surface(Colour::CLEAR));
    }

    #[test]
    fn shade_and_ring_composite_over_backdrop_for_clear_and_semitransparent_controls() {
        // Catches transparent or semi-transparent controls ignoring their ancestor surface colour and drawing
        // low-contrast white hover tints and focus rings over light themes.
        let light_backdrop = Colour::opaque(0.95, 0.92, 0.88);
        let dark_backdrop = Colour::opaque(0.05, 0.05, 0.06);
        let clear = Style { background: Colour::CLEAR, ..Style::default() };
        let rest = Press::default();

        assert_eq!(
            shade_quads(rest, &clear, light_backdrop),
            vec![(HOVERED_LIGHT, HOVERED_LIGHT), (Colour::CLEAR, RING_LIGHT)]
        );
        assert_eq!(shade_quads(rest, &clear, dark_backdrop), vec![(HOVERED, HOVERED), (Colour::CLEAR, RING)]);

        let subtle_dark_overlay =
            Style { background: Colour { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.1 }, ..Style::default() };
        assert_eq!(
            shade_quads(rest, &subtle_dark_overlay, light_backdrop),
            vec![(HOVERED_LIGHT, HOVERED_LIGHT), (Colour::CLEAR, RING_LIGHT)],
        );

        let heavy_dark_overlay =
            Style { background: Colour { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.8 }, ..Style::default() };
        assert_eq!(
            shade_quads(rest, &heavy_dark_overlay, light_backdrop),
            vec![(HOVERED, HOVERED), (Colour::CLEAR, RING)],
        );
    }

    #[test]
    fn a_press_shades_over_a_hover_in_the_tint_of_its_ground() {
        // Catches a control held down that still looks only hovered, and one that darkens a light ground as a dark one.
        let clear = Style { background: Colour::CLEAR, ..Style::default() };
        let held = Press { hovered: true, pressed: true };
        let tint = |backdrop| shade_quads(held, &clear, backdrop)[0].0;

        assert_eq!(tint(Colour::opaque(0.95, 0.92, 0.88)), PRESSED_LIGHT);
        assert_eq!(tint(Colour::opaque(0.05, 0.05, 0.06)), PRESSED);
    }

    #[test]
    fn drop_ring_suppresses_focus_ring_but_keeps_drop_highlight() {
        // Catches disabled controls drawing a keyboard focus ring while still needing drop-target feedback when lit.
        let fonts = Fonts::default();
        let mut texts = Texts::default();
        let mut measuring = fonts.measuring(&mut texts, 1.0);
        let style = Style { background: Colour::CLEAR, ..Style::default() };
        let light_backdrop = Colour::opaque(0.95, 0.92, 0.88);

        let mut unlit = Vec::new();
        let mut draws_unlit =
            Draws::new(&mut unlit, &mut measuring, Focused::Visible, Lit::No).with_backdrop(light_backdrop);
        drop_ring(&style, &unit_laid(), &mut draws_unlit);
        assert!(unlit.is_empty());

        let mut lit = Vec::new();
        let mut draws_lit =
            Draws::new(&mut lit, &mut measuring, Focused::Visible, Lit::Yes).with_backdrop(light_backdrop);
        drop_ring(&style, &unit_laid(), &mut draws_lit);
        assert_eq!(lit.len(), 1);
        let Piece::Quad(quad) = &lit[0] else {
            panic!("expected drop ring quad");
        };
        assert_eq!(quad.border_colour, RING_LIGHT);
    }
}
