//! A screen's scrolls: the items a list in a scroll builds as it is laid out and scrolled, where it stands as the
//! wheel, its thumb, its keys, a jump, and Tab move it and as its list changes, and where what it holds stands and is
//! cut, read from the trees its view builds, its table, and where its layouts put each widget.

use super::super::input::tests::{Ev, hit, key_down, keys, laid, over, point, press, release, sized};
use super::super::keys::Role;
use super::super::orders::Order;
use super::super::tests::{mono, screen};
use super::super::{Outcome, Screen, Viewport};
use super::MARGIN;
use super::measures::Measures;
use super::window::{Window, Windowing};
use crate::input::{Held, Key, Raises};
use crate::markdown::{Document, Images, Inks, Markdown, Prose};
use crate::pixels::Pixels;
use crate::style::{Border, Distribute, Edges, Gap, Length, Space, Style};
use crate::table::Focus;
use crate::tree::{Element, ItemKey, KeyPath, Node, Segment, Shape, Tree};
use crate::widget::{Anchor, Jump, Keeps, Laid, Span, Stand};
use crate::widgets::{Button, Column, Picture, Scroll};
use aethereal_actor::Level;
use aethereal_data::text;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::text::{Colour, Face, Font};
use aethereal_window::{Over, PointerEvent};

/// How tall each row of the tests' lists is, in pixels, where every row is as tall.
const ROW: f32 = 10.0;

/// How tall the tests' scrolls are, in pixels.
const VIEW: f32 = 100.0;

/// The path of the scroll the tests' lists are in: the first child of the screen's root column.
fn list() -> KeyPath {
    KeyPath::of(&[Segment::Place(0), Segment::Place(0)])
}

/// The path of the list's row keyed `key`.
fn row(key: u64) -> KeyPath {
    list().child(Segment::Item(ItemKey::new(key)))
}

/// A scroll's style: [`VIEW`] pixels tall.
fn tall() -> Style {
    Style { height: Length::Pixels(VIEW), ..Style::default() }
}

/// The view of a screen holding a scroll down, [`VIEW`] pixels tall, over a list of a button for each of `keys`, each
/// [`ROW`] pixels tall, built as the markup's `items` builds it in a scroll: only the rows the screen says can show.
fn listed(screen: &Screen, keys: &[u64]) -> Tree {
    listed_in(screen, keys, (Scroll::down(), tall()), |_| ROW)
}

/// The view of [`listed`], its list in `scroll` styled `style`, the row keyed `key` `length(key)` pixels tall and
/// filled, so it draws.
fn listed_in(screen: &Screen, keys: &[u64], (scroll, style): (Scroll, Style), length: impl Fn(u64) -> f32) -> Tree {
    let mut rows = screen.rows(&list(), &scroll, keys.len(), |at| ItemKey::new(keys[at]));
    for at in rows.places() {
        let key = keys[at];
        let filled = Style {
            height: Length::Pixels(length(key)),
            background: Colour { red: 0.5, green: 0.5, blue: 0.5, alpha: 1.0 },
            ..Style::default()
        };
        rows.push(at, Node::new(Segment::Item(ItemKey::new(key)), Button::new(Ev::Click(1)), filled, vec![]));
    }
    let (lines, built) = rows.finish();
    let scroll = Node::new(Segment::Place(0), scroll.list(lines), style, built);

    Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![scroll]))
}

/// The keys of the rows `tree` built, in order.
fn built(tree: &Tree) -> Vec<ItemKey> {
    let mut shape = Shape::default();
    let Ok(flattened) = tree.flat(&mut shape) else {
        panic!("the list's tree is walked");
    };

    flattened
        .nodes
        .iter()
        .filter_map(|flat| match flat.path.segments() {
            [_, _, Segment::Item(key)] => Some(*key),
            _ => None,
        })
        .collect()
}

/// The keys `0..count`.
fn counted(count: u64) -> Vec<u64> {
    (0..count).collect()
}

/// The item keys of `keys`.
fn items(keys: impl IntoIterator<Item = u64>) -> Vec<ItemKey> {
    keys.into_iter().map(ItemKey::new).collect()
}

/// Builds `tree`, the screen's view, and lays it out, every draw made: what the `Prepare` did, the rows it built, and
/// every order sent.
fn shown(screen: &mut Screen, tree: Tree) -> (Outcome, Vec<ItemKey>, Vec<Order>) {
    let rows = built(&tree);
    let (outcome, orders) = laid(screen, tree, &[]);

    (outcome, rows, orders)
}

/// Builds the screen's view of a list of `keys`, every row [`ROW`] tall, and lays it out.
fn frame(screen: &mut Screen, keys: &[u64]) -> (Outcome, Vec<ItemKey>, Vec<Order>) {
    let tree = listed(screen, keys);

    shown(screen, tree)
}

/// Where the screen's last layout put the widget at `path`.
fn placed(screen: &Screen, path: &KeyPath) -> Laid {
    let Some(laid) = screen.laid(path) else {
        panic!("{path:?} is laid out");
    };

    laid
}

/// Where the top of the list's row keyed `key` stands on the screen.
fn top(screen: &Screen, key: u64) -> f32 {
    placed(screen, &row(key)).rect.min.y
}

/// Where the scroll at `path` stands, as its table keeps it.
fn stand(screen: &Screen, path: &KeyPath) -> Stand {
    screen.table().state::<Scroll>(path).unwrap_or_default().stand
}

/// How far the scroll at `path` slides what it built, in pixels, standing where its table keeps it, as its last layout
/// found it.
fn offset(screen: &Screen, path: &KeyPath) -> f32 {
    let Some(window) = screen.unkept.windows.iter().find(|window| window.path() == path) else {
        panic!("{path:?} was laid out as a scroll");
    };
    let at = window.offset_of(stand(screen, path), Keeps::Offset);

    window.stand_of(at, Keeps::Offset).1
}

/// The wheel turned `down` pixels through the entry `entry`.
fn wheel(screen: &mut Screen, entry: u32, down: f32) {
    point(screen, entry, PointerEvent::Wheel { x: 50.0, y: 50.0, delta_x: 0.0, delta_y: down });
}

/// Whether the rows the screen's last layout put at `keys` fill the scroll's view from its top to its bottom, one
/// after another: a gap, or a view not filled to its end, shows nothing where a row should be.
fn fills(screen: &Screen, keys: &[ItemKey]) -> bool {
    let mut reached = 0.0;
    for key in keys {
        let rect = placed(screen, &list().child(Segment::Item(*key))).rect;
        let gap = rect.min.y > reached + 0.01;
        let in_view = rect.min.y < VIEW;
        let shows_gap = gap && in_view;
        if shows_gap {
            return false;
        }
        reached = rect.max.y.max(reached);
    }

    reached >= VIEW - 0.01
}

#[test]
fn a_list_in_a_scroll_builds_at_most_the_rows_that_can_show_whatever_their_lengths() {
    // Catches a window bounded by the rows' count rather than by the least row, so a mix of lengths builds the whole
    // list or too few to fill the view; a window that leaves a gap where a long row, longer than the view, stands; and
    // a bound read from the row built first, so a short row later on leaves the view part empty.
    let mut screen = screen();
    let lengths = [10.0, 37.0, 250.0, 13.0, 10.0, 64.0, 22.0];
    let length = |key: u64| lengths[usize::try_from(key).unwrap_or(0) % lengths.len()];
    let list_keys = counted(200);
    let scroll = || (Scroll::down(), tall());
    let tree = listed_in(&screen, &list_keys, scroll(), length);
    shown(&mut screen, tree);

    // The least row is 10 pixels, so a view of 100 shows at most eleven rows, and the window two more each way.
    let most = usize::try_from(11 + 2 * MARGIN).unwrap_or(usize::MAX);
    let entry = hit(&screen, &list());
    for turn in 0..80 {
        let tree = listed_in(&screen, &list_keys, scroll(), length);
        let (_, rows, _) = shown(&mut screen, tree);
        assert!(rows.len() <= most, "turn {turn}: {} rows built: {rows:?}", rows.len());
        assert!(fills(&screen, &rows), "turn {turn}: the view is filled: {rows:?}");
        wheel(&mut screen, entry, 30.0);
    }
}

