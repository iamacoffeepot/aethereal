//! Input through a screen's list (ADR-0056: Widget state is kept by key; Events call the screen's methods; Focus and
//! keys). The library keeps what each entry of the list it sent is, so a `Pointed` through a hit reaches the widget it
//! was listed over, in its own coordinates, or, for the wheel, the innermost scroll around it that can move; and a
//! `Keyed` through the keys the screen declared reaches its focus, then each widget its focus is within that hears the
//! key, innermost first, then its focus keys, then the screen.
//!
//! While a button is down, what the window's capture sends through an entry the press reached goes where the press
//! reached, kept by the screen (`held`), though the list has changed since and the entry's number names something
//! else; and to nothing when that widget has gone from the tree.
//!
//! A press of the main button on a widget that drags grips it, and a move past the threshold begins its drag, whose
//! release lands it rather than clicking (ADR-0056: Drag and drop is one path).
//!
//! A press shuts each open popup it lands outside of, and dismisses the tooltip the pointer is on; a click within a
//! popup's content that raises an event shuts it when it closes so; Escape shuts the topmost open popup; and a press behind a modal popup
//! reaches only its backdrop, which shuts it. The pointer coming onto and leaving each hit is kept, for the tooltips the
//! next `Prepare` looks at (ADR-0056: Popups draw in one top layer per screen).
//!
//! A screen that gives focus to a widget its tree does not hold yet, one its methods just revealed, waits to give it
//! until its view builds the tree again, and gives it then, if the widget stands there and can hold it.
//!
//! A press of the main button that lands in the screen outside a child it places mails that child an `Unfocus`, so the
//! child clears its focus as its parent takes the press (ADR-0056: Child actors).
//!
//! A widget changes its own state, kept in the table, and a change lays the screen out at the next `Prepare` though
//! its tree is the same, as a change of focus does. What it raises, and the keys nothing used, are handed back in
//! [`Heard`] for the screen's handler to take in with its `&mut self` and its turn.

mod held;
mod presses;
#[cfg(test)]
pub(super) mod tests;

pub(super) use held::Hold;
pub(super) use presses::Presses;

use super::clipboard::{self, Clipping};
use super::drags::{Away, Ended};
use super::keys::{self, MenuMove, Role};
use super::popups::{self, Hover, Pressing};
use super::selection::Copies;
use super::{Fresh, Last, Listed, Orders, Screen, Steering, Worked, flat_of};
use crate::child::Tells;
use crate::fonts::Asker;
use crate::input::{Erased, First, Hears, Input, Key, Pointing, Raised, Selecting, Used};
use crate::table::{Focus, Selection};
use crate::tree::{KeyPath, Node, Shape, Tree};
use crate::widget::Built;
use aethereal_actor::{Answered, Level, ProtocolRef, Time};
use aethereal_data::{ActorId, Plain};
use aethereal_math::Vec2;
use aethereal_render::draw_list::{Entry, Pointer};
use aethereal_window::{AllowIme, Button, Cursor, ImeAllowed, KeyCode, KeyEvent, Keyed, Over, Pointed, PointerEvent};
use core::iter;

/// The window's input method was asked to compose, or to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.ime_asked")]
pub struct ImeAsked;

/// What a turn of input leaves for the screen's handler: the events its widgets raised, for the screen's methods; the
/// keys that neither its focus nor its focus keys used, for its `key`; what to ask of its window's input method; the
/// drags dropped on other actors, to mail; the children a press outside them leaves, to mail an `Unfocus`; what to ask
/// of the clipboard; whether to copy the screen's selection, which the handler builds the view again for; and the lines
/// to log.
#[derive(Debug, Default)]
pub struct Heard {
    pub(crate) raised: Vec<Raised<Erased>>,
    pub(crate) keys: Vec<Key>,
    pub(crate) imes: Vec<AllowIme>,
    pub(crate) away: Vec<Away>,
    pub(crate) unfocused: Vec<ProtocolRef<Tells>>,
    pub(crate) clips: Vec<Clipping>,
    pub(crate) copies: Copies,
    pub(crate) lines: Vec<(Level, String)>,
    wheel_consumed: bool,
}

impl Heard {
    /// Creates a turn carrying `raised` events with all other fields at default.
    #[must_use]
    pub fn with_raised(raised: Vec<Raised<Erased>>) -> Self {
        Self { raised, ..Self::default() }
    }

    /// Whether a widget or modal backdrop explicitly consumed a pointer wheel event during this turn.
    #[must_use]
    pub const fn wheel_consumed(&self) -> bool {
        self.wheel_consumed
    }

    /// Whether the turn asked for the screen's selection to be copied: the handler builds the view again with every row
    /// the selection runs through ([`Screen::building_selection`]) and hands it to [`Screen::copy_selection`].
    #[must_use]
    pub fn copies_selection(&self) -> bool {
        self.copies == Copies::Selection
    }

