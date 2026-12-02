//! [`ConfirmButton`], a part (ADR-0056: Parts) for an action that cannot be taken back: a danger button that asks
//! first, turning into a confirm button and a cancel button, and hands up [`Confirmed`] only from the confirm.

use aethereal_data::Plain;
use aethereal_lattice::controls::{ChromeButton, Tone};
use aethereal_lattice::palette::Palette;
use aethereal_lattice::styles::gap;
use aethereal_ui::prelude::*;

/// What a [`ConfirmButton`] hands up when the owner confirms its action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Confirmed;

/// A danger button that asks for a second click before it hands up [`Confirmed`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.overlay.confirm_button")]
pub struct ConfirmButton {
    confirming: bool,
}

aethereal_ui::style! {
    confirm_row { gap: gap(6.0, 0.0), align_items: Alignment::Center, shrink: 0.0 }
}

aethereal_ui::part! { ConfirmButton, (palette: Palette, label: String, confirm_label: String) -> Confirmed,
    Row { style: confirm_row,
        ChromeButton { show: !self.confirming, palette: palette, tone: Tone::Danger, click => || self.confirming = true, "{label}" }
        ChromeButton { show: self.confirming, palette: palette, tone: Tone::Danger, click => self.confirm(), "{confirm_label}" }
        ChromeButton { show: self.confirming, palette: palette, tone: Tone::Muted, click => || self.confirming = false, "Cancel" }
    }
}

#[aethereal_ui::events]
impl ConfirmButton {
    /// Confirms the action, asking again next time: what it hands up.
    const fn confirm(&mut self) -> Confirmed {
        self.confirming = false;

        Confirmed
    }
}

impl ConfirmButton {
    /// Stops asking, so the next click asks again.
    pub const fn reset(&mut self) {
        self.confirming = false;
    }

    /// Whether it is asking for the confirming click.
    #[must_use]
    pub const fn is_confirming(&self) -> bool {
        self.confirming
    }
}

#[cfg(test)]
mod tests {
    use super::{ConfirmButton, ConfirmButtonEvent, Confirmed};
    use aethereal_ui::{Part, Raised};

    /// The events of a confirm button, as its buttons raise them, in the order its markup writes them.
    fn ask() -> Raised<ConfirmButtonEvent> {
        Raised::Event(ConfirmButtonEvent::Action0)
    }

    fn confirm() -> Raised<ConfirmButtonEvent> {
        Raised::Event(ConfirmButtonEvent::Confirm)
    }

    fn cancel() -> Raised<ConfirmButtonEvent> {
        Raised::Event(ConfirmButtonEvent::Action1)
    }

    #[test]
    fn hands_up_only_after_asking_then_confirming() {
        // Catches a first click that acts at once, or a confirm that keeps asking afterwards.
        let mut button = ConfirmButton::default();

        assert_eq!(button.on(ask()), None);
        assert!(button.is_confirming());
        assert_eq!(button.on(confirm()), Some(Confirmed));
        assert!(!button.is_confirming());
    }

    #[test]
    fn cancel_and_reset_stop_asking_without_handing_up() {
        // Catches a cancel that confirms, or a reset left asking when the owner moves to another ticket.
        let mut button = ConfirmButton::default();
        button.on(ask());

        assert_eq!(button.on(cancel()), None);
        assert!(!button.is_confirming());

        button.on(ask());
        button.reset();
        assert!(!button.is_confirming());
    }
}
