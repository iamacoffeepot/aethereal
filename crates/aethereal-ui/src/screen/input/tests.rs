//! A screen's input: where the pointer and the keys its list reaches go, what its widgets raise, how its focus moves
//! and what keys it declares for it, read from what each turn of input hands back and the lists its `Prepare`s send.

use super::super::keys::Role;
use super::super::orders::Order;
use super::super::tests::{answered, id, last_list, mono, screen};
use super::super::{Listed, Outcome, Screen};
use super::Heard;
use crate::draw::Content;
use crate::input::{First, Held, Input, Key, Pointing, Raised};
use crate::style::{Length, Style};
use crate::table::Focus;
use crate::tree::{ItemKey, KeyPath, Node, Segment, Tree};
use crate::widget::{Arrange, Draws, Laid, Stateless, Widget};
use crate::widgets::{
    Button, Column, Editing, Press, Scroll, Selectable, Slider, Sliding, Tab, Tabs, Text, TextInput, Toggle,
};
use aethereal_actor::{ProtocolRef, SeatNumber, Seated, Time};
use aethereal_data::Str;
use aethereal_data::{ActorId, text};
use aethereal_math::Vec2;
use aethereal_render::draw_list::{Entry, Pointer};
use aethereal_render::text::{Colour, Face, Font, Run};
use aethereal_window::WindowId;
use aethereal_window::{AllowIme, Button as Pressed, Cursor, KeyEvent, KeySet, Keyed, Over, Pointed, PointerEvent};

/// The window the screen draws in.
pub(in crate::screen) fn window() -> WindowId {
    id(0)
}

/// The events the tests' widgets raise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::screen) enum Ev {
    Click(u32),
    Changed,
    Submitted,
    Flipped,
    Slid,
    Opened,
    Placed(u32),
    LetGo,
    Discarded,
    Blurred,
}

/// The screen's actor, as the window names it.
pub(in crate::screen) fn me() -> ActorId {
    ActorId::new(1)
}

/// What a release over an entry of the screen's own list names it as.
pub(in crate::screen) fn mine() -> ProtocolRef<aethereal_window::Hearer> {
    ProtocolRef::found(Seated { id: me(), seat: SeatNumber::new(1) })
}

/// A box `width` by `height` logical pixels, its text in the renderer's monospace font.
pub(in crate::screen) fn sized(width: f32, height: f32) -> Style {
    Style { width: Length::Pixels(width), height: Length::Pixels(height), font: Font::Mono, ..Style::default() }
}

/// A tree of a column over `children`, at the screen's top left.
pub(in crate::screen) fn column(children: Vec<Node>) -> Tree {
    Tree::new(Node::new(Segment::Place(0), Column, Style::default(), children))
}

/// The path of the column's child at `place`.
pub(in crate::screen) fn child(place: u32) -> KeyPath {
    KeyPath::of(&[Segment::Place(0), Segment::Place(place)])
}

/// Lays `tree` out on `screen` with `hotkeys`, every draw answered made: what the `Prepare` did, and every order sent
/// on the way.
pub(in crate::screen) fn laid(screen: &mut Screen, tree: Tree, hotkeys: &[&'static str]) -> (Outcome, Vec<Order>) {
    let prepared = screen.prepare(tree, hotkeys);

    (prepared.outcome, answered(screen, &prepared.orders, false))
}

/// The number of the entry of the screen's list that is the hit over the widget at `path`.
pub(in crate::screen) fn hit(screen: &Screen, path: &KeyPath) -> u32 {
    screen.hit_entry(path).unwrap_or_else(|| panic!("the screen lists a hit over {path:?}: {:?}", screen.listing))
}

/// The number of the entry of the screen's list that declares the keys of `role`.
pub(in crate::screen) fn keys(screen: &Screen, role: Role) -> u32 {
    let listed = Listed::Keys(role);
    let Some(at) = screen.listing.iter().position(|entry| *entry == listed) else {
        panic!("the screen declares keys of {role:?}: {:?}", screen.listing);
    };

    u32::try_from(at).unwrap_or(u32::MAX)
}

/// `event` through the entry `entry` of the screen's list.
pub(in crate::screen) fn point(screen: &mut Screen, entry: u32, event: PointerEvent) -> Heard {
    screen.pointed(Pointed { window: window(), entry, event }, me(), Time::ZERO)
}

/// A press of the main button at `x`, `y` through the entry `entry`.
pub(in crate::screen) fn press(screen: &mut Screen, entry: u32, x: f32, y: f32) -> Heard {
    point(screen, entry, PointerEvent::PointerDown { x, y, button: Pressed::Main })
}

/// A release of the main button at `x`, `y` through the entry `entry`, over `over`.
pub(in crate::screen) fn release(screen: &mut Screen, entry: u32, x: f32, y: f32, over: Over) -> Heard {
    point(screen, entry, PointerEvent::PointerUp { x, y, button: Pressed::Main, over })
}

/// The release's place over the entry `entry` of the screen's own list.
pub(in crate::screen) fn over(entry: u32, x: f32, y: f32) -> Over {
    Over::Entry { actor: mine(), entry, x, y }
}

/// The key at `code`, meaning `key`, pressed through the entry `entry`.
pub(in crate::screen) fn key_down(screen: &mut Screen, entry: u32, code: &str, key: &str) -> Heard {
    let event = KeyEvent::KeyDown { code: Str::copy_str(code), key: Str::copy_str(key), repeat: false };

    screen.keyed(Keyed { window: window(), entry, event }, &[])
}

/// `text` typed through the entry `entry`.
pub(in crate::screen) fn typed(screen: &mut Screen, entry: u32, text: &str) -> Heard {
    screen.keyed(Keyed { window: window(), entry, event: KeyEvent::Text { text: Str::copy_str(text) } }, &[])
}

/// What `heard` raised, as the tests' events.
pub(in crate::screen) fn raised(heard: Heard) -> Vec<Raised<Ev>> {
    heard
        .raised
        .into_iter()
        .map(|raised| match raised.typed::<Ev>() {
            Ok(raised) => raised,
            Err(other) => panic!("the tests' widgets raise the tests' events: {other:?}"),
        })
        .collect()
}

/// The codes of the keys `heard` left for the screen.
pub(in crate::screen) fn left_over(heard: &Heard) -> Vec<&str> {
    heard.keys.iter().map(|key| key.code.as_str()).collect()
}

/// A text input of `text`, raising `Changed`, and `Submitted` with Enter, 100 by 20 logical pixels.
pub(in crate::screen) fn text_input(text: &str) -> Node {
    Node::new(Segment::Place(0), TextInput::new(text, Ev::Changed).submit(Ev::Submitted), sized(100.0, 20.0), vec![])
}

/// A screen whose monospace font's metrics have come, so its texts lay out.
pub(in crate::screen) fn screen_with_fonts() -> Screen {
    let mut screen = screen();
    screen.metrics_read(Face::regular(Font::Mono), mono(), Vec::new());

    screen
}

#[test]
fn a_click_is_a_press_and_a_release_over_the_same_button_and_not_one_released_elsewhere() {
    // Catches a click raised on the press, so a press dragged off to cancel still acts; one raised on any release, so a
    // drag from the button dropped on another acts; and the arguments of the event lost or swapped on the way.
    let mut screen = screen();
    let button = Node::new(Segment::Place(0), Button::new(Ev::Click(7)), sized(40.0, 20.0), vec![]);
    laid(&mut screen, column(vec![button]), &[]);
    let entry = hit(&screen, &child(0));

    let pressed = raised(press(&mut screen, entry, 10.0, 10.0));
    let clicked = raised(release(&mut screen, entry, 12.0, 10.0, over(entry, 12.0, 10.0)));
    press(&mut screen, entry, 10.0, 10.0);
    let elsewhere = raised(release(&mut screen, entry, 90.0, 90.0, Over::Nothing));

    assert_eq!(pressed, vec![]);
    assert_eq!(clicked, vec![Raised::Event(Ev::Click(7))]);
    assert_eq!(elsewhere, vec![]);
}

#[test]
fn a_press_its_window_let_go_as_it_lost_the_keyboard_clicks_nothing_and_is_over() {
    // Catches a switch to another window with the button down, the pointer still over what it pressed, taken as a
    // click; and the press kept, so the next release over the button clicks it with no press of its own.
    let mut screen = screen();
    let button = Node::new(Segment::Place(0), Button::new(Ev::Click(7)), sized(40.0, 20.0), vec![]);
    laid(&mut screen, column(vec![button]), &[]);
    let entry = hit(&screen, &child(0));
    press(&mut screen, entry, 10.0, 10.0);

    let let_go = raised(release(&mut screen, entry, 10.0, 10.0, Over::Lost));
    let late = raised(release(&mut screen, entry, 10.0, 10.0, over(entry, 10.0, 10.0)));

    assert_eq!(let_go, vec![]);
    assert_eq!(late, vec![]);
}

#[test]
fn a_click_after_the_view_rebuilt_raises_the_arguments_the_new_view_copied() {
    // Catches input routed through the tree built at the last `Prepare` after a method changed what the view copies,
    // so a second click before the next frame raises the first's stale arguments: two quick clicks that each should
    // take the next item both take the same one.
    let mut screen = screen();
    let tree =
        |click| column(vec![Node::new(Segment::Place(0), Button::new(Ev::Click(click)), sized(40.0, 20.0), vec![])]);
    laid(&mut screen, tree(1), &[]);
    let entry = hit(&screen, &child(0));
    let click = |screen: &mut Screen| {
        press(screen, entry, 5.0, 5.0);
        raised(release(screen, entry, 5.0, 5.0, over(entry, 5.0, 5.0)))
    };

    let first = click(&mut screen);
    screen.rebuilt(tree(2));
    let second = click(&mut screen);

    assert_eq!(first, vec![Raised::Event(Ev::Click(1))]);
    assert_eq!(second, vec![Raised::Event(Ev::Click(2))]);
}

#[test]
fn a_screen_whose_interaction_state_changed_draws_again_though_its_tree_is_the_same() {
    // Catches a hover that changes the button's state but leaves the screen skipping its identical tree, so the button
    // never lights up until something else changes.
    let mut screen = screen();
    let tree = || column(vec![Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(40.0, 20.0), vec![])]);
    laid(&mut screen, tree(), &[]);
    let entry = hit(&screen, &child(0));

    point(&mut screen, entry, PointerEvent::PointerEntered);
    let (hovered, orders) = laid(&mut screen, tree(), &[]);
    let (again, _) = laid(&mut screen, tree(), &[]);

    assert_eq!(hovered, Outcome::Laid);
    let tinted = orders.iter().any(|order| matches!(order, Order::Instances { .. }));
    assert!(tinted, "the hovered button draws its tint: {orders:?}");
    assert_eq!(again, Outcome::Unchanged);
}

