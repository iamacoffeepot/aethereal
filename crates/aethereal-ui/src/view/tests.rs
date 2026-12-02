//! A screen written in markup builds the tree its expansion is written to build: the same tree written by hand, node
//! for node, so a wrong place among siblings, a wrong key, a wrong event variant or its arguments, a composite built
//! wrong, a hidden element counted out of its siblings' places, an optional event left unset, or a list's rows asked
//! wrong, in a `Scroll` or in a program's own primitive that windows its items, fails it. A node the markup names is
//! found in that tree at the path its name gives.

use crate::prelude::*;
use crate::widget::{Arrange, Axis, Draws, Laid, Lines, Stateless, Widget};
use crate::widgets::{Keeps, Text};
use aethereal_actor::{Beginning, Fault, Turn, actor};
use aethereal_data::{Bound, Budget, Plain, from_bytes};
use aethereal_render::frame::Frame;
use aethereal_render::pass::Interface;

/// What a ware is told apart by, and what a drag of one carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.ware_id")]
pub struct WareId(u32);

impl From<WareId> for ItemKey {
    fn from(id: WareId) -> Self {
        Self::from(id.0)
    }
}

/// A ware on sale, in the slot it stands in.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.ware")]
pub struct Ware {
    id: WareId,
    name: String,
    slot: u32,
}

/// A shop: its wares, the one chosen, and the settings its widgets show.
#[derive(Bound)]
#[kind(name = "aether.test.shop")]
pub struct Shop {
    wares: Vec<Ware>,
    chosen: WareId,
    open: bool,
    query: String,
    muted: bool,
    volume: f32,
    tab: u32,
    ui: Screen,
}

/// A program's own scrolling primitive, named apart from `Scroll`: it windows the items markup gives it, as it
/// declares, so its list is built as a `Scroll`'s is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reel {
    lines: Lines,
}

/// A reel through every child it holds: what markup's `Reel { .., … }` leaves it at, its lines set by `items`.
impl Default for Reel {
    fn default() -> Self {
        Self { lines: Lines::Whole }
    }
}

impl Widget for Reel {
    type State = Stateless;

    const WINDOWS: bool = true;

    fn arrange(&self) -> Arrange {
        Arrange::Scroll(Axis::Column)
    }

    fn lines(&self) -> &Lines {
        &self.lines
    }

    fn window(self, lines: Lines) -> Self {
        Self { lines }
    }

    fn draw(&self, _: &Stateless, _: &Style, _: &Laid, _: &mut Draws<'_, '_>) {}
}

aethereal_ui::style! {
    pub panel { padding: 8, gap: 4 }
    pub title: panel { font_size: 24, colour: rgb(232, 217, 160) }
    pub cells { background: "#1c1814" }
}

aethereal_ui::widget! {
    /// A ware's slot: a button labelled with its name.
    pub struct WareSlot { ware: Ware }
    raises click;

    Button { click => click,
        Text { "{ware.name}" }
    }
}

aethereal_ui::view! { Shop, ui,
    Column { style: panel,
        Text { style: title, "Wares: {self.wares.len()}" }
        Grid { style: cells { columns: 3 }, items: self.wares as ware key ware.id,
            WareSlot {
                name: slot,
                ware: ware,
                click => self.select(ware.id),
                drag: ware.id,
                drop => self.place(ware.slot),
                drop_accepted => self.sell(),
                drop_outside => self.discard(),
            }
        }
        Column { show: self.chosen() as ware,
            Text { "{ware.name}" }
        }
        Text { show: self.open, "{{open}}" }
        TextInput { name: query, text: self.query, most_lines: 1, enter: Enter::Submits, change => self.search(), submit => self.buy() }
        Toggle { on: self.muted, change => self.mute() }
        Slider { value: self.volume, min: 0.0, max: 1.0, step: 0.25, change => self.set_volume() }
        Tabs { selected: self.tab, change => self.open_tab(),
            Tab { title: "Wares", Text { "wares" } }
            Tab { title: "Sold", Text { name: sold, "sold" } }
        }
        Scroll { .., items: self.wares as ware key ware.id,
            Text { name: row, "{ware.name}" }
        }
        Reel { .., items: self.wares as ware key ware.id,
            Text { "{ware.name}" }
        }
    }
}

impl Controls for Shop {}

#[aethereal_ui::events]
impl Shop {
    fn chosen(&self) -> Option<&Ware> {
        self.wares.iter().find(|ware| ware.id == self.chosen)
    }

    fn select(&mut self, _: &mut Turn<'_, Self>, ware: WareId) -> Result<(), Fault> {
        self.chosen = ware;
        Ok(())
    }

    fn place(&mut self, _: &mut Turn<'_, Self>, slot: u32, ware: WareId) -> Result<(), Fault> {
        self.wares.iter_mut().filter(|held| held.id == ware).for_each(|held| held.slot = slot);
        Ok(())
    }

