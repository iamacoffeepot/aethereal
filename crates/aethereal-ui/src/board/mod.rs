//! A dynamic draw-list host for guest screens (ADR-0054, ADR-0056, ADR-0059): [`CorkBoard`] is a root actor on the
//! program's first window that spawns published guest screens by [`KindName`] under the [`Pinned`] protocol, passes
//! each the full window [`Viewport`] via [`Area::WINDOW`] and [`Resize`], keeps them in layered draw order
//! ([`PinLayer::Back`], [`PinLayer::Board`], [`PinLayer::Top`]), optionally publishes and pins bundled [`DefaultPins`]
//! through `Library` on startup, and cleans up any that exit or trap.
//!
//! ```text
//! CorkBoard<(Bg, Overlay)> begin ──> Library::Defaults ──> Defaulted::Taken ──> auto-pin defaults in their layers
//! pin_screen <name> <kind> [--layer back|board|top] [--at <index>] ──> turn.spawn_named::<Pinned> ──> DrawList
//! window Event::Resized ──> Resize { viewport } to every pinned screen
//! unpin_screen <name>   ──> Unpin to screen, removed from DrawList
//! pinned screen ends    ──> #[ended] removes it from DrawList
//! ```

mod defaults;
mod kinds;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod tools;

pub use defaults::{DefaultPins, DefaultSpec, Defaulting};
pub use kinds::{
    BoardControl, BoardReply, ListScreens, PinScreen, PinnedScreen, ReorderScreen, ScreenList, UnpinScreen,
};
pub use tools::{Answering, CorkBoardTools, CorkBoardToolsConfig};

use crate::{PinConfig, PinLayer, PinName, Pinned, Resize, Unpin, Viewport};
use aethereal_actor::{Answered, Beginning, Ended, Fault, Level, ProtocolRef, Refused, Spawn, Turn, actor, path};
use aethereal_data::{
    Bound, Boundary, Decode, DecodeError, Encode, EncodeError, Field, Kind, KindName, Plain, Reader, Schema, Shape,
    Str, Writer,
};
use aethereal_library::{Defaulted, Library};
use aethereal_render::Renderer;
use aethereal_render::draw_list::{Area, DrawList, Entry};
use aethereal_render::frame::Frame;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{Offer, Offered, Tools, Unlisted};
use aethereal_window::{self as window, Event, InitialWindow, InitialWindows};
use core::marker::PhantomData;
use core::ops::Range;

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

/// One live screen pinned on [`CorkBoard`].
#[derive(Debug, Bound)]
struct Pin {
    name: PinName,
    kind: KindName,
    layer: PinLayer,
    /// Monotonic actor key (`key = u64`), so unpinning or crashing a named screen never burns its [`PinName`].
    slot: u64,
    actor: ProtocolRef<Pinned>,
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
    pins: Vec<Pin>,
    next: u64,
    defaults: PhantomData<fn() -> D>,
}

