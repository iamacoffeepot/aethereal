//! A dynamic draw-list host for guest screens (ADR-0054, ADR-0056, ADR-0059): [`CorkBoard`] is a root actor on the
//! program's first window that spawns published guest screens by [`KindName`] under the [`Pinned`] protocol, passes
//! each the full window [`Viewport`] via [`Area::WINDOW`] and [`Resize`], keeps them in layered draw order
//! ([`PinLayer::Back`], [`PinLayer::Board`], [`PinLayer::Top`]), optionally publishes and pins bundled [`DefaultPins`]
//! through `Library` on startup, and cleans up any that exit or trap. Any actor may send it [`BoardSubscribe`] to be
//! told each [`BoardEvent`]: whether its defaults are still `Loading` or `Ready` at once, `Ready` again as they settle,
//! and each screen pinned, unpinned, reordered, or ended after.
//!
//! ```text
//! CorkBoard<(Bg, Overlay)> begin ──> Library::Defaults ──> Defaulted::Taken ──> auto-pin defaults in their layers
//! pin_screen <name> <kind> [--layer back|board|top] [--at <index>] ──> turn.spawn_named::<Pinned> ──> DrawList
//! window Event::Resized ──> Resize { viewport } to every pinned screen
//! unpin_screen <name>   ──> Unpin to screen, removed from DrawList
//! pinned screen ends    ──> #[ended] removes it from DrawList
//! BoardSubscribe        ──> Loading or Ready { screens } at once ──> Ready once defaults settle, then each change
//! ```
mod defaults;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod tools;

pub use defaults::{DefaultPins, DefaultSpec, Defaulting};
pub use tools::{CorkBoardTools, CorkBoardToolsConfig};

use super::{
    BoardControl, BoardDriveReply, BoardEvent, BoardInspectReply, BoardReply, BoardSubscribe, DriveBoardScreen,
    InspectBoardScreen, ListScreens, PinScreen, PinnedScreen, ReorderScreen, ScreenList, UnpinScreen,
};
use crate::{
    InspectScreen, PinConfig, PinLayer, PinName, Pinned, Resize, SandboxAction, SandboxInput, SandboxInputApplied,
    Sandboxable, ScreenInspected, Unpin, Viewport,
};
use aethereal_actor::{
    Answered, Beginning, Ended, Fault, Held, How, Level, ProtocolRef, Refused, Reply, Spawn, Speaks, Subscribers, Turn,
    actor, path,
};
use aethereal_data::{
    ActorPath, Bound, Boundary, Decode, DecodeError, Encode, EncodeError, Field, Kind, KindName, PathSegment, Plain,
    Reader, Schema, Shape, Str, Writer, text,
};
use aethereal_library::{Defaulted, Library};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::Renderer;
use aethereal_render::draw_list::{Area, DrawList, Entry};
use aethereal_render::frame::Frame;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{Offer, Offered, Tools, Unlisted};
use aethereal_window::{self as window, Event, InitialWindow, InitialWindows};
use core::marker::PhantomData;
use core::ops::Range;
use std::collections::BTreeMap;

/// What [`CorkBoard`] is configured with: the window it hosts screens on.
#[derive(Bound)]
#[kind(name = "aether.ui.cork_board_config")]
pub struct CorkBoardConfig {
    pub window: InitialWindow,
}

/// Context kept for offering [`CorkBoardTools`] to `Tools`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.cork_board_offering")]
pub struct Offering;

/// Context kept while forwarding [`InspectScreen`] to a live pinned screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.cork_board_inspecting")]
pub struct BoardInspecting {
    call: u64,
}

/// Context kept while forwarding [`SandboxInput`] to a live pinned screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.cork_board_driving")]
pub struct BoardDriving {
    call: u64,
}