    /// Asks the clipboard to hold `text`, the screen's selection as copied.
    pub(crate) fn copy(&mut self, text: String) {
        self.copies = Copies::Nothing;
        self.clips.push(Clipping::Copy(text));
    }
}

/// Where the text a key types goes, as it comes after the key (ADR-0051): to the focused widget, or nowhere, when the
/// screen's own `key` took the key that typed it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
pub(in crate::screen) enum Typed {
    #[default]
    Focus,
    Dropped,
}

/// The focus a screen waits to give a widget its tree does not hold yet, until its view builds the tree again.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
pub(in crate::screen) enum PendingFocus {
    /// It waits to give none.
    None,
    /// It gives the widget at this path focus in the next tree built, if it stands there and can hold it.
    On(KeyPath),
}

/// `event`, through an entry of the screen's list drawn `moved` from the screen's own coordinates, as the screen's own
/// coordinates place it: the window tells each entry of the pointer from where its list, and each shift around it,
/// drew it, so each place is moved back by the shifts. What a release was over is in its own entry's coordinates
/// whoever hears it, and stands as told.
fn in_screen(event: PointerEvent, moved: Vec2) -> PointerEvent {
    let at = |x: f32, y: f32| (x + moved.x, y + moved.y);
    match event {
        PointerEvent::PointerMoved { x, y } => {
            let (x, y) = at(x, y);
            PointerEvent::PointerMoved { x, y }
        }
        PointerEvent::PointerDown { x, y, button } => {
            let (x, y) = at(x, y);
            PointerEvent::PointerDown { x, y, button }
        }
        PointerEvent::PointerUp { x, y, button, over } => {
            let (x, y) = at(x, y);
            PointerEvent::PointerUp { x, y, button, over }
        }
        PointerEvent::Wheel { x, y, delta_x, delta_y } => {
            let (x, y) = at(x, y);
            PointerEvent::Wheel { x, y, delta_x, delta_y }
        }
        PointerEvent::PointerEntered | PointerEvent::PointerLeft => event,
    }
}

/// The place in a list of the entry numbered `entry`.
pub(super) fn place(entry: u32) -> usize {
    usize::try_from(entry).unwrap_or(usize::MAX)
}

impl Screen {
    /// Takes in a pointer event through an entry of the list it sent, `me` its actor: through a hit, it goes to the
    /// widget the hit is over, in the widget's own coordinates. A press of the main button there focuses the widget,
    /// when it can hold focus, and clears focus when it cannot, unless the hit passes the pointer on to what is beneath
    /// it, as a tooltip's does; and any press shuts each open popup it lands outside of. A click within a popup's
    /// content that raises an event, a choice made, shuts it when it closes so. The wheel slides the innermost scroll at or around the widget that can still
    /// move that way, on the popup content it is in. Through the backdrop behind a modal popup, a press shuts it.
    /// Through the hit over a child it places, a press into the child is taken in as one elsewhere in the screen.
    ///
    /// A press of the main button on a widget that drags grips it, a move through it past the threshold begins its
    /// drag, and the release through it lands the drag where it was over, and is no click; while a drag is under way,
    /// the pointer coming onto and leaving each hit lays the screen out, as the target it is over draws lit.
    ///
    /// While a button is down, a press, move, or release through an entry the first press reached goes where that
    /// press reached, though the list has changed since and the entry's number names something else there. A move or
    /// release to a widget that has gone from the tree goes nowhere, and a grip of that widget lets go, landing nothing.
    /// A release's `over` is read in the list last sent, as it was probed at the release. A press taken in at `now`, the
    /// time of the turn that takes it in, is counted with the presses before it in a row.
    pub fn pointed(&mut self, pointed: Pointed, me: ActorId, now: Time) -> Heard {
        self.pointed_entry(pointed.entry, pointed.event, me, now)
    }

