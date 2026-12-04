//! What the page's pointer, wheel, and key events read as: where the pointer is in the canvas's pixels, which button
//! the page numbered, how far the wheel turned, in the canvas's pixels too, and the text a key typed; and how many
//! pixels the canvas is drawn at, from the size the page lays it out at.

use aethereal_data::{Plain, Str};
use aethereal_window::{Button, Event};

/// The canvas as the page lays it out: the size of its backing store, in its pixels, and the size it is shown at, in
/// the page's CSS pixels.
pub struct Canvas {
    width: u32,
    height: u32,
    shown_width: f64,
    shown_height: f64,
}

impl Canvas {
    /// A canvas whose backing store is `width` by `height`, shown at `shown_width` by `shown_height`.
    pub const fn new(width: u32, height: u32, shown_width: f64, shown_height: f64) -> Self {
        Self { width, height, shown_width, shown_height }
    }

    /// Where the point `from_left`, `from_top` CSS pixels from the canvas's top left falls in its pixels: each axis
    /// scaled by its backing store over its shown size, as a canvas shown larger or smaller than its store, or on a
    /// screen of more device pixels than CSS ones, is stretched. A canvas shown with no size is not scaled.
    pub fn pixel(&self, from_left: f64, from_top: f64) -> (f32, f32) {
        let scale = |stored: u32, shown: f64| {
            if shown > 0.0 {
                f64::from(stored) / shown
            } else {
                1.0
            }
        };
        let x = from_left * scale(self.width, self.shown_width);
        let y = from_top * scale(self.height, self.shown_height);

        // A canvas is at most some thousands of pixels across, which an f32 holds to a small fraction of one.
        #[allow(clippy::cast_possible_truncation)]
        let pixel = (x as f32, y as f32);

        pixel
    }

    /// The event of the wheel turned by `delta_x`, `delta_y`, counted as the page's `deltaMode` `mode` says, with the
    /// pointer `from_left`, `from_top` CSS pixels from the canvas's top left: the place and the turn each in the
    /// canvas's pixels, scaled on each axis as [`pixel`](Self::pixel) scales a point, and each delta's sign as the page
    /// gives it, positive down and right. None for a mode the page has no name for.
    pub fn wheel(&self, (from_left, from_top): (f64, f64), (delta_x, delta_y): (f64, f64), mode: u32) -> Option<Event> {
        let (x, y) = self.pixel(from_left, from_top);
        let (delta_x, delta_y) = self.pixel(css_pixels(delta_x, mode)?, css_pixels(delta_y, mode)?);

        Some(Event::Wheel { x, y, delta_x, delta_y })
    }
}

/// The CSS pixels a line of the wheel's turn is taken as, for a page that counts the wheel in lines.
pub const LINE_CSS_PIXELS: f64 = 40.0;

/// The CSS pixels a page of the wheel's turn is taken as, for a page that counts the wheel in pages.
pub const PAGE_CSS_PIXELS: f64 = 800.0;

/// `delta` of the wheel's turn, counted as the page's `WheelEvent.deltaMode` `mode` says, in CSS pixels: as it is for
/// pixels (`0`), by [`LINE_CSS_PIXELS`] for lines (`1`), and by [`PAGE_CSS_PIXELS`] for pages (`2`). None for a mode
/// the page has no name for.
pub fn css_pixels(delta: f64, mode: u32) -> Option<f64> {
    let per = match mode {
        0 => 1.0,
        1 => LINE_CSS_PIXELS,
        2 => PAGE_CSS_PIXELS,
        _ => return None,
    };

    Some(delta * per)
}

/// The button the page numbers `number`: none below zero, which numbers no button.
pub fn button_of(number: i16) -> Option<Button> {
    let button = match number {
        0 => Button::Main,
        1 => Button::Middle,
        2 => Button::Secondary,
        3 => Button::Back,
        4 => Button::Forward,
        other => Button::Other(u16::try_from(other).ok()?),
    };

    Some(button)
}

