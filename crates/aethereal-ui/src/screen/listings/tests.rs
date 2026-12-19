//! What a screen lists from what its widgets kept is what a fresh screen lists: each test lays a page out, changes one
//! kind of what drawing reads, lays it out again from what was kept, and compares the draws, their order, their clips,
//! and the hits with those of a screen that kept nothing, holding the same state, laying the changed page out once.

use super::super::input::tests::{Ev, laid};
use super::super::orders::Order;
use super::super::tests::{answered, mono, screen};
use super::super::{DrawKey, Fresh, Outcome, Screen, Slot, Viewport};
use crate::draw::Content;
use crate::style::{Edges, Gap, Length, Space, Style};
use crate::table::Focus;
use crate::tree::{KeyPath, Node, Segment, Tree};
use crate::widget::{Arrange, Draws, Laid, Lines, Quad, Sample, Stateless, Widget};
use crate::widgets::{Button, Column, Row, Scroll, Text};
use aethereal_actor::Answered;
use aethereal_data::{Str, text};
use aethereal_math::Vec2;
use aethereal_render::font::{Font as FontFile, Metrics};
use aethereal_render::instances::{Instanced, InstancesRefused};
use aethereal_render::text::{Colour, Face, Font};

/// A swatch of `colour` filling its box, which lays out as any other swatch does, so a change of colour is drawing
/// alone.
#[derive(Debug, PartialEq)]
struct Swatch {
    colour: Colour,
}

impl Widget for Swatch {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn same_layout(&self, _: &Self) -> bool {
        true
    }

    fn draw(&self, _: &Stateless, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        draws.quad(Quad {
            rect: laid.rect,
            clip: laid.clip,
            colour: self.colour,
            border_width: 0.0,
            border_colour: self.colour,
            radius: 0.0,
            sample: Sample::Solid,
        });
    }
}

const RED: Colour = Colour::opaque(1.0, 0.0, 0.0);
const BLUE: Colour = Colour::opaque(0.0, 0.0, 1.0);

/// What a page is built of, each part one input a test changes.
#[derive(Clone)]
struct Page {
    /// The label at the head of the page, beside its swatch: its length moves the swatch.
    label: &'static str,
    /// The head's swatch's colour.
    swatch: Colour,
    /// The background of the line beneath the head.
    line: Colour,
    /// The head's second swatch.
    second: Second,
    /// The items of a list of fifty the scroll built.
    items: Vec<u32>,
}

impl Page {
    /// The page every test starts from.
    fn first() -> Self {
        Self { label: "Gold", swatch: RED, line: BLUE, second: Second::Absent, items: (0..8).collect() }
    }

    /// Its tree: a column of a row holding the label and its swatch, or two, a line of text over a background, and a
    /// scroll down through the items built of a list of fifty, each a row of a text naming it and a swatch.
    fn tree(&self) -> Tree {
        let mono = Style { font: Font::Mono, ..Style::default() };
        let square = Style { width: Length::Pixels(10.0), height: Length::Pixels(10.0), ..Style::default() };
        let mut head = vec![
            Node::new(Segment::Place(0), Text::new(Str::from_static(self.label)), mono.clone(), Vec::new()),
            Node::new(Segment::Place(1), Swatch { colour: self.swatch }, square.clone(), Vec::new()),
        ];
        if let Second::Of(colour) = self.second {
            head.push(Node::new(Segment::Place(2), Swatch { colour }, square.clone(), Vec::new()));
        }
        let row = Style { gap: Gap { rows: Space::Pixels(4.0), columns: Space::Pixels(4.0) }, ..Style::default() };
        let line = Style { background: self.line, ..mono.clone() };
        let items = self
            .items
            .iter()
            .map(|item| {
                let named = Node::new(Segment::Place(0), Text::new(text!("item {item}")), mono.clone(), Vec::new());
                let swatch = Node::new(Segment::Place(1), Swatch { colour: RED }, square.clone(), Vec::new());
                Node::new(Segment::Item((*item).into()), Row, row.clone(), vec![named, swatch])
            })
            .collect();
        let window = Scroll::down().list(Lines::Window { count: 50, at: self.items.clone() });
        let scrolled = Style { grow: 1.0, padding: Edges::all(Space::Pixels(2.0)), ..Style::default() };
        let whole = Style { width: Length::Share(1.0), height: Length::Share(1.0), ..Style::default() };

        Tree::new(Node::new(
            Segment::Place(0),
            Column,
            whole,
            vec![
                Node::new(Segment::Place(0), Row, row, head),
                Node::new(Segment::Place(1), Text::new(text!("a line")), line, Vec::new()),
                Node::new(Segment::Place(2), window, scrolled, items),
            ],
        ))
    }
}