#[test]
fn a_rows_padding_border_and_margins_count_in_its_least_length_and_no_scroll_shows_a_gap() {
    // Catches a least length that leaves out a row's padding, border, or margins, or a wrapper's padding within it, so
    // the window builds more rows than can show; and one that counts more than every row is sure to take, a side twice
    // or a margin that is not there, so a run of the shortest rows leaves the view part empty at some scroll.
    let mut screen = screen();
    let spaced = |top: f32, bottom: f32| Edges {
        top: Space::Pixels(top),
        bottom: Space::Pixels(bottom),
        ..Edges::all(Space::Pixels(5.0))
    };
    let lengths = [2.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0, 40.0, 2.0, 7.0, 130.0];
    let length = |key: u64| lengths[usize::try_from(key).unwrap_or(0) % lengths.len()];
    let list_keys = counted(300);
    let view = |screen: &Screen| {
        let scroll = Scroll::down();
        let mut rows = screen.rows(&list(), &scroll, list_keys.len(), |at| ItemKey::new(list_keys[at]));
        for at in rows.places() {
            let key = list_keys[at];
            let filled = Style { height: Length::Pixels(length(key)), ..Style::default() };
            let inner = Node::new(Segment::Place(0), Column, filled, vec![]);
            let wrapper = Node::new(
                Segment::Place(0),
                Column,
                Style { padding: spaced(1.0, 1.0), ..Style::default() },
                vec![inner],
            );
            let style = Style {
                padding: spaced(3.0, 1.0),
                border: Border { width: 1.0, colour: Colour::CLEAR },
                margin: Edges { top: Length::Pixels(2.0), bottom: Length::Pixels(1.0), ..Edges::all(Length::Auto) },
                ..Style::default()
            };
            rows.push(at, Node::new(Segment::Item(ItemKey::new(key)), Column, style, vec![wrapper]));
        }
        let (lines, built) = rows.finish();
        let style = Style { gap: Gap { rows: Space::Pixels(1.0), columns: Space::Pixels(0.0) }, ..tall() };
        let scroll = Node::new(Segment::Place(0), scroll.list(lines), style, built);

        Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![scroll]))
    };
    let tree = view(&screen);
    shown(&mut screen, tree);
    let tree = view(&screen);
    shown(&mut screen, tree);
    let windowing = screen.unkept.windows.iter().find(|window| *window.path() == list()).map(Window::windowing);

    // The shortest row: 2 pixels, 1 of its wrapper's padding each side, 3 and 1 of its own padding, 1 of border each
    // side, 2 and 1 of margin; 13 in all, and the gap of 1 after it. A view of 100 shows at most ceil(100 / 14) + 1.
    assert_eq!(windowing, Some(Windowing::Bounded { least: 14.0 }));
    let most = usize::try_from(9 + 2 * MARGIN).unwrap_or(usize::MAX);
    let entry = hit(&screen, &list());
    for turn in 0..120 {
        let tree = view(&screen);
        let (_, rows, _) = shown(&mut screen, tree);
        assert!(rows.len() <= most, "turn {turn}: {} rows built: {rows:?}", rows.len());
        // Each row stands 4 pixels past the one before, its margins and the gap between; the first 2 past the start.
        let mut reached = -2.0;
        for key in &rows {
            let rect = placed(&screen, &list().child(Segment::Item(*key))).rect;
            let gap = rect.min.y > reached + 4.0 + 0.01;
            let in_view = rect.min.y < VIEW;
            let shows_gap = gap && in_view;
            assert!(!shows_gap, "turn {turn}: a gap before row {key:?} at {}: {rows:?}", rect.min.y);
            reached = rect.max.y.max(reached);
        }
        assert!(reached >= VIEW - 0.01, "turn {turn}: the rows built reach the view's end: {rows:?}");
        wheel(&mut screen, entry, 9.0);
    }
}

#[test]
fn a_fling_past_the_rows_built_settles_over_passes_with_no_gap() {
    // Catches a fling that stops at the last row built, so the wheel cannot go further than the window in one turn;
    // one that jumps there with nothing built to show; and a list in a scroll that builds every item to reach it.
    let mut screen = screen();
    let list_keys = counted(1000);
    let (_, unlaid, _) = frame(&mut screen, &list_keys);
    let (_, first, _) = frame(&mut screen, &list_keys);

    let entry = hit(&screen, &list());
    wheel(&mut screen, entry, 500.0);
    let fiftieth = Stand::At(Anchor { item: 50, key: Segment::Item(ItemKey::new(50)), into: 0.0 });
    let mut passes = 0;
    loop {
        let settled = stand(&screen, &list()) == fiftieth;
        if settled {
            break;
        }
        let (_, rows, _) = frame(&mut screen, &list_keys);
        assert!(fills(&screen, &rows), "pass {passes}: {rows:?}");
        passes += 1;
        assert!(passes < 10, "the fling settles: {:?}", stand(&screen, &list()));
    }
    frame(&mut screen, &list_keys);

    let shown = 11;
    assert_eq!(unlaid, items([0]), "a list never laid out builds the row it stands at, to measure");
    assert_eq!(first, items(0..u64::from(shown + MARGIN)));
    assert_eq!(top(&screen, 50), 0.0, "the fiftieth row stands at the top, 500 pixels down");
    let fiftieth = placed(&screen, &row(50));
    assert_eq!(fiftieth.clip, Rect2 { min: Vec2::ZERO, max: Vec2::new(192.0, VIEW) }, "cut to the scroll's box");
}

#[test]
fn sliding_past_a_row_moves_the_stand_to_the_next_and_what_shows_stays_put() {
    // Catches a stand kept in pixels from a start that moves as the window does, so the rows jump when the next view
    // builds from the new item; a stand that does not move on past the item it stood in, so the window never follows;
    // and one that does not move back onto the item before as the wheel turns up.
    let mut screen = screen();
    let list_keys = counted(1000);
    frame(&mut screen, &list_keys);
    frame(&mut screen, &list_keys);
    let entry = hit(&screen, &list());

    wheel(&mut screen, entry, 25.0);
    let down = stand(&screen, &list());
    frame(&mut screen, &list_keys);
    let slid = top(&screen, 2);
    frame(&mut screen, &list_keys);
    let rebuilt = top(&screen, 2);
    wheel(&mut screen, entry, -10.0);
    let up = stand(&screen, &list());
    frame(&mut screen, &list_keys);

    assert_eq!(down, Stand::At(Anchor { item: 2, key: Segment::Item(ItemKey::new(2)), into: 5.0 }));
    assert_eq!((slid, rebuilt), (-5.0, -5.0), "the row stays where it showed as the window follows");
    assert_eq!(up, Stand::At(Anchor { item: 1, key: Segment::Item(ItemKey::new(1)), into: 5.0 }));
    assert_eq!(top(&screen, 1), -5.0);
}

