//! The canvas opened as a window, and the page's listeners that feed it: callbacks the page runs as it hears the
//! pointer and the wheel over the canvas, the keys, its focus, and a resize, which push each event onto the window's
//! feed and return.

use super::dom::{Alt, Canvas, Density, Measured, Modifiers, PointerState, prevents_default, typed};
use crate::Listening;
use aethereal_data::Str;
use aethereal_window::{Event, Mode, Opening, Surface, WindowFeed, WindowId};
use core::cell::Cell;
use js_sys::Reflect;
use std::rc::Rc;
use wasm_bindgen::{JsCast, JsError, JsValue};
use web_sys::{
    Document, Element, EventTarget, FocusOptions, HtmlCanvasElement, HtmlElement, HtmlInputElement, HtmlSelectElement,
    HtmlTextAreaElement, KeyboardEvent, MouseEvent, PointerEvent, ResizeObserverBoxOptions, ResizeObserverEntry,
    ResizeObserverSize, WheelEvent,
};

/// The longest side of the canvas, in its pixels: the longest side of a texture of the device the chassis opens,
/// which keeps WebGPU's default for it.
const LONGEST: u32 = 8192;

/// The canvas opened as a window: the window's feed, and its size as last pushed, in the canvas's pixels, which the
/// pointer is read in and the chassis configures the canvas's surface to as each frame begins.
pub struct Shown {
    feed: WindowFeed,
    size: Rc<Cell<(u32, u32)>>,
}

impl Shown {
    /// The window, by its id.
    #[must_use]
    pub const fn window(&self) -> WindowId {
        self.feed.window()
    }

    /// The window's size as last pushed, shared with the listeners that push it.
    pub fn size(&self) -> Rc<Cell<(u32, u32)>> {
        Rc::clone(&self.size)
    }
}

/// The page as it stands as its canvases are opened: its window, its document, and whether it has the keyboard.
pub struct Page {
    window: web_sys::Window,
    document: Document,
    focused: bool,
}

impl Page {
    /// The page as it stands now.
    ///
    /// # Errors
    ///
    /// When the page has no window or document, or will not say whether it has the keyboard.
    pub fn now() -> Result<Self, JsError> {
        let window = web_sys::window().ok_or_else(|| JsError::new("the page has no window"))?;
        let document = window.document().ok_or_else(|| JsError::new("the page has no document"))?;
        let focused = document.has_focus().map_err(|_| JsError::new("the page would not say whether it is focused"))?;

        Ok(Self { window, document, focused })
    }

    /// Opens `canvas` as the next window with `opening`, standing as the page has it now: its backing store as its
    /// surface, the page's device pixels to each CSS pixel as its scale, windowed, as a canvas laid out in a page is,
    /// and focused when the page has the keyboard and `canvas` is the active element. Makes `canvas` focusable when it
    /// carries no `tabindex`, and focuses it on open when no control on the page already holds focus. Its title is the
    /// canvas's id.
    pub fn open(&self, canvas: &HtmlCanvasElement, opening: &mut Opening) -> Shown {
        ensure_focusable(canvas);
        if should_focus_on_open(&self.document) {
            focus_canvas(canvas);
        }
        let focused = self.focused && is_active(&self.document, canvas);
        let feed = opening.open(Str::from_owned(canvas.id()), surface(canvas, &self.window), Mode::Windowed, focused);
        let size = Rc::new(Cell::new((canvas.width(), canvas.height())));

        Shown { feed, size }
    }
}