/// The button for bit `bit` (`0..16`) of the page's `MouseEvent.buttons` bitmask. Note that `buttons` swaps secondary
/// (bit 1, value 2) and middle/auxiliary (bit 2, value 4) relative to `MouseEvent.button`.
#[must_use]
pub const fn button_of_bit(bit: u8) -> Button {
    match bit {
        0 => Button::Main,
        1 => Button::Secondary,
        2 => Button::Middle,
        3 => Button::Back,
        4 => Button::Forward,
        other => Button::Other(other as u16),
    }
}

/// The `MouseEvent.buttons` bit corresponding to `MouseEvent.button` `number`, or `0` when `number` is negative or
/// past bit 15.
#[must_use]
pub const fn bit_of_button(number: i16) -> u16 {
    match number {
        0 => 1 << 0,
        1 => 1 << 2,
        2 => 1 << 1,
        3 => 1 << 3,
        4 => 1 << 4,
        5..=15 => 1 << number.cast_unsigned(),
        _ => 0,
    }
}

/// Tracks which pointer buttons are currently held on a canvas and the last pointer position, so chorded presses and
/// releases delivered via `pointermove` and unexpected ends (`pointercancel`, `lostpointercapture`, `blur`) stay
/// balanced with `PointerDown`/`PointerUp`.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct PointerState {
    held: u16,
    last: (f32, f32),
}

impl PointerState {
    /// Whether any pointer button started on this canvas is currently held.
    #[must_use]
    pub const fn has_held(self) -> bool {
        self.held != 0
    }

    /// Handles a `pointerdown` at `at` with `button` and `buttons` bitmask, emitting the newly pressed button(s) and
    /// any button transitions observed in `buttons`.
    pub fn down(&mut self, at: (f32, f32), button: i16, buttons: u16, emit: &mut impl FnMut(Event)) {
        self.last = at;
        let bit = bit_of_button(button);
        let next = buttons | bit;
        let pressed = next & !self.held;
        let released = self.held & !next;
        self.held = next;
        emit_mask(at, released, false, emit);
        emit_mask(at, pressed, true, emit);
        // Extra buttons past bit 15 do not fit in `MouseEvent.buttons`; emit them directly from `button`.
        if bit == 0
            && let Some(extra) = button_of(button)
        {
            emit(Event::PointerDown { x: at.0, y: at.1, button: extra });
        }
    }

    /// Handles a `pointermove` at `at` with `buttons` bitmask: emits `PointerMoved` and, while a press started on this
    /// canvas is held, diffs `buttons` against the held mask to emit chorded `PointerDown`/`PointerUp` events.
    pub fn moved(&mut self, at: (f32, f32), buttons: u16, emit: &mut impl FnMut(Event)) {
        self.last = at;
        emit(Event::PointerMoved { x: at.0, y: at.1 });
        if self.held == 0 {
            return;
        }
        let pressed = buttons & !self.held;
        let released = self.held & !buttons;
        self.held = buttons;
        emit_mask(at, pressed, true, emit);
        emit_mask(at, released, false, emit);
    }

    /// Handles a `pointerup` at `at` with `button` and `buttons` bitmask, emitting releases for buttons that left the
    /// held mask without duplicating releases already sent on cancel or blur.
    pub fn up(&mut self, at: (f32, f32), button: i16, buttons: u16, emit: &mut impl FnMut(Event)) {
        self.last = at;
        let bit = bit_of_button(button);
        if bit == 0
            && let Some(extra) = button_of(button)
        {
            emit(Event::PointerUp { x: at.0, y: at.1, button: extra });
            return;
        }
        if self.held == 0 {
            return;
        }
        let next = buttons & !bit;
        let released = self.held & !next;
        let pressed = next & !self.held;
        self.held = next;
        emit_mask(at, released, false, emit);
        emit_mask(at, pressed, true, emit);
    }