/// An in-flight [`DriveBoardScreen`] request awaiting [`SandboxInputApplied`] from a pinned screen.
#[derive(Bound)]
struct PendingDrive {
    held: Held<BoardDriveReply>,
    refusal_if_unapplied: Option<Str>,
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

/// Updates [`CorkBoard`] active `Board` pin filter.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.set_active_board_pin")]
pub struct SetActiveBoardPin {
    pub filter: BoardPinFilter,
}

/// What [`CorkBoard`] tells each subscriber.
type Hearing = (BoardEvent,);

/// Where [`CorkBoard`]'s bundled defaults stand.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.cork_board_defaults")]
enum DefaultsState {
    /// Being registered with `Library`, and pinned once it takes them.
    Loading,
    /// Pinned, or none declared.
    Ready,
    /// Refused by `Library` or unable to pin any declared default screen.
    Failed(Str),
}

/// One live screen pinned on [`CorkBoard`].
#[derive(Debug, Bound)]
struct Pin {
    name: PinName,
    kind: KindName,
    layer: PinLayer,
    /// Monotonic actor key (`key = u64`), so unpinning or crashing a named screen never burns its [`PinName`].
    slot: u64,
    actor: ProtocolRef<Pinned>,
    /// Where the screen's actor stands: the board's path, then the screen's kind keyed by `slot`.
    path: ActorPath,
}

/// Bootstraps [`CorkBoard`] on the program's first window.
impl<H: Host, D: DefaultPins> Bootstrap<H> for CorkBoard<D> {
    const SECTION: &'static str = "cork_board";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = ();

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<(), Unbuilt> {
        cx.begin(&(), CorkBoardConfig { window: windows.first() })?;

        Ok(())
    }
}

/// A dynamic root that pins published guest screens onto a window in layered draw order (`Back`, `Board`, `Top`), each
/// rendering across the full window (`Area::WINDOW`) as though it were listed directly in `.draws::<(...)>()`.
///
/// The optional type parameter `D` (`()` by default) lists bundled [`DefaultPin`](crate::DefaultPin) guest screens that
/// the board registers with `Library` via `Defaults` (so any override in `Code` wins) and pins automatically on
/// startup: `.root::<CorkBoard<(Backdrop, Overlay)>>()`.
///
/// A program has one, as `CorkBoard<D>` shares one kind name whatever `D` is.
pub struct CorkBoard<D = ()> {
    frame: Frame,
    viewport: Viewport,
    board_rect: Option<Rect2>,
    active_board_pin: BoardPinFilter,
    pins: Vec<Pin>,
    next: u64,
    defaults: DefaultsState,
    subscribers: Subscribers<Hearing>,
    inspecting: BTreeMap<u64, Held<BoardInspectReply>>,
    driving: BTreeMap<u64, PendingDrive>,
    next_call: u64,
    listed: PhantomData<fn() -> D>,
}

impl<D> Schema for CorkBoard<D> {
    const SHAPE: Shape = Shape::Struct {
        name: "CorkBoard",
        fields: &[
            Field { name: "frame", shape: Frame::SHAPE },
            Field { name: "viewport", shape: Viewport::SHAPE },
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
impl<D> Kind for CorkBoard<D> {
    const NAME: KindName = KindName::new("aether.ui.cork_board");
}

impl<D, B: Boundary> Encode<B> for CorkBoard<D>
where
    Frame: Encode<B>,
    Viewport: Encode<B>,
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

impl<D, B: Boundary> Decode<B> for CorkBoard<D>
where
    Frame: Decode<B>,
    Viewport: Decode<B>,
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

impl<D> CorkBoard<D> {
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

    /// Where the board stands, as a subscriber is told it: `Ready` with every pinned screen, `Loading`, or
    /// `DefaultsFailed`.
    fn standing(&self) -> BoardEvent {
        match &self.defaults {
            DefaultsState::Loading => BoardEvent::Loading,
            DefaultsState::Ready => BoardEvent::Ready { screens: self.screens() },
            DefaultsState::Failed(detail) => BoardEvent::DefaultsFailed { detail: detail.clone() },
        }
    }

    /// The current window viewport tracked by the board.
    #[must_use]
    pub const fn viewport(&self) -> Viewport {
        self.viewport
    }

    /// Viewport passed to [`PinLayer::Board`] pins (sub-rect when framed, full window otherwise).
    fn board_viewport(&self) -> Viewport {
        let Some(logical) = self.board_rect else {
            return self.viewport;
        };
        let scale = self.viewport.scale.max(0.01);
        let width_pixels = ((logical.max.x - logical.min.x) * scale).max(1.0);
        let height_pixels = ((logical.max.y - logical.min.y) * scale).max(1.0);

        Viewport {
            size: Vec2::new(width_pixels, height_pixels),
            frame_width: self.viewport.frame_width,
            frame_height: self.viewport.frame_height,
            scale: self.viewport.scale,
        }
    }

    /// Draw-list [`Area`] used for [`PinLayer::Board`] pins.
    fn board_area(&self) -> Area {
        let Some(logical) = self.board_rect else {
            return Area::WINDOW;
        };
        let scale = self.viewport.scale.max(0.01);
        let min = Vec2::new(logical.min.x * scale, logical.min.y * scale);
        let max = Vec2::new(logical.max.x * scale, logical.max.y * scale);
        Area::inherit(Rect2 { min, max })
    }

    /// Whether `pin` should be drawn in the current frame.
    fn draws_pin(&self, pin: &Pin) -> bool {
        if pin.layer != PinLayer::Board {
            return true;
        }
        match &self.active_board_pin {
            BoardPinFilter::All => true,
            BoardPinFilter::None => false,
            BoardPinFilter::Only(active) => pin.name.key().as_str() == active.as_str(),
        }
    }

    /// The half-open index range in `self.pins` belonging to `layer` (empty at its insertion point when the layer has
    /// no pins).
    fn allocate_call(&mut self) -> u64 {
        let call = self.next_call;
        self.next_call += 1;

        call
    }

    fn layer_range(&self, layer: PinLayer) -> Range<usize> {
        let start = self.pins.iter().position(|pin| pin.layer >= layer).unwrap_or(self.pins.len());
        let end =
            self.pins[start..].iter().position(|pin| pin.layer > layer).map_or(self.pins.len(), |off| start + off);

        start..end
    }
}

#[actor(depends(Renderer, Tools, Library), spawns(Pinned, CorkBoardTools))]
impl<D: DefaultPins> CorkBoard<D> {
    /// Subscribes to the window, spawns and offers [`CorkBoardTools`], submits any bundled [`DefaultPins`] to
    /// `Library`, and sends an empty initial draw list.
    fn begin(config: CorkBoardConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(config.window.actor()).send(&window::Subscribe)?;
        let board = turn.me().protocol();
        let Ok(worker) = turn.spawn::<CorkBoardTools>(&(), CorkBoardToolsConfig { board }) else {
            return Err(Fault::new(&Unlisted::Unspawned(Str::copy_str(CorkBoardTools::NAME.as_str())))?);
        };
        let offer = Offer { tools: CorkBoardTools::tool_sheets(), worker: worker.protocol() };
        turn.to(path::<Tools>(())).ask(&offer, &Offering)?;
        let specs = D::specs();
        let defaults = if specs.is_empty() {
            DefaultsState::Ready
        } else {
            defaults::ask_library(&specs, turn)?;
            DefaultsState::Loading
        };
        turn.to(path::<Renderer>(())).send(&DrawList { entries: Vec::new() })?;

        Ok(Self {
            frame: Frame::Main(config.window.id()),
            viewport: Viewport::window(1, 1, 1.0),
            board_rect: None,
            active_board_pin: BoardPinFilter::All,
            pins: Vec::new(),
            next: 0,
            defaults,
            subscribers: Subscribers::new(),
            inspecting: BTreeMap::new(),
            driving: BTreeMap::new(),
            next_call: 0,
            listed: PhantomData,
        })
    }

    /// Window events: resizes update the board's viewport and are forwarded as [`Resize`] to every pinned screen.
    #[tell]
    fn event(&mut self, event: Event, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Event::Resized(surface) = event else {
            return Ok(());
        };
        // A screen's scale is a small number that an f32 holds closely enough to lay out by.
        #[allow(clippy::cast_possible_truncation)]
        let viewport = Viewport::window(surface.width, surface.height, surface.scale as f32);
        let scale_changed = (viewport.scale - self.viewport.scale).abs() > f32::EPSILON;
        self.viewport = viewport;
        let full_resize = Resize { viewport };
        let board_resize = Resize { viewport: self.board_viewport() };
        for pin in &self.pins {
            let resize = if pin.layer == PinLayer::Board {
                &board_resize
            } else {
                &full_resize
            };
            turn.to(pin.actor).send(resize)?;
        }
        if scale_changed && self.board_rect.is_some() {
            self.send_draw_list(turn)?;
        }

        Ok(())
    }

    /// Updates the logical-pixel viewport rect assigned to [`PinLayer::Board`] pins.
    #[tell]
    fn set_board_viewport(&mut self, msg: SetBoardViewport, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.board_rect == msg.rect {
            return Ok(());
        }
        self.board_rect = msg.rect;
        let board_resize = Resize { viewport: self.board_viewport() };
        for pin in &self.pins {
            if pin.layer == PinLayer::Board {
                turn.to(pin.actor).send(&board_resize)?;
            }
        }
        self.send_draw_list(turn)
    }

    /// Selects which [`PinLayer::Board`] pin is foreground on the window draw list.
    #[tell]
    fn set_active_board_pin(&mut self, msg: SetActiveBoardPin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.active_board_pin == msg.filter {
            return Ok(());
        }
        self.active_board_pin = msg.filter;
        self.send_draw_list(turn)
    }

    /// Logs if `Tools` refused the offer of [`CorkBoardTools`].
    #[answer]
    #[allow(clippy::unnecessary_wraps, reason = "handler returns Result<(), Fault>")]
    #[allow(clippy::unused_self, reason = "handler takes &mut self")]
    fn offered(
        &mut self,
        (answered, Offering): (Answered<Offered>, Offering),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if answered != Answered::Yes(Offered::Yes) {
            turn.log(Level::Error, format_args!("corkboard tools were not held: {answered:?}"));
        }

        Ok(())
    }

    /// Once `Library` has taken the board's bundled defaults (after `Code`), pins each default screen in its declared
    /// layer, and tells each subscriber the board is ready with them, each default pinned told only so. Defaults the
    /// library refuses transition the board into `DefaultsFailed` so boot surfaces a clear startup error.
    #[answer]
    fn defaulted(
        &mut self,
        (answered, Defaulting): (Answered<Defaulted>, Defaulting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let specs = D::specs();
        let Answered::Yes(Defaulted::Taken { .. }) = answered else {
            let detail = describe_default_failure(&specs, &answered);
            turn.log(Level::Error, format_args!("corkboard defaults were not taken by library: {answered:?}"));
            self.defaults = DefaultsState::Failed(detail);
            turn.to(&self.subscribers).send(&self.standing())?;
            return Ok(());
        };
        let mut changed = false;
        let mut first_spawn_error: Option<Str> = None;
        for spec in &specs {
            if self.pins.iter().any(|existing| existing.name == spec.name) {
                turn.log(
                    Level::Warn,
                    format_args!("default screen `{}` was skipped because that name is already pinned", spec.name),
                );
                continue;
            }
            match self.spawn_pin(spec.name.clone(), spec.kind.clone(), spec.layer, None, turn) {
                Ok(_) => changed = true,
                Err(why) => {
                    turn.log(
                        Level::Error,
                        format_args!("default screen `{}` ({}) was not pinned: {why}", spec.name, spec.kind),
                    );
                    if first_spawn_error.is_none() {
                        first_spawn_error =
                            Some(text!("default screen `{}` ({}) could not start: {why}", spec.name, spec.kind));
                    }
                }
            }
        }
        if changed {
            self.send_draw_list(turn)?;
        }
        if !specs.is_empty() && self.pins.is_empty() {
            let detail =
                first_spawn_error.unwrap_or_else(|| Str::from_static("No bundled default screens could be started."));
            self.defaults = DefaultsState::Failed(detail);
        } else {
            self.defaults = DefaultsState::Ready;
        }
        turn.to(&self.subscribers).send(&self.standing())?;

        Ok(())
    }

    /// Holds the sender, and tells it where the board stands: nothing, when it is subscribed already, as it was told then
    /// and is told each change after.
    #[tell]
    fn subscribe(&mut self, _: BoardSubscribe, turn: &mut Turn<'_, Self, Speaks<Hearing>>) -> Result<(), Fault> {
        let subscriber = *turn.from();
        let added = self.subscribers.subscribe(turn, subscriber);
        if !added {
            return Ok(());
        }
        turn.to(subscriber).send(&self.standing())?;

        Ok(())
    }

    /// Pins a screen of `pin.kind` under `pin.name`, spawned from its kind's head under [`Pinned`].
    #[request]
    fn pin_screen(&mut self, pin: PinScreen, turn: &mut Turn<'_, Self>) -> Result<BoardReply, Fault> {
        let PinScreen { name, kind, layer, at } = pin;
        let layer = layer.unwrap_or_default();
        if self.pins.iter().any(|existing| existing.name == name) {
            return Ok(BoardReply::Refused(text!("a screen named `{name}` is already pinned")));
        }
        match self.spawn_pin(name, kind, layer, at, turn) {
            Ok(screen) => {
                self.send_draw_list(turn)?;
                turn.to(&self.subscribers).send(&BoardEvent::ScreenPinned(screen.clone()))?;
                Ok(BoardReply::Pinned(screen))
            }
            Err(why) => Ok(BoardReply::Refused(why)),
        }
    }

    /// Unpins `unpin.name`, sending [`Unpin`] to its actor and removing it from the draw list.
    #[request]
    fn unpin_screen(&mut self, unpin: UnpinScreen, turn: &mut Turn<'_, Self>) -> Result<BoardReply, Fault> {
        let Some(index) = self.pins.iter().position(|pin| pin.name == unpin.name) else {
            return Ok(BoardReply::Refused(text!("no screen named `{}` is pinned", unpin.name)));
        };
        let Pin { name, kind, layer, actor, .. } = self.pins.remove(index);
        turn.to(actor).send(&Unpin)?;
        self.send_draw_list(turn)?;
        turn.to(&self.subscribers).send(&BoardEvent::ScreenUnpinned { name, kind, layer })?;

        Ok(BoardReply::Done)
    }

    /// Moves `reorder.name` to `reorder.index` within its layer (or into `reorder.layer` when given) without respawning
    /// it.
    #[request]
    fn reorder_screen(&mut self, reorder: ReorderScreen, turn: &mut Turn<'_, Self>) -> Result<BoardReply, Fault> {
        let Some(from) = self.pins.iter().position(|pin| pin.name == reorder.name) else {
            return Ok(BoardReply::Refused(text!("no screen named `{}` is pinned", reorder.name)));
        };
        let mut pin = self.pins.remove(from);
        let prev_layer = pin.layer;
        if let Some(layer) = reorder.layer {
            pin.layer = layer;
        }
        let moved_board_boundary =
            prev_layer != pin.layer && (prev_layer == PinLayer::Board || pin.layer == PinLayer::Board);
        let moved_actor = pin.actor;
        let next_layer = pin.layer;
        let range = self.layer_range(pin.layer);
        let len = range.end - range.start;
        let offset = usize::try_from(reorder.index).unwrap_or(usize::MAX).min(len);
        let reordered = BoardEvent::ScreenReordered {
            name: pin.name.clone(),
            layer: pin.layer,
            index: u32::try_from(offset).unwrap_or(u32::MAX),
        };
        self.pins.insert(range.start + offset, pin);
        if moved_board_boundary {
            let viewport = if next_layer == PinLayer::Board {
                self.board_viewport()
            } else {
                self.viewport
            };
            turn.to(moved_actor).send(&Resize { viewport })?;
        }
        self.send_draw_list(turn)?;
        turn.to(&self.subscribers).send(&reordered)?;

        Ok(BoardReply::Done)
    }

    /// Lists all pinned screens in draw order from bottom to top.
    #[request]
    fn list_screens(&mut self, _: ListScreens, turn: &mut Turn<'_, Self>) -> Result<ScreenList, Fault> {
        Ok(ScreenList { board: turn.path().clone(), viewport: self.viewport, screens: self.screens() })
    }

    /// Forwards [`InspectScreen`] to the live pinned screen named `request.name`.
    #[request]
    fn inspect_screen(
        &mut self,
        request: InspectBoardScreen,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<BoardInspectReply>, Fault> {
        let Some(pin) = self.pins.iter().find(|pin| pin.name == request.name) else {
            return Ok(Reply::Now(BoardInspectReply::Refused(text!("no screen named `{}` is pinned", request.name))));
        };
        let Some(screen) = turn.cast::<Sandboxable>(pin.actor) else {
            return Ok(Reply::Now(BoardInspectReply::Refused(text!(
                "pinned screen `{}` ({}) does not support UI inspection",
                pin.name,
                pin.kind
            ))));
        };

        let call = self.allocate_call();
        let (held, later) = turn.hold();
        let inspect = InspectScreen {
            focus_path: request.focus_path,
            include_non_interactive: request.include_non_interactive.unwrap_or(true),
        };
        turn.to(screen).ask(&inspect, &BoardInspecting { call })?;
        self.inspecting.insert(call, held);

        Ok(Reply::Later(later))
    }

    /// Relays a pinned screen's [`ScreenInspected`] snapshot back to the caller.
    #[answer]
    fn inspected(
        &mut self,
        (answered, BoardInspecting { call }): (Answered<ScreenInspected>, BoardInspecting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(held) = self.inspecting.remove(&call) else {
            return Ok(());
        };
        let reply = match answered {
            Answered::Yes(snapshot) => BoardInspectReply::Inspected(snapshot),
            Answered::No(why) => BoardInspectReply::Refused(text!("pinned screen did not answer inspect: {why:?}")),
        };
        turn.answer(held, &reply)?;

        Ok(())
    }

    /// Forwards [`SandboxInput`] to the live pinned screen named `request.name`.
    #[request]
    fn drive_screen(
        &mut self,
        request: DriveBoardScreen,
        turn: &mut Turn<'_, Self>,
    ) -> Result<Reply<BoardDriveReply>, Fault> {
        let Some(pin) = self.pins.iter().find(|pin| pin.name == request.name) else {
            return Ok(Reply::Now(BoardDriveReply::Refused(text!("no screen named `{}` is pinned", request.name))));
        };
        let Some(screen) = turn.cast::<Sandboxable>(pin.actor) else {
            return Ok(Reply::Now(BoardDriveReply::Refused(text!(
                "pinned screen `{}` ({}) does not support synthetic UI input",
                pin.name,
                pin.kind
            ))));
        };

        let refusal_if_unapplied = match &request.action {
            SandboxAction::ClickPath { path } | SandboxAction::HoverPath { path } => {
                Some(text!("no visible hit target at path `{path}` on screen `{}`", request.name))
            }
            SandboxAction::ClickLabel { text: label } => {
                Some(text!("no visible interactive widget labeled `{label}` on screen `{}`", request.name))
            }
            _ => None,
        };

        let call = self.allocate_call();
        let (held, later) = turn.hold();
        let input = SandboxInput { action: request.action };
        turn.to(screen).ask(&input, &BoardDriving { call })?;
        self.driving.insert(call, PendingDrive { held, refusal_if_unapplied });

        Ok(Reply::Later(later))
    }

    /// Relays a pinned screen's [`SandboxInputApplied`] outcome back to the caller.
    #[answer]
    fn driven(
        &mut self,
        (answered, BoardDriving { call }): (Answered<SandboxInputApplied>, BoardDriving),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Some(pending) = self.driving.remove(&call) else {
            return Ok(());
        };
        let reply = match answered {
            Answered::Yes(applied) if !applied.applied => {
                pending.refusal_if_unapplied.map_or(BoardDriveReply::Applied(applied), BoardDriveReply::Refused)
            }
            Answered::Yes(applied) => BoardDriveReply::Applied(applied),
            Answered::No(why) => BoardDriveReply::Refused(text!("pinned screen did not answer input: {why:?}")),
        };
        turn.answer(pending.held, &reply)?;

        Ok(())
    }

    /// A subscriber has ended, and is dropped; or a pinned screen ended on its own or trapped, and is dropped from the
    /// board, the draw list updated, and each subscriber told.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.subscribers.ended(&ended);
        let gone = ended.actor().id();
        let Some(index) = self.pins.iter().position(|pin| pin.actor.id() == gone) else {
            return Ok(());
        };
        let Pin { name, kind, layer, .. } = self.pins.remove(index);
        self.send_draw_list(turn)?;
        // An ending whose cause the engine did not keep is counted closed, as the engine counts it.
        let faulted = matches!(ended.how(), How::Failed(_));
        turn.to(&self.subscribers).send(&BoardEvent::ScreenEnded { name, kind, layer, faulted })?;

        Ok(())
    }
}

impl<D: DefaultPins> CorkBoard<D> {
    /// Spawns a screen of `kind` under `name`, watches it, and inserts it into `layer` at `at` (or the top of `layer`
    /// when `at` is `None`). Caller sends the updated draw list.
    fn spawn_pin(
        &mut self,
        name: PinName,
        kind: KindName,
        layer: PinLayer,
        at: Option<u32>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<PinnedScreen, Str> {
        let slot = self.next;
        let viewport = if layer == PinLayer::Board {
            self.board_viewport()
        } else {
            self.viewport
        };
        let config = PinConfig { frame: self.frame, viewport, name: name.clone() };
        // Where the spawn stands the screen: a path too deep for it is refused as the spawn would refuse it.
        let path = turn
            .path()
            .child(&PathSegment::new(kind.clone(), &slot))
            .map_err(|_| refusal_text(&kind, &Refused::TooDeep))?;
        let actor =
            turn.spawn_named::<Pinned>(&kind, &slot, &config).map_err(|refused| refusal_text(&kind, &refused))?;
        self.next += 1;
        turn.watch(actor);
        let range = self.layer_range(layer);
        let len = range.end - range.start;
        let offset = at.map_or(len, |at| usize::try_from(at).unwrap_or(usize::MAX).min(len));
        let pin = Pin { name: name.clone(), kind: kind.clone(), layer, slot, actor, path: path.clone() };
        self.pins.insert(range.start + offset, pin);

        Ok(PinnedScreen { name, kind, layer, actor: path })
    }

    /// The draw list the board sends to `Renderer`: one `Entry::call_named` with `Area::WINDOW` per pinned screen in
    /// draw order.
    fn draw_list(&self) -> DrawList {
        let board_area = self.board_area();
        let entries = self
            .pins
            .iter()
            .filter(|pin| self.draws_pin(pin))
            .map(|pin| {
                let area = if pin.layer == PinLayer::Board {
                    board_area
                } else {
                    Area::WINDOW
                };
                Entry::call_named(&pin.kind, &pin.slot, area)
            })
            .collect();

        DrawList { entries }
    }

    /// Sends the board's current draw list to `Renderer`, calling each pinned screen in draw order with `Area::WINDOW`.
    fn send_draw_list(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Renderer>(())).send(&self.draw_list())?;

        Ok(())
    }
}

/// Human-readable refusal when `turn.spawn_named::<Pinned>` rejects `kind`.
fn refusal_text(kind: &KindName, refused: &Refused) -> Str {
    match refused {
        Refused::NoHead => text!("no code is published for `{kind}`: publish its module first"),
        Refused::Unplaced => {
            text!(
                "`{kind}` does not stand beneath `CorkBoard` keyed by `u64`: declare `#[actor(parent = Anywhere, key = u64, ...)]`"
            )
        }
        Refused::Nonconforming => text!("`{kind}` does not handle the `Pinned` protocol (`Resize` and `Unpin`)"),
        Refused::Config => text!("`{kind}` is not configured by `PinConfig` (`aether.ui.pin_config`)"),
        Refused::Missing(root) => text!("`{kind}` depends on missing root `{root}`"),
        Refused::Incompatible(root) => {
            text!("`{kind}` relies on a protocol that live root `{root}` does not keep")
        }
        Refused::Began(fault) => text!("`{kind}` failed in `begin`: {fault}"),
        other => text!("`{kind}` could not be pinned: {other:?}"),
    }
}

fn describe_default_failure(specs: &[DefaultSpec], answered: &Answered<Defaulted>) -> Str {
    match answered {
        Answered::Yes(Defaulted::Unfit { module }) => {
            if let Some(spec) = defaults::spec_for_module(specs, *module) {
                return text!(
                    "Bundled module `{}` ({}) was rejected by the runtime (guest ABI or module mismatch).",
                    spec.name,
                    spec.kind,
                );
            }

            text!("Bundled default module #{module} was rejected by the runtime (guest ABI or module mismatch).")
        }
        Answered::Yes(Defaulted::Twice { kind }) => {
            text!("Duplicate bundled default screen kind `{kind}` was rejected by the runtime.")
        }
        Answered::Yes(Defaulted::Refused) => {
            Str::from_static("Bundled default screens were refused by the runtime library.")
        }
        Answered::Yes(Defaulted::Stopped) => {
            Str::from_static("The runtime library stopped before default screens could load.")
        }
        Answered::Yes(Defaulted::Taken { .. }) => Str::empty(),
        Answered::No(why) => text!("The runtime library did not answer default screen registration ({why:?})."),
    }
}
