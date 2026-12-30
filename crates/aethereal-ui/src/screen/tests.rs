//! A screen's `Prepare`: when it lays out, and what it sends, read from the orders it returns with each of the
//! renderer's answers handed back as the renderer would make them.

use super::input::tests::{Ev, child, column};
use super::orders::Order;
use super::program::{Made, Program};
use super::*;
use crate::draw::frame_bytes;
use crate::input::Raises;
use crate::markdown::{Document, Images, Markdown, Prose};
use crate::style::{Alignment, Length, SelfAlign, Style};
use crate::tree::{Element, KeyPath, Node, Segment};
use crate::widget::{Arrange, Offer, Stateless, Widget};
use crate::widgets::{Column, Stack, Text};
use aethereal_actor::Answered;
use aethereal_data::{Budget, from_bytes};
use aethereal_data::{Str, text};
use aethereal_render::draw_list::Pointer;
use aethereal_render::font::{Font as FontFile, Metrics};
use aethereal_render::instances::Instanced;
use aethereal_render::pass::Interface;
use aethereal_render::placement::{Placed, PlacementId};
use aethereal_render::text::{Colour, Face, Font, Run, TextMade, TextPlaced};

/// The renderer's own monospace font, whose figures are all one width.
pub(super) const MONO: &[u8] = include_bytes!("../../../aethereal-render/fonts/IBMPlexMono-Regular.ttf");

/// The id the renderer gives under `number`, of whatever it made: an id is its number.
pub(super) fn id<T: Plain>(number: u64) -> T {
    let Ok(id) = from_bytes(&number.to_le_bytes(), &mut Budget::new(8)) else {
        panic!("an id is its number");
    };

    id
}

/// A screen 200 by 100 pixels at a UI scale of 1, whose program is made.
pub(super) fn screen() -> Screen {
    let mut screen = Screen::new(Target::of::<Interface>(Frame::Main(id(0))), Viewport::window(200, 100, 1.0));
    let made = Made { mesh: id(1), program: id(2), fills: id(5), marks: id(6), uniforms: id(3), white: id(4) };
    screen.program = Program::Made(made);

    screen
}

/// A box 20 by 10 logical pixels, filled with `colour`.
fn filled(colour: Colour) -> Style {
    Style { width: Length::Pixels(20.0), height: Length::Pixels(10.0), background: colour, ..Style::default() }
}

/// A tree of a stack over `children`.
fn stack(children: Vec<Node>) -> Tree {
    Tree::new(Node::new(Segment::Place(0), Stack, Style::default(), children))
}

/// A tree of a column holding one text of `text`, in the renderer's monospace font.
fn label(text: &str) -> Tree {
    let style = Style { font: Font::Mono, ..Style::default() };
    let text = Node::new(Segment::Place(0), Text::new(Str::copy_str(text)), style, Vec::new());

    Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![text]))
}

/// The orders of `orders`.
pub(super) fn sent(orders: &Orders) -> Vec<Order> {
    orders.orders().to_vec()
}

/// Every order `orders` holds, and those the screen returns as the renderer answers each ask among them, made, until
/// none is left to answer, the asks answered last first when `backwards`: each made thing numbered from 100 on.
pub(super) fn answered(screen: &mut Screen, orders: &Orders, backwards: bool) -> Vec<Order> {
    let mut every = Vec::new();
    let mut waiting: Vec<Order> = sent(orders);
    let mut number = 100;
    while !waiting.is_empty() {
        let order = if backwards {
            waiting.pop()
        } else {
            Some(waiting.remove(0))
        };
        let Some(order) = order else {
            break;
        };
        number += 1;
        let more = match &order {
            Order::Instances { context, .. } => {
                screen.instanced(Answered::Yes(Instanced::Made(id(number))), context.clone())
            }
            Order::Place(_, context) => screen.placed(Answered::Yes(Placed::Made(id(number))), context.clone()),
            Order::Text(_, context) => screen.text_made(Answered::Yes(TextMade::Made(id(number))), context.clone()),
            Order::PlaceText(_, context) => {
                screen.text_placed(Answered::Yes(TextPlaced::Made(id(number))), context.clone())
            }
            _ => Orders::default(),
        };
        waiting.extend(sent(&more));
        every.push(order);
    }

    every
}

/// The last list among `orders`.
pub(super) fn last_list(orders: &[Order]) -> Option<Vec<Entry>> {
    orders.iter().rev().find_map(|order| match order {
        Order::List(entries) => Some(entries.clone()),
        _ => None,
    })
}

/// The monospace font's metrics, as the renderer hands them.
pub(super) fn mono() -> Metrics {
    let Ok(font) = FontFile::read(MONO) else {
        panic!("the renderer's monospace font reads");
    };

    font.metrics().clone()
}

