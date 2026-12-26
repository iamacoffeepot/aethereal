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
use crate::widget::{Arrange, Axis, Draws, Jump, Laid, Lines, Stateless, Widget};
use crate::widgets::Text;
use aethereal_actor::{ActorRef, Beginning, Fault, Prepare, Render, Tick, Turn, actor};
use aethereal_data::{Bound, Budget, Plain, from_bytes};
use aethereal_data::{Str, text};
use aethereal_render::Renderer;
use aethereal_render::frame::Frame;
use aethereal_render::pass::Interface;
use aethereal_render::text::Colour;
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
        TextInput { name: query, text: self.query, most_lines: 1, enter: Enter::Submits, change => self.search(), submit => self.buy(), blur: Raises::Nothing }
        Toggle { on: self.muted, change => self.mute() }
        Slider { value: self.volume, min: 0.0, max: 1.0, step: 0.25, change => self.set_volume() }
        Tabs { selected: self.tab, change => self.open_tab(),
            Tab { title: "Wares", Text { "wares" } }
            Tab { title: "Sold ({self.wares.len()})", Text { name: sold, "sold" } }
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
    node(segment, Text::new(Str::copy_str(text)), vec![])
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
    let tabs = Tabs { titles: vec![text!("Wares"), text!("Sold (2)")], selected: 1, change: ShopEvent::OpenTab };
    let sold = node(Segment::Place(1), Tab { title: text!("Sold (2)") }, vec![text(Segment::Place(0), "sold")]);
    let window = Lines::Window { count: 2, at: vec![0] };
    let scroll = Scroll { lines: window.clone(), ..Scroll::down() };
    let input = TextInput::new("pe", ShopEvent::Search).submit(ShopEvent::Buy);
    let first = || text(Segment::Item(ItemKey::from(WareId(1))), "Apple");
    let children = vec![
        Node::new(Segment::Place(0), Text::new(text!("Wares: 2")), title(), vec![]),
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
    // Catches any lowering of markup that builds another tree than the one written by hand, a `Str` field set from a
    // string with holes, the tab's title, among them.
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
        TextInput { text: self.note, most_lines: 1, enter: Enter::Submits, change => self.edit_note(), submit => self.edit_note(), blur: Raises::Nothing }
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
        TextInput { text: self.body, most_lines: 1, enter: Enter::Submits, change => |v| self.body = v, submit => self.send(), blur: Raises::Nothing }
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
    Type(Str),
    Submit(Str),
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
            Self::Type(text) => Raised::Text(FormEvent::Action1, String::from(text.as_str())),
            Self::Submit(text) => Raised::Text(FormEvent::Send, String::from(text.as_str())),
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
        Press::Type(text!("draft")),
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
    pressed(&mut harness, form, vec![Press::Type(text!("first")), Press::Submit(text!("first"))])?;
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

/// The colours a screen hands the styles it calls.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.test.palette")]
pub struct Palette {
    paper: Colour,
    ink: Colour,
}

aethereal_ui::style! {
    pub sheet(p: &Palette) { padding: 8, background: p.paper }
    pub inked(p: &Palette) { colour: p.ink }
    pub tinted(tint: Colour) { background: tint }
}

aethereal_ui::widget! {
    /// A swatch: a column in its tint, holding a label inked in its palette.
    pub struct Swatch { tint: Colour, palette: Palette }

    Column { style: tinted(tint),
        Text { style: inked(&palette) { font_size: 12 }, "Swatch" }
    }
}

/// A sheet of swatches, styled by its palette.
#[derive(Bound)]
#[kind(name = "aether.test.swatches")]
pub struct Swatches {
    palette: Palette,
    ui: Screen,
}

aethereal_ui::view! { Swatches, ui,
    Column { style: sheet(&self.palette) { width: 120 },
        Text { style: inked(self.palette()), "Plain" }
        Swatch { tint: self.palette.ink, palette: self.palette }
    }
}

impl Controls for Swatches {}

impl Swatches {
    /// Its palette, lent.
    const fn palette(&self) -> &Palette {
        &self.palette
    }
}

#[actor(with(crate::screen))]
impl Swatches {
    fn begin(frame: Frame, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let ui = Screen::begin(Target::of::<Interface>(frame), Viewport::window(1, 1, 1.0), turn)?;
        let palette = Palette { paper: rgb(240, 232, 210), ink: rgb(30, 30, 30) };

        Ok(Self { palette, ui })
    }
}

#[test]
fn styles_called_with_a_screen_s_values_and_a_composite_s_params_build_what_they_compute() {
    // Catches a style's arguments dropped or borrowed wrong, an extension set over a style built without its
    // arguments, and a composite's root style called where its params are not unpacked.
    let palette = Palette { paper: rgb(240, 232, 210), ink: rgb(30, 30, 30) };
    let swatches = Swatches { palette, ui: unlaid() };
    let label =
        Node::new(Segment::Place(0), Text::new(text!("Swatch")), Style { font_size: 12.0, ..inked(&palette) }, vec![]);
    let children = vec![
        Node::new(Segment::Place(0), Text::new(text!("Plain")), inked(&palette), vec![]),
        Node::new(Segment::Place(1), Column, tinted(palette.ink), vec![label]),
    ];
    let sheet = Style { width: Length::Pixels(120.0), ..sheet(&palette) };

    assert_eq!(View::view(&swatches), Tree::new(Node::new(Segment::Place(0), Column, sheet, children)));
}

/// A tally: a count its button bumps by its step, a note, a level, and wares it lists, the one picked among them. A
/// screen holds two of it, and one while it is open, and a pair holds one more.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.test.tally")]
pub struct Tally {
    count: u32,
    step: u32,
    note: String,
    level: f32,
    wares: Vec<Ware>,
    picked: WareId,
}

aethereal_ui::part! { Tally, (title: String),
    Column {
        Text { "{title}: {self.count}" }
        Button { click => self.bump(), Text { "Bump" } }
        Button { click => || self.count = 0, Text { "Reset" } }
        TextInput { text: self.note, most_lines: 1, enter: Enter::Submits, change => |v| self.note = v, submit => self.bump(), blur: Raises::Nothing }
        Slider { value: self.level, min: 0.0, max: 1.0, step: 0.25, change => self.set_level() }
        Scroll { .., items: self.wares as ware key ware.id,
            WareSlot { memo, ware: ware, click => self.pick(ware.id) }
        }
    }
}

#[aethereal_ui::events]
impl Tally {
    fn bump(&mut self) {
        self.count += self.step;
    }

    fn set_level(&mut self, level: f32) {
        self.level = level;
    }

    fn pick(&mut self, ware: WareId) {
        self.picked = ware;
    }
}

/// A tally stepping by `step` over wares named `names`, keyed from 1, the first picked.
fn tally(step: u32, names: &[&str]) -> Tally {
    let wares: Vec<Ware> =
        (1..).zip(names).map(|(id, name)| Ware { id: WareId(id), name: String::from(*name), slot: id }).collect();

    Tally { count: 0, step, note: String::new(), level: 0.0, wares, picked: WareId(1) }
}

/// What a confirmation hands up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.choice")]
pub enum Choice {
    Yes,
    No,
}

/// A confirmation, which hands up its choice: from a method, a closure, or a typed word, which hands one up only when
/// it is a choice; and a flag it keeps, handing up nothing.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.test.confirm")]
pub struct Confirm {
    sure: bool,
}

aethereal_ui::part! { Confirm -> Choice,
    Row {
        Button { click => self.yes(), Text { "Yes" } }
        Button { click => || Choice::No, Text { "No" } }
        Toggle { on: self.sure, change => |on| self.sure = on }
        TextInput { text: "", most_lines: 1, enter: Enter::Submits, change => self.typed(), submit => self.typed(), blur: Raises::Nothing }
    }
}

#[aethereal_ui::events]
impl Confirm {
    #[allow(clippy::unused_self, reason = "a method a part's event calls takes the part")]
    fn yes(&mut self) -> Choice {
        Choice::Yes
    }

    #[allow(clippy::unused_self, clippy::needless_pass_by_value, reason = "a text input hands its text by value")]
    fn typed(&mut self, word: String) -> Option<Choice> {
        match word.as_str() {
            "yes" => Some(Choice::Yes),
            "no" => Some(Choice::No),
            _ => None,
        }
    }
}

/// A pair: a tally and a confirmation within one part, which hands up the tally's count when the confirmation says
/// yes.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.test.pair")]
pub struct Pair {
    inner: Tally,
    confirm: Confirm,
}

aethereal_ui::part! { Pair, (title: String) -> u32,
    Column {
        self.inner: Tally { title: title }
        self.confirm: Confirm { out => self.confirmed() }
    }
}

#[aethereal_ui::events]
impl Pair {
    const fn confirmed(&mut self, choice: Choice) -> Option<u32> {
        match choice {
            Choice::Yes => Some(self.inner.count),
            Choice::No => None,
        }
    }
}

/// A board of parts: two tallies of one type, one more while it is open, two confirmations whose choices it keeps,
/// one with the round it was asked in, and a pair, whose count it keeps as its total.
#[derive(Bound)]
#[kind(name = "aether.test.board")]
pub struct Board {
    left: Tally,
    right: Tally,
    detail: Option<Tally>,
    confirm: Confirm,
    check: Confirm,
    pair: Pair,
    round: u32,
    choices: Vec<Choice>,
    checks: Vec<(u32, Choice)>,
    total: u32,
    ui: Screen,
}

aethereal_ui::view! { Board, ui,
    Column {
        self.left: Tally { title: "Left" }
        self.right: Tally { title: "Right {self.round}" }
        self.detail?: Tally { title: "Detail" }
        self.confirm: Confirm { out => self.chose() }
        self.check: Confirm { out => self.checked(self.round) }
        self.pair: Pair { title: "Pair", out => |total| self.total = total }
        Button { click => || self.detail = Some(tally(5, &[])), Text { "Open" } }
    }
}

impl Controls for Board {}

#[aethereal_ui::events]
impl Board {
    fn chose(&mut self, choice: Choice) {
        self.choices.push(choice);
    }

    fn checked(&mut self, _: &mut Turn<'_, Self>, round: u32, choice: Choice) -> Result<(), Fault> {
        self.checks.push((round, choice));
        Ok(())
    }
}

/// A board of a left tally stepping by 1 over an apple and a pear, a right one stepping by 10 over a fig, a pair's
/// tally stepping by 100, nothing open, in round 7, over `ui`.
fn board(ui: Screen) -> Board {
    Board {
        left: tally(1, &["Apple", "Pear"]),
        right: tally(10, &["Fig"]),
        detail: None,
        confirm: Confirm { sure: false },
        check: Confirm { sure: false },
        pair: Pair { inner: tally(100, &[]), confirm: Confirm { sure: false } },
        round: 7,
        choices: Vec::new(),
        checks: Vec::new(),
        total: 0,
        ui,
    }
}

/// What a test has a board's widgets raise, each the event one of the widgets of its parts raises, with what it hands.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.test.poke")]
pub enum Poke {
    BumpLeft,
    ResetLeft,
    NoteLeft(Str),
    LevelRight(f32),
    PickRight(WareId),
    BumpDetail,
    Open,
    Yes,
    No,
    Sure(bool),
    Typed(Str),
    CheckNo,
    BumpPair,
    PairYes,
    PairNo,
}

impl Poke {
    /// The event it raises, as the widget whose event it is raises it.
    fn raised(self) -> Raised<BoardEvent> {
        match self {
            Self::BumpLeft => Raised::Event(BoardEvent::Left(TallyEvent::Bump)),
            Self::ResetLeft => Raised::Event(BoardEvent::Left(TallyEvent::Action0)),
            Self::NoteLeft(text) => Raised::Text(BoardEvent::Left(TallyEvent::Action1), String::from(text.as_str())),
            Self::LevelRight(level) => Raised::Number(BoardEvent::Right(TallyEvent::SetLevel), level),
            Self::PickRight(ware) => Raised::Event(BoardEvent::Right(TallyEvent::Pick(ware))),
            Self::BumpDetail => Raised::Event(BoardEvent::Detail(TallyEvent::Bump)),
            Self::Open => Raised::Event(BoardEvent::Action0),
            Self::Yes => Raised::Event(BoardEvent::Confirm(ConfirmEvent::Yes)),
            Self::No => Raised::Event(BoardEvent::Confirm(ConfirmEvent::Action0)),
            Self::Sure(on) => Raised::Flag(BoardEvent::Confirm(ConfirmEvent::Action1), on),
            Self::Typed(word) => Raised::Text(BoardEvent::Confirm(ConfirmEvent::Typed), String::from(word.as_str())),
            Self::CheckNo => Raised::Event(BoardEvent::Check(ConfirmEvent::Action0, 7)),
            Self::BumpPair => Raised::Event(BoardEvent::Pair(PairEvent::Inner(TallyEvent::Bump))),
            Self::PairYes => Raised::Event(BoardEvent::Pair(PairEvent::Confirm(ConfirmEvent::Yes))),
            Self::PairNo => Raised::Event(BoardEvent::Pair(PairEvent::Confirm(ConfirmEvent::Action0))),
        }
    }
}

#[actor(with(crate::screen))]
impl Board {
    fn begin(_: Blank, _: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        Ok(board(unlaid()))
    }

    #[tell]
    fn poke(&mut self, poke: Poke, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        View::on(self, turn, poke.raised())
    }
}

/// Begins the board, never laid out, after the roots it depends on.
impl Bootstrap<Desk> for Board {
    const SECTION: &'static str = "board";
    type Settings = ();
    type Needs = ();
    type Provides = ();

    async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Desk, Self>) -> Result<(), Unbuilt> {
        cx.begin(&(), Blank)?;

        Ok(())
    }
}

/// Tells a board, begun in a program the test steps, each of `pokes`, in order, settles what they set going, and hands
/// the program and the board back.
fn poked(pokes: Vec<Poke>) -> Result<(Harness<Desk>, ActorRef<Board>), Unheard> {
    let program =
        Desk::program().with_cycle::<(Tick, Prepare, Render)>().root::<Windows>().root::<Renderer>().root::<Board>();
    let mut harness = Harness::of(program)?;
    let board = harness.root::<Board>();
    for poke in pokes {
        harness.tell(board, &poke)?;
    }
    harness.settle();

    Ok((harness, board))
}

/// The node of `tally`, titled `title`, at `segment`, its first ware the one row its scroll builds, each of its events
/// wrapped as `wrap` wraps it.
fn tally_node(segment: Segment, title: &str, tally: &Tally, wrap: fn(TallyEvent) -> BoardEvent) -> Node {
    let count = u32::try_from(tally.wares.len()).unwrap_or(u32::MAX);
    let first = &tally.wares[0];
    let button = |at: u32, event: TallyEvent, label: &str| {
        node(Segment::Place(at), Button::new(wrap(event)), vec![text(Segment::Place(0), label)])
    };
    let input = TextInput::new("", wrap(TallyEvent::Action1)).submit(wrap(TallyEvent::Bump));
    let scroll = Scroll { lines: Lines::Window { count, at: vec![0] }, ..Scroll::down() };
    let key = Segment::Item(ItemKey::from(first.id));
    let row = node(key, Button::new(wrap(TallyEvent::Pick(first.id))), vec![text(Segment::Place(0), &first.name)]);
    let children = vec![
        text(Segment::Place(0), &format!("{title}: {}", tally.count)),
        button(1, TallyEvent::Bump, "Bump"),
        button(2, TallyEvent::Action0, "Reset"),
        node(Segment::Place(3), input, vec![]),
        node(Segment::Place(4), Slider::new(0.0, 0.0, 1.0, 0.25, wrap(TallyEvent::SetLevel)), vec![]),
        node(Segment::Place(5), scroll, vec![row]),
    ];

    node(segment, Column, children)
}

#[test]
fn a_part_builds_its_tree_where_its_holder_places_it_its_events_wrapped_in_the_holder_s() {
    // Catches a part's root built at another place than its element's, its props not handed in, an event of its tree
    // left as the part's own or wrapped into another part's variant, a closure's variant numbered apart from its `on`,
    // a part held in `None` built, a part within a part wrapped once rather than twice, or a `String` prop set from a
    // string with holes written as its literal rather than formatted.
    let mut board = board(unlaid());
    board.right.wares = vec![Ware { id: WareId(4), name: String::from("Fig"), slot: 1 }];
    let tree = View::view(&board);
    let at = |segments: &[Segment]| tree.find(&KeyPath::of(segments));
    let (root, left, right) = (Segment::Place(0), Segment::Place(0), Segment::Place(1));

    assert_eq!(at(&[root, left]), Some(&tally_node(left, "Left", &board.left, BoardEvent::Left)));
    assert_eq!(at(&[root, right]), Some(&tally_node(right, "Right 7", &board.right, BoardEvent::Right)));
    assert_eq!(at(&[root, Segment::Place(2)]), None, "a part held in `None` is not built");

    let paired = at(&[root, Segment::Place(5), Segment::Place(0), Segment::Place(1)]);
    let bump = Button::new(BoardEvent::Pair(PairEvent::Inner(TallyEvent::Bump)));
    assert_eq!(paired, Some(&node(Segment::Place(1), bump, vec![text(Segment::Place(0), "Bump")])));

    board.detail = Some(tally(5, &["Kiwi"]));
    let opened = View::view(&board);
    let detail = tally_node(Segment::Place(2), "Detail", &tally(5, &["Kiwi"]), BoardEvent::Detail);
    assert_eq!(opened.find(&KeyPath::of(&[root, Segment::Place(2)])), Some(&detail));
}

#[test]
fn two_parts_of_one_type_keep_their_lists_and_kept_composites_at_paths_of_their_own() {
    // Catches a part's paths counted from its own root rather than from where its holder places it, so two parts of
    // one type ask the screen for one list's rows and keep their composites at one path: a jump of one's scroll would
    // move the other's, and each part's memo would be compared with the other's inputs and never kept.
    let mut board = board(unlaid());
    let built = View::view(&board);
    board.ui.rebuilt(built);
    let scroll = |tally: u32| KeyPath::of(&[Segment::Place(0), Segment::Place(tally), Segment::Place(5)]);
    let row = |tally: u32, ware: u32| scroll(tally).child(Segment::Item(ItemKey::from(WareId(ware))));

    let again = View::view(&board);
    let kept = |tally: u32, ware: u32| again.find(&row(tally, ware)).is_some_and(Node::is_kept);
    assert!(kept(0, 1) && kept(1, 1), "each tally's row is kept from its own last build");

    board.ui.jump(&scroll(0), Jump::End);
    let jumped = View::view(&board);
    assert!(jumped.find(&row(0, 2)).is_some(), "the left tally's scroll builds its last row once sent to its end");
    assert!(jumped.find(&row(0, 1)).is_none());
    assert!(jumped.find(&row(1, 1)).is_some(), "the right tally's scroll stands where it stood");
}

#[test]
fn a_part_s_methods_and_closures_take_its_events_and_hand_up_what_they_return() {
    // Catches a part's method or closure run with another hand than its widget raised, a hand it does not take run into
    // it, or what it returns read wrong as its output: `()` as nothing, the output as itself, an `Option` as either.
    let mut left = tally(3, &["Apple"]);
    assert_eq!(Part::on(&mut left, Raised::Event(TallyEvent::Bump)), None);
    assert_eq!(Part::on(&mut left, Raised::Text(TallyEvent::Bump, String::from("dropped"))), None);
    assert_eq!(left.count, 6, "a method that takes no hand is called with its hand dropped");
    assert_eq!(Part::on(&mut left, Raised::Flag(TallyEvent::Action1, true)), None);
    assert_eq!(left.note, "", "a flag raised to a text's closure runs nothing");
    let _ = Part::on(&mut left, Raised::Number(TallyEvent::SetLevel, 0.75));
    assert!((left.level - 0.75).abs() < f32::EPSILON);

    let mut confirm = Confirm { sure: false };
    assert_eq!(Part::on(&mut confirm, Raised::Event(ConfirmEvent::Yes)), Some(Choice::Yes));
    assert_eq!(Part::on(&mut confirm, Raised::Event(ConfirmEvent::Action0)), Some(Choice::No));
    assert_eq!(Part::on(&mut confirm, Raised::Flag(ConfirmEvent::Action1, true)), None);
    assert!(confirm.sure, "a closure that returns nothing hands up nothing, and runs");
    assert_eq!(Part::on(&mut confirm, Raised::Text(ConfirmEvent::Typed, String::from("no"))), Some(Choice::No));
    assert_eq!(Part::on(&mut confirm, Raised::Text(ConfirmEvent::Typed, String::from("maybe"))), None);
}

#[test]
fn a_screen_hands_each_part_its_own_events_and_takes_what_it_hands_up() -> Result<(), Unheard> {
    // Catches a part's event handed to another part of its type, or to none; a part held in `None` handed one, or one
    // opened not; what a part hands up dropped, handed to another method, or without the arguments its `out` copied;
    // and a part within a part not reached through both, or what it hands up not handed up again.
    let pokes = vec![
        Poke::BumpLeft,
        Poke::BumpLeft,
        Poke::NoteLeft(text!("draft")),
        Poke::LevelRight(0.5),
        Poke::PickRight(WareId(3)),
        Poke::BumpDetail,
        Poke::Yes,
        Poke::Sure(true),
        Poke::Typed(text!("maybe")),
        Poke::No,
        Poke::CheckNo,
        Poke::BumpPair,
        Poke::PairNo,
        Poke::PairYes,
    ];
    let (mut harness, board) = poked(pokes)?;
    let state = harness.state(board)?;

    assert_eq!((state.left.count, state.left.note.as_str()), (2, "draft"));
    assert_eq!((state.right.count, state.right.picked), (0, WareId(3)));
    assert!((state.right.level - 0.5).abs() < f32::EPSILON);
    assert_eq!(state.detail, None, "an event of a part held in `None` is dropped");
    assert!(state.confirm.sure);
    assert_eq!(state.choices, vec![Choice::Yes, Choice::No]);
    assert_eq!(state.checks, vec![(7, Choice::No)], "the round its `out` copied is handed before the choice");
    assert_eq!(state.pair.inner.count, 100);
    assert_eq!(state.total, 100, "a pair hands up its tally's count when its confirmation says yes");

    let (mut harness, board) = poked(vec![Poke::Open, Poke::BumpDetail, Poke::ResetLeft])?;
    let state = harness.state(board)?;
    assert_eq!(state.detail.as_ref().map(|detail| detail.count), Some(5), "a part opened takes its events");

    Ok(())
}

#[test]
fn screen_actor_automatically_implements_entry_describer_and_preserves_markup_names() -> Result<(), Unheard> {
    use aethereal_actor::{Answered, ProtocolRef};
    use aethereal_render::inspect::{DescribeEntry, EntryDescribed, EntryDescriber};

    // Every `view!` screen automatically implements `EntryDescriber` via `screen!`, with zero per-screen boilerplate.
    let (mut harness, board) = poked(Vec::new())?;
    let describer: ProtocolRef<EntryDescriber> = board.protocol();
    let asked = harness.ask(describer, &DescribeEntry { entry: 9999 })?;
    let answer = harness.answer(asked)?;
    assert_eq!(answer, Answered::Yes(EntryDescribed::Unknown));

    // Every `name: ident` element in `view!` automatically stamps its declared markup name onto its `Node`.
    let shop = Shop {
        wares: vec![Ware { id: WareId(7), name: String::from("Sword"), slot: 0 }],
        chosen: WareId(7),
        open: true,
        query: String::new(),
        muted: false,
        volume: 0.5,
        tab: 1,
        ui: unlaid(),
    };
    let built = View::view(&shop);
    let query = built.find(&ShopNode::Query.path()).expect("query node exists in built tree");
    assert_eq!(query.name(), Some("query"));
    let row = built.find(&ShopNode::Row(WareId(7).into()).path()).expect("keyed row node exists in built tree");
    assert_eq!(row.name(), Some("row"));

    Ok(())
}

mod subview_tests {
    use super::{Blank, Desk, unlaid};
    use crate::prelude::*;
    use aethereal_actor::{Fault, Prepare, Render, Tick, Turn, actor};
    use aethereal_data::{Bound, Plain, Str, text};
    use aethereal_render::Renderer;
    use aethereal_substrate::harness::{Harness, Unheard};
    use aethereal_substrate::{Bootstrap, Bootstrapping, Host, Unbuilt};
    use aethereal_window::Windows;

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "aether.test.subview_tag")]
    pub struct Tag {
        pub id: u32,
    }

    #[derive(Bound)]
    #[kind(name = "aether.test.subview_screen")]
    pub struct SplitScreen {
        pub count: u32,
        pub title: String,
        pub show_extra: bool,
        pub tags: Vec<Tag>,
        pub logged: Vec<Str>,
        pub ui: Screen,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "aether.test.subview_poke")]
    pub enum SplitPoke {
        Increment(u32),
        Rename(Str),
        ToggleExtra,
        InnerAction,
    }

    #[aethereal_ui::events]
    impl SplitScreen {
        pub fn increment(&mut self, turn: &mut Turn<'_, Self>, delta: u32) -> Result<(), Fault> {
            self.count += delta;
            self.logged.push(text!("inc:{delta}"));
            let _ = turn;
            Ok(())
        }

        pub fn rename(&mut self, turn: &mut Turn<'_, Self>, next: String) -> Result<(), Fault> {
            self.title = next;
            let _ = turn;
            Ok(())
        }
    }

    impl Controls for SplitScreen {}

    #[actor(with(crate::screen))]
    impl SplitScreen {
        fn begin(_: Blank) -> Result<Self, Fault> {
            Ok(Self {
                count: 0,
                title: String::from("init"),
                show_extra: false,
                tags: vec![Tag { id: 10 }, Tag { id: 20 }],
                logged: Vec::new(),
                ui: unlaid(),
            })
        }

        #[tell]
        fn poke(&mut self, poke: SplitPoke, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let raised = match poke {
                SplitPoke::Increment(delta) => {
                    Raised::Event(SplitScreenEvent::Header(header::HeaderEvent::Increment(delta)))
                }
                SplitPoke::Rename(next) => Raised::Text(
                    SplitScreenEvent::Outer(outer::OuterEvent::Inner(inner::InnerEvent::Rename)),
                    next.as_str().to_owned(),
                ),
                SplitPoke::ToggleExtra => Raised::Event(SplitScreenEvent::Header(header::HeaderEvent::Action0)),
                SplitPoke::InnerAction => {
                    Raised::Event(SplitScreenEvent::Outer(outer::OuterEvent::Inner(inner::InnerEvent::Action0)))
                }
            };
            View::on(self, turn, raised)
        }
    }

    impl Bootstrap<Desk> for SplitScreen {
        const SECTION: &'static str = "split_screen";
        type Settings = ();
        type Needs = ();
        type Provides = ();

        async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Desk, Self>) -> Result<(), Unbuilt> {
            cx.begin(&(), Blank)?;
            Ok(())
        }
    }

    mod header {
        use super::SplitScreen;
        use crate::prelude::*;

        aethereal_ui::subview! { Header for SplitScreen, ui,
            Row {
                name: header_root,
                Button { name: inc_btn, click => self.increment(3), Text { "Inc" } }
                Button { name: toggle_btn, click => || self.show_extra = !self.show_extra, Text { "Toggle" } }
            }
        }
    }

    mod inner {
        use super::SplitScreen;
        use crate::prelude::*;

        aethereal_ui::subview! { Inner for SplitScreen, ui,
            Column {
                TextInput { name: title_input, text: self.title, most_lines: 1, enter: Enter::Submits, change => self.rename(), submit: Raises::Nothing, blur: Raises::Nothing }
                Button { name: inner_btn, click => || self.count += 100, Text { "Boost" } }
            }
        }
    }

    mod outer {
        use super::{SplitScreen, inner};
        use crate::prelude::*;

        aethereal_ui::subview! { Outer for SplitScreen, ui,
            Column {
                name: outer_shell,
                Text { "outer" }
                subview inner::Inner {}
            }
        }
    }

    mod empty_badge {
        use super::SplitScreen;
        use crate::prelude::*;

        aethereal_ui::subview! { EmptyBadge for SplitScreen, ui,
            Text { "static" }
        }
    }

    mod extra_row {
        use super::SplitScreen;
        use crate::prelude::*;

        aethereal_ui::subview! { ExtraRow for SplitScreen, ui,
            Row {
                name: extra_root,
                Text { name: extra_label, "extra" }
            }
        }
    }

    aethereal_ui::view! { SplitScreen, ui,
        Column {
            subview header::Header {}
            subview outer::Outer {}
            subview empty_badge::EmptyBadge {}
            Column { items: self.tags as tag key tag.id,
                subview extra_row::ExtraRow { show: self.show_extra }
            }
        }
    }

    #[test]
    fn subviews_compose_paths_nested_and_keyed_and_dispatch_events_with_turn() -> Result<(), Unheard> {
        let mut screen = SplitScreen {
            count: 0,
            title: String::from("hello"),
            show_extra: false,
            tags: vec![Tag { id: 10 }, Tag { id: 20 }],
            logged: Vec::new(),
            ui: unlaid(),
        };

        let hidden_tree = View::view(&screen);
        let header_root = hidden_tree
            .find(&SplitScreenNode::Header(header::HeaderNode::HeaderRoot).path())
            .expect("root-named subview node resolves to mounted root path");
        assert_eq!(header_root.name(), Some("header_root"));

        let inc_btn = hidden_tree
            .find(&SplitScreenNode::Header(header::HeaderNode::IncBtn).path())
            .expect("child node inside subview resolves beneath mount prefix");
        assert_eq!(inc_btn.name(), Some("inc_btn"));

        let toggle_btn = hidden_tree
            .find(&SplitScreenNode::Header(header::HeaderNode::ToggleBtn).path())
            .expect("second child node inside subview resolves beneath mount prefix");
        assert_eq!(toggle_btn.name(), Some("toggle_btn"));

        let outer_shell = hidden_tree
            .find(&SplitScreenNode::Outer(outer::OuterNode::OuterShell).path())
            .expect("outer subview root resolves to mount path");
        assert_eq!(outer_shell.name(), Some("outer_shell"));

        let deep_input = hidden_tree
            .find(&SplitScreenNode::Outer(outer::OuterNode::Inner(inner::InnerNode::TitleInput)).path())
            .expect("two-level nested subview node resolves to exact runtime path");
        assert_eq!(deep_input.name(), Some("title_input"));

        let inner_btn = hidden_tree
            .find(&SplitScreenNode::Outer(outer::OuterNode::Inner(inner::InnerNode::InnerBtn)).path())
            .expect("nested sibling node resolves to exact runtime path");
        assert_eq!(inner_btn.name(), Some("inner_btn"));

        assert!(
            hidden_tree
                .find(&SplitScreenNode::ExtraRow(ItemKey::from(10u32), extra_row::ExtraRowNode::ExtraLabel).path())
                .is_none(),
            "subview with show: false is omitted from built tree"
        );

        screen.show_extra = true;
        let shown_tree = View::view(&screen);
        for tag in [10u32, 20u32] {
            let root = shown_tree
                .find(&SplitScreenNode::ExtraRow(ItemKey::from(tag), extra_row::ExtraRowNode::ExtraRoot).path())
                .expect("keyed subview root exists when show: true");
            assert_eq!(root.name(), Some("extra_root"));
            let label = shown_tree
                .find(&SplitScreenNode::ExtraRow(ItemKey::from(tag), extra_row::ExtraRowNode::ExtraLabel).path())
                .expect("keyed subview child resolves beneath outer item key");
            assert_eq!(label.name(), Some("extra_label"));
        }

        let program = Desk::program()
            .with_cycle::<(Tick, Prepare, Render)>()
            .root::<Windows>()
            .root::<Renderer>()
            .root::<SplitScreen>();
        let mut harness = Harness::of(program)?;
        let actor = harness.root::<SplitScreen>();
        for poke in [
            SplitPoke::Increment(3),
            SplitPoke::Rename(text!("updated")),
            SplitPoke::ToggleExtra,
            SplitPoke::InnerAction,
        ] {
            harness.tell(actor, &poke)?;
        }
        harness.settle();
        let state = harness.state(actor)?;
        assert_eq!(state.count, 103);
        assert_eq!(state.title, "updated");
        assert!(state.show_extra);
        assert_eq!(state.logged, vec![text!("inc:3")]);

        Ok(())
    }
}

