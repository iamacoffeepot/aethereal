//! A dynamic draw-list host for guest screens (ADR-0054, ADR-0056, ADR-0059): [`Screens`] is a root actor on the
//! program's first window that spawns published guest screens by [`KindName`] under the [`Pinned`] protocol, passes
//! each the full window [`Viewport`] via [`Area::WINDOW`] and [`Resize`], keeps them in layered draw order
//! ([`PinLayer::Back`], [`PinLayer::Board`], [`PinLayer::Top`]), optionally publishes and pins bundled [`DefaultPins`]
//! through `Library` on startup, and cleans up any that exit or trap.
//!
//! Every build sees [`Screens`] via `run(with = "board")` so WASM guests can declare `depends(Screens as BoardControl)`
//! and address `path_as::<Screens, BoardControl>(())` without enabling `board`.

mod defaults;
#[cfg(feature = "board")]
mod host;
#[cfg(all(feature = "board", test, not(target_arch = "wasm32")))]
mod tests;
#[cfg(feature = "board")]
mod tools;

pub use defaults::{DefaultPins, DefaultSpec};
#[cfg(feature = "board")]
pub use host::{BoardDriving, BoardInspecting, Defaulting, ScreensConfig};
#[cfg(feature = "board")]
pub use tools::{ScreensTools, ScreensToolsConfig};

use super::{
    BoardDriveReply, BoardEvent, BoardInspectReply, BoardReply, BoardSubscribe, DriveBoardScreen, InspectBoardScreen,
    ListScreens, PinScreen, PinnedScreen, ReorderScreen, ScreenList, UnpinScreen,
};
use crate::{PinLayer, PinMode, PinName, Pinned, Viewport};
use aethereal_actor::{Held, ProtocolRef, Reply, Speaks, Subscribers, actor};
use aethereal_data::{
    ActorPath, Bound, Boundary, Decode, DecodeError, Encode, EncodeError, Field, Kind, KindName, Plain, Reader, Schema,
    Shape, Str, Writer,
};
use aethereal_math::Rect2;
use aethereal_render::frame::Frame;
use aethereal_window::Event;
use core::marker::PhantomData;
use std::collections::BTreeMap;
#[cfg(feature = "board")]
use {
    crate::{SandboxInputApplied, ScreenInspected},
    aethereal_actor::{Answered, Beginning, Ended, Fault, Turn},
    aethereal_library::{Defaulted, Library},
    aethereal_render::Renderer,
};

/// An in-flight [`DriveBoardScreen`] request awaiting `SandboxInputApplied` from a pinned screen.
#[derive(Bound)]
pub(super) struct PendingDrive {
    pub(super) held: Held<BoardDriveReply>,
    pub(super) refusal_if_unapplied: Option<Str>,
}

/// Constrains [`PinLayer::Board`] pins to `rect` in logical window pixels (`Area::inherit`), or restores full window
/// framing when `None`.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.ui.set_board_viewport")]
pub struct SetBoardViewport {
    pub rect: Option<Rect2>,
}

/// Selects which [`PinLayer::Board`] pins are drawn on the board.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.board_pin_filter")]
pub enum BoardPinFilter {
    /// Draw every `Board` pin (legacy default).
    #[default]
    All,
    /// Draw no `Board` pins (empty Void canvas).
    None,
    /// Draw only the named `Board` pin while keeping others parked in memory.
    Only(Str),
}

/// Updates [`Screens`] active `Board` pin filter.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.set_active_board_pin")]
pub struct SetActiveBoardPin {
    pub filter: BoardPinFilter,
}

/// What [`Screens`] tells each subscriber.
pub(super) type Hearing = (BoardEvent,);

/// Where [`Screens`]'s bundled defaults stand.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.screens_defaults")]
pub(super) enum DefaultsState {
    /// Being registered with `Library`, and pinned once it takes them.
    Loading,
    /// Pinned, or none declared.
    Ready,
    /// Refused by `Library` or unable to pin any declared default screen.
    Failed(Str),
}

