//! What actors and tools ask of the corkboard, `CorkBoard`, what it answers, and what it tells its subscribers: plain
//! data, and each tool's spec, built without the `board` feature, so a program that only calls the board's tools names
//! them here.

use crate::{PinLayer, PinName, SandboxAction, SandboxInputApplied, ScreenInspected, Viewport};
use aethereal_actor::protocol;
use aethereal_data::{ActorPath, KindName, Plain, Str};
use aethereal_tools::{Done, ToolSpec};

/// The protocol `CorkBoard` speaks to its tools worker and any other controller, regardless of its
/// default-pin type parameter.
#[protocol(
    PinScreen(answers = BoardReply),
    UnpinScreen(answers = BoardReply),
    ReorderScreen(answers = BoardReply),
    ListScreens(answers = ScreenList),
    InspectBoardScreen(answers = BoardInspectReply),
    DriveBoardScreen(answers = BoardDriveReply),
)]
pub struct BoardControl;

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
    /// Which draw-order layer to place the screen in (`back`, `board`, or `top`; defaults to `board`).
    #[flag(short = 'l')]
    pub layer: Option<PinLayer>,
    /// Where within its layer to insert the screen (0 is bottom of that layer): appended to the top of its layer when
    /// left out.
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

/// Moves the pinned screen named `name` to `index` within its layer (or into `layer` when specified), without
/// respawning it: answered with [`BoardReply::Done`] or [`BoardReply::Refused`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.reorder_screen")]
pub struct ReorderScreen {
    /// The pinned screen's name on the board.
    #[flag(position)]
    pub name: PinName,
    /// The target index within its layer (0 is bottom of that layer; clamped to the top if past the end).
    #[flag(position)]
    pub index: u32,
    /// Optional new draw-order layer (`back`, `board`, or `top`); keeps the screen's current layer when left out.
    #[flag(short = 'l')]
    pub layer: Option<PinLayer>,
}

/// Lists every screen pinned on the board, in draw order from bottom to top: answered with [`ScreenList`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.list_screens")]
pub struct ListScreens;

/// Inspects a live pinned screen's laid-out widget tree and deterministic UX/layout audit findings: answered with
/// [`BoardInspectReply`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.inspect_board_screen")]
pub struct InspectBoardScreen {
    /// The pinned screen's name on the board (as reported by `list_screens`, e.g. `desk`).
    #[flag(position)]
    pub name: PinName,
    /// Optional canonical `KeyPath` string (as returned by X-ray or a prior inspection) to scope the report.
    #[flag(short = 'f')]
    pub focus_path: Option<Str>,
    /// Whether to include non-interactive nodes in the snapshot (defaults to `true`).
    pub include_non_interactive: Option<bool>,
}

/// Dispatches a semantic or synthetic pointer/keyboard action directly into a live pinned screen on the board:
/// answered with [`BoardDriveReply`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.drive_board_screen")]
pub struct DriveBoardScreen {
    /// The pinned screen's name on the board (as reported by `list_screens`, e.g. `desk`).
    pub name: PinName,
    /// Semantic or synthetic interaction (`ClickPath`, `HoverPath`, `ClickLabel`, `ClickAt`, `HoverAt`, `WheelAt`,
    /// `Key`, `TypeText`) to dispatch onto the pinned screen.
    pub action: SandboxAction,
}

/// One pinned screen on the board, as `list_screens` and `pin_screen` report it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.pinned_screen")]
pub struct PinnedScreen {
    pub name: PinName,
    pub kind: KindName,
    pub layer: PinLayer,
    /// Where the screen's actor stands: beneath the board, keyed by the slot it was spawned into, so a screen pinned
    /// again under the same name stands somewhere new (ADR-0008).
    pub actor: ActorPath,
}

/// Every screen pinned on the board, in draw order from bottom to top, with where the board stands and the window
/// every screen spans.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.screen_list")]
pub struct ScreenList {
    /// Where the board stands: every screen's actor stands directly beneath it.
    pub board: ActorPath,
    /// The window viewport each screen is handed and draws across (`Area::WINDOW`).
    pub viewport: Viewport,
    pub screens: Vec<PinnedScreen>,
}

/// Asks `CorkBoard` to tell the sender each [`BoardEvent`]: where its defaults stand at once, then each change to what
/// is pinned. The sender must handle [`BoardEvent`], and is let go as it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.board_subscribe")]
pub struct BoardSubscribe;

