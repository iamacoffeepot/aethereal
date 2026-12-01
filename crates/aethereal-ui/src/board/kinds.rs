//! What actors and tools ask of [`CorkBoard`](super::CorkBoard), and what it answers.

use crate::PinName;
use aethereal_data::{KindName, Plain};

/// Pins a screen of `kind` on the board under `name`, spawned from `Library`'s current head for `kind`: answered with
/// [`BoardReply::Pinned`] or [`BoardReply::Refused`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.pin_screen")]
pub struct PinScreen {
    /// The screen's unique name on the board (a valid key name, e.g. `notes`, `hud`, `clock-utc`).
    #[flag(position)]
    pub name: PinName,
    /// The actor kind name to spawn from the library's head (e.g. `aether.guest.notes`).
    #[flag(position)]
    pub kind: KindName,
    /// Where in draw order to insert the screen (0 is bottom): appended on top when left out.
    #[flag(short = 'a')]
    pub at: Option<u32>,
}

/// Unpins the screen named `name` from the board, sending it [`Unpin`](crate::Unpin) and removing it from the draw
/// list: answered with [`BoardReply::Done`] or [`BoardReply::Refused`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.unpin_screen")]
pub struct UnpinScreen {
    /// The pinned screen's name on the board.
    #[flag(position)]
    pub name: PinName,
}

/// Moves the pinned screen named `name` to `index` in draw order (0 is bottom, clamped to the top): answered with
/// [`BoardReply::Done`] or [`BoardReply::Refused`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.reorder_screen")]
pub struct ReorderScreen {
    /// The pinned screen's name on the board.
    #[flag(position)]
    pub name: PinName,
    /// The target index in draw order (0 is bottom; clamped to the top if past the end).
    #[flag(position)]
    pub index: u32,
}

/// Lists every screen pinned on the board, in draw order from bottom to top: answered with [`ScreenList`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.list_screens")]
pub struct ListScreens;

/// One pinned screen on the board, as `list_screens` and `pin_screen` report it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.pinned_screen")]
pub struct PinnedScreen {
    pub name: PinName,
    pub kind: KindName,
}

/// Every screen pinned on the board, in draw order from bottom to top.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.screen_list")]
pub struct ScreenList {
    pub screens: Vec<PinnedScreen>,
}

/// What [`CorkBoard`](super::CorkBoard) answers to [`PinScreen`], [`UnpinScreen`], and [`ReorderScreen`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.board_reply")]
pub enum BoardReply {
    Done,
    Pinned(PinnedScreen),
    Refused(String),
}
