//! What an actor asks the window root, to open or close a window, set the mode it is shown in, resize or move it, or
//! let its input method compose while the program runs, and how it is answered (ADR-0027, ADR-0047, ADR-0051).

use crate::event::{Mode, Surface};
use crate::window::WindowId;
use aethereal_data::{Plain, Str};

/// A size in the host's logical pixels: the size a person sees whatever the screen, which its scale turns into the
/// surface's pixels once the window is on one.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Logical {
    pub width: f64,
    pub height: f64,
}

/// Asks the window root for a window titled `title`, opened at `size` in the host's logical pixels: answered with
/// [`Opened`] once the host has made it, or would not.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.windows.open_window")]
pub struct OpenWindow {
    pub title: Str,
    pub size: Logical,
}

/// What became of a window asked for.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.windows.opened")]
pub enum Opened {
    /// It is open, as `window`, its actor reached at `path::<Window>(window)`, its surface as it was opened: its size
    /// in its pixels, and its scale.
    Window { window: WindowId, surface: Surface },
    /// It was not opened, for this reason.
    Refused(Unopened),
}

/// Why a window asked for was not opened.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub enum Unopened {
    /// The host opens no window on request, as a page does not: it owns its canvases.
    NoHost,
    /// The windowing library or the GPU would not make the window or its surface, as the host says here.
    Failed(Str),
    /// The host made it, and the actor of the window was refused: the host is asked to close it.
    Refused,
}

/// Asks the window root to close the window `window`: answered with [`Closed`] once the host has, or would not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.windows.close_window")]
pub struct CloseWindow {
    pub window: WindowId,
}

/// What became of a window asked to close.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.windows.closed")]
pub enum Closed {
    /// It is closed: its actor has sent its subscribers `Closed`, and ended.
    Closed,
    /// It was not closed, for this reason.
    Refused(Unclosed),
}

/// Why a window asked to close was not closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Unclosed {
    /// The window is not open: it never was, it is still opening, or it has closed.
    NotOpen,
    /// The host closes no window on request, as a page does not.
    NoHost,
}

/// Asks the window root to show the window `window` in `mode`: answered with [`ModeSet`] once the host has, or would
/// not. A window shown in `mode` already is answered at once, and its subscribers hear nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.windows.set_mode")]
pub struct SetMode {
    /// The window, by its number.
    #[flag(position)]
    pub window: WindowId,
    /// How it is shown: `windowed`, `maximized`, or `fullscreen`.
    #[flag(position)]
    pub mode: Mode,
}

/// What became of a window asked to be shown in a mode.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.windows.mode_set")]
pub enum ModeSet {
    /// It is shown in the mode asked: this is its surface as the host draws it now, so the asker draws at it without
    /// waiting. Its subscribers hear `Moded` when the mode changed, and `Resized` when the surface did, as for any
    /// resize.
    Set { surface: Surface },
    /// Its mode was not set, for this reason.
    Refused(Unset),
}

/// Why a window asked to be shown in a mode, or to let its input method compose or stop it, was not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Unset {
    /// The window is not open: it never was, it is still opening, it is closing, or it closed before its host answered.
    NotOpen,
    /// The host sets no window's mode on request, as a page does not: a page enters fullscreen only while it handles a
    /// person's click or key. Nor has it an input method to allow, as a canvas has none.
    NoHost,
}

/// Asks the window root for every open window, answered at once with a [`WindowList`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.windows.list_windows")]
pub struct ListWindows;

/// Every open window, in the order of their ids: one still opening is not listed, and one asked to close is until its
/// host says it closed.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.windows.window_list")]
pub struct WindowList {
    pub windows: Vec<Listed>,
}

/// An open window as the root last heard from its host: its id, which names it to every other request, its title, its
/// surface, the mode it is shown in, and whether it has the keyboard.
#[derive(Debug, Clone, PartialEq, Plain)]
pub struct Listed {
    pub window: WindowId,
    pub title: Str,
    pub surface: Surface,
    pub mode: Mode,
    pub focused: bool,
}

/// Asks the window root to resize the window `window`, shown windowed, to `size` in the host's logical pixels:
/// answered with [`Resized`] once the host has asked its windowing system, or would not.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.windows.resize_window")]
pub struct ResizeWindow {
    /// The window, by its number.
    #[flag(position)]
    pub window: WindowId,
    /// Its new size, in logical pixels: `{"width":1280,"height":720}`.
    #[flag(position)]
    pub size: Logical,
}