#[test]
fn an_identical_tree_lays_nothing_out_and_sends_nothing() {
    // Catches a screen that lays out and sends its list every frame, which is the cost the comparison exists to save;
    // and one that compares by something other than value, so a tree rebuilt equal looks new.
    let mut screen = screen();
    let red = Node::new(Segment::Place(0), Stack, filled(Colour::opaque(1.0, 0.0, 0.0)), Vec::new());
    let first = screen.prepare(stack(vec![red]), &[]);
    answered(&mut screen, &first.orders, false);

    let red = Node::new(Segment::Place(0), Stack, filled(Colour::opaque(1.0, 0.0, 0.0)), Vec::new());
    let again = screen.prepare(stack(vec![red]), &[]);

    assert_eq!(first.outcome, Outcome::Laid);
    assert_eq!(again.outcome, Outcome::Unchanged);
    assert!(again.orders.is_empty(), "{:?}", again.orders);
}

#[test]
fn a_font_s_metrics_coming_lays_the_same_tree_out_once_more() {
    // Catches a screen that draws a text before its font's metrics come, at a guessed size; one that asks for a font's
    // metrics again every frame while they are coming; and one that, the metrics come, still skips the tree because it
    // is the same, so the text never shows.
    let mut screen = screen();

    let met = screen.prepare(label("Gold: 10"), &[]);
    let waiting = screen.prepare(label("Gold: 10"), &[]);
    screen.metrics_read(Face::regular(Font::Mono), mono(), Vec::new());
    let read = screen.prepare(label("Gold: 10"), &[]);

    assert_eq!(met.outcome, Outcome::Waiting);
    assert_eq!(sent(&met.orders), vec![Order::Metrics(MetricsAsked { face: Face::regular(Font::Mono) })]);
    assert_eq!(waiting.outcome, Outcome::Unchanged);
    assert!(waiting.orders.is_empty(), "{:?}", waiting.orders);
    assert_eq!(read.outcome, Outcome::Laid);
    let texts = sent(&read.orders).into_iter().filter(|order| matches!(order, Order::Text(..))).count();
    assert_eq!(texts, 1, "the text is made once its font's metrics are in");
}

#[test]
fn a_resize_lays_the_same_tree_out_once_more_and_writes_the_frame_s_size() {
    // Catches a screen that skips the same tree after the window was resized, so its layout is left at the old size;
    // and one whose program goes on turning pixels into clip space by the old frame's size.
    let mut screen = screen();
    let red = Node::new(Segment::Place(0), Stack, filled(Colour::opaque(1.0, 0.0, 0.0)), Vec::new());
    let prepared = screen.prepare(stack(vec![red]), &[]);
    answered(&mut screen, &prepared.orders, false);

    let resized = screen.resize(Viewport::window(400, 300, 1.0));
    let red = Node::new(Segment::Place(0), Stack, filled(Colour::opaque(1.0, 0.0, 0.0)), Vec::new());
    let again = screen.prepare(stack(vec![red]), &[]);

    let frame = Order::WriteUniforms { uniforms: id(3), bytes: frame_bytes(400, 300) };
    assert_eq!(sent(&resized), vec![frame]);
    assert_eq!(again.outcome, Outcome::Laid);
}

#[test]
fn a_changed_text_is_written_and_not_made_anew() {
    // Catches a screen that makes a new text, and releases the old, for every change of what a label says: a text
    // made anew is laid out and its glyphs found again, and is drawn a frame late.
    let mut screen = screen();
    screen.metrics_read(Face::regular(Font::Mono), mono(), Vec::new());
    let prepared = screen.prepare(label("Gold: 10"), &[]);
    answered(&mut screen, &prepared.orders, false);

    let changed = screen.prepare(label("Gold: 12"), &[]);

    let orders = sent(&changed.orders);
    let made = orders.iter().any(|order| matches!(order, Order::Text(..) | Order::Release(_)));
    assert!(!made, "{orders:?}");
    let written = orders.iter().find_map(|order| match order {
        Order::WriteText(write) => Some(write.runs.clone()),
        _ => None,
    });
    assert_eq!(written, Some(vec![Run::new(text!("Gold: 12"), Colour::WHITE)]));
}