    /// Takes in a pointer event through entry `entry` without requiring a window id (used by both OS windows and
    /// offscreen sandboxes).
    pub fn pointed_entry(&mut self, entry: u32, event: PointerEvent, me: ActorId, now: Time) -> Heard {
        let mut heard = Heard::default();
        let Some((listed, moved)) = self.reached_by(entry, event) else {
            return heard;
        };
        self.hold(entry, event, (&listed, moved));
        if let PointerEvent::PointerDown { .. } = event {
            self.steer(Steering::Pointer);
        }
        let event = in_screen(event, moved);
        let Listed::Hit(path) = listed else {
            self.pointed_non_hit(entry, listed, moved, event, now, &mut heard);
            return heard;
        };
        let follows = matches!(event, PointerEvent::PointerMoved { .. } | PointerEvent::PointerUp { .. });
        let gone = self.widget(&path).is_none();
        let lost = follows && gone;
        if lost {
            self.lost(&path);
            return heard;
        }
        self.note_pointer_event(event, now);
        let Some(ended) = self.pointer_phase(entry, &path, moved, event, &mut heard) else {
            return heard;
        };
        let dragged = matches!(ended, Ended::Drag(_));
        if let (Ended::Drag(payload), PointerEvent::PointerUp { over, .. }) = (ended, event) {
            self.land(&path, payload, over, me, &mut heard);
        }
        let origin = match self.origin(&path) {
            Some(origin) => origin,
            None if event == PointerEvent::PointerLeft => Vec2::ZERO,
            None => return heard,
        };
        let at = |x: f32, y: f32| Vec2::new(x, y) - origin;
        let pointing = match event {
            PointerEvent::PointerEntered => Pointing::Entered,
            PointerEvent::PointerLeft => Pointing::Left,
            PointerEvent::PointerMoved { x, y } => Pointing::Moved { at: at(x, y) },
            PointerEvent::PointerDown { x, y, button } => {
                let presses = self.count_press(&path, Vec2::new(x, y), button, now);
                Pointing::Down { at: at(x, y), button, presses }
            }
            PointerEvent::PointerUp { x, y, button, over } => {
                let over_it = self.is_over(&path, over, me);
                let clicks = over_it && !dragged;
                Pointing::Up { at: at(x, y), button, over: clicks }
            }
            PointerEvent::Wheel { delta_x, delta_y, .. } => {
                self.pointer_wheel(&path, Vec2::new(delta_x, delta_y), &mut heard);
                return heard;
            }
        };
        if let (Pointing::Down { button: Button::Main, presses, .. }, PointerEvent::PointerDown { x, y, .. }) =
            (pointing, event)
        {
            self.press_main(&path, entry, (Vec2::new(x, y), presses), &mut heard);
        }
        if matches!(pointing, Pointing::Down { .. }) {
            self.unkept.animator.note_activity(&path);
        }
        let was_open = self.popup_open(&path);
        let before = heard.raised.len();
        self.input(&path, &mut heard, |widget, state, input| widget.pointed(state, pointing, input));
        let opened_popup = !was_open && self.popup_open(&path);
        if opened_popup {
            self.focus_popup_typing_input(&path, &mut heard);
        }
        let clicked = matches!(pointing, Pointing::Up { button: Button::Main, over: true, .. });
        let chose = heard.raised.len() > before;
        let chosen = clicked && chose;
        if chosen {
            self.chosen(&path);
        }

        heard
    }

    /// Handles pointer events aimed at non-widget hit entries (`HoverBridge`, `Backdrop`, `Dismiss`, `Child`).
    fn pointed_non_hit(
        &mut self,
        entry: u32,
        listed: Listed,
        moved: Vec2,
        event: PointerEvent,
        now: Time,
        heard: &mut Heard,
    ) {
        match listed {
            Listed::HoverBridge(popup) => self.pointed_hover_bridge(entry, &popup, moved, event, now, heard),
            Listed::Backdrop(popup) => match event {
                PointerEvent::PointerDown { .. } => self.pressed_in(&Pressing::Behind(popup), heard),
                PointerEvent::Wheel { .. } => heard.wheel_consumed = true,
                PointerEvent::PointerEntered
                | PointerEvent::PointerLeft
                | PointerEvent::PointerMoved { .. }
                | PointerEvent::PointerUp { .. } => {}
            },
            Listed::Dismiss => {
                if let PointerEvent::PointerDown { .. } = event {
                    self.pressed_in(&Pressing::Outside, heard);
                }
            }
            Listed::Child(slot) => {
                if let PointerEvent::PointerDown { button, .. } = event {
                    self.pressed_into(&slot, button, heard);
                }
            }
            Listed::Hit(_) | Listed::Keys(_) | Listed::Draw(_) | Listed::Call(_) | Listed::Shift | Listed::Unshift => {}
        }
    }

    /// Records screen-space pointer coordinates for hover-intent corridor tracking.
    fn note_pointer_event(&mut self, event: PointerEvent, now: Time) {
        match event {
            PointerEvent::PointerMoved { x, y } => {
                self.unkept.hover_intent.note_pointer(Vec2::new(x, y), now);
                if self.unkept.hover_intent.has_active_tracking() {
                    self.hover = Hover::Moved;
                }
            }
            PointerEvent::PointerDown { x, y, .. } | PointerEvent::PointerUp { x, y, .. } => {
                self.unkept.hover_intent.note_pointer(Vec2::new(x, y), now);
            }
            PointerEvent::PointerEntered | PointerEvent::PointerLeft | PointerEvent::Wheel { .. } => {}
        }
    }