/// What became of a window asked to be resized.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.windows.resized")]
pub enum Resized {
    /// The host asked for the size: this is its surface as the host draws it now. A windowing system that resizes
    /// later answers the size before, and the window's subscribers hear `Resized` once it does, as for any resize.
    Resized { surface: Surface },
    /// It was not resized, for this reason.
    Refused(Unplaced),
}

/// A place on the screen, in the host's logical pixels, from its top left.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Place {
    pub x: f64,
    pub y: f64,
}

/// Asks the window root to move the window `window`, shown windowed, so its outer frame's top left is `at`: answered
/// with [`Moved`] once the host has, or would not.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.windows.move_window")]
pub struct MoveWindow {
    /// The window, by its number.
    #[flag(position)]
    pub window: WindowId,
    /// Where its outer frame's top left goes, in logical pixels: `{"x":0,"y":0}`.
    #[flag(position)]
    pub at: Place,
}

/// What became of a window asked to move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.windows.moved")]
pub enum Moved {
    /// The host moved it.
    Moved,
    /// It was not moved, for this reason.
    Refused(Unplaced),
}

/// Why a window asked to be resized or moved was not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Unplaced {
    /// The window is not open: it never was, it is still opening, it is closing, or it closed first.
    NotOpen,
    /// It is maximized or fullscreen, which sets its size and place: show it windowed first.
    NotWindowed,
    /// The host resizes or moves no window, as a page does not, or as Wayland lets no program move its own.
    NoHost,
    /// The windowing system holds its size though it is windowed, as Wayland holds a window tiled against the screen's
    /// edges: snapped to a side, or maximized one way only. It keeps that size until the person at it or the compositor
    /// lets it go.
    Tiled,
}

/// Asks the window root to let `window`'s input method compose, or to stop it: allow it while a text field there has
/// focus, and stop it after, so the keys a program binds stay keys. Answered with [`ImeAllowed`] once the host has, or
/// would not. Every window opens with its input method stopped, and the root keeps no record of it: the program that
/// allows it is the one that stops it (ADR-0051).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.windows.allow_ime")]
pub struct AllowIme {
    pub window: WindowId,
    pub allowed: bool,
}

/// What became of a window's input method asked to compose or to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.windows.ime_allowed")]
pub enum ImeAllowed {
    /// The host allowed it or stopped it, as asked. One stopped while it composed drops what it composed, uncommitted.
    Allowed,
    /// It was not, for this reason.
    Refused(Unset),
}

/// Which edge or corner of a borderless window the person is dragging to resize it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.window.resize_direction")]
pub enum ResizeDirection {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

/// Asks the window root to hand an active pointer press on `window` to the host's native window drag gesture
/// (for client-side titlebars). Fire-and-forget: ignored on hosts without native window drags or for closed windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.windows.drag_window")]
pub struct DragWindow {
    pub window: WindowId,
}

/// Asks the window root to hand an active pointer press on `window` to the host's native edge/corner resize gesture
/// (for borderless client-side decorations). Fire-and-forget: ignored on hosts without native resize drags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.windows.drag_resize")]
pub struct DragResize {
    pub window: WindowId,
    pub direction: ResizeDirection,
}

/// Asks the window root to minimize `window`. Fire-and-forget: ignored on hosts without minimize or for closed windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.windows.minimize_window")]
pub struct MinimizeWindow {
    pub window: WindowId,
}

/// Which side of a client-side titlebar the host operating system places window controls on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Plain)]
#[kind(name = "aether.windows.controls_placement")]
pub enum ControlsPlacement {
    /// Top-right in `Minimize · Maximize/Restore · Close` order (Linux, Windows, and browser default).
    #[default]
    Right,
    /// Top-left in `Close · Minimize · Maximize/Restore` order (macOS).
    Left,
}

impl ControlsPlacement {
    /// Whether window controls render on the top-left of a client-side titlebar (macOS convention).
    #[must_use]
    pub const fn is_left(self) -> bool {
        matches!(self, Self::Left)
    }
}

/// Asks the window root which side of a client-side titlebar the host operating system places window controls on,
/// answered with [`ControlsPlacement`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.windows.read_controls_placement")]
pub struct ReadControlsPlacement;
