//! What a window hears, as winit tells the loop: each pushed onto that window's feed in the window capability's
//! vocabulary, for the engine's next bring, and what the chassis itself does with a resize, the mode read back as it
//! resizes, the window shown or hidden, the modifiers held, the input method's composition, and the window destroyed
//! (ADR-0024, ADR-0027, ADR-0051).

use super::{AcquireRetry, Running};
use crate::input;
use aethereal_data::Str;
use aethereal_window::{Event, Surface, WindowId};
use winit::event::{ElementState, WindowEvent};

impl Running {
    /// Takes in what the window `window` heard, other than a frame asked for. Positions are winit's physical ones,
    /// which are the surface's pixels, as the surface is the window's inner size. A key winit made up, as some
    /// platforms do for the keys held as the window gains or loses the keyboard, is not pushed, as a page hears none.
    /// What is pushed once the window root has gone reaches nothing, and is refused, which the loop has no use for.
    ///
    /// A resize is pushed, then the mode winit shows the window in, when it differs from the mode last pushed: a mode
    /// changed by the person at the window, through the platform's own control, resizes it as one the program set does.
    /// When a frame is currently in flight on the engine thread, surface-touching resize and destroy notifications are
    /// deferred until the frame finishes so an in-flight swapchain texture is never released mid-draw.
    ///
    /// A pressed key is pushed as `KeyDown`, then as `Text` of what it typed, when it typed any while no chord is held
    /// and no composition is open; an input method's commit is pushed as `Text`, and what it composes before that is not
    /// pushed (ADR-0051).
    ///
    /// The close button is pushed as it is heard, and the window root closes the window or not, as its config says. A
    /// window the platform destroyed is closed, as one the root asked to close is.
    pub(super) fn heard(&mut self, window: WindowId, event: WindowEvent) {
        let holds_surface = self.flight.holds_surface();
        let Some(opened) = self.drawing.window_mut(window) else {
            return;
        };
        let native = &opened.native;
        let pushed = match event {
            WindowEvent::Resized(size) => {
                if holds_surface {
                    self.deferred.resize(window, size.width, size.height);
                } else {
                    self.acquire_retry = AcquireRetry::Ready;
                    self.drawing.resized(window, size.width, size.height);
                }
                self.mark_needs_settle();
                return;
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                let size = native.inner_size();
                Event::Resized(Surface { width: size.width, height: size.height, scale: scale_factor })
            }
            WindowEvent::CursorMoved { position, .. } => {
                // A window is some thousands of pixels across, which an f32 holds to a small fraction of one.
                #[allow(clippy::cast_possible_truncation)]
                let at = (position.x as f32, position.y as f32);
                opened.pointer = at;
                Event::PointerMoved { x: at.0, y: at.1 }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let ((x, y), button) = (opened.pointer, input::button(button));
                match state {
                    ElementState::Pressed => Event::PointerDown { x, y, button },
                    ElementState::Released => Event::PointerUp { x, y, button },
                }
            }
            WindowEvent::MouseWheel { delta, .. } => input::wheel(opened.pointer, delta, native.scale_factor()),
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } => {
                let (code, key) = (input::code(event.physical_key), input::key(&event.logical_key));
                match event.state {
                    ElementState::Pressed => {
                        opened.feed.push(Event::KeyDown { code, key, repeat: event.repeat }).ok();
                        let typed = input::typed(event.text.as_deref(), opened.modifiers, opened.composition);
                        let Some(text) = typed else {
                            self.mark_needs_settle();
                            return;
                        };
                        Event::Text { text }
                    }
                    ElementState::Released => Event::KeyUp { code, key },
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                opened.modifiers = modifiers.state();
                return;
            }
            WindowEvent::Ime(ime) => {
                let (composition, sent) = input::composed(opened.composition, ime);
                opened.composition = composition;
                let has_events = !sent.is_empty();
                for event in sent {
                    opened.feed.push(event).ok();
                }
                if has_events {
                    self.mark_needs_settle();
                }
                return;
            }
            WindowEvent::Focused(true) => Event::FocusGained,
            WindowEvent::Focused(false) => {
                let (composition, cleared) = input::close_composition(opened.composition);
                opened.composition = composition;
                if let Some(event) = cleared {
                    opened.feed.push(event).ok();
                }
                Event::FocusLost
            }
            WindowEvent::Occluded(occluded) => {
                if !occluded {
                    self.acquire_retry = AcquireRetry::Ready;
                }
                self.drawing.occluded(window, occluded);
                self.mark_needs_settle();
                return;
            }
            WindowEvent::DroppedFile(path) => Event::FileDropped { path: Str::copy_str(&path.to_string_lossy()) },
            WindowEvent::CloseRequested => Event::CloseRequested,
            WindowEvent::Destroyed => {
                if holds_surface {
                    self.deferred.destroy(window);
                    if self.drawing.windows.len() <= 1 {
                        self.engine.request_quit();
                    }
                } else {
                    self.close(window);
                }
                self.mark_needs_settle();
                return;
            }
            _ => return,
        };
        opened.feed.push(pushed).ok();
        self.mark_needs_settle();
    }
}
