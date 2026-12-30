//! `Modal`: a controlled blocking modal layer (ADR-0056: Popups draw in one top layer per screen).
//!
//! When `open` is `true`, its children stand centered in the screen's top layer over a full-viewport non-hovering
//! modal scrim (`SCRIM_LAYER` + `Slot::Backdrop`), blocking pointer clicks and wheel scrolling behind it, trapping
//! `Tab` focus within its children, and raising `dismiss` when the user clicks the dimmed backdrop or presses
//! `Escape`.
//!
//! Unlike [`Popup`](super::Popup), `Modal` has no inline trigger anchor: every child starting at `Segment::Place(0)`
//! is modal content, so callers mount their dialog card directly without fabricating a placeholder anchor node.

use crate::input::{DefaultWith, Event, Input, Raised, Raises, Raising, is_carry_tag};
use crate::style::Style;
use crate::widget::{Arrange, Draws, Inside, Laid, Layer, Opens, Side, Stateless, Widget};
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::Colour;

/// Controlled blocking modal layer that centers its children over a non-hovering full-viewport scrim.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Modal<E> {
    pub open: bool,
    pub scrim: Colour,
    pub dismiss: Raises<E>,
}

impl<E> Modal<E> {
    /// Creates a controlled modal layer with open state `open` and backdrop tint `scrim`.
    #[must_use]
    pub const fn new(open: bool, scrim: Colour) -> Self {
        Self { open, scrim, dismiss: Raises::Nothing }
    }

    /// Sets the event raised when the user dismisses the modal via outside-scrim click or `Escape`.
    #[must_use]
    pub fn dismiss(self, event: E) -> Self {
        Self { dismiss: Raises::Event(event), ..self }
    }
}

impl<E> Default for Modal<E> {
    fn default() -> Self {
        Self { open: false, scrim: Colour::CLEAR, dismiss: Raises::Nothing }
    }
}

impl<E: Event> DefaultWith<E> for Modal<E> {
    fn default_with(_: E) -> Self {
        Self::default()
    }
}

impl<E: Event> Raising for Modal<E> {
    type Event = E;
}

impl<E: Event> Widget for Modal<E> {
    type State = Stateless;

    fn carries_tag(&self) -> bool {
        is_carry_tag::<E>()
    }

    fn arrange(&self) -> Arrange {
        let opens = Opens::Pressed { modal: true, inside: Inside::Stays };

        Arrange::Popup(Layer { side: Side::Center, opens })
    }