    /// Routes pointer enter, move, and leave transitions on a pass-through `Listed::HoverBridge` hit entry.
    fn pointed_hover_bridge(
        &mut self,
        entry: u32,
        popup: &KeyPath,
        moved: Vec2,
        event: PointerEvent,
        now: Time,
        heard: &mut Heard,
    ) {
        match event {
            PointerEvent::PointerEntered => {
                if let Some(stale) = self.enter_hover(entry, &Listed::HoverBridge(popup.clone()), moved) {
                    self.reach(&stale, false);
                    self.input(&stale, heard, |widget, state, input| widget.pointed(state, Pointing::Left, input));
                }
                if self.unkept.hover_intent.enter_bridge(popup) {
                    self.hover = Hover::Moved;
                }
            }
            PointerEvent::PointerLeft => {
                let still_on_bridge = self.leave_bridge_hover(entry, popup);
                if !still_on_bridge && self.unkept.hover_intent.leave_bridge(popup) {
                    self.hover = Hover::Moved;
                }
            }
            PointerEvent::PointerMoved { x, y } => {
                self.unkept.hover_intent.note_pointer(Vec2::new(x, y), now);
                self.hover = Hover::Moved;
            }
            PointerEvent::PointerDown { .. } | PointerEvent::PointerUp { .. } | PointerEvent::Wheel { .. } => {}
        }
    }

    /// Delivers a wheel turn to `path` or its ancestors via `Widget::wheel`, falling back to enclosing scrolls.
    fn pointer_wheel(&mut self, path: &KeyPath, delta: Vec2, heard: &mut Heard) {
        let chain: Vec<KeyPath> = iter::once(path.clone()).chain(self.surfaced(path)).collect();
        for at in &chain {
            let used = self.input(at, heard, |widget, state, input| widget.wheel(state, delta, input));
            if used == Some(Used::Used) {
                heard.wheel_consumed = true;
                return;
            }
        }
        self.wheel(path, delta);
    }

    /// Takes in a press of the main button through the hit numbered `entry` over the widget at `path`, at `at` in the
    /// screen's pixels, the `presses`th in a row: unless the hit passes the pointer on to what is beneath it, it gives
    /// focus to the widget the press lands on ([`pressed_focus`](Self::pressed_focus)), and starts or clears the
    /// selection there, reaching the widget as a panel when its hit blocks the pointer with the default cursor.
    fn press_main(&mut self, path: &KeyPath, entry: u32, (at, presses): (Vec2, u32), heard: &mut Heard) {
        let hit = self.listed.get(place(entry));
        let passes = matches!(hit, Some(Entry::Hit { pointer: Pointer::Passes(_), .. }));
        let panel = matches!(hit, Some(Entry::Hit { pointer: Pointer::Blocks(Cursor::Default), .. }));
        if passes {
            return;
        }
        let focus = self.pressed_focus(path);
        self.refocus(focus, heard);
        self.press_select(path, at, (presses, panel), heard);
    }

    /// The focus a press of the main button on the widget at `path` gives: the widget, when it can hold focus;
    /// otherwise the nearest widget around it on its surface that can, when a press within it is a press on it, as on an
    /// icon a program draws on a button; and none when the nearest holds content of its own, as a scroll's rows and a
    /// tab's panel are, or none around it can hold focus, so a press on a panel clears focus.
    fn pressed_focus(&self, path: &KeyPath) -> Focus {
        if self.widget(path).is_some_and(Built::focusable) {
            return Focus::On(path.clone());
        }
        let nearest = self.surfaced(path).into_iter().find(|around| self.widget(around).is_some_and(Built::focusable));
        match nearest {
            Some(around) if self.widget(&around).is_some_and(Built::presses_within) => Focus::On(around),
            Some(_) | None => Focus::Nowhere,
        }
    }

    /// Takes in a press of `button` into the child placed in the slot at `slot`, as a press on the screen that reaches
    /// no widget that holds focus: the main button clears focus, stopping the window's input method, and mails each
    /// other child shown an `Unfocus`; and any button shuts each open popup it lands outside of. The child hears the
    /// press itself, so the screen raises nothing of its own.
    fn pressed_into(&mut self, slot: &KeyPath, button: Button, heard: &mut Heard) {
        self.pressed_in(&Pressing::At(slot.clone()), heard);
        if button == Button::Main {
            self.refocus(Focus::Nowhere, heard);
            self.table.select(Selection::Nothing);
            self.fresh = Fresh::Stale;
            let others = self.shown_children().into_iter().filter(|(shown, _)| shown != slot);
            heard.unfocused.extend(others.map(|(_, child)| child));
        }
    }