#[test]
fn sliding_past_rows_sends_nothing_for_a_row_that_stays_built() {
    // Catches rows laid out from the window's first one, so each row the window moves past moves every row built, in
    // what the scroll holds, and redraws it: the window would cost a rewrite of every row per row scrolled by, where
    // only the shift around them should move. The rows' lengths are not whole pixels, so a row placed by summing the
    // rows before it in another order lands a part of a pixel away, and is drawn anew.
    let mut screen = screen();
    let lengths = [10.3, 17.6, 13.9];
    let length = |key: u64| lengths[usize::try_from(key).unwrap_or(0) % lengths.len()];
    let list_keys = counted(1000);
    let view = |screen: &mut Screen| {
        let tree = listed_in(screen, &list_keys, (Scroll::down(), tall()), length);
        shown(screen, tree)
    };
    view(&mut screen);
    view(&mut screen);
    let entry = hit(&screen, &list());

    let mut rewrites = Vec::new();
    for _ in 0..12 {
        wheel(&mut screen, entry, 35.0);
        let (_, rows, orders) = view(&mut screen);
        assert!(fills(&screen, &rows), "{rows:?}");
        let moved =
            orders.iter().filter(|order| matches!(order, Order::WriteInstances { .. } | Order::MoveText(_))).count();
        rewrites.push(moved);
    }

    assert_eq!(rewrites, vec![1; 12], "each pass rewrites the scroll's bar alone");
}

#[test]
fn an_unchanged_list_at_an_unchanged_stand_lays_nothing_out() {
    // Catches a list whose window is worked out from something that moves every frame, so its tree never compares
    // equal and the screen lays out and sends every frame.
    let mut screen = screen();
    let list_keys = counted(1000);
    frame(&mut screen, &list_keys);
    frame(&mut screen, &list_keys);

    let (outcome, _, orders) = frame(&mut screen, &list_keys);

    assert_eq!(outcome, Outcome::Unchanged);
    assert!(orders.is_empty(), "{orders:?}");
}

#[test]
fn a_scroll_kept_to_its_end_shows_what_is_appended_until_it_is_slid_back() {
    // Catches a console's scrollback or a chat that stays where it stood as rows are appended, so the newest never
    // shows; one that builds its window from where it stood, so the rows appended show a frame late as a gap; one that
    // follows the end after the wheel slid it back, so a person reading what scrolled by is pulled away by each row
    // appended; and one that never keeps to its end again once slid back down to it.
    let mut screen = screen();
    let at_end = |screen: &mut Screen, count: u64| {
        let tree = listed_in(screen, &counted(count), (Scroll::down().keeping_to_end(), tall()), |_| ROW);
        shown(screen, tree).1
    };
    at_end(&mut screen, 20);
    at_end(&mut screen, 20);
    let first = top(&screen, 10);

    let rows = at_end(&mut screen, 40);
    let grown = placed(&screen, &row(39)).rect.max.y;
    let entry = hit(&screen, &list());
    wheel(&mut screen, entry, -50.0);
    at_end(&mut screen, 40);
    let before = top(&screen, 25);
    at_end(&mut screen, 41);
    let slid_back = top(&screen, 25);
    wheel(&mut screen, entry, 1000.0);
    at_end(&mut screen, 41);
    at_end(&mut screen, 42);

    assert_eq!(first, 0.0, "a scroll never laid out starts at its end");
    assert!(rows.contains(&ItemKey::new(39)), "the newest row is built as it is appended: {rows:?}");
    assert_eq!(grown, VIEW, "the newest row stands at the end");
    assert_eq!((before, slid_back), (0.0, 0.0), "slid back, it keeps its row as rows are appended");
    assert!(matches!(stand(&screen, &list()), Stand::End { .. }));
    assert_eq!(placed(&screen, &row(41)).rect.max.y, VIEW, "slid down again, it keeps to its end");
}

#[test]
fn dropping_rows_above_the_stand_keeps_the_same_row_on_screen() {
    // Catches a stand kept by place alone, so dropping the oldest rows, as a chat lets go of its oldest five hundred,
    // shows rows five hundred further on.
    let mut screen = screen();
    let list_keys = counted(1000);
    frame(&mut screen, &list_keys);
    screen.jump(&list(), Jump::Item(700));
    frame(&mut screen, &list_keys);
    frame(&mut screen, &list_keys);
    let entry = hit(&screen, &list());
    wheel(&mut screen, entry, 5.0);
    frame(&mut screen, &list_keys);
    let before = top(&screen, 700);

    let kept: Vec<u64> = (500..1000).collect();
    frame(&mut screen, &kept);

    assert_eq!(before, -5.0);
    assert_eq!(top(&screen, 700), -5.0);
    assert_eq!(
        stand(&screen, &list()),
        Stand::At(Anchor { item: 200, key: Segment::Item(ItemKey::new(700)), into: 5.0 })
    );
}

#[test]
fn a_resize_keeps_the_row_the_view_starts_in_at_its_start() {
    // Catches a stand kept as a pixel offset from the list's start, or a share of it, so a view resized starts at
    // another row.
    let mut screen = screen();
    let list_keys = counted(1000);
    let filling = || (Scroll::down(), Style { height: Length::Share(1.0), ..Style::default() });
    let view = |screen: &mut Screen| {
        let tree = listed_in(screen, &list_keys, filling(), |key| {
            if key % 2 == 0 {
                ROW
            } else {
                2.0 * ROW
            }
        });
        shown(screen, tree);
    };
    view(&mut screen);
    view(&mut screen);
    let entry = hit(&screen, &list());
    wheel(&mut screen, entry, 35.0);
    view(&mut screen);
    let before = top(&screen, 2);

    let _ = screen.resize(Viewport::window(200, 60, 1.0));
    view(&mut screen);
    view(&mut screen);

    assert_eq!(before, -5.0);
    assert_eq!(top(&screen, 2), -5.0);
    assert_eq!(placed(&screen, &list()).content.max.y, 60.0);
}

#[test]
fn a_scroll_that_fails_a_condition_builds_every_item_and_says_so_once() {
    // Catches a window built for a list whose rows the scroll spreads by all of them, so the rows it did not build
    // would move those it did; rows that never stop being built a window of; and a warning logged every frame.
    let mut screen = screen();
    let list_keys = counted(40);
    let spread = || (Scroll::down(), Style { justify_content: Distribute::SpaceBetween, ..tall() });
    let tree = listed_in(&screen, &list_keys, spread(), |_| ROW);
    let (_, _, first) = shown(&mut screen, tree);
    let tree = listed_in(&screen, &list_keys, spread(), |_| ROW);
    let (_, every, second) = shown(&mut screen, tree);

    let warned = |orders: &[Order]| orders.iter().filter(|order| matches!(order, Order::Log(Level::Warn, _))).count();
    assert_eq!(every, items(0..40));
    assert_eq!((warned(&first), warned(&second)), (1, 0));
}

#[test]
fn a_list_in_a_plain_child_of_a_scroll_is_built_whole_and_said_so_once() {
    // Catches a list held by a column inside a scroll, which the scroll does not window, left silent, so a chat written
    // that way builds every message each frame unseen.
    let mut screen = screen();
    let nested = || {
        let rows = (0..30).map(|key| Node::new(Segment::Item(ItemKey::new(key)), Column, sized(10.0, ROW), vec![]));
        let column = Node::new(Segment::Place(0), Column, Style::default(), rows.collect());
        let scroll = Node::new(Segment::Place(0), Scroll::down(), tall(), vec![column]);
        Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![scroll]))
    };
    let (_, first) = laid(&mut screen, nested(), &[]);
    let (_, second) = laid(&mut screen, nested(), &[]);

    let warned = |orders: &[Order]| orders.iter().filter(|order| matches!(order, Order::Log(Level::Warn, _))).count();
    assert_eq!((warned(&first), warned(&second)), (1, 0));
}

