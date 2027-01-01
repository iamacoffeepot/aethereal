//! [`TreeView`] and [`TreeRow`]: studio hierarchy outliner for SDF CSG trees, scene graphs, and file trees (ADR-0060).
//!
//! Operates on flat pre-flattened visible rows ([`TreeItem`]) so large hierarchies (1,000+ nodes) work seamlessly
//! inside [`Scroll`]'s windowed virtualization (`items: ... key item.id`), building only the visible rows. Each row
//! draws per-depth 1px vertical indent guides, a clickable expand/collapse chevron, modifier-aware row selection
//! (`Shift` range / `Ctrl`/`Cmd` additive via [`TreeSelect`]), optional trailing visibility and lock toggles, and
//! deterministic `Up`/`Down`/`Left`/`Right` keyboard navigation via [`tree_navigate`].

use super::{Fill, paint};
use crate::icons::Icon;
use crate::palette::{Ink, Palette, Surface};
use crate::styles::{RADIUS_CONTROL_PIXELS, mono_small};
use aethereal_data::Plain;
use aethereal_math::{Rect2, Vec2};
use aethereal_render::draw_list::Pointer;
use aethereal_render::text::Colour;
use aethereal_ui::__private::CarryTag;
use aethereal_ui::prelude::*;
use aethereal_ui::widgets::ring;
use aethereal_ui::{
    Arrange, Axis, Draws, Element, Event, Handed, Hears, Input, ItemKey, Key, KeyCode, KeyPath, Laid, Node, Pointing,
    Raised, Raises, Raising, Screen, Segment, Stateless, Style, Used, Widget,
};
use aethereal_window::{Button as MouseButton, Cursor};
use core::any::TypeId;

/// Horizontal indent width per tree nesting level in logical pixels.
pub const TREE_INDENT_PIXELS: f32 = 16.0;

/// Compact studio outliner row height in logical pixels.
pub const TREE_ROW_HEIGHT_PIXELS: f32 = 24.0;

/// Side length of the chevron and trailing badge buttons in logical pixels (above 16px hit-target floor).
const TREE_BADGE_PIXELS: f32 = 20.0;

/// Icon glyph size rendered inside tree chevrons, row icons, and trailing badges in logical pixels.
const TREE_ICON_PIXELS: f32 = 12.0;

/// One flattened visible row in a [`TreeView`] or windowed [`Scroll`] of [`TreeRow`]s.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "flat row descriptor carries independent display flags for outliner rows"
)]
pub struct TreeItem {
    pub id: u32,
    pub depth: u16,
    pub label: Str,
    pub has_children: bool,
    pub expanded: bool,
    pub selected: bool,
    pub icon: Option<Icon>,
    pub muted: bool,
    pub visible: Option<bool>,
    pub locked: Option<bool>,
}

impl TreeItem {
    /// Creates a leaf tree row with `id`, nesting `depth`, and `label`.
    #[must_use]
    pub const fn new(id: u32, depth: u16, label: Str) -> Self {
        Self {
            id,
            depth,
            label,
            has_children: false,
            expanded: false,
            selected: false,
            icon: None,
            muted: false,
            visible: None,
            locked: None,
        }
    }

    /// Marks this row as a branch node with expand/collapse state `expanded`.
    #[must_use]
    pub const fn branch(mut self, expanded: bool) -> Self {
        self.has_children = true;
        self.expanded = expanded;
        self
    }

    /// Marks this row selected or unselected.
    #[must_use]
    pub const fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Sets an optional leading icon beside the row's label.
    #[must_use]
    pub const fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Marks this row visually dimmed (for example hidden or inactive scene nodes).
    #[must_use]
    pub const fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    /// Shows a trailing visibility toggle button reflecting `visible`.
    #[must_use]
    pub const fn with_visible(mut self, visible: bool) -> Self {
        self.visible = Some(visible);
        self
    }