#[test]
fn hover_and_press_survive_a_rebuild_of_a_different_tree() {
    // Catches a button's state made anew whenever the view rebuilds a changed tree, so a press held while a label
    // ticks over is forgotten, and its release clicks nothing.
    let mut screen = screen();
    let button = |click| Node::new(Segment::Place(0), Button::new(Ev::Click(click)), sized(40.0, 20.0), vec![]);
    laid(&mut screen, column(vec![button(1)]), &[]);
    let entry = hit(&screen, &child(0));
    point(&mut screen, entry, PointerEvent::PointerEntered);
    press(&mut screen, entry, 10.0, 10.0);

    let label = Node::new(Segment::Place(1), Text::new(text!("Gold: 12")), sized(40.0, 20.0), vec![]);
    laid(&mut screen, column(vec![button(2), label]), &[]);

    let kept = screen.table().state::<Button<Ev>>(&child(0));
    assert_eq!(kept, Some(Press { hovered: true, pressed: true }));
}

#[test]
fn tab_moves_focus_through_focusable_widgets_in_tree_order_and_shift_tab_back() {
    // Catches Tab that follows the order widgets were last drawn or hit rather than the tree's; one that stops at the
    // end rather than going round; a widget nested in another container passed over; and Shift-Tab that goes forward.
    let mut screen = screen();
    let nested = Node::new(Segment::Place(0), Toggle::new(false, Ev::Flipped), sized(20.0, 10.0), vec![]);
    let tree = column(vec![
        Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(40.0, 20.0), vec![]),
        Node::new(Segment::Place(1), Column, Style::default(), vec![nested]),
        Node::new(Segment::Place(2), Slider::new(0.0, 0.0, 1.0, 0.0, Ev::Slid), sized(40.0, 10.0), vec![]),
    ]);
    laid(&mut screen, tree, &["Tab"]);
    let tabs = keys(&screen, Role::Screen);
    let modifiers = keys(&screen, Role::Modifiers);
    let focus = |screen: &Screen| screen.table().focus().clone();

    let mut forward = Vec::new();
    for _ in 0..4 {
        key_down(&mut screen, tabs, "Tab", "Tab");
        forward.push(focus(&screen));
    }
    key_down(&mut screen, modifiers, "ShiftLeft", "Shift");
    key_down(&mut screen, tabs, "Tab", "Tab");
    let back = focus(&screen);

    let toggle = KeyPath::of(&[Segment::Place(0), Segment::Place(1), Segment::Place(0)]);
    let on = Focus::On;
    assert_eq!(forward, vec![on(child(0)), on(toggle), on(child(2)), on(child(0))]);
    assert_eq!(back, on(child(2)));
}

#[test]
fn a_focused_widget_whose_key_goes_clears_focus_and_stops_the_input_method() {
    // Catches focus left on a key no widget has, so the screen goes on declaring every key for a text input that is
    // gone and the game hears no key again; and the window's input method left on, taking the game's keys into
    // compositions.
    let mut screen = screen_with_fonts();
    laid(&mut screen, column(vec![text_input("gold")]), &[]);
    let entry = hit(&screen, &child(0));

    let focused = press(&mut screen, entry, 5.0, 5.0);
    let (_, orders) = laid(&mut screen, column(vec![]), &[]);

    assert_eq!(focused.imes, vec![AllowIme { window: window(), allowed: true }]);
    assert_eq!(screen.table().focus(), &Focus::Nowhere);
    let stopped = orders.contains(&Order::AllowIme(AllowIme { window: window(), allowed: false }));
    assert!(stopped, "the input method is stopped: {orders:?}");
}

#[test]
fn a_focused_text_input_declares_every_key_blocking_and_gives_them_up_on_blur() {
    // Catches a text input that takes focus but leaves the keys declared as before, so a letter typed into it moves
    // the game beneath; and one that keeps every key after Escape, so the game never hears a key again.
    let mut screen = screen_with_fonts();
    let tree = || column(vec![text_input("gold")]);
    laid(&mut screen, tree(), &[]);
    let entry = hit(&screen, &child(0));
    press(&mut screen, entry, 5.0, 5.0);
    let (_, focused) = laid(&mut screen, tree(), &[]);
    let declared = keys(&screen, Role::Screen);

    let blurred = key_down(&mut screen, declared, "Escape", "Escape");
    let (_, after) = laid(&mut screen, tree(), &[]);

    let every = Entry::Keys { frame: screen.target.frame, keys: KeySet::All, blocks: true };
    let first = last_list(&focused).and_then(|list| list.first().cloned());
    assert_eq!(first, Some(every));
    assert_eq!(blurred.imes, vec![AllowIme { window: window(), allowed: false }]);
    let keyless = last_list(&after).is_some_and(|list| !list.iter().any(|entry| matches!(entry, Entry::Keys { .. })));
    assert!(keyless, "no keys are declared without focus or hotkeys: {after:?}");
}

#[test]
fn a_screen_that_takes_every_key_declares_them_all_whatever_has_its_focus_and_gives_them_up_as_it_stops() {
    // Catches a screen that takes every key only while its text input has focus, so a press elsewhere on it lets the
    // window's keys reach the game until the screen focuses the input again; a change of whether it takes every key
    // that waits for its tree to change before its list says so; and every key kept after it stops.
    let mut screen = screen_with_fonts();
    let tree = || column(vec![text_input("gold")]);
    laid(&mut screen, tree(), &["KeyI"]);

    screen.take_keys(true);
    let (_, taking) = laid(&mut screen, tree(), &["KeyI"]);
    let declared = keys(&screen, Role::Screen);
    let letter = key_down(&mut screen, declared, "KeyQ", "q");
    screen.take_keys(false);
    let (_, after) = laid(&mut screen, tree(), &["KeyI"]);

    let every = Entry::Keys { frame: screen.target.frame, keys: KeySet::All, blocks: true };
    let first = |orders: &[Order]| last_list(orders).and_then(|list| list.first().cloned());
    assert_eq!(screen.table().focus(), &Focus::Nowhere);
    assert_eq!(first(&taking), Some(every));
    assert_eq!(left_over(&letter), vec!["KeyQ"], "a key none uses still reaches the screen");
    let hotkeys = Entry::Keys { frame: screen.target.frame, keys: KeySet::of(["KeyI"]), blocks: true };
    assert_eq!(first(&after), Some(hotkeys));
}

