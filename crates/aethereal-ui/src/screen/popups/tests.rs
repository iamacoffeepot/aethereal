//! A screen's popups and tooltips: where their content is placed and listed, what opens and shuts them, what a modal
//! one holds, and a tooltip's wait, read from the lists each `Prepare` sends, where its layout put each widget, the
//! sleeps it runs, and the states its table keeps.

use super::super::input::tests::{
    Ev, child, column, hit, key_down, keys, laid, over, point, press, raised, release, sized,
};
use super::super::keys::Role;
use super::super::orders::Order;
use super::super::tests::screen;
use super::super::{Listed, Screen};
use super::{Tipping, place};
use crate::input::Raised;
use crate::style::{Length, MotionPolicy, Style};
use crate::table::Focus;
use crate::tree::{KeyPath, Node, Segment, Tree};
use crate::widget::{Arrange, Draws, Inside, Laid, Layer, Opens, Side, Tip, Widget};
use crate::widgets::{Button, Column, Opened, Popup, Scroll, Stack, Tooltip};
use aethereal_actor::{Answered, Slept};
use aethereal_data::Plain;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::{Entry, Pointer};
use aethereal_render::text::Colour;
use aethereal_window::{Button as MouseButton, Cursor, PointerEvent};

/// A box `width` by `height` logical pixels, filled, so it draws.
fn filled(width: f32, height: f32) -> Style {
    let background = Colour::opaque(0.2, 0.4, 0.6);

    Style { width: Length::Pixels(width), height: Length::Pixels(height), background, ..Style::default() }
}

/// A filled box at `place` among its siblings, `width` by `height`.
fn block(place: u32, width: f32, height: f32) -> Node {
    Node::new(Segment::Place(place), Stack, filled(width, height), vec![])
}

/// A button at `place` among its siblings, 40 by 20, raising `Click(click)`.
fn button(place: u32, click: u32) -> Node {
    Node::new(Segment::Place(place), Button::new(Ev::Click(click)), sized(40.0, 20.0), vec![])
}

/// `popup` at `place` among its siblings, over `anchor` and `content`.
fn popup(place: u32, popup: Popup, anchor: Node, content: Vec<Node>) -> Node {
    let mut children = vec![anchor];
    children.extend(content);

    Node::new(Segment::Place(place), popup, Style::default(), children)
}

/// The path of `place`, then each of `deeper`, below the root.
fn path(places: &[u32]) -> KeyPath {
    let mut segments = vec![Segment::Place(0)];
    segments.extend(places.iter().map(|place| Segment::Place(*place)));

    KeyPath::of(&segments)
}

/// Where the screen's last layout put the widget at `path`.
fn placed(screen: &Screen, path: &KeyPath) -> Laid {
    let Some(laid) = screen.laid(path) else {
        panic!("{path:?} is laid out");
    };

    laid
}

/// Whether the popup at `path` is open, as the screen's table keeps it.
fn opened(screen: &Screen, path: &KeyPath) -> Opened {
    screen.table().state::<Popup>(path).map_or(Opened::Shut, |popped| popped.open)
}

/// Clicks the hit over the widget at `path`: a press and a release of the main button over it, and what it raised.
fn click(screen: &mut Screen, path: &KeyPath) -> Vec<Raised<Ev>> {
    let entry = hit(screen, path);
    press(screen, entry, 2.0, 2.0);

    raised(release(screen, entry, 2.0, 2.0, over(entry, 2.0, 2.0)))
}

/// The places in the screen's list of the draws of the widget at `path`.
fn draws(screen: &Screen, path: &KeyPath) -> Vec<usize> {
    let drawn = |listed: &Listed| matches!(listed, Listed::Draw(key) if key.path == *path);

    screen.listing.iter().enumerate().filter(|(_, listed)| drawn(listed)).map(|(at, _)| at).collect()
}

/// The sleeps among `orders`: each tooltip's wait, its delay and what it ends for.
fn sleeps(orders: &[Order]) -> Vec<Tipping> {
    orders
        .iter()
        .filter_map(|order| match order {
            Order::Sleep { context, .. } => Some(context.clone()),
            _ => None,
        })
        .collect()
}

/// The state of the tooltip at `path`, as the screen's table keeps it.
fn tip(screen: &Screen, path: &KeyPath) -> Tip {
    screen.table().state::<Tooltip>(path).unwrap_or_default()
}

/// Ends the sleep `tipping` names, as the job's answer does.
fn wake(screen: &mut Screen, tipping: Tipping) {
    screen.slept(Answered::Yes(Slept), tipping);
}

#[test]
fn a_popup_in_a_scroll_draws_after_the_rest_is_not_cut_by_the_scroll_and_follows_its_anchor() {
    // Catches content drawn in tree order, so a sibling after the popup covers it; content cut to the scroll its anchor
    // stands in, so a menu opened near a list's foot shows only its top; and content placed where the anchor was laid
    // out rather than where the scroll slid it, so it stays put while its anchor scrolls away.
    let mut screen = screen();
    let tree = || {
        let open = popup(1, Popup::new(), block(0, 40.0, 10.0), vec![block(1, 60.0, 30.0)]);
        let style = Style { width: Length::Pixels(200.0), height: Length::Pixels(50.0), ..Style::default() };
        let scroll = Node::new(
            Segment::Place(0),
            Scroll::down(),
            style,
            vec![block(0, 200.0, 40.0), open, block(2, 200.0, 100.0)],
        );

        column(vec![scroll, block(1, 200.0, 20.0)])
    };
    let (popup_at, content, after) = (path(&[0, 1]), path(&[0, 1, 1]), path(&[1]));
    laid(&mut screen, tree(), &[]);
    click(&mut screen, &popup_at);
    laid(&mut screen, tree(), &[]);

    let shown = placed(&screen, &content);
    let wheel = PointerEvent::Wheel { x: 10.0, y: 10.0, delta_x: 0.0, delta_y: 20.0 };
    let scroll = hit(&screen, &path(&[0]));
    point(&mut screen, scroll, wheel);
    laid(&mut screen, tree(), &[]);
    let scrolled = placed(&screen, &content);

    let whole = Rect2 { min: Vec2::ZERO, max: Vec2::new(200.0, 100.0) };
    assert_eq!(shown.rect, Rect2 { min: Vec2::new(0.0, 50.0), max: Vec2::new(60.0, 80.0) });
    assert_eq!(shown.clip, whole, "the content is cut by nothing around it");
    let first_content = draws(&screen, &content).into_iter().min();
    let last_after = draws(&screen, &after).into_iter().max();
    assert!(first_content > last_after, "the content draws after the sibling after it: {:?}", screen.listing);
    assert_eq!(scrolled.rect.min, Vec2::new(0.0, 30.0), "the content moved with its anchor as the scroll slid");
}

#[test]
fn content_that_does_not_fit_flips_to_the_roomier_side_and_shifts_inside_the_screen() {
    // Catches content placed on its side however little room there is, so a menu opened at the foot of the screen runs
    // off it; content that flips when it fits, or flips into less room; content shifted past the screen's far edge;
    // and content longer than the screen pushed past its start rather than starting there.
    let bounds = Rect2 { min: Vec2::ZERO, max: Vec2::new(200.0, 100.0) };
    let rect =
        |x: f32, y: f32, width: f32, height: f32| Rect2::from_origin_size(Vec2::new(x, y), Vec2::new(width, height));

    let fits = place(rect(10.0, 10.0, 40.0, 10.0), Vec2::new(60.0, 30.0), Side::Below, bounds);
    let flipped = place(rect(150.0, 80.0, 40.0, 10.0), Vec2::new(60.0, 30.0), Side::Below, bounds);
    let left = place(rect(170.0, 10.0, 20.0, 10.0), Vec2::new(40.0, 20.0), Side::Right, bounds);
    let squeezed = place(rect(0.0, 40.0, 20.0, 20.0), Vec2::new(30.0, 90.0), Side::Below, bounds);
    let towering = place(rect(0.0, 40.0, 20.0, 20.0), Vec2::new(30.0, 150.0), Side::Above, bounds);

    assert_eq!(fits, Vec2::new(10.0, 20.0));
    assert_eq!(flipped, Vec2::new(140.0, 50.0), "flipped above, and shifted left to stay inside");
    assert_eq!(left, Vec2::new(130.0, 10.0), "flipped to the left of its anchor");
    assert_eq!(squeezed, Vec2::new(0.0, 10.0), "neither side has room: kept below, shifted up inside");
    assert_eq!(towering, Vec2::new(0.0, 0.0), "longer than the screen: from its top");
}

#[test]
fn a_click_on_the_anchor_toggles_a_popup_drawn_and_reached_over_its_anchor() {
    // Catches a popup whose hit lies beneath its anchor's, so an anchor that is itself reached, a button, takes every
    // click and the popup never opens; and a popup that opens and never shuts from its anchor.
    let mut screen = screen();
    let tree = || column(vec![popup(0, Popup::new(), button(0, 1), vec![block(1, 60.0, 30.0)])]);
    let (popup_at, anchor) = (child(0), path(&[0, 0]));
    laid(&mut screen, tree(), &[]);

    let over_anchor = hit(&screen, &popup_at) > hit(&screen, &anchor);
    let opening = click(&mut screen, &popup_at);
    let first = opened(&screen, &popup_at);
    click(&mut screen, &popup_at);
    let second = opened(&screen, &popup_at);

    assert!(over_anchor, "the popup's hit is over its anchor's: {:?}", screen.listing);
    assert_eq!(opening, vec![], "the anchor's own click is not raised");
    assert_eq!(first, Opened::Open);
    assert_eq!(second, Opened::Shut);
}