    /// Takes in a key or typed text through the keys the screen declared. A key of `first`, the keys the screen takes
    /// before its focus ([`Controls::FIRST`](crate::Controls::FIRST)), goes to the screen's own `key` alone; any other
    /// goes to the focused widget, then, when it passed it, to the focus keys, Tab and Escape, then to the screen's
    /// `key`. Typed text goes where the key that typed it went: to the focused widget, unless the screen's `key` took
    /// that key, when it is dropped, so a key the screen takes never types into a text input it focused. What the input
    /// method composes goes to the focused widget, as it follows no key of its own. The modifiers are watched as they go
    /// down and come up, whichever declaration they come through.
    /// Advances screen-level hover, press, drag, and selection state for a pointer event on `path`.
    /// Returns `None` when a `PointerLeft` does not clear hover because `path` remains hovered under another entry.
    fn pointer_phase(
        &mut self,
        entry: u32,
        path: &KeyPath,
        moved: Vec2,
        event: PointerEvent,
        heard: &mut Heard,
    ) -> Option<Ended> {
        let ended = match event {
            PointerEvent::PointerEntered => {
                self.hover_entered(entry, path, moved, heard);
                Ended::Press
            }
            PointerEvent::PointerLeft => {
                if !self.hover_left(entry, path) {
                    return None;
                }
                Ended::Press
            }
            PointerEvent::PointerDown { x, y, button } => {
                self.pressed_in(&Pressing::At(path.clone()), heard);
                if button == Button::Secondary {
                    self.open_secondary(path, Vec2::new(x, y));
                }
                if button == Button::Main {
                    self.grip(path, Vec2::new(x, y));
                    heard.unfocused.extend(self.shown_children().into_iter().map(|(_, child)| child));
                }
                Ended::Press
            }
            PointerEvent::PointerMoved { x, y } => {
                self.drag_to(path, Vec2::new(x, y));
                self.drag_select(Vec2::new(x, y));
                Ended::Press
            }
            PointerEvent::PointerUp { button: Button::Main, .. } => {
                self.let_select();
                self.let_go(path)
            }
            PointerEvent::PointerUp { .. } | PointerEvent::Wheel { .. } => Ended::Press,
        };
        Some(ended)
    }

    /// Records that `entry` was entered at `path`, delivering `Pointing::Left` to any stale occupant of `entry`.
    fn hover_entered(&mut self, entry: u32, path: &KeyPath, moved: Vec2, heard: &mut Heard) {
        if let Some(stale) = self.enter_hover(entry, &Listed::Hit(path.clone()), moved) {
            self.reach(&stale, false);
            self.input(&stale, heard, |widget, state, input| widget.pointed(state, Pointing::Left, input));
        }
        self.reach(path, true);
        self.passed();
    }

    /// Removes `entry` from hovered tracking; answers whether `path` is no longer hovered anywhere and should hear `Left`.
    fn hover_left(&mut self, entry: u32, path: &KeyPath) -> bool {
        if self.leave_hover(entry, path) {
            return false;
        }
        self.reach(path, false);
        self.passed();
        true
    }

    pub fn keyed(&mut self, keyed: Keyed, first: &[First]) -> Heard {
        self.keyed_entry(keyed.entry, keyed.event, first)
    }

    /// Takes in a keyboard event through entry `entry` without requiring a window id (used by both OS windows and
    /// offscreen sandboxes).
    pub fn keyed_entry(&mut self, entry: u32, event: KeyEvent, first: &[First]) -> Heard {
        let mut heard = Heard::default();
        let Some(Listed::Keys(role)) = self.listing.get(place(entry)) else {
            return heard;
        };
        let screen = *role == Role::Screen;
        match event {
            KeyEvent::KeyDown { code, key, repeat } => {
                self.modifiers.pressed(&code);
                if !keys::is_modifier(&code) {
                    self.steer(Steering::Keys);
                }
                if screen {
                    let key = Key { code, key, repeat, held: self.modifiers.held() };
                    self.typed = self.pressed(key, first, &mut heard);
                }
            }
            KeyEvent::KeyUp { code, .. } => {
                self.modifiers.released(&code);
                self.typed = Typed::Focus;
            }
            KeyEvent::Text { text } if screen => {
                let focused = self.table.focus().clone();
                if let (Focus::On(path), Typed::Focus) = (focused, self.typed) {
                    self.unkept.animator.note_activity(&path);
                    self.input(&path, &mut heard, |widget, state, input| widget.typed(state, &text, input));
                }
            }
            KeyEvent::Composing { text, caret } if screen => {
                let focused = self.table.focus().clone();
                if let Focus::On(path) = focused {
                    self.unkept.animator.note_activity(&path);
                    self.input(&path, &mut heard, |widget, state, input| widget.composing(state, &text, caret, input));
                }
            }
            KeyEvent::Text { .. } | KeyEvent::Composing { .. } => {}
        }

        heard
    }

    /// Gives the screen's focus to the widget at `path`, as a press on it would, when it can hold focus: for a screen
    /// that brings focus to a widget of its own accord, as a console to its line as it opens. A widget the tree it last
    /// built holds is given it now; one it does not hold yet, as a line its methods just revealed, is given it once the
    /// view builds the tree again, if it stands there then. The next `Prepare` lays the screen out, and allows the
    /// window's input method when the widget types.
    pub fn focus(&mut self, path: &KeyPath) {
        self.pending = if self.widget(path).is_some_and(Built::focusable) {
            PendingFocus::None
        } else {
            PendingFocus::On(path.clone())
        };
        self.focus_now(path);
    }