#[test]
fn a_key_no_widget_uses_reaches_the_screen_and_a_typed_letter_does_not() {
    // Catches a key the focused text input passed being dropped, so a screen's F2 does nothing while it is typed in; a
    // letter typed into it reaching the screen's hotkeys too; and a hotkey that never reaches the screen without focus.
    let mut screen = screen_with_fonts();
    let tree = || column(vec![text_input("gold")]);
    laid(&mut screen, tree(), &["KeyI"]);
    let declared = keys(&screen, Role::Screen);
    let hotkey = key_down(&mut screen, declared, "KeyI", "i");

    let entry = hit(&screen, &child(0));
    press(&mut screen, entry, 5.0, 5.0);
    laid(&mut screen, tree(), &["KeyI"]);
    let declared = keys(&screen, Role::Screen);
    let passed = key_down(&mut screen, declared, "F2", "F2");
    let letter = key_down(&mut screen, declared, "KeyI", "i");

    assert_eq!(left_over(&hotkey), vec!["KeyI"]);
    assert_eq!(left_over(&passed), vec!["F2"]);
    assert_eq!(left_over(&letter), Vec::<&str>::new());
}

#[test]
fn typed_text_goes_to_the_focused_input_and_replaces_its_selection() {
    // Catches typed text that goes nowhere, or to a widget without focus; and a select-all chord that is lost, so
    // typing after it appends rather than replaces.
    let mut screen = screen_with_fonts();
    let tree = || column(vec![text_input("gold")]);
    laid(&mut screen, tree(), &[]);
    let entry = hit(&screen, &child(0));
    press(&mut screen, entry, 99.0, 5.0);
    laid(&mut screen, tree(), &[]);
    let declared = keys(&screen, Role::Screen);

    let appended = raised(typed(&mut screen, declared, "en"));
    key_down(&mut screen, declared, "ControlLeft", "Control");
    key_down(&mut screen, declared, "KeyA", "a");
    let replaced = raised(typed(&mut screen, declared, "x"));
    let submitted = raised(key_down(&mut screen, declared, "Enter", "Enter"));

    assert_eq!(appended, vec![Raised::Text(Ev::Changed, String::from("golden"))]);
    assert_eq!(replaced, vec![Raised::Text(Ev::Changed, String::from("x"))]);
    assert_eq!(submitted, vec![Raised::Text(Ev::Submitted, String::from("gold"))]);
}

#[test]
fn a_key_the_screen_takes_first_reaches_it_past_a_focused_input_and_types_nothing() {
    // Catches a console's toggle typed into its own line, as a focused text input uses every key that types, so the
    // console never closes; the text of a key the screen took typed into the input the screen focused as it took it,
    // so the console opens with the toggle in its line; and an input the screen focuses of its own accord left without
    // focus, so the keys typed at the open console reach the game.
    let mut screen = screen_with_fonts();
    let tree = || column(vec![text_input("")]);
    let first = [First::Key("Backquote")];
    let down = |screen: &mut Screen, entry: u32, code: &str, key: &str| {
        let event = KeyEvent::KeyDown { code: Str::copy_str(code), key: Str::copy_str(key), repeat: false };
        screen.keyed(Keyed { window: window(), entry, event }, &first)
    };
    laid(&mut screen, tree(), &["Backquote"]);
    let declared = keys(&screen, Role::Screen);

    let opened = down(&mut screen, declared, "Backquote", "`");
    screen.focus(&child(0));
    let toggle_typed = raised(typed(&mut screen, declared, "`"));
    laid(&mut screen, tree(), &["Backquote"]);
    let every = keys(&screen, Role::Screen);
    let letter = down(&mut screen, every, "KeyM", "m");
    let letter_typed = raised(typed(&mut screen, every, "m"));
    let closed = down(&mut screen, every, "Backquote", "`");
    let closing_typed = raised(typed(&mut screen, every, "`"));

    assert_eq!(left_over(&opened), vec!["Backquote"]);
    assert_eq!(toggle_typed, vec![]);
    assert_eq!(screen.table().focus(), &Focus::On(child(0)));
    assert_eq!(left_over(&letter), Vec::<&str>::new());
    assert_eq!(letter_typed, vec![Raised::Text(Ev::Changed, String::from("m"))]);
    assert_eq!(left_over(&closed), vec!["Backquote"]);
    assert_eq!(closing_typed, vec![]);
}

#[test]
fn a_key_taken_first_with_alt_reaches_the_screen_only_chorded_and_types_alone() {
    // Catches a chord taken whatever is held, so the digit it names never types into a focused line; and one taken
    // without Alt, or whose text is typed into the line as it is taken.
    let mut screen = screen_with_fonts();
    let tree = || column(vec![text_input("")]);
    let first = [First::Alt("Digit1")];
    let keyed = |screen: &mut Screen, entry: u32, event: KeyEvent| {
        screen.keyed(Keyed { window: window(), entry, event }, &first)
    };
    let down =
        |code: &str, key: &str| KeyEvent::KeyDown { code: Str::copy_str(code), key: Str::copy_str(key), repeat: false };
    let text = |text: &str| KeyEvent::Text { text: Str::copy_str(text) };
    laid(&mut screen, tree(), &[]);
    screen.focus(&child(0));
    laid(&mut screen, tree(), &[]);
    let every = keys(&screen, Role::Screen);

    let alone = keyed(&mut screen, every, down("Digit1", "1"));
    let alone_typed = raised(keyed(&mut screen, every, text("1")));
    let _ = keyed(&mut screen, every, down("AltLeft", "Alt"));
    let chorded = keyed(&mut screen, every, down("Digit1", "1"));
    let chorded_typed = raised(keyed(&mut screen, every, text("1")));

    assert_eq!(left_over(&alone), Vec::<&str>::new());
    assert_eq!(alone_typed, vec![Raised::Text(Ev::Changed, String::from("1"))]);
    assert_eq!(left_over(&chorded), vec!["Digit1"]);
    assert_eq!(chorded_typed, vec![]);
}

#[test]
fn a_text_its_screen_sets_puts_the_input_s_caret_at_its_end() {
    // Catches a line recalled from a history, or completed, whose caret stays where it stood in the line before, so
    // what is typed next lands in its middle or at its start.
    let mut screen = screen_with_fonts();
    laid(&mut screen, column(vec![text_input("")]), &[]);
    screen.focus(&child(0));
    laid(&mut screen, column(vec![text_input("")]), &[]);
    let declared = keys(&screen, Role::Screen);

    screen.rebuilt(column(vec![text_input("memory")]));
    let appended = raised(typed(&mut screen, declared, "!"));

    assert_eq!(appended, vec![Raised::Text(Ev::Changed, String::from("memory!"))]);
}

#[test]
fn a_slider_dragged_outside_its_box_still_sets_its_value() {
    // Catches a slider that sets its value only while the pointer is over its box, so a drag that overshoots the end
    // stops short of it; and one that goes on following the pointer after the release.
    let mut screen = screen();
    let slider = Node::new(Segment::Place(0), Slider::new(0.0, 0.0, 10.0, 1.0, Ev::Slid), sized(100.0, 10.0), vec![]);
    laid(&mut screen, column(vec![slider]), &[]);
    let entry = hit(&screen, &child(0));

    let pressed = raised(press(&mut screen, entry, 50.0, 5.0));
    let overshot = raised(point(&mut screen, entry, PointerEvent::PointerMoved { x: 400.0, y: 80.0 }));
    release(&mut screen, entry, 400.0, 80.0, Over::Nothing);
    let after = raised(point(&mut screen, entry, PointerEvent::PointerMoved { x: 70.0, y: 5.0 }));

    assert_eq!(pressed, vec![Raised::Number(Ev::Slid, 5.0)]);
    assert_eq!(overshot, vec![Raised::Number(Ev::Slid, 10.0)]);
    assert_eq!(after, vec![]);
}