/// Whether a page's head holds a second swatch, and of what colour.
#[derive(Clone, Copy)]
enum Second {
    Absent,
    Of(Colour),
}

/// The path of the page's scroll.
fn scroll() -> KeyPath {
    KeyPath::of(&[Segment::Place(0), Segment::Place(2)])
}

/// A screen that knows the monospace font's metrics, whose program is made.
fn ready() -> Screen {
    let mut screen = screen();
    screen.metrics_read(Face::regular(Font::Mono), mono(), Vec::new());

    screen
}

/// A screen's draws as they stand: its order, then each layer it keeps, by key.
#[derive(Debug, PartialEq)]
struct Drawing {
    order: Vec<Slot>,
    layers: Vec<(DrawKey, Content)>,
}

/// What `screen` draws.
fn drawing(screen: &Screen) -> Drawing {
    let layers = screen
        .layers
        .iter()
        .filter(|layer| layer.is_active())
        .map(|layer| (layer.key().clone(), layer.content().clone()))
        .collect();

    Drawing { order: screen.order.clone(), layers }
}

/// What a screen that kept nothing draws of `page`, sized and holding the state `screen` holds, its scrolls' windows
/// standing where `screen` placed them in what they hold.
fn fresh(screen: &Screen, page: &Page) -> Drawing {
    let mut fresh = ready();
    let _ = fresh.resize(screen.viewport);
    fresh.table = screen.table.clone();
    fresh.steering = screen.steering;
    fresh.unkept.windows = screen.unkept.windows.clone();
    fresh.unkept.culls = screen.unkept.culls.clone();
    laid(&mut fresh, page.tree(), &[]);

    drawing(&fresh)
}

/// A screen that laid `page` out.
fn after(page: &Page) -> Screen {
    let mut screen = ready();
    laid(&mut screen, page.tree(), &[]);

    screen
}

/// Lays `page` out on `screen` from what it kept, and answers what it draws beside what a fresh screen draws.
fn again(screen: &mut Screen, page: &Page) -> (Drawing, Drawing) {
    laid(screen, page.tree(), &[]);

    (drawing(screen), fresh(screen, page))
}

#[test]
fn a_change_drawing_alone_reads_is_drawn() {
    // Catches a widget whose settings changed only in what layout does not read kept as it was drawn, as the tree's
    // comparison then lays nothing out and only its telling of the redrawn node lets go of what was kept.
    let first = Page::first();
    let mut screen = after(&first);

    let changed = Page { swatch: BLUE, ..first };
    let (kept, fresh) = again(&mut screen, &changed);

    assert_eq!(kept, fresh);
}

#[test]
fn a_change_of_style_is_drawn() {
    // Catches a widget whose style changed kept as it was drawn: a style is read by layout, so only the tree's telling
    // of the node that lays out otherwise lets go of what it kept, though its box stands where it stood.
    let first = Page::first();
    let mut screen = after(&first);

    let changed = Page { line: RED, ..first };
    let (kept, fresh) = again(&mut screen, &changed);

    assert_eq!(kept, fresh);
}

#[test]
fn a_node_added_and_taken_away_is_listed_as_the_tree_stands() {
    // Catches a widget added that lists nothing, or what a widget at its key listed before; and the draws of one taken
    // away kept in the list.
    let first = Page::first();
    let mut screen = after(&first);

    let added = Page { second: Second::Of(BLUE), ..first.clone() };
    let (kept, fresh) = again(&mut screen, &added);
    assert_eq!(kept, fresh, "added");

    let (kept, fresh) = again(&mut screen, &first);
    assert_eq!(kept, fresh, "taken away");
}

#[test]
fn a_node_that_leaves_and_comes_back_before_a_layout_is_drawn_anew() {
    // Catches what a widget kept outliving it, when the tree it left was never laid out: the widget that comes back at
    // its key with other settings drawn as the one that left was.
    let first = Page { second: Second::Of(BLUE), ..Page::first() };
    let mut screen = after(&first);

    let _ = screen.unkept.built(Page { second: Second::Absent, ..first.clone() }.tree());
    let back = Page { second: Second::Of(RED), ..first };
    let (kept, fresh) = again(&mut screen, &back);

    assert_eq!(kept, fresh);
}