    /// Shows a trailing lock toggle button reflecting `locked`.
    #[must_use]
    pub const fn with_locked(mut self, locked: bool) -> Self {
        self.locked = Some(locked);
        self
    }
}

/// Typed selection event payload raised when a [`TreeRow`] is clicked or activated via keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.lattice.tree_select")]
pub struct TreeSelect {
    pub id: u32,
    pub additive: bool,
    pub range: bool,
}

impl Handed for TreeSelect {
    fn handed<E>(raised: Raised<E>) -> Result<Self, Raised<E>> {
        EventData::<Self>::handed(raised).map(|data| data.0)
    }

    fn raise<E>(self, event: E) -> Raised<E> {
        EventData(self).raise(event)
    }
}

/// Directional navigation keys for [`tree_navigate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeNavKey {
    Up,
    Down,
    Left,
    Right,
}

/// Outcome computed by [`tree_navigate`] for a flat visible row list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeNavOutcome {
    /// Move selection to the visible row with this `id`.
    Select(u32),
    /// Expand the currently focused collapsed branch with this `id`.
    Expand(u32),
    /// Collapse the currently focused expanded branch with this `id`.
    Collapse(u32),
}

/// Deterministic `Up`/`Down`/`Left`/`Right` keyboard navigation over pre-flattened visible [`TreeItem`] rows.
///
/// - `Up` / `Down`: moves selection to the previous / next visible row (clamped at ends, or selects first/last if none
///   is selected).
/// - `Right`: expands a collapsed branch, or moves into the first visible child of an expanded branch.
/// - `Left`: collapses an expanded branch, or jumps to the nearest preceding parent row at `depth - 1`.
#[must_use]
pub fn tree_navigate(items: &[TreeItem], current_id: Option<u32>, key: TreeNavKey) -> Option<TreeNavOutcome> {
    if items.is_empty() {
        return None;
    }
    let current_index = current_id.and_then(|id| items.iter().position(|item| item.id == id));
    match key {
        TreeNavKey::Down => current_index.map_or_else(
            || Some(TreeNavOutcome::Select(items[0].id)),
            |index| items.get(index + 1).map(|item| TreeNavOutcome::Select(item.id)),
        ),
        TreeNavKey::Up => current_index.map_or_else(
            || items.last().map(|item| TreeNavOutcome::Select(item.id)),
            |index| index.checked_sub(1).and_then(|prev| items.get(prev)).map(|item| TreeNavOutcome::Select(item.id)),
        ),
        TreeNavKey::Right => {
            let index = current_index?;
            let current = &items[index];
            if current.has_children && !current.expanded {
                return Some(TreeNavOutcome::Expand(current.id));
            }
            if let Some(next) = items.get(index + 1) {
                if next.depth > current.depth {
                    return Some(TreeNavOutcome::Select(next.id));
                }
            }
            None
        }
        TreeNavKey::Left => {
            let index = current_index?;
            let current = &items[index];
            if current.has_children && current.expanded {
                return Some(TreeNavOutcome::Collapse(current.id));
            }
            if current.depth > 0 {
                let parent_depth = current.depth - 1;
                for ancestor in items[..index].iter().rev() {
                    if ancestor.depth == parent_depth {
                        return Some(TreeNavOutcome::Select(ancestor.id));
                    }
                }
            }
            None
        }
    }
}

/// Lightweight single-node leaf drawing `depth` subtle 1px vertical indent guide hairlines.
#[derive(Debug, Clone, Copy, PartialEq)]
struct IndentGuides {
    depth: u16,
    colour: Colour,
}

impl Widget for IndentGuides {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &Stateless, _: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        if self.depth == 0 {
            return;
        }
        let scale = laid.scale;
        let line_width = scale.max(1.0);
        let step = TREE_INDENT_PIXELS * scale;
        let half = (TREE_INDENT_PIXELS * 0.5) * scale;
        let mut fills = Vec::with_capacity(usize::from(self.depth));
        for level in 0..self.depth {
            let x = (laid.rect.min.x + f32::from(level).mul_add(step, half)).round();
            fills.push(Fill {
                area: Rect2::from_origin_size(Vec2::new(x, laid.rect.min.y), Vec2::new(line_width, laid.rect.height())),
                colour: self.colour,
            });
        }
        paint(draws, fills, laid.clip);
    }
}