/// Listens to the page for what the canvas's window hears, pushing each event onto `window` as the page hears it: the
/// pointer, wheel, keys, and focus on `canvas`; the page's window focus, blur, and resizes; and the canvas laid out at
/// another size.
///
/// The wheel over the canvas stops the page's default, so the page does not scroll while the wheel turns over it.
///
/// Keys and focus are heard on `canvas` itself, which takes `tabindex="0"` when unset and takes focus on pointer press,
/// so typing into controls elsewhere on the page never reaches the engine. Keys whose browser default would move focus
/// off the canvas or scroll the page have their default prevented while keeping IME composition and browser shortcut
/// chords intact. A key that types a character pushes `KeyDown`, then `Text` of it, unless the page's input method
/// composes or Ctrl or Meta is held (ADR-0051).
///
/// **The canvas is drawn at the size the page lays it out at**, at `density`: whenever the page lays it out at
/// another size, which it measures in device pixels where it can, the window is resized to it, and the chassis
/// configures its surface to it as its next frame begins, which sets the canvas's backing store. The page lays the
/// canvas out once a frame at most, so a window dragged through many sizes is resized once a frame. The pointer and
/// the wheel are read in the pixels of the size last pushed, the window's as its actors were told it.
///
/// A resize is pushed as the window's surface reads then, whether or not it changed: the window's actor sends on only
/// one that did. What is pushed once the window root has been dropped reaches nothing, and is refused, which a
/// callback has no use for: the page stops listening when it drops what this returns.
///
/// # Errors
///
/// When the page has no window, or will not listen for one of the events.
pub fn listen(canvas: &HtmlCanvasElement, shown: &Shown, density: Density) -> Result<Listening, JsError> {
    let page = web_sys::window().ok_or_else(|| JsError::new("the page has no window"))?;
    ensure_focusable(canvas);
    let mut listening = Listening::new();
    let (window, sized) = (&shown.feed, shown.size());

    let pointer = Rc::new(Cell::new(PointerState::default()));
    listen_pointer(&mut listening, canvas, &page, window, &sized, &pointer)?;

    let (shown, turned, size) = (canvas.clone(), window.clone(), Rc::clone(&sized));
    listening.on_preventing(canvas, "wheel", move |event| {
        let Some(wheel) = event.dyn_ref::<WheelEvent>() else {
            return;
        };
        wheel.prevent_default();
        let (laid_out, from) = laid_out(&shown, size.get(), wheel);
        if let Some(event) = laid_out.wheel(from, (wheel.delta_x(), wheel.delta_y()), wheel.delta_mode()) {
            turned.push(event).ok();
        }
    })?;

    listen_keys(&mut listening, canvas, window)?;
    listen_focus(&mut listening, canvas, &page, window, &pointer)?;

    // The page's resize says its device pixels to each CSS pixel may have changed, as when it is zoomed, which the
    // observer does not see when the canvas's device pixels stay as they were.
    let (resized, size, scaled) = (window.clone(), Rc::clone(&sized), page.clone());
    listening.on(&page, "resize", move |_| {
        let (width, height) = size.get();
        resized.push(Event::Resized(Surface { width, height, scale: density.scale(scaled.device_pixel_ratio()) })).ok();
    })?;
    let in_device_pixels = measures_device_pixels();
    let measured = if in_device_pixels {
        ResizeObserverBoxOptions::DevicePixelContentBox
    } else {
        ResizeObserverBoxOptions::ContentBox
    };
    let resized = window.clone();
    listening.resized(canvas, measured, move |entries| {
        let Some(entry) = entries.iter().last().and_then(|entry| entry.dyn_into::<ResizeObserverEntry>().ok()) else {
            return;
        };
        let ratio = page.device_pixel_ratio();
        let (width, height) = laid_out_at(&entry, in_device_pixels).pixels(density, ratio, LONGEST);
        sized.set((width, height));
        resized.push(Event::Resized(Surface { width, height, scale: density.scale(ratio) })).ok();
    })?;

    Ok(listening)
}

/// The canvas's surface as the page has it now: its backing store, on a screen of the page's device pixels to each
/// CSS pixel.
fn surface(canvas: &HtmlCanvasElement, page: &web_sys::Window) -> Surface {
    Surface { width: canvas.width(), height: canvas.height(), scale: page.device_pixel_ratio() }
}

/// Whether the page measures an element's box in device pixels, as `devicePixelContentBoxSize`, which not every
/// browser gives: observing for a box the page has no name for throws, so it is asked first.
fn measures_device_pixels() -> bool {
    let global = js_sys::global();
    Reflect::get(&global, &JsValue::from_str("ResizeObserverEntry"))
        .and_then(|entry| Reflect::get(&entry, &JsValue::from_str("prototype")))
        .and_then(|prototype| Reflect::has(&prototype, &JsValue::from_str("devicePixelContentBoxSize")))
        .unwrap_or(false)
}

/// The size `entry` says the canvas is laid out at: in device pixels when the page measures them, and in CSS pixels
/// otherwise, as every page gives them. Its sides are read as a canvas whose lines run across, its inline size its
/// width.
fn laid_out_at(entry: &ResizeObserverEntry, in_device_pixels: bool) -> Measured {
    // Read only where the page gives it: it is no array elsewhere.
    let device = in_device_pixels
        .then(|| entry.device_pixel_content_box_size().get(0))
        .and_then(|size| size.dyn_into::<ResizeObserverSize>().ok());
    if let Some(size) = device {
        return Measured::DevicePixels { width: size.inline_size(), height: size.block_size() };
    }
    let content = entry.content_rect();

    Measured::CssPixels { width: content.width(), height: content.height() }
}

/// Where `pointer` is on `canvas`, drawn at `size`, in the canvas's pixels.
fn at(canvas: &HtmlCanvasElement, size: (u32, u32), pointer: &PointerEvent) -> (f32, f32) {
    let (laid_out, (from_left, from_top)) = laid_out(canvas, size, pointer);

    laid_out.pixel(from_left, from_top)
}

