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
use aethereal_ui::Handed;
use aethereal_ui::prelude::*;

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