mod disabled_markup_tests {
    use super::{Blank, unlaid};
    use crate::prelude::*;
    use aethereal_actor::{Fault, Turn, actor};
    use aethereal_data::Bound;

    #[derive(Bound)]
    #[kind(name = "aether.test.disabled_form")]
    pub struct DisabledForm {
        locked: bool,
        flag: bool,
        level: f32,
        draft: String,
        ui: Screen,
    }

    impl Controls for DisabledForm {}

    #[aethereal_ui::events]
    impl DisabledForm {
        fn fire(&mut self, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.flag = !self.flag;
            Ok(())
        }

        fn set_flag(&mut self, _: &mut Turn<'_, Self>, value: bool) -> Result<(), Fault> {
            self.flag = value;
            Ok(())
        }

        fn set_level(&mut self, _: &mut Turn<'_, Self>, value: f32) -> Result<(), Fault> {
            self.level = value;
            Ok(())
        }

        fn set_draft(&mut self, _: &mut Turn<'_, Self>, value: String) -> Result<(), Fault> {
            self.draft = value;
            Ok(())
        }
    }

    #[actor(with(crate::screen))]
    impl DisabledForm {
        fn begin(_: Blank) -> Result<Self, Fault> {
            Ok(Self { locked: true, flag: false, level: 0.5, draft: String::new(), ui: unlaid() })
        }
    }