#[test]
fn a_slider_held_while_a_widget_before_it_starts_drawing_still_hears_its_moves_and_release() {
    // Catches what the capture sends read against the newest list, so a slider dragged while the button before it
    // starts drawing its hover tint, which renumbers every entry after it, hears its moves no more and never its
    // release, which reaches whatever now has its entry's number, and it is left dragging.
    let mut screen = screen();
    let tree = || {
        column(vec![
            Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(40.0, 20.0), vec![]),
            Node::new(Segment::Place(1), Slider::new(0.0, 0.0, 10.0, 1.0, Ev::Slid), sized(100.0, 10.0), vec![]),
        ])
    };
    laid(&mut screen, tree(), &[]);
    let button = hit(&screen, &child(0));
    let slider = hit(&screen, &child(1));

    press(&mut screen, slider, 50.0, 25.0);
    point(&mut screen, button, PointerEvent::PointerEntered);
    laid(&mut screen, tree(), &[]);
    let renumbered = hit(&screen, &child(1));
    let moved = raised(point(&mut screen, slider, PointerEvent::PointerMoved { x: 100.0, y: 25.0 }));
    release(&mut screen, slider, 100.0, 25.0, Over::Nothing);
    let sliding = screen.table().state::<Slider<Ev>>(&child(1));

    assert_ne!(renumbered, slider, "the button's tint renumbers the slider's hit");
    assert_eq!(moved, vec![Raised::Number(Ev::Slid, 10.0)]);
    assert_eq!(sliding, Some(Sliding { hovered: false, dragging: false }));
}

#[test]
fn a_hovered_button_whose_entry_renumbers_still_hears_pointer_left() {
    // Catches `PointerLeft` looked up only in the newest draw list after the button's own hover tint (or a sibling
    // redraw) renumbers its hit entry, which dropped `PointerLeft` and left buttons stuck highlighted after clicking off.
    let mut screen = screen();
    let tree = || {
        column(vec![
            Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(40.0, 20.0), vec![]),
            Node::new(Segment::Place(1), Button::new(Ev::Click(2)), sized(40.0, 20.0), vec![]),
        ])
    };
    laid(&mut screen, tree(), &[]);
    let first = hit(&screen, &child(0));
    let second = hit(&screen, &child(1));

    point(&mut screen, first, PointerEvent::PointerEntered);
    point(&mut screen, second, PointerEvent::PointerEntered);
    laid(&mut screen, tree(), &[]);
    let renumbered = hit(&screen, &child(1));
    assert_ne!(renumbered, second, "hover tints renumber the trailing button's hit");

    point(&mut screen, second, PointerEvent::PointerLeft);
    assert_eq!(screen.table().state::<Button<Ev>>(&child(1)), Some(Press { hovered: false, pressed: false }));
}

#[test]
fn a_press_through_a_hit_within_a_slid_scroll_reaches_its_widget_where_it_stands() {
    // Catches a press through an entry within the shift of what a scroll holds taken at the place the window tells, which
    // is from the shift's origin, so a slider within a scroll slid across sets the value at a place its slide away.
    let mut screen = screen();
    let tree = || {
        let held = vec![
            Node::new(Segment::Place(0), Column, sized(60.0, 10.0), vec![]),
            Node::new(Segment::Place(1), Slider::new(0.0, 0.0, 10.0, 1.0, Ev::Slid), sized(100.0, 10.0), vec![]),
        ];
        column(vec![Node::new(Segment::Place(0), Scroll::across(), sized(120.0, 20.0), held)])
    };
    laid(&mut screen, tree(), &[]);
    let scroll = hit(&screen, &child(0));
    point(&mut screen, scroll, PointerEvent::Wheel { x: 5.0, y: 5.0, delta_x: 20.0, delta_y: 0.0 });
    laid(&mut screen, tree(), &[]);
    let slider = hit(&screen, &child(0).child(Segment::Place(1)));

    let pressed = raised(press(&mut screen, slider, 110.0, 5.0));

    assert_eq!(pressed, vec![Raised::Number(Ev::Slid, 5.0)]);
}

/// A widget the pointer reaches that raises `Click(id)` for each move and release it hears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Heeds {
    id: u32,
}

impl Widget for Heeds {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &Stateless, _: &Style, _: &Laid, _: &mut Draws<'_, '_>) {}

    fn pointer(&self, _: &Stateless) -> Pointer {
        Pointer::Blocks(Cursor::Default)
    }

    fn pointed(&self, _: &mut Stateless, pointing: Pointing, input: &mut Input<'_, '_>) {
        let follows = matches!(pointing, Pointing::Moved { .. } | Pointing::Up { .. });
        if follows {
            input.raise(Raised::Event(Ev::Click(self.id)));
        }
    }
}

#[test]
fn a_held_widget_whose_key_leaves_hears_nothing_more_and_neither_does_what_took_its_number() {
    // Catches what the capture sends to a widget gone from the tree handed to the widget that now has its entry's
    // number, so a row removed under the pointer passes its drag and its release to the row after it; and a hold
    // never let go, so the entry's number goes on naming the gone widget after every button is up.
    let mut screen = screen();
    let heeding =
        |id: u32| Node::new(Segment::Item(ItemKey::new(u64::from(id))), Heeds { id }, sized(40.0, 20.0), vec![]);
    laid(&mut screen, column(vec![heeding(1), heeding(2)]), &[]);
    let first = hit(&screen, &item(1));

    press(&mut screen, first, 10.0, 10.0);
    laid(&mut screen, column(vec![heeding(2)]), &[]);
    let taken = hit(&screen, &item(2));
    let moved = raised(point(&mut screen, first, PointerEvent::PointerMoved { x: 10.0, y: 15.0 }));
    let released = raised(release(&mut screen, first, 10.0, 10.0, over(taken, 10.0, 10.0)));
    let after = raised(point(&mut screen, taken, PointerEvent::PointerMoved { x: 10.0, y: 10.0 }));

    assert_eq!(taken, first, "the second widget now has the first's entry number");
    assert_eq!(moved, vec![]);
    assert_eq!(released, vec![]);
    assert_eq!(after, vec![Raised::Event(Ev::Click(2))], "with every button up, the number is read in the newest list");
}

#[test]
fn a_filled_widget_blocks_the_pointer_unless_it_is_within_one_the_pointer_reaches() {
    // Catches a panel's background the pointer passes through, so a click on the inventory's empty space also walks
    // the character there; and a button's filled label that takes the press from the button it labels.
    let mut screen = screen();
    let filled = Style { background: Colour::opaque(0.2, 0.2, 0.2), ..sized(40.0, 20.0) };
    let label = Node::new(Segment::Place(0), Column, filled.clone(), vec![]);
    let button = Node::new(Segment::Place(1), Button::new(Ev::Click(1)), sized(40.0, 20.0), vec![label]);
    let panel = Node::new(Segment::Place(0), Column, filled, vec![]);
    let (_, orders) = laid(&mut screen, column(vec![panel, button]), &[]);

    let hits: Vec<Pointer> = last_list(&orders)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| match entry {
            Entry::Hit { pointer, .. } => Some(pointer),
            _ => None,
        })
        .collect();
    assert_eq!(hits, vec![Pointer::Blocks(Cursor::Default), Pointer::Blocks(Cursor::Hand)]);
}

/// A column of a button for each of `keys`, each keyed by its item, as `items` builds it.
fn keyed(keys: &[u64]) -> Tree {
    let rows = keys
        .iter()
        .map(|key| Node::new(Segment::Item(ItemKey::new(*key)), Button::new(Ev::Click(1)), sized(40.0, 10.0), vec![]))
        .collect();

    column(rows)
}

/// The path of the column's item keyed `key`.
fn item(key: u64) -> KeyPath {
    KeyPath::of(&[Segment::Place(0), Segment::Item(ItemKey::new(key))])
}

#[test]
fn an_item_s_state_and_focus_follow_its_key_as_the_list_reorders_and_go_when_it_leaves() {
    // Catches widget state kept by an item's place in its list, so when the list reorders the hover and the focus of
    // one item light up another; and an item's state or the focus kept after the item leaves the list, so an item
    // added later with its place comes up hovered and focused.
    let mut screen = screen();
    laid(&mut screen, keyed(&[1, 2, 3]), &[]);
    let entry = hit(&screen, &item(2));
    point(&mut screen, entry, PointerEvent::PointerEntered);
    press(&mut screen, entry, 5.0, 5.0);
    release(&mut screen, entry, 5.0, 5.0, over(entry, 5.0, 5.0));

    laid(&mut screen, keyed(&[3, 2, 1]), &[]);
    let followed = screen.table().state::<Button<Ev>>(&item(2));
    let other = screen.table().state::<Button<Ev>>(&item(3));
    let focus = screen.table().focus().clone();
    laid(&mut screen, keyed(&[3, 1]), &[]);

    assert_eq!(followed, Some(Press { hovered: true, pressed: false }));
    assert_eq!(other, Some(Press::default()));
    assert_eq!(focus, Focus::On(item(2)));
    assert_eq!(screen.table().state::<Button<Ev>>(&item(2)), None);
    assert_eq!(screen.table().focus(), &Focus::Nowhere);
}

