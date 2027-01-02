//! Host-side (`board` feature) runtime implementation of [`Screens`] and its `Library` default-pin bootstrap
//! (ADR-0054, ADR-0056, ADR-0059).

use super::defaults::{DefaultPins, DefaultSpec, spec_for_module};
use super::{BoardPinFilter, DefaultsState, Hearing, PendingDrive, Pin, Screens, SetActiveBoardPin, SetBoardViewport};
use crate::board::{
    BoardControl, BoardDriveReply, BoardEvent, BoardInspectReply, BoardReply, DriveBoardScreen, InspectBoardScreen,
    PinScreen, PinnedScreen, ReorderScreen, ScreenList, UnpinScreen,
};
use crate::{
    InspectScreen, PinConfig, PinLayer, PinMode, PinName, Pinned, Resize, SandboxAction, SandboxInput,
    SandboxInputApplied, Sandboxable, ScreenInspected, Unpin, Viewport,
};
use aethereal_actor::{
    Actor, Answer, Answered, Beginning, Bytes, DependsOn, Ended, Fault, How, Level, ProtocolRef, Receives, Refused,
    Reply, Spawn, Speaks, Subscribers, Turn, path,
};
use aethereal_data::{Bound, KindName, PathSegment, Plain, Str, text};
use aethereal_library::{Defaulted, Defaults, Library};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::Renderer;
use aethereal_render::draw_list::{Area, DrawList, Entry};
use aethereal_render::frame::Frame;
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_window::{self as window, Event, InitialWindow, InitialWindows};
use core::marker::PhantomData;
use core::ops::Range;
use std::collections::BTreeMap;

/// Context kept for [`Screens`]'s startup [`Defaults`] ask of [`Library`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.screens_defaulting")]
pub struct Defaulting;

/// Fault raised when the engine's blob store refuses a bundled default guest module at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.default_blob_refused")]
struct DefaultBlobRefused;

/// What [`Screens`] is configured with: the window it hosts screens on and whether pinned screens run live or
/// inside an isolated offscreen environment.
#[derive(Bound)]
#[kind(name = "aether.ui.screens_config")]
pub struct ScreensConfig {
    pub window: InitialWindow,
    pub mode: PinMode,
}

impl ScreensConfig {
    /// Configuration for a live desktop window board.
    #[must_use]
    pub const fn live(window: InitialWindow) -> Self {
        Self { window, mode: PinMode::Live }
    }

    /// Configuration for an isolated offscreen environment board.
    #[must_use]
    pub const fn offscreen(window: InitialWindow) -> Self {
        Self { window, mode: PinMode::Offscreen }
    }
}

/// Context kept while forwarding [`InspectScreen`] to a live pinned screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.screens_inspecting")]
pub struct BoardInspecting {
    pub(super) call: u64,
}

/// Context kept while forwarding [`SandboxInput`] to a live pinned screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.screens_driving")]
pub struct BoardDriving {
    pub(super) call: u64,
}

/// Bootstraps [`Screens`] on the program's first window and provides its [`BoardControl`] capability.
impl<H: Host, D: DefaultPins> Bootstrap<H> for Screens<D> {
    const SECTION: &'static str = "screens";
    type Settings = ();
    type Needs = (InitialWindows,);
    type Provides = (ProtocolRef<BoardControl>,);

    async fn bootstrap(
        (): (),
        (windows,): (InitialWindows,),
        cx: &mut Bootstrapping<'_, H, Self>,
    ) -> Result<Self::Provides, Unbuilt> {
        let board = cx.begin(&(), ScreensConfig::live(windows.first()))?;

        Ok((board.protocol(),))
    }
}