#[test]
fn a_press_outside_escape_and_the_anchor_going_each_shut_a_popup() {
    // Catches a popup left open by a press elsewhere on its screen, by Escape, or after what it was opened from has
    // gone, which leaves content standing against nothing; and a popup that shuts on a press within its own content.
    let mut screen = screen();
    let tree = |anchored: bool| {
        let content = vec![button(1, 2)];
        let held = if anchored {
            popup(0, Popup::new(), block(0, 40.0, 10.0), content)
        } else {
            Node::new(Segment::Place(0), Popup::new(), Style::default(), content)
        };

        column(vec![held, button(1, 1)])
    };
    let (popup_at, inside, outside) = (child(0), path(&[0, 1]), child(1));
    laid(&mut screen, tree(true), &[]);

    click(&mut screen, &popup_at);
    laid(&mut screen, tree(true), &[]);
    let within = hit(&screen, &inside);
    press(&mut screen, within, 2.0, 2.0);
    let pressed_within = opened(&screen, &popup_at);
    let elsewhere = hit(&screen, &outside);
    press(&mut screen, elsewhere, 2.0, 2.0);
    let pressed_outside = opened(&screen, &popup_at);

    laid(&mut screen, tree(true), &[]);
    click(&mut screen, &popup_at);
    laid(&mut screen, tree(true), &[]);
    let declared = keys(&screen, Role::Screen);
    key_down(&mut screen, declared, "Escape", "Escape");
    let escaped = opened(&screen, &popup_at);

    laid(&mut screen, tree(true), &[]);
    click(&mut screen, &popup_at);
    laid(&mut screen, tree(false), &[]);
    let unanchored = opened(&screen, &popup_at);
    laid(&mut screen, tree(true), &[]);
    let anchored_again = opened(&screen, &popup_at);

    assert_eq!(pressed_within, Opened::Open);
    assert_eq!(pressed_outside, Opened::Shut);
    assert_eq!(escaped, Opened::Shut);
    assert_eq!(unanchored, Opened::Shut);
    assert_eq!(anchored_again, Opened::Shut, "it does not open again with its anchor");
}

#[test]
fn a_popup_that_closes_on_a_choice_shuts_once_the_choice_is_raised_and_one_that_stays_does_not() {
    // Catches a menu that stays open once a choice in it is made, which is what a dropdown needs from it; one that
    // shuts before the choice's own click is raised, losing it; one shut by a click on its empty space, which chooses
    // nothing; and a popup of settings shut by the first click in it.
    let mut screen = screen();
    let tree = |kind: Popup| {
        let content = Node::new(Segment::Place(1), Column, Style::default(), vec![button(0, 5), block(1, 40.0, 10.0)]);
        column(vec![popup(0, kind, block(0, 40.0, 10.0), vec![content])])
    };
    let (popup_at, choice, blank) = (child(0), path(&[0, 1, 0]), path(&[0, 1, 1]));

    laid(&mut screen, tree(Popup::new().closing()), &[]);
    click(&mut screen, &popup_at);
    laid(&mut screen, tree(Popup::new().closing()), &[]);
    click(&mut screen, &blank);
    let unchosen = opened(&screen, &popup_at);
    let chosen = click(&mut screen, &choice);
    let closing = opened(&screen, &popup_at);

    laid(&mut screen, tree(Popup::new()), &[]);
    click(&mut screen, &popup_at);
    laid(&mut screen, tree(Popup::new()), &[]);
    click(&mut screen, &choice);
    let staying = opened(&screen, &popup_at);

    assert_eq!(unchosen, Opened::Open);
    assert_eq!(chosen, vec![Raised::Event(Ev::Click(5))]);
    assert_eq!(closing, Opened::Shut);
    assert_eq!(staying, Opened::Open);
}

#[test]
fn a_modal_popup_s_backdrop_blocks_the_screen_beneath_and_tab_stays_within_it() {
    // Catches a modal popup whose rest of the screen still hears clicks; a backdrop listed over its own content, so
    // nothing in it can be pressed; Tab walking out of a modal onto what it blocks; and a backdrop press that leaves it
    // open, with no way out by the pointer.
    let mut screen = screen();
    let content = || Node::new(Segment::Place(1), Column, Style::default(), vec![button(0, 2), button(1, 3)]);
    let tree = || column(vec![button(0, 1), popup(1, Popup::new().modal(), block(0, 40.0, 10.0), vec![content()])]);
    let (popup_at, first, second) = (child(1), path(&[1, 1, 0]), path(&[1, 1, 1]));
    laid(&mut screen, tree(), &[]);
    click(&mut screen, &popup_at);
    laid(&mut screen, tree(), &[]);

    let backdrop = screen.listing.iter().position(|listed| *listed == Listed::Backdrop(popup_at.clone()));
    let Some(backdrop) = backdrop else {
        panic!("a modal popup lists its backdrop: {:?}", screen.listing);
    };
    let beneath = hit(&screen, &child(0));
    let within = hit(&screen, &first);
    let Some(Entry::Hit { rect, pointer, .. }) = screen.listed.get(backdrop).cloned() else {
        panic!("the backdrop is a hit");
    };
    let tab = |screen: &mut Screen| {
        let declared = keys(screen, Role::Screen);
        key_down(screen, declared, "Tab", "Tab");
        screen.table().focus().clone()
    };
    let tabbed = [tab(&mut screen), tab(&mut screen), tab(&mut screen)];
    let entry = u32::try_from(backdrop).unwrap_or(u32::MAX);
    press(&mut screen, entry, 150.0, 90.0);
    let pressed_behind = opened(&screen, &popup_at);

    assert!(beneath < entry, "the backdrop is over the rest of the screen");
    assert!(within > entry, "the content is over the backdrop");
    assert_eq!(rect, Rect2 { min: Vec2::ZERO, max: Vec2::new(200.0, 100.0) });
    assert_eq!(pointer, Pointer::Blocks(Cursor::Default));
    assert_eq!(tabbed, [Focus::On(first.clone()), Focus::On(second), Focus::On(first)]);
    assert_eq!(pressed_behind, Opened::Shut);
}

#[test]
fn open_state_survives_a_rebuild_by_key_and_a_popup_at_another_key_starts_shut() {
    // Catches open state kept by the popup's place among what is shown, or reset by a rebuild that changed what the
    // popup holds, so a menu shuts whenever the screen's data changes; and state carried over to another key.
    let mut screen = screen();
    let tree = |place: u32, wide: f32| {
        let held = popup(place, Popup::new(), block(0, 40.0, 10.0), vec![block(1, wide, 30.0)]);
        let mut children = Vec::new();
        if place > 0 {
            children.push(block(0, 40.0, 10.0));
        }
        children.push(held);

        column(children)
    };
    laid(&mut screen, tree(0, 60.0), &[]);
    click(&mut screen, &child(0));

    laid(&mut screen, tree(0, 80.0), &[]);
    let rebuilt = opened(&screen, &child(0));
    let content = placed(&screen, &path(&[0, 1])).rect.width();
    laid(&mut screen, tree(1, 80.0), &[]);
    let elsewhere = opened(&screen, &child(1));

    assert_eq!(rebuilt, Opened::Open);
    assert!((content - 80.0).abs() < f32::EPSILON, "the rebuilt content is laid out open: {content}");
    assert_eq!(elsewhere, Opened::Shut);
}

/// Whether a disclosure's content shows: open from the first, until its screen shuts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "aether.ui.test.disclosed")]
enum Disclosed {
    #[default]
    Open,
    Shut,
}

/// A program's own primitive that claims a layer of its screen as a `Popup` does, through `Widget`'s methods alone: its
/// first child its anchor, and its content open below it until its screen shuts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Disclosure;

impl Widget for Disclosure {
    type State = Disclosed;

    fn arrange(&self) -> Arrange {
        Arrange::Popup(Layer { side: Side::Below, opens: Opens::Pressed { modal: false, inside: Inside::Stays } })
    }

    fn draw(&self, _: &Disclosed, _: &Style, _: &Laid, _: &mut Draws<'_, '_>) {}

    fn open(&self, disclosed: &Disclosed) -> bool {
        *disclosed == Disclosed::Open
    }

    fn shut(&self, disclosed: &mut Disclosed) {
        *disclosed = Disclosed::Shut;
    }
}

#[test]
fn a_program_s_own_primitive_opens_a_layer_and_is_shut_through_its_widget_methods() {
    // Catches a top layer only the stock widgets reach, as when the library knew a popup by its type: a program's own
    // primitive that arranges its children as a popup would have its content laid out in its box and listed in tree
    // order, beneath what follows it, and a press outside it would leave it open.
    let mut screen = screen();
    screen.set_motion_policy(MotionPolicy::Instant);
    let tree = || {
        let content = vec![block(0, 40.0, 10.0), block(1, 60.0, 30.0)];
        column(vec![Node::new(Segment::Place(0), Disclosure, Style::default(), content), button(1, 1)])
    };
    let (disclosure, content, outside) = (child(0), path(&[0, 1]), child(1));
    laid(&mut screen, tree(), &[]);

    let shown = placed(&screen, &content);
    let over_outside = hit(&screen, &content) > hit(&screen, &outside);
    let elsewhere = hit(&screen, &outside);
    press(&mut screen, elsewhere, 2.0, 2.0);
    let pressed_outside = screen.table().state::<Disclosure>(&disclosure);
    laid(&mut screen, tree(), &[]);
    let shut = draws(&screen, &content);

    assert_eq!(shown.rect, Rect2 { min: Vec2::new(0.0, 10.0), max: Vec2::new(60.0, 40.0) }, "placed below its anchor");
    assert!(over_outside, "its content is listed over what follows it: {:?}", screen.listing);
    assert_eq!(pressed_outside, Some(Disclosed::Shut));
    assert_eq!(shut, vec![], "its content draws no more once it is shut");
}

/// A tree of a tooltip over a button raising `Click(1)`, its content a column holding a button raising `Click(2)`.
fn tipped() -> Tree {
    let content = Node::new(Segment::Place(1), Column, filled(60.0, 20.0), vec![button(0, 2)]);
    let tooltip = Node::new(Segment::Place(0), Tooltip::new(), Style::default(), vec![button(0, 1), content]);

    column(vec![tooltip])
}

/// Brings the pointer onto, or off, the hit over the widget at `path`, as the window does.
fn hover(screen: &mut Screen, path: &KeyPath, onto: bool) {
    let event = if onto {
        PointerEvent::PointerEntered
    } else {
        PointerEvent::PointerLeft
    };
    let entry = hit(screen, path);
    point(screen, entry, event);
}