    /// Releases every currently held button at `at` (or the last known pointer position when none is given, such as on
    /// `blur`), clearing the held mask so repeated cancel/blur events never emit duplicate releases.
    pub fn release_all(&mut self, at: Option<(f32, f32)>, emit: &mut impl FnMut(Event)) {
        let place = at.unwrap_or(self.last);
        self.last = place;
        let held = self.held;
        self.held = 0;
        emit_mask(place, held, false, emit);
    }
}

/// Emits one `PointerDown` (when `down` is true) or `PointerUp` (when false) for each set bit in `mask`, lowest bit
/// first.
fn emit_mask((x, y): (f32, f32), mut mask: u16, down: bool, emit: &mut impl FnMut(Event)) {
    while mask != 0 {
        #[allow(clippy::cast_possible_truncation, reason = "trailing_zeros on u16 is at most 16")]
        let bit = mask.trailing_zeros() as u8;
        mask &= mask - 1;
        let button = button_of_bit(bit);
        let event = if down {
            Event::PointerDown { x, y, button }
        } else {
            Event::PointerUp { x, y, button }
        };
        emit(event);
    }
}

/// How sharply the canvas is drawn: as many of its pixels to each of the page's CSS pixels as the screen has device
/// pixels, or at most a number of them. A page past two device pixels to each CSS pixel may draw at two, which is no
/// less sharp to the eye and a quarter of the pixels of four. Typed `screen` or `at-most:2` (ADR-0028).
#[derive(Plain, Debug, Default, Clone, Copy, PartialEq)]
pub enum Density {
    /// Every device pixel of the screen.
    #[default]
    Screen,
    /// The screen's device pixels to each CSS pixel, but at most this many, more than none: below one, fewer pixels
    /// than the page lays the canvas out at.
    AtMost(f64),
}

impl Density {
    /// The canvas's pixels to each CSS pixel, on a screen of `device_pixel_ratio` device pixels to each: the screen's,
    /// at most this density's most. A screen that gives no positive ratio is taken as one device pixel to each.
    #[must_use]
    pub fn scale(self, device_pixel_ratio: f64) -> f64 {
        let screen = screen(device_pixel_ratio);
        match self {
            Self::Screen => screen,
            Self::AtMost(most) => screen.min(most),
        }
    }

    /// Whether the canvas is drawn at some pixels: a most that is more than none.
    #[must_use]
    pub fn draws(self) -> bool {
        match self {
            Self::Screen => true,
            Self::AtMost(most) => most > 0.0,
        }
    }
}

/// The size the page lays the canvas out at, as it measures it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Measured {
    /// In the screen's device pixels, as a page that gives `devicePixelContentBoxSize` does: whole pixels, snapped as
    /// the page shows them.
    DevicePixels { width: f64, height: f64 },
    /// In CSS pixels, as every page gives the box of its content.
    CssPixels { width: f64, height: f64 },
}

impl Measured {
    /// The canvas's pixels for this size, `width` by `height`, drawn at `density` on a screen of `device_pixel_ratio`
    /// device pixels to each CSS pixel: each side rounded to the nearest pixel, at least one, as a surface of none is
    /// not drawn, and at most `longest`, the longest side of a texture the GPU makes.
    #[must_use]
    pub fn pixels(self, density: Density, device_pixel_ratio: f64, longest: u32) -> (u32, u32) {
        let scale = density.scale(device_pixel_ratio);
        let (width, height, by) = match self {
            Self::DevicePixels { width, height } => (width, height, scale / screen(device_pixel_ratio)),
            Self::CssPixels { width, height } => (width, height, scale),
        };
        let side = |length: f64| {
            // Saturates past a `u32`, and gives none for no number, which the clamp makes one.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let pixels = (length * by).round() as u32;

            pixels.clamp(1, longest)
        };

        (side(width), side(height))
    }
}

/// The screen's device pixels to each CSS pixel, as the page gives them, `device_pixel_ratio`: one when it gives no
/// positive ratio.
fn screen(device_pixel_ratio: f64) -> f64 {
    if device_pixel_ratio > 0.0 {
        device_pixel_ratio
    } else {
        1.0
    }
}