#[test]
fn a_box_moved_by_a_change_elsewhere_is_drawn_where_it_stands() {
    // Catches a widget whose own node is unchanged kept as drawn where it stood, when a longer label beside it moved
    // its box: what the comparison tells is not all a drawing reads.
    let first = Page::first();
    let mut screen = after(&first);

    let longer = Page { label: "Gold and silver", ..first };
    let (kept, fresh) = again(&mut screen, &longer);

    assert_eq!(kept, fresh);
}

#[test]
fn a_scroll_slid_by_a_part_of_a_line_and_by_lines_and_back_lists_its_rows_where_they_stand() {
    // Catches what a scroll holds kept as drawn before it slid, by a part of a line, by whole lines, and back to where it
    // was, whose rows then stand where they were drawn first.
    let page = Page::first();
    let mut screen = after(&page);

    for by in [3.5, 28.0, -31.5] {
        let _ = screen.wheel(&scroll(), Vec2::new(0.0, by));
        let (kept, fresh) = again(&mut screen, &page);
        assert_eq!(kept, fresh, "slid by {by}");
    }
}

#[test]
fn rows_entering_and_leaving_a_scroll_s_window_are_listed_as_it_stands() {
    // Catches a row that left the window still listed, one that entered listing what another row at its place drew,
    // and the rows that stayed listed where the rows before them put them.
    let first = Page::first();
    let mut screen = after(&first);
    let _ = screen.wheel(&scroll(), Vec2::new(0.0, 30.0));

    let moved = Page { items: (2..10).collect(), ..first };
    let (kept, fresh) = again(&mut screen, &moved);

    assert_eq!(kept, fresh);
}

#[test]
fn a_resize_lists_every_widget_where_it_now_stands() {
    // Catches a widget kept as drawn at the screen's last size, its box or its clip moved by the screen's.
    let page = Page::first();
    let mut screen = after(&page);

    let _ = screen.resize(Viewport::window(160, 72, 1.0));
    let (kept, fresh) = again(&mut screen, &page);

    assert_eq!(kept, fresh);
}

#[test]
fn another_ui_scale_draws_every_widget_at_it() {
    // Catches a widget kept as drawn at the last UI scale, whose borders, radii, and text sizes the scale multiplies.
    let page = Page::first();
    let mut screen = after(&page);

    let _ = screen.resize(Viewport::window(200, 100, 1.5));
    let (kept, fresh) = again(&mut screen, &page);

    assert_eq!(kept, fresh);
}

#[test]
fn focus_moved_onto_a_widget_draws_its_ring() {
    // Catches a widget kept as drawn when focus came onto it, so the ring that shows its focus never draws.
    let page = Page::first();
    let mut screen = after(&page);

    screen.table.focus_on(Focus::On(scroll()));
    screen.fresh = Fresh::Stale;
    let (kept, fresh) = again(&mut screen, &page);

    assert_eq!(kept, fresh);
}

#[test]
fn a_change_drawn_in_a_layout_that_waited_for_a_font_is_drawn_once_it_comes() {
    // Catches what a layout that met a font whose metrics had not come listed kept, though its draws were never sent:
    // a swatch whose colour changed then, listed as it was drawn and not as its draws stand.
    let style = Style { width: Length::Pixels(10.0), height: Length::Pixels(10.0), ..Style::default() };
    let page = |colour: Colour, labelled: bool| {
        let mut children = vec![Node::new(Segment::Place(0), Swatch { colour }, style.clone(), Vec::new())];
        if labelled {
            let sans = Style { font: Font::Sans, ..Style::default() };
            children.push(Node::new(Segment::Place(1), Text::new(text!("Gold")), sans, Vec::new()));
        }
        Tree::new(Node::new(Segment::Place(0), Column, Style::default(), children))
    };
    let mut kept = ready();
    laid(&mut kept, page(RED, false), &[]);

    let (waited, _) = laid(&mut kept, page(BLUE, true), &[]);
    kept.metrics_read(Face::regular(Font::Sans), sans(), Vec::new());
    laid(&mut kept, page(BLUE, true), &[]);
    let mut fresh = ready();
    fresh.metrics_read(Face::regular(Font::Sans), sans(), Vec::new());
    laid(&mut fresh, page(BLUE, true), &[]);

    assert_eq!(waited, Outcome::Waiting);
    assert_eq!(drawing(&kept), drawing(&fresh));
}

