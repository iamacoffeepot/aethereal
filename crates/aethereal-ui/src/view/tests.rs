//! A screen written in markup builds the tree its expansion is written to build: the same tree written by hand, node
//! for node, so a wrong place among siblings, a wrong key, a wrong event variant or its arguments, a composite built
//! wrong, a hidden element counted out of its siblings' places, an optional event left unset, or a list's rows asked
//! wrong, in a `Scroll` or in a program's own primitive that windows its items, fails it. A node the markup names is
//! found in that tree at the path its name gives.
//!
//! A screen's inline closures and the methods its events call are run as an engine runs them: the screen a root of an
//! engine the test steps, told typed orders each of which raises one event in its turn, its fields read from its state.

use crate::desk::Desk;
use crate::prelude::*;
use crate::widget::{Arrange, Axis, Draws, Laid, Lines, Stateless, Widget};
use crate::widgets::{Keeps, Text};
use aethereal_actor::{ActorRef, Beginning, Fault, Prepare, Render, Tick, Turn, actor};
use aethereal_data::{Bound, Budget, Plain, from_bytes};
use aethereal_render::Renderer;
use aethereal_render::frame::Frame;
use aethereal_render::pass::Interface;
use aethereal_substrate::harness::{Harness, Unheard};
use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
use aethereal_window::Windows;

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

/// Which tickets a form lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.listed")]
pub enum Listed {
    All,
    Open,
}

/// A form whose widgets run inline closures in its place, and whose submit calls a method that takes no text.
#[derive(Bound)]
#[kind(name = "aether.test.form")]
pub struct Form {
    body: String,
    sent: Vec<String>,
    muted: bool,
    volume: f32,
    wide: bool,
    listed: Listed,
    size: u8,
    edits: u32,
    ui: Screen,
}

aethereal_ui::view! { Form, ui,
    Column {
        TextInput { text: self.body, most_lines: 1, enter: Enter::Submits, change => |v| self.body = v, submit => self.send() }
        Toggle { on: self.muted, change => |on: bool| { self.muted = on; self.edits += 1; } }
        Slider { value: self.volume, min: 0.0, max: 1.0, step: 0.25, change => |v| self.volume = v }
        Button { click => || self.wide = !self.wide, Text { "Wide" } }
        Button { click => || self.listed = Listed::Open, Text { "Open" } }
        Button { click => || self.size = 2, Text { "Large" } }
        Button { click => self.action0(), Text { "Forget" } }
    }
}

impl Controls for Form {}

#[aethereal_ui::events]
impl Form {
    fn send(&mut self) {
        self.sent.push(self.body.clone());
        self.body.clear();
    }

    /// A method whose variant takes the name the first closure's would.
    fn action0(&mut self) {
        self.sent.clear();
    }
}

/// A form's empty config.
#[derive(Plain)]
#[kind(name = "aether.test.blank")]
pub struct Blank;

/// What a test has a form's widgets raise, each the event one of its widgets raises, with what it hands.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.test.press")]
pub enum Press {
    Type(String),
    Submit(String),
    Mute(bool),
    Slide(f32),
    /// A toggle's flag raised to the text input's change: a hand its closure does not take.
    Misfit(bool),
    Widen,
    ListOpen,
    Large,
    Forget,
}

impl Press {
    /// The event it raises, as the widget whose event it is raises it.
    fn raised(self) -> Raised<FormEvent> {
        match self {
            Self::Type(text) => Raised::Text(FormEvent::Action1, text),
            Self::Submit(text) => Raised::Text(FormEvent::Send, text),
            Self::Mute(on) => Raised::Flag(FormEvent::Action2, on),
            Self::Slide(value) => Raised::Number(FormEvent::Action3, value),
            Self::Misfit(on) => Raised::Flag(FormEvent::Action1, on),
            Self::Widen => Raised::Event(FormEvent::Action4),
            Self::ListOpen => Raised::Event(FormEvent::Action5),
            Self::Large => Raised::Event(FormEvent::Action6),
            Self::Forget => Raised::Event(FormEvent::Action0),
        }
    }
}