    aethereal_ui::view! { DisabledForm, ui,
        Column {
            Button { name: enabled_btn, click => self.fire(), Text { "Go" } }
            Button { name: disabled_btn, disabled: true, click => self.fire(), Text { "Stop" } }
            Toggle { name: enabled_toggle, on: self.flag, change => self.set_flag() }
            Toggle { name: disabled_toggle, disabled: self.locked, on: self.flag, change => self.set_flag() }
            Slider {
                name: enabled_slider,
                value: self.level,
                min: 0.0,
                max: 1.0,
                step: 0.1,
                change => self.set_level(),
            }
            Slider {
                name: disabled_slider,
                disabled: true,
                value: self.level,
                min: 0.0,
                max: 1.0,
                step: 0.1,
                change => self.set_level(),
            }
            TextInput {
                name: enabled_input,
                text: self.draft,
                most_lines: 1,
                enter: Enter::Submits,
                change => self.set_draft(),
                submit: Raises::Nothing,
                blur: Raises::Nothing,
            }
            TextInput {
                name: disabled_input,
                disabled: self.locked,
                text: self.draft,
                most_lines: 1,
                enter: Enter::Submits,
                change => self.set_draft(),
                submit: Raises::Nothing,
                blur: Raises::Nothing,
            }
        }
    }