#[test]
fn a_tooltip_opens_only_once_the_sleep_of_the_hover_now_ends() {
    // Catches a tooltip that opens as the pointer comes, with no wait; one opened by the sleep of a hover that ended
    // before it did; and one opened by a stale sleep, a hover's that ended, while a later hover still waits.
    let mut screen = screen();
    let (tooltip, anchor) = (child(0), path(&[0, 0]));
    laid(&mut screen, tipped(), &[]);

    hover(&mut screen, &anchor, true);
    let (_, came) = laid(&mut screen, tipped(), &[]);
    let waiting = tip(&screen, &tooltip);
    let (_, still) = laid(&mut screen, tipped(), &[]);
    hover(&mut screen, &anchor, false);
    laid(&mut screen, tipped(), &[]);
    let first = sleeps(&came);
    for tipping in first.clone() {
        wake(&mut screen, tipping);
    }
    let ended_first = tip(&screen, &tooltip);

    hover(&mut screen, &anchor, true);
    let (_, again) = laid(&mut screen, tipped(), &[]);
    let second = sleeps(&again);
    for tipping in first.clone() {
        wake(&mut screen, tipping);
    }
    let stale = tip(&screen, &tooltip);
    for tipping in second.clone() {
        wake(&mut screen, tipping);
    }
    let woke = tip(&screen, &tooltip);
    laid(&mut screen, tipped(), &[]);
    let shown = draws(&screen, &tooltip.child(Segment::Place(1)));

    assert_eq!(first, vec![Tipping::Tooltip { path: tooltip.clone(), hover: 1 }]);
    assert_eq!(waiting, Tip::Waiting { hover: 1 });
    assert_eq!(sleeps(&still), vec![], "a hover waits on one sleep");
    assert_eq!(ended_first, Tip::Away, "the hover ended before its sleep did");
    assert_eq!(second, vec![Tipping::Tooltip { path: tooltip, hover: 2 }]);
    assert_eq!(stale, Tip::Waiting { hover: 2 }, "the first hover's sleep opens nothing for the second");
    assert_eq!(woke, Tip::Open);
    assert!(!shown.is_empty(), "its content draws once it is open: {:?}", screen.listing);
}

#[test]
fn a_tooltip_never_takes_focus_or_blocks_a_click_and_a_press_shuts_it() {
    // Catches a tooltip that blocks the pointer from its anchor or from the game beneath it; one whose content takes
    // presses or Tab; a press through its own hit that moves focus; and a tooltip left open over what was pressed.
    let mut screen = screen();
    let (tooltip, anchor, inner) = (child(0), path(&[0, 0]), path(&[0, 1, 0]));
    let tab = ["Tab"];
    laid(&mut screen, tipped(), &tab);
    hover(&mut screen, &anchor, true);
    let (_, came) = laid(&mut screen, tipped(), &tab);
    for tipping in sleeps(&came) {
        wake(&mut screen, tipping);
    }
    laid(&mut screen, tipped(), &tab);

    let own = screen.listed.get(usize::try_from(hit(&screen, &tooltip)).unwrap_or(usize::MAX)).cloned();
    let inner_listed = screen.listing.contains(&Listed::Hit(inner));
    let declared = keys(&screen, Role::Screen);
    key_down(&mut screen, declared, "Tab", "Tab");
    key_down(&mut screen, declared, "Tab", "Tab");
    let tabbed = screen.table().focus().clone();
    let open = tip(&screen, &tooltip);
    let clicked = click(&mut screen, &anchor);
    let dismissed = tip(&screen, &tooltip);
    let passing = hit(&screen, &tooltip);
    press(&mut screen, passing, 1.0, 1.0);
    let after_own = screen.table().focus().clone();

    assert!(matches!(own, Some(Entry::Hit { pointer: Pointer::Passes(_), .. })), "{own:?}");
    assert!(!inner_listed, "its content lists no hit");
    assert_eq!(tabbed, Focus::On(anchor.clone()), "Tab passes its content's button");
    assert_eq!(open, Tip::Open);
    assert_eq!(clicked, vec![Raised::Event(Ev::Click(1))]);
    assert_eq!(dismissed, Tip::Dismissed);
    assert_eq!(after_own, Focus::On(anchor), "a press through its hit leaves focus where it was");
}

#[test]
fn an_open_tooltip_whose_anchor_a_scroll_slides_out_of_view_shows_nothing_until_it_slides_back() {
    // Catches content placed against an anchor its scroll has cut wholly out of view, so a tooltip opened on a row
    // stays shown, floating over the scroll's top edge, as a transcript keeping to its end grows under a still pointer;
    // and content placed against the anchor's whole box rather than the part of it in view, so a row half cut at the
    // scroll's top edge puts its tooltip above the scroll; and a tooltip shut, not hidden, so it does not show again
    // once its anchor slides back.
    let mut screen = screen();
    let tree = |below: f32| {
        let content = block(1, 60.0, 20.0);
        let tooltip = Node::new(
            Segment::Place(0),
            Tooltip::new().side(Side::Above),
            Style::default(),
            vec![button(0, 1), content],
        );
        let style = Style { width: Length::Pixels(200.0), height: Length::Pixels(50.0), ..Style::default() };
        let scroll = Node::new(
            Segment::Place(1),
            Scroll::down().keeping_to_end(),
            style,
            vec![tooltip, block(1, 200.0, 30.0), block(2, 200.0, below)],
        );

        column(vec![block(0, 200.0, 40.0), scroll])
    };
    let (tooltip, anchor, content) = (path(&[1, 0]), path(&[1, 0, 0]), path(&[1, 0, 1]));
    laid(&mut screen, tree(0.0), &[]);
    hover(&mut screen, &anchor, true);
    let (_, came) = laid(&mut screen, tree(0.0), &[]);
    for tipping in sleeps(&came) {
        wake(&mut screen, tipping);
    }
    laid(&mut screen, tree(0.0), &[]);
    let shown = draws(&screen, &content);

    laid(&mut screen, tree(10.0), &[]);
    let half_cut = placed(&screen, &content);
    let half_cut_anchor = placed(&screen, &anchor);
    laid(&mut screen, tree(30.0), &[]);
    let gone_anchor = placed(&screen, &anchor);
    let slid_away = draws(&screen, &content);
    let still = tip(&screen, &tooltip);
    laid(&mut screen, tree(0.0), &[]);
    let back = draws(&screen, &content);

    assert!(!shown.is_empty(), "its content draws while its anchor is in view: {:?}", screen.listing);
    assert!(half_cut_anchor.rect.min.y < 40.0, "the anchor is half cut at the scroll's top edge: {half_cut_anchor:?}");
    assert_eq!(half_cut.rect.max.y, 40.0, "the content stands above the part of its anchor in view");
    assert!(gone_anchor.rect.max.y < 40.0, "the anchor is wholly above the scroll's top edge: {gone_anchor:?}");
    assert_eq!(slid_away, vec![], "its content draws nothing while its anchor is out of view: {:?}", screen.listing);
    assert_eq!(still, Tip::Open, "it is hidden, not shut");
    assert!(!back.is_empty(), "its content draws again once its anchor slides back: {:?}", screen.listing);
}

#[test]
fn subtree_hover_keeps_parent_highlighted_over_child_button_and_prunes_on_removal() {
    let mut screen = screen();
    let row_hover = Colour::opaque(0.2, 0.25, 0.3);
    let child_hover = Colour::opaque(0.5, 0.2, 0.2);
    let build = |with_child: bool| {
        let mut children = vec![block(0, 60.0, 24.0)];
        if with_child {
            let child_style = Style {
                width: Length::Pixels(24.0),
                height: Length::Pixels(24.0),
                hover_background: Some(child_hover),
                ..Style::default()
            };
            children.push(Node::new(Segment::Place(1), Button::new(Ev::Click(2)), child_style, vec![]));
        }
        let row_style = Style {
            width: Length::Pixels(160.0),
            height: Length::Pixels(28.0),
            hover_background: Some(row_hover),
            ..Style::default()
        };
        let row = Node::new(Segment::Place(0), Button::new(Ev::Click(1)), row_style, children);
        column(vec![row])
    };
    let row_path = path(&[0]);
    let child_path = path(&[0, 1]);

    laid(&mut screen, build(true), &[]);
    assert!(draws(&screen, &row_path).is_empty(), "transparent row draws nothing at rest");

    hover(&mut screen, &row_path, true);
    laid(&mut screen, build(true), &[]);
    assert!(!draws(&screen, &row_path).is_empty(), "row paints hover_background when hovered directly");

    // Moving from parent row onto child button sends Left(row) then Entered(child).
    hover(&mut screen, &row_path, false);
    hover(&mut screen, &child_path, true);
    laid(&mut screen, build(true), &[]);
    assert!(!draws(&screen, &row_path).is_empty(), "parent row stays highlighted while child button is hovered");
    assert!(!draws(&screen, &child_path).is_empty(), "child button paints its own hover_background");

    // Removing the hovered child prunes stale reached entries so the parent does not stay stuck hovered.
    laid(&mut screen, build(false), &[]);
    assert!(draws(&screen, &row_path).is_empty(), "parent clears hover once hovered child leaves tree");
}

#[test]
fn popup_open_and_shut_popups_work_when_popup_is_nested_inside_tooltip() {
    let mut screen = screen();
    screen.set_motion_policy(MotionPolicy::Instant);
    let tree = || {
        let popup = Node::new(
            Segment::Place(0),
            Popup::new().side(Side::Below).closing(),
            Style { width: Length::Pixels(30.0), height: Length::Pixels(26.0), ..Style::default() },
            vec![block(0, 20.0, 20.0), block(1, 60.0, 20.0)],
        );
        let tooltip = Node::new(
            Segment::Place(0),
            Tooltip::new().side(Side::Below),
            Style::default(),
            vec![popup, block(1, 80.0, 20.0)],
        );
        column(vec![tooltip, block(1, 100.0, 40.0)])
    };
    let popup_path = path(&[0, 0]);
    let menu_btn_path = path(&[0, 0, 1]);
    laid(&mut screen, tree(), &[]);
    assert!(!screen.popup_open(&popup_path));

    click(&mut screen, &popup_path);
    laid(&mut screen, tree(), &[]);
    assert!(screen.popup_open(&popup_path));
    assert!(!draws(&screen, &menu_btn_path).is_empty());

    screen.shut_popups();
    laid(&mut screen, tree(), &[]);
    assert!(!screen.popup_open(&popup_path));
    assert!(draws(&screen, &menu_btn_path).is_empty());
}