const ACTION_KEYS: &[&str] = &[KeyCode::Enter.as_str(), KeyCode::NumpadEnter.as_str(), KeyCode::Space.as_str()];

const ROW_HIT_KEYS: &[&str] = &[
    KeyCode::Enter.as_str(),
    KeyCode::NumpadEnter.as_str(),
    KeyCode::Space.as_str(),
    KeyCode::ArrowLeft.as_str(),
    KeyCode::ArrowRight.as_str(),
];

/// Interactive selectable row body that reads Shift/Ctrl/Cmd modifiers on click and double-click toggles branches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TreeRowHit<E> {
    id: u32,
    has_children: bool,
    expanded: bool,
    select: Raises<E>,
    toggle_expand: Raises<E>,
}

/// Persistent hover/press state for [`TreeRowHit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "aether.lattice.tree_row_hit")]
struct TreeRowPress {
    hovered: bool,
    pressed: bool,
}

impl<E: Event> Raising for TreeRowHit<E> {
    type Event = E;
}

impl<E: Event> Widget for TreeRowHit<E> {
    type State = TreeRowPress;

    fn carries_tag(&self) -> bool {
        TypeId::of::<E>() == TypeId::of::<CarryTag>()
    }

    fn arrange(&self) -> Arrange {
        Arrange::Flex(Axis::Row)
    }

    fn draw(&self, _: &TreeRowPress, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        ring(style, laid, draws);
    }

    fn pointer(&self, _: &TreeRowPress) -> Pointer {
        Pointer::Blocks(Cursor::Hand)
    }

    fn focusable(&self) -> bool {
        true
    }

    fn presses_within(&self) -> bool {
        true
    }

    fn pressed(&self, state: &TreeRowPress) -> bool {
        state.pressed
    }

    fn hears(&self) -> Hears {
        Hears::Keys(ROW_HIT_KEYS)
    }

    fn pointed(&self, state: &mut TreeRowPress, pointing: Pointing, input: &mut Input<'_, '_>) {
        match pointing {
            Pointing::Entered => state.hovered = true,
            Pointing::Left => state.hovered = false,
            Pointing::Down { button: MouseButton::Main, presses, .. } => {
                state.pressed = true;
                if presses >= 2 && self.has_children {
                    if let Raises::Event(toggle) = self.toggle_expand {
                        input.raise(Raised::Index(toggle, self.id));
                    }
                }
            }
            Pointing::Up { button: MouseButton::Main, over, .. } => {
                let clicked = state.pressed && over;
                state.pressed = false;
                if clicked {
                    if let Raises::Event(select) = self.select {
                        let held = input.held();
                        let payload = TreeSelect { id: self.id, additive: held.command(), range: held.shift };
                        input.raise(payload.raise(select));
                    }
                }
            }
            Pointing::Moved { .. } | Pointing::Down { .. } | Pointing::Up { .. } => {}
        }
    }

    fn key(&self, _: &mut TreeRowPress, key: &Key, input: &mut Input<'_, '_>) -> Used {
        match key.key_code() {
            Some(KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space) => {
                if let Raises::Event(select) = self.select {
                    let payload = TreeSelect { id: self.id, additive: key.held.command(), range: key.held.shift };
                    input.raise(payload.raise(select));
                }
                Used::Used
            }
            Some(KeyCode::ArrowRight) if self.has_children && !self.expanded => {
                if let Raises::Event(toggle) = self.toggle_expand {
                    input.raise(Raised::Index(toggle, self.id));
                    return Used::Used;
                }
                Used::Passed
            }
            Some(KeyCode::ArrowLeft) if self.has_children && self.expanded => {
                if let Raises::Event(toggle) = self.toggle_expand {
                    input.raise(Raised::Index(toggle, self.id));
                    return Used::Used;
                }
                Used::Passed
            }
            _ => Used::Passed,
        }
    }
}