    #[test]
    fn markup_defaults_and_sets_disabled_on_stock_controls() {
        // Catches aethereal-ui-macros failing to default `disabled: false` when omitted or failing to pass through
        // explicit `disabled: <expr>` on Button, Toggle, Slider, and TextInput.
        let mut form = DisabledForm { locked: true, flag: false, level: 0.5, draft: String::new(), ui: unlaid() };
        let tree = View::view(&form);
        for enabled in [
            DisabledFormNode::EnabledBtn.path(),
            DisabledFormNode::EnabledToggle.path(),
            DisabledFormNode::EnabledSlider.path(),
            DisabledFormNode::EnabledInput.path(),
        ] {
            let widget = tree.find(&enabled).expect("enabled node").widget();
            assert!(!widget.disabled(), "{enabled:?} should default to enabled");
            assert!(widget.focusable(), "{enabled:?} should be focusable when enabled");
        }
        for disabled in [
            DisabledFormNode::DisabledBtn.path(),
            DisabledFormNode::DisabledToggle.path(),
            DisabledFormNode::DisabledSlider.path(),
            DisabledFormNode::DisabledInput.path(),
        ] {
            let widget = tree.find(&disabled).expect("disabled node").widget();
            assert!(widget.disabled(), "{disabled:?} should be disabled");
            assert!(!widget.focusable(), "{disabled:?} should not be focusable when disabled");
        }

        form.locked = false;
        let unlocked = View::view(&form);
        assert!(!unlocked.find(&DisabledFormNode::DisabledToggle.path()).expect("toggle").widget().disabled());
        assert!(!unlocked.find(&DisabledFormNode::DisabledInput.path()).expect("input").widget().disabled());
    }
}

mod generalized_defaults {
    use super::*;

    #[derive(Bound)]
    #[kind(name = "aether.ui.test.compact_form")]
    struct CompactForm {
        flag: bool,
        level: f32,
        draft: String,
        tab: u32,
        ui: Screen,
    }

    impl Controls for CompactForm {}

    #[aethereal_ui::events]
    impl CompactForm {
        fn click(&mut self, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
            self.flag = !self.flag;
            Ok(())
        }

        fn toggle(&mut self, _: &mut Turn<'_, Self>, on: bool) -> Result<(), Fault> {
            self.flag = on;
            Ok(())
        }

        fn slide(&mut self, _: &mut Turn<'_, Self>, value: f32) -> Result<(), Fault> {
            self.level = value;
            Ok(())
        }

        fn commit(&mut self, _: &mut Turn<'_, Self>, value: f32) -> Result<(), Fault> {
            self.level = value;
            Ok(())
        }

        fn edit(&mut self, _: &mut Turn<'_, Self>, text: String) -> Result<(), Fault> {
            self.draft = text;
            Ok(())
        }

        fn open_tab(&mut self, _: &mut Turn<'_, Self>, tab: u32) -> Result<(), Fault> {
            self.tab = tab;
            Ok(())
        }
    }

    #[actor(with(crate::screen))]
    impl CompactForm {
        fn begin(_: Blank) -> Result<Self, Fault> {
            Ok(Self { flag: false, level: 0.4, draft: String::new(), tab: 0, ui: unlaid() })
        }
    }

    aethereal_ui::view! { CompactForm, ui,
        Column {
            Button { .., name: btn, click => self.click(), Text { "Go" } }
            Toggle { .., name: toggle, on: self.flag, change => self.toggle() }
            Slider { .., name: slider, value: self.level, change => self.slide(), commit => self.commit() }
            TextInput { .., name: input, text: self.draft, placeholder: "Search", change => self.edit() }
            Tabs { .., name: tabs, selected: self.tab, change => self.open_tab(),
                Tab { title: "One", Text { "1" } }
            }
            Popup { .., name: popup,
                Text { "Open" }
                Text { "Body" }
            }
            Scroll { .., name: scroll,
                Text { "Line" }
            }
        }
    }