#[test]
fn a_draw_the_renderer_did_not_make_is_asked_for_again_at_the_next_layout() {
    // Catches a widget whose draw the renderer refused listed again as it was, which draws nothing while it reads the
    // same, as no layer of it stands to list.
    let style = Style { width: Length::Pixels(10.0), height: Length::Pixels(10.0), ..Style::default() };
    let page = || {
        let swatch = Node::new(Segment::Place(0), Swatch { colour: RED }, style.clone(), Vec::new());
        Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![swatch]))
    };
    let mut screen = ready();
    let first = screen.prepare(page(), &[]);
    let asked = first.orders.orders().iter().find_map(|order| match order {
        Order::Instances { context, .. } => Some(context.clone()),
        _ => None,
    });
    let Some(asked) = asked else {
        panic!("the swatch's instances are asked for: {:?}", first.orders);
    };
    let refused = Instanced::Refused(InstancesRefused::Capacity { capacity: 0 });
    let _ = screen.instanced(Answered::Yes(refused), asked);

    screen.fresh = Fresh::Stale;
    let again = screen.prepare(page(), &[]);

    let asks_again = again.orders.orders().iter().any(|order| matches!(order, Order::Instances { .. }));
    assert!(asks_again, "the swatch's instances are asked for again: {:?}", again.orders);
}

/// The renderer's own proportional font's metrics, which set a text otherwise than the monospace font's.
fn sans() -> Metrics {
    let Ok(font) = FontFile::read(SANS) else {
        panic!("the renderer's proportional font reads");
    };

    font.metrics().clone()
}

/// The renderer's own proportional font.
const SANS: &[u8] = include_bytes!("../../../../aethereal-render/fonts/IBMPlexSans-Regular.ttf");

#[test]
fn off_screen_widgets_outside_clip_and_margin_stay_unallocated_until_scrolled_in() {
    // Catches off-screen rows in a non-windowed scroll eagerly allocating GPU layers or emitting Draw/Hit slots on
    // first layout before they ever enter the scroll clip plus its half-view prefetch margin.
    let mono = Style { font: Font::Mono, ..Style::default() };
    let row_style = Style { height: Length::Pixels(20.0), ..Style::default() };
    let rows: Vec<Node> = (0..30u32)
        .map(|i| {
            let label = Node::new(Segment::Place(0), Text::new(text!("row {i}")), mono.clone(), Vec::new());
            Node::new(Segment::Item(i.into()), Button::new(Ev::Click(i)), row_style.clone(), vec![label])
        })
        .collect();
    let scrolled = Style { width: Length::Pixels(160.0), height: Length::Pixels(60.0), ..Style::default() };
    let tree = Tree::new(Node::new(Segment::Place(0), Scroll::down(), scrolled, rows));
    let mut screen = ready();
    laid(&mut screen, tree, &[]);

    let row_path = |i: u32| KeyPath::of(&[Segment::Place(0), Segment::Item(i.into())]);
    let label_path = |i: u32| KeyPath::of(&[Segment::Place(0), Segment::Item(i.into()), Segment::Place(0)]);
    let has_draw = |s: &Screen, i: u32| {
        let target = label_path(i);
        s.order.iter().any(|slot| matches!(slot, Slot::Draw(key) if key.path == target))
    };
    let has_hit = |s: &Screen, i: u32| {
        let target = row_path(i);
        s.order.iter().any(|slot| matches!(slot, Slot::Hit { path, .. } if *path == target))
    };

    // Viewport is 60px tall (half-view margin = 30px), so rows 0..=4 (0..100px) overlap 0..90px, while rows 10..30
    // (200..600px) are well outside the clip plus margin and must remain Unallocated.
    for i in 0..3u32 {
        assert!(has_draw(&screen, i), "visible row {i} should list its draw");
        assert!(has_hit(&screen, i), "visible row {i} should list its hit");
    }
    for i in 10..30u32 {
        assert!(!has_draw(&screen, i), "off-screen row {i} should omit its draw");
        assert!(!has_hit(&screen, i), "off-screen row {i} should omit its hit");
        let target = label_path(i);
        let allocated = screen.layers.iter().any(|layer| *layer.key() == DrawKey { path: target.clone(), layer: 0 });
        assert!(!allocated, "never-visible off-screen row {i} must stay unallocated");
    }
}