/// Puts each unique module byte slice in `specs` as a blob and sends one [`Defaults`] ask to [`Library`].
fn ask_library<B, I>(specs: &[DefaultSpec], turn: &mut Beginning<'_, B>) -> Result<(), Fault>
where
    B: Actor + Receives<Answer<Defaulted, Defaulting>> + DependsOn<Library, I>,
{
    let mut unique: Vec<&'static [u8]> = Vec::with_capacity(specs.len());
    for spec in specs {
        if !unique.contains(&spec.wasm) {
            unique.push(spec.wasm);
        }
    }
    let mut modules: Vec<Bytes> = Vec::with_capacity(unique.len());
    for wasm in unique {
        let Ok(blob) = turn.put(wasm.to_vec()) else {
            return Err(Fault::new(&DefaultBlobRefused)?);
        };
        modules.push(blob);
    }
    turn.to(path::<Library>(())).ask(&Defaults { modules }, &Defaulting)?;

    Ok(())
}

impl<D> Screens<D> {
    /// Where the board stands, as a subscriber is told it.
    pub(super) fn standing(&self) -> BoardEvent {
        match &self.defaults {
            DefaultsState::Loading => BoardEvent::Loading,
            DefaultsState::Ready => BoardEvent::Ready { screens: self.screens() },
            DefaultsState::Failed(detail) => BoardEvent::DefaultsFailed { detail: detail.clone() },
        }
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
    pub(super) fn board_area(&self) -> Area {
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

    /// Allocates the next monotonic call identifier.
    fn allocate_call(&mut self) -> u64 {
        let call = self.next_call;
        self.next_call += 1;

        call
    }

    /// The half-open index range in `self.pins` belonging to `layer`.
    fn layer_range(&self, layer: PinLayer) -> Range<usize> {
        let start = self.pins.iter().position(|pin| pin.layer >= layer).unwrap_or(self.pins.len());
        let end =
            self.pins[start..].iter().position(|pin| pin.layer > layer).map_or(self.pins.len(), |off| start + off);

        start..end
    }
}

impl<D: DefaultPins> Screens<D> {
    /// Subscribes to the window, submits any bundled [`DefaultPins`] to `Library`, and sends an empty initial draw
    /// list.
    pub(super) fn handle_begin(config: ScreensConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        turn.to(config.window.actor()).send(&window::Subscribe)?;
        let specs = D::specs();
        let defaults = if specs.is_empty() {
            DefaultsState::Ready
        } else {
            ask_library(&specs, turn)?;
            DefaultsState::Loading
        };
        turn.to(path::<Renderer>(())).send(&DrawList { entries: Vec::new() })?;

        Ok(Self {
            frame: Frame::Main(config.window.id()),
            viewport: Viewport::window(1, 1, 1.0),
            mode: config.mode,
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
    pub(super) fn handle_event(&mut self, event: Event, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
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
    pub(super) fn handle_set_board_viewport(
        &mut self,
        msg: SetBoardViewport,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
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
    pub(super) fn handle_set_active_board_pin(
        &mut self,
        msg: SetActiveBoardPin,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        if self.active_board_pin == msg.filter {
            return Ok(());
        }
        self.active_board_pin = msg.filter;
        self.send_draw_list(turn)
    }

    /// Once `Library` has taken the board's bundled defaults (after `Code`), pins each default screen in its declared
    /// layer, and tells each subscriber the board is ready with them.
    pub(super) fn handle_defaulted(
        &mut self,
        answered: Answered<Defaulted>,
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        let specs = D::specs();
        let Answered::Yes(Defaulted::Taken { .. }) = answered else {
            let detail = describe_default_failure(&specs, &answered);
            turn.log(Level::Error, format_args!("Screens defaults were not taken by library: {answered:?}"));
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

    /// Holds the sender and sends the current board standing.
    pub(super) fn handle_subscribe(&mut self, turn: &mut Turn<'_, Self, Speaks<Hearing>>) -> Result<(), Fault> {
        let subscriber = *turn.from();
        let added = self.subscribers.subscribe(turn, subscriber);
        if !added {
            return Ok(());
        }
        turn.to(subscriber).send(&self.standing())?;

        Ok(())
    }

    /// Pins a screen of `pin.kind` under `pin.name`, spawned from its kind's head under [`Pinned`].
    pub(super) fn handle_pin_screen(&mut self, pin: PinScreen, turn: &mut Turn<'_, Self>) -> Result<BoardReply, Fault> {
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
    pub(super) fn handle_unpin_screen(
        &mut self,
        unpin: UnpinScreen,
        turn: &mut Turn<'_, Self>,
    ) -> Result<BoardReply, Fault> {
        let Some(index) = self.pins.iter().position(|pin| pin.name == unpin.name) else {
            return Ok(BoardReply::Refused(text!("no screen named `{}` is pinned", unpin.name)));
        };
        let Pin { name, kind, layer, actor, .. } = self.pins.remove(index);
        turn.to(actor).send(&Unpin)?;
        self.send_draw_list(turn)?;
        turn.to(&self.subscribers).send(&BoardEvent::ScreenUnpinned { name, kind, layer })?;

        Ok(BoardReply::Done)
    }

    /// Moves `reorder.name` to `reorder.index` within its layer (or into `reorder.layer` when given).
    pub(super) fn handle_reorder_screen(
        &mut self,
        reorder: ReorderScreen,
        turn: &mut Turn<'_, Self>,
    ) -> Result<BoardReply, Fault> {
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
    pub(super) fn handle_list_screens(&self, turn: &Turn<'_, Self>) -> ScreenList {
        ScreenList { board: turn.path().clone(), viewport: self.viewport, screens: self.screens() }
    }

    /// Forwards [`InspectScreen`] to the live pinned screen named `request.name`.
    pub(super) fn handle_inspect_screen(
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
    pub(super) fn handle_inspected(
        &mut self,
        answered: Answered<ScreenInspected>,
        call: u64,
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
    pub(super) fn handle_drive_screen(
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
    pub(super) fn handle_driven(
        &mut self,
        answered: Answered<SandboxInputApplied>,
        call: u64,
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

    /// Cleans up an ended subscriber or pinned screen and updates the draw list.
    pub(super) fn handle_ended(&mut self, ended: Ended, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.subscribers.ended(&ended);
        let gone = ended.actor().id();
        let Some(index) = self.pins.iter().position(|pin| pin.actor.id() == gone) else {
            return Ok(());
        };
        let Pin { name, kind, layer, .. } = self.pins.remove(index);
        self.send_draw_list(turn)?;
        let faulted = matches!(ended.how(), How::Failed(_));
        turn.to(&self.subscribers).send(&BoardEvent::ScreenEnded { name, kind, layer, faulted })?;

        Ok(())
    }

    /// Spawns a screen of `kind` under `name`, watches it, and inserts it into `layer` at `at`.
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
        let config = PinConfig { frame: self.frame, viewport, name: name.clone(), mode: self.mode };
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

    /// The draw list the board sends to `Renderer`: one `Entry::call_named` per pinned screen in draw order.
    pub(super) fn draw_list(&self) -> DrawList {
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

    /// Sends the board's current draw list to `Renderer`.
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
                "`{kind}` does not stand beneath `Screens` keyed by `u64`: declare `#[actor(parent = Anywhere, key = u64, ...)]`"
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
            if let Some(spec) = spec_for_module(specs, *module) {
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