#[test]
fn the_list_draws_in_tree_order_whatever_order_the_renderer_answers_in() {
    // Catches a list built in the order the placements came back, so a child answered first draws under one it
    // should cover; and a list sent before every draw in it is made, which drops a draw for a frame.
    let mut screen = screen();
    let under = Node::new(Segment::Place(0), Stack, filled(Colour::opaque(1.0, 0.0, 0.0)), Vec::new());
    let over = Node::new(Segment::Place(1), Stack, filled(Colour::opaque(0.0, 0.0, 1.0)), Vec::new());

    let prepared = screen.prepare(stack(vec![under, over]), &[]);
    let orders = answered(&mut screen, &prepared.orders, true);

    let placed: Vec<(DrawKey, PlacementId)> = screen
        .layers
        .iter()
        .filter_map(|layer| layer.entry().map(|entry| (layer.key().clone(), entry)))
        .map(|(key, entry)| {
            let Entry::Draw { placement, .. } = entry else {
                panic!("a layer is drawn");
            };
            (key, placement)
        })
        .collect();
    let of = |segment| {
        let path = KeyPath::of(&[Segment::Place(0), segment]);
        placed.iter().find(|(key, _)| key.path == path).map(|(_, placement)| *placement)
    };
    let (Some(under), Some(over)) = (of(Segment::Place(0)), of(Segment::Place(1))) else {
        panic!("both children are placed: {placed:?}");
    };
    let lists = orders.iter().filter(|order| matches!(order, Order::List(_))).count();
    assert_eq!(lists, 1, "the list is sent once, when every draw is made");
    let draw = |placement| Entry::Draw { placement, pointer: Pointer::Ignores };
    let drawn: Vec<Entry> = last_list(&orders)
        .unwrap_or_default()
        .into_iter()
        .filter(|entry| matches!(entry, Entry::Draw { .. }))
        .collect();
    assert_eq!(drawn, vec![draw(under), draw(over)]);
}

#[test]
fn a_draw_that_goes_is_released_only_once_a_list_without_it_is_sent() {
    // Catches a draw released as the tree that drops it is laid out, while the list the renderer draws by still names
    // it until the draws that replace it are made: the rows of a scroll that slides a page, or a label shown in place of
    // another, draw nothing for a frame or more.
    let mut screen = screen();
    screen.metrics_read(Face::regular(Font::Mono), mono(), Vec::new());
    let at = |place: u32, text: &str| {
        let style = Style { font: Font::Mono, ..Style::default() };
        let label = Node::new(Segment::Place(place), Text::new(Str::copy_str(text)), style, Vec::new());
        Tree::new(Node::new(Segment::Place(0), Column, Style::default(), vec![label]))
    };
    let first = screen.prepare(at(0, "Gold"), &[]);
    answered(&mut screen, &first.orders, false);

    let second = screen.prepare(at(1, "Silver"), &[]);
    let released_early = sent(&second.orders).iter().any(|order| matches!(order, Order::Release(_)));
    let orders = answered(&mut screen, &second.orders, false);

    assert!(!released_early, "the old label was released before its replacement was made: {:?}", second.orders);
    let placed = orders.iter().position(|order| matches!(order, Order::PlaceText(..)));
    let released = orders.iter().position(|order| matches!(order, Order::Release(_)));
    let after = matches!((placed, released), (Some(placed), Some(released)) if placed < released);
    assert!(after, "the old label is released once its replacement is placed and listed: {orders:?}");
}

/// A swatch: as tall as `tall`, filled with `colour`, which layout does not read.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Swatch {
    tall: f32,
    colour: Colour,
}

impl Widget for Swatch {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn same_layout(&self, other: &Self) -> bool {
        self.tall.to_bits() == other.tall.to_bits()
    }

