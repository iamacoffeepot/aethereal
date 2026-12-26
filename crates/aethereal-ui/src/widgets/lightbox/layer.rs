//! Controlled modal popup shell, pointer-opaque frame panel, and action button primitives for
//! [`LightboxLayer`](super::LightboxLayer).

use super::state::{LIGHTBOX_ZOOM_EPSILON, LIGHTBOX_ZOOM_STEP_FACTOR, LightboxAction, LightboxFitMode, clamp_zoom};
use crate::input::{Event, Hears, Input, Key, KeyCode, Pointing, Raised, Raises, Raising, Used, is_carry_tag};
use crate::style::Style;
use crate::widget::{Arrange, Axis, Draws, Inside, Laid, Layer, Opens, Side, Stateless, Widget};
use crate::widgets::press::{PRESSES, Press, drop_ring, shade};
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::Colour;
use aethereal_window::Cursor;

/// Keyboard shortcuts active while a [`LightboxLayer`](super::LightboxLayer) modal is open.
pub const LIGHTBOX_MODAL_KEYS: &[&str] = &[
    KeyCode::ArrowLeft.as_str(),
    KeyCode::ArrowRight.as_str(),
    KeyCode::Digit0.as_str(),
    KeyCode::Digit1.as_str(),
    KeyCode::Equal.as_str(),
    KeyCode::Minus.as_str(),
    KeyCode::Numpad0.as_str(),
    KeyCode::Numpad1.as_str(),
    KeyCode::NumpadAdd.as_str(),
    KeyCode::NumpadSubtract.as_str(),
];

/// Controlled modal popup layer primitive driving [`LightboxLayer`](super::LightboxLayer)'s top-layer placement, dimmed scrim,
/// backdrop/Escape dismissal, and modal keyboard shortcuts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightboxLayer<E> {
    pub open: bool,
    pub scrim: Colour,
    pub item_count: u32,
    pub active_index: u32,
    pub zoom: f32,
    pub action: Raises<E>,
}

impl<E: Event> LightboxLayer<E> {
    fn raise_action(&self, action: LightboxAction, input: &mut Input<'_, '_>) {
        if let Raises::Event(event) = self.action {
            input.raise(Raised::data(event, &action));
        }
    }
}

impl<E: Event> Raising for LightboxLayer<E> {
    type Event = E;
}

impl<E: Event> Widget for LightboxLayer<E> {
    type State = Stateless;

    fn carries_tag(&self) -> bool {
        is_carry_tag::<E>()
    }

    fn arrange(&self) -> Arrange {
        let opens = Opens::Pressed { modal: true, inside: Inside::Stays };

        Arrange::Popup(Layer { side: Side::Center, opens })
    }

    fn open(&self, _: &Stateless) -> bool {
        self.open
    }

    fn scrim(&self) -> Option<Colour> {
        Some(self.scrim)
    }

    fn draw(&self, _: &Stateless, _: &Style, _: &Laid, _: &mut Draws<'_, '_>) {}

    fn pointer(&self, _: &Stateless) -> Pointer {
        Pointer::Ignores
    }

    fn modal_hears(&self) -> Hears {
        if self.open {
            Hears::Keys(LIGHTBOX_MODAL_KEYS)
        } else {
            Hears::Keys(&[])
        }
    }

    fn dismissed(&self, _: &mut Stateless, input: &mut Input<'_, '_>) {
        if self.open {
            self.raise_action(LightboxAction::Closed, input);
        }
    }

