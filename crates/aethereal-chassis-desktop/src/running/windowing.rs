//! The windows the window root asks for while the program runs, opened, closed, shown in a mode, resized, moved, their
//! input methods allowed or stopped, and the cursor each shows set, between steps, inside one of winit's callbacks,
//! where a native window is made, and a custom cursor (ADR-0027, ADR-0047, ADR-0051, ADR-0055).

use super::Running;
use super::engine::{ResolvedCursor, ResolvedWindowing};
use crate::input::Composition;
use crate::{gpu, moding, sizing};
use aethereal_window::{Button, Cursor, Event, Logical, Mode, Place, ResizeDirection, Unplaced, Unset, WindowId};
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event_loop::ActiveEventLoop;
use winit::window::{
    BadImage, Cursor as WinitCursor, CursorIcon, CustomCursor, ResizeDirection as WinitResizeDirection,
};

impl Running {
    /// Applies `requests` taken from the window root between steps on `event_loop`. Returns whether closing a window
    /// left zero open windows, asking the engine thread to call `engine.quit()`.
    pub(super) fn apply_windowing(&mut self, event_loop: &ActiveEventLoop, requests: Vec<ResolvedWindowing>) -> bool {
        let mut quit = false;
        for request in requests {
            match request {
                ResolvedWindowing::Open { window, title, size } => {
                    self.drawing.open(event_loop, &self.windowing, window, &title, size);
                }
                ResolvedWindowing::Close { window } => {
                    if self.close_window_only(window) {
                        quit = true;
                    }
                }
                ResolvedWindowing::SetMode { window, mode } => self.set_mode(window, mode),
                ResolvedWindowing::Resize { window, size } => self.resize(window, size),
                ResolvedWindowing::Move { window, at } => self.move_to(window, at),
                ResolvedWindowing::AllowIme { window, allowed } => self.allow_ime(window, allowed),
                ResolvedWindowing::SetCursor { window, cursor } => self.show_cursor(event_loop, window, &cursor),
                ResolvedWindowing::DragWindow { window } => self.drag_window(window),
                ResolvedWindowing::DragResize { window, direction } => self.drag_resize(window, direction),
                ResolvedWindowing::Minimize { window } => self.minimize(window),
            }
        }
        quit
    }

    /// Shows `window` in `mode`, as the window root asked, then tells the root so, with its surface as winit has it
    /// now; its `Moded`, when winit already shows it in another mode than last pushed, is pushed first, and otherwise as
    /// it next resizes. A window not open is refused as not open.
    fn set_mode(&mut self, window: WindowId, mode: Mode) {
        let Some(opened) = self.drawing.window_mut(window) else {
            // Refused only once the window root has gone, and no one is then owed an answer.
            let _ = self.windowing.unset(window, Unset::NotOpen);
            return;
        };
        moding::show(&opened.native, mode);
        opened.moded();
        let _ = self.windowing.set(window, gpu::standing(&opened.native));
    }

    /// Asks winit to resize `window` to `size` in logical pixels, as the window root asked, then tells the root so, with
    /// its surface at the size winit applied, or as it has it now when the windowing system resizes it later. A size
    /// winit applies at once, as Wayland's is, comes with no `Resized`, so the chassis takes it in as one: the surface
    /// is configured to it and the window's subscribers hear it. A size winit answers unchanged and not as asked, as
    /// Wayland's winit answers for a window the compositor holds tiled, was not applied, and is refused as tiled. A window
    /// not open is refused as not open.
    fn resize(&mut self, window: WindowId, size: Logical) {
        let Some(opened) = self.drawing.window_mut(window) else {
            // Refused only once the window root has gone, and no one is then owed an answer.
            let _ = self.windowing.unresized(window, Unplaced::NotOpen);
            return;
        };

        let before = opened.native.inner_size();
        let asked = LogicalSize::new(size.width, size.height);
        let applied = opened.native.request_inner_size(asked);
        if let Some(applied) = applied {
            let wanted = sizing::physical(asked, opened.native.scale_factor());
            if sizing::held(before, applied, wanted) {
                let _ = self.windowing.unresized(window, Unplaced::Tiled);
                return;
            }
            opened.resized(applied.width, applied.height);
        }
        let standing = gpu::standing(&opened.native);
        if let Some(applied) = applied {
            self.drawing.sync_shown(window, applied.width > 0 && applied.height > 0);
        }
        let _ = self.windowing.resized(window, standing);
    }

    /// Moves `window`'s outer frame to `at` in logical pixels, as the window root asked, then tells the root so. Where
    /// winit cannot say where a window is, it cannot place one either, as on Wayland, whose compositor alone places
    /// windows: the move is refused as one the host does not make. A window not open is refused as not open.
    fn move_to(&mut self, window: WindowId, at: Place) {
        let Some(opened) = self.drawing.window_mut(window) else {
            // Refused only once the window root has gone, and no one is then owed an answer.
            let _ = self.windowing.unmoved(window, Unplaced::NotOpen);
            return;
        };
        let placeable = opened.native.outer_position().is_ok();
        if !placeable {
            let _ = self.windowing.unmoved(window, Unplaced::NoHost);
            return;
        }
        opened.native.set_outer_position(LogicalPosition::new(at.x, at.y));
        let _ = self.windowing.moved(window);
    }