/// Quiet clickable icon button raising `Raised::Index(event, id)` (used for expand chevrons and visibility/lock badges).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TreeActionButton<E> {
    id: u32,
    action: Raises<E>,
}

impl<E: Event> Raising for TreeActionButton<E> {
    type Event = E;
}

impl<E: Event> Widget for TreeActionButton<E> {
    type State = TreeRowPress;

    fn carries_tag(&self) -> bool {
        TypeId::of::<E>() == TypeId::of::<CarryTag>()
    }

    fn arrange(&self) -> Arrange {
        Arrange::Flex(Axis::Row)
    }

    fn draw(&self, _: &TreeRowPress, style: &Style, laid: &Laid, draws: &mut Draws<'_, '_>) {
        ring(style, laid, draws);
    }

    fn pointer(&self, _: &TreeRowPress) -> Pointer {
        Pointer::Blocks(Cursor::Hand)
    }

    fn focusable(&self) -> bool {
        true
    }

    fn presses_within(&self) -> bool {
        true
    }

    fn pressed(&self, state: &TreeRowPress) -> bool {
        state.pressed
    }

    fn hears(&self) -> Hears {
        Hears::Keys(ACTION_KEYS)
    }

    fn pointed(&self, state: &mut TreeRowPress, pointing: Pointing, input: &mut Input<'_, '_>) {
        match pointing {
            Pointing::Entered => state.hovered = true,
            Pointing::Left => state.hovered = false,
            Pointing::Down { button: MouseButton::Main, .. } => state.pressed = true,
            Pointing::Up { button: MouseButton::Main, over, .. } => {
                let clicked = state.pressed && over;
                state.pressed = false;
                if clicked {
                    if let Raises::Event(action) = self.action {
                        input.raise(Raised::Index(action, self.id));
                    }
                }
            }
            Pointing::Moved { .. } | Pointing::Down { .. } | Pointing::Up { .. } => {}
        }
    }

    fn key(&self, _: &mut TreeRowPress, key: &Key, input: &mut Input<'_, '_>) -> Used {
        match key.key_code() {
            Some(KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space) => {
                if let Raises::Event(action) = self.action {
                    input.raise(Raised::Index(action, self.id));
                }
                Used::Used
            }
            _ => Used::Passed,
        }
    }
}

aethereal_ui::style! {
    /// Scroll container style tuned for a windowed [`TreeView`] / [`TreeRow`] outliner.
    pub tree_scroll_style(p: &Palette) {
        width: fill,
        height: fill,
        grow: 1.0,
        shrink: 1.0,
        background: p.surface(Surface::Sheet),
        colour: p.ink(Ink::Dim),
        padding: xy(4.0, 4.0),
    }

    row_outer(p: &Palette, selected: bool) {
        let bg = if selected { p.surface(Surface::Raised) } else { Colour::CLEAR };
        width: fill,
        height: px(TREE_ROW_HEIGHT_PIXELS),
        background: bg,
        radius: RADIUS_CONTROL_PIXELS,
        padding: xy(2.0, 0.0),
        gap: xy(2.0, 0.0),
        align_items: Alignment::Center,
        shrink: 0.0,
    }

    indent_style(depth: u16) {
        width: px(f32::from(depth) * TREE_INDENT_PIXELS),
        height: fill,
        shrink: 0.0,
    }

    chevron_spacer {
        width: px(TREE_BADGE_PIXELS),
        height: px(TREE_BADGE_PIXELS),
        shrink: 0.0,
    }

    badge_button(p: &Palette) {
        width: px(TREE_BADGE_PIXELS),
        height: px(TREE_BADGE_PIXELS),
        radius: 3.0,
        background: Colour::CLEAR,
        hover_background: Some(p.surface(Surface::Hover)),
        press_background: Some(p.surface(Surface::Inset)),
        align_items: Alignment::Center,
        justify_content: Distribute::Center,
        shrink: 0.0,
    }

    row_hit_body(p: &Palette, selected: bool) {
        let hover_bg = if selected { None } else { Some(p.surface(Surface::Hover)) };
        let press_bg = if selected { None } else { Some(p.surface(Surface::Inset)) };
        height: fill,
        grow: 1.0,
        shrink: 1.0,
        basis: px(0.0),
        padding: xy(4.0, 0.0),
        gap: xy(6.0, 0.0),
        radius: RADIUS_CONTROL_PIXELS,
        background: Colour::CLEAR,
        hover_background: hover_bg,
        press_background: press_bg,
        align_items: Alignment::Center,
        overflow: Clip,
    }

    tree_icon(p: &Palette, ink: Ink) {
        width: px(TREE_ICON_PIXELS),
        height: px(TREE_ICON_PIXELS),
        colour: p.ink(ink),
        shrink: 0.0,
    }

    tree_label(p: &Palette, selected: bool, muted: bool): mono_small(p, Ink::Text) {
        let ink = if muted {
            Ink::Dim
        } else if selected {
            Ink::Lichen
        } else {
            Ink::Text
        };
        colour: p.ink(ink),
        text_flow: Flow::Ellipsis,
        shrink: 1.0,
    }

    empty_state(p: &Palette): mono_small(p, Ink::Dim) {
        padding: xy(8.0, 6.0),
    }
}