/// Tabs titled "Items", "Skills", and "Quests", the one at `selected` open, over its panel, a column 30 pixels tall.
fn tabs(selected: u32) -> Tree {
    let panel = Node::new(Segment::Place(0), Column, sized(40.0, 30.0), vec![]);
    let tab = Node::new(Segment::Place(selected), Tab { title: text!("Skills") }, Style::default(), vec![panel]);
    let style = Style { font: Font::Mono, ..Style::default() };
    let strip = Node::new(
        Segment::Place(0),
        Tabs::new(["Items", "Skills", "Quests"].map(Str::from_static).to_vec(), selected, Ev::Opened),
        style,
        vec![tab],
    );

    column(vec![strip])
}

#[test]
fn tabs_raise_change_with_the_tab_chosen_and_never_open_one_themselves() {
    // Catches tabs that open the tab chosen themselves, so the screen's open tab and the one shown part ways; a click
    // on a header that raises the wrong tab, or none; arrows that step from the last tab they raised rather than from
    // the open one the screen gave them; and a panel laid out under the headers rather than below them.
    let mut screen = screen_with_fonts();
    laid(&mut screen, tabs(0), &[]);
    let entry = hit(&screen, &child(0));
    let placed = |screen: &Screen, path: &KeyPath| {
        let Some(laid) = screen.laid(path) else {
            panic!("{path:?} is laid out");
        };
        laid
    };
    let strip = placed(&screen, &child(0));
    let shown = placed(&screen, &KeyPath::of(&[Segment::Place(0), Segment::Place(0), Segment::Place(0)])).rect;
    let below = strip.content.min.y;

    // In the monospace font at 16 pixels, "Items" and its insets take 60 pixels, so 80 is over "Skills".
    point(&mut screen, entry, PointerEvent::PointerMoved { x: 80.0, y: 5.0 });
    press(&mut screen, entry, 80.0, 5.0);
    let clicked = raised(release(&mut screen, entry, 80.0, 5.0, over(entry, 80.0, 5.0)));
    laid(&mut screen, tabs(0), &[]);
    let declared = keys(&screen, Role::Screen);
    let first = raised(key_down(&mut screen, declared, "ArrowRight", "ArrowRight"));
    let again = raised(key_down(&mut screen, declared, "ArrowRight", "ArrowRight"));
    let back = raised(key_down(&mut screen, declared, "ArrowLeft", "ArrowLeft"));

    assert!(below > strip.rect.min.y, "the headers keep room above the panel: {strip:?}");
    assert_eq!(shown.min.y, below, "the panel stands below the headers");
    assert_eq!(clicked, vec![Raised::Index(Ev::Opened, 1)]);
    assert_eq!(first, vec![Raised::Index(Ev::Opened, 1)]);
    assert_eq!(again, vec![Raised::Index(Ev::Opened, 1)], "the open tab is still the screen's first");
    assert_eq!(back, vec![Raised::Index(Ev::Opened, 2)], "left from the first goes round to the last");
}

#[test]
fn presses_soon_after_and_near_the_last_on_one_widget_count_in_a_row() {
    // Catches presses counted by place alone, so two clicks a minute apart select a word; counted across widgets, so a
    // click on one field and then another selects in the second; and a count that never starts again.
    let mut screen = screen();
    let one = KeyPath::of(&[Segment::Place(0)]);
    let other = KeyPath::of(&[Segment::Place(1)]);
    let at = |millis: u64| Time::from_nanos(millis * 1_000_000);
    let here = Vec2::new(10.0, 10.0);

    let counted = [
        screen.count_press(&one, here, Pressed::Main, at(0)),
        screen.count_press(&one, here + Vec2::new(2.0, 0.0), Pressed::Main, at(300)),
        screen.count_press(&one, here, Pressed::Main, at(600)),
        screen.count_press(&one, here, Pressed::Main, at(1_200)),
        screen.count_press(&other, here, Pressed::Main, at(1_300)),
        screen.count_press(&other, here + Vec2::new(20.0, 0.0), Pressed::Main, at(1_400)),
        screen.count_press(&other, here + Vec2::new(20.0, 0.0), Pressed::Secondary, at(1_500)),
    ];

    assert_eq!(counted, [1, 2, 3, 1, 1, 1, 1]);
}

#[test]
fn a_selectable_text_takes_the_focus_on_a_press_and_tab_passes_it() {
    // Catches a selectable text that cannot hold the focus, so the copy chord never reaches it; and one Tab stops at,
    // so tabbing through a transcript visits every message before the field to type in.
    let mut screen = screen_with_fonts();
    let read = || {
        Node::new(
            Segment::Place(0),
            Selectable { runs: vec![Run::new(text!("read me"), Colour::WHITE)] },
            sized(100.0, 20.0),
            vec![],
        )
    };
    let typed = || Node::new(Segment::Place(1), TextInput::new("", Ev::Changed), sized(100.0, 20.0), vec![]);
    let tree = || column(vec![read(), typed()]);
    laid(&mut screen, tree(), &["Tab"]);
    let declared = keys(&screen, Role::Screen);
    key_down(&mut screen, declared, "Tab", "Tab");
    let tabbed = screen.table().focus().clone();
    let entry = hit(&screen, &child(0));
    press(&mut screen, entry, 5.0, 5.0);

    assert_eq!(tabbed, Focus::On(child(1)));
    assert_eq!(screen.table().focus(), &Focus::On(child(0)));
}

/// A text input of `text` at `place`, raising `Changed`, and `Blurred` as it loses focus, 100 by 20 logical pixels.
fn blurring(place: u32, text: &str) -> Node {
    Node::new(Segment::Place(place), TextInput::new(text, Ev::Changed).blur(Ev::Blurred), sized(100.0, 20.0), vec![])
}

#[test]
fn focus_on_a_widget_the_tree_does_not_hold_yet_is_given_when_the_view_builds_it() {
    // Catches focus asked for a text input its screen just revealed dropped because the last tree does not hold it, so
    // a console opens with its line unfocused; focus given only at a `Prepare`, so input that comes between a rebuild
    // and the `Prepare` misses the line; and the input method left stopped for the line given focus there.
    let mut rebuilt = screen_with_fonts();
    laid(&mut rebuilt, column(vec![]), &[]);
    let mut prepared = screen_with_fonts();
    laid(&mut prepared, column(vec![]), &[]);

    rebuilt.focus(&child(0));
    let waiting = rebuilt.table().focus().clone();
    rebuilt.rebuilt(column(vec![text_input("")]));
    prepared.focus(&child(0));
    let (_, orders) = laid(&mut prepared, column(vec![text_input("")]), &[]);

    assert_eq!(waiting, Focus::Nowhere, "the tree it last built holds no widget there to focus yet");
    assert_eq!(rebuilt.table().focus(), &Focus::On(child(0)));
    assert_eq!(prepared.table().focus(), &Focus::On(child(0)));
    let allowed = orders.contains(&Order::AllowIme(AllowIme { window: window(), allowed: true }));
    assert!(allowed, "the input method is allowed in the `Prepare` that gives the line focus: {orders:?}");
}

#[test]
fn focus_waited_for_is_dropped_when_the_next_tree_does_not_hold_its_widget() {
    // Catches focus waited for kept past the build it waited on, so a line the screen meant to focus once, and did not
    // build then, takes the focus from whatever has it whenever it appears later.
    let mut screen = screen_with_fonts();
    laid(&mut screen, column(vec![]), &[]);

    screen.focus(&child(0));
    laid(&mut screen, column(vec![]), &[]);
    laid(&mut screen, column(vec![text_input("")]), &[]);

    assert_eq!(screen.table().focus(), &Focus::Nowhere);
}

#[test]
fn clearing_the_focus_blurs_its_input_stops_the_input_method_and_drops_focus_waited_for() {
    // Catches a screen told to clear its focus that leaves its caret and its input method on, raises no `blur` for the
    // input that lost it, or still gives a focus it waited to give once the view builds the widget.
    let mut screen = screen_with_fonts();
    let tree = || column(vec![blurring(0, "gold")]);
    laid(&mut screen, tree(), &[]);
    let field = hit(&screen, &child(0));
    press(&mut screen, field, 5.0, 5.0);
    laid(&mut screen, tree(), &[]);

    let cleared = screen.clear_focus();
    let unfocused = screen.table().focus().clone();
    screen.focus(&child(1));
    let again = screen.clear_focus();
    screen.rebuilt(column(vec![blurring(0, "gold"), blurring(1, "silver")]));

    assert_eq!(unfocused, Focus::Nowhere);
    assert_eq!(cleared.imes, vec![AllowIme { window: window(), allowed: false }]);
    assert_eq!(raised(cleared), vec![Raised::Event(Ev::Blurred)]);
    assert_eq!(raised(again), vec![], "nothing had the focus to lose");
    assert_eq!(screen.table().focus(), &Focus::Nowhere, "the focus waited for was dropped");
}