    fn measure(&self, _: &Style, _: &mut Measuring<'_>, _: Offer) -> Vec2 {
        Vec2::new(0.0, self.tall)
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

#[test]
fn a_change_only_drawing_reads_is_drawn_in_the_boxes_laid_out_before() {
    // Catches a tree that differs only in what a widget draws taken for the same tree, so the swatch keeps its old
    // colour until something else changes.
    let mut screen = screen();
    let swatch =
        |colour| stack(vec![Node::new(Segment::Place(0), Swatch { tall: 10.0, colour }, Style::default(), Vec::new())]);
    let prepared = screen.prepare(swatch(Colour::opaque(1.0, 0.0, 0.0)), &[]);
    answered(&mut screen, &prepared.orders, false);

    let recoloured = screen.prepare(swatch(Colour::opaque(0.0, 0.0, 1.0)), &[]);

    assert_eq!(recoloured.outcome, Outcome::Laid);
    let written = sent(&recoloured.orders).iter().any(|order| matches!(order, Order::WriteInstances { .. }));
    assert!(written, "the new colour is written: {:?}", recoloured.orders);
}

#[test]
fn a_tree_taken_in_after_input_lays_out_as_it_stands() {
    // Catches a tree a screen's methods rebuilt after input kept without being compared with the one laid out, so the
    // next `Prepare`, building the same tree again, hands back the boxes of the tree before it.
    let mut screen = screen();
    let wide = |width: f32| {
        let style = Style { width: Length::Pixels(width), ..filled(Colour::opaque(1.0, 0.0, 0.0)) };
        stack(vec![Node::new(Segment::Place(0), Stack, style, Vec::new())])
    };
    let prepared = screen.prepare(wide(20.0), &[]);
    answered(&mut screen, &prepared.orders, false);

    screen.rebuilt(wide(40.0));
    let _ = screen.prepare(wide(40.0), &[]);

    let path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let placed = screen.laid(&path).map(|laid| laid.rect.width());
    assert_eq!(placed, Some(40.0));
}

#[test]
fn laid_answers_the_box_the_last_layout_gave_a_widget() {
    // Catches a screen that answers the box a widget was given before the last layout, so a view sizing itself by it
    // stays at the window's old size after a resize; one that answers another widget's box; and one that answers a box
    // for a widget no layout placed.
    let mut screen = screen();
    let half = Style { width: Length::Share(0.5), ..filled(Colour::opaque(1.0, 0.0, 0.0)) };
    let tree = || stack(vec![Node::new(Segment::Place(0), Stack, half.clone(), Vec::new())]);
    let path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let unplaced = KeyPath::of(&[Segment::Place(0), Segment::Place(1)]);
    let before = screen.laid(&path);
    let prepared = screen.prepare(tree(), &[]);
    answered(&mut screen, &prepared.orders, false);
    let first = screen.laid(&path).map(|laid| laid.rect.width());

    let _ = screen.resize(Viewport::window(400, 300, 1.0));
    let stale = screen.laid(&path).map(|laid| laid.rect.width());
    let _ = screen.prepare(tree(), &[]);
    let resized = screen.laid(&path).map(|laid| laid.rect.width());

    assert_eq!(before, None, "nothing is laid out before the first layout");
    assert_eq!(first, Some(100.0), "half the 200 pixels across");
    assert_eq!(stale, Some(100.0), "a resize answers the last layout's box until the screen lays out again");
    assert_eq!(resized, Some(200.0), "half the 400 pixels across");
    assert_eq!(screen.laid(&unplaced), None);
}

#[test]
fn a_box_shrunk_to_a_list_or_a_quote_is_as_wide_as_its_text() {
    // Catches an item's or a quote's body that asks for no width of its own, so a box as wide as what it holds, as a
    // chat's bubble is, is as wide as the marker or the bar alone, and the text runs out past its edge.
    let width = |source: &str| {
        let mut screen = screen();
        for font in [Font::Sans, Font::Mono] {
            screen.metrics_read(Face::regular(font), mono(), Vec::new());
        }
        let document = Document::new(source);
        let markdown = Markdown::<Ev> {
            blocks: document.blocks(),
            prose: Prose::default(),
            images: Images::default(),
            link: Raises::Nothing,
        };
        let shrunk = Style { align_self: SelfAlign::Own(Alignment::Start), ..Style::default() };
        let bubble = Node::new(Segment::Place(0), Column, shrunk, vec![markdown.node(Segment::Place(0), Vec::new())]);
        let _ = screen.prepare(column(vec![bubble]), &[]);

        screen.laid(&child(0)).map_or(0.0, |laid| laid.rect.width())
    };

    let text = width("two words");
    assert!(text > 0.0, "the text is measured");
    for source in ["- two words", "> two words"] {
        assert!(width(source) > text, "{source}: {} for a text of {text}", width(source));
    }
}

#[test]
fn ui_scale_multiplies_layout_and_re_lays_out_the_same_tree() {
    // Catches `set_ui_scale` failing to mark the screen stale for an identical tree, failing to multiply layout boxes
    // and `laid.scale` by `viewport.scale * ui_scale`, or losing `ui_scale` across a window resize.
    let mut screen = screen();
    let tree = || stack(vec![Node::new(Segment::Place(0), Stack, filled(Colour::opaque(1.0, 0.0, 0.0)), Vec::new())]);
    let path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);

    let first = screen.prepare(tree(), &[]);
    answered(&mut screen, &first.orders, false);
    assert_eq!(screen.ui_scale(), 1.0);
    assert_eq!(screen.scale(), 1.0);
    assert_eq!(screen.logical_size(), Vec2::new(200.0, 100.0));
    assert_eq!(screen.laid(&path).map(|laid| (laid.rect.size(), laid.scale)), Some((Vec2::new(20.0, 10.0), 1.0)));

    screen.set_ui_scale(2.0);
    let scaled = screen.prepare(tree(), &[]);
    answered(&mut screen, &scaled.orders, false);
    assert_eq!(scaled.outcome, Outcome::Laid);
    assert_eq!(screen.ui_scale(), 2.0);
    assert_eq!(screen.scale(), 2.0);
    assert_eq!(screen.logical_size(), Vec2::new(100.0, 50.0));
    assert_eq!(screen.laid(&path).map(|laid| (laid.rect.size(), laid.scale)), Some((Vec2::new(40.0, 20.0), 2.0)));

    // Setting the same scale again leaves the screen current so no relayout runs.
    screen.set_ui_scale(2.0);
    assert_eq!(screen.prepare(tree(), &[]).outcome, Outcome::Unchanged);

    // Resizing the viewport combines the new viewport scale with the kept `ui_scale`.
    let _ = screen.resize(Viewport::window(200, 100, 1.5));
    let combined = screen.prepare(tree(), &[]);
    assert_eq!(combined.outcome, Outcome::Laid);
    assert_eq!(screen.ui_scale(), 2.0);
    assert_eq!(screen.scale(), 3.0);
    assert_eq!(screen.laid(&path).map(|laid| (laid.rect.size(), laid.scale)), Some((Vec2::new(60.0, 30.0), 3.0)));
}

#[test]
fn set_ui_scale_clamps_bounds_and_ignores_non_finite_values() {
    // Catches zero, negative, or non-finite multipliers corrupting layout dimensions or triggering needless relayouts.
    let mut screen = screen();
    let tree = || stack(vec![Node::new(Segment::Place(0), Stack, filled(Colour::opaque(1.0, 0.0, 0.0)), Vec::new())]);
    let first = screen.prepare(tree(), &[]);
    answered(&mut screen, &first.orders, false);

    screen.set_ui_scale(f32::NAN);
    screen.set_ui_scale(f32::INFINITY);
    screen.set_ui_scale(f32::NEG_INFINITY);
    assert_eq!(screen.ui_scale(), 1.0);
    assert_eq!(screen.prepare(tree(), &[]).outcome, Outcome::Unchanged);

    screen.set_ui_scale(0.05);
    assert_eq!(screen.ui_scale(), MIN_UI_SCALE);

    screen.set_ui_scale(10.0);
    assert_eq!(screen.ui_scale(), MAX_UI_SCALE);
}

#[test]
fn describe_entry_maps_draw_and_hit_entries_to_path_markup_name_bounds_and_str_text() {
    use crate::widgets::Button;
    use aethereal_render::inspect::EntryDescribed;

    let mut screen = screen();
    screen.metrics_read(Face::regular(Font::Sans), mono(), Vec::new());
    let mut btn_style = filled(Colour::opaque(0.2, 0.3, 0.4));
    btn_style.width = Length::Pixels(80.0);
    btn_style.height = Length::Pixels(28.0);
    let label = Node::new(Segment::Place(0), Text::new(Str::copy_str("Inspect Me")), Style::default(), Vec::new());
    let btn = Node::new(Segment::Place(0), Button::new(1_u32), btn_style, vec![label]).with_name("SendBtn");
    let tree = stack(vec![btn]);
    let built = screen.prepare(tree, &[]);
    answered(&mut screen, &built.orders, false);

    let btn_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let hit_entry = screen.hit_entry(&btn_path).expect("Button must have a draw-list hit entry");
    let EntryDescribed::Element(described) = screen.describe_entry(hit_entry) else {
        panic!("Button hit entry must describe an element");
    };
    assert_eq!(described.kind, ElementKind::Control);
    assert_eq!(described.path.as_str(), "0/0");
    assert_eq!(described.name.as_deref(), Some("SendBtn"));
    assert_eq!(described.text.as_str(), "Inspect Me");
    assert!(described.properties.iter().any(|prop| prop.key.as_str() == "size"));
    assert!(described.interactive);
    let visible = described.visible.expect("Button must report visible rect");
    assert!((visible.width() - 80.0).abs() < 0.5);
    assert!((visible.height() - 28.0).abs() < 0.5);

    // Out-of-range entry cleanly returns Unknown.
    assert_eq!(screen.describe_entry(9999), EntryDescribed::Unknown);
}

#[test]
fn collect_descendant_text_bounds_by_unicode_chars_into_str() {
    use crate::widgets::Button;
    use aethereal_render::inspect::EntryDescribed;

    let mut screen = screen();
    screen.metrics_read(Face::regular(Font::Sans), mono(), Vec::new());
    let mut btn_style = filled(Colour::opaque(0.2, 0.3, 0.4));
    btn_style.width = Length::Pixels(120.0);
    btn_style.height = Length::Pixels(28.0);
    let long_utf8: String = "日本語テスト".repeat(25);
    let label = Node::new(Segment::Place(0), Text::new(Str::from_owned(long_utf8)), Style::default(), Vec::new());
    let btn = Node::new(Segment::Place(0), Button::new(1_u32), btn_style, vec![label]);
    let tree = stack(vec![btn]);
    let built = screen.prepare(tree, &[]);
    answered(&mut screen, &built.orders, false);

    let btn_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let hit_entry = screen.hit_entry(&btn_path).expect("Button hit entry");
    let EntryDescribed::Element(described) = screen.describe_entry(hit_entry) else {
        panic!("Button hit entry must describe an element");
    };
    assert!(described.text.ends_with('…'));
    assert_eq!(described.text.chars().count(), 97);
}

#[test]
fn resizing_wrapped_text_rewraps_in_place_without_recreating_text_or_stalling_draw_list() {
    // Catches container resizes destroying and recreating wrapped text layers on every pixel of drag, which stalls
    // Screen::settle behind async CreateText -> PlaceText round-trips.
    let mut screen = screen();
    screen.metrics_read(Face::regular(Font::Sans), mono(), Vec::new());
    let long =
        text!("Smooth continuous resizing must rewrap text layers in place without recreating TextId or PlacementId.");
    let build = |width: f32| {
        let box_style = Style { width: Length::Pixels(width), ..Style::default() };
        let text_style = Style { font_size: 14.0, ..Style::default() };
        stack(vec![Node::new(
            Segment::Place(0),
            Column,
            box_style,
            vec![Node::new(Segment::Place(0), Text::new(long.clone()), text_style, Vec::new())],
        )])
    };

    let first = screen.prepare(build(80.0), &[]);
    assert_eq!(first.outcome, Outcome::Laid);
    let _ = answered(&mut screen, &first.orders, false);

    let mut total_rewraps = 0_usize;
    for step in 1..=20_u16 {
        let width = f32::from(step).mul_add(4.0, 80.0);
        let prepared = screen.prepare(build(width), &[]);
        assert_eq!(prepared.outcome, Outcome::Laid);
        let orders = prepared.orders.orders();
        total_rewraps += orders.iter().filter(|order| matches!(order, Order::RewrapText(_))).count();
        let recreated =
            orders.iter().any(|order| matches!(order, Order::Text(..) | Order::PlaceText(..) | Order::Release(_)));
        assert!(!recreated, "step {step} must not recreate or release text layers during live resize: {orders:?}");
    }
    assert!(
        total_rewraps >= 5,
        "expected multiple in-place RewrapText orders across resize sweep, got {total_rewraps}"
    );
}

#[test]
fn resizing_middle_ellipsis_text_only_emits_rewrap_text_without_write_or_recreate() {
    use crate::widgets::Flow;
    let mut screen = screen();
    screen.metrics_read(Face::regular(Font::Sans), mono(), Vec::new());
    let path = text!("Read workspace/example/src/panels/inspector/tool_group/mod.rs");
    let build = |width: f32| {
        let box_style = Style { width: Length::Pixels(width), ..Style::default() };
        let text_style = Style { font_size: 14.0, text_flow: Flow::MiddleEllipsis, ..Style::default() };
        stack(vec![Node::new(
            Segment::Place(0),
            Column,
            box_style,
            vec![Node::new(Segment::Place(0), Text::new(path.clone()), text_style, Vec::new())],
        )])
    };

    let first = screen.prepare(build(100.0), &[]);
    assert_eq!(first.outcome, Outcome::Laid);
    let _ = answered(&mut screen, &first.orders, false);

    let mut rewraps = 0_usize;
    for step in 1..=15_u16 {
        let width = f32::from(step).mul_add(12.0, 100.0);
        let prepared = screen.prepare(build(width), &[]);
        assert_eq!(prepared.outcome, Outcome::Laid);
        let orders = prepared.orders.orders();
        rewraps += orders.iter().filter(|order| matches!(order, Order::RewrapText(_))).count();
        let mutated_or_recreated = orders.iter().any(|order| {
            matches!(order, Order::WriteText(_) | Order::Text(..) | Order::PlaceText(..) | Order::Release(_))
        });
        assert!(!mutated_or_recreated, "step {step} must only rewrap in place: {orders:?}");
    }
    assert!(rewraps >= 10, "expected RewrapText across resize sweep, got {rewraps}");
}

#[test]
fn ui_scale_align_outline_and_combined_updates_use_update_text_without_recreating_text() {
    use aethereal_render::text::{Align, Colour, Outline};

    let mut screen = screen();
    screen.metrics_read(Face::regular(Font::Sans), mono(), Vec::new());
    let build = |width: f32, content: &str, align: Align, outline: Outline| {
        let box_style = Style { width: Length::Pixels(width), ..Style::default() };
        let text_style = Style { font_size: 14.0, text_align: align, outline, ..Style::default() };
        stack(vec![Node::new(
            Segment::Place(0),
            Column,
            box_style,
            vec![Node::new(Segment::Place(0), Text::new(Str::copy_str(content)), text_style, Vec::new())],
        )])
    };

    let initial = "Initial paragraph wide enough to wrap cleanly inside narrow columns.";
    let first = screen.prepare(build(120.0, initial, Align::Left, Outline::None), &[]);
    assert_eq!(first.outcome, Outcome::Laid);
    let _ = answered(&mut screen, &first.orders, false);
    screen.reset_text_stats();

    // 1. UI scale (zoom) updates text size in place via UpdateText — zero CreateText/Release.
    screen.set_ui_scale(1.25);
    let zoomed = screen.prepare(build(120.0, initial, Align::Left, Outline::None), &[]);
    assert_eq!(zoomed.outcome, Outcome::Laid);
    assert!(zoomed.orders.orders().iter().any(|order| matches!(order, Order::UpdateText(_))));
    assert!(
        !zoomed
            .orders
            .orders()
            .iter()
            .any(|order| matches!(order, Order::Text(..) | Order::PlaceText(..) | Order::Release(_))),
        "UI zoom must not recreate text layers: {:?}",
        zoomed.orders.orders()
    );

    // 2. Alignment + outline change updates in place via UpdateText.
    let restyled =
        screen.prepare(build(120.0, initial, Align::Right, Outline::Of { width: 1.0, colour: Colour::BLACK }), &[]);
    assert_eq!(restyled.outcome, Outcome::Laid);
    assert!(restyled.orders.orders().iter().any(|order| matches!(order, Order::UpdateText(_))));

    // 3. Simultaneous width + text change coalesces into a single UpdateText (no separate RewrapText + WriteText).
    let combined = screen.prepare(
        build(
            220.0,
            "Updated content at a new container width.",
            Align::Right,
            Outline::Of { width: 1.0, colour: Colour::BLACK },
        ),
        &[],
    );
    assert_eq!(combined.outcome, Outcome::Laid);
    let combined_orders = combined.orders.orders();
    assert_eq!(combined_orders.iter().filter(|o| matches!(o, Order::UpdateText(_))).count(), 1);
    assert!(!combined_orders.iter().any(|o| matches!(o, Order::RewrapText(_) | Order::WriteText(_))));

    let stats = screen.text_stats();
    assert_eq!(stats.created, 0, "no text recreations during zoom/restyle/combined updates: {stats:?}");
    assert_eq!(stats.released, 0, "no text releases during zoom/restyle/combined updates: {stats:?}");
    assert_eq!(stats.updated, 3, "expected 3 coalesced UpdateText orders: {stats:?}");
}

#[test]
fn text_stats_tracks_measure_hits_shaped_hits_and_hover_recolor() {
    use aethereal_render::text::Colour;

    let mut screen = screen();
    screen.metrics_read(Face::regular(Font::Sans), mono(), Vec::new());
    let label = text!("Hover and resize telemetry sample text that wraps across widths.");
    let build = |width: f32, colour: Colour| {
        let box_style = Style { width: Length::Pixels(width), ..Style::default() };
        let text_style = Style { font_size: 14.0, colour, ..Style::default() };
        stack(vec![Node::new(
            Segment::Place(0),
            Column,
            box_style,
            vec![Node::new(Segment::Place(0), Text::new(label.clone()), text_style, Vec::new())],
        )])
    };

    let first = screen.prepare(build(120.0, Colour::WHITE), &[]);
    let _ = answered(&mut screen, &first.orders, false);
    assert!(screen.text_stats().measure_misses >= 1);

    // Reset counters, then recolour (hover): must hit measure cache with zero misses and emit WriteText only.
    screen.reset_text_stats();
    let hovered = screen.prepare(build(120.0, Colour::opaque(0.2, 0.7, 1.0)), &[]);
    assert_eq!(hovered.outcome, Outcome::Laid);
    let hover_stats = screen.text_stats();
    assert_eq!(hover_stats.measure_misses, 0, "hover recolor must not re-shape: {hover_stats:?}");
    assert!(hover_stats.measure_hits >= 1, "hover recolor must hit measure cache: {hover_stats:?}");
    assert_eq!(hover_stats.rewritten, 1);
    assert_eq!(hover_stats.created, 0);

    // Resize to a new width: must reuse cached Shaped (shaped_hits >= 1, measure_misses == 0) and emit RewrapText.
    screen.reset_text_stats();
    let resized = screen.prepare(build(180.0, Colour::opaque(0.2, 0.7, 1.0)), &[]);
    assert_eq!(resized.outcome, Outcome::Laid);
    let resize_stats = screen.text_stats();
    assert_eq!(resize_stats.measure_misses, 0, "resize must reuse cached Shaped: {resize_stats:?}");
    assert!(resize_stats.measure_shaped_hits >= 1, "resize must record shaped cache reuse: {resize_stats:?}");
    assert_eq!(resize_stats.rewrapped, 1);
    assert_eq!(resize_stats.created, 0);
}

#[test]
fn screen_teardown_after_large_tree_shrinks_oversized_backing_buffers() {
    // Catches `Screen` retaining peak-water-mark capacities across `layers`, `order`, `listed`, `listing`, and
    // `unkept.placed` after tearing down a large view to an empty screen.
    use crate::tree::ItemKey;
    use aethereal_render::text::Colour;

    let mut screen = screen();
    screen.metrics_read(Face::regular(Font::Sans), mono(), Vec::new());
    let row_style = Style {
        width: Length::Pixels(200.0),
        height: Length::Pixels(1.5),
        background: Colour::opaque(0.2, 0.2, 0.25),
        ..Style::default()
    };
    let rows: Vec<Node> = (0..350_u64)
        .map(|idx| Node::new(Segment::Item(ItemKey::new(idx)), Column, row_style.clone(), Vec::new()))
        .collect();
    let big = stack(rows);
    let mounted = screen.prepare(big, &[]);
    let _ = answered(&mut screen, &mounted.orders, false);
    assert!(screen.order.capacity() > 256);
    assert!(screen.layers.capacity() > 256);

    let tiny = stack(Vec::new());
    let torn_down = screen.prepare(tiny, &[]);
    let _ = answered(&mut screen, &torn_down.orders, false);
    assert!(screen.layers.capacity() <= 256, "layers cap remained {}", screen.layers.capacity());
    assert!(screen.order.capacity() <= 256, "order cap remained {}", screen.order.capacity());
    assert!(screen.listed.capacity() <= 256, "listed cap remained {}", screen.listed.capacity());
    assert!(screen.listing.capacity() <= 256, "listing cap remained {}", screen.listing.capacity());
    assert!(screen.unkept.placed.capacity() <= 256, "placed cap remained {}", screen.unkept.placed.capacity());
}

#[test]
fn describe_entry_and_inspect_propagate_source_span_with_ancestor_fallback() {
    // Catches `SourceSpan` dropped during `describe_entry` or `Screen::inspect`, or unstyled inner `Text` inside a
    // styled `Button` losing its enclosing source location.
    use crate::SourceSpan;
    use crate::widgets::Button;
    use aethereal_render::inspect::EntryDescribed;

    const BTN_SOURCE: SourceSpan = SourceSpan { file: "crates/demo/src/lib.rs", line: 42, style: Some("primary_btn") };

    let mut screen = screen();
    screen.metrics_read(Face::regular(Font::Sans), mono(), Vec::new());
    let mut btn_style = filled(Colour::opaque(0.2, 0.3, 0.4));
    btn_style.width = Length::Pixels(120.0);
    btn_style.height = Length::Pixels(36.0);
    let label = Node::new(Segment::Place(0), Text::new(Str::from_static("Save")), Style::default(), Vec::new());
    let btn = Node::new(Segment::Place(0), Button::new(1_u32), btn_style, vec![label])
        .with_source(&BTN_SOURCE)
        .with_name("save_btn");
    let tree = stack(vec![btn]);
    let built = screen.prepare(tree, &[]);
    answered(&mut screen, &built.orders, false);

    let btn_path = KeyPath::of(&[Segment::Place(0), Segment::Place(0)]);
    let hit_entry = screen.hit_entry(&btn_path).expect("button hit entry");
    let EntryDescribed::Element(described) = screen.describe_entry(hit_entry) else {
        panic!("expected Element description");
    };
    let source = described.source.expect("described button carries SourceLocation");
    assert_eq!(source.file.as_str(), "crates/demo/src/lib.rs");
    assert_eq!(source.line, 42);
    assert_eq!(source.style.as_deref(), Some("primary_btn"));

    let inspected = screen.inspect(&InspectScreen::default());
    let text_node = inspected.nodes.iter().find(|n| n.path.as_str() == "0/0/0").expect("inner text node");
    let inherited = text_node.source.as_ref().expect("inner text inherits button SourceLocation");
    assert_eq!(inherited.file.as_str(), "crates/demo/src/lib.rs");
    assert_eq!(inherited.line, 42);
    assert_eq!(inherited.style.as_deref(), Some("primary_btn"));
}

#[test]
fn view_macro_attaches_source_span_with_file_line_and_style_symbol() {
    use crate::part::Part;
    use crate::prelude::Button;

    fn test_btn_style() -> Style {
        let mut s = filled(Colour::opaque(0.2, 0.3, 0.4));
        s.width = Length::Pixels(100.0);
        s.height = Length::Pixels(32.0);
        s
    }

    struct MacroSpanPart {
        clicks: u32,
    }
    impl MacroSpanPart {
        fn clicked(&mut self) {
            self.clicks += 1;
        }
    }

    crate::part! {
        MacroSpanPart,
        Column {
            Button {
                style: test_btn_style,
                click => self.clicked(),
                Text { "Apply" }
            }
        }
    }

    let screen = screen();
    let root = <MacroSpanPart as Part>::build(
        &MacroSpanPart { clicks: 0 },
        MacroSpanPartProps {},
        Segment::Place(0),
        &[],
        &screen,
        |event| event,
    );
    assert_eq!(root.children().len(), 1);
    let button = &root.children()[0];
    let source = button.source().expect("named+styled part!/view! button carries SourceSpan");
    assert!(source.file.ends_with("crates/aethereal-ui/src/screen/tests.rs"), "file={}", source.file);
    assert!(source.line > 700, "line={}", source.line);
    assert_eq!(source.style, Some("test_btn_style"));
    assert_eq!(button.children().len(), 1);
    assert!(button.children()[0].source().is_none(), "plain unstyled Text leaf carries no redundant SourceSpan");
}