#[test]
fn style_hover_and_press_backgrounds_do_not_invalidate_layout() {
    let base = Style { width: Length::Pixels(100.0), height: Length::Pixels(28.0), ..Style::default() };
    let with_hover = Style {
        hover_background: Some(Colour::opaque(0.1, 0.2, 0.3)),
        press_background: Some(Colour::opaque(0.3, 0.2, 0.1)),
        ..base.clone()
    };
    assert!(base.same_layout(&with_hover));
}

#[test]
fn shut_popup_content_is_not_reported_in_laid_and_event_data_round_trips_plain_values() {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, aethereal_data::Plain)]
    #[kind(name = "aether.ui.test.typed_action")]
    enum TypedAction {
        Move(i32),
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, aethereal_data::Plain)]
    #[kind(name = "aether.ui.test.other_action")]
    struct OtherAction;

    let raised = Raised::data(Ev::Click(1), &TypedAction::Move(42));
    let decoded = <crate::EventData<TypedAction> as crate::Handed>::handed(raised);
    assert_eq!(decoded, Ok(crate::EventData(TypedAction::Move(42))));

    let wrong = Raised::data(Ev::Click(1), &TypedAction::Move(7));
    let mismatch = <crate::EventData<OtherAction> as crate::Handed>::handed(wrong);
    assert!(mismatch.is_err(), "EventData rejects payloads of another Kind");

    let mut screen = screen();
    let tree = || {
        let popup = Node::new(
            Segment::Place(0),
            Popup::new().side(Side::Below),
            Style { width: Length::Pixels(30.0), height: Length::Pixels(26.0), ..Style::default() },
            vec![block(0, 20.0, 20.0), button(1, 9)],
        );
        column(vec![popup])
    };
    let popup_path = path(&[0]);
    let content_btn = path(&[0, 1]);
    laid(&mut screen, tree(), &[]);
    assert!(screen.laid(&content_btn).is_none(), "shut popup content must not appear in laid()");
    click(&mut screen, &popup_path);
    laid(&mut screen, tree(), &[]);
    assert!(screen.laid(&content_btn).is_some(), "open popup content appears in laid()");
}

#[test]
fn secondary_popup_opens_at_cursor_without_blocking_primary_anchor_clicks() {
    let mut screen = screen();
    let tree = || {
        let menu_item = button(1, 99);
        let ctx = popup(
            0,
            Popup::context_menu(),
            Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(120.0, 28.0), vec![]),
            vec![menu_item],
        );
        column(vec![ctx])
    };

    let popup_path = path(&[0]);
    let anchor_btn = path(&[0, 0]);
    let menu_item = path(&[0, 1]);

    laid(&mut screen, tree(), &[]);
    assert!(!screen.popup_open(&popup_path));

    let anchor_events = click(&mut screen, &anchor_btn);
    assert_eq!(anchor_events, vec![Raised::Event(Ev::Click(1))], "primary click reaches anchor button");
    laid(&mut screen, tree(), &[]);
    assert!(!screen.popup_open(&popup_path), "primary click does not open secondary context menu");

    let anchor_entry = hit(&screen, &anchor_btn);
    point(&mut screen, anchor_entry, PointerEvent::PointerDown { x: 44.0, y: 12.0, button: MouseButton::Secondary });
    laid(&mut screen, tree(), &[]);
    assert!(screen.popup_open(&popup_path), "secondary click opens context menu");

    let item_rect = placed(&screen, &menu_item).rect;
    assert_eq!(item_rect.min, Vec2::new(44.0, 12.0), "context menu anchors directly at cursor");

    point(&mut screen, anchor_entry, PointerEvent::PointerDown { x: 80.0, y: 18.0, button: MouseButton::Secondary });
    laid(&mut screen, tree(), &[]);
    assert_eq!(
        placed(&screen, &menu_item).rect.min,
        Vec2::new(80.0, 18.0),
        "second right-click moves menu to new cursor"
    );

    let chosen = click(&mut screen, &menu_item);
    assert_eq!(chosen, vec![Raised::Event(Ev::Click(99))], "menu item fires on click");
    laid(&mut screen, tree(), &[]);
    assert!(!screen.popup_open(&popup_path), "Inside::Closes shuts context menu after choice");

    point(&mut screen, anchor_entry, PointerEvent::PointerDown { x: 30.0, y: 10.0, button: MouseButton::Secondary });
    laid(&mut screen, tree(), &[]);
    assert!(screen.popup_open(&popup_path));

    let again = click(&mut screen, &anchor_btn);
    assert_eq!(again, vec![Raised::Event(Ev::Click(1))], "primary click on anchor still fires while menu was open");
    laid(&mut screen, tree(), &[]);
    assert!(!screen.popup_open(&popup_path), "primary click on anchor shuts open context menu");
}

#[test]
fn hover_submenu_opens_on_hover_stays_open_in_content_and_closes_enclosing_menu_on_choice() {
    let mut screen = screen();
    let tree = || {
        let effort_btn = button(1, 77);
        let model_row = Node::new(Segment::Place(0), Button::new(Ev::Click(5)), sized(100.0, 24.0), vec![]);
        let submenu = popup(1, Popup::submenu(), model_row, vec![effort_btn]);
        let outer = popup(0, Popup::new().side(Side::Below).closing(), block(0, 80.0, 24.0), vec![submenu]);
        column(vec![outer])
    };

    let outer_path = path(&[0]);
    let submenu_path = path(&[0, 1]);
    let model_row_path = path(&[0, 1, 0]);
    let effort_btn_path = path(&[0, 1, 1]);

    laid(&mut screen, tree(), &[]);
    click(&mut screen, &outer_path);
    laid(&mut screen, tree(), &[]);
    assert!(screen.popup_open(&outer_path));
    assert!(!screen.popup_open(&submenu_path));

    let model_entry = hit(&screen, &model_row_path);
    point(&mut screen, model_entry, PointerEvent::PointerEntered);
    laid(&mut screen, tree(), &[]);
    assert!(screen.popup_open(&submenu_path), "hovering submenu anchor opens submenu immediately");

    let model_rect = placed(&screen, &model_row_path).rect;
    let effort_rect = placed(&screen, &effort_btn_path).rect;
    assert_eq!(effort_rect.min.x, model_rect.max.x, "submenu pops out flush to the right of its anchor");

    let effort_entry = hit(&screen, &effort_btn_path);
    point(&mut screen, model_entry, PointerEvent::PointerLeft);
    point(&mut screen, effort_entry, PointerEvent::PointerEntered);
    laid(&mut screen, tree(), &[]);
    assert!(screen.popup_open(&submenu_path), "moving pointer into submenu content keeps submenu open");

    let chosen = click(&mut screen, &effort_btn_path);
    assert_eq!(chosen, vec![Raised::Event(Ev::Click(77))], "submenu choice raises its event");
    laid(&mut screen, tree(), &[]);
    assert!(!screen.popup_open(&submenu_path), "submenu closes on choice");
    assert!(!screen.popup_open(&outer_path), "enclosing Inside::Closes popup also closes on submenu choice");

    click(&mut screen, &outer_path);
    laid(&mut screen, tree(), &[]);
    let model_entry = hit(&screen, &model_row_path);
    point(&mut screen, model_entry, PointerEvent::PointerEntered);
    laid(&mut screen, tree(), &[]);
    assert!(screen.popup_open(&submenu_path));
    point(&mut screen, model_entry, PointerEvent::PointerLeft);
    laid(&mut screen, tree(), &[]);
    assert!(!screen.popup_open(&submenu_path), "leaving anchor and content shuts hover submenu");
}

#[test]
fn a_waiting_tooltip_in_a_popup_escape_shuts_under_a_still_pointer_never_opens() {
    // Catches a hover that outlives its anchor's hit: Escape shuts the popup the tooltip stands in under a pointer
    // that never moves, so the anchor's hit leaves the list and the window tells of no leaving, the tree stands still,
    // and the hover's sleep opens a tooltip over nothing the pointer is on, shown again with the popup.
    let mut screen = screen();
    let tree = || {
        let held = vec![button(0, 2), block(1, 60.0, 20.0)];
        let tooltip = Node::new(Segment::Place(1), Tooltip::new(), Style::default(), held);

        column(vec![popup(0, Popup::new(), block(0, 40.0, 10.0), vec![tooltip])])
    };
    let (popup_at, tooltip, anchor) = (child(0), path(&[0, 1]), path(&[0, 1, 0]));
    laid(&mut screen, tree(), &[]);
    click(&mut screen, &popup_at);
    laid(&mut screen, tree(), &[]);
    hover(&mut screen, &anchor, true);
    let (_, came) = laid(&mut screen, tree(), &[]);
    let waiting = tip(&screen, &tooltip);

    let declared = keys(&screen, Role::Screen);
    key_down(&mut screen, declared, "Escape", "Escape");
    laid(&mut screen, tree(), &[]);
    let unlisted = !screen.listing.contains(&Listed::Hit(anchor.clone()));
    laid(&mut screen, tree(), &[]);
    for tipping in sleeps(&came) {
        wake(&mut screen, tipping);
    }
    let woke = tip(&screen, &tooltip);

    assert_eq!(waiting, Tip::Waiting { hover: 1 });
    assert!(unlisted, "the anchor's hit has left the list: {:?}", screen.listing);
    assert_eq!(woke, Tip::Away, "the hover ended with its anchor's hit");
}