    fn anchored(&self) -> bool {
        false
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

    fn dismissed(&self, _: &mut Stateless, input: &mut Input<'_, '_>) {
        if self.open {
            if let Raises::Event(event) = self.dismiss {
                input.raise(Raised::Event(event));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Modal;
    use crate::input::{DefaultWith, Raises};
    use crate::screen::Screen;
    use crate::style::{Length, MotionPolicy, Style, rgb, rgba};
    use crate::table::Focus;
    use crate::tree::{KeyPath, Node, Segment, Tree};
    use crate::widget::Stand;
    use crate::widgets::{Button, Column, Scroll, Scrolling, Stack, Text};
    use crate::{SandboxAction, SandboxInput};
    use aethereal_actor::{ProtocolRef, SeatNumber, Seated, Time};
    use aethereal_data::{ActorId, Budget, KindId, Str, from_bytes};
    use aethereal_math::Vec2;
    use aethereal_render::draw_list::Pointer;
    use aethereal_render::font::Font as FontFile;
    use aethereal_render::text::{Face, Font};
    use aethereal_window::{Cursor, Hearer};

    const MONO_FONT_BYTES: &[u8] = include_bytes!("../../../aethereal-render/fonts/IBMPlexMono-Regular.ttf");

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum TestEvent {
        BackgroundClicked,
        ModalButtonClicked,
        ModalDismissed,
    }

    fn make_screen(width: u32, height: u32) -> Screen {
        let mut screen = Screen::new_for_test(width, height);
        screen.set_motion_policy(MotionPolicy::Instant);
        let Ok(font) = FontFile::read(MONO_FONT_BYTES) else {
            panic!("bundled monospace font reads");
        };
        let metrics = font.metrics().clone();
        screen.metrics_read(Face::regular(Font::Sans), metrics.clone(), Vec::new());
        screen.metrics_read(Face::regular(Font::Mono), metrics, Vec::new());

        screen
    }

    fn synthetic_hearer() -> ProtocolRef<Hearer> {
        ProtocolRef::found(Seated { id: ActorId::new(1), seat: SeatNumber::new(1) })
    }

    fn settle(screen: &mut Screen, next_texture_id: &mut u64, build: impl Fn() -> Tree) {
        for _ in 0..4 {
            let prepared = screen.prepare(build(), &[]);
            let (requested, _) = screen.answer_test_orders(&prepared.orders, next_texture_id);
            if requested == 0 {
                break;
            }
        }
    }

    fn scroll_offset_pixels(screen: &Screen, path: &KeyPath) -> f32 {
        let Some(bytes) = screen.table().held(path, KindId::of::<Scrolling>()) else {
            return 0.0;
        };
        let Ok(scrolling) = from_bytes::<Scrolling>(bytes, &mut Budget::new(1024)) else {
            return 0.0;
        };
        match scrolling.stand {
            Stand::At(anchor) => anchor.into,
            Stand::Unplaced | Stand::Item(0) => 0.0,
            Stand::Item(item) => f32::from(u16::try_from(item).unwrap_or(u16::MAX)) * 60.0,
            Stand::Share(share) => share * 1000.0,
            Stand::End { start } => start.into,
        }
    }

    fn build_tree(open: bool) -> Tree {
        let bg_btn = Node::new(
            Segment::Place(0),
            Button::new(TestEvent::BackgroundClicked),
            Style {
                width: Length::Pixels(120.0),
                height: Length::Pixels(40.0),
                background: rgb(40, 44, 52),
                ..Style::default()
            },
            vec![Node::new(Segment::Place(0), Text::new(Str::from_static("Bg")), Style::default(), Vec::new())],
        )
        .with_name("bg_btn");

        let scroll_content = Node::new(
            Segment::Place(0),
            Column,
            Style { width: Length::Pixels(200.0), height: Length::Pixels(1200.0), ..Style::default() },
            Vec::new(),
        );
        let bg_scroll = Node::new(
            Segment::Place(1),
            Scroll::down(),
            Style { width: Length::Pixels(200.0), height: Length::Pixels(200.0), ..Style::default() },
            vec![scroll_content],
        );
        let base_col = Node::new(
            Segment::Place(0),
            Column,
            Style {
                width: Length::Share(1.0),
                height: Length::Share(1.0),
                background: rgb(18, 20, 24),
                ..Style::default()
            },
            vec![bg_btn, bg_scroll],
        );

        let modal_btn_a = Node::new(
            Segment::Place(0),
            Button::new(TestEvent::ModalButtonClicked),
            Style {
                width: Length::Pixels(120.0),
                height: Length::Pixels(32.0),
                background: rgb(56, 62, 72),
                ..Style::default()
            },
            vec![Node::new(Segment::Place(0), Text::new(Str::from_static("Action A")), Style::default(), Vec::new())],
        )
        .with_name("modal_btn_a");
        let modal_btn_b = Node::new(
            Segment::Place(1),
            Button::new(TestEvent::ModalButtonClicked),
            Style {
                width: Length::Pixels(120.0),
                height: Length::Pixels(32.0),
                background: rgb(56, 62, 72),
                ..Style::default()
            },
            vec![Node::new(Segment::Place(0), Text::new(Str::from_static("Action B")), Style::default(), Vec::new())],
        )
        .with_name("modal_btn_b");
        let modal_card = Node::new(
            Segment::Place(0),
            Column,
            Style {
                width: Length::Pixels(360.0),
                height: Length::Pixels(200.0),
                background: rgb(32, 36, 44),
                ..Style::default()
            },
            vec![modal_btn_a, modal_btn_b],
        )
        .with_name("modal_card");

        let modal = Node::new(
            Segment::Place(1),
            Modal { open, scrim: rgba(0, 0, 0, 140), dismiss: Raises::Event(TestEvent::ModalDismissed) },
            Style::default(),
            vec![modal_card],
        )
        .with_name("modal");

        Tree::new(Node::new(
            Segment::Place(0),
            Stack,
            Style { width: Length::Share(1.0), height: Length::Share(1.0), ..Style::default() },
            vec![base_col, modal],
        ))
    }

    #[test]
    fn modal_centers_child_without_anchor_and_never_hover_highlights_scrim() {
        // Catches anchorless Modal failing to center Place(0), leaking scrim/backdrop while closed, showing
        // Cursor::Hand on the backdrop, triggering hover redraws on scrim hover, or leaking wheel events to background.
        let mut screen = make_screen(800, 600);
        let mut next_texture_id = 1;
        let modal_path = KeyPath::of(&[Segment::Place(0), Segment::Place(1)]);
        let card_path = modal_path.child(Segment::Place(0));
        let scroll_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0), Segment::Place(1)]);

        settle(&mut screen, &mut next_texture_id, || build_tree(false));
        assert!(!screen.popup_open(&modal_path), "closed Modal must not report open");
        assert!(!screen.has_modal_scrim(&modal_path), "closed Modal must emit no scrim draw layer");
        assert!(!screen.has_modal_backdrop(&modal_path), "closed Modal must emit no backdrop hit entry");

        settle(&mut screen, &mut next_texture_id, || build_tree(true));
        assert!(screen.popup_open(&modal_path), "open Modal must report open");
        assert!(screen.has_modal_scrim(&modal_path), "open Modal must emit native SCRIM_LAYER draw");
        assert!(screen.has_modal_backdrop(&modal_path), "open Modal must emit native Slot::Backdrop hit");
        assert_eq!(
            screen.backdrop_pointer(&modal_path),
            Some(Pointer::Blocks(Cursor::Default)),
            "modal backdrop must use Pointer::Blocks(Cursor::Default), never Cursor::Hand",
        );

        let card = screen.laid(&card_path).expect("modal card at Place(0) laid out");
        assert_eq!(card.rect.width(), 360.0);
        assert_eq!(card.rect.height(), 200.0);

        let (_, hover_steps) = screen.sandbox_input(
            SandboxInput { action: SandboxAction::HoverAt { at: Vec2::new(24.0, 24.0) } },
            &[],
            synthetic_hearer(),
            Time::ZERO,
        );
        assert!(hover_steps.iter().all(|heard| heard.raised.is_empty()));
        let after_hover = screen.prepare(build_tree(true), &[]);
        assert!(
            after_hover.orders.is_empty(),
            "hovering modal scrim must produce zero redraw orders (no hover highlight)",
        );

        let _ = screen.sandbox_input(
            SandboxInput {
                action: SandboxAction::WheelAt { at: Vec2::new(40.0, 100.0), delta: Vec2::new(0.0, -120.0) },
            },
            &[],
            synthetic_hearer(),
            Time::ZERO,
        );
        assert_eq!(scroll_offset_pixels(&screen, &scroll_path), 0.0, "background scroll must stay fixed behind Modal");

        let backdrop_entry = screen.backdrop_entry(&modal_path).expect("backdrop entry listed");
        let direct_wheel = screen.pointed_entry(
            backdrop_entry,
            aethereal_window::PointerEvent::Wheel { x: 40.0, y: 100.0, delta_x: 0.0, delta_y: -120.0 },
            ActorId::new(1),
            Time::ZERO,
        );
        assert!(direct_wheel.wheel_consumed(), "modal backdrop must consume direct wheel events");
    }

    #[test]
    fn modal_blocks_background_traps_tab_and_dismisses_on_backdrop_and_escape() {
        // Catches clicks inside the modal card dismissing it, background clicks leaking through the scrim, Tab
        // escaping to background buttons, or backdrop clicks / Escape failing to raise `dismiss`.
        let mut screen = make_screen(800, 600);
        let mut next_texture_id = 1;
        let modal_path = KeyPath::of(&[Segment::Place(0), Segment::Place(1)]);
        let card_path = modal_path.child(Segment::Place(0));

        settle(&mut screen, &mut next_texture_id, || build_tree(true));

        let drive = |screen: &mut Screen, action: SandboxAction| -> Vec<TestEvent> {
            let (_, steps) = screen.sandbox_input(SandboxInput { action }, &[], synthetic_hearer(), Time::ZERO);
            steps
                .into_iter()
                .flat_map(|heard| heard.raised)
                .filter_map(|erased| erased.typed::<TestEvent>().ok())
                .map(|raised| raised.event())
                .collect()
        };

        let card_click = drive(&mut screen, SandboxAction::ClickAt { at: Vec2::new(400.0, 300.0) });
        assert!(
            !card_click.contains(&TestEvent::ModalDismissed),
            "clicking inside modal card must not dismiss modal: {card_click:?}",
        );

        for _ in 0..4 {
            let _ =
                drive(&mut screen, SandboxAction::Key { code: Str::from_static("Tab"), key: Str::from_static("Tab") });
            let focus = screen.table().focus().clone();
            assert!(
                matches!(focus, Focus::On(ref path) if card_path.holds(path)),
                "Tab must stay trapped inside modal card, got {focus:?}",
            );
        }

        let outside_click = drive(&mut screen, SandboxAction::ClickAt { at: Vec2::new(20.0, 20.0) });
        assert_eq!(
            outside_click,
            vec![TestEvent::ModalDismissed],
            "clicking backdrop over background button must block background and raise dismiss",
        );

        let escape_events = drive(
            &mut screen,
            SandboxAction::Key { code: Str::from_static("Escape"), key: Str::from_static("Escape") },
        );
        assert_eq!(escape_events, vec![TestEvent::ModalDismissed], "Escape must raise dismiss");

        let default_modal = Modal::default_with(TestEvent::ModalDismissed);
        assert!(!default_modal.open);
        assert_eq!(default_modal.dismiss, Raises::Nothing);
    }
}