#[test]
fn the_thumb_dragged_goes_to_the_item_at_its_share_and_to_the_end_past_it() {
    // Catches a windowed scroll's thumb read as pixels of the rows built, so a drag moves through only the window; a
    // drag that stops at the scroll's edge rather than following the press past it, so the end is never reached; and
    // a drag that goes on after the release.
    let mut screen = screen();
    let list_keys = counted(1000);
    frame(&mut screen, &list_keys);
    frame(&mut screen, &list_keys);
    let entry = hit(&screen, &list());

    // The bar is painted in the 8 pixels at the right (14px hit strip); its thumb, 28 pixels at least, has 72 pixels to travel.
    press(&mut screen, entry, 196.0, 14.0);
    point(&mut screen, entry, PointerEvent::PointerMoved { x: 196.0, y: 50.0 });
    let halfway = stand(&screen, &list());
    point(&mut screen, entry, PointerEvent::PointerMoved { x: 500.0, y: 400.0 });
    release(&mut screen, entry, 500.0, 400.0, Over::Nothing);
    point(&mut screen, entry, PointerEvent::PointerMoved { x: 196.0, y: 20.0 });
    let after = stand(&screen, &list());
    frame(&mut screen, &list_keys);
    frame(&mut screen, &list_keys);

    assert!(matches!(halfway, Stand::Share(share) if (share - 0.495).abs() < 0.001), "{halfway:?}");
    assert!(matches!(after, Stand::End { .. }), "the release ends the drag: {after:?}");
    assert_eq!(placed(&screen, &row(999)).rect.max.y, VIEW);
}

#[test]
fn a_list_that_shrinks_past_where_its_scroll_stands_shows_its_last_rows() {
    // Catches a stand left past the end when the list shrinks, which shows an empty box until the wheel is turned back
    // the whole way.
    let mut screen = screen();
    frame(&mut screen, &counted(1000));
    screen.jump(&list(), Jump::End);
    frame(&mut screen, &counted(1000));
    frame(&mut screen, &counted(1000));

    frame(&mut screen, &counted(20));
    let (_, shrunk, _) = frame(&mut screen, &counted(20));

    assert!(fills(&screen, &shrunk), "{shrunk:?}");
    assert_eq!(placed(&screen, &row(19)).rect.max.y, VIEW);
}

#[test]
fn tab_into_a_row_past_the_box_slides_the_scroll_to_show_it() {
    // Catches Tab that moves focus to a row out of view and leaves it there, so the focused row cannot be seen; a
    // scroll slid so the row shows at the top rather than just inside its edge; and a list that builds no row past
    // what it shows, so Tab leaves the list rather than reaching the next row.
    let mut screen = screen();
    let list_keys = counted(1000);
    frame(&mut screen, &list_keys);
    frame(&mut screen, &list_keys);
    let entry = hit(&screen, &row(9));
    press(&mut screen, entry, 5.0, 95.0);
    release(&mut screen, entry, 5.0, 95.0, Over::Nothing);
    frame(&mut screen, &list_keys);

    let declared = keys(&screen, Role::Screen);
    key_down(&mut screen, declared, "Tab", "Tab");
    frame(&mut screen, &list_keys);

    assert_eq!(screen.table().focus(), &Focus::On(row(10)));
    assert_eq!(placed(&screen, &row(10)).rect.max.y, VIEW);
}

#[test]
fn page_down_around_a_focused_row_slides_its_scroll_and_the_row_keeps_focus_out_of_view() {
    // Catches Page Down not declared or not handed on from a focused row to the scroll around it, so it does nothing
    // until the scroll itself is clicked; and a focused row dropped from the list once it scrolls out of the window,
    // which takes its focus, so the next Page Down goes nowhere. A page reaches past the rows built, so it settles over
    // two passes.
    let mut screen = screen();
    let list_keys = counted(1000);
    frame(&mut screen, &list_keys);
    frame(&mut screen, &list_keys);
    let entry = hit(&screen, &row(2));
    press(&mut screen, entry, 5.0, 25.0);
    release(&mut screen, entry, 5.0, 25.0, Over::Nothing);
    frame(&mut screen, &list_keys);

    let declared = keys(&screen, Role::Screen);
    key_down(&mut screen, declared, "PageDown", "PageDown");
    frame(&mut screen, &list_keys);
    let (_, paged, _) = frame(&mut screen, &list_keys);
    let declared = keys(&screen, Role::Screen);
    key_down(&mut screen, declared, "PageDown", "PageDown");
    frame(&mut screen, &list_keys);
    let (_, twice, _) = frame(&mut screen, &list_keys);

    assert_eq!(top(&screen, 20), 0.0, "two pages down");
    assert_eq!(screen.table().focus(), &Focus::On(row(2)));
    assert_eq!(paged.first(), Some(&ItemKey::new(2)), "the focused row is built ahead of the window: {paged:?}");
    assert_eq!(twice.first(), Some(&ItemKey::new(2)), "{twice:?}");
}

/// A screen's view of an outer scroll 100 pixels tall over an inner scroll 50 pixels tall, holding ten rows of 10
/// pixels, and a column 200 pixels tall below it.
fn nested() -> Tree {
    let tall = |height: f32| Style { height: Length::Pixels(height), ..Style::default() };
    let rows = (0..10).map(|at| Node::new(Segment::Place(at), Column, tall(ROW), vec![])).collect();
    let inner = Node::new(Segment::Place(0), Scroll::down(), tall(50.0), rows);
    let below = Node::new(Segment::Place(1), Column, sized(40.0, 200.0), vec![]);
    let outer = Node::new(Segment::Place(0), Scroll::down(), tall(VIEW), vec![inner, below]);

    Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![outer]))
}

#[test]
fn the_wheel_slides_the_innermost_scroll_that_can_move_and_passes_outward_at_its_end() {
    // Catches the wheel taken by the outer scroll while the inner one can still move, so a list in a panel cannot be
    // scrolled; one held by the inner scroll at its end, so the panel around it never moves; and the inner scroll
    // left behind on the way back, so turning the wheel up moves the panel before the list.
    let mut screen = screen();
    laid(&mut screen, nested(), &[]);
    let outer = list();
    let inner = outer.child(Segment::Place(0));
    let entry = hit(&screen, &inner);

    let mut seen = Vec::new();
    for down in [30.0, 30.0, 30.0, -10.0] {
        wheel(&mut screen, entry, down);
        seen.push((offset(&screen, &inner), offset(&screen, &outer)));
    }

    assert_eq!(seen, vec![(30.0, 0.0), (50.0, 0.0), (50.0, 30.0), (40.0, 30.0)]);
}

#[test]
fn a_key_handed_to_a_scroll_by_its_path_slides_it_though_it_has_no_focus() {
    // Catches a key handed by path to the focused widget instead, or to nothing, so a console's Page Down moves its
    // line's caret rather than its scrollback.
    let mut screen = screen();
    let list_keys = counted(1000);
    frame(&mut screen, &list_keys);
    frame(&mut screen, &list_keys);

    let page = Key { code: text!("PageDown"), key: text!("PageDown"), repeat: false, held: Held::default() };
    screen.press_key(&list(), &page);
    frame(&mut screen, &list_keys);
    frame(&mut screen, &list_keys);

    assert_eq!(screen.table().focus(), &Focus::Nowhere);
    assert_eq!(top(&screen, 10), 0.0);
}

/// The view of a screen holding a scroll down, [`VIEW`] pixels tall, over a list of `count` replies, each the markdown
/// `reply` built whole, in the monospace font, with no padding of its own, its images' pictures `images`: the replies the
/// screen says can show.
fn replies(screen: &Screen, count: u64, reply: &str, images: &Images) -> Tree {
    let prose = Prose::new(Inks {
        document: Style::default(),
        paragraph: Style { font: Font::Mono, ..Inks::default().paragraph },
        ..Inks::default()
    });
    let blocks = Document::new(reply).blocks();
    let scroll = Scroll::down();
    let mut rows = screen.rows(&list(), &scroll, usize::try_from(count).unwrap_or(0), ItemKey::from);
    for at in rows.places() {
        let markdown = Markdown::<Ev> {
            blocks: blocks.clone(),
            prose: prose.clone(),
            images: images.clone(),
            link: Raises::Nothing,
        };
        let key = Segment::Item(ItemKey::from(at));
        rows.push(at, markdown.node(key, Vec::new()));
    }
    let (lines, built) = rows.finish();
    let scroll = Node::new(Segment::Place(0), scroll.list(lines), tall(), built);

    Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![scroll]))
}

