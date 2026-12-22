//! What a window hears, as its subscribers are sent it, and how they subscribe.

use aethereal_data::{Plain, Str};

/// What a window heard, or how it stands, sent to the actors subscribed to it in the order its host heard it: every
/// event but the keys and typed text, which go only to the actors whose draw lists declare them (ADR-0055).
///
/// A position is in the window's surface pixels: those of the surface the renderer draws in, from its top left.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.window.event")]
pub enum Event {
    /// The pointer moved over the window, to `x`, `y`.
    PointerMoved {
        x: f32,
        y: f32,
    },
    /// A button of the pointer went down over the window, at `x`, `y`.
    PointerDown {
        x: f32,
        y: f32,
        button: Button,
    },
    /// A button of the pointer came up over the window, at `x`, `y`.
    PointerUp {
        x: f32,
        y: f32,
        button: Button,
    },
    /// The wheel turned with the pointer over the window at `x`, `y`, by `delta_x` across and `delta_y` down.
    ///
    /// Each delta is in the window's surface pixels, as a position is: how far the host would scroll what is under the
    /// pointer. A positive `delta_y` scrolls down, toward what is below, as a wheel turned toward the person at it
    /// does; a positive `delta_x` scrolls right. A host that counts the wheel in lines or pages takes a line as 40 of
    /// its logical pixels and a page as 800, and converts those to the surface's.
    Wheel {
        x: f32,
        y: f32,
        delta_x: f32,
        delta_y: f32,
    },
    /// A key went down while the window had the keyboard: `code` is the key's place on the keyboard, whatever its
    /// layout, as the W3C UI Events name it (`"KeyW"`, `"ArrowLeft"`), and `key` what it means under the layout
    /// (`"w"`, `"Shift"`). `repeat` when it is held down and this is the keyboard's repeat.
    KeyDown {
        code: Str,
        key: Str,
        repeat: bool,
    },
    /// A key came up, named as when it went down.
    KeyUp {
        code: Str,
        key: Str,
    },
    /// Text typed while the window had the keyboard: the characters a key typed under the layout, its modifiers and
    /// any dead key before it, or the string an input method committed. Sent after the `KeyDown` that typed it, and
    /// again for each repeat. Never a control character, never empty (ADR-0051).
    Text {
        text: Str,
    },
    /// What the window's input method is composing and has not committed, as it stands: its text, and its caret, a
    /// byte offset into it. An empty text says the composition closed, committed as `Text` or given up. Sent only while
    /// the input method is allowed (ADR-0051), and to where typed text goes, so a text field shows it at its caret.
    Composing {
        text: Str,
        caret: u32,
    },
    /// The window's surface is now this size, or its screen this scale; or this is how it stands, sent as the actor
    /// subscribed.
    Resized(Surface),
    /// The window is now shown in this mode, as the program asked or the person at it chose; or this is how it is
    /// shown, sent as the actor subscribed (ADR-0027: `SetMode`).
    Moded(Mode),
    /// The window has the keyboard; or it has it as the actor subscribed.
    FocusGained,
    /// The window no longer has the keyboard; or it has not as the actor subscribed.
    FocusLost,
    /// The window was asked to close, by the person at it: its close button closes it, unless the program says the
    /// button only asks (ADR-0027: `Closing`).
    /// A file was dragged and dropped onto the window from the host OS.
    FileDropped {
        path: Str,
    },
    CloseRequested,
    /// The window has closed: the last its subscribers hear of it, as its actor then ends.
    Closed,
}

impl Event {
    /// Whether it is a key or typed text, which goes through the keys' cascade and never to a raw subscriber
    /// (ADR-0055).
    pub(crate) const fn is_keys(&self) -> bool {
        match self {
            Self::KeyDown { .. } | Self::KeyUp { .. } | Self::Text { .. } | Self::Composing { .. } => true,
            Self::PointerMoved { .. }
            | Self::PointerDown { .. }
            | Self::PointerUp { .. }
            | Self::Wheel { .. }
            | Self::Resized(_)
            | Self::Moded(_)
            | Self::FocusGained
            | Self::FocusLost
            | Self::FileDropped { .. }
            | Self::CloseRequested
            | Self::Closed => false,
        }
    }
}

/// A window's surface: what the renderer draws in, `width` by `height` of its pixels, on a screen of `scale` of them
/// to each of the host's logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Surface {
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}

/// How a window is shown on its screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Mode {
    /// At its own size, framed: returning to it from another mode gives back the size it had.
    Windowed,
    /// Filling the screen's work area, with its frame and title bar.
    Maximized,
    /// Borderless, over the whole of the monitor it is on.
    Fullscreen,
}

/// A button of the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub enum Button {
    /// The left button, or a touch or pen's contact.
    Main,
    /// The wheel, or the middle button.
    Middle,
    /// The right button.
    Secondary,
    /// The button that goes back.
    Back,
    /// The button that goes forward.
    Forward,
    /// Any other, by the host's number for it.
    Other(u16),
}

/// Asks a window to send this actor how it stands now, and every event from the next it hears but its keys and typed
/// text: the sender must handle [`Event`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.window.subscribe")]
pub struct Subscribe;

/// Asks a window to send this actor nothing more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.window.unsubscribe")]
pub struct Unsubscribe;
