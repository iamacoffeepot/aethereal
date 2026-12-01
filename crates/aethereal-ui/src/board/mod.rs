//! A dynamic draw-list host for guest screens (ADR-0056, ADR-0059): [`CorkBoard`] is a root actor on the program's
//! first window that spawns published guest screens by [`KindName`] under the [`Pinned`] protocol, passes each the full
//! window [`Viewport`] via [`Area::WINDOW`] and [`Resize`], keeps them in draw order, and cleans up any that exit or
//! trap.
//!
//! ```text
//! pin_screen <name> <kind> [--at <index>] ──> turn.spawn_named::<Pinned> ──> DrawList (Entry::call_named, Area::WINDOW)
//! window Event::Resized ──> Resize { viewport } to every pinned screen
//! unpin_screen <name>   ──> Unpin to screen, removed from DrawList
//! pinned screen ends    ──> #[ended] removes it from DrawList
//! ```

mod kinds;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod tools;

pub use kinds::{BoardReply, ListScreens, PinScreen, PinnedScreen, ReorderScreen, ScreenList, UnpinScreen};
pub use tools::{Answering, CorkBoardTools, CorkBoardToolsConfig};

use crate::{PinConfig, PinName, Pinned, Resize, Unpin, Viewport};
use aethereal_actor::{Answered, Beginning, Ended, Fault, Level, ProtocolRef, Refused, Turn, actor, path};
use aethereal_data::{Bound, Kind, KindName, Plain};
use aethereal_render::Renderer;
use aethereal_render::draw_list::{Area, DrawList, Entry};
use aethereal_render::frame::Frame;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_tools::{Offer, Offered, Tool, Tools, Unlisted};
use aethereal_window::{self as window, Event, InitialWindow, InitialWindows};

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
    /// Monotonic actor key (`key = u64`), so unpinning or crashing a named screen never burns its [`PinName`].
    slot: u64,
    actor: ProtocolRef<Pinned>,
}

/// Bootstraps [`CorkBoard`] on the program's first window.
impl<H: Host> Bootstrap<H> for CorkBoard {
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

/// A dynamic root that pins published guest screens onto a window in draw order, each rendering across the full window
/// (`Area::WINDOW`) as though it were listed directly in `.draws::<(...)>()`.
#[derive(Bound)]
#[kind(name = "aether.ui.cork_board")]
pub struct CorkBoard {
    frame: Frame,
    viewport: Viewport,
    pins: Vec<Pin>,
    next: u64,
}

impl CorkBoard {
    /// The pinned screens in draw order, from bottom to top.
    #[must_use]
    pub fn screens(&self) -> Vec<PinnedScreen> {
        self.pins.iter().map(|pin| PinnedScreen { name: pin.name.clone(), kind: pin.kind.clone() }).collect()
    }

    /// The current window viewport tracked by the board.
    #[must_use]
    pub const fn viewport(&self) -> Viewport {
        self.viewport
    }
}

#[actor(depends(Renderer, Tools), spawns(Pinned, CorkBoardTools))]
impl CorkBoard {
    /// Subscribes to the window, spawns and offers [`CorkBoardTools`], and sends an empty initial draw list.
    fn begin(config: CorkBoardConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(config.window.actor()).send(&window::Subscribe)?;
        let Ok(worker) = turn.spawn::<CorkBoardTools>(&(), CorkBoardToolsConfig) else {
            return Err(Fault::new(&Unlisted::Unspawned(CorkBoardTools::NAME.to_string()))?);
        };
        let offer = Offer { tools: CorkBoardTools::sheets(), worker: CorkBoardTools::worker(worker) };
        turn.to(path::<Tools>(())).ask(&offer, &Offering)?;
        turn.to(path::<Renderer>(())).send(&DrawList { entries: Vec::new() })?;

        Ok(Self {
            frame: Frame::Main(config.window.id()),
            viewport: Viewport::window(1, 1, 1.0),
            pins: Vec::new(),
            next: 0,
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

    /// Pins a screen of `pin.kind` under `pin.name`, spawned from its kind's head under [`Pinned`].
    #[request]
    fn pin_screen(&mut self, pin: PinScreen, turn: &mut Turn<'_, Self>) -> Result<BoardReply, Fault> {
        let PinScreen { name, kind, at } = pin;
        if self.pins.iter().any(|existing| existing.name == name) {
            return Ok(BoardReply::Refused(format!("a screen named `{name}` is already pinned")));
        }
        let slot = self.next;
        let config = PinConfig { frame: self.frame, viewport: self.viewport, name: name.clone() };
        let actor = match turn.spawn_named::<Pinned>(&kind, &slot, &config) {
            Ok(actor) => actor,
            Err(refused) => return Ok(BoardReply::Refused(refusal_text(&kind, &refused))),
        };
        self.next += 1;
        turn.watch(actor);
        let index = at.map_or(self.pins.len(), |at| usize::try_from(at).unwrap_or(usize::MAX).min(self.pins.len()));
        self.pins.insert(index, Pin { name: name.clone(), kind: kind.clone(), slot, actor });
        self.send_draw_list(turn)?;

        Ok(BoardReply::Pinned(PinnedScreen { name, kind }))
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

    /// Moves `reorder.name` to `reorder.index` in draw order without respawning it.
    #[request]
    fn reorder_screen(&mut self, reorder: ReorderScreen, turn: &mut Turn<'_, Self>) -> Result<BoardReply, Fault> {
        let Some(from) = self.pins.iter().position(|pin| pin.name == reorder.name) else {
            return Ok(BoardReply::Refused(format!("no screen named `{}` is pinned", reorder.name)));
        };
        let pin = self.pins.remove(from);
        let to = usize::try_from(reorder.index).unwrap_or(usize::MAX).min(self.pins.len());
        self.pins.insert(to, pin);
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

impl CorkBoard {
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