    fn key(&self, _: &mut Stateless, key: &Key, input: &mut Input<'_, '_>) -> Used {
        let blocked = !self.open || key.held.alt;
        if blocked {
            return Used::Passed;
        }
        match key.key_code() {
            Some(KeyCode::ArrowLeft) => {
                let can_prev = self.item_count > 1 && self.active_index > 0;
                if can_prev {
                    self.raise_action(LightboxAction::Stepped(self.active_index - 1), input);
                }
                Used::Used
            }
            Some(KeyCode::ArrowRight) => {
                let can_next = self.item_count > 1 && self.active_index.saturating_add(1) < self.item_count;
                if can_next {
                    self.raise_action(LightboxAction::Stepped(self.active_index + 1), input);
                }
                Used::Used
            }
            Some(KeyCode::Digit0 | KeyCode::Numpad0) => {
                if !key.repeat {
                    self.raise_action(LightboxAction::FitToggled(LightboxFitMode::Fit), input);
                }
                Used::Used
            }
            Some(KeyCode::Digit1 | KeyCode::Numpad1) => {
                if !key.repeat {
                    self.raise_action(LightboxAction::FitToggled(LightboxFitMode::ActualPixels), input);
                }
                Used::Used
            }
            Some(KeyCode::Equal | KeyCode::NumpadAdd) => {
                let next_zoom = clamp_zoom(self.zoom * LIGHTBOX_ZOOM_STEP_FACTOR);
                let changed = (next_zoom - self.zoom).abs() > LIGHTBOX_ZOOM_EPSILON;
                if changed {
                    self.raise_action(LightboxAction::ZoomChanged(next_zoom), input);
                }
                Used::Used
            }
            Some(KeyCode::Minus | KeyCode::NumpadSubtract) => {
                let next_zoom = clamp_zoom(self.zoom / LIGHTBOX_ZOOM_STEP_FACTOR);
                let changed = (next_zoom - self.zoom).abs() > LIGHTBOX_ZOOM_EPSILON;
                if changed {
                    self.raise_action(LightboxAction::ZoomChanged(next_zoom), input);
                }
                Used::Used
            }
            _ => Used::Passed,
        }
    }
}

/// Pointer-opaque column container for the lightbox modal card so clicks on bar space do not pass through to the
/// backdrop scrim behind it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LightboxFrame;

impl Widget for LightboxFrame {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Flex(Axis::Column)
    }

    fn draw(&self, _: &Stateless, _: &Style, _: &Laid, _: &mut Draws<'_, '_>) {}

    fn pointer(&self, _: &Stateless) -> Pointer {
        Pointer::Blocks(Cursor::Default)
    }
}

/// Restrained action button inside [`LightboxLayer`](super::LightboxLayer)'s top and bottom bars raising a typed
/// [`LightboxAction`] payload.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightboxButton<E> {
    pub action: Raises<E>,
    pub payload: LightboxAction,
    pub disabled: bool,
}

impl<E: Event> LightboxButton<E> {
    fn emit(&self, input: &mut Input<'_, '_>) {
        if let Raises::Event(event) = self.action {
            input.raise(Raised::data(event, &self.payload));
        }
    }
}

impl<E: Event> Raising for LightboxButton<E> {
    type Event = E;
}

impl<E: Event> Widget for LightboxButton<E> {
    type State = Press;

    fn carries_tag(&self) -> bool {
        is_carry_tag::<E>()
    }

    fn arrange(&self) -> Arrange {
        Arrange::Stack
    }

    fn draw(&self, press: &Press, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        if self.disabled {
            drop_ring(style, laid, draws);
            return;
        }
        shade(*press, style, laid, draws);
    }

    fn pointer(&self, _: &Press) -> Pointer {
        if self.disabled {
            Pointer::Blocks(Cursor::Default)
        } else {
            Pointer::Blocks(Cursor::Hand)
        }
    }

    fn focusable(&self) -> bool {
        !self.disabled
    }

    fn hears(&self) -> Hears {
        if self.disabled {
            Hears::Keys(&[])
        } else {
            Hears::Keys(PRESSES)
        }
    }

    fn presses_within(&self) -> bool {
        !self.disabled
    }

    fn pressed(&self, press: &Press) -> bool {
        !self.disabled && press.pressed && press.hovered
    }

    fn draws_hover(&self) -> bool {
        !self.disabled
    }

    fn disabled(&self) -> bool {
        self.disabled
    }

    fn pointed(&self, press: &mut Press, pointing: Pointing, input: &mut Input<'_, '_>) {
        if self.disabled {
            *press = Press::default();
            return;
        }
        let clicked = press.pointed(pointing);
        if clicked {
            self.emit(input);
        }
    }

    fn key(&self, _: &mut Press, key: &Key, input: &mut Input<'_, '_>) -> Used {
        if self.disabled {
            return Used::Passed;
        }
        let presses = PRESSES.contains(&key.code.as_str());
        if !presses {
            return Used::Passed;
        }
        if !key.repeat {
            self.emit(input);
        }

        Used::Used
    }
}