/// `canvas`, drawn at `size`, as the page lays it out now, and where `pointer` is from its top left, in CSS pixels:
/// measured from the canvas's box now, so a canvas moved or resized since is read where it is.
fn laid_out(canvas: &HtmlCanvasElement, (width, height): (u32, u32), pointer: &MouseEvent) -> (Canvas, (f64, f64)) {
    let shown = canvas.get_bounding_client_rect();
    let laid_out = Canvas::new(width, height, shown.width(), shown.height());
    let from = (f64::from(pointer.client_x()) - shown.left(), f64::from(pointer.client_y()) - shown.top());

    (laid_out, from)
}

/// Gives `canvas` a `tabindex` of `0` when it carries none, so clicking or tabbing can focus it.
fn ensure_focusable(canvas: &HtmlCanvasElement) {
    if !canvas.has_attribute("tabindex") {
        canvas.set_tab_index(0);
    }
}

/// Focuses `canvas` without scrolling the page.
fn focus_canvas(canvas: &HtmlCanvasElement) {
    let options = FocusOptions::new();
    options.set_prevent_scroll(true);
    canvas.focus_with_options(&options).ok();
}

/// Whether `canvas` is currently `document`'s active element.
fn is_active(document: &Document, canvas: &HtmlCanvasElement) -> bool {
    let element: &Element = canvas.as_ref();

    document.active_element().is_some_and(|active| active == *element)
}

/// Whether no control on `document` currently holds focus (nothing, `body`, or the document root is active), so a
/// newly opened canvas may take initial keyboard focus without stealing it from an existing control or canvas.
fn should_focus_on_open(document: &Document) -> bool {
    let Some(active) = document.active_element() else {
        return true;
    };
    let is_body = document.body().is_some_and(|body| {
        let element: &Element = body.as_ref();
        active == *element
    });
    let is_root = document.document_element().is_some_and(|root| active == root);

    is_body || is_root
}

/// Whether `target` is an editable form control or `contenteditable` element whose keys belong to the page rather
/// than the canvas.
fn is_editable(target: Option<EventTarget>) -> bool {
    let Some(target) = target else {
        return false;
    };
    let is_form = target.is_instance_of::<HtmlInputElement>()
        || target.is_instance_of::<HtmlTextAreaElement>()
        || target.is_instance_of::<HtmlSelectElement>();
    let is_content_editable = target.dyn_ref::<HtmlElement>().is_some_and(HtmlElement::is_content_editable);

    is_form || is_content_editable
}

/// Listens to `canvas` for `keydown` and `keyup`, preventing browser defaults on canvas navigation keys while keeping
/// IME composition, browser shortcut chords, and editable targets intact.
fn listen_keys(listening: &mut Listening, canvas: &HtmlCanvasElement, window: &WindowFeed) -> Result<(), JsError> {
    let pressed = window.clone();
    listening.on_preventing(canvas, "keydown", move |event| {
        if is_editable(event.target()) {
            return;
        }
        let Some(key) = event.dyn_ref::<KeyboardEvent>() else {
            return;
        };
        let name = key.key();
        let modifiers = Modifiers {
            ctrl: key.ctrl_key(),
            meta: key.meta_key(),
            alt: Alt::of(key.alt_key(), key.get_modifier_state("AltGraph")),
        };
        let composing = key.is_composing();
        if prevents_default(&name, composing, modifiers.is_browser_chord()) {
            key.prevent_default();
        }
        let text = typed(&name, composing, modifiers.is_typing_chord());
        let down =
            Event::KeyDown { code: Str::from_owned(key.code()), key: Str::from_owned(name), repeat: key.repeat() };
        pressed.push(down).ok();
        if let Some(text) = text {
            pressed.push(Event::Text { text }).ok();
        }
    })?;
    let released = window.clone();
    listening.on(canvas, "keyup", move |event| {
        if is_editable(event.target()) {
            return;
        }
        if let Some(key) = event.dyn_ref::<KeyboardEvent>() {
            released.push(Event::KeyUp { code: Str::from_owned(key.code()), key: Str::from_owned(key.key()) }).ok();
        }
    })?;

    Ok(())
}