/// One studio outliner row ready for direct use inside `Scroll { items: ... key item.id, TreeRow { ... } }`.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeRow<E> {
    pub palette: Palette,
    pub item: TreeItem,
    pub select: Raises<E>,
    pub toggle_expand: Raises<E>,
    pub toggle_visible: Raises<E>,
    pub toggle_lock: Raises<E>,
}

impl<E: Event> DefaultWith<E> for TreeRow<E> {
    fn default_with(_: E) -> Self {
        Self {
            palette: Palette::default(),
            item: TreeItem::new(0, 0, Str::empty()),
            select: Raises::Nothing,
            toggle_expand: Raises::Nothing,
            toggle_visible: Raises::Nothing,
            toggle_lock: Raises::Nothing,
        }
    }
}

impl<E: Event> Raising for TreeRow<E> {
    type Event = E;
}

impl<E: Event> Element for TreeRow<E> {
    fn node(self, segment: Segment, children: Vec<Node>) -> Node {
        self.styled(segment, Style::default(), children)
    }

    fn styled(self, segment: Segment, style: Style, _: Vec<Node>) -> Node {
        let mut children = Vec::with_capacity(5);

        if self.item.depth > 0 {
            children.push(Node::new(
                Segment::Place(0),
                IndentGuides { depth: self.item.depth, colour: self.palette.ink(Ink::Divider) },
                indent_style(self.item.depth),
                Vec::new(),
            ));
        }

        if self.item.has_children {
            let chevron = if self.item.expanded {
                Icon::ChevronDown
            } else {
                Icon::ChevronRight
            };
            let chevron_glyph =
                Node::new(Segment::Place(0), chevron.svg(), tree_icon(&self.palette, Ink::Dim), Vec::new());
            children.push(Node::new(
                Segment::Place(1),
                TreeActionButton { id: self.item.id, action: self.toggle_expand },
                badge_button(&self.palette),
                vec![chevron_glyph],
            ));
        } else {
            children.push(Node::new(Segment::Place(1), Row, chevron_spacer(), Vec::new()));
        }

        let mut body_children = Vec::with_capacity(2);
        if let Some(icon) = self.item.icon {
            let icon_ink = if self.item.muted {
                Ink::Dim
            } else if self.item.selected {
                Ink::Lichen
            } else {
                Ink::Dim
            };
            body_children.push(Node::new(
                Segment::Place(0),
                icon.svg(),
                tree_icon(&self.palette, icon_ink),
                Vec::new(),
            ));
        }
        body_children.push(Node::new(
            Segment::Place(1),
            Text::new(self.item.label),
            tree_label(&self.palette, self.item.selected, self.item.muted),
            Vec::new(),
        ));

        children.push(Node::new(
            Segment::Place(2),
            TreeRowHit {
                id: self.item.id,
                has_children: self.item.has_children,
                expanded: self.item.expanded,
                select: self.select,
                toggle_expand: self.toggle_expand,
            },
            row_hit_body(&self.palette, self.item.selected),
            body_children,
        ));

        if let Some(visible) = self.item.visible {
            let (icon, ink) = if visible {
                (Icon::Inspect, Ink::Text)
            } else {
                (Icon::Minus, Ink::Dim)
            };
            children.push(trailing_badge(
                Segment::Place(3),
                &self.palette,
                self.item.id,
                icon,
                ink,
                self.toggle_visible,
            ));
        }

        if let Some(locked) = self.item.locked {
            let (icon, ink) = if locked {
                (Icon::Pin, Ink::Warn)
            } else {
                (Icon::Box, Ink::Dim)
            };
            children.push(trailing_badge(Segment::Place(4), &self.palette, self.item.id, icon, ink, self.toggle_lock));
        }

        let outer = if style == Style::default() {
            row_outer(&self.palette, self.item.selected)
        } else {
            style
        };
        Node::new(segment, Row, outer, children)
    }
}