impl<D> Schema for CorkBoard<D> {
    const SHAPE: Shape = Shape::Struct {
        name: "CorkBoard",
        fields: &[
            Field { name: "frame", shape: Frame::SHAPE },
            Field { name: "viewport", shape: Viewport::SHAPE },
            Field { name: "pins", shape: Vec::<Pin>::SHAPE },
            Field { name: "next", shape: u64::SHAPE },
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
    Vec<Pin>: Encode<B>,
    u64: Encode<B>,
{
    fn encode(&self, out: &mut Writer<'_, B>) -> Result<(), EncodeError> {
        self.frame.encode(out)?;
        self.viewport.encode(out)?;
        self.pins.encode(out)?;
        self.next.encode(out)
    }
}

impl<D, B: Boundary> Decode<B> for CorkBoard<D>
where
    Frame: Decode<B>,
    Viewport: Decode<B>,
    Vec<Pin>: Decode<B>,
    u64: Decode<B>,
{
    fn decode(input: &mut Reader<'_, B>) -> Result<Self, DecodeError> {
        Ok(Self {
            frame: Frame::decode(input)?,
            viewport: Viewport::decode(input)?,
            pins: Vec::decode(input)?,
            next: u64::decode(input)?,
            defaults: PhantomData,
        })
    }
}

impl<D> CorkBoard<D> {
    /// The pinned screens in draw order, from bottom (`Back`) to top (`Top`).
    #[must_use]
    pub fn screens(&self) -> Vec<PinnedScreen> {
        self.pins
            .iter()
            .map(|pin| PinnedScreen { name: pin.name.clone(), kind: pin.kind.clone(), layer: pin.layer })
            .collect()
    }

    /// The current window viewport tracked by the board.
    #[must_use]
    pub const fn viewport(&self) -> Viewport {
        self.viewport
    }

    /// The half-open index range in `self.pins` belonging to `layer` (empty at its insertion point when the layer has
    /// no pins).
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
        let offer = Offer { tools: CorkBoardTools::sheets(), worker: CorkBoardTools::worker(worker) };
        turn.to(path::<Tools>(())).ask(&offer, &Offering)?;
        let specs = D::specs();
        if !specs.is_empty() {
            defaults::ask_library(&specs, turn)?;
        }
        turn.to(path::<Renderer>(())).send(&DrawList { entries: Vec::new() })?;

        Ok(Self {
            frame: Frame::Main(config.window.id()),
            viewport: Viewport::window(1, 1, 1.0),
            pins: Vec::new(),
            next: 0,
            defaults: PhantomData,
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
        self.viewport = viewport;
        let resize = Resize { viewport };
        for pin in &self.pins {
            turn.to(pin.actor).send(&resize)?;
        }

        Ok(())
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
    /// layer.
    #[answer]
    fn defaulted(
        &mut self,
        (answered, Defaulting): (Answered<Defaulted>, Defaulting),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let Answered::Yes(Defaulted::Taken { .. }) = answered else {
            turn.log(Level::Error, format_args!("corkboard defaults were not taken by library: {answered:?}"));
            return Ok(());
        };
        let mut changed = false;
        for spec in D::specs() {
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
                }
            }
        }
        if changed {
            self.send_draw_list(turn)?;
        }

        Ok(())
    }

    /// Pins a screen of `pin.kind` under `pin.name`, spawned from its kind's head under [`Pinned`].
    #[request]
    fn pin_screen(&mut self, pin: PinScreen, turn: &mut Turn<'_, Self>) -> Result<BoardReply, Fault> {
        let PinScreen { name, kind, layer, at } = pin;
        let layer = layer.unwrap_or_default();
        if self.pins.iter().any(|existing| existing.name == name) {
            return Ok(BoardReply::Refused(format!("a screen named `{name}` is already pinned")));
        }
        match self.spawn_pin(name, kind, layer, at, turn) {
            Ok(screen) => {
                self.send_draw_list(turn)?;
                Ok(BoardReply::Pinned(screen))
            }
            Err(why) => Ok(BoardReply::Refused(why)),
        }
    }

    /// Unpins `unpin.name`, sending [`Unpin`] to its actor and removing it from the draw list.
    #[request]
    fn unpin_screen(&mut self, unpin: UnpinScreen, turn: &mut Turn<'_, Self>) -> Result<BoardReply, Fault> {
        let Some(index) = self.pins.iter().position(|pin| pin.name == unpin.name) else {
            return Ok(BoardReply::Refused(format!("no screen named `{}` is pinned", unpin.name)));
        };
        let pin = self.pins.remove(index);
        turn.to(pin.actor).send(&Unpin)?;
        self.send_draw_list(turn)?;

        Ok(BoardReply::Done)
    }

    /// Moves `reorder.name` to `reorder.index` within its layer (or into `reorder.layer` when given) without respawning
    /// it.
    #[request]
    fn reorder_screen(&mut self, reorder: ReorderScreen, turn: &mut Turn<'_, Self>) -> Result<BoardReply, Fault> {
        let Some(from) = self.pins.iter().position(|pin| pin.name == reorder.name) else {
            return Ok(BoardReply::Refused(format!("no screen named `{}` is pinned", reorder.name)));
        };
        let mut pin = self.pins.remove(from);
        if let Some(layer) = reorder.layer {
            pin.layer = layer;
        }
        let range = self.layer_range(pin.layer);
        let len = range.end - range.start;
        let offset = usize::try_from(reorder.index).unwrap_or(usize::MAX).min(len);
        self.pins.insert(range.start + offset, pin);
        self.send_draw_list(turn)?;

        Ok(BoardReply::Done)
    }

    /// Lists all pinned screens in draw order from bottom to top.
    #[request]
    fn list_screens(&mut self, _: ListScreens) -> Result<ScreenList, Fault> {
        Ok(ScreenList { screens: self.screens() })
    }

    /// A pinned screen ended on its own or trapped: drop it from the board and update the draw list.
    #[ended]
    fn ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let gone = ended.actor().id();
        let before = self.pins.len();
        self.pins.retain(|pin| pin.actor.id() != gone);
        if self.pins.len() != before {
            self.send_draw_list(turn)?;
        }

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
    ) -> Result<PinnedScreen, String> {
        let slot = self.next;
        let config = PinConfig { frame: self.frame, viewport: self.viewport, name: name.clone() };
        let actor =
            turn.spawn_named::<Pinned>(&kind, &slot, &config).map_err(|refused| refusal_text(&kind, &refused))?;
        self.next += 1;
        turn.watch(actor);
        let range = self.layer_range(layer);
        let len = range.end - range.start;
        let offset = at.map_or(len, |at| usize::try_from(at).unwrap_or(usize::MAX).min(len));
        self.pins.insert(range.start + offset, Pin { name: name.clone(), kind: kind.clone(), layer, slot, actor });

        Ok(PinnedScreen { name, kind, layer })
    }

    /// The draw list the board sends to `Renderer`: one `Entry::call_named` with `Area::WINDOW` per pinned screen in
    /// draw order.
    fn draw_list(&self) -> DrawList {
        let entries = self.pins.iter().map(|pin| Entry::call_named(&pin.kind, &pin.slot, Area::WINDOW)).collect();

        DrawList { entries }
    }

    /// Sends the board's current draw list to `Renderer`, calling each pinned screen in draw order with `Area::WINDOW`.
    fn send_draw_list(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.to(path::<Renderer>(())).send(&self.draw_list())?;

        Ok(())
    }
}

/// Human-readable refusal when `turn.spawn_named::<Pinned>` rejects `kind`.
fn refusal_text(kind: &KindName, refused: &Refused) -> String {
    match refused {
        Refused::NoHead => format!("no code is published for `{kind}`: publish its module first"),
        Refused::Unplaced => {
            format!(
                "`{kind}` does not stand beneath `CorkBoard` keyed by `u64`: declare `#[actor(parent = Anywhere, key = u64, ...)]`"
            )
        }
        Refused::Nonconforming => format!("`{kind}` does not handle the `Pinned` protocol (`Resize` and `Unpin`)"),
        Refused::Config => format!("`{kind}` is not configured by `PinConfig` (`aether.ui.pin_config`)"),
        Refused::Missing(root) => format!("`{kind}` depends on missing root `{root}`"),
        Refused::Began(fault) => format!("`{kind}` failed in `begin`: {fault:?}"),
        other => format!("`{kind}` could not be pinned: {other:?}"),
    }
}