    /// Lets `window`'s input method compose, or stops it, as the window root asked, then tells the root so. A stop
    /// drops a composition open, uncommitted, as winit's `Disabled` says, so the window takes its composition as closed
    /// then, whether or not the platform says `Disabled`, and a key's text is not held back for good. A window not open
    /// is refused as not open.
    fn allow_ime(&mut self, window: WindowId, allowed: bool) {
        let Some(opened) = self.drawing.window_mut(window) else {
            // Refused only once the window root has gone, and no one is then owed an answer.
            let _ = self.windowing.ime_unallowed(window, Unset::NotOpen);
            return;
        };
        opened.native.set_ime_allowed(allowed);
        if !allowed {
            opened.composition = Composition::Closed;
        }
        let _ = self.windowing.ime_allowed(window);
    }

    /// Shows `cursor` at the pointer over `window`, as the window root asked: none, an icon of the platform's, or an
    /// image, made into a custom cursor on `event_loop` the first time it is shown, and the one made then each time
    /// after. An image winit would not make shows the default. Nothing answers it, and a window not open shows nothing.
    fn show_cursor(&mut self, event_loop: &ActiveEventLoop, window: WindowId, cursor: &ResolvedCursor) {
        let Some(opened) = self.drawing.window_mut(window) else {
            return;
        };
        let shown: WinitCursor = match cursor {
            ResolvedCursor::Standard(Cursor::Hidden) => {
                opened.native.set_cursor_visible(false);
                return;
            }
            ResolvedCursor::Standard(Cursor::Default | Cursor::Image(_)) | ResolvedCursor::Unheld => {
                CursorIcon::Default.into()
            }
            ResolvedCursor::Standard(Cursor::Text) => CursorIcon::Text.into(),
            ResolvedCursor::Standard(Cursor::Hand) => CursorIcon::Pointer.into(),
            ResolvedCursor::Standard(Cursor::Grab) => CursorIcon::Grab.into(),
            ResolvedCursor::Standard(Cursor::Grabbing) => CursorIcon::Grabbing.into(),
            ResolvedCursor::Standard(Cursor::NotAllowed) => CursorIcon::NotAllowed.into(),
            ResolvedCursor::Standard(Cursor::EwResize) => CursorIcon::EwResize.into(),
            ResolvedCursor::Standard(Cursor::NsResize) => CursorIcon::NsResize.into(),
            ResolvedCursor::Standard(Cursor::NeswResize) => CursorIcon::NeswResize.into(),
            ResolvedCursor::Standard(Cursor::NwseResize) => CursorIcon::NwseResize.into(),
            ResolvedCursor::Cached { pixels, image } => {
                self.cursors.get(*pixels, image).map_or_else(|| CursorIcon::Default.into(), |made| made.clone().into())
            }
            ResolvedCursor::Image { pixels, image, bytes } => {
                let made = self.cursors.of_bytes(*pixels, image, bytes, |image, raw| {
                    let (width, height) = (image.width, image.height);
                    let source = CustomCursor::from_rgba(raw, width, height, image.hotspot_x, image.hotspot_y)?;
                    Ok::<_, BadImage>(event_loop.create_custom_cursor(source))
                });
                made.map_or_else(|_| CursorIcon::Default.into(), |made| made.clone().into())
            }
        };
        opened.native.set_cursor_visible(true);
        opened.native.set_cursor(shown);
    }

    /// Hands the active pointer press on `window` to the native compositor's interactive window move, releasing the
    /// engine's pointer capture since Wayland compositors consume the matching button release during `xdg_toplevel::move`.
    fn drag_window(&mut self, window: WindowId) {
        if let Some(opened) = self.drawing.window_mut(window)
            && opened.native.drag_window().is_ok()
        {
            let (x, y) = opened.pointer;
            let _ = opened.feed.push(Event::PointerUp { x, y, button: Button::Main });
        }
    }

    /// Hands the active pointer press on `window` to the native compositor's interactive border/corner resize,
    /// releasing the engine's pointer capture since Wayland compositors consume the matching button release.
    fn drag_resize(&mut self, window: WindowId, direction: ResizeDirection) {
        let Some(opened) = self.drawing.window_mut(window) else {
            return;
        };
        let winit_dir = match direction {
            ResizeDirection::North => WinitResizeDirection::North,
            ResizeDirection::South => WinitResizeDirection::South,
            ResizeDirection::East => WinitResizeDirection::East,
            ResizeDirection::West => WinitResizeDirection::West,
            ResizeDirection::NorthEast => WinitResizeDirection::NorthEast,
            ResizeDirection::NorthWest => WinitResizeDirection::NorthWest,
            ResizeDirection::SouthEast => WinitResizeDirection::SouthEast,
            ResizeDirection::SouthWest => WinitResizeDirection::SouthWest,
        };
        if opened.native.drag_resize_window(winit_dir).is_ok() {
            let (x, y) = opened.pointer;
            let _ = opened.feed.push(Event::PointerUp { x, y, button: Button::Main });
        }
    }

    /// Minimizes `window`.
    fn minimize(&mut self, window: WindowId) {
        if let Some(opened) = self.drawing.window_mut(window) {
            opened.native.set_minimized(true);
        }
    }

    /// Closes `window` on `Drawing` and returns whether it was the last open window.
    pub(super) fn close_window_only(&mut self, window: WindowId) -> bool {
        self.drawing.close(&self.windowing, window);
        self.drawing.windows.is_empty()
    }

    /// Closes `window`, and asks the engine thread to quit once its last window has closed.
    pub(super) fn close(&mut self, window: WindowId) {
        if self.close_window_only(window) {
            self.engine.request_quit();
        }
    }
}