fn trailing_badge<E: Event>(
    segment: Segment,
    palette: &Palette,
    id: u32,
    icon: Icon,
    ink: Ink,
    action: Raises<E>,
) -> Node {
    let glyph = Node::new(Segment::Place(0), icon.svg(), tree_icon(palette, ink), Vec::new());
    Node::new(segment, TreeActionButton { id, action }, badge_button(palette), vec![glyph])
}

/// Complete scrollable studio hierarchy outliner over pre-flattened [`TreeItem`] rows.
///
/// Inside a screen's `view!`, [`TreeView`] automatically windows its rows through [`Screen::rows`] so only the
/// visible viewport rows plus overscan margin are constructed each frame. Outside `view!`, callers with a borrowed
/// slice can call [`TreeView::build_windowed`] directly to avoid cloning `rows`.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeView<E> {
    pub palette: Palette,
    pub rows: Vec<TreeItem>,
    pub empty_label: Str,
    pub select: Raises<E>,
    pub toggle_expand: Raises<E>,
    pub toggle_visible: Raises<E>,
    pub toggle_lock: Raises<E>,
}

impl<E: Event> TreeView<E> {
    /// Builds a windowed [`Scroll`] tree node from a borrowed slice of flattened [`TreeItem`] rows using `screen` and
    /// `path`, constructing [`TreeRow`] subtrees only for rows inside the visible window and overscan margin.
    #[must_use]
    pub fn build_windowed(
        &self,
        segment: Segment,
        style: Option<Style>,
        items: &[TreeItem],
        screen: &Screen,
        path: &KeyPath,
    ) -> Node {
        let scroll_style = match style {
            Some(style) if style != Style::default() => style,
            Some(_) | None => tree_scroll_style(&self.palette),
        };
        let scroll = Scroll { scrollbar: Scrollbar::Overlay, ..Scroll::down() };
        if items.is_empty() {
            let children = if self.empty_label.is_empty() {
                Vec::new()
            } else {
                vec![Node::new(
                    Segment::Place(0),
                    Text::new(self.empty_label.clone()),
                    empty_state(&self.palette),
                    Vec::new(),
                )]
            };

            return Node::new(segment, scroll, scroll_style, children);
        }

        let mut rows = screen.rows(path, &scroll, items.len(), |at| ItemKey::new(u64::from(items[at].id)));
        for at in rows.places() {
            let item = items[at].clone();
            let key = ItemKey::new(u64::from(item.id));
            let row = TreeRow {
                palette: self.palette,
                item,
                select: self.select,
                toggle_expand: self.toggle_expand,
                toggle_visible: self.toggle_visible,
                toggle_lock: self.toggle_lock,
            }
            .node(Segment::Item(key), Vec::new());
            rows.push(at, row);
        }
        let (lines, children) = rows.finish();

        Node::new(segment, scroll.list(lines), scroll_style, children)
    }
}