/// One live screen pinned on [`Screens`].
#[derive(Debug, Bound)]
pub(super) struct Pin {
    pub(super) name: PinName,
    pub(super) kind: KindName,
    pub(super) layer: PinLayer,
    /// Monotonic actor key (`key = u64`), so unpinning or crashing a named screen never burns its [`PinName`].
    pub(super) slot: u64,
    pub(super) actor: ProtocolRef<Pinned>,
    /// Where the screen's actor stands: the board's path, then the screen's kind keyed by `slot`.
    pub(super) path: ActorPath,
}

/// A dynamic root that pins published guest screens onto a window in layered draw order (`Back`, `Board`, `Top`), each
/// rendering across the full window (`Area::WINDOW`) as though it were listed directly in `.draws::<(...)>()`.
///
/// A program has one, as `Screens<D>` shares one kind name whatever `D` is.
pub struct Screens<D = ()> {
    pub(super) frame: Frame,
    pub(super) viewport: Viewport,
    pub(super) mode: PinMode,
    pub(super) board_rect: Option<Rect2>,
    pub(super) active_board_pin: BoardPinFilter,
    pub(super) pins: Vec<Pin>,
    pub(super) next: u64,
    pub(super) defaults: DefaultsState,
    pub(super) subscribers: Subscribers<Hearing>,
    pub(super) inspecting: BTreeMap<u64, Held<BoardInspectReply>>,
    pub(super) driving: BTreeMap<u64, PendingDrive>,
    pub(super) next_call: u64,
    pub(super) listed: PhantomData<fn() -> D>,
}

impl<D> Schema for Screens<D> {
    const SHAPE: Shape = Shape::Struct {
        name: "Screens",
        fields: &[
            Field { name: "frame", shape: Frame::SHAPE },
            Field { name: "viewport", shape: Viewport::SHAPE },
            Field { name: "mode", shape: PinMode::SHAPE },
            Field { name: "board_rect", shape: Option::<Rect2>::SHAPE },
            Field { name: "active_board_pin", shape: BoardPinFilter::SHAPE },
            Field { name: "pins", shape: Vec::<Pin>::SHAPE },
            Field { name: "next", shape: u64::SHAPE },
            Field { name: "defaults", shape: DefaultsState::SHAPE },
            Field { name: "subscribers", shape: Subscribers::<Hearing>::SHAPE },
            Field { name: "inspecting", shape: BTreeMap::<u64, Held<BoardInspectReply>>::SHAPE },
            Field { name: "driving", shape: BTreeMap::<u64, PendingDrive>::SHAPE },
            Field { name: "next_call", shape: u64::SHAPE },
        ],
    };
}

/// Named as one, whatever its bundled default list.
impl<D> Kind for Screens<D> {
    const NAME: KindName = KindName::new("aether.ui.screens");
}

impl<D, B: Boundary> Encode<B> for Screens<D>
where
    Frame: Encode<B>,
    Viewport: Encode<B>,
    PinMode: Encode<B>,
    Option<Rect2>: Encode<B>,
    BoardPinFilter: Encode<B>,
    Vec<Pin>: Encode<B>,
    u64: Encode<B>,
    DefaultsState: Encode<B>,
    Subscribers<Hearing>: Encode<B>,
    BTreeMap<u64, Held<BoardInspectReply>>: Encode<B>,
    BTreeMap<u64, PendingDrive>: Encode<B>,
{
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.frame.encode(out)?;
        self.viewport.encode(out)?;
        self.mode.encode(out)?;
        self.board_rect.encode(out)?;
        self.active_board_pin.encode(out)?;
        self.pins.encode(out)?;
        self.next.encode(out)?;
        self.defaults.encode(out)?;
        self.subscribers.encode(out)?;
        self.inspecting.encode(out)?;
        self.driving.encode(out)?;
        self.next_call.encode(out)
    }
}