#[test]
fn non_modal_popup_lists_bottom_pass_through_dismiss_hit_that_shuts_it_on_outside_press() {
    // Catches an overlay screen whose non-modal popup stays open when the person clicks transparent stage space
    // beneath the overlay (which hits no widget on the overlay screen).
    let mut screen = screen();
    let content = || Node::new(Segment::Place(1), Column, Style::default(), vec![button(0, 2)]);
    let tree = || column(vec![popup(0, Popup::new(), block(0, 40.0, 10.0), vec![content()])]);
    let popup_at = child(0);
    laid(&mut screen, tree(), &[]);
    assert!(!screen.listing.contains(&Listed::Dismiss), "closed popup lists no dismiss hit");

    click(&mut screen, &popup_at);
    laid(&mut screen, tree(), &[]);
    let dismiss = screen
        .listing
        .iter()
        .position(|listed| *listed == Listed::Dismiss)
        .expect("open non-modal popup lists a pass-through dismiss hit");
    let entry = u32::try_from(dismiss).unwrap_or(u32::MAX);
    assert!(entry < hit(&screen, &popup_at), "dismiss hit stands beneath all screen widgets so anchors stay clickable");
    assert!(
        matches!(screen.listed.get(dismiss), Some(Entry::Hit { pointer: Pointer::Presses, .. })),
        "dismiss hit uses Pointer::Presses so clicks still pass through to stages underneath"
    );

    press(&mut screen, entry, 180.0, 180.0);
    laid(&mut screen, tree(), &[]);
    assert!(
        !screen.listing.contains(&Listed::Dismiss),
        "clicking the outside dismiss hit shuts the popup and removes itself"
    );
}

#[test]
fn arrow_home_end_and_enter_navigate_and_close_popup_menu_without_stealing_text_input_keys() {
    use super::super::input::tests::{screen_with_fonts, text_input};

    let mut screen = screen();
    let menu =
        || Node::new(Segment::Place(1), Column, Style::default(), vec![button(0, 10), button(1, 20), button(2, 30)]);
    let tree = || column(vec![popup(0, Popup::new().closing(), block(0, 40.0, 10.0), vec![menu()])]);
    let popup_at = child(0);
    laid(&mut screen, tree(), &[]);

    click(&mut screen, &popup_at);
    laid(&mut screen, tree(), &[]);
    assert!(screen.popup_open(&popup_at));

    let declared = keys(&screen, Role::Screen);
    key_down(&mut screen, declared, "ArrowDown", "ArrowDown");
    assert_eq!(screen.table.focus(), &Focus::On(path(&[0, 1, 0])));

    key_down(&mut screen, declared, "ArrowDown", "ArrowDown");
    assert_eq!(screen.table.focus(), &Focus::On(path(&[0, 1, 1])));

    key_down(&mut screen, declared, "End", "End");
    assert_eq!(screen.table.focus(), &Focus::On(path(&[0, 1, 2])));

    key_down(&mut screen, declared, "ArrowDown", "ArrowDown");
    assert_eq!(screen.table.focus(), &Focus::On(path(&[0, 1, 0])), "ArrowDown wraps from last item to first");

    key_down(&mut screen, declared, "ArrowUp", "ArrowUp");
    assert_eq!(screen.table.focus(), &Focus::On(path(&[0, 1, 2])), "ArrowUp wraps from first item to last");

    key_down(&mut screen, declared, "Home", "Home");
    assert_eq!(screen.table.focus(), &Focus::On(path(&[0, 1, 0])));

    // Pressing Enter activates the focused item and shuts the Inside::Closes popup cleanly.
    laid(&mut screen, tree(), &[]);
    let declared = keys(&screen, Role::Screen);
    let entered = key_down(&mut screen, declared, "Enter", "Enter");
    assert_eq!(raised(entered), vec![Raised::Event(Ev::Click(10))]);
    laid(&mut screen, tree(), &[]);
    assert!(!screen.popup_open(&popup_at), "Enter on a menu item must shut an Inside::Closes popup");

    // A focused TextInput inside a modal popup keeps its own Arrow/Home/End keys.
    let modal_content =
        || Node::new(Segment::Place(1), Column, Style::default(), vec![text_input("abc"), button(1, 42)]);
    let modal_tree = || column(vec![popup(0, Popup::new().modal(), block(0, 40.0, 10.0), vec![modal_content()])]);
    let mut modal_screen = screen_with_fonts();
    laid(&mut modal_screen, modal_tree(), &[]);
    click(&mut modal_screen, &popup_at);
    laid(&mut modal_screen, modal_tree(), &[]);
    let input_path = path(&[0, 1, 0]);
    click(&mut modal_screen, &input_path);
    laid(&mut modal_screen, modal_tree(), &[]);
    assert_eq!(modal_screen.table.focus(), &Focus::On(input_path.clone()));
    let declared = keys(&modal_screen, Role::Screen);
    key_down(&mut modal_screen, declared, "ArrowDown", "ArrowDown");
    assert_eq!(
        modal_screen.table.focus(),
        &Focus::On(input_path),
        "ArrowDown must not steal focus from a focused TextInput inside a modal"
    );
}

#[test]
fn trap_focus_within_rings_tab_inside_controlled_modal_and_releases_on_clear() {
    let mut screen = screen();
    let tree = || {
        column(vec![
            button(0, 1),
            Node::new(Segment::Place(1), Column, Style::default(), vec![button(0, 2), button(1, 3)]),
        ])
    };
    let (outside_path, modal_path, first_in, second_in) = (child(0), child(1), path(&[1, 0]), path(&[1, 1]));

    screen.trap_focus_within(modal_path);
    laid(&mut screen, tree(), &[]);

    let declared = keys(&screen, Role::Screen);
    key_down(&mut screen, declared, "Tab", "Tab");
    assert_eq!(screen.table.focus(), &Focus::On(first_in.clone()));
    key_down(&mut screen, declared, "Tab", "Tab");
    assert_eq!(screen.table.focus(), &Focus::On(second_in));
    key_down(&mut screen, declared, "Tab", "Tab");
    assert_eq!(screen.table.focus(), &Focus::On(first_in), "Tab wraps inside trap scope and never escapes");

    screen.clear_focus_trap();
    laid(&mut screen, tree(), &["Tab"]);
    let declared = keys(&screen, Role::Screen);
    key_down(&mut screen, declared, "Tab", "Tab");
    key_down(&mut screen, declared, "Tab", "Tab");
    assert_eq!(screen.table.focus(), &Focus::On(outside_path), "clearing trap restores full-screen Tab order");
}

#[test]
fn pointer_down_dismisses_open_tooltip_and_shut_popups_on_click_never_rearms_it() {
    // Catches clicking a hovered trigger (such as toggling a sidebar while closing popovers) leaving or re-arming its
    // tooltip over newly revealed controls beneath the button while the pointer stays stationary.
    let mut screen = screen();
    screen.set_motion_policy(MotionPolicy::Instant);
    let (tooltip, anchor, tip_box) = (child(0), path(&[0, 0]), path(&[0, 1]));
    let tree = |tip_width: f32| {
        let tip = Node::new(
            Segment::Place(0),
            Tooltip::new().side(Side::Below),
            Style::default(),
            vec![button(0, 1), block(1, tip_width, 20.0)],
        );
        column(vec![tip, block(1, 100.0, 40.0)])
    };

    laid(&mut screen, tree(90.0), &[]);
    hover(&mut screen, &anchor, true);
    let (_, armed) = laid(&mut screen, tree(90.0), &[]);
    for tipping in sleeps(&armed) {
        wake(&mut screen, tipping);
    }
    laid(&mut screen, tree(90.0), &[]);
    assert_eq!(tip(&screen, &tooltip), Tip::Open);
    assert!(!draws(&screen, &tip_box).is_empty(), "tooltip draws while open");

    let entry = hit(&screen, &anchor);
    point(&mut screen, entry, PointerEvent::PointerDown { x: 4.0, y: 4.0, button: MouseButton::Main });
    assert_eq!(tip(&screen, &tooltip), Tip::Dismissed, "PointerDown dismisses active tooltip immediately");

    // Simulate click handler calling `shut_popups()` and mutating the view (e.g. revealing a sidebar & changing tip)
    // while the pointer has not left the trigger button.
    screen.shut_popups();
    assert_eq!(
        tip(&screen, &tooltip),
        Tip::Dismissed,
        "shut_popups must keep a hovered tooltip dismissed rather than resetting it to Away"
    );
    let (_, after_click) = laid(&mut screen, tree(110.0), &[]);
    assert!(sleeps(&after_click).is_empty(), "stationary pointer after click must not re-arm tooltip sleep");
    assert_eq!(tip(&screen, &tooltip), Tip::Dismissed);
    assert!(draws(&screen, &tip_box).is_empty(), "dismissed tooltip must not draw over newly revealed controls");
}

#[test]
fn side_center_centers_popup_within_viewport_and_clamps_oversized_content() {
    // Catches Side::Center anchoring against the trigger button or overflowing the viewport when content is oversized.
    let bounds = Rect2::from_origin_size(Vec2::ZERO, Vec2::new(800.0, 600.0));
    let anchor = Rect2::from_origin_size(Vec2::new(10.0, 10.0), Vec2::new(40.0, 24.0));

    let centered = place(anchor, Vec2::new(200.0, 120.0), Side::Center, bounds);
    assert_eq!(centered, Vec2::new(300.0, 240.0));

    let oversized = place(anchor, Vec2::new(1000.0, 900.0), Side::Center, bounds);
    assert_eq!(oversized, Vec2::ZERO);
}