#[test]
fn a_focused_input_raises_its_blur_as_a_press_elsewhere_tab_or_escape_takes_its_focus() {
    // Catches a `blur` never raised, so a screen that saves its field as it is left never saves it; one raised for
    // a press on the input that already has the focus; and one raised for only one of the ways focus leaves it.
    let mut screen = screen_with_fonts();
    let button = || Node::new(Segment::Place(1), Button::new(Ev::Click(1)), sized(40.0, 20.0), vec![]);
    let tree = || column(vec![blurring(0, "gold"), button()]);
    laid(&mut screen, tree(), &[]);
    // The focused input declares every key, so the list's entries are numbered anew after each layout.
    let focus_field = |screen: &mut Screen| {
        let field = hit(screen, &child(0));
        press(screen, field, 5.0, 5.0);
        laid(screen, tree(), &[]);
        keys(screen, Role::Screen)
    };

    focus_field(&mut screen);
    let field = hit(&screen, &child(0));
    let again = raised(press(&mut screen, field, 6.0, 5.0));
    let elsewhere = hit(&screen, &child(1));
    let pressed = raised(press(&mut screen, elsewhere, 5.0, 25.0));
    let declared = focus_field(&mut screen);
    let tabbed = raised(key_down(&mut screen, declared, "Tab", "Tab"));
    let declared = focus_field(&mut screen);
    let escaped = raised(key_down(&mut screen, declared, "Escape", "Escape"));

    assert_eq!(again, vec![]);
    assert_eq!(pressed, vec![Raised::Event(Ev::Blurred)]);
    assert_eq!(tabbed, vec![Raised::Event(Ev::Blurred)]);
    assert_eq!(escaped, vec![Raised::Event(Ev::Blurred)]);
}

#[test]
fn a_press_on_what_cannot_hold_focus_focuses_the_button_around_it_but_not_a_scroll() {
    // Catches a press on a button's own icon, a widget the pointer reaches that holds no focus, that clears focus
    // rather than focusing its button; and a press on such a widget among a scroll's rows that focuses the scroll,
    // which takes Tab and Escape from the game, rather than clearing the focus from the input that had it.
    let mut screen = screen_with_fonts();
    let icon = || Node::new(Segment::Place(0), Heeds { id: 0 }, sized(20.0, 20.0), vec![]);
    let button = Node::new(Segment::Place(1), Button::new(Ev::Click(1)), sized(40.0, 20.0), vec![icon()]);
    let scroll = Node::new(Segment::Place(2), Scroll::across(), sized(120.0, 20.0), vec![icon()]);
    let tree = column(vec![blurring(0, "gold"), button, scroll]);
    laid(&mut screen, tree, &[]);
    let field = hit(&screen, &child(0));
    let in_button = hit(&screen, &child(1).child(Segment::Place(0)));
    let in_scroll = hit(&screen, &child(2).child(Segment::Place(0)));

    press(&mut screen, field, 5.0, 5.0);
    let on_button = raised(press(&mut screen, in_button, 5.0, 25.0));
    let button_focus = screen.table().focus().clone();
    press(&mut screen, field, 5.0, 5.0);
    let on_scroll = raised(press(&mut screen, in_scroll, 5.0, 45.0));

    assert_eq!(button_focus, Focus::On(child(1)));
    assert_eq!(on_button, vec![Raised::Event(Ev::Blurred)]);
    assert_eq!(screen.table().focus(), &Focus::Nowhere);
    assert_eq!(on_scroll, vec![Raised::Event(Ev::Blurred)]);
}

/// The bytes of the quads `screen` draws for the widget at `path`: none for a bare button that is neither hovered,
/// pressed, nor showing its focus ring.
fn quad_bytes(screen: &Screen, path: &KeyPath) -> usize {
    screen
        .layers
        .iter()
        .filter(|layer| layer.key().path == *path)
        .map(|layer| match layer.content() {
            Content::Quads { records, .. } => records.len(),
            Content::Text { .. } => 0,
        })
        .sum()
}

#[test]
fn a_click_focuses_a_button_without_its_ring_and_the_next_key_shows_it() {
    // Catches a pointer click that leaves the keyboard's focus ring around the button it pressed until something else
    // takes the focus; a modifier alone, as Alt held for a screen's own mode, that brings the ring back; and a key
    // after the click that never shows where the focus stands, as a press kept the screen steered by the pointer.
    let mut screen = screen();
    let tree = || column(vec![Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(40.0, 20.0), vec![])]);
    laid(&mut screen, tree(), &["Tab"]);
    let entry = hit(&screen, &child(0));

    press(&mut screen, entry, 10.0, 10.0);
    release(&mut screen, entry, 10.0, 10.0, over(entry, 10.0, 10.0));
    laid(&mut screen, tree(), &["Tab"]);
    let clicked = quad_bytes(&screen, &child(0));
    let modifiers = keys(&screen, Role::Modifiers);
    key_down(&mut screen, modifiers, "AltLeft", "Alt");
    laid(&mut screen, tree(), &["Tab"]);
    let alt = quad_bytes(&screen, &child(0));
    let keyed = keys(&screen, Role::Screen);
    key_down(&mut screen, keyed, "ArrowDown", "ArrowDown");
    laid(&mut screen, tree(), &["Tab"]);
    let stepped = quad_bytes(&screen, &child(0));

    assert_eq!(screen.table().focus(), &Focus::On(child(0)), "the click focuses the button");
    assert_eq!(clicked, 0, "no ring after a click");
    assert_eq!(alt, 0, "no ring after a modifier alone");
    assert!(stepped > 0, "the ring shows once a key steers the screen");
}

/// Decodes fill and border colours of every quad layer `screen` drew for `path`.
fn drawn_quad_colours(screen: &Screen, path: &KeyPath) -> Vec<(Colour, Option<Colour>)> {
    use crate::draw::{Binding, FILL_BYTES, RECORD_BYTES};

    let read_colour = |bytes: &[u8]| Colour {
        red: f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        green: f32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
        blue: f32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
        alpha: f32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
    };
    let mut out = Vec::new();
    for layer in screen.layers.iter().filter(|layer| layer.key().path == *path) {
        let Content::Quads { binding, records, .. } = layer.content() else {
            continue;
        };
        match binding {
            Binding::Fill => {
                for record in records.chunks_exact(FILL_BYTES as usize) {
                    out.push((read_colour(&record[16..32]), None));
                }
            }
            Binding::White => {
                for record in records.chunks_exact(RECORD_BYTES as usize) {
                    out.push((read_colour(&record[32..48]), Some(read_colour(&record[48..64]))));
                }
            }
            Binding::Texture(_) | Binding::Picture(_) | Binding::Mark(_) => {}
        }
    }
    out
}