    #[test]
    fn view_macro_rest_defaults_work_on_generic_and_plain_stock_widgets() {
        // Catches `..` in view! failing on generic event widgets (whose screen event enum is not Default) or
        // duplicating event fields written with `=>`.
        let form = CompactForm { flag: false, level: 0.4, draft: String::new(), tab: 0, ui: unlaid() };
        let tree = View::view(&form);
        for path in [
            CompactFormNode::Btn.path(),
            CompactFormNode::Toggle.path(),
            CompactFormNode::Slider.path(),
            CompactFormNode::Input.path(),
            CompactFormNode::Tabs.path(),
            CompactFormNode::Popup.path(),
            CompactFormNode::Scroll.path(),
        ] {
            assert!(tree.find(&path).is_some(), "expected node at {path:?}");
        }
    }
}

mod widget_v2_and_ergonomics {
    use super::*;
    use crate::fonts::{Fonts, Texts};
    use crate::input::{Input, Pointing};
    use crate::widget::Laid;
    use aethereal_math::{Rect2, Vec2};

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
    #[kind(name = "aether.ui.test.mode")]
    enum Mode {
        #[default]
        Light,
        Dark,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct ChoiceRow {
        id: u32,
        label: Str,
    }

    aethereal_ui::style! {
        root_box {
            width: Length::Share(1.0),
            height: Length::Share(1.0),
            padding: Edges::all(Space::Pixels(16.0)),
            gap: Gap { columns: Space::Pixels(8.0), rows: Space::Pixels(8.0) },
            background: rgb(20, 22, 28),
        }
        card_shell(active: bool) {
            padding: Edges::all(Space::Pixels(6.0)),
            background: if active { rgb(48, 56, 72) } else { rgb(30, 34, 42) },
            border: Border { width: 1.0, colour: rgb(90, 96, 112) },
        }
        plain_btn {
            min_width: Length::Pixels(80.0),
            min_height: Length::Pixels(28.0),
            padding: Edges::all(Space::Pixels(6.0)),
            background: rgb(42, 48, 60),
            border: Border { width: 1.0, colour: rgb(100, 110, 130) },
        }
        light_text(muted: bool) {
            font_size: 13.0,
            colour: if muted { rgb(175, 182, 196) } else { rgb(240, 242, 246) },
        }
    }

    aethereal_ui::widget! {
        /// Composite proving `children` slot, conditional visibility on `open`, and default prop values without `raises`.
        struct CollapsibleCard {
            title: Str,
            open: bool = false,
            highlighted: bool = false,
        }

        Column { style: card_shell(highlighted),
            Text { style: light_text(false), text: title }
            Column { show: open && !children.is_empty(), children }
        }
    }

    aethereal_ui::widget! {
        /// Composite proving parameterized `raises choose(u32);`, forwarded `raises slide(f32);`, `children` slot,
        /// and default prop values (`DefaultWith<E>`) with `raises`.
        struct OptionPicker {
            rows: Vec<ChoiceRow>,
            value: f32 = 0.5,
            disabled: bool = false,
        }
        raises choose(u32), slide(f32);

        Column {
            Row { show: !children.is_empty(), children }
            Column { items: rows as row key row.id,
                Button { style: plain_btn, disabled: disabled, click => choose(row.id),
                    Text { style: light_text(disabled), text: row.label }
                }
            }
            Slider { .., value: value, change => slide }
        }
    }

    #[derive(Debug, Clone, PartialEq, Plain)]
    #[kind(name = "aether.ui.test.ergo_poke")]
    enum ErgoPoke {
        Pick(u32),
        Slide(f32),
        SetDark,
        Bump(u32),
    }

    #[derive(Bound)]
    #[kind(name = "aether.ui.test.ergonomics_screen")]
    struct ErgonomicsScreen {
        mode: Mode,
        open: bool,
        ready: bool,
        locked: bool,
        picked: u32,
        slid: f32,
        tip_text: String,
        clicks: u32,
        ui: Screen,
    }

    impl Controls for ErgonomicsScreen {}

    impl Bootstrap<Desk> for ErgonomicsScreen {
        const SECTION: &'static str = "ergonomics";
        type Settings = ();
        type Needs = ();
        type Provides = ();

        async fn bootstrap((): (), (): (), cx: &mut Bootstrapping<'_, Desk, Self>) -> Result<(), Unbuilt> {
            cx.begin(&(), Blank)?;
            Ok(())
        }
    }

    mod handlers_a {
        use super::{ErgonomicsScreen, Mode};

        #[aethereal_ui::events]
        impl ErgonomicsScreen {
            pub const fn set_mode(&mut self, mode: Mode) {
                self.mode = mode;
            }

            pub const fn on_pick(&mut self, id: u32) {
                self.picked = id;
            }
        }
    }

    mod handlers_b {
        use super::ErgonomicsScreen;

        #[aethereal_ui::events]
        impl ErgonomicsScreen {
            pub const fn on_slide(&mut self, value: f32) {
                self.slid = value;
            }

            pub const fn bump(&mut self, delta: u32) {
                self.clicks += delta;
            }
        }
    }

    mod toolbar_subview {
        use super::{ErgonomicsScreen, Mode, light_text, plain_btn};
        use crate::prelude::*;

        aethereal_ui::subview! { Toolbar for ErgonomicsScreen, ui,
            Row {
                Button {
                    name: mode_btn,
                    style: plain_btn,
                    click => self.set_mode(Mode::Dark),
                    Text { style: light_text(self.mode != Mode::Dark), "Dark" }
                }
                Button {
                    name: bump_btn,
                    style: plain_btn,
                    disabled: self.locked || !self.ready,
                    tooltip: if self.tip_text.is_empty() { "" } else { "Increment counter" },
                    tooltip_side: Side::Below,
                    click => self.bump(3),
                    Text { style: light_text(false), "Bump" }
                }
            }
        }
    }

    impl ErgonomicsScreen {
        #[allow(clippy::unused_self, reason = "called via self.rows() in view! markup")]
        fn rows(&self) -> Vec<ChoiceRow> {
            vec![
                ChoiceRow { id: 10, label: Str::from_static("Alpha") },
                ChoiceRow { id: 20, label: Str::from_static("Beta") },
            ]
        }
    }

    #[actor(with(crate::screen))]
    impl ErgonomicsScreen {
        fn begin(_: Blank) -> Result<Self, Fault> {
            Ok(Self {
                mode: Mode::Light,
                open: false,
                ready: true,
                locked: false,
                picked: 0,
                slid: 0.0,
                tip_text: "Increment counter".to_owned(),
                clicks: 0,
                ui: unlaid(),
            })
        }

        #[tell]
        fn poke(&mut self, msg: ErgoPoke, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let raised = match msg {
                ErgoPoke::Pick(id) => Raised::Index(ErgonomicsScreenEvent::OnPick, id),
                ErgoPoke::Slide(value) => Raised::Number(ErgonomicsScreenEvent::OnSlide, value),
                ErgoPoke::SetDark => {
                    Raised::Event(ErgonomicsScreenEvent::Toolbar(toolbar_subview::ToolbarEvent::SetMode(Mode::Dark)))
                }
                ErgoPoke::Bump(delta) => {
                    Raised::Event(ErgonomicsScreenEvent::Toolbar(toolbar_subview::ToolbarEvent::Bump(delta)))
                }
            };

            View::on(self, turn, raised)
        }
    }

    aethereal_ui::view! { ErgonomicsScreen, ui,
        Column { style: root_box,
            subview toolbar_subview::Toolbar {}
            CollapsibleCard { .., name: closed_card, title: "Default Closed",
                Text { style: light_text(false), "Hidden Body" }
            }
            CollapsibleCard { name: open_card, title: "Open Card", open: self.open, highlighted: self.mode == Mode::Dark,
                Text { style: light_text(false), "Visible Body" }
            }
            OptionPicker { .., name: picker, rows: self.rows(), choose => self.on_pick(), slide => self.on_slide(),
                Text { style: light_text(false), "Pick one" }
            }
            Text {
                name: compound_shown,
                show: (self.open || self.mode == Mode::Dark) && !self.locked,
                style: light_text(if self.locked { true } else { false }),
                "Compound Visible"
            }
        }
    }