/// Listens to `canvas` for pointer motion, presses, releases, cancellations, and lost capture: captures the primary
/// pointer on `pointerdown` so releases off the canvas still reach it, diffs `buttons` across events so chorded
/// buttons pressed or released during `pointermove` are emitted, and releases any held buttons on `pointercancel` or
/// `lostpointercapture`.
fn listen_pointer(
    listening: &mut Listening,
    canvas: &HtmlCanvasElement,
    page: &web_sys::Window,
    window: &WindowFeed,
    sized: &Rc<Cell<(u32, u32)>>,
    pointer_state: &Rc<Cell<PointerState>>,
) -> Result<(), JsError> {
    let (shown, feed, size, focused_page, state) =
        (canvas.clone(), window.clone(), Rc::clone(sized), page.clone(), Rc::clone(pointer_state));
    listening.on(canvas, "pointerdown", move |event| {
        let Some(pointer) = event.dyn_ref::<PointerEvent>() else {
            return;
        };
        if !pointer.is_primary() {
            return;
        }
        let needs_focus = focused_page.document().is_some_and(|document| !is_active(&document, &shown));
        if needs_focus {
            focus_canvas(&shown);
        }
        shown.set_pointer_capture(pointer.pointer_id()).ok();
        let mut current = state.get();
        current.down(at(&shown, size.get(), pointer), pointer.button(), pointer.buttons(), &mut |ev| {
            feed.push(ev).ok();
        });
        state.set(current);
    })?;

    let (shown, feed, size, state) = (canvas.clone(), window.clone(), Rc::clone(sized), Rc::clone(pointer_state));
    listening.on(canvas, "pointermove", move |event| {
        let Some(pointer) = event.dyn_ref::<PointerEvent>() else {
            return;
        };
        if !pointer.is_primary() {
            return;
        }
        let mut current = state.get();
        current.moved(at(&shown, size.get(), pointer), pointer.buttons(), &mut |ev| {
            feed.push(ev).ok();
        });
        state.set(current);
    })?;

    let (shown, feed, size, state) = (canvas.clone(), window.clone(), Rc::clone(sized), Rc::clone(pointer_state));
    listening.on(canvas, "pointerup", move |event| {
        let Some(pointer) = event.dyn_ref::<PointerEvent>() else {
            return;
        };
        if !pointer.is_primary() {
            return;
        }
        let mut current = state.get();
        current.up(at(&shown, size.get(), pointer), pointer.button(), pointer.buttons(), &mut |ev| {
            feed.push(ev).ok();
        });
        state.set(current);
        let should_release = !current.has_held() && shown.has_pointer_capture(pointer.pointer_id());
        if should_release {
            shown.release_pointer_capture(pointer.pointer_id()).ok();
        }
    })?;

    for event_name in ["pointercancel", "lostpointercapture"] {
        let (shown, feed, size, state) = (canvas.clone(), window.clone(), Rc::clone(sized), Rc::clone(pointer_state));
        listening.on(canvas, event_name, move |event| {
            let Some(pointer) = event.dyn_ref::<PointerEvent>() else {
                return;
            };
            if !pointer.is_primary() {
                return;
            }
            let mut current = state.get();
            current.release_all(Some(at(&shown, size.get(), pointer)), &mut |ev| {
                feed.push(ev).ok();
            });
            state.set(current);
        })?;
    }

    Ok(())
}

/// Listens to `canvas` and `page` for focus changes: leaving or returning to the browser tab or OS window keeps
/// `activeElement` on the canvas in browsers, so the page's blur drops focus (and releases any held pointer buttons)
/// and its focus restores it only when this canvas is the active element.
///
/// The focus lost is pushed before the releases, as a desktop hears them: the window then lets what was pressed go
/// itself, which is no click, and the releases reach its raw subscribers alone (ADR-0055).
fn listen_focus(
    listening: &mut Listening,
    canvas: &HtmlCanvasElement,
    page: &web_sys::Window,
    window: &WindowFeed,
    pointer_state: &Rc<Cell<PointerState>>,
) -> Result<(), JsError> {
    let gained = window.clone();
    listening.on(canvas, "focus", move |_| {
        gained.push(Event::FocusGained).ok();
    })?;
    let (lost, state) = (window.clone(), Rc::clone(pointer_state));
    listening.on(canvas, "blur", move |_| {
        lost.push(Event::FocusLost).ok();
        let mut current = state.get();
        current.release_all(None, &mut |ev| {
            lost.push(ev).ok();
        });
        state.set(current);
    })?;
    let (gained, shown, focused_page) = (window.clone(), canvas.clone(), page.clone());
    listening.on(page, "focus", move |_| {
        let active = focused_page.document().is_some_and(|document| is_active(&document, &shown));
        if active {
            gained.push(Event::FocusGained).ok();
        }
    })?;
    let (lost, state) = (window.clone(), Rc::clone(pointer_state));
    listening.on(page, "blur", move |_| {
        lost.push(Event::FocusLost).ok();
        let mut current = state.get();
        current.release_all(None, &mut |ev| {
            lost.push(ev).ok();
        });
        state.set(current);
    })?;

    Ok(())
}