/// What `CorkBoard` tells each actor that sent it [`BoardSubscribe`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.board_event")]
pub enum BoardEvent {
    /// Its bundled defaults are still being registered with the library and pinned.
    Loading,
    /// Its defaults have settled, or it declares none: every screen pinned, in draw order from bottom to top.
    Ready { screens: Vec<PinnedScreen> },
    /// A screen was pinned.
    ScreenPinned(PinnedScreen),
    /// A screen was unpinned through `unpin_screen`.
    ScreenUnpinned { name: PinName, kind: KindName, layer: PinLayer },
    /// A screen was moved to `index` within `layer`, its layer after the move.
    ScreenReordered { name: PinName, layer: PinLayer, index: u32 },
    /// A pinned screen ended on its own: closing itself, or `faulted` when a turn of its own failed or trapped.
    ScreenEnded { name: PinName, kind: KindName, layer: PinLayer, faulted: bool },
}

/// What `CorkBoard` answers to [`PinScreen`], [`UnpinScreen`], and [`ReorderScreen`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.board_reply")]
pub enum BoardReply {
    Done,
    Pinned(PinnedScreen),
    Refused(Str),
}

/// What `CorkBoard` answers to [`InspectBoardScreen`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.board_inspect_reply")]
pub enum BoardInspectReply {
    Inspected(ScreenInspected),
    Refused(Str),
}

/// What `CorkBoard` answers to [`DriveBoardScreen`].
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.ui.board_drive_reply")]
pub enum BoardDriveReply {
    Applied(SandboxInputApplied),
    Refused(Str),
}

/// `pin_screen`.
impl ToolSpec for PinScreen {
    const NAME: &'static str = "pin_screen";
    const DOC: &'static str = "Pins a screen of `kind` onto the window under `name`, spawning it from the library's \
        current head for `kind` with `PinConfig` under the `Pinned` protocol (`Resize`, `Unpin`). Each pinned screen \
        receives the full window viewport and draws in its `layer` (`back`, `board`, or `top`; defaults to `board`), \
        appended to the top of that layer when `at` is omitted.";
    type Input = Self;
    type Output = PinnedScreen;
}

/// `unpin_screen`.
impl ToolSpec for UnpinScreen {
    const NAME: &'static str = "unpin_screen";
    const DOC: &'static str = "Unpins the screen named `name` from the board, sending it `Unpin` and removing it from \
        the draw list.";
    type Input = Self;
    type Output = Done;
}

/// `reorder_screen`.
impl ToolSpec for ReorderScreen {
    const NAME: &'static str = "reorder_screen";
    const DOC: &'static str = "Moves the pinned screen named `name` to `index` within its layer (or into `layer` when \
        specified, clamped to the top of that layer) without respawning it.";
    type Input = Self;
    type Output = Done;
}

/// `list_screens`.
impl ToolSpec for ListScreens {
    const NAME: &'static str = "list_screens";
    const DOC: &'static str = "Lists every screen currently pinned on the board, in draw order from bottom (`back`) \
        to top (`top`), each with its `name`, `kind`, `layer`, and the `actor` path it stands at beneath the board; \
        with the board's own path and the window `viewport` every screen spans.";
    type Input = Self;
    type Output = ScreenList;
}

/// `inspect_screen`.
impl ToolSpec for InspectBoardScreen {
    const NAME: &'static str = "inspect_screen";
    const DOC: &'static str = "Returns the laid-out widget tree (path, name, text, bounds, clip visibility, \
        interactivity) and deterministic UX/layout audit findings (viewport overflow, clipped content, overlapping, \
        zero-size, or small hit targets, popup surface blend, low-contrast text) for a live pinned screen on the \
        board. Pass `focus_path` to scope inspection to a widget subtree, or `include_non_interactive: false` for \
        interactive controls only.";
    type Input = Self;
    type Output = ScreenInspected;
}

/// `drive_screen`.
impl ToolSpec for DriveBoardScreen {
    const NAME: &'static str = "drive_screen";
    const DOC: &'static str = "Dispatches a semantic or synthetic UI action (`ClickPath`, `HoverPath`, `ClickLabel`, \
        `ClickAt`, `HoverAt`, `WheelAt`, `Key`, `TypeText`) directly into a live pinned screen on the board without \
        pixel-coordinate guessing. Returns hit target, focus metadata, and raised event count.";
    type Input = Self;
    type Output = SandboxInputApplied;
}