    /// Clears the screen's focus, and any it waits to give, and answers what that raised, for the screen's handler to
    /// take in: the `blur` of a text input that had it, and the stop of the window's input method. As a screen does on
    /// an `Unfocus` from the screen that places it, when a press lands in that screen outside it.
    pub fn clear_focus(&mut self) -> Heard {
        let mut heard = Heard::default();
        self.refocus(Focus::Nowhere, &mut heard);

        heard
    }

    /// Notes that the person steered the screen as `steering` says: a change while a widget has focus lays the screen
    /// out at the next `Prepare`, so its focus ring shows or goes.
    fn steer(&mut self, steering: Steering) {
        let focused = matches!(self.table.focus(), Focus::On(_));
        let changes = self.steering != steering;
        self.steering = steering;
        if changes && focused {
            self.fresh = Fresh::Stale;
        }
    }

    /// Moves focus to the first focusable typing input inside the content of a newly opened popup.
    fn focus_popup_typing_input(&mut self, popup: &KeyPath, heard: &mut Heard) {
        let target = {
            let Worked { last: Last::Built(tree), shape, .. } = &*self.unkept else {
                return;
            };
            let mut fresh = Shape::default();
            let Some(flat) = flat_of(tree, shape, &mut fresh) else {
                return;
            };
            let Some(popper) = tree.find(popup).and_then(|node| popups::popper(node.widget())) else {
                return;
            };
            flat.iter()
                .find(|node| {
                    popper.contains(popup, node.path)
                        && node.node.widget().focusable()
                        && node.node.widget().hears() == Hears::Typing
                })
                .map(|node| node.path.clone())
        };
        if let Some(target) = target {
            self.refocus(Focus::On(target), heard);
        }
    }

    /// Gives focus to the widget at `path` in the tree it last built, when it stands there and can hold it.
    fn focus_now(&mut self, path: &KeyPath) {
        let focusable = self.widget(path).is_some_and(Built::focusable);
        let moves = focusable && *self.table.focus() != Focus::On(path.clone());
        if moves {
            self.table.focus_on(Focus::On(path.clone()));
            self.fresh = Fresh::Stale;
        }
    }

    /// Gives the focus the screen waits to give, now that its view built the tree again: to the widget it names if it
    /// stands there and can hold it, and to none otherwise, as the screen asked for focus on a widget its view did not
    /// build. Also drops active focus if the focused widget left the tree or became non-focusable (such as disabled).
    pub(super) fn settle_focus(&mut self) {
        if let PendingFocus::On(path) = &self.pending {
            let path = path.clone();
            self.pending = PendingFocus::None;
            self.focus_now(&path);
        }
        if let Focus::On(path) = self.table.focus() {
            let holds = self.widget(path).is_some_and(Built::focusable);
            if !holds {
                self.table.focus_on(Focus::Nowhere);
                self.fresh = Fresh::Stale;
            }
        }
    }

    /// Hands `key` to the widget at `path` in the tree it last built as though it had the screen's focus, and answers
    /// what it raised, for the screen's handler to take in: a key the screen took passed on to a widget without focus,
    /// as a console's Page Up to its scrollback while its line has focus. Nothing when no widget stands there.
    pub fn press_key(&mut self, path: &KeyPath, key: &Key) -> Heard {
        let mut heard = Heard::default();
        self.input(path, &mut heard, |widget, state, input| widget.key(state, key, input));

        heard
    }

    /// Takes in the tree the screen's view built after its methods took in what input raised, so the next input reaches
    /// its widgets as they now are; the next `Prepare` lays it out.
    pub fn rebuilt(&mut self, tree: Tree) {
        self.unkept.built(tree);
        self.settle_focus();
        self.fresh = Fresh::Stale;
    }

    /// The window's input method was changed as asked, or not: one not changed is logged.
    pub fn ime_answered(&mut self, answered: Answered<ImeAllowed>, _: ImeAsked) -> Orders {
        let mut orders = Orders::default();
        if let refused @ (Answered::Yes(ImeAllowed::Refused(_)) | Answered::No(_)) = answered {
            orders.log(Level::Debug, format!("the window's input method was not changed: {refused:?}"));
        }

        orders
    }