#[test]
fn modal_popup_with_scrim_draws_viewport_scrim_and_clears_it_on_dismiss() {
    // Catches modal scrim failing to emit a draw layer beneath modal content or leaking after Escape dismissal.
    let mut screen = screen();
    screen.set_motion_policy(MotionPolicy::Instant);
    let scrim = Colour { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.5 };
    let build = || {
        let popup = Node::new(
            Segment::Place(0),
            Popup::new().side(Side::Center).modal().scrim(scrim),
            Style { width: Length::Pixels(40.0), height: Length::Pixels(24.0), ..Style::default() },
            vec![block(0, 40.0, 24.0), block(1, 100.0, 60.0)],
        );
        column(vec![popup])
    };
    let popup_path = path(&[0]);
    let content_path = path(&[0, 1]);

    laid(&mut screen, build(), &[]);
    assert!(!screen.popup_open(&popup_path));
    assert!(draws(&screen, &popup_path).is_empty());

    click(&mut screen, &popup_path);
    laid(&mut screen, build(), &[]);
    assert!(screen.popup_open(&popup_path));

    let content_laid = screen.laid(&content_path).expect("centered modal content laid out");
    assert_eq!(content_laid.rect.min, Vec2::new(50.0, 20.0), "100x60 content centered in 200x100 screen");

    let has_scrim = |s: &Screen| {
        s.listing
            .iter()
            .any(|item| matches!(item, Listed::Draw(key) if key.path == popup_path && key.layer == u32::MAX))
    };
    assert!(has_scrim(&screen), "modal scrim must draw while modal is open");

    let declared = keys(&screen, Role::Screen);
    key_down(&mut screen, declared, "Escape", "Escape");
    laid(&mut screen, build(), &[]);
    assert!(!screen.popup_open(&popup_path));
    assert!(!has_scrim(&screen), "modal scrim must clear once dismissed");
}

#[test]
fn opening_popup_with_typing_input_auto_focuses_search_field() {
    use crate::prelude::TextInput;

    let mut screen = screen();
    screen.set_motion_policy(MotionPolicy::Instant);
    let build = || {
        let search = Node::new(
            Segment::Place(0),
            TextInput::new("", Ev::Changed),
            Style { width: Length::Pixels(120.0), height: Length::Pixels(24.0), ..Style::default() },
            vec![],
        );
        let panel = Node::new(
            Segment::Place(1),
            Column,
            Style { width: Length::Pixels(140.0), height: Length::Pixels(48.0), ..Style::default() },
            vec![search],
        );
        let popup = Node::new(
            Segment::Place(0),
            Popup::new(),
            Style { width: Length::Pixels(40.0), height: Length::Pixels(24.0), ..Style::default() },
            vec![block(0, 40.0, 24.0), panel],
        );
        column(vec![popup])
    };
    let popup_path = path(&[0]);
    let search_path = path(&[0, 1, 0]);

    laid(&mut screen, build(), &[]);
    assert!(!screen.popup_open(&popup_path));
    assert_ne!(screen.table().focus(), &Focus::On(search_path.clone()));

    click(&mut screen, &popup_path);
    laid(&mut screen, build(), &[]);
    assert!(screen.popup_open(&popup_path));
    assert_eq!(screen.table().focus(), &Focus::On(search_path), "opening a popup with a TextInput auto-focuses it");
}

#[test]
fn hover_intent_geometry_handles_seam_bridge_safe_triangle_and_exit_grace_on_all_four_sides() {
    // Catches inverted axis signs, broken side flips, or overly loose triangles on Left/Right/Above/Below popups.
    use super::intent::{CorridorSide, PopupCorridorGeometry};

    let right = PopupCorridorGeometry::resolve(
        Rect2::from_origin_size(Vec2::new(20.0, 40.0), Vec2::new(100.0, 24.0)),
        Rect2::from_origin_size(Vec2::new(128.0, 40.0), Vec2::new(100.0, 96.0)),
        Side::Right,
        1.0,
    )
    .expect("right corridor resolves");
    assert_eq!(right.side, CorridorSide::Right);
    assert!(right.contains_seam_bridge(Vec2::new(124.0, 52.0)), "midpoint of 8px right gap is inside seam bridge");
    assert!(right.contains_seam_bridge(Vec2::new(124.0, 66.0)), "4px perpendicular tolerance keeps seam bridge steady");
    assert!(!right.contains_seam_bridge(Vec2::new(124.0, 75.0)), "far past perpendicular tolerance leaves seam bridge");
    assert!(
        right.point_in_aim_triangle(Vec2::new(80.0, 52.0), Vec2::new(105.0, 80.0)),
        "diagonal down-right motion toward right flyout is inside safe triangle"
    );
    assert!(
        !right.point_in_aim_triangle(Vec2::new(80.0, 52.0), Vec2::new(80.0, 80.0)),
        "straight vertical motion is outside right safe triangle"
    );
    assert!(right.contains_exit_grace(Vec2::new(233.0, 80.0)), "5px outside content edge stays in exit grace");
    assert!(!right.contains_exit_grace(Vec2::new(250.0, 80.0)), "22px outside content edge exits immediately");

    // Preferred Right flipped to Left near viewport edge resolves to CorridorSide::Left automatically.
    let flipped_left = PopupCorridorGeometry::resolve(
        Rect2::from_origin_size(Vec2::new(200.0, 40.0), Vec2::new(100.0, 24.0)),
        Rect2::from_origin_size(Vec2::new(92.0, 40.0), Vec2::new(100.0, 96.0)),
        Side::Right,
        1.0,
    )
    .expect("flipped left corridor resolves");
    assert_eq!(flipped_left.side, CorridorSide::Left);
    assert!(flipped_left.contains_seam_bridge(Vec2::new(196.0, 52.0)), "left gap midpoint is inside seam bridge");
    assert!(
        flipped_left.point_in_aim_triangle(Vec2::new(250.0, 52.0), Vec2::new(220.0, 80.0)),
        "diagonal down-left motion toward flipped left flyout is inside safe triangle"
    );
    assert!(
        !flipped_left.point_in_aim_triangle(Vec2::new(250.0, 52.0), Vec2::new(250.0, 80.0)),
        "straight vertical motion is outside left safe triangle"
    );

    let below = PopupCorridorGeometry::resolve(
        Rect2::from_origin_size(Vec2::new(40.0, 20.0), Vec2::new(80.0, 24.0)),
        Rect2::from_origin_size(Vec2::new(40.0, 52.0), Vec2::new(160.0, 80.0)),
        Side::Below,
        1.0,
    )
    .expect("below corridor resolves");
    assert_eq!(below.side, CorridorSide::Below);
    assert!(below.contains_seam_bridge(Vec2::new(80.0, 48.0)), "below gap midpoint is inside seam bridge");
    assert!(
        below.point_in_aim_triangle(Vec2::new(80.0, 32.0), Vec2::new(130.0, 45.0)),
        "diagonal down-right motion toward below popover is inside safe triangle"
    );
    assert!(
        !below.point_in_aim_triangle(Vec2::new(80.0, 32.0), Vec2::new(130.0, 32.0)),
        "straight horizontal motion is outside below safe triangle"
    );

    let above = PopupCorridorGeometry::resolve(
        Rect2::from_origin_size(Vec2::new(40.0, 120.0), Vec2::new(80.0, 24.0)),
        Rect2::from_origin_size(Vec2::new(40.0, 32.0), Vec2::new(160.0, 80.0)),
        Side::Above,
        1.0,
    )
    .expect("above corridor resolves");
    assert_eq!(above.side, CorridorSide::Above);
    assert!(above.contains_seam_bridge(Vec2::new(80.0, 116.0)), "above gap midpoint is inside seam bridge");
    assert!(
        above.point_in_aim_triangle(Vec2::new(80.0, 132.0), Vec2::new(130.0, 119.0)),
        "diagonal up-right motion toward above popover is inside safe triangle"
    );
    assert!(
        !above.point_in_aim_triangle(Vec2::new(80.0, 132.0), Vec2::new(130.0, 132.0)),
        "straight horizontal motion is outside above safe triangle"
    );
}

/// Drives a realistic screen-space pointer hover transition using sandbox hit dispatch and lays out at `now`.
fn hover_screen_at(screen: &mut Screen, tree: Tree, at: Vec2, now: aethereal_actor::Time) -> Vec<Order> {
    use super::super::input::tests::mine;
    use crate::screen::inspect::{SandboxAction, SandboxInput};

    let _ = screen.sandbox_input(SandboxInput { action: SandboxAction::HoverAt { at } }, &[], mine(), now);
    let prepared = screen.prepare_at(tree, &[], now);

    super::super::tests::answered(screen, &prepared.orders, false)
}

#[test]
fn hover_submenu_seam_bridge_keeps_flyout_open_across_gap() {
    // Catches a hover submenu snapping shut when the pointer crosses an 8px gap between its anchor and left flyout.
    use crate::style::{Edges, Space};
    use crate::widgets::{Row, Trigger};
    use aethereal_actor::Time;

    let mut screen = Screen::new_for_test(400, 220);
    screen.set_motion_policy(MotionPolicy::Instant);
    let tree = || {
        let flyout_btn = Node::new(Segment::Place(0), Button::new(Ev::Click(42)), sized(90.0, 28.0), vec![]);
        let flyout_panel = Node::new(
            Segment::Place(0),
            Column,
            Style {
                background: Colour::opaque(0.15, 0.16, 0.2),
                width: Length::Pixels(100.0),
                height: Length::Pixels(80.0),
                ..Style::default()
            },
            vec![flyout_btn],
        );
        // Transparent 8px right padding separates the visible left flyout panel from its anchor button.
        let padded_wrapper = Node::new(
            Segment::Place(1),
            Row,
            Style {
                padding: Edges {
                    left: Space::Pixels(0.0),
                    right: Space::Pixels(8.0),
                    top: Space::Pixels(0.0),
                    bottom: Space::Pixels(0.0),
                },
                ..Style::default()
            },
            vec![flyout_panel],
        );
        let anchor_btn = Node::new(Segment::Place(0), Button::new(Ev::Click(1)), sized(100.0, 28.0), vec![]);
        let submenu =
            popup(1, Popup::new().trigger(Trigger::Hover).side(Side::Left).closing(), anchor_btn, vec![padded_wrapper]);
        let spacer = Node::new(Segment::Place(0), Stack, sized(180.0, 28.0), vec![]);
        Tree::new(Node::new(Segment::Place(0), Row, sized(400.0, 220.0), vec![spacer, submenu]))
    };

    let submenu_path = path(&[1]);
    let anchor_path = path(&[1, 0]);
    let flyout_btn_path = path(&[1, 1, 0, 0]);

    laid(&mut screen, tree(), &[]);
    let anchor_rect = placed(&screen, &anchor_path).rect;
    let anchor_center = (anchor_rect.min + anchor_rect.max) * 0.5;

    hover_screen_at(&mut screen, tree(), anchor_center, Time::ZERO);
    assert!(screen.popup_open(&submenu_path), "hovering anchor opens left flyout");
    assert!(
        screen.bridge_entry(&submenu_path).is_some(),
        "open hover popup with an 8px gap must emit a pass-through HoverBridge hit entry"
    );

    let flyout_rect = placed(&screen, &flyout_btn_path).rect;
    let gap_mid_x = (flyout_rect.max.x + anchor_rect.min.x) * 0.5;
    assert!(anchor_rect.min.x - flyout_rect.max.x >= 7.0, "expected ~8px gap between flyout and anchor");

    // Cross into the middle of the 8px gap (neither anchor nor flyout content).
    hover_screen_at(&mut screen, tree(), Vec2::new(gap_mid_x, anchor_center.y), Time::ZERO);
    assert!(screen.popup_open(&submenu_path), "seam bridge must keep hover flyout open across the 8px gap");

    // Continue into the flyout button and verify it stays open and clickable.
    let flyout_center = (flyout_rect.min + flyout_rect.max) * 0.5;
    hover_screen_at(&mut screen, tree(), flyout_center, Time::ZERO);
    assert!(screen.popup_open(&submenu_path), "entering flyout content from seam bridge keeps flyout open");

    let events = click(&mut screen, &flyout_btn_path);
    assert_eq!(events, vec![Raised::Event(Ev::Click(42))], "flyout choice clicks cleanly after crossing seam bridge");
}

