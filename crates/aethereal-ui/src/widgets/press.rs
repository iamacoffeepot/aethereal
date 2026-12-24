//! What a widget pressed like a button keeps and shows: whether the pointer is over it and whether a press on it is
//! held, a click as a press and a release of the main button both on it, and a tint over its box for each and a ring
//! for focus, and for a drag it takes over it. `Button`, `Toggle`, and `Popup` are pressed so.

use crate::input::Pointing;
use crate::style::Style;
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

/// Whether `bg` is an opaque light surface (linear luminance >= 0.25) where white overlays would erase borders.
fn is_light_surface(bg: Colour) -> bool {
    bg.alpha >= 0.5 && 0.0722_f32.mul_add(bg.blue, 0.2126_f32.mul_add(bg.red, 0.7152 * bg.green)) >= 0.25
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
    let tint = effective.tint(is_light_surface(style.background));
    let tinted = tint.alpha > 0.0;
    if tinted {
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
    let focused = draws.focus_visible();
    let lit = draws.drop_over();
    let shows = focused || lit;
    if !shows {
        return;
    }
    let light = is_light_surface(style.background);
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
    use super::{HOVERED, HOVERED_LIGHT, PRESSED, PRESSED_LIGHT, Press, is_light_surface};
    use aethereal_render::text::Colour;

    #[test]
    fn light_surface_detection_distinguishes_opaque_light_from_dark_and_transparent() {
        assert!(is_light_surface(Colour::opaque(0.95, 0.92, 0.88)));
        assert!(!is_light_surface(Colour::opaque(0.05, 0.05, 0.06)));
        assert!(!is_light_surface(Colour { red: 1.0, green: 1.0, blue: 1.0, alpha: 0.2 }));
        assert!(!is_light_surface(Colour::CLEAR));
    }

    #[test]
    fn press_tint_adapts_hover_and_press_overlays_to_surface_luminance() {
        let hovered = Press { hovered: true, pressed: false };
        let pressed = Press { hovered: true, pressed: true };
        assert_eq!(hovered.tint(false), HOVERED);
        assert_eq!(hovered.tint(true), HOVERED_LIGHT);
        assert_eq!(pressed.tint(false), PRESSED);
        assert_eq!(pressed.tint(true), PRESSED_LIGHT);
    }
}