#[test]
fn a_list_of_replies_each_only_a_rule_or_only_an_image_still_windows() {
    let Ok(wide) = Pixels::new(400, 40, vec![0; 400 * 40 * 4]) else {
        panic!("the pixels are four bytes a pixel");
    };
    let pictured = Images::new(vec![(String::from("wide.png"), wide)]);
    // Catches a reply whose blocks hold no line of text measured as sure to take nothing, which leaves the transcript
    // unbounded, so it builds every reply.
    let mono = mono();
    // A line's height is some thousands of font units, which an f32 holds exactly.
    #[allow(clippy::cast_precision_loss)]
    let line = mono.line_metrics().line_height() as f32 * mono.pixels_per_unit(Inks::default().paragraph.font_size);
    let cases = [
        ("---", Images::default(), 9.0),
        ("![a picture](picture.png)", Images::default(), line.ceil()),
        ("![a picture](wide.png)", pictured, Picture::LEAST),
    ];
    for (reply, images, least) in cases {
        let mut screen = screen();
        screen.metrics_read(Face::regular(Font::Mono), mono.clone(), Vec::new());
        for _ in 0..2 {
            let tree = replies(&screen, 1000, reply, &images);
            shown(&mut screen, tree);
        }
        let windowing = screen.unkept.windows.iter().find(|window| *window.path() == list()).map(Window::windowing);

        // A rule is 1 pixel and 4 of margin each side; an image's alt text one line; a picture its least, whatever the
        // width shrinks it to.
        assert_eq!(windowing, Some(Windowing::Bounded { least }), "{reply}");
    }
}

/// How tall a short row of the tests' mixed lists is, in pixels.
const SHORT: f32 = 24.0;

/// How tall a tall row of the tests' mixed lists is, in pixels: four views and more.
const TALL: f32 = 400.0;

/// The view of a screen holding a scroll down, [`VIEW`] pixels tall, keeping as `scroll` says, over a list of `count`
/// rows, the row keyed `key` [`TALL`] where `tall(key)` and [`SHORT`] otherwise.
fn mixed(screen: &Screen, count: u64, scroll: Scroll, tall_at: impl Fn(u64) -> bool) -> Tree {
    listed_in(screen, &counted(count), (scroll, tall()), |key| {
        if tall_at(key) {
            TALL
        } else {
            SHORT
        }
    })
}

/// Builds the screen's view of [`mixed`] and lays it out: what the `Prepare` did, the rows it built, and every order
/// sent.
fn mixed_frame(
    screen: &mut Screen,
    count: u64,
    scroll: Scroll,
    tall_at: impl Fn(u64) -> bool,
) -> (Outcome, Vec<ItemKey>, Vec<Order>) {
    let tree = mixed(screen, count, scroll, tall_at);

    shown(screen, tree)
}

/// Where the scroll's view stands within the whole it holds, as its last layout showed it on its bar.
fn bar(screen: &Screen) -> Span {
    placed(screen, &list()).bar
}

#[test]
fn a_short_mixed_list_s_thumb_keeps_its_length_and_follows_each_pixel_onto_a_tall_row() {
    // Catches a windowed bar by item, whose thumb is five rows' share of the count over the short rows and one row's
    // share over the tall one, so it shrinks five times as the tall row scrolls in; and a bar by pixel that counts the
    // rows it has not built at a guess, so a short list's thumb moves as each is first shown.
    let mut screen = screen();
    let count = 30;
    let tall_at = |key: u64| key == 15;
    let whole = 29.0_f32.mul_add(SHORT, TALL);
    mixed_frame(&mut screen, count, Scroll::down(), tall_at);
    let (_, measuring, _) = mixed_frame(&mut screen, count, Scroll::down(), tall_at);

    let entry = hit(&screen, &list());
    let mut windowed = 0;
    for turn in 0..60_u16 {
        let (_, rows, _) = mixed_frame(&mut screen, count, Scroll::down(), tall_at);
        let Span { start, shown } = bar(&screen);
        let slid = (f32::from(turn) * 20.0).min(whole - VIEW);
        assert!((shown - VIEW / whole).abs() < 1e-5, "turn {turn}: the thumb keeps its length: {shown}");
        assert!(start.mul_add(whole, -slid).abs() < 0.01, "turn {turn}: the thumb stands at {slid} pixels: {start}");
        assert!(fills(&screen, &rows), "turn {turn}: the view is filled: {rows:?}");
        windowed += usize::from(rows.len() < 30);
        wheel(&mut screen, entry, 20.0);
    }

    assert_eq!(measuring.len(), 30, "a short list builds every row once, to measure it");
    assert_eq!(windowed, 60, "measured, it builds only the rows that can show");
}

#[test]
fn a_long_mixed_list_builds_only_what_can_show_and_its_thumb_settles_on_its_pixels() {
    // Catches a bar by item over a long list whose rows' lengths differ, so the thumb jumps sixteen times as long as
    // the view passes from a tall row onto short ones; pixel measures that build or lay out more than the rows that can
    // show; and measures that are lost or recounted as the window moves on, so the thumb never settles on the pixels
    // of the rows it has shown.
    let mut screen = screen();
    let count = 1000;
    let tall_at = |key: u64| key % 10 == 5;
    let whole = 100.0_f32.mul_add(TALL, 900.0 * SHORT);
    mixed_frame(&mut screen, count, Scroll::down(), tall_at);

    // The least row is 24 pixels, so a view of 100 shows at most six rows, and the window two more each way.
    let most = usize::try_from(6 + 2 * MARGIN).unwrap_or(usize::MAX);
    let entry = hit(&screen, &list());
    let mut lengths = Vec::new();
    let mut turns = 0;
    loop {
        let (_, rows, _) = mixed_frame(&mut screen, count, Scroll::down(), tall_at);
        assert!(rows.len() <= most, "turn {turns}: {} rows built: {rows:?}", rows.len());
        assert!(fills(&screen, &rows), "turn {turns}: the view is filled: {rows:?}");
        lengths.push(bar(&screen).shown);
        let ended = screen.laid(&row(count - 1)).is_some_and(|last| last.rect.max.y == VIEW);
        if ended {
            break;
        }
        wheel(&mut screen, entry, 50.0);
        turns += 1;
        assert!(turns < 2000, "the wheel reaches the end: {:?}", stand(&screen, &list()));
    }
    let mut back = Vec::new();
    for _ in 0..100 {
        wheel(&mut screen, entry, -50.0);
        mixed_frame(&mut screen, count, Scroll::down(), tall_at);
        back.push(bar(&screen));
    }

    // Each row not yet shown counts the mean of those shown, which moves as each tall row is first shown: by much
    // less than half while few are, and by less and less as more are.
    let steepest = lengths.windows(2).map(|pair| (pair[1] / pair[0]).max(pair[0] / pair[1])).fold(1.0, f32::max);
    assert!(steepest < 1.5, "the thumb changes length by less than half a frame: {steepest}");
    for (turn, Span { start, shown }) in (1_u16..).zip(back) {
        let slid = f32::from(turn).mul_add(-50.0, whole - VIEW);
        assert!((shown - VIEW / whole).abs() < 1e-6, "back {turn}: every row shown, the thumb is exact: {shown}");
        assert!(start.mul_add(whole, -slid).abs() < 0.5, "back {turn}: the thumb stands at {slid} pixels: {start}");
    }
}

