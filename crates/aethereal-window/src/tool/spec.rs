//! What the window capability's tools take and answer: plain data, named by a program that calls them. Every tool
//! but `send_input` takes the window root's own mail.

use crate::perform::{Input, Performed};
use crate::window::WindowId;
use crate::windows::{ListWindows, ModeSet, MoveWindow, Moved, ResizeWindow, Resized, SetMode, WindowList};
use aethereal_data::Plain;
use aethereal_tools::ToolSpec;

/// What the agent asks `send_input` for: `inputs` performed on `window`, in order.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.window.send_input")]
pub struct SendInput {
    /// The window, by its number.
    #[flag(position)]
    pub window: WindowId,
    /// What is performed, in order: `text:<text>`, or a JSON array of inputs.
    #[flag(position)]
    pub inputs: Vec<Input>,
}

/// `send_input`.
impl ToolSpec for SendInput {
    const NAME: &'static str = "send_input";
    const DOC: &'static str = "Performs `inputs` on a window, in order, as a person at it would. They are pointer \
        moves, button presses and releases, wheel turns, keys down and up, and text typed. A position is in the \
        window's surface pixels from its top left; a key is named as the W3C UI Events name it, `code` its place \
        (`KeyW`, `ShiftLeft`) and `key` what it means (`w`, `Shift`). The program cannot tell them from a person's. A \
        click is PointerMoved, then PointerDown and PointerUp there. A performed KeyDown sends no Text with it: a key \
        that types, as a person's does, is KeyDown, then Text of what it typed (`w`), then KeyUp, and a text field \
        reads the Text. They are sent whether or not the window has the keyboard, the keys and Text to the actors \
        that declare them, as a person's are. Every actor sent them has them before anything after the answer, so a \
        key pressed, then the clock advanced, is down for the advance's first Tick; release it with KeyUp in a later \
        call. At most 1024 inputs a call; a key's names at most 64 bytes each; a Text at most 256 bytes, not empty, \
        and with no control character, as Enter, Backspace and Tab are keys. None is sent when any is refused.";
    type Input = Self;
    type Output = Performed;
}

/// `list_windows`.
impl ToolSpec for ListWindows {
    const NAME: &'static str = "list_windows";
    const DOC: &'static str = "Lists every open window, in the order of their ids. Each is listed with its id, which \
        names it to capture_frame, record_clip, send_input, and the tools here; its title; its surface, in its \
        pixels, and the screen's scale; the mode it is shown in; and whether it has the keyboard. A window still \
        opening is not listed.";
    type Input = Self;
    type Output = WindowList;
}

/// `resize_window`.
impl ToolSpec for ResizeWindow {
    const NAME: &'static str = "resize_window";
    const DOC: &'static str = "Resizes a window shown windowed to `size` in logical pixels. It answers its surface as \
        it is drawn now; a windowing system that resizes later answers the size before. Refused for a window \
        maximized or fullscreen: set it windowed first.";
    type Input = Self;
    type Output = Resized;
}

/// `move_window`.
impl ToolSpec for MoveWindow {
    const NAME: &'static str = "move_window";
    const DOC: &'static str = "Moves a window shown windowed to `at`. `at` is where its frame's top left goes, in \
        logical pixels from the screen's top left. Refused on Wayland, whose compositor alone places windows, and in \
        a browser.";
    type Input = Self;
    type Output = Moved;
}

/// `set_window_mode`.
impl ToolSpec for SetMode {
    const NAME: &'static str = "set_window_mode";
    const DOC: &'static str = "Shows a window `Windowed`, `Maximized`, or `Fullscreen`, and answers its surface as it \
        is drawn now. Refused in a browser.";
    type Input = Self;
    type Output = ModeSet;
}