#[test]
fn disabled_controls_block_pointer_skip_tab_focus_and_raise_no_events() {
    // Catches disabled Button, Toggle, Slider, or TextInput still accepting clicks/drags/keys, showing interactive
    // cursors, or participating in Tab focus traversal.
    let btn = Button::new(Ev::Click(1)).with_disabled(true);
    let toggle = Toggle::new(false, Ev::Flipped).with_disabled(true);
    let slider = Slider::new(0.5, 0.0, 1.0, 0.25, Ev::Slid).with_disabled(true);
    let input = TextInput::new("locked", Ev::Changed).submit(Ev::Submitted).with_disabled(true);

    let active_press = Press { hovered: true, pressed: true };
    let active_slide = Sliding { hovered: true, dragging: true };
    assert_eq!(btn.pointer(&active_press), Pointer::Blocks(Cursor::Default));
    assert_eq!(toggle.pointer(&active_press), Pointer::Blocks(Cursor::Default));
    assert_eq!(slider.pointer(&active_slide), Pointer::Blocks(Cursor::Default));
    assert_eq!(input.pointer(&Editing::default()), Pointer::Blocks(Cursor::Default));
    assert!(!btn.focusable() && !toggle.focusable() && !slider.focusable() && !input.focusable());
    assert!(!btn.draws_hover() && !toggle.draws_hover() && !slider.draws_hover() && !input.draws_hover());
    assert!(!btn.pressed(&active_press) && !toggle.pressed(&active_press));

    let mut screen = screen_with_fonts();
    let tree = column(vec![
        Node::new(Segment::Place(0), Button::new(Ev::Click(0)), sized(40.0, 16.0), vec![]),
        Node::new(Segment::Place(1), btn, sized(40.0, 16.0), vec![]),
        Node::new(Segment::Place(2), toggle, sized(40.0, 16.0), vec![]),
        Node::new(Segment::Place(3), slider, sized(40.0, 16.0), vec![]),
        Node::new(Segment::Place(4), input, sized(40.0, 16.0), vec![]),
        Node::new(Segment::Place(5), Button::new(Ev::Click(5)), sized(40.0, 16.0), vec![]),
    ]);
    laid(&mut screen, tree, &["Tab"]);

    for place in 1..=4_u16 {
        let entry = hit(&screen, &child(u32::from(place)));
        let y = 16.0_f32.mul_add(f32::from(place), 8.0);
        assert!(raised(point(&mut screen, entry, PointerEvent::PointerEntered)).is_empty());
        assert!(raised(press(&mut screen, entry, 10.0, y)).is_empty());
        assert!(raised(point(&mut screen, entry, PointerEvent::PointerMoved { x: 30.0, y })).is_empty());
        assert!(raised(release(&mut screen, entry, 30.0, y, over(entry, 30.0, y))).is_empty());
        assert_eq!(screen.table().focus(), &Focus::Nowhere, "disabled child {place} must not take focus");
    }

    let declared = keys(&screen, Role::Screen);
    key_down(&mut screen, declared, "Tab", "Tab");
    assert_eq!(screen.table().focus(), &Focus::On(child(0)));
    key_down(&mut screen, declared, "Tab", "Tab");
    assert_eq!(screen.table().focus(), &Focus::On(child(5)), "Tab must skip all four disabled controls");

    let key = |code: &'static str| Key {
        code: Str::from_static(code),
        key: Str::from_static(code),
        repeat: false,
        held: Held::default(),
    };
    assert!(raised(screen.press_key(&child(1), &key("Enter"))).is_empty());
    assert!(raised(screen.press_key(&child(2), &key("Space"))).is_empty());
    assert!(raised(screen.press_key(&child(3), &key("ArrowRight"))).is_empty());
    assert!(raised(screen.press_key(&child(4), &key("Enter"))).is_empty());
}

#[test]
fn transitioning_hovered_pressed_focused_control_to_disabled_drops_focus_and_clears_state() {
    // Catches a focused or pressed control that becomes disabled on re-render keeping stale focus, pressed highlight,
    // or hover tint.
    let mut screen = screen_with_fonts();
    let tree = |disabled: bool| {
        column(vec![
            Node::new(Segment::Place(0), Button::new(Ev::Click(1)).with_disabled(disabled), sized(40.0, 20.0), vec![]),
            Node::new(
                Segment::Place(1),
                TextInput::new("abc", Ev::Changed).with_disabled(disabled),
                sized(80.0, 20.0),
                vec![],
            ),
        ])
    };
    laid(&mut screen, tree(false), &["Tab"]);
    let btn_hit = hit(&screen, &child(0));
    point(&mut screen, btn_hit, PointerEvent::PointerEntered);
    press(&mut screen, btn_hit, 10.0, 10.0);
    assert_eq!(screen.table().focus(), &Focus::On(child(0)));
    assert_eq!(screen.table().state::<Button<Ev>>(&child(0)), Some(Press { hovered: true, pressed: true }));

    // Rebuilding with disabled: true immediately drops active focus and suppresses hover/press/focus drawing.
    screen.rebuilt(tree(true));
    assert_eq!(screen.table().focus(), &Focus::Nowhere, "becoming disabled must drop focus cleanly");
    laid(&mut screen, tree(true), &["Tab"]);
    assert_eq!(quad_bytes(&screen, &child(0)), 0, "disabled button suppresses hover, press, and focus quads");

    // Releasing the pointer over the now-disabled button clears Press state without raising click.
    let btn_hit = hit(&screen, &child(0));
    let released = raised(release(&mut screen, btn_hit, 10.0, 10.0, over(btn_hit, 10.0, 10.0)));
    assert!(released.is_empty());
    assert_eq!(screen.table().state::<Button<Ev>>(&child(0)), Some(Press::default()));

    // Focusing an enabled TextInput and then disabling it drops focus cleanly as well.
    laid(&mut screen, tree(false), &["Tab"]);
    screen.focus(&child(1));
    assert_eq!(screen.table().focus(), &Focus::On(child(1)));
    screen.rebuilt(tree(true));
    assert_eq!(screen.table().focus(), &Focus::Nowhere);
}

#[test]
fn clear_button_inherits_ancestor_backdrop_for_hover_and_focus_ring_contrast() {
    // Catches transparent buttons on light vs dark containers drawing mismatched hover tint or focus ring colours,
    // or failing to redraw when the ancestor surface colour switches theme.
    let mut screen = screen();
    let light = Colour::opaque(0.95, 0.92, 0.88);
    let dark = Colour::opaque(0.05, 0.05, 0.06);
    let clear_btn = Style { background: Colour::CLEAR, ..sized(40.0, 20.0) };
    let tree = |bg: Colour| {
        Tree::new(Node::new(
            Segment::Place(0),
            Column,
            Style { background: bg, ..sized(100.0, 60.0) },
            vec![Node::new(Segment::Place(0), Button::new(Ev::Click(1)), clear_btn.clone(), vec![])],
        ))
    };

    laid(&mut screen, tree(light), &["Tab"]);
    let entry = hit(&screen, &child(0));
    point(&mut screen, entry, PointerEvent::PointerEntered);
    screen.focus(&child(0));
    laid(&mut screen, tree(light), &["Tab"]);
    let on_light = drawn_quad_colours(&screen, &child(0));
    assert_eq!(on_light.len(), 2, "expected hover fill and focus ring quads on light surface: {on_light:?}");
    assert!(on_light[0].0.red < 0.1 && on_light[0].0.alpha > 0.0, "light surface uses dark hover tint: {on_light:?}");
    let light_ring = on_light[1].1.expect("focus ring border colour");
    assert!(light_ring.red < 0.1 && light_ring.alpha > 0.3, "light surface uses dark focus ring: {on_light:?}");

    // Switching ancestor container from light to dark invalidates cached listings and flips to light tint & ring.
    laid(&mut screen, tree(dark), &["Tab"]);
    let on_dark = drawn_quad_colours(&screen, &child(0));
    assert_eq!(on_dark.len(), 2, "expected hover fill and focus ring quads on dark surface: {on_dark:?}");
    assert!(on_dark[0].0.red > 0.9 && on_dark[0].0.alpha > 0.0, "dark surface uses light hover tint: {on_dark:?}");
    let dark_ring = on_dark[1].1.expect("focus ring border colour");
    assert!(dark_ring.red > 0.9 && dark_ring.alpha > 0.5, "dark surface uses light focus ring: {on_dark:?}");
}

#[test]
fn slider_raises_change_while_dragging_and_commit_once_on_release_and_keyboard_step() {
    use aethereal_window::Button as MouseButton;
    // Catches Slider::commit firing on every intermediate move (polluting undo history), failing to fire on release,
    // or failing to commit on keyboard step changes.
    let mut screen = screen();
    let slider = |value: f32| {
        Tree::new(Node::new(
            Segment::Place(0),
            Column,
            Style::default(),
            vec![Node::new(
                Segment::Place(0),
                Slider::new(value, 0.0, 10.0, 1.0, Ev::Slid).commit(Ev::Click(99)),
                sized(100.0, 10.0),
                vec![],
            )],
        ))
    };
    let slider_path = child(0);

    laid(&mut screen, slider(0.0), &[]);
    let entry = hit(&screen, &slider_path);

    let down = point(&mut screen, entry, PointerEvent::PointerDown { x: 20.0, y: 5.0, button: MouseButton::Main });
    assert_eq!(raised(down), vec![Raised::Number(Ev::Slid, 2.0)]);

    laid(&mut screen, slider(2.0), &[]);
    let mid = point(&mut screen, entry, PointerEvent::PointerMoved { x: 60.0, y: 5.0 });
    assert_eq!(raised(mid), vec![Raised::Number(Ev::Slid, 6.0)], "intermediate drag move raises change only");

    laid(&mut screen, slider(6.0), &[]);
    let up = point(
        &mut screen,
        entry,
        PointerEvent::PointerUp { x: 60.0, y: 5.0, button: MouseButton::Main, over: over(entry, 60.0, 5.0) },
    );
    assert_eq!(raised(up), vec![Raised::Number(Ev::Click(99), 6.0)], "pointer release commits once with final value");

    // A stray pointer-up without an active drag must not fire commit.
    let stray = point(
        &mut screen,
        entry,
        PointerEvent::PointerUp { x: 60.0, y: 5.0, button: MouseButton::Main, over: over(entry, 60.0, 5.0) },
    );
    assert!(raised(stray).is_empty());

    // Keyboard step raises both change and commit.
    laid(&mut screen, slider(6.0), &[]);
    let declared = keys(&screen, Role::Screen);
    let stepped = key_down(&mut screen, declared, "ArrowRight", "ArrowRight");
    assert_eq!(raised(stepped), vec![Raised::Number(Ev::Slid, 7.0), Raised::Number(Ev::Click(99), 7.0)]);
}