#[actor(with(crate::screen))]
impl Form {
    fn begin(_: Blank, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(Self {
            body: String::new(),
            sent: Vec::new(),
            muted: true,
            volume: 0.5,
            wide: false,
            listed: Listed::All,
            size: 1,
            edits: 0,
            ui: unlaid(),
        })
    }

    #[tell]
    fn press(&mut self, press: Press, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        View::on(self, turn, press.raised())
    }
}

/// Begins the form, never laid out, after the roots it depends on.
impl Bootstrap<Desk> for Form {
    const SECTION: &'static str = "form";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Desk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), Blank)?;

        Ok(())
    }
}

/// A program the test steps, holding a form as its last root, and the form.
fn form() -> Result<(Harness<Desk>, ActorRef<Form>), Unheard> {
    let program =
        Desk::program().with_cycle::<(Tick, Prepare, Render)>().root::<Windows>().root::<Renderer>().root::<Form>();
    let mut harness = Harness::of(program)?;
    let form = harness.root::<Form>();

    Ok((harness, form))
}

/// Tells `form` each of `presses`, in order, and settles what they set going.
fn pressed(harness: &mut Harness<Desk>, form: ActorRef<Form>, presses: Vec<Press>) -> Result<(), Unheard> {
    for press in presses {
        harness.tell(form, &press)?;
    }
    harness.settle();

    Ok(())
}

#[test]
fn inline_closures_build_their_own_variants_into_the_tree() {
    // Catches a closure's event looked up as another's variant, two closures made one, or a closure's variant named as
    // a method's is, so a press would run the wrong closure or the markup would not compile.
    let form = Form {
        body: String::from("hi"),
        sent: Vec::new(),
        muted: false,
        volume: 0.25,
        wide: false,
        listed: Listed::All,
        size: 1,
        edits: 0,
        ui: unlaid(),
    };
    let button = |at: u32, event: FormEvent, label: &str| {
        node(Segment::Place(at), Button::new(event), vec![text(Segment::Place(0), label)])
    };
    let children = vec![
        node(Segment::Place(0), TextInput::new("hi", FormEvent::Action1).submit(FormEvent::Send), vec![]),
        node(Segment::Place(1), Toggle::new(false, FormEvent::Action2), vec![]),
        node(Segment::Place(2), Slider::new(0.25, 0.0, 1.0, 0.25, FormEvent::Action3), vec![]),
        button(3, FormEvent::Action4, "Wide"),
        button(4, FormEvent::Action5, "Open"),
        button(5, FormEvent::Action6, "Large"),
        button(6, FormEvent::Action0, "Forget"),
    ];

    assert_eq!(View::view(&form), Tree::new(node(Segment::Place(0), Column, children)));
}

#[test]
fn inline_closures_run_in_the_screen_s_place_as_their_widgets_raise_them() -> Result<(), Unheard> {
    // Catches a closure that takes a parameter run with anything but the hand its widget raised (a text, a flag, a
    // number), one that takes none not run for an event that hands nothing, a block's statements not all run, or a
    // hand of another type run into a closure that does not take it.
    let (mut harness, form) = form()?;
    let presses = vec![
        Press::Type(String::from("draft")),
        Press::Misfit(true),
        Press::Mute(false),
        Press::Mute(true),
        Press::Mute(false),
        Press::Slide(0.75),
        Press::Widen,
        Press::Widen,
        Press::Widen,
        Press::ListOpen,
        Press::Large,
    ];
    pressed(&mut harness, form, presses)?;
    let state = harness.state(form)?;

    assert_eq!(state.body, "draft", "a flag raised to a text's closure leaves the text it holds");
    assert_eq!((state.muted, state.edits), (false, 3), "a block runs each of its statements");
    assert!((state.volume - 0.75).abs() < f32::EPSILON);
    assert!(state.wide, "three flips of a flag that was off leave it on");
    assert_eq!(state.listed, Listed::Open);
    assert_eq!(state.size, 2);

    Ok(())
}