    #[test]
    fn widget_v2_children_defaults_conditions_relay_and_multi_impl_events_work() -> Result<(), Unheard> {
        // Catches broken `children` slot gating, `Default`/`DefaultWith` rest expansion on custom `widget!`,
        // parameterized `raises choose(u32)` relay rewriting, compound `&&`/`||`/`!` conditions, `StyleArg`
        // `==`/`if`, `tooltip:` path stability, and multi-impl `#[events]` dispatch without `__*EventArgs`.
        let mut screen = ErgonomicsScreen {
            mode: Mode::Light,
            open: false,
            ready: true,
            locked: false,
            picked: 0,
            slid: 0.0,
            tip_text: "Increment counter".to_owned(),
            clicks: 0,
            ui: unlaid(),
        };

        let closed_tree = View::view(&screen);
        let closed_node = closed_tree.find(&ErgonomicsScreenNode::ClosedCard.path()).expect("closed card");
        assert_eq!(closed_node.children().len(), 1, "default open=false must hide slotted children column");
        assert!(closed_tree.find(&ErgonomicsScreenNode::CompoundShown.path()).is_none());

        let bump_path = ErgonomicsScreenNode::Toolbar(toolbar_subview::ToolbarNode::BumpBtn).path();
        assert!(closed_tree.find(&bump_path).is_some(), "named button inside tooltip shorthand keeps exact path");
        assert!(!closed_tree.find(&bump_path).expect("bump").widget().disabled());

        // Trigger the second Button ("Beta", id = 20) inside OptionPicker directly and verify Relay emits
        // `Raised::Index(ErgonomicsScreenEvent::OnPick, 20)`.
        let picker_node = closed_tree.find(&ErgonomicsScreenNode::Picker.path()).expect("picker");
        let list_col = &picker_node.children()[1];
        let beta_button = &list_col.children()[1];
        let mut state = beta_button.widget().first_state();
        let mut raised = Vec::new();
        let mut clips = Vec::new();
        let mut selecting = Vec::new();
        let fonts = Fonts::default();
        let mut texts = Texts::default();
        let mut measuring = fonts.measuring(&mut texts, 1.0);
        let rect = Rect2::from_origin_size(Vec2::ZERO, Vec2::new(80.0, 28.0));
        let laid = Laid { rect, content: rect, clip: rect, scale: 1.0, bar: crate::Span::WHOLE, extent: Vec2::ZERO };
        let style = Style::default();
        let mut input = Input::new(&style, laid, &mut measuring, (&mut raised, &mut clips, &mut selecting));
        beta_button.widget().pointed(&mut state, Pointing::Entered, &mut input);
        beta_button.widget().pointed(
            &mut state,
            Pointing::Down { at: Vec2::new(10.0, 10.0), button: aethereal_window::Button::Main, presses: 1 },
            &mut input,
        );
        beta_button.widget().pointed(
            &mut state,
            Pointing::Up { at: Vec2::new(10.0, 10.0), button: aethereal_window::Button::Main, over: true },
            &mut input,
        );
        let typed: Vec<_> = raised.into_iter().filter_map(|r| r.typed::<ErgonomicsScreenEvent>().ok()).collect();
        assert_eq!(typed, vec![Raised::Index(ErgonomicsScreenEvent::OnPick, 20)]);

        // Flip locked -> compound `self.locked || !self.ready` disables bump_btn, and empty tooltip preserves path.
        screen.locked = true;
        screen.tip_text.clear();
        screen.open = true;
        let open_tree = View::view(&screen);
        let open_node = open_tree.find(&ErgonomicsScreenNode::OpenCard.path()).expect("open card");
        assert_eq!(open_node.children().len(), 2, "open=true reveals slotted children column");
        assert!(open_tree.find(&ErgonomicsScreenNode::CompoundShown.path()).is_none(), "&& !self.locked hides node");
        assert!(open_tree.find(&bump_path).expect("bump with empty tip").widget().disabled());

        screen.locked = false;
        let visible_tree = View::view(&screen);
        assert!(visible_tree.find(&ErgonomicsScreenNode::CompoundShown.path()).is_some());

        // Exercise full actor View::on dispatch across both #[events] impl modules.
        let program = Desk::program()
            .with_cycle::<(Tick, Prepare, Render)>()
            .root::<Windows>()
            .root::<Renderer>()
            .root::<ErgonomicsScreen>();
        let mut harness = Harness::of(program)?;
        let actor = harness.root::<ErgonomicsScreen>();
        for poke in [ErgoPoke::Pick(20), ErgoPoke::Slide(0.75), ErgoPoke::SetDark, ErgoPoke::Bump(3)] {
            harness.tell(actor, &poke)?;
        }
        harness.settle();

        let state = harness.state(actor)?;
        assert_eq!(state.picked, 20);
        assert!((state.slid - 0.75).abs() < f32::EPSILON);
        assert_eq!(state.mode, Mode::Dark);
        assert_eq!(state.clicks, 3);
        Ok(())
    }
}

mod nested_relay_isolation {
    use super::*;
    use crate::fonts::{Fonts, Texts};
    use crate::input::Input;
    use crate::view::View;
    use crate::{Laid, Pointing};
    use aethereal_math::{Rect2, Vec2};
    use aethereal_window::Button as MouseButton;

    fn box_style() -> Style {
        Style { width: Length::Pixels(120.0), height: Length::Pixels(30.0), ..Style::default() }
    }

    fn text_style() -> Style {
        Style { colour: Colour::opaque(0.9, 0.9, 0.9), ..Style::default() }
    }

    aethereal_ui::widget! {
        struct OuterSlotWidget {}
        raises outer(u32);

        Column {
            Button { style: box_style, click => outer(10),
                Text { style: text_style, "Outer Own" }
            }
            // Deliberately place caller `children` directly inside an element with parameterized `raises`.
            Button { style: box_style, click => outer(20),
                children
            }
        }
    }

    aethereal_ui::widget! {
        struct InnerParamWidget {}
        raises inner_outer(u32), inner_child(u32);

        OuterSlotWidget {
            outer => inner_outer(99),
            Button { style: box_style, click => inner_child(77),
                Text { style: text_style, "Inner Param" }
            }
        }
    }

    aethereal_ui::widget! {
        struct InnerUnitWidget {}
        raises unit_outer, unit_child;

        OuterSlotWidget {
            outer => unit_outer,
            Button { style: box_style, click => unit_child,
                Text { style: text_style, "Inner Unit" }
            }
        }
    }

    aethereal_ui::widget! {
        struct WrapperWidget {}
        raises wrapped_outer(u32), wrapped_child(u32);

        InnerUnitWidget {
            unit_outer => wrapped_outer(44),
            unit_child => wrapped_child(55),
        }
    }

    #[derive(Bound)]
    #[kind(name = "aether.ui.test.nested_relay_screen")]
    struct NestedRelayScreen {
        outer_events: Vec<u32>,
        direct_child_events: Vec<u32>,
        inner_outer_events: Vec<u32>,
        inner_child_events: Vec<u32>,
        wrapped_outer_events: Vec<u32>,
        wrapped_child_events: Vec<u32>,
        ui: Screen,
    }

    impl Controls for NestedRelayScreen {}

    #[aethereal_ui::events]
    impl NestedRelayScreen {
        fn on_outer(&mut self, value: u32) {
            self.outer_events.push(value);
        }

        fn on_direct_child(&mut self, value: u32) {
            self.direct_child_events.push(value);
        }

        fn on_inner_outer(&mut self, value: u32) {
            self.inner_outer_events.push(value);
        }

        fn on_inner_child(&mut self, value: u32) {
            self.inner_child_events.push(value);
        }

        fn on_wrapped_outer(&mut self, value: u32) {
            self.wrapped_outer_events.push(value);
        }

        fn on_wrapped_child(&mut self, value: u32) {
            self.wrapped_child_events.push(value);
        }
    }

    #[actor(with(crate::screen))]
    impl NestedRelayScreen {
        fn begin(_: Blank) -> Result<Self, Fault> {
            Ok(Self {
                outer_events: Vec::new(),
                direct_child_events: Vec::new(),
                inner_outer_events: Vec::new(),
                inner_child_events: Vec::new(),
                wrapped_outer_events: Vec::new(),
                wrapped_child_events: Vec::new(),
                ui: unlaid(),
            })
        }
    }

    aethereal_ui::view! { NestedRelayScreen, ui,
        Column {
            // 1. Direct OuterSlotWidget wrapping a direct Button child.
            OuterSlotWidget { name: direct_outer, outer => self.on_outer(),
                Button { style: box_style, click => self.on_direct_child(123),
                    Text { style: text_style, "Direct Child" }
                }
            }
            // 2. InnerParamWidget passing a parameterized Button through OuterSlotWidget's `children` slot.
            InnerParamWidget {
                name: nested_param,
                inner_outer => self.on_inner_outer(),
                inner_child => self.on_inner_child(),
            }
            // 3. 3-level CarryTag collision test: WrapperWidget instantiates InnerUnitWidget<CarryTag>, whose
            //    own Button<CarryTag(0)> passes through OuterSlotWidget's `children` slot.
            WrapperWidget {
                name: nested_unit_wrapper,
                wrapped_outer => self.on_wrapped_outer(),
                wrapped_child => self.on_wrapped_child(),
            }
        }
    }

    fn click_node(node: &Node) -> Vec<Raised<NestedRelayScreenEvent>> {
        let fonts = Fonts::default();
        let mut texts = Texts::default();
        let mut measuring = fonts.measuring(&mut texts, 1.0);
        let style = Style::default();
        let rect = Rect2::from_origin_size(Vec2::ZERO, Vec2::new(120.0, 30.0));
        let laid = Laid { rect, content: rect, clip: rect, scale: 1.0, bar: crate::Span::WHOLE, extent: Vec2::ZERO };
        let mut state = node.widget().first_state();
        let mut raised = Vec::new();
        let mut clips = Vec::new();
        let mut selecting = Vec::new();
        let mut input = Input::new(&style, laid, &mut measuring, (&mut raised, &mut clips, &mut selecting));
        node.widget().pointed(&mut state, Pointing::Entered, &mut input);
        node.widget().pointed(
            &mut state,
            Pointing::Down { at: Vec2::new(10.0, 10.0), button: MouseButton::Main, presses: 1 },
            &mut input,
        );
        node.widget().pointed(
            &mut state,
            Pointing::Up { at: Vec2::new(10.0, 10.0), button: MouseButton::Main, over: true },
            &mut input,
        );
        raised.into_iter().map(|item| item.typed::<NestedRelayScreenEvent>().expect("typed screen event")).collect()
    }