/// Builds a 3-row stacked vertical menu on the right half of a 400x260 screen, each row owning a `Side::Left` hover
/// flyout (matching Bloomery's Model -> Effort submenu layout).
fn stacked_left_submenu_tree() -> Tree {
    use crate::widgets::{Row, Trigger};

    let make_row = |index: u32| {
        let effort_high =
            Node::new(Segment::Place(0), Button::new(Ev::Click(index * 10 + 1)), sized(110.0, 28.0), vec![]);
        let effort_med =
            Node::new(Segment::Place(1), Button::new(Ev::Click(index * 10 + 2)), sized(110.0, 28.0), vec![]);
        let effort_low =
            Node::new(Segment::Place(2), Button::new(Ev::Click(index * 10 + 3)), sized(110.0, 28.0), vec![]);
        let flyout = Node::new(
            Segment::Place(1),
            Column,
            Style {
                background: Colour::opaque(0.14, 0.15, 0.18),
                width: Length::Pixels(120.0),
                height: Length::Pixels(96.0),
                ..Style::default()
            },
            vec![effort_high, effort_med, effort_low],
        );
        let row_btn = Node::new(Segment::Place(0), Button::new(Ev::Click(index)), sized(120.0, 28.0), vec![]);
        popup(index, Popup::new().trigger(Trigger::Hover).side(Side::Left).closing(), row_btn, vec![flyout])
    };
    let left_canvas = Node::new(Segment::Place(0), Stack, filled(200.0, 260.0), vec![]);
    let rows_col = Node::new(
        Segment::Place(1),
        Column,
        Style {
            background: Colour::opaque(0.1, 0.1, 0.12),
            width: Length::Pixels(120.0),
            height: Length::Pixels(260.0),
            ..Style::default()
        },
        vec![make_row(0), make_row(1), make_row(2)],
    );
    let right_canvas = Node::new(Segment::Place(2), Stack, filled(80.0, 260.0), vec![]);

    Tree::new(Node::new(Segment::Place(0), Row, sized(400.0, 260.0), vec![left_canvas, rows_col, right_canvas]))
}

#[test]
fn hover_submenu_diagonal_safe_triangle_holds_open_across_sibling_rows_and_vertical_browsing_switches_immediately() {
    // Catches diagonal mouse movement from Row 1 toward its Left flyout prematurely closing Row 1 or letting Row 2
    // steal hover, and catches vertical browsing lagging behind when moving straight down.
    use aethereal_actor::Time;

    let mut screen = Screen::new_for_test(400, 260);
    screen.set_motion_policy(MotionPolicy::Instant);
    let row0 = path(&[1, 0]);
    let row1 = path(&[1, 1]);
    let row2 = path(&[1, 2]);
    let row0_flyout_low = path(&[1, 0, 1, 2]);

    laid(&mut screen, stacked_left_submenu_tree(), &[]);

    // 1. Hover Row 0 near its center-right (x=280, y=14) -> Row 0 flyout opens on Left (x=80..200, y=0..96).
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), Vec2::new(280.0, 14.0), Time::ZERO);
    assert!(screen.popup_open(&row0), "hovering Row 0 opens Row 0 flyout");
    assert!(!screen.popup_open(&row1));
    assert!(!screen.popup_open(&row2));

    // 2. Move diagonally down-left through Row 1 (x=245, y=40) and Row 2 (x=215, y=64) toward Row 0's bottom option.
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), Vec2::new(245.0, 40.0), Time::from_nanos(20_000_000));
    assert!(screen.popup_open(&row0), "diagonal traversal across Row 1 must hold Row 0 flyout open");
    assert!(!screen.popup_open(&row1), "Row 1 must not steal hover while pointer is in Row 0's safe triangle");

    hover_screen_at(&mut screen, stacked_left_submenu_tree(), Vec2::new(215.0, 64.0), Time::from_nanos(40_000_000));
    assert!(screen.popup_open(&row0), "continued diagonal traversal across Row 2 must keep Row 0 flyout open");
    assert!(!screen.popup_open(&row2), "Row 2 must not steal hover while pointer is in Row 0's safe triangle");

    // 3. Enter Row 0's bottom flyout option -> stays open and clickable.
    let low_rect = placed(&screen, &row0_flyout_low).rect;
    let low_center = (low_rect.min + low_rect.max) * 0.5;
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), low_center, Time::from_nanos(60_000_000));
    assert!(screen.popup_open(&row0), "arriving inside Row 0 flyout keeps it open");

    // 4. Return to Row 0, then move STRAIGHT VERTICALLY DOWN into Row 1 (same x=280) -> switches immediately!
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), Vec2::new(280.0, 14.0), Time::from_nanos(80_000_000));
    assert!(screen.popup_open(&row0));
    assert!(!screen.popup_open(&row1));

    hover_screen_at(&mut screen, stacked_left_submenu_tree(), Vec2::new(280.0, 42.0), Time::from_nanos(85_000_000));
    assert!(!screen.popup_open(&row0), "straight vertical move down must close Row 0 immediately");
    assert!(screen.popup_open(&row1), "straight vertical move down must open Row 1 immediately without delay");
}

#[test]
fn hover_submenu_aim_corridor_expires_on_stall_breaks_on_retreat_and_closes_immediately_far_away() {
    // Catches an aim-corridor hold that gets stuck forever when the pointer stalls mid-triangle, fails to break when
    // retreating away from the flyout, or delays dismissal when jumping far outside.
    use super::intent::AIM_HOLD_MILLIS;
    use aethereal_actor::Time;

    let mut screen = Screen::new_for_test(400, 260);
    screen.set_motion_policy(MotionPolicy::Instant);
    let row0 = path(&[1, 0]);
    let row1 = path(&[1, 1]);

    laid(&mut screen, stacked_left_submenu_tree(), &[]);

    // Enter Row 0 then move diagonally into Row 1 and stall there.
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), Vec2::new(280.0, 14.0), Time::ZERO);
    let armed = hover_screen_at(&mut screen, stacked_left_submenu_tree(), Vec2::new(245.0, 40.0), Time::ZERO);
    assert!(screen.popup_open(&row0), "Row 0 stays open on diagonal entry into Row 1");
    assert!(!screen.popup_open(&row1));
    let intent_sleep_count =
        sleeps(&armed).into_iter().filter(|tipping| matches!(tipping, Tipping::HoverIntent { .. })).count();
    assert_eq!(intent_sleep_count, 1, "entering aim triangle must schedule one HoverIntent expiry sleep");

    // Advancing below AIM_HOLD_MILLIS keeps Row 0 open.
    let _ = screen.advance_time_millis(AIM_HOLD_MILLIS / 2);
    assert!(screen.popup_open(&row0), "halfway through aim-hold window Row 0 still stays open");
    assert!(!screen.popup_open(&row1));

    // Stalling past AIM_HOLD_MILLIS closes Row 0 and switches cleanly to Row 1.
    let _ = screen.advance_time_millis(AIM_HOLD_MILLIS);
    assert!(!screen.popup_open(&row0), "stalling past AIM_HOLD_MILLIS must close Row 0");
    assert!(screen.popup_open(&row1), "stalling past AIM_HOLD_MILLIS must open the hovered sibling Row 1");

    // Also verify waking the HoverIntent sleep directly expires a fresh diagonal hold cleanly.
    let t_base = Time::from_nanos(2_000_000_000);
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), Vec2::new(280.0, 14.0), t_base);
    let armed_again = hover_screen_at(&mut screen, stacked_left_submenu_tree(), Vec2::new(245.0, 40.0), t_base);
    assert!(screen.popup_open(&row0));
    for tipping in sleeps(&armed_again) {
        wake(&mut screen, tipping);
    }
    assert!(!screen.popup_open(&row0), "firing Tipping::HoverIntent sleep must expire stalled aim corridor");
    assert!(screen.popup_open(&row1), "firing Tipping::HoverIntent sleep must immediately open hovered Row 1");

    // Retreating away from the flyout (> 4px rightward) breaks the aim corridor immediately without waiting.
    let t_retreat = Time::from_nanos(3_000_000_000);
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), Vec2::new(280.0, 14.0), t_retreat);
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), Vec2::new(240.0, 40.0), t_retreat);
    assert!(screen.popup_open(&row0));
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), Vec2::new(255.0, 40.0), t_retreat);
    assert!(!screen.popup_open(&row0), "retreating away from flyout breaks aim corridor immediately");
    assert!(screen.popup_open(&row1), "breaking aim corridor opens hovered sibling immediately");

    // Jumping far outside closes immediately at t = 0 without needing ticks.
    let t_far = Time::from_nanos(4_000_000_000);
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), Vec2::new(280.0, 14.0), t_far);
    assert!(screen.popup_open(&row0));
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), Vec2::new(370.0, 220.0), t_far);
    assert!(!screen.popup_open(&row0), "jumping far outside closes hover submenu immediately");
}