    fn sell(&mut self, _: &mut Turn<'_, Self>, ware: WareId) -> Result<(), Fault> {
        self.wares.retain(|held| held.id != ware);
        Ok(())
    }

    fn discard(&mut self, _: &mut Turn<'_, Self>, ware: WareId) -> Result<(), Fault> {
        self.wares.retain(|held| held.id != ware);
        Ok(())
    }

    fn search(&mut self, _: &mut Turn<'_, Self>, query: String) -> Result<(), Fault> {
        self.query = query;
        Ok(())
    }

    fn buy(&mut self, _: &mut Turn<'_, Self>, query: String) -> Result<(), Fault> {
        self.query = query;
        self.open = true;
        Ok(())
    }

    fn mute(&mut self, _: &mut Turn<'_, Self>, on: bool) -> Result<(), Fault> {
        self.muted = on;
        Ok(())
    }

    fn set_volume(&mut self, _: &mut Turn<'_, Self>, volume: f32) -> Result<(), Fault> {
        self.volume = volume;
        Ok(())
    }

    fn open_tab(&mut self, _: &mut Turn<'_, Self>, tab: u32) -> Result<(), Fault> {
        self.tab = tab;
        Ok(())
    }
}

#[actor(with(aethereal_ui::screen))]
impl Shop {
    fn begin(frame: Frame, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let ui = Screen::begin(Target::of::<Interface>(frame), Viewport::window(1, 1, 1.0), turn)?;

        Ok(shop(ui))
    }
}

/// A shop of an apple and a pear, the pear chosen, its other settings each set apart from its default, over `ui`.
fn shop(ui: Screen) -> Shop {
    let apple = Ware { id: WareId(1), name: String::from("Apple"), slot: 4 };
    let pear = Ware { id: WareId(2), name: String::from("Pear"), slot: 5 };

    Shop {
        wares: vec![apple, pear],
        chosen: WareId(2),
        open: false,
        query: String::from("pe"),
        muted: true,
        volume: 0.5,
        tab: 1,
        ui,
    }
}

/// A screen never laid out, so a scroll builds its first row alone.
fn unlaid() -> Screen {
    let Ok(window) = from_bytes(&0_u64.to_le_bytes(), &mut Budget::new(8)) else {
        panic!("a window's id is its number");
    };

    Screen::new(Target::of::<Interface>(Frame::Main(window)), Viewport::window(200, 100, 1.0))
}

/// A node of `widget` at `segment`, unstyled, over `children`.
fn node<W: Widget>(segment: Segment, widget: W, children: Vec<Node>) -> Node {
    Node::new(segment, widget, Style::default(), children)
}

/// A text of `text` at `segment`, unstyled.
fn text(segment: Segment, text: &str) -> Node {
    node(segment, Text::new(text), vec![])
}

/// The slot of a ware, keyed by its id: the composite's button, dragged with its id, sold when a target takes it, and
/// taking drops into its slot.
fn slot(ware: WareId, name: &str, slot: u32) -> Node {
    let key = Segment::Item(ItemKey::from(ware));
    let label = text(Segment::Place(0), name);

    node(key, Button::new(ShopEvent::Select(ware)), vec![label])
        .with_drag(DragSource::new(ware).accepted(ShopEvent::Sell).outside(ShopEvent::Discard))
        .with_drop(DropTarget::new(ShopEvent::Place(slot), Shop::place))
}

/// The shop's tree, as its markup is written to build it: each place counted in the markup, the hidden `Text` at 3
/// among them, each item at its key, the open tab's panel alone at its place, and the first row alone of the scroll
/// and of the reel, each windowed by its type.
fn by_hand() -> Tree {
    let grid = Style { columns: vec![Track::Fraction(1.0); 3], ..cells() };
    let tabs =
        Tabs { titles: vec![String::from("Wares"), String::from("Sold")], selected: 1, change: ShopEvent::OpenTab };
    let sold = node(Segment::Place(1), Tab { title: String::from("Sold") }, vec![text(Segment::Place(0), "sold")]);
    let window = Lines::Window { count: 2, at: vec![0] };
    let scroll =
        Scroll { axis: Axis::Column, lines: window.clone(), keeps: Keeps::Offset, selects: Selects::Selectables };
    let input = TextInput::new("pe", ShopEvent::Search).submit(ShopEvent::Buy);
    let first = || text(Segment::Item(ItemKey::from(WareId(1))), "Apple");
    let children = vec![
        Node::new(Segment::Place(0), Text::new("Wares: 2"), title(), vec![]),
        Node::new(Segment::Place(1), Grid, grid, vec![slot(WareId(1), "Apple", 4), slot(WareId(2), "Pear", 5)]),
        node(Segment::Place(2), Column, vec![text(Segment::Place(0), "Pear")]),
        node(Segment::Place(4), input, vec![]),
        node(Segment::Place(5), Toggle::new(true, ShopEvent::Mute), vec![]),
        node(Segment::Place(6), Slider::new(0.5, 0.0, 1.0, 0.25, ShopEvent::SetVolume), vec![]),
        node(Segment::Place(7), tabs, vec![sold]),
        node(Segment::Place(8), scroll, vec![first()]),
        node(Segment::Place(9), Reel { lines: window }, vec![first()]),
    ];

    Tree::new(Node::new(Segment::Place(0), Column, panel(), children))
}