/// A non-windowed scroll of `count` 20px rows in a 60px viewport (30px half-view margin) for residency FSM tests.
fn scroll_rows(count: u32) -> Tree {
    let mono = Style { font: Font::Mono, ..Style::default() };
    let row_style = Style { height: Length::Pixels(20.0), ..Style::default() };
    let rows: Vec<Node> = (0..count)
        .map(|i| {
            let label = Node::new(Segment::Place(0), Text::new(text!("row {i}")), mono.clone(), Vec::new());
            Node::new(Segment::Item(i.into()), Button::new(Ev::Click(i)), row_style.clone(), vec![label])
        })
        .collect();
    let scrolled = Style { width: Length::Pixels(160.0), height: Length::Pixels(60.0), ..Style::default() };
    Tree::new(Node::new(Segment::Place(0), Scroll::down(), scrolled, rows))
}

/// Answers every GPU order in `orders` on `screen` and returns any dormant-layer sweep contexts armed along the way.
fn answer_sweeps(screen: &mut Screen, orders: &crate::Orders) -> Vec<crate::Tipping> {
    answered(screen, orders, false)
        .into_iter()
        .filter_map(|order| match order {
            Order::Sleep { context: context @ crate::Tipping::DormantLayers { .. }, .. } => Some(context),
            _ => None,
        })
        .collect()
}

#[test]
fn layer_residency_fsm_allocates_lazily_keeps_dormant_warm_and_evicts_on_timer() {
    // Catches regressions in the GPU layer residency FSM:
    // - within-margin scroll emitting anything other than Shift;
    // - first scroll past margin failing to allocate newly visible rows lazily or dropping scrolled-off rows instead
    //   of keeping them Dormant;
    // - scrolling back before DORMANT_TTL failing to reuse warm Dormant layers with zero GPU RPCs;
    // - dormancy timer failing to release expired Dormant layers, or stale Listings cache skipping re-allocation when
    //   a retired row scrolls back in;
    // - removing a widget from the tree leaving its Dormant layer unreleased until the timer fires.
    use crate::screen::layers::{DORMANT_TTL, Layer, Residency};
    use aethereal_actor::{Slept, Time};
    use core::time::Duration;

    let scroll_path = KeyPath::of(&[Segment::Place(0)]);
    let label_path = |i: u32| KeyPath::of(&[Segment::Place(0), Segment::Item(i.into()), Segment::Place(0)]);
    let layer_of = |s: &Screen, i: u32| {
        let key = DrawKey { path: label_path(i), layer: 0 };
        s.layers.iter().find(|layer| *layer.key() == key).map(Layer::residency)
    };
    let has_draw = |s: &Screen, i: u32| {
        let target = label_path(i);
        s.order.iter().any(|slot| matches!(slot, Slot::Draw(key) if key.path == target))
    };

    let t0 = Time::from_nanos(1_000_000_000);
    let mut screen = ready();
    let p0 = screen.prepare_at(scroll_rows(30), &[], t0);
    let _ = answer_sweeps(&mut screen, &p0.orders);
    assert_eq!(layer_of(&screen, 0), Some(Residency::Active));
    assert_eq!(layer_of(&screen, 11), None, "never-visible row 11 starts Unallocated");
    let before = screen.order.clone();

    let _ = screen.wheel(&scroll_path, Vec2::new(0.0, 10.0));
    let p1 = screen.prepare_at(scroll_rows(30), &[], t0);
    let reordered: Vec<usize> =
        before.iter().zip(&screen.order).enumerate().filter_map(|(i, (a, b))| (a != b).then_some(i)).collect();
    assert_eq!(before.len(), screen.order.len());
    assert_eq!(reordered.len(), 1);
    assert!(matches!(screen.order[reordered[0]], Slot::Shift { .. }));
    let any_alloc = p1.orders.orders().iter().any(|order| {
        matches!(order, Order::Instances { .. } | Order::Text { .. } | Order::Place { .. } | Order::Release(_))
    });
    assert!(!any_alloc, "within-margin scroll must not allocate or release any layer");

    let t1 = t0 + Duration::from_secs(1);
    let _ = screen.wheel(&scroll_path, Vec2::new(0.0, 200.0));
    let p2 = screen.prepare_at(scroll_rows(30), &[], t1);
    assert!(p2.orders.orders().iter().any(|order| matches!(order, Order::Text(..))), "newly visible rows allocate");
    assert!(
        !p2.orders.orders().iter().any(|order| matches!(order, Order::Release(_))),
        "scrolled-off rows stay Dormant and are not released immediately"
    );
    let sweeps = answer_sweeps(&mut screen, &p2.orders);
    assert_eq!(sweeps.len(), 1, "entering Dormant arms a sweep timer");
    assert!(has_draw(&screen, 11));
    assert!(!has_draw(&screen, 0));
    assert_eq!(layer_of(&screen, 11), Some(Residency::Active));
    assert_eq!(layer_of(&screen, 0), Some(Residency::Dormant { since: t1 }));

    let t2 = t1 + Duration::from_secs(1);
    let _ = screen.wheel(&scroll_path, Vec2::new(0.0, -200.0));
    let p3 = screen.prepare_at(scroll_rows(30), &[], t2);
    let rpc_on_return = p3.orders.orders().iter().any(|order| {
        matches!(order, Order::Instances { .. } | Order::Text { .. } | Order::Place { .. } | Order::Release(_))
    });
    assert!(!rpc_on_return, "scrolling back to warm Dormant rows must issue zero GPU allocation or release RPCs");
    assert_eq!(layer_of(&screen, 0), Some(Residency::Active));
    assert_eq!(layer_of(&screen, 11), Some(Residency::Dormant { since: t2 }));

    let t3 = t2 + DORMANT_TTL;
    let swept_orders = screen.slept_at(Answered::Yes(Slept), sweeps[0].clone(), t3);
    assert!(
        swept_orders.orders().iter().any(|order| matches!(order, Order::Release(_))),
        "sweep past DORMANT_TTL must release expired dormant layers"
    );
    assert_eq!(layer_of(&screen, 11), None, "expired dormant row 11 returns to Unallocated");
    assert_eq!(layer_of(&screen, 0), Some(Residency::Active), "active row 0 stays allocated");

    let _ = screen.wheel(&scroll_path, Vec2::new(0.0, 200.0));
    let p4 = screen.prepare_at(scroll_rows(30), &[], t3);
    assert!(
        p4.orders.orders().iter().any(|order| matches!(order, Order::Text(..))),
        "evicted row scrolling back in must re-allocate cleanly"
    );
    let _ = answer_sweeps(&mut screen, &p4.orders);
    assert_eq!(layer_of(&screen, 11), Some(Residency::Active));

    let p5 = screen.prepare_at(scroll_rows(1), &[], t3);
    assert!(
        p5.orders.orders().iter().any(|order| matches!(order, Order::Release(_))),
        "removed widgets must release their layers immediately"
    );
}