/// Which Alt-family modifier a `keydown` reports held.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Alt {
    /// Neither Alt nor `AltGraph`.
    #[default]
    None,
    /// Plain Alt, without `AltGraph`.
    Plain,
    /// `AltGraph` (whether or not the page also sets `altKey`).
    Graph,
}

impl Alt {
    /// From the page's `altKey` and `getModifierState("AltGraph")` flags.
    #[must_use]
    pub const fn of(alt: bool, alt_graph: bool) -> Self {
        if alt_graph {
            Self::Graph
        } else if alt {
            Self::Plain
        } else {
            Self::None
        }
    }
}

/// Which modifier keys a `keydown` reports held.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub meta: bool,
    pub alt: Alt,
}

impl Modifiers {
    /// Whether these modifiers mark a chord that types nothing: Meta, or Ctrl without Alt or `AltGraph`. On Windows
    /// and several layouts `AltGr` reports Ctrl and Alt together (or `AltGraph`), which types characters such as `@`,
    /// `{`, `[`, and `|` (ADR-0051).
    #[must_use]
    pub const fn is_typing_chord(self) -> bool {
        is_chord(self.ctrl, self.meta, !matches!(self.alt, Alt::None))
    }

    /// Whether these modifiers mark a browser shortcut chord whose default should stay with the page: Meta, Ctrl
    /// without Alt or `AltGraph` (such as reload or tab switching), or plain Alt without Ctrl or `AltGraph` (such as
    /// `Alt+ArrowLeft` for history navigation). `AltGr` (`Ctrl+Alt` or `AltGraph`) is not a browser chord.
    #[must_use]
    pub const fn is_browser_chord(self) -> bool {
        let plain_alt = matches!(self.alt, Alt::Plain) && !self.ctrl;

        self.is_typing_chord() || plain_alt
    }
}

/// Whether a `keydown`'s modifiers mark a chord that types nothing: Meta, or Ctrl without Alt or `AltGraph`
/// (`alt_or_graph`). On Windows and several layouts `AltGr` reports Ctrl and Alt together (or `AltGraph`), which types
/// characters such as `@`, `{`, `[`, and `|` (ADR-0051).
pub const fn is_chord(ctrl: bool, meta: bool, alt_or_graph: bool) -> bool {
    meta || (ctrl && !alt_or_graph)
}

/// Whether a `keydown` of `key`, as the page names it, on a focused canvas should prevent the page's default action:
/// stops focus movement (`Tab`), page scrolling (`" "`, arrows, `PageUp`/`PageDown`, `Home`/`End`), legacy back
/// navigation (`Backspace`), and quick-find (`/` and `'`) while leaving IME composition (`composing`), browser
/// shortcuts (`browser_chord`), and function keys with the page.
#[must_use]
pub fn prevents_default(key: &str, composing: bool, browser_chord: bool) -> bool {
    if composing || browser_chord {
        return false;
    }

    matches!(
        key,
        "Tab"
            | " "
            | "ArrowUp"
            | "ArrowDown"
            | "ArrowLeft"
            | "ArrowRight"
            | "PageUp"
            | "PageDown"
            | "Home"
            | "End"
            | "Backspace"
            | "/"
            | "'"
    )
}

/// The text a `keydown` of `key`, as the page names it, typed: the key itself when it is one character, as a named
/// key's is a word (`"Enter"`, `"ArrowLeft"`, `"Dead"`), and no control character. None while the page's input method
/// composes, `composing`, as its commit is no keydown; or in a chord, `chord`, as a chord types nothing (ADR-0051).
pub fn typed(key: &str, composing: bool, chord: bool) -> Option<Str> {
    let one = key.chars().count() == 1;
    let control = key.chars().any(char::is_control);
    let types = one && !control && !composing && !chord;
    if !types {
        return None;
    }

    Some(Str::copy_str(key))
}