#[test]
fn an_event_s_method_that_takes_no_hand_is_called_with_its_hand_dropped() -> Result<(), Unheard> {
    // Catches a submit whose text-raising widget reaches a method that takes no text as unmatched, so the method is
    // never called and a screen needs a wrapper that takes the text only to drop it.
    let (mut harness, form) = form()?;
    pressed(&mut harness, form, vec![Press::Type(String::from("first")), Press::Submit(String::from("first"))])?;
    let state = harness.state(form)?;

    assert_eq!(state.sent, vec![String::from("first")]);
    assert_eq!(state.body, "");

    pressed(&mut harness, form, vec![Press::Forget])?;
    assert!(harness.state(form)?.sent.is_empty(), "a method named as a closure's variant would be is its own");

    Ok(())
}

/// What a lamp shows: a `Tone`-style type, whose pure helpers pick one from a flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shade {
    Lit,
    Dim,
    Marked,
}

impl Shade {
    /// `on` when the flag holds, `off` otherwise.
    const fn either(on: bool, then: Self, otherwise: Self) -> Self {
        if on {
            then
        } else {
            otherwise
        }
    }

    /// Lit when the flag holds, dim otherwise.
    const fn lit_if(on: bool) -> Self {
        Self::either(on, Self::Lit, Self::Dim)
    }
}

/// A leaf that shows a shade.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lamp {
    shade: Shade,
}

impl Widget for Lamp {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &Stateless, _: &Style, _: &Laid, _: &mut Draws<'_, '_>) {}
}

/// A row of lamps, each shade computed in its markup from the screen's flags, and a toast shown while it says
/// anything.
#[derive(Bound)]
#[kind(name = "aether.test.lamps")]
pub struct Lamps {
    lit: bool,
    mode: ErgoMode,
    size: u8,
    toast: String,
    ui: Screen,
}

aethereal_ui::view! { Lamps, ui,
    Column {
        Lamp { shade: Shade::lit_if(self.lit) }
        Lamp { shade: Shade::either(self.mode == ErgoMode::Edit, Shade::Marked, Shade::Dim) }
        Lamp { shade: Shade::lit_if(self.size == 2) }
        Lamp { shade: if !self.lit { Shade::Marked } else { Shade::Dim } }
        Text { if self.lit { "On" } else { "Off at {self.size}" } }
        Text { show: !self.toast.is_empty(), "{self.toast}" }
        Text { if self.toast.is_empty() { "Quiet" } else { "Toasted" } }
    }
}

impl Controls for Lamps {}

#[actor(with(crate::screen))]
impl Lamps {
    fn begin(frame: Frame, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let ui = Screen::begin(Target::of::<Interface>(frame), Viewport::window(1, 1, 1.0), turn)?;

        Ok(Self { lit: false, mode: ErgoMode::View, size: 0, toast: String::new(), ui })
    }
}

/// A lamp of `shade` at the place `at`.
fn lamp(at: u32, shade: Shade) -> Node {
    node(Segment::Place(at), Lamp { shade }, vec![])
}

#[test]
fn helpers_choices_and_predicates_in_markup_build_what_they_compute() {
    // Catches a helper's arguments or an inline `if`'s branches swapped or dropped, a comparison inside a helper's
    // argument written as another, a text's `if` not interpolating its branch or not converting it to the field's
    // `String`, and a negated predicate called on a field showing its element the wrong way round.
    let mut lamps = Lamps { lit: true, mode: ErgoMode::Edit, size: 2, toast: String::new(), ui: unlaid() };
    let lit = Tree::new(node(
        Segment::Place(0),
        Column,
        vec![
            lamp(0, Shade::Lit),
            lamp(1, Shade::Marked),
            lamp(2, Shade::Lit),
            lamp(3, Shade::Dim),
            text(Segment::Place(4), "On"),
            text(Segment::Place(6), "Quiet"),
        ],
    ));

    assert_eq!(View::view(&lamps), lit);

    lamps.lit = false;
    lamps.mode = ErgoMode::View;
    lamps.size = 1;
    lamps.toast = String::from("Saved");
    let dark = Tree::new(node(
        Segment::Place(0),
        Column,
        vec![
            lamp(0, Shade::Dim),
            lamp(1, Shade::Dim),
            lamp(2, Shade::Dim),
            lamp(3, Shade::Marked),
            text(Segment::Place(4), "Off at 1"),
            text(Segment::Place(5), "Saved"),
            text(Segment::Place(6), "Toasted"),
        ],
    ));

    assert_eq!(View::view(&lamps), dark);
}