#[test]
fn rapid_scroll_enforces_max_dormant_layers_lru_cap() {
    // Catches fast scrolling through hundreds of rows within DORMANT_TTL allowing dormant GPU layers to grow past
    // MAX_DORMANT_LAYERS without LRU eviction.
    use crate::screen::layers::MAX_DORMANT_LAYERS;
    use aethereal_actor::Time;
    use core::time::Duration;

    let scroll_path = KeyPath::of(&[Segment::Place(0)]);
    let mut big = ready();
    let total_rows = u32::try_from(MAX_DORMANT_LAYERS + 80).unwrap_or(u32::MAX);
    let mut now = Time::from_nanos(1_000_000_000);
    let init = big.prepare_at(scroll_rows(total_rows), &[], now);
    let _ = answer_sweeps(&mut big, &init.orders);
    for step in 0..80_u32 {
        now = now + Duration::from_millis(10);
        let _ = big.wheel(&scroll_path, Vec2::new(0.0, 100.0));
        let next = big.prepare_at(scroll_rows(total_rows), &[], now);
        let _ = answer_sweeps(&mut big, &next.orders);
        let dormant_count = big.layers.iter().filter(|layer| !layer.is_active()).count();
        assert!(
            dormant_count <= MAX_DORMANT_LAYERS,
            "step {step}: dormant layer count {dormant_count} exceeded MAX_DORMANT_LAYERS ({MAX_DORMANT_LAYERS})"
        );
    }
    let dormant_count = big.layers.iter().filter(|layer| !layer.is_active()).count();
    assert_eq!(dormant_count, MAX_DORMANT_LAYERS, "rapid scroll should fill up to and cap at MAX_DORMANT_LAYERS");
}