#[test]
fn a_mixed_list_kept_to_its_end_keeps_its_thumb_at_the_end_as_rows_are_appended() {
    // Catches a thumb by pixel that does not reach the track's end while the scroll stands at its end, as the last row
    // is measured short of what it built; and a stand and a thumb that go back and forth between two layouts.
    let mut screen = screen();
    let tall_at = |key: u64| key.is_multiple_of(3);
    let kept = Scroll::down().keeping_to_end();
    mixed_frame(&mut screen, 20, kept.clone(), tall_at);
    for count in 20..40 {
        mixed_frame(&mut screen, count, kept.clone(), tall_at);
        mixed_frame(&mut screen, count, kept.clone(), tall_at);
        let (settled, standing) = (bar(&screen), stand(&screen, &list()));
        let (outcome, _, _) = mixed_frame(&mut screen, count, kept.clone(), tall_at);

        let last = placed(&screen, &row(count - 1)).rect.max.y;
        assert!((settled.start + settled.shown - 1.0).abs() < 1e-5, "{count} rows: the thumb ends the track");
        assert_eq!(last, VIEW, "{count} rows: the newest row stands at the end");
        assert!(matches!(standing, Stand::End { .. }), "{count} rows: {standing:?}");
        assert_eq!((bar(&screen), stand(&screen, &list())), (settled, standing), "{count} rows: it holds still");
        assert_eq!(outcome, Outcome::Unchanged, "{count} rows: an unchanged list at its end lays nothing out");
    }
}

#[test]
fn the_thumb_dragged_over_a_mixed_list_lands_on_the_pixel_at_its_share_and_holds_there() {
    // Catches a drag of the thumb that goes to the item at its share of the count, so it lands short of a tall row
    // and the thumb snaps back to where that item is by pixel; and one that moves again on the layouts after it.
    let mut screen = screen();
    let tall_at = |key: u64| key == 15;
    let whole = 29.0_f32.mul_add(SHORT, TALL);
    for _ in 0..3 {
        mixed_frame(&mut screen, 30, Scroll::down(), tall_at);
    }
    let entry = hit(&screen, &list());

    // The bar is painted in the 8 pixels at the right; its thumb, 28 pixels at least, has 72 pixels to travel.
    // Gripped 14 pixels into it and moved to 50, its start is halfway along that travel.
    press(&mut screen, entry, 196.0, 14.0);
    point(&mut screen, entry, PointerEvent::PointerMoved { x: 196.0, y: 50.0 });
    let share = 0.5 * (1.0 - VIEW / whole);
    let mut landed = Vec::new();
    for _ in 0..3 {
        mixed_frame(&mut screen, 30, Scroll::down(), tall_at);
        landed.push((bar(&screen).start, top(&screen, 15)));
    }
    point(&mut screen, entry, PointerEvent::PointerMoved { x: 196.0, y: 400.0 });
    release(&mut screen, entry, 196.0, 400.0, Over::Nothing);
    mixed_frame(&mut screen, 30, Scroll::down(), tall_at);
    mixed_frame(&mut screen, 30, Scroll::down(), tall_at);

    let into = 15.0_f32.mul_add(-SHORT, share * whole);
    let (start, tall_top) = landed[0];
    assert!((start - share).abs() < 1e-5, "the thumb stands where it was dragged: {start} of {share}");
    assert!((tall_top + into).abs() < 0.01, "the view starts {into} pixels into the tall row: {tall_top}");
    assert!(landed.iter().all(|now| *now == landed[0]), "it holds still: {landed:?}");
    assert_eq!(placed(&screen, &row(29)).rect.max.y, VIEW, "dragged past the end, it shows the last row");
    assert!((bar(&screen).start + bar(&screen).shown - 1.0).abs() < 1e-5);
}

#[test]
fn measures_match_a_plain_sum_through_sets_resizes_and_shifts() {
    // Catches a Fenwick tree whose nodes are summed or updated over the wrong ranges, or left stale as the list grows,
    // shrinks, or moves under its pitches, so a thumb stands at a length other than the pixels before it.
    let oracle = |pitches: &[Option<f32>], place: usize| {
        let measured: Vec<f32> = pitches.iter().flatten().copied().collect();
        let counted = measured.iter().map(|_| 1.0).sum::<f32>();
        let mean = if measured.is_empty() {
            0.0
        } else {
            measured.iter().sum::<f32>() / counted
        };
        pitches[..place].iter().map(|pitch| pitch.unwrap_or(mean)).sum::<f32>()
    };
    let mut measures = Measures::new(200.0, 1.0);
    let mut plain: Vec<Option<f32>> = Vec::new();
    let check = |measures: &Measures, plain: &[Option<f32>], step: &str| {
        for place in 0..=plain.len() {
            let at = u32::try_from(place).unwrap_or(u32::MAX);
            let (real, expected) = (measures.before(at), oracle(plain, place));
            assert!((real - expected).abs() < 0.01, "{step}: before {place}: {real} of {expected}");
        }
        assert_eq!(measures.unmeasured(), plain.iter().any(Option::is_none), "{step}");
        let unmeasured: Vec<u32> = measures.unmeasured_places(measures.len() + 2).collect();
        let none = plain.iter().map(Option::is_none).chain([true, true]);
        let expected: Vec<u32> = none.zip(0..).filter_map(|(none, place)| none.then_some(place)).collect();
        assert_eq!(unmeasured, expected, "{step}: places unmeasured, two past those kept among them");
    };
    measures.resize(37);
    plain.resize(37, None);
    for place in (0..37_u16).step_by(3) {
        let pitch = f32::from(place).mul_add(7.0, 10.0);
        measures.set(u32::from(place), pitch);
        plain[usize::from(place)] = Some(pitch);
    }
    check(&measures, &plain, "set");
    measures.set(3, 5.0);
    plain[3] = Some(5.0);
    check(&measures, &plain, "set again");
    measures.resize(50);
    plain.resize(50, None);
    check(&measures, &plain, "grown");
    measures.shift(4);
    plain.splice(0..0, [None; 4]);
    check(&measures, &plain, "moved on");
    measures.shift(-9);
    plain.drain(..9);
    check(&measures, &plain, "moved back");
    measures.resize(20);
    plain.truncate(20);
    check(&measures, &plain, "shrunk");

    for pixels in [0.0, 17.0, 100.0, 333.0, 10_000.0] {
        let (place, into) = measures.at(pixels);
        let start = measures.before(place);
        let end = measures.before(place + 1);
        let last = place + 1 == measures.len();
        let within = start <= pixels && (pixels < end || last);
        assert!(within, "{pixels} pixels stand in {place}, from {start} to {end}");
        assert!((start + into - pixels.min(end)).abs() < 0.01, "{pixels} pixels: {into} into {place}");
    }
}

/// The path of the column of rows within the scroll, which windows them as a section of it.
fn section() -> KeyPath {
    list().child(Segment::Place(0))
}

/// The view of a screen holding a scroll down, [`VIEW`] pixels tall, over a column of `count` rows, each [`ROW`] tall,
/// built as the markup's `items` builds a list within a scroll's column: only the rows the screen says can show. The
/// rows it built, by key, beside it.
fn sectioned(screen: &Screen, count: u64) -> (Tree, Vec<ItemKey>) {
    let mut rows = screen.rows(&section(), &Column, usize::try_from(count).unwrap_or(0), ItemKey::from);
    let mut keys = Vec::new();
    for at in rows.places() {
        let key = ItemKey::from(at);
        keys.push(key);
        rows.push(at, Node::new(Segment::Item(key), Column, sized(10.0, ROW), vec![]));
    }
    let (lines, built) = rows.finish();
    let column = Node::new(Segment::Place(0), Column, Style::default(), built).with_lines(lines);
    let scroll = Node::new(Segment::Place(0), Scroll::down(), tall(), vec![column]);

    (Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![scroll])), keys)
}