impl<D, B: Boundary> Decode<B> for Screens<D>
where
    Frame: Decode<B>,
    Viewport: Decode<B>,
    PinMode: Decode<B>,
    Option<Rect2>: Decode<B>,
    BoardPinFilter: Decode<B>,
    Vec<Pin>: Decode<B>,
    u64: Decode<B>,
    DefaultsState: Decode<B>,
    Subscribers<Hearing>: Decode<B>,
    BTreeMap<u64, Held<BoardInspectReply>>: Decode<B>,
    BTreeMap<u64, PendingDrive>: Decode<B>,
{
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        Ok(Self {
            frame: Frame::decode(input)?,
            viewport: Viewport::decode(input)?,
            mode: PinMode::decode(input)?,
            board_rect: Option::<Rect2>::decode(input)?,
            active_board_pin: BoardPinFilter::decode(input)?,
            pins: Vec::decode(input)?,
            next: u64::decode(input)?,
            defaults: DefaultsState::decode(input)?,
            subscribers: Subscribers::decode(input)?,
            inspecting: BTreeMap::decode(input)?,
            driving: BTreeMap::decode(input)?,
            next_call: u64::decode(input)?,
            listed: PhantomData,
        })
    }
}

impl<D> Screens<D> {
    /// The pinned screens in draw order, from bottom (`Back`) to top (`Top`).
    #[must_use]
    pub fn screens(&self) -> Vec<PinnedScreen> {
        self.pins
            .iter()
            .map(|pin| PinnedScreen {
                name: pin.name.clone(),
                kind: pin.kind.clone(),
                layer: pin.layer,
                actor: pin.path.clone(),
            })
            .collect()
    }

    /// The current window viewport tracked by the board.
    #[must_use]
    pub const fn viewport(&self) -> Viewport {
        self.viewport
    }
}

#[actor(depends(Renderer, Library), spawns(Pinned), run(with = "board"))]
impl<D: DefaultPins> Screens<D> {
    fn begin(config: ScreensConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Self::handle_begin(config, turn)
    }

    #[tell]
    fn event(&mut self, event: Event, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_event(event, turn)
    }

    #[tell]
    fn set_board_viewport(&mut self, msg: SetBoardViewport, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_set_board_viewport(msg, turn)
    }

    #[tell]
    fn set_active_board_pin(&mut self, msg: SetActiveBoardPin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_set_active_board_pin(msg, turn)
    }

    #[answer]
    fn defaulted(
        &mut self,
        (answered, Defaulting): (Answered<Defaulted>, Defaulting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_defaulted(answered, turn)
    }

    #[tell]
    fn subscribe(&mut self, _: BoardSubscribe, turn: &mut Turn<'_, Self, Speaks<Hearing>>) -> Result<(), Fault> {
        self.handle_subscribe(turn)
    }

    #[request]
    fn pin_screen(&mut self, pin: PinScreen, turn: &mut Turn<'_, Self>) -> Result<BoardReply, Fault> {
        self.handle_pin_screen(pin, turn)
    }

    #[request]
    fn unpin_screen(&mut self, unpin: UnpinScreen, turn: &mut Turn<'_, Self>) -> Result<BoardReply, Fault> {
        self.handle_unpin_screen(unpin, turn)
    }

    #[request]
    fn reorder_screen(&mut self, reorder: ReorderScreen, turn: &mut Turn<'_, Self>) -> Result<BoardReply, Fault> {
        self.handle_reorder_screen(reorder, turn)
    }

    #[request]
    fn list_screens(&mut self, _: ListScreens, turn: &mut Turn<'_, Self>) -> Result<ScreenList, Fault> {
        Ok(self.handle_list_screens(turn))
    }

    #[request]
    fn inspect_screen(
        &mut self,
        request: InspectBoardScreen,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<BoardInspectReply>, Fault> {
        self.handle_inspect_screen(request, turn)
    }

    #[answer]
    fn inspected(
        &mut self,
        (answered, BoardInspecting { call }): (Answered<ScreenInspected>, BoardInspecting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_inspected(answered, call, turn)
    }

    #[request]
    fn drive_screen(
        &mut self,
        request: DriveBoardScreen,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<BoardDriveReply>, Fault> {
        self.handle_drive_screen(request, turn)
    }

    #[answer]
    fn driven(
        &mut self,
        (answered, BoardDriving { call }): (Answered<SandboxInputApplied>, BoardDriving),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_driven(answered, call, turn)
    }

    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.handle_ended(ended, turn)
    }
}
