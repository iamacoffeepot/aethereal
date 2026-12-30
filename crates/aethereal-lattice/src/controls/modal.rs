//! [`ModalDialog`], a blocking modal dialog composite built over [`Popup`] (`modal: true`, `Inside::Closes`) with an
//! elevated [`modal_surface`] card, primary confirm button, and quiet cancel button.
//!
//! Enforces universal modal behavior across every screen:
//! - Blocks pointer clicks aimed at widgets behind the modal.
//! - Traps `Tab` focus within the modal while open.
//! - Dismisses cleanly on `Escape`, `Cancel`, or `Confirm`, restoring focus to its trigger.
//! - Renders on the opaque elevated [`Surface::Popover`](crate::palette::Surface::Popover) with crisp border contrast.

use super::Tone;
use crate::palette::{Ink, Palette};
use crate::styles::{body_small, button, cta_button, gap, heading, modal_surface, mono_small};
use aethereal_data::Plain;
use aethereal_render::text::Colour;
use aethereal_ui::__private::{CarryTag, Erased, next_slot_token};
use aethereal_ui::prelude::*;
use aethereal_ui::{Element, Event, Handed, Raising};
use core::fmt;

/// Controlled [`Palette`]-themed blocking modal layer backed by `aethereal-ui`'s
/// [`Modal`](aethereal_ui::widgets::Modal).
///
/// Automatically applies [`Palette::modal_scrim`] so every screen shares the same non-hovering modal dimming,
/// `Tab` focus trapping, scroll blocking, and `Escape` / outside-scrim dismissal without hand-rolling scrim widgets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Modal<E> {
    pub palette: Palette,
    pub open: bool,
    pub dismiss: Raises<E>,
}

impl<E> Modal<E> {
    /// Creates a themed modal layer styled with `palette` and open flag `open`.
    #[must_use]
    pub const fn new(palette: Palette, open: bool) -> Self {
        Self { palette, open, dismiss: Raises::Nothing }
    }

    /// Sets the event raised when the user dismisses the modal via outside-scrim click or `Escape`.
    #[must_use]
    pub fn dismiss(self, event: E) -> Self {
        Self { dismiss: Raises::Event(event), ..self }
    }

    fn inner(self) -> aethereal_ui::widgets::Modal<E> {
        let scrim = self.palette.modal_scrim().unwrap_or(Colour::CLEAR);

        aethereal_ui::widgets::Modal { open: self.open, scrim, dismiss: self.dismiss }
    }
}

impl<E> Default for Modal<E> {
    fn default() -> Self {
        Self { palette: Palette::default(), open: false, dismiss: Raises::Nothing }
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

impl<E: Event> Element for Modal<E> {
    fn node(self, segment: Segment, children: Vec<Node>) -> Node {
        Element::node(self.inner(), segment, children)
    }

    fn styled(self, segment: Segment, style: Style, children: Vec<Node>) -> Node {
        Element::styled(self.inner(), segment, style, children)
    }

    fn build_relayed<Out, Ev, V, F>(
        self,
        segment: Segment,
        style: Option<Style>,
        children: Vec<Node>,
        events: &Ev,
        values: &V,
        map: F,
    ) -> Node
    where
        Self: Sized,
        Out: 'static,
        Ev: fmt::Debug + PartialEq + Clone + Send + 'static,
        V: fmt::Debug + PartialEq + Clone + Send + 'static,
        F: Fn(&Ev, &V, Raised<CarryTag>) -> Raised<Erased> + Copy + Send + 'static,
    {
        let token = next_slot_token();
        let placeholder = vec![Node::slot_sentinel(token)];
        let built = match style {
            Some(style) => self.styled(segment, style, placeholder),
            None => self.node(segment, placeholder),
        };
        let mut relayed = built.relay_carrying::<Out, Ev, V, F>(events, values, map);
        relayed.splice_slot(token, children);

        relayed
    }
}

/// Action handed up when the user confirms or cancels a [`ModalDialog`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "lattice.modal_action")]
pub enum ModalAction {
    Confirmed,
    Cancelled,
}

impl Handed for ModalAction {
    fn handed<E>(raised: Raised<E>) -> Result<Self, Raised<E>> {
        EventData::<Self>::handed(raised).map(|EventData(action)| action)
    }

    fn raise<E>(self, event: E) -> Raised<E> {
        Raised::data(event, &self)
    }
}

aethereal_ui::style! {
    dialog_card(p: &Palette): modal_surface(p) {
        min_width: Length::Pixels(280.0),
        max_width: Length::Pixels(420.0),
    }
    dialog_actions {
        width: Length::Share(1.0),
        justify_content: Distribute::End,
        align_items: Alignment::Center,
        gap: gap(8.0, 0.0),
        shrink: 0.0,
    }
}

aethereal_ui::widget! {
    /// A trigger button paired with a blocking elevated modal confirmation dialog raising `action` with
    /// [`ModalAction`].
    pub struct ModalDialog {
        palette: Palette,
        trigger_label: Str,
        trigger_tone: Tone = Tone::Neutral,
        title: Str,
        body: Str,
        confirm_label: Str,
        confirm_tone: Tone = Tone::Active,
    }
    raises action(ModalAction);

    Popup { .., side: Side::Center, modal: true, inside: Inside::Closes, scrim: palette.modal_scrim(),
        Row { style: button(&palette, trigger_tone),
            Text { style: mono_small(&palette, trigger_tone.label()), text: trigger_label }
        }
        Column { style: dialog_card(&palette),
            Text { style: heading(&palette, Ink::Text), text: title }
            Text { style: body_small(&palette, Ink::Dim), text: body }
            Row { style: dialog_actions,
                Button { style: button(&palette, Tone::Ghost), click => action(ModalAction::Cancelled),
                    Text { style: mono_small(&palette, Tone::Ghost.label()), "Cancel" }
                }
                Button { style: cta_button(&palette, confirm_tone), click => action(ModalAction::Confirmed),
                    Text { style: mono_small(&palette, confirm_tone.label()), text: confirm_label }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Modal;
    use crate::palette::{Opacity, Palette, Theme};
    use aethereal_ui::prelude::*;
    use aethereal_ui::{Element, Widget};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Ev {
        Close,
    }

    #[test]
    fn themed_modal_applies_palette_scrim_and_mounts_children_at_place_zero() {
        // Catches Palette-themed Modal dropping Palette::modal_scrim or wrapping caller children behind an extra node.
        for theme in Theme::ALL {
            let palette = Palette::of(theme, Opacity::Clear);
            let modal = Modal::new(palette, true).dismiss(Ev::Close);
            let inner = modal.inner();
            assert_eq!(Widget::scrim(&inner), palette.modal_scrim());
            assert!(!Widget::anchored(&inner));
            assert!(inner.open);

            let node =
                Element::node(modal, Segment::Place(0), vec![Element::node(Column, Segment::Place(0), Vec::new())]);
            let expected =
                Element::node(inner, Segment::Place(0), vec![Element::node(Column, Segment::Place(0), Vec::new())]);
            assert_eq!(node, expected);
        }
    }
}