#[test]
fn a_short_section_that_grows_builds_the_new_row_beside_those_that_can_show_and_no_other() {
    // Catches a short list that builds every row again whenever one is added, so the rows scrolled past enter the
    // tree, are measured anew, and leave it on the next frame, every time a reply streams in a block.
    let mut screen = screen();
    for _ in 0..3 {
        let (tree, _) = sectioned(&screen, 30);
        laid(&mut screen, tree, &[]);
    }
    let (tree, windowed) = sectioned(&screen, 30);
    laid(&mut screen, tree, &[]);
    let (tree, grown) = sectioned(&screen, 31);
    laid(&mut screen, tree, &[]);
    let (_, settled) = sectioned(&screen, 31);

    assert!(windowed.len() < 30, "a list of 30 rows, 10 of which show, is windowed: {windowed:?}");
    let mut expected = windowed.clone();
    expected.push(ItemKey::from(30_usize));
    assert_eq!(grown, expected);
    assert_eq!(settled, windowed);
}

#[test]
fn vertical_wheel_scrolls_horizontal_scroll_while_native_horizontal_and_vertical_stay_direct() {
    // Catches standard vertical mouse wheels doing nothing over horizontal-only strips (`Scroll::across()`), native
    // horizontal trackpad gestures being overridden by `delta_y`, or vertical-only scrolls changing behaviour.
    let mut horizontal = screen();
    let strip_children: Vec<Node> =
        (0..10_u64).map(|i| Node::new(Segment::Item(ItemKey::new(i)), Column, sized(40.0, 40.0), vec![])).collect();
    let strip = Node::new(Segment::Place(0), Scroll::across(), sized(VIEW, 50.0), strip_children);
    laid(&mut horizontal, Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![strip])), &[]);
    let entry = hit(&horizontal, &list());

    // Vertical-only wheel (`delta_x == 0.0`) slides a horizontal-only `Scroll`.
    point(&mut horizontal, entry, PointerEvent::Wheel { x: 50.0, y: 25.0, delta_x: 0.0, delta_y: 45.0 });
    assert_eq!(offset(&horizontal, &list()), 45.0);
    point(&mut horizontal, entry, PointerEvent::Wheel { x: 50.0, y: 25.0, delta_x: 0.0, delta_y: -15.0 });
    assert_eq!(offset(&horizontal, &list()), 30.0);

    // Native horizontal wheel (`delta_x != 0.0`) uses `delta_x` directly without applying `delta_y`.
    point(&mut horizontal, entry, PointerEvent::Wheel { x: 50.0, y: 25.0, delta_x: 25.0, delta_y: 80.0 });
    assert_eq!(offset(&horizontal, &list()), 55.0);

    // Vertical-only `Scroll` ignores pure horizontal wheel and stays unaffected on vertical wheel.
    let mut vertical = screen();
    let rows_children: Vec<Node> =
        (0..20_u64).map(|i| Node::new(Segment::Item(ItemKey::new(i)), Column, sized(40.0, ROW), vec![])).collect();
    let vertical_scroll = Node::new(Segment::Place(0), Scroll::down(), sized(50.0, VIEW), rows_children);
    laid(&mut vertical, Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![vertical_scroll])), &[]);
    let v_entry = hit(&vertical, &list());
    point(&mut vertical, v_entry, PointerEvent::Wheel { x: 25.0, y: 50.0, delta_x: 40.0, delta_y: 0.0 });
    assert_eq!(offset(&vertical, &list()), 0.0);
    point(&mut vertical, v_entry, PointerEvent::Wheel { x: 25.0, y: 50.0, delta_x: 0.0, delta_y: 35.0 });
    assert_eq!(offset(&vertical, &list()), 35.0);

    // Horizontal `Scroll` nested inside a vertical `Scroll`: vertical wheel scrolls the outer vertical container
    // first while it has travel, then falls back to the inner horizontal strip once the outer scroll reaches its end.
    let mut nested_screen = screen();
    let inner_children: Vec<Node> =
        (0..8_u64).map(|i| Node::new(Segment::Item(ItemKey::new(i)), Column, sized(40.0, 50.0), vec![])).collect();
    let inner = Node::new(Segment::Place(0), Scroll::across(), sized(VIEW, 60.0), inner_children);
    let tail = Node::new(Segment::Place(1), Column, sized(VIEW, 80.0), vec![]);
    let outer = Node::new(Segment::Place(0), Scroll::down(), sized(VIEW, VIEW), vec![inner, tail]);
    laid(&mut nested_screen, Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![outer])), &[]);
    let outer_path = list();
    let inner_path = outer_path.child(Segment::Place(0));
    let nested_entry = hit(&nested_screen, &inner_path);

    point(&mut nested_screen, nested_entry, PointerEvent::Wheel { x: 25.0, y: 25.0, delta_x: 0.0, delta_y: 40.0 });
    assert_eq!(offset(&nested_screen, &outer_path), 40.0);
    assert_eq!(offset(&nested_screen, &inner_path), 0.0);

    point(&mut nested_screen, nested_entry, PointerEvent::Wheel { x: 25.0, y: 25.0, delta_x: 0.0, delta_y: 30.0 });
    assert_eq!(offset(&nested_screen, &outer_path), 40.0);
    assert_eq!(offset(&nested_screen, &inner_path), 30.0);
}

#[test]
fn scrollbar_modes_control_layout_gutter_and_bar_rendering() {
    use crate::widgets::Scrollbar;
    // Catches Overlay or Hidden still wasting the 8px scrollbar gutter, or Hidden drawing a bar / blocking wheel scroll.
    let make = |mode: Scrollbar, count: u64| {
        let mut s = screen();
        let rows: Vec<Node> =
            (0..count).map(|i| Node::new(Segment::Item(ItemKey::new(i)), Column, sized(200.0, ROW), vec![])).collect();
        let scroll = Node::new(Segment::Place(0), Scroll::down().scrollbar(mode), sized(200.0, VIEW), rows);
        laid(&mut s, Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![scroll])), &[]);
        s
    };

    let reserve_fit = make(Scrollbar::Reserve, 2);
    let overlay_fit = make(Scrollbar::Overlay, 2);
    let hidden_fit = make(Scrollbar::Hidden, 2);

    assert_eq!(placed(&reserve_fit, &list()).content.width(), 192.0, "Reserve keeps 8px gutter");
    assert_eq!(placed(&overlay_fit, &list()).content.width(), 200.0, "Overlay wastes 0px");
    assert_eq!(placed(&hidden_fit, &list()).content.width(), 200.0, "Hidden wastes 0px");

    let overlay_overflow = make(Scrollbar::Overlay, 20);
    let mut hidden_overflow = make(Scrollbar::Hidden, 20);
    assert_eq!(placed(&overlay_overflow, &list()).content.width(), 200.0);

    let has_draws =
        |s: &Screen| s.listing.iter().any(|item| matches!(item, super::super::Listed::Draw(key) if key.path == list()));
    assert!(!has_draws(&overlay_fit), "Overlay draws no bar when content fits");
    assert!(has_draws(&overlay_overflow), "Overlay draws bar when content overflows");
    assert!(!has_draws(&hidden_overflow), "Hidden never draws a scrollbar even when overflowing");

    let entry = hit(&hidden_overflow, &list());
    point(&mut hidden_overflow, entry, PointerEvent::Wheel { x: 25.0, y: 25.0, delta_x: 0.0, delta_y: 40.0 });
    assert_eq!(offset(&hidden_overflow, &list()), 40.0, "wheel scrolling remains active with Scrollbar::Hidden");
}