    #[test]
    fn nested_widget_in_children_does_not_steal_carry_tag_or_wrap_caller_children() {
        // Catches OuterSlotWidget's relay walking into caller `children` and either:
        // (a) stealing InnerUnitWidget's `Button<CarryTag(0)>`, or
        // (b) wrapping caller buttons/passive nodes in redundant `Relay` boxes.
        let screen = NestedRelayScreen {
            outer_events: Vec::new(),
            direct_child_events: Vec::new(),
            inner_outer_events: Vec::new(),
            inner_child_events: Vec::new(),
            wrapped_outer_events: Vec::new(),
            wrapped_child_events: Vec::new(),
            ui: unlaid(),
        };
        let tree = View::view(&screen);

        // 1. Direct OuterSlotWidget: ONLY its 2 internal buttons have Relays; direct_child_btn has 0.
        let direct_outer = tree.find(&NestedRelayScreenNode::DirectOuter.path()).expect("direct outer");
        assert_eq!(direct_outer.relay_count(), 2, "only OuterSlotWidget's 2 internal buttons should be relayed");
        let direct_child = &direct_outer.children()[1].children()[0];
        assert!(!direct_child.widget().is_relay(), "caller child Button must never be wrapped in Relay");
        let direct_own_events = click_node(&direct_outer.children()[0]);
        assert_eq!(direct_own_events, vec![Raised::Index(NestedRelayScreenEvent::OnOuter, 10)]);
        let direct_child_events = click_node(direct_child);
        assert_eq!(direct_child_events, vec![Raised::Event(NestedRelayScreenEvent::OnDirectChild(123))]);

        // 2. InnerParamWidget -> OuterSlotWidget: 2 outer buttons + 1 inner button = 3 relays total.
        let nested_param = tree.find(&NestedRelayScreenNode::NestedParam.path()).expect("nested param");
        assert_eq!(nested_param.relay_count(), 3, "only the 2 outer buttons and 1 inner button should be relayed");
        let param_outer_own = &nested_param.children()[0];
        let param_inner_btn = &nested_param.children()[1].children()[0];
        assert_eq!(click_node(param_outer_own), vec![Raised::Index(NestedRelayScreenEvent::OnInnerOuter, 99)]);
        assert_eq!(click_node(param_inner_btn), vec![Raised::Index(NestedRelayScreenEvent::OnInnerChild, 77)]);

        // 3. 3-level CarryTag collision: WrapperWidget -> InnerUnitWidget<CarryTag> -> OuterSlotWidget{children}.
        //    OuterSlotWidget's own buttons must fire wrapped_outer(44), while InnerUnitWidget's Button<CarryTag(0)>
        //    passed through OuterSlotWidget's `children` slot must fire wrapped_child(55) — NEVER stolen as outer(10/20)!
        let wrapped = tree.find(&NestedRelayScreenNode::NestedUnitWrapper.path()).expect("nested unit wrapper");
        assert_eq!(wrapped.relay_count(), 3, "2 outer buttons + 1 inner unit button = 3 relays total");
        let wrapped_outer_own = &wrapped.children()[0];
        let wrapped_outer_wrap = &wrapped.children()[1];
        let wrapped_inner_btn = &wrapped.children()[1].children()[0];
        assert_eq!(click_node(wrapped_outer_own), vec![Raised::Index(NestedRelayScreenEvent::OnWrappedOuter, 44)]);
        assert_eq!(click_node(wrapped_outer_wrap), vec![Raised::Index(NestedRelayScreenEvent::OnWrappedOuter, 44)]);
        assert_eq!(
            click_node(wrapped_inner_btn),
            vec![Raised::Index(NestedRelayScreenEvent::OnWrappedChild, 55)],
            "OuterSlotWidget must never steal InnerUnitWidget's CarryTag(0) passed through `children`"
        );
    }
}

#[allow(clippy::disallowed_methods, clippy::print_stdout, clippy::cast_precision_loss)]
mod relay_stress_bench {
    use super::*;
    use crate::screen::Outcome;
    use crate::widgets::{Popup, Trigger};
    use aethereal_actor::{Services, Time};
    use aethereal_substrate::harness::Steps;
    use aethereal_substrate::{Inline, InlineBlocking, Jobs};
    use aethereal_window::InitialWindows;
    use core::hint::black_box;
    use core::time::Duration;
    use std::sync::Arc;
    use std::time::Instant;

    fn count_nodes_and_relays(node: &Node) -> (usize, usize) {
        let mut total = 0_usize;
        let mut relays = 0_usize;
        let mut stack = vec![node];
        while let Some(current) = stack.pop() {
            total += 1;
            if current.widget().is_relay() {
                relays += 1;
            }
            for child in current.children() {
                stack.push(child);
            }
        }
        (total, relays)
    }

    #[derive(Debug, Clone, PartialEq, Eq, Plain)]
    #[kind(name = "aether.ui.test.bench_entry")]
    struct BenchEntry {
        id: u32,
        label: Str,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
    #[kind(name = "aether.ui.test.bench_cmd")]
    enum BenchCmd {
        MeasureTreeAndUnchanged,
        StepOneChange(u32),
    }

    #[derive(Debug, Default, Clone, PartialEq, Plain)]
    #[kind(name = "aether.ui.test.bench_stats")]
    struct BenchStats {
        total_nodes: u32,
        relay_count: u32,
        build_total_nanos: u64,
        build_iters: u32,
        unchanged_total_nanos: u64,
        unchanged_iters: u32,
        unchanged_layouts: u32,
        unchanged_nonempty_orders: u32,
        change_total_nanos: u64,
        change_iters: u32,
        change_layouts: u32,
        change_text_writes: u32,
        change_text_creates: u32,
        change_inst_writes: u32,
        change_inst_creates: u32,
        change_lists: u32,
        change_total_orders: u32,
    }

    fn panel_style() -> Style {
        Style { width: Length::Pixels(400.0), background: Colour::opaque(0.1, 0.1, 0.12), ..Style::default() }
    }

    fn row_style() -> Style {
        Style {
            width: Length::Pixels(380.0),
            height: Length::Pixels(24.0),
            padding: Edges::all(Space::Pixels(2.0)),
            ..Style::default()
        }
    }

    fn label_style() -> Style {
        Style { colour: Colour::opaque(0.92, 0.92, 0.95), ..Style::default() }
    }

    fn make_entries() -> Vec<BenchEntry> {
        (0..5_u32).map(|id| BenchEntry { id, label: Str::copy_str(&format!("Action {id}")) }).collect()
    }

    fn make_rows(count: u32) -> Vec<BenchEntry> {
        (0..count).map(|id| BenchEntry { id, label: Str::copy_str(&format!("Item {id:04}")) }).collect()
    }

    fn record_order_counts(stats: &mut BenchStats, debug: &str) {
        let writes = debug.matches("WriteText(").count()
            + debug.matches("UpdateText(").count()
            + debug.matches("MoveText(").count()
            + debug.matches("RewrapText(").count();
        let creates = debug.matches("Text(CreateText").count();
        let inst_writes = debug.matches("WriteInstances {").count();
        let inst_creates = debug.matches("Instances {").count();
        let lists = debug.matches("List([").count();
        stats.change_text_writes += u32::try_from(writes).unwrap_or(0);
        stats.change_text_creates += u32::try_from(creates).unwrap_or(0);
        stats.change_inst_writes += u32::try_from(inst_writes).unwrap_or(0);
        stats.change_inst_creates += u32::try_from(inst_creates).unwrap_or(0);
        stats.change_lists += u32::try_from(lists).unwrap_or(0);
        stats.change_total_orders += u32::try_from(writes + creates + inst_writes + inst_creates + lists).unwrap_or(0);
    }

    aethereal_ui::widget! {
        struct BenchContextMenu {
            entries: Vec<BenchEntry>,
        }
        raises choose(u32);

        Popup { .., trigger: Trigger::Secondary, side: Side::Below, modal: false, inside: Inside::Closes,
            Stack { children }
            Column { style: panel_style, items: entries as entry key entry.id,
                Button { style: row_style, click => choose(entry.id),
                    Text { style: label_style, text: entry.label }
                }
            }
        }
    }

    aethereal_ui::widget! {
        struct BenchStudioPane {
            entries: Vec<BenchEntry>,
        }
        raises pane_choose(u32);

        BenchContextMenu {
            entries: entries,
            choose => pane_choose(7),
            children
        }
    }

    aethereal_ui::widget! {
        struct BenchRows {
            rows: Vec<BenchEntry>,
        }
        raises row_click;

        Column { style: panel_style, items: rows as row key row.id,
            Button {
                style: row_style,
                tooltip: "Row tooltip",
                click => row_click,
                Text { style: label_style, text: row.label }
            }
        }
    }

    #[derive(Bound)]
    #[kind(name = "aether.ui.test.bench_direct_screen")]
    struct DirectBenchScreen {
        entries: Vec<BenchEntry>,
        rows: Vec<BenchEntry>,
        last: u32,
        stats: BenchStats,
        ui: Screen,
    }

    impl Controls for DirectBenchScreen {}

    impl Bootstrap<Desk> for DirectBenchScreen {
        const SECTION: &'static str = "bench_direct";
        type Settings = ();
        type Needs = (InitialWindows,);
        type Provides = ();

        async fn bootstrap(
            (): (),
            (windows,): (InitialWindows,),
            cx: &mut Bootstrapping<'_, Desk, Self>,
        ) -> Result<(), Unbuilt> {
            cx.begin(&(), Frame::Main(windows.first().id()))?;
            Ok(())
        }
    }

    #[aethereal_ui::events]
    impl DirectBenchScreen {
        fn on_choose(&mut self, id: u32) {
            self.last = id;
        }

        fn on_row(&mut self) {
            self.last = self.last.wrapping_add(1);
        }
    }

    #[actor(with(crate::screen))]
    impl DirectBenchScreen {
        fn begin(frame: Frame, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            let ui = Screen::begin(Target::of::<Interface>(frame), Viewport::window(1280, 900, 1.0), turn)?;
            Ok(Self { entries: make_entries(), rows: make_rows(250), last: 0, stats: BenchStats::default(), ui })
        }