#[test]
fn a_view_in_markup_builds_the_tree_written_by_hand() {
    let shop = shop(unlaid());

    assert_eq!(View::view(&shop), by_hand());
}

#[test]
fn a_name_finds_the_node_its_markup_names_wherever_it_stands() {
    // Catches a name's path counted apart from where the view builds its node: a hidden sibling before it counted out
    // of its place, an item's key left out or put at another depth, a tab's panel at another place, or a windowed
    // list's row found by its place rather than its key.
    let tree = View::view(&shop(unlaid()));
    let (apple, pear) = (WareId(1), WareId(2));
    let input = TextInput::new("pe", ShopEvent::Search).submit(ShopEvent::Buy);
    let found = |named: ShopNode| tree.find(&named.path());

    assert_eq!(found(ShopNode::Query), Some(&node(Segment::Place(4), input, vec![])));
    assert_eq!(found(ShopNode::Slot(ItemKey::from(pear))), Some(&slot(pear, "Pear", 5)));
    assert_eq!(found(ShopNode::Sold), Some(&text(Segment::Place(0), "sold")));
    assert_eq!(found(ShopNode::Row(ItemKey::from(apple))), Some(&text(Segment::Item(ItemKey::from(apple)), "Apple")));
    assert_eq!(found(ShopNode::Row(ItemKey::from(pear))), None, "a row the scroll did not build is not in the tree");
}

/// Mode enum for testing `show:` equality/negation, literal/enum event args, and infallible `#[events]` handlers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.ergo_mode")]
pub enum ErgoMode {
    View,
    Edit,
}

#[derive(Bound)]
#[kind(name = "aether.test.ergo_screen")]
pub struct ErgoScreen {
    open: bool,
    mode: ErgoMode,
    size: u8,
    note: String,
    ui: Screen,
}

aethereal_ui::view! { ErgoScreen, ui,
    Column {
        Text { name: closed, show: !self.open, "Closed" }
        Text { name: editing, show: self.mode == ErgoMode::Edit, "Editing" }
        Text { name: viewing, show: self.mode != ErgoMode::Edit, "Viewing" }
        Button { click => self.toggle(), Text { "Toggle" } }
        Button { click => self.set_mode(ErgoMode::Edit), Text { "Edit" } }
        Button { click => self.set_size(2), Text { "L" } }
        TextInput { text: self.note, most_lines: 1, enter: Enter::Submits, change => self.edit_note(), submit => self.edit_note() }
    }
}

impl Controls for ErgoScreen {}

#[aethereal_ui::events]
impl ErgoScreen {
    fn toggle(&mut self) {
        self.open = !self.open;
    }

    fn set_mode(&mut self, mode: ErgoMode) {
        self.mode = mode;
    }

    fn set_size(&mut self, size: u8) {
        self.size = size;
    }

    fn edit_note(&mut self, text: String) {
        self.note = text;
    }
}

#[actor(with(crate::screen))]
impl ErgoScreen {
    fn begin(frame: Frame, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let target = Target::of::<Interface>(frame);
        let ui = Screen::begin(target, Viewport::window(1, 1, 1.0), turn)?;

        Ok(Self { open: false, mode: ErgoMode::View, size: 0, note: String::new(), ui })
    }
}

#[test]
fn show_conditions_and_infallible_event_handlers_build_and_dispatch() {
    // Catches `!`, `==`, and `!=` in `show:` building the wrong children, literal/enum event args failing to encode
    // into the generated event enum, or infallible turn-less handlers failing to compile under `#[events]`.
    let mut screen = ErgoScreen { open: false, mode: ErgoMode::View, size: 0, note: String::from("hi"), ui: unlaid() };

    let closed_tree = View::view(&screen);
    assert!(closed_tree.find(&ErgoScreenNode::Closed.path()).is_some());
    assert!(closed_tree.find(&ErgoScreenNode::Viewing.path()).is_some());
    assert!(closed_tree.find(&ErgoScreenNode::Editing.path()).is_none());

    screen.open = true;
    screen.mode = ErgoMode::Edit;
    let edit_tree = View::view(&screen);
    assert!(edit_tree.find(&ErgoScreenNode::Closed.path()).is_none());
    assert!(edit_tree.find(&ErgoScreenNode::Viewing.path()).is_none());
    assert!(edit_tree.find(&ErgoScreenNode::Editing.path()).is_some());

    assert_eq!(ErgoScreenEvent::SetMode(ErgoMode::Edit), ErgoScreenEvent::SetMode(ErgoMode::Edit));
    assert_eq!(ErgoScreenEvent::SetSize(2), ErgoScreenEvent::SetSize(2));
}