#[test]
fn scrollbar_widened_hit_strip_grabs_and_drags_outside_painted_8px_bar() {
    // Catches clicks landing in the 14px inward edge/gutter strip (outside the 8px painted track) failing to grab the
    // scrollbar thumb, or hover over that strip failing to highlight and switch to Cursor::Grab without breaking
    // resting Cursor::Default inside the content area.
    use crate::widgets::{Drag, Scrolling};
    use aethereal_render::draw_list::{Entry, Pointer};
    use aethereal_window::Cursor;

    let mut screen = screen();
    let list_keys = counted(500);
    frame(&mut screen, &list_keys);
    frame(&mut screen, &list_keys);
    let entry = hit(&screen, &list());

    // 12px from the right edge (x = 188 on a 200px viewport) is outside the 8px painted track (192..200)
    // but inside the 14px hit strip (186..200).
    point(&mut screen, entry, PointerEvent::PointerMoved { x: 188.0, y: 14.0 });
    let hovered = screen.table().state::<Scroll>(&list()).unwrap_or_default().drag;
    assert_eq!(hovered, Drag::Hover, "moving into 14px hit strip enters hover");

    frame(&mut screen, &list_keys);
    let hit_pointer = screen.listed.get(usize::try_from(entry).unwrap_or(0)).and_then(|listed| match listed {
        Entry::Hit { pointer, .. } => Some(pointer.clone()),
        _ => None,
    });
    assert_eq!(hit_pointer, Some(Pointer::Blocks(Cursor::Grab)), "hovered scrollbar exposes Cursor::Grab");

    // Pressing at x = 188 (12px from right edge) grabs and drags the thumb smoothly past halfway.
    press(&mut screen, entry, 188.0, 14.0);
    point(&mut screen, entry, PointerEvent::PointerMoved { x: 188.0, y: 50.0 });
    let dragged = screen.table().state::<Scroll>(&list()).unwrap_or_default();
    assert!(matches!(dragged, Scrolling { drag: Drag::Thumb { .. }, stand: Stand::Share(share) } if share > 0.45));

    // Releasing inside the hit strip returns to Hover, and moving back into the content area returns to Idle.
    release(&mut screen, entry, 188.0, 50.0, over(entry, 188.0, 50.0));
    assert_eq!(screen.table().state::<Scroll>(&list()).unwrap_or_default().drag, Drag::Hover);
    point(&mut screen, entry, PointerEvent::PointerMoved { x: 120.0, y: 50.0 });
    assert_eq!(screen.table().state::<Scroll>(&list()).unwrap_or_default().drag, Drag::Idle);
    frame(&mut screen, &list_keys);
    let entry_after = hit(&screen, &list());
    let content_pointer =
        screen.listed.get(usize::try_from(entry_after).unwrap_or(0)).and_then(|listed| match listed {
            Entry::Hit { pointer, .. } => Some(pointer.clone()),
            _ => None,
        });
    assert_eq!(content_pointer, Some(Pointer::Blocks(Cursor::Default)), "content area keeps Cursor::Default");
}

#[test]
fn scrollbar_thumb_keeps_at_least_28px_height_on_very_long_content() {
    // Catches LEAST_THUMB shrinking below 28 logical pixels on a 50,000px transcript (5,000 rows x 10px):
    // pressing at y = 26.0 lands inside a 28px thumb (keeping stand at 0.0 with grip = 26.0) rather than jumping.
    use crate::widgets::{Drag, Scrolling};

    let mut screen = screen();
    let list_keys = counted(5_000);
    frame(&mut screen, &list_keys);
    frame(&mut screen, &list_keys);
    let entry = hit(&screen, &list());

    press(&mut screen, entry, 196.0, 26.0);
    let state = screen.table().state::<Scroll>(&list()).unwrap_or_default();
    assert!(
        matches!(state, Scrolling { drag: Drag::Thumb { grip }, stand: Stand::Share(share) } if (grip - 26.0).abs() < 0.01 && share.abs() < 0.001),
        "pressing at y = 26.0 on 50,000px content must grab the >=28px thumb in place without jumping, got {state:?}"
    );
}

#[test]
fn place_set_inline_spill_and_reverse_iteration_preserve_sorted_order() {
    // Catches misordered/duplicate row places, broken ExactSizeIterator/DoubleEndedIterator, or spill bugs.
    let mut set = super::PlaceSet::from_range(10, 14);
    assert!(!set.insert(11), "in-window item must not report newly inserted");
    assert!(set.insert(2), "before-window item must be inserted");
    assert!(!set.insert(2), "duplicate before-window item must be ignored");
    assert!(set.insert(0), "earlier before-window item must sort before existing");
    assert!(set.insert(20), "after-window item must be inserted");
    assert!(set.insert(18), "earlier after-window item must sort before existing");

    let forward = set.iter_places();
    assert_eq!(forward.len(), 8);
    let forward_vec: Vec<usize> = forward.collect();
    assert_eq!(forward_vec, vec![0, 2, 10, 11, 12, 13, 18, 20]);

    let backward_vec: Vec<usize> = set.iter_places().rev().collect();
    assert_eq!(backward_vec, vec![20, 18, 13, 12, 11, 10, 2, 0]);

    // Insert two more before-window items to trigger spill past the 3-slot inline buffer.
    assert!(set.insert(1));
    assert!(set.insert(3));
    set.extend_range(12..=19);

    let spilled_forward: Vec<usize> = set.iter_places().collect();
    let spilled_backward: Vec<usize> = set.iter_places().rev().collect();
    assert_eq!(spilled_forward, vec![0, 1, 2, 3, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20]);
    assert_eq!(spilled_backward, vec![20, 19, 18, 17, 16, 15, 14, 13, 12, 11, 10, 3, 2, 1, 0]);
}

#[test]
fn deferred_jump_applies_on_first_frame_when_scroll_appears() {
    // Catches Screen::jump dropping jumps when the target Scroll is hidden until the next render pass.
    let mut screen = screen();
    let scroll_path = list();
    screen.jump(&scroll_path, Jump::Item(420));
    assert_eq!(
        screen.stood(&scroll_path),
        Stand::Item(420),
        "queued jump must be honored immediately by stood() before the first layout frame"
    );

    let keys = counted(500);
    frame(&mut screen, &keys);
    let state = screen.table().state::<Scroll>(&scroll_path).unwrap_or_default();
    assert!(
        matches!(state.stand, Stand::At(anchor) if anchor.item == 420),
        "queued jump must settle onto item 420 on the very first frame the Scroll appears, got {state:?}"
    );
}

#[test]
fn deferred_reveal_scrolls_offscreen_horizontal_tab_into_view() {
    // Catches Screen::reveal failing to scroll an off-screen tab (e.g. in a horizontal tab strip) into view,
    // including when queued before the tab has been laid out on the current frame.
    let mut screen = screen();
    let scroll_path = KeyPath::of(&[Segment::Place(0)]);
    let tab_path = scroll_path.child(Segment::Place(0)).child(Segment::Place(4));

    let build = || {
        let scroll_style = Style { width: Length::Pixels(200.0), height: Length::Pixels(34.0), ..Style::default() };
        let row_style = Style { height: Length::Pixels(34.0), shrink: 0.0, ..Style::default() };
        let tab_style =
            Style { width: Length::Pixels(100.0), height: Length::Pixels(34.0), shrink: 0.0, ..Style::default() };
        let tabs: Vec<Node> = (0..5).map(|i| Node::new(Segment::Place(i), Column, tab_style.clone(), vec![])).collect();
        let track = Node::new(Segment::Place(0), crate::prelude::Row, row_style, tabs);
        let mut scroller = Scroll::across();
        scroller.keeps = Keeps::Offset;
        Tree::new(Node::new(Segment::Place(0), scroller, scroll_style, vec![track]))
    };

    screen.reveal(&tab_path);
    let _ = screen.prepare(build(), &[]);
    let state = screen.table().state::<Scroll>(&scroll_path).unwrap_or_default();
    let moved_into = match state.stand {
        Stand::At(anchor) => anchor.into,
        _ => 0.0,
    };
    assert!(
        moved_into >= 299.0,
        "revealing tab 4 (x=400..500) inside a 200px horizontal Scroll must scroll >=300px, got {state:?}"
    );
}