    /// Takes in `key`, pressed: the screen alone when it is one of `first`; otherwise the focused widget, each widget it
    /// is within that hears the key, innermost first and up to the popup whose content it is in, the focus keys, and the
    /// screen, in turn, until one uses it. Answers where the text it types goes: to the focus, or nowhere when the
    /// screen took it.
    fn pressed(&mut self, key: Key, first: &[First], heard: &mut Heard) -> Typed {
        let taken_first = first.iter().any(|first| first.takes(&key));
        if taken_first {
            heard.keys.push(key);
            return Typed::Dropped;
        }
        let focus = self.table.focus().clone();
        let before = heard.raised.len();
        let was_open = match &focus {
            Focus::On(path) => self.popup_open(path),
            Focus::Nowhere => false,
        };
        let (focused, around) = match &focus {
            Focus::On(path) => {
                let used = self.input(path, heard, |widget, state, input| widget.key(state, &key, input));
                (used, self.surfaced(path))
            }
            Focus::Nowhere => (None, Vec::new()),
        };
        if let Focus::On(path) = &focus {
            if !was_open && self.popup_open(path) {
                self.focus_popup_typing_input(path, heard);
            }
        }
        if focused == Some(Used::Used) {
            if let Focus::On(path) = &focus {
                self.unkept.animator.note_activity(path);
            }
            let activates = matches!(key.key_code(), Some(KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space));
            if activates && heard.raised.len() > before {
                if let Focus::On(path) = &focus {
                    self.chosen(path);
                }
            }
            return Typed::Focus;
        }
        for within in around {
            let listens = self.widget(&within).is_some_and(|widget| widget.hears().holds(&key.code));
            if !listens {
                continue;
            }
            let used = self.input(&within, heard, |widget, state, input| widget.key(state, &key, input));
            if used == Some(Used::Used) {
                return Typed::Focus;
            }
        }
        if self.focus_key(&key, heard) == Used::Used {
            return Typed::Focus;
        }
        if self.modal_key(&key, heard) == Used::Used {
            return Typed::Focus;
        }
        heard.keys.push(key);

        Typed::Dropped
    }

    /// Delivers `key` to the topmost open modal popup if it hears the key code and no typing widget holds focus.
    fn modal_key(&mut self, key: &Key, heard: &mut Heard) -> Used {
        let modal = {
            let Worked { last: Last::Built(tree), shape, .. } = &*self.unkept else {
                return Used::Passed;
            };
            let mut fresh = Shape::default();
            let Some(flat) = flat_of(tree, shape, &mut fresh) else {
                return Used::Passed;
            };
            if keys::typing(&flat, self.table.focus()) {
                return Used::Passed;
            }
            let surfaces = popups::surfaces(&flat, &self.table);
            popups::topmost_modal_keys(&flat, &surfaces, &self.table)
        };
        let Some((modal_path, listened)) = modal else {
            return Used::Passed;
        };
        if !listened.holds(&key.code) {
            return Used::Passed;
        }
        let used = self.input(&modal_path, heard, |widget, state, input| widget.key(state, key, input));

        used.unwrap_or(Used::Passed)
    }

    /// Takes in `key` as a focus key: Tab moves focus to the next widget it reaches in tree order, and with Shift to
    /// the one before, within the topmost modal popup while one is open, and slides each scroll around it to show it;
    /// ArrowDown/ArrowUp/Home/End step across focusable items inside the topmost open popup when not typing; and
    /// Escape shuts the topmost open popup, or with none open clears focus while a widget has it.
    fn focus_key(&mut self, key: &Key, heard: &mut Heard) -> Used {
        match key.key_code() {
            Some(KeyCode::Tab) => self.tab(key.held.shift, heard),
            Some(KeyCode::Escape) => self.escape(heard),
            Some(KeyCode::ArrowDown) => self.step_popup(MenuMove::Next, heard),
            Some(KeyCode::ArrowUp) => self.step_popup(MenuMove::Previous, heard),
            Some(KeyCode::Home) => self.step_popup(MenuMove::First, heard),
            Some(KeyCode::End) => self.step_popup(MenuMove::Last, heard),
            _ => Used::Passed,
        }
    }

    /// Moves focus within the topmost open popup's focusable items (skipped while typing or when no items exist).
    fn step_popup(&mut self, movement: MenuMove, heard: &mut Heard) -> Used {
        let Worked { last: Last::Built(tree), shape, .. } = &*self.unkept else {
            return Used::Passed;
        };
        let mut fresh = Shape::default();
        let Some(flat) = flat_of(tree, shape, &mut fresh) else {
            return Used::Passed;
        };
        if keys::typing(&flat, self.table.focus()) {
            return Used::Passed;
        }
        let surfaces = popups::surfaces(&flat, &self.table);
        let Some(reaches) = popups::topmost_items(&flat, &surfaces, &self.table) else {
            return Used::Passed;
        };
        let to = keys::stepped(&flat, &reaches, self.table.focus(), movement);
        if to == Focus::Nowhere {
            return Used::Passed;
        }
        self.refocus(to.clone(), heard);
        if let Focus::On(path) = &to {
            self.reveal(path);
        }

        Used::Used
    }

