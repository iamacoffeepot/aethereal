//! The contract between a [`CorkBoard`](crate::CorkBoard) and any screen pinned on it (ADR-0056, ADR-0059): plain
//! types with no host dependencies so WASM guests implement [`Pinned`] by depending on `aethereal-ui` alone.

use crate::{Resize, Viewport};
use aethereal_actor::protocol;
use aethereal_data::{
    Boundary, Decode, DecodeError, Element, Encode, EncodeError, KeyName, Plain, Reader, Schema, Shape, Writer,
};
use aethereal_render::frame::Frame;
use core::fmt;

/// The name of a pinned screen on a board: a valid [`KeyName`] (such as `notes`, `hud`, or `clock-utc`), unique across
/// the live screens on the board so people and agents address each screen meaningfully by name.
///
/// Serializes as a bare string in both binary and JSON, matching [`KeyName`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PinName(KeyName);

impl PinName {
    /// A pin name checked at compile time, as [`KeyName::new`] checks it.
    #[must_use]
    pub const fn new(text: &'static str) -> Self {
        Self(KeyName::new(text))
    }

    /// A pin name from an already-validated [`KeyName`].
    #[must_use]
    pub const fn of(key: KeyName) -> Self {
        Self(key)
    }

    /// The underlying [`KeyName`].
    #[must_use]
    pub const fn key(&self) -> &KeyName {
        &self.0
    }
}

impl From<KeyName> for PinName {
    fn from(key: KeyName) -> Self {
        Self(key)
    }
}

impl From<PinName> for KeyName {
    fn from(name: PinName) -> Self {
        name.0
    }
}

impl fmt::Display for PinName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl Schema for PinName {
    const SHAPE: Shape = Shape::String;
}

impl<B: Boundary> Encode<B> for PinName {
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.0.encode(out)
    }
}

impl<B: Boundary> Decode<B> for PinName {
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        KeyName::decode(input).map(Self)
    }
}

impl Plain for PinName {}

impl<B: Boundary> Element<B> for PinName {}

/// What a board passes to each pinned screen as it spawns it: the window's main frame, the window's current viewport,
/// and the screen's name on the board.
///
/// A pinned guest screen begins its [`Screen`](crate::Screen) with `Target::of::<Interface>(config.frame)` and
/// `config.viewport`, declares `#[actor(parent = Anywhere, key = u64, with(aethereal_ui::screen))]`, and handles
/// [`Unpin`] by calling `turn.close()`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.pin_config")]
pub struct PinConfig {
    pub frame: Frame,
    pub viewport: Viewport,
    pub name: PinName,
}

/// Told to a pinned screen when it is unpinned from the board: the screen closes itself (`turn.close()`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.unpin")]
pub struct Unpin;

/// The protocol every screen pinned on a board speaks: [`Resize`] when the window changes size (handled automatically
/// by `#[actor(with(aethereal_ui::screen))]`) and [`Unpin`] when removed from the board.
#[protocol(Resize, Unpin)]
pub struct Pinned;
