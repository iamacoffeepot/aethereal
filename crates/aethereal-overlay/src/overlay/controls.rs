//! What the overlay's keys and its line's events do (ADR-0053: The three stops, Commands are tools; ADR-0056: Focus and
//! keys). The backtick, a hotkey of its screen, steps the overlay through its stops; at the console's stop the screen
//! takes every key of the window, whatever has its focus, and the line's text input has the focus, so the backtick,
//! Escape, and Tab come to the overlay before the line hears them, as the console's own: the backtick steps on, Escape
//! closes the console, and Tab completes the word before the caret. Up and Down, which the line passes, step its
//! history, and Page Up and Page Down are handed to the scrollback's scroll. The line's edits keep its text, and Enter
//! runs it; and the grip is dragged to size the console. A press on a row of the scrollback takes the focus from the
//! line and starts a selection, which a drag runs across the rows; Control or Command with C copies it, and with A
//! selects the whole scrollback. The line takes the focus back at the next `Tick` once nothing is selected, or at the
//! next key that types.

use super::Overlay;
use super::view::OverlayNode;
use crate::layout::{LEAST_CONSOLE_SHARE, MOST_CONSOLE_SHARE};
use crate::stop::Stop;
use aethereal_actor::{Fault, Tick, Turn, path};
use aethereal_render::Renderer;
use aethereal_render::stats::{SubscribeFrameStats, SubscribeGpuTimes, UnsubscribeFrameStats, UnsubscribeGpuTimes};
use aethereal_ui::{Controls, First, Jump, Key, take_in};

/// The key that steps the overlay, by its place on the keyboard: the backtick, left of the 1 (ADR-0053).
const STEP_KEY: &str = "Backquote";

/// The key that closes the console back to the band.
const CLOSE_KEY: &str = "Escape";

/// The key that completes the word before the caret.
const COMPLETE_KEY: &str = "Tab";

impl Controls for Overlay {
    const HOTKEYS: &'static [&'static str] = &[STEP_KEY];

    const FIRST: &'static [First] = &[First::Key(STEP_KEY), First::Key(CLOSE_KEY), First::Key(COMPLETE_KEY)];

    /// The console takes every key of the window while it is open (ADR-0053), though a press on its panel moved focus
    /// off its line until the next `Tick` gives it back, or a key that types does, from a line holding a selection.
    fn takes_every_key(&self) -> bool {
        self.stop.console()
    }

    fn key(&mut self, turn: &mut Turn<'_, Self>, key: Key) -> Result<(), Fault> {
        let console = self.stop.console();
        let typing = console && key.types();
        match key.code.as_str() {
            STEP_KEY => self.step(turn),
            CLOSE_KEY if console => {
                self.close();
                Ok(())
            }
            COMPLETE_KEY if console => {
                let caret = self.caret();
                self.console.complete(caret);
                Ok(())
            }
            "ArrowUp" if console => {
                self.console.older();
                Ok(())
            }
            "ArrowDown" if console => {
                self.console.newer();
                Ok(())
            }
            "PageUp" | "PageDown" if console => self.scroll(&key, turn),
            // A key that types reaches the screen only while the line does not have the focus, as a selection standing
            // keeps it from each `Tick`: the line takes it back, though not the key's text, which the library drops as
            // its screen took the key.
            _ if typing => {
                self.ui.focus(&OverlayNode::Prompt.path());
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

impl Overlay {
    /// Takes in the line as its text input edited it.
    #[allow(clippy::unnecessary_wraps, reason = "an event's method answers a fault, as the library calls it")]
    pub(super) fn edit(&mut self, _: &mut Turn<'_, Self>, line: String) -> Result<(), Fault> {
        self.console.edited(line);

        Ok(())
    }

    /// Runs the line its text input submitted: echoed into the scrollback, and a command that names a tool asked of the
    /// engine's tools root. The scrollback goes to its newest row.
    #[allow(clippy::needless_pass_by_value, reason = "the text an event hands is taken as a `String`, its type")]
    pub(super) fn enter(&mut self, turn: &mut Turn<'_, Self>, line: String) -> Result<(), Fault> {
        let command = self.console.submitted(&line);
        self.ui.jump(&OverlayNode::Scrollback.path(), Jump::End);

        self.call(command, turn)
    }

    /// Hands `key` to the scrollback's scroll, which slides by it, though the line has the screen's focus.
    fn scroll(&mut self, key: &Key, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let heard = self.ui.press_key(&OverlayNode::Scrollback.path(), key);
        take_in(self, heard, turn)?;

        Ok(())
    }

    /// Steps to the next stop: shown, it hears each `Tick`, each frame's statistics, and the GPU's times; hidden, it
    /// hears neither and draws nothing. Opening the console clears the count of warnings and errors, which the console
    /// shows, and gives its line the screen's focus once the view builds it, so it takes every key; the text the backtick
    /// typed is dropped, as the screen took its key.
    fn step(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let was = self.stop;
        self.stop = was.next();
        if !was.draws() && self.stop.draws() {
            turn.subscribe::<Tick>();
            turn.to(path::<Renderer>(())).send(&SubscribeFrameStats)?;
            turn.to(path::<Renderer>(())).send(&SubscribeGpuTimes)?;
            self.figures_due_nanos = 0;
            self.logs_due_nanos = 0;
        } else if was.draws() && !self.stop.draws() {
            turn.unsubscribe::<Tick>();
            turn.to(path::<Renderer>(())).send(&UnsubscribeFrameStats)?;
            turn.to(path::<Renderer>(())).send(&UnsubscribeGpuTimes)?;
        }
        let opened = !was.console() && self.stop.console();
        if opened {
            self.alerts.clear();
            self.ui.focus(&OverlayNode::Prompt.path());
        }

        Ok(())
    }

    /// Whether a selection stands in the scrollback, with some text in it, or one is being dragged out.
    pub(super) fn selecting(&self) -> bool {
        self.ui.selects()
    }

    /// Closes the console back to the band, the line's focus going with it, so the window's keys reach the program
    /// again.
    const fn close(&mut self) {
        self.stop = Stop::Band;
    }

    /// The console's grip dragged `by` logical pixels down: the console taller by as much, within its least and most
    /// share of the window.
    #[allow(clippy::unnecessary_wraps, reason = "an event's method answers a fault, as the library calls it")]
    pub(super) fn resize(&mut self, _: &mut Turn<'_, Self>, by: f32) -> Result<(), Fault> {
        let viewport = self.ui.viewport();
        let tall = viewport.size.y / viewport.scale;
        if tall > 0.0 {
            self.console_share = (self.console_share + by / tall).clamp(LEAST_CONSOLE_SHARE, MOST_CONSOLE_SHARE);
        }

        Ok(())
    }
}