        #[tell]
        fn cmd(&mut self, cmd: BenchCmd, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let now = Time::from_nanos(1_000_000_000);
            match cmd {
                BenchCmd::MeasureTreeAndUnchanged => {
                    let sample = View::view(self);
                    let root = sample.find(&KeyPath::of(&[Segment::Place(0)])).expect("root node");
                    let (total, relays) = count_nodes_and_relays(root);
                    self.stats.total_nodes = u32::try_from(total).unwrap_or(u32::MAX);
                    self.stats.relay_count = u32::try_from(relays).unwrap_or(u32::MAX);

                    for _ in 0..10 {
                        let _ = black_box(View::view(self));
                    }
                    let build_iters = 100_u32;
                    let t0 = Instant::now();
                    for _ in 0..build_iters {
                        let _ = black_box(View::view(self));
                    }
                    self.stats.build_total_nanos = u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX);
                    self.stats.build_iters = build_iters;

                    let unchanged_iters = 100_u32;
                    let t1 = Instant::now();
                    for _ in 0..unchanged_iters {
                        let tree = View::view(self);
                        let prepared = self.ui.prepare_at(tree, &[], now);
                        if prepared.outcome == Outcome::Laid {
                            self.stats.unchanged_layouts += 1;
                        }
                        if !prepared.orders.is_empty() {
                            self.stats.unchanged_nonempty_orders += 1;
                        }
                    }
                    self.stats.unchanged_total_nanos = u64::try_from(t1.elapsed().as_nanos()).unwrap_or(u64::MAX);
                    self.stats.unchanged_iters = unchanged_iters;
                }
                BenchCmd::StepOneChange(step) => {
                    self.rows[5].label = Str::copy_str(&format!("Item 0005 v{step}"));
                    let t0 = Instant::now();
                    let tree = View::view(self);
                    let prepared = self.ui.prepare_at(tree, &[], now);
                    self.stats.change_total_nanos += u64::try_from(t0.elapsed().as_nanos()).unwrap_or(0);
                    self.stats.change_iters += 1;
                    if prepared.outcome == Outcome::Laid {
                        self.stats.change_layouts += 1;
                    }
                    let debug = format!("{:?}", prepared.orders);
                    record_order_counts(&mut self.stats, &debug);
                    prepared.orders.send(turn)?;
                }
            }
            Ok(())
        }
    }

    aethereal_ui::view! { DirectBenchScreen, ui,
        BenchContextMenu { entries: self.entries.clone(), choose => self.on_choose(),
            BenchRows { rows: self.rows.clone(), row_click => self.on_row() }
        }
    }

    #[derive(Bound)]
    #[kind(name = "aether.ui.test.bench_nested_screen")]
    struct NestedBenchScreen {
        entries: Vec<BenchEntry>,
        rows: Vec<BenchEntry>,
        last: u32,
        stats: BenchStats,
        ui: Screen,
    }

    impl Controls for NestedBenchScreen {}

    impl Bootstrap<Desk> for NestedBenchScreen {
        const SECTION: &'static str = "bench_nested";
        type Settings = ();
        type Needs = (InitialWindows,);
        type Provides = ();

        async fn bootstrap(
            (): (),
            (windows,): (InitialWindows,),
            cx: &mut Bootstrapping<'_, Desk, Self>,
        ) -> Result<(), Unbuilt> {
            cx.begin(&(), Frame::Main(windows.first().id()))?;
            Ok(())
        }
    }

    #[aethereal_ui::events]
    impl NestedBenchScreen {
        fn on_pane_choose(&mut self, id: u32) {
            self.last = id;
        }

        fn on_row(&mut self) {
            self.last = self.last.wrapping_add(1);
        }
    }

    #[actor(with(crate::screen))]
    impl NestedBenchScreen {
        fn begin(frame: Frame, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
            let ui = Screen::begin(Target::of::<Interface>(frame), Viewport::window(1280, 900, 1.0), turn)?;
            Ok(Self { entries: make_entries(), rows: make_rows(250), last: 0, stats: BenchStats::default(), ui })
        }

        #[tell]
        fn cmd(&mut self, cmd: BenchCmd, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
            let now = Time::from_nanos(1_000_000_000);
            match cmd {
                BenchCmd::MeasureTreeAndUnchanged => {
                    let sample = View::view(self);
                    let root = sample.find(&KeyPath::of(&[Segment::Place(0)])).expect("root node");
                    let (total, relays) = count_nodes_and_relays(root);
                    self.stats.total_nodes = u32::try_from(total).unwrap_or(u32::MAX);
                    self.stats.relay_count = u32::try_from(relays).unwrap_or(u32::MAX);

                    for _ in 0..10 {
                        let _ = black_box(View::view(self));
                    }
                    let build_iters = 100_u32;
                    let t0 = Instant::now();
                    for _ in 0..build_iters {
                        let _ = black_box(View::view(self));
                    }
                    self.stats.build_total_nanos = u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX);
                    self.stats.build_iters = build_iters;

                    let unchanged_iters = 100_u32;
                    let t1 = Instant::now();
                    for _ in 0..unchanged_iters {
                        let tree = View::view(self);
                        let prepared = self.ui.prepare_at(tree, &[], now);
                        if prepared.outcome == Outcome::Laid {
                            self.stats.unchanged_layouts += 1;
                        }
                        if !prepared.orders.is_empty() {
                            self.stats.unchanged_nonempty_orders += 1;
                        }
                    }
                    self.stats.unchanged_total_nanos = u64::try_from(t1.elapsed().as_nanos()).unwrap_or(u64::MAX);
                    self.stats.unchanged_iters = unchanged_iters;
                }
                BenchCmd::StepOneChange(step) => {
                    self.rows[5].label = Str::copy_str(&format!("Item 0005 v{step}"));
                    let t0 = Instant::now();
                    let tree = View::view(self);
                    let prepared = self.ui.prepare_at(tree, &[], now);
                    self.stats.change_total_nanos += u64::try_from(t0.elapsed().as_nanos()).unwrap_or(0);
                    self.stats.change_iters += 1;
                    if prepared.outcome == Outcome::Laid {
                        self.stats.change_layouts += 1;
                    }
                    let debug = format!("{:?}", prepared.orders);
                    record_order_counts(&mut self.stats, &debug);
                    prepared.orders.send(turn)?;
                }
            }
            Ok(())
        }
    }

    aethereal_ui::view! { NestedBenchScreen, ui,
        BenchStudioPane { entries: self.entries.clone(), pane_choose => self.on_pane_choose(),
            BenchRows { rows: self.rows.clone(), row_click => self.on_row() }
        }
    }

    fn print_stats(name: &str, stats: &BenchStats) {
        let build_us = (stats.build_total_nanos as f64) / 1_000.0 / f64::from(stats.build_iters.max(1));
        let unchanged_us = (stats.unchanged_total_nanos as f64) / 1_000.0 / f64::from(stats.unchanged_iters.max(1));
        let change_us = (stats.change_total_nanos as f64) / 1_000.0 / f64::from(stats.change_iters.max(1));
        let denom = f64::from(stats.change_iters.max(1));
        println!(
            "BENCH [{name}]: nodes={}, relays={}, tree_build={build_us:.1}us/frame, \
             prepare_unchanged={unchanged_us:.1}us/frame (layouts={}/{}, nonempty_orders={}), \
             prepare_1item={change_us:.1}us/frame (layouts={}/{}, orders={:.1}/f [text_writes={:.1}, \
             text_creates={:.1}, inst_writes={:.1}, inst_creates={:.1}, lists={:.1}])",
            stats.total_nodes,
            stats.relay_count,
            stats.unchanged_layouts,
            stats.unchanged_iters,
            stats.unchanged_nonempty_orders,
            stats.change_layouts,
            stats.change_iters,
            f64::from(stats.change_total_orders) / denom,
            f64::from(stats.change_text_writes) / denom,
            f64::from(stats.change_text_creates) / denom,
            f64::from(stats.change_inst_writes) / denom,
            f64::from(stats.change_inst_creates) / denom,
            f64::from(stats.change_lists) / denom,
        );
    }

    #[test]
    #[ignore = "stress benchmark run explicitly with --profile fast -- --ignored --nocapture"]
    fn bench_widget_v2_relay_and_tooltip_1000_nodes() {
        let program_direct = Desk::program()
            .with_cycle::<(Tick, Prepare, Render)>()
            .root::<Windows>()
            .root::<Renderer>()
            .root::<DirectBenchScreen>();
        let mut harness_direct = Harness::of(program_direct).expect("direct harness");
        Steps::engine(harness_direct.host())
            .set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))) as Arc<dyn Jobs>);
        Steps::engine(harness_direct.host()).set_blocking(Arc::new(InlineBlocking));
        let direct = harness_direct.root::<DirectBenchScreen>();
        for _ in 0..4 {
            harness_direct.advance(Duration::from_millis(16));
            harness_direct.settle();
        }
        harness_direct.tell(direct, &BenchCmd::MeasureTreeAndUnchanged).expect("measure direct");
        harness_direct.settle();
        for step in 0..50_u32 {
            harness_direct.tell(direct, &BenchCmd::StepOneChange(step)).expect("step direct");
            harness_direct.settle();
        }
        let direct_stats = harness_direct.state(direct).expect("direct state").stats.clone();
        print_stats("direct_context_menu_1264_nodes", &direct_stats);

        let program_nested = Desk::program()
            .with_cycle::<(Tick, Prepare, Render)>()
            .root::<Windows>()
            .root::<Renderer>()
            .root::<NestedBenchScreen>();
        let mut harness_nested = Harness::of(program_nested).expect("nested harness");
        Steps::engine(harness_nested.host())
            .set_jobs(Arc::new(Inline::new(Arc::new(Services::none()))) as Arc<dyn Jobs>);
        Steps::engine(harness_nested.host()).set_blocking(Arc::new(InlineBlocking));
        let nested = harness_nested.root::<NestedBenchScreen>();
        for _ in 0..4 {
            harness_nested.advance(Duration::from_millis(16));
            harness_nested.settle();
        }
        harness_nested.tell(nested, &BenchCmd::MeasureTreeAndUnchanged).expect("measure nested");
        harness_nested.settle();
        for step in 0..50_u32 {
            harness_nested.tell(nested, &BenchCmd::StepOneChange(step)).expect("step nested");
            harness_nested.settle();
        }
        let nested_stats = harness_nested.state(nested).expect("nested state").stats.clone();
        print_stats("nested_widget_context_menu_1264_nodes", &nested_stats);
    }
}