    /// Moves focus to the next widget Tab reaches, or with `back` the one before, and brings it into view.
    fn tab(&mut self, back: bool, heard: &mut Heard) -> Used {
        let Worked { last: Last::Built(tree), shape, .. } = &*self.unkept else {
            return Used::Passed;
        };
        let mut fresh = Shape::default();
        let Some(flat) = flat_of(tree, shape, &mut fresh) else {
            return Used::Passed;
        };
        let surfaces = popups::surfaces(&flat, &self.table);
        let reaches = popups::tabbable(&flat, &surfaces, &self.table, self.focus_trap());
        let to = keys::tabbed(&flat, &reaches, self.table.focus(), back);
        self.refocus(to.clone(), heard);
        if let Focus::On(path) = &to {
            self.reveal(path);
        }

        Used::Used
    }

    /// Shuts the topmost open popup, or, with none open, clears focus while a widget has it.
    fn escape(&mut self, heard: &mut Heard) -> Used {
        let shut = self.shut_topmost(heard);
        if shut == Used::Used {
            return Used::Used;
        }
        let unfocused = *self.table.focus() == Focus::Nowhere;
        if unfocused {
            return Used::Passed;
        }
        self.refocus(Focus::Nowhere, heard);

        Used::Used
    }

    /// Gives the screen's focus to `focus`, in place of any it waits to give: a change lays the screen out at the next
    /// `Prepare`, tells the widget that had it that it lost it, which a text input raises its `blur` for, and allows or
    /// stops the window's input method as a widget that types gains or loses it.
    pub(super) fn refocus(&mut self, focus: Focus, heard: &mut Heard) {
        self.pending = PendingFocus::None;
        if *self.table.focus() == focus {
            return;
        }
        if let Focus::On(had) = self.table.focus().clone() {
            self.input(&had, heard, |widget, state, input| widget.blurred(state, input));
        }
        let typing = match &focus {
            Focus::On(path) => self.widget(path).is_some_and(|widget| widget.hears() == Hears::Typing),
            Focus::Nowhere => false,
        };
        self.table.focus_on(focus);
        self.fresh = Fresh::Stale;
        heard.imes.extend(self.typing(typing));
    }

    /// The widget at `path` in the last tree built, if it has one there.
    pub(super) fn widget(&self, path: &KeyPath) -> Option<&dyn Built> {
        let Last::Built(tree) = &self.unkept.last else {
            return None;
        };

        tree.find(path).map(Node::widget)
    }

    /// Where the last layout put the widget at `path`, its border box's top left in the screen's pixels.
    fn origin(&self, path: &KeyPath) -> Option<Vec2> {
        self.laid(path).map(|laid| laid.rect.min)
    }

    /// Whether `over`, what a release was over, is the hit over the widget at `path` in the list of `me`.
    fn is_over(&self, path: &KeyPath, over: Over, me: ActorId) -> bool {
        let Over::Entry { actor, entry, .. } = over else {
            return false;
        };
        let ours = actor.id() == me;
        let listed = self.listing.get(place(entry));
        let this = listed == Some(&Listed::Hit(path.clone()));

        ours && this
    }

    /// Hands input to the widget at `path`, with its state as the table keeps it, or first made, and where layout put
    /// it, and answers what it said: none when the last tree or layout has no widget there. A state it changed is kept,
    /// and lays the screen out at the next `Prepare`; what it raised is handed back in `heard`.
    pub(super) fn input<T>(
        &mut self,
        path: &KeyPath,
        heard: &mut Heard,
        take: impl FnOnce(&dyn Built, &mut Vec<u8>, &mut Input<'_, '_>) -> T,
    ) -> Option<T> {
        let scale = self.scale();
        let held = self.modifiers.held();
        let Worked { last: Last::Built(tree), fonts, texts, placed, local_clipboard, .. } = &mut *self.unkept else {
            return None;
        };
        let node = tree.find(path)?;
        let (_, laid) = placed.iter().find(|(placed, _)| placed == path)?;
        let widget = node.widget();
        let mut state = self.table.bytes(path).map_or_else(|| widget.first_state(), <[u8]>::to_vec);
        let before = state.clone();
        let mut measuring = fonts.measuring(texts, scale);
        measuring.at(path, Asker::Drawing);
        let (mut clips, mut selecting) = (Vec::new(), Vec::new());
        let mut input =
            Input::new(node.style(), *laid, &mut measuring, (&mut heard.raised, &mut clips, &mut selecting))
                .with_held(held);
        let took = take(widget, &mut state, &mut input);
        for clip in clipboard::clippings(clips, path) {
            if let Clipping::Copy(text) | Clipping::Cut(text, _) = &clip {
                *local_clipboard = Some(aethereal_data::Str::copy_str(text));
            }
            heard.clips.push(clip);
        }
        if state != before {
            self.table.write(path, widget.state_kind(), state);
            self.fresh = Fresh::Stale;
        }
        for asked in selecting {
            match asked {
                Selecting::All => self.select_all(path),
                Selecting::Copy if self.table.selection().selects() => heard.copies = Copies::Selection,
                Selecting::Copy => {}
            }
        }

        Some(took)
    }
}