impl<E: Event> DefaultWith<E> for TreeView<E> {
    fn default_with(_: E) -> Self {
        Self {
            palette: Palette::default(),
            rows: Vec::new(),
            empty_label: Str::empty(),
            select: Raises::Nothing,
            toggle_expand: Raises::Nothing,
            toggle_visible: Raises::Nothing,
            toggle_lock: Raises::Nothing,
        }
    }
}

impl<E: Event> Raising for TreeView<E> {
    type Event = E;
}

impl<E: Event> Element for TreeView<E> {
    const SCREEN_WINDOWED: bool = true;

    fn node(self, segment: Segment, children: Vec<Node>) -> Node {
        self.styled(segment, Style::default(), children)
    }

    fn styled(self, segment: Segment, style: Style, _: Vec<Node>) -> Node {
        let scroll_style = if style == Style::default() {
            tree_scroll_style(&self.palette)
        } else {
            style
        };
        let children = if self.rows.is_empty() && !self.empty_label.is_empty() {
            vec![Node::new(Segment::Place(0), Text::new(self.empty_label), empty_state(&self.palette), Vec::new())]
        } else {
            self.rows
                .into_iter()
                .map(|item| {
                    let key = ItemKey::new(u64::from(item.id));
                    TreeRow {
                        palette: self.palette,
                        item,
                        select: self.select,
                        toggle_expand: self.toggle_expand,
                        toggle_visible: self.toggle_visible,
                        toggle_lock: self.toggle_lock,
                    }
                    .node(Segment::Item(key), Vec::new())
                })
                .collect()
        };

        Node::new(segment, Scroll { scrollbar: Scrollbar::Overlay, ..Scroll::down() }, scroll_style, children)
    }

    fn node_in_screen(
        self,
        segment: Segment,
        style: Option<Style>,
        _: Vec<Node>,
        screen: &Screen,
        path: &KeyPath,
    ) -> Node {
        self.build_windowed(segment, style, &self.rows, screen, path)
    }
}

#[cfg(test)]
mod tests {
    use super::{TreeItem, TreeNavKey, TreeNavOutcome, tree_navigate};
    use aethereal_data::text;

    #[test]
    fn tree_navigate_handles_up_down_expand_collapse_and_parent_jump() {
        // Catches broken parent lookup, skipping collapsed branches, or panicking at list boundaries.
        let items = vec![
            TreeItem::new(1, 0, text!("Root")).branch(true),
            TreeItem::new(2, 1, text!("Group A")).branch(false),
            TreeItem::new(3, 1, text!("Group B")).branch(true),
            TreeItem::new(4, 2, text!("Sphere")),
        ];

        assert_eq!(tree_navigate(&items, None, TreeNavKey::Down), Some(TreeNavOutcome::Select(1)));
        assert_eq!(tree_navigate(&items, Some(1), TreeNavKey::Down), Some(TreeNavOutcome::Select(2)));
        assert_eq!(tree_navigate(&items, Some(2), TreeNavKey::Right), Some(TreeNavOutcome::Expand(2)));
        assert_eq!(tree_navigate(&items, Some(3), TreeNavKey::Right), Some(TreeNavOutcome::Select(4)));
        assert_eq!(tree_navigate(&items, Some(3), TreeNavKey::Left), Some(TreeNavOutcome::Collapse(3)));
        assert_eq!(tree_navigate(&items, Some(4), TreeNavKey::Left), Some(TreeNavOutcome::Select(3)));
        assert_eq!(tree_navigate(&items, Some(1), TreeNavKey::Up), None);
        assert_eq!(tree_navigate(&items, Some(4), TreeNavKey::Down), None);
    }
}