#[test]
fn per_side_borders_inset_layout_and_draw_edge_strips_without_uniform_quad_border() {
    use crate::Border;
    use aethereal_math::Rect2;
    // Catches per-side borders failing to contribute to Taffy border layout or drawing on the wrong edges.
    let mut screen = screen();
    let bottom_colour = Colour::opaque(0.8, 0.2, 0.2);
    let right_colour = Colour::opaque(0.2, 0.8, 0.2);
    let style = Style {
        width: Length::Pixels(100.0),
        height: Length::Pixels(40.0),
        border_bottom: Some(Border::new(2.0, bottom_colour)),
        border_right: Some(Border::new(4.0, right_colour)),
        ..Style::default()
    };
    let tree = Tree::new(Node::new(
        Segment::Place(0),
        Column,
        Style::default(),
        vec![Node::new(Segment::Place(0), Column, style, vec![])],
    ));
    let target = child(0);

    laid(&mut screen, tree, &[]);
    let box_laid = screen.laid(&target).expect("bordered child laid out");
    assert_eq!(box_laid.rect, Rect2::from_origin_size(Vec2::ZERO, Vec2::new(100.0, 40.0)));
    assert_eq!(box_laid.content, Rect2::from_origin_size(Vec2::ZERO, Vec2::new(96.0, 38.0)));

    let quads = drawn_quad_colours(&screen, &target);
    assert_eq!(quads.len(), 2, "expected one strip for bottom and one for right border: {quads:?}");
    assert_eq!(quads[0].0, bottom_colour);
    assert_eq!(quads[1].0, right_colour);
}

#[test]
fn overflow_clip_clips_child_draws_and_hits_to_container_bounds() {
    use crate::Overflow;
    use crate::widgets::Row;
    use aethereal_math::Rect2;
    // Catches plain containers with Overflow::Clip leaking child visual clips or pointer hit regions past their bounds.
    let mut screen = screen();
    let clip_style = Style {
        width: Length::Pixels(50.0),
        height: Length::Pixels(30.0),
        overflow: Overflow::Clip,
        ..Style::default()
    };
    let wide_child = Style {
        width: Length::Pixels(120.0),
        height: Length::Pixels(30.0),
        shrink: 0.0,
        background: Colour::opaque(0.4, 0.5, 0.6),
        ..Style::default()
    };
    let tree = Tree::new(Node::new(
        Segment::Place(0),
        Column,
        Style::default(),
        vec![Node::new(
            Segment::Place(0),
            Row,
            clip_style,
            vec![Node::new(Segment::Place(0), Button::new(Ev::Click(7)), wide_child, vec![])],
        )],
    ));
    let clipped_child = child(0).child(Segment::Place(0));

    let (_, orders) = laid(&mut screen, tree, &[]);
    let child_laid = screen.laid(&clipped_child).expect("child laid out");
    assert_eq!(child_laid.rect.width(), 120.0, "child keeps its laid-out width");
    assert_eq!(child_laid.clip, Rect2::from_origin_size(Vec2::ZERO, Vec2::new(50.0, 30.0)));

    let hit_entry = hit(&screen, &clipped_child);
    let entries = orders
        .iter()
        .rev()
        .find_map(|order| match order {
            Order::List(entries) => Some(entries),
            _ => None,
        })
        .expect("draw list emitted");
    let listed_hit = entries.get(hit_entry as usize).expect("child hit entry in draw list");
    let Entry::Hit { rect, .. } = listed_hit else {
        panic!("expected hit entry, got {listed_hit:?}");
    };
    assert_eq!(*rect, Rect2::from_origin_size(Vec2::ZERO, Vec2::new(50.0, 30.0)));
}

#[test]
fn hover_border_and_hover_colour_update_button_and_passive_child_on_hover_and_press() {
    use crate::Border;
    use crate::widgets::{Bar, Fill};
    use aethereal_window::Button as MouseButton;
    // Catches hover_border/press_border or passive child hover_colour/press_colour failing to repaint on Button hover.
    let mut screen = screen();
    let rest_border = Colour::opaque(0.2, 0.2, 0.2);
    let hover_border = Colour::opaque(0.9, 0.7, 0.2);
    let press_border = Colour::opaque(0.9, 0.2, 0.2);
    let rest_ink = Colour::opaque(0.5, 0.5, 0.5);
    let hover_ink = Colour::opaque(1.0, 1.0, 1.0);
    let press_ink = Colour::opaque(0.3, 0.8, 1.0);
    let btn_style = Style {
        width: Length::Pixels(80.0),
        height: Length::Pixels(28.0),
        background: Colour::opaque(0.1, 0.1, 0.12),
        border: Border::new(1.0, rest_border),
        hover_border: Some(Border::new(1.0, hover_border)),
        press_border: Some(Border::new(1.0, press_border)),
        ..Style::default()
    };
    let bar_style = Style {
        width: Length::Pixels(40.0),
        height: Length::Pixels(10.0),
        colour: rest_ink,
        hover_colour: Some(hover_ink),
        press_colour: Some(press_ink),
        ..Style::default()
    };
    let build = || {
        Tree::new(Node::new(
            Segment::Place(0),
            Column,
            sized(100.0, 60.0),
            vec![Node::new(
                Segment::Place(0),
                Button::new(Ev::Click(1)),
                btn_style.clone(),
                vec![Node::new(Segment::Place(0), Bar { fraction: 1.0, fill: Fill::Right }, bar_style.clone(), vec![])],
            )],
        ))
    };
    let btn_path = child(0);
    let bar_path = btn_path.child(Segment::Place(0));

    laid(&mut screen, build(), &[]);
    assert_eq!(drawn_quad_colours(&screen, &btn_path)[0].1, Some(rest_border));
    assert_eq!(drawn_quad_colours(&screen, &bar_path)[0].0, rest_ink);

    let entry = hit(&screen, &btn_path);
    point(&mut screen, entry, PointerEvent::PointerEntered);
    laid(&mut screen, build(), &[]);
    assert_eq!(drawn_quad_colours(&screen, &btn_path)[0].1, Some(hover_border));
    assert_eq!(drawn_quad_colours(&screen, &bar_path)[0].0, hover_ink);

    point(&mut screen, entry, PointerEvent::PointerDown { x: 10.0, y: 10.0, button: MouseButton::Main });
    laid(&mut screen, build(), &[]);
    assert_eq!(drawn_quad_colours(&screen, &btn_path)[0].1, Some(press_border));
    assert_eq!(drawn_quad_colours(&screen, &bar_path)[0].0, press_ink);
}

#[test]
fn hovered_entries_prune_when_hovered_widgets_unmount_without_pointer_left() {
    // Catches `Screen::unkept.hovered` retaining stale `(entry, Listed::Hit, Vec2)` records forever when hovered
    // widgets unmount without delivering a matching `PointerLeft`.
    use crate::tree::ItemKey;

    let mut screen = screen();
    let build = |count: u32, offset: u32| {
        let buttons = (0..count)
            .map(|idx| {
                let key = ItemKey::new(u64::from(offset + idx));
                Node::new(Segment::Item(key), Button::new(Ev::Click(offset + idx)), sized(80.0, 24.0), Vec::new())
            })
            .collect();
        Tree::new(Node::new(Segment::Place(0), Column, sized(200.0, 480.0), buttons))
    };

    for round in 0..15_u32 {
        let count = 15 - round;
        laid(&mut screen, build(count, round), &[]);
        let target = KeyPath::of(&[Segment::Place(0), Segment::Item(ItemKey::new(u64::from(round)))]);
        let entry = hit(&screen, &target);
        point(&mut screen, entry, PointerEvent::PointerEntered);
    }

    // Now replace with a single unrelated key so every previously hovered button unmounts without `PointerLeft`.
    laid(&mut screen, build(1, 999), &[]);
    assert!(screen.reached.is_empty(), "unmounted hits must leave reached");
    assert!(
        screen.unkept.hovered.is_empty(),
        "stale hovered entries must prune alongside reached: {:?}",
        screen.unkept.hovered,
    );
}