#[test]
fn hover_submenu_safe_triangle_works_for_all_four_sides() {
    // Catches side-specific coordinate bugs across Left, Right, Above, and Below hover popups.
    use crate::widgets::{Row, Trigger};
    use aethereal_actor::Time;

    let build_horizontal_tabs = |side: Side| {
        let make_tab = |index: u32| {
            let panel = Node::new(
                Segment::Place(1),
                Column,
                Style {
                    background: Colour::opaque(0.14, 0.15, 0.18),
                    width: Length::Pixels(180.0),
                    height: Length::Pixels(70.0),
                    ..Style::default()
                },
                vec![Node::new(Segment::Place(0), Button::new(Ev::Click(index + 10)), sized(160.0, 24.0), vec![])],
            );
            let tab_btn = Node::new(Segment::Place(0), Button::new(Ev::Click(index)), sized(80.0, 28.0), vec![]);
            popup(index, Popup::new().trigger(Trigger::Hover).side(side).closing(), tab_btn, vec![panel])
        };
        let top_pad = Node::new(Segment::Place(0), Stack, filled(400.0, 100.0), vec![]);
        let tabs = Node::new(Segment::Place(1), Row, sized(400.0, 28.0), vec![make_tab(0), make_tab(1)]);
        let bottom_pad = Node::new(Segment::Place(2), Stack, filled(400.0, 100.0), vec![]);

        Tree::new(Node::new(Segment::Place(0), Column, sized(400.0, 228.0), vec![top_pad, tabs, bottom_pad]))
    };

    // Side::Below: diagonal down-right across Tab 1 holds Tab 0 open; straight right switches immediately.
    let mut below_screen = Screen::new_for_test(400, 228);
    below_screen.set_motion_policy(MotionPolicy::Instant);
    laid(&mut below_screen, build_horizontal_tabs(Side::Below), &[]);
    let (tab0, tab1) = (path(&[1, 0]), path(&[1, 1]));
    hover_screen_at(&mut below_screen, build_horizontal_tabs(Side::Below), Vec2::new(40.0, 106.0), Time::ZERO);
    assert!(below_screen.popup_open(&tab0));
    hover_screen_at(&mut below_screen, build_horizontal_tabs(Side::Below), Vec2::new(95.0, 122.0), Time::ZERO);
    assert!(below_screen.popup_open(&tab0), "Side::Below diagonal down-right across Tab 1 keeps Tab 0 open");
    assert!(!below_screen.popup_open(&tab1), "Side::Below suppresses sibling Tab 1 inside safe triangle");
    hover_screen_at(&mut below_screen, build_horizontal_tabs(Side::Below), Vec2::new(40.0, 106.0), Time::ZERO);
    hover_screen_at(&mut below_screen, build_horizontal_tabs(Side::Below), Vec2::new(95.0, 106.0), Time::ZERO);
    assert!(!below_screen.popup_open(&tab0), "Side::Below straight horizontal move closes Tab 0 immediately");
    assert!(below_screen.popup_open(&tab1), "Side::Below straight horizontal move opens Tab 1 immediately");

    // Side::Above: diagonal up-right across Tab 1 holds Tab 0 open; straight right switches immediately.
    let mut above_screen = Screen::new_for_test(400, 228);
    above_screen.set_motion_policy(MotionPolicy::Instant);
    laid(&mut above_screen, build_horizontal_tabs(Side::Above), &[]);
    hover_screen_at(&mut above_screen, build_horizontal_tabs(Side::Above), Vec2::new(40.0, 122.0), Time::ZERO);
    assert!(above_screen.popup_open(&tab0));
    hover_screen_at(&mut above_screen, build_horizontal_tabs(Side::Above), Vec2::new(95.0, 106.0), Time::ZERO);
    assert!(above_screen.popup_open(&tab0), "Side::Above diagonal up-right across Tab 1 keeps Tab 0 open");
    assert!(!above_screen.popup_open(&tab1), "Side::Above suppresses sibling Tab 1 inside safe triangle");
    hover_screen_at(&mut above_screen, build_horizontal_tabs(Side::Above), Vec2::new(40.0, 122.0), Time::ZERO);
    hover_screen_at(&mut above_screen, build_horizontal_tabs(Side::Above), Vec2::new(95.0, 122.0), Time::ZERO);
    assert!(!above_screen.popup_open(&tab0), "Side::Above straight horizontal move closes Tab 0 immediately");
    assert!(above_screen.popup_open(&tab1), "Side::Above straight horizontal move opens Tab 1 immediately");

    // Side::Right: stacked rows on left side; diagonal down-right across Row 1 holds Row 0 open.
    let build_right_rows = || {
        let make_row = |index: u32| {
            let flyout = Node::new(
                Segment::Place(1),
                Column,
                Style {
                    background: Colour::opaque(0.14, 0.15, 0.18),
                    width: Length::Pixels(120.0),
                    height: Length::Pixels(96.0),
                    ..Style::default()
                },
                vec![Node::new(Segment::Place(0), Button::new(Ev::Click(index + 20)), sized(100.0, 24.0), vec![])],
            );
            let btn = Node::new(Segment::Place(0), Button::new(Ev::Click(index)), sized(120.0, 28.0), vec![]);
            popup(index, Popup::new().trigger(Trigger::Hover).side(Side::Right).closing(), btn, vec![flyout])
        };
        let rows_col = Node::new(Segment::Place(0), Column, sized(120.0, 220.0), vec![make_row(0), make_row(1)]);
        let canvas = Node::new(Segment::Place(1), Stack, filled(280.0, 220.0), vec![]);
        Tree::new(Node::new(Segment::Place(0), Row, sized(400.0, 220.0), vec![rows_col, canvas]))
    };
    let mut right_screen = Screen::new_for_test(400, 220);
    right_screen.set_motion_policy(MotionPolicy::Instant);
    laid(&mut right_screen, build_right_rows(), &[]);
    let (row0, row1) = (path(&[0, 0]), path(&[0, 1]));
    hover_screen_at(&mut right_screen, build_right_rows(), Vec2::new(40.0, 14.0), Time::ZERO);
    assert!(right_screen.popup_open(&row0));
    hover_screen_at(&mut right_screen, build_right_rows(), Vec2::new(85.0, 42.0), Time::ZERO);
    assert!(right_screen.popup_open(&row0), "Side::Right diagonal down-right across Row 1 keeps Row 0 open");
    assert!(!right_screen.popup_open(&row1), "Side::Right suppresses sibling Row 1 inside safe triangle");
    hover_screen_at(&mut right_screen, build_right_rows(), Vec2::new(40.0, 14.0), Time::ZERO);
    hover_screen_at(&mut right_screen, build_right_rows(), Vec2::new(40.0, 42.0), Time::ZERO);
    assert!(!right_screen.popup_open(&row0), "Side::Right straight vertical move closes Row 0 immediately");
    assert!(right_screen.popup_open(&row1), "Side::Right straight vertical move opens Row 1 immediately");
}

#[test]
fn hover_submenu_content_exit_grace_absorbs_slight_overshoot_and_dismisses_on_expiry_or_far_jump() {
    // Catches tiny trackpad wobbles past the outer edge of open flyout content immediately closing the submenu, while
    // verifying expiry after EXIT_GRACE_MILLIS and immediate dismissal when jumping far outside.
    use super::intent::EXIT_GRACE_MILLIS;
    use aethereal_actor::Time;

    let mut screen = Screen::new_for_test(400, 260);
    screen.set_motion_policy(MotionPolicy::Instant);
    let row0 = path(&[1, 0]);
    let row0_flyout = path(&[1, 0, 1]);

    laid(&mut screen, stacked_left_submenu_tree(), &[]);
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), Vec2::new(280.0, 14.0), Time::ZERO);
    assert!(screen.popup_open(&row0));

    let flyout_rect = placed(&screen, &row0_flyout).rect;
    let inside_flyout = (flyout_rect.min + flyout_rect.max) * 0.5;
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), inside_flyout, Time::ZERO);
    assert!(screen.popup_open(&row0));

    // Wobble 4px past the left edge of the flyout onto the canvas -> held open by exit grace.
    let slight_overshoot = Vec2::new(flyout_rect.min.x - 4.0, inside_flyout.y);
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), slight_overshoot, Time::ZERO);
    assert!(screen.popup_open(&row0), "4px overshoot past content edge stays open during exit grace");

    // Returning inside before EXIT_GRACE_MILLIS recovers seamlessly.
    let _ = screen.advance_time_millis(EXIT_GRACE_MILLIS / 2);
    assert!(screen.popup_open(&row0), "still open before EXIT_GRACE_MILLIS elapses");
    let t_recover = Time::from_nanos((EXIT_GRACE_MILLIS / 2) * 1_000_000);
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), inside_flyout, t_recover);
    assert!(screen.popup_open(&row0));

    // Overshoot again and stall past EXIT_GRACE_MILLIS -> closes cleanly.
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), slight_overshoot, t_recover);
    assert!(screen.popup_open(&row0));
    let _ = screen.advance_time_millis(EXIT_GRACE_MILLIS + 10);
    assert!(!screen.popup_open(&row0), "stalling in exit grace past EXIT_GRACE_MILLIS must close flyout");

    // Jumping > 8px past content edge closes immediately without grace delay.
    let t_jump = Time::from_nanos(1_000_000_000);
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), Vec2::new(280.0, 14.0), t_jump);
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), inside_flyout, t_jump);
    assert!(screen.popup_open(&row0));
    let far_outside = Vec2::new(flyout_rect.min.x - 30.0, inside_flyout.y);
    hover_screen_at(&mut screen, stacked_left_submenu_tree(), far_outside, t_jump);
    assert!(!screen.popup_open(&row0), "jumping 30px outside content must dismiss immediately");
}
