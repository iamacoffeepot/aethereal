//! A screen's popups (ADR-0056: Popups draw in one top layer per screen): where each widget stands as it draws, beneath
//! the top layer or in an open popup's layer of it, or nowhere, inside a shut one; what opens and shuts a popup beside
//! its own press; and a tooltip's wait.
//!
//! ```text
//! tree + table ──> surfaces: each node Base, Top { popup }, or Hidden, and Live or Inert ──> layout, draws, hits, Tab
//! press at a hit or behind a modal ──> every open popup it is outside shuts; every tooltip hovered is dismissed
//! click within content that raises an event ──> a popup that closes on a choice shuts
//! Escape ──> the topmost open popup shuts, focus within it back on it
//! Entered / Left ──> reached ──> Prepare: a tooltip newly hovered waits, a Sleep numbered by its hover ──> Slept ──> open
//! ```
//!
//! A widget claims a layer by arranging its children as a popup, `Arrange::Popup` with its `Layer`, and the library opens
//! and shuts it as its screen's input says through `Widget`'s methods alone, as it slides a scroll for the wheel: one
//! opened by its own input, a `Popup`, is read with `open` and shut with `shut`, and one opened by the pointer resting,
//! a `Tooltip`, keeps where it stands with the pointer through `tip` and `tip_to`. So a program's own primitive claims a
//! layer as a stock one does.

mod exit;
mod intent;
mod layer;
#[cfg(test)]
mod tests;

pub(super) use exit::{POPUP_ENTER_MOTION, PopupExits, SCRIM_OPACITY_SLOT};
pub use intent::{DirectHit, HoverIntent, OpenDecision, PopupCorridorGeometry};
#[cfg(test)]
pub(super) use layer::place;
pub(super) use layer::{Layers, Pending, lift, past_anchor, spans, spans_into};

use super::input::Heard;
use super::orders::Orders;
use super::{Fresh, Last, Screen, Worked, flat_of};
use crate::input::{Hears, Used};
use crate::table::{Focus, Table};
use crate::tree::{Flat, KeyPath, Node, Shape};
use crate::widget::{Arrange, Built, Inside, Layer, Opens, Side, Tip, anchor, anchors, contains};
use aethereal_actor::{Answered, Level, Slept, Time};
use aethereal_data::Plain;
use aethereal_math::Vec2;
use aethereal_render::text::Colour;
use core::iter;

/// What a screen's sleep job is run for: a tooltip's hover delay, a hover-submenu intent hold, or sweeping expired
/// dormant GPU layers.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.tipping")]
pub enum Tipping {
    /// A tooltip's hover delay: the tooltip's path, and the number of the hover it waits on.
    Tooltip { path: KeyPath, hover: u64 },
    /// A dormancy sweep for off-screen GPU layers armed at `epoch`.
    DormantLayers { epoch: u64 },
    /// A hover-submenu safe-triangle hold or exit-grace expiry armed at `epoch`.
    HoverIntent { epoch: u64 },
    /// An actor-scheduled [`Sleep`](aethereal_actor::Sleep) wakeup routed back to [`Controls::timer`](crate::Controls::timer).
    ActorTimer { token: u64 },
}

/// Where a node of a screen's tree stands as it draws, and whether the pointer and Tab reach what it lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Surface {
    pub stands: Stands,
    pub touch: Touch,
}

/// Where a node stands as it draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stands {
    /// Inside a shut popup's content: laid out nowhere, and neither drawn nor reached.
    Hidden,
    /// Beneath its screen's top layer.
    Base,
    /// In the top layer, in the layer of the open popup at this place in the tree.
    Top { popup: usize },
}

/// Whether the pointer and Tab reach the widgets of a surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Touch {
    Live,
    /// A tooltip's content: it lists no hit, and Tab passes it.
    Inert,
}

impl Surface {
    /// Whether a widget standing so is shown and reached: it can hold focus, and lists its hit.
    pub(super) fn reaches(self) -> bool {
        let shown = self.stands != Stands::Hidden;
        let live = self.touch == Touch::Live;

        shown && live
    }
}

/// Which popups of a screen are open, as its keys are declared for them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Open {
    Nothing,
    /// At least one, none of them modal: Escape shuts the topmost.
    Popup,
    /// A modal one: Escape shuts the topmost, and Tab stays within the topmost modal.
    Modal,
}

/// A widget whose content shows in its screen's top layer, as it arranges its children: the widget, and its layer.
#[derive(Debug, Clone, Copy)]
pub(super) struct Popper<'a> {
    widget: &'a dyn Built,
    layer: Layer,
}

/// `widget` as one whose content shows in its screen's top layer, if it arranges its children as a popup.
pub(super) fn popper(widget: &dyn Built) -> Option<Popper<'_>> {
    match widget.arrange() {
        Arrange::Popup(layer) => Some(Popper { widget, layer }),
        Arrange::Flex(_) | Arrange::Grid | Arrange::Stack | Arrange::Scroll(_) | Arrange::Leaf => None,
    }
}

/// Whether `node`'s widget arranges its children as a popup.
fn pops(node: &Node) -> bool {
    popper(node.widget()).is_some()
}

impl Popper<'_> {
    /// Whether the one at `path` is open, as `table` keeps its state.
    pub(super) fn open(self, table: &Table, path: &KeyPath) -> bool {
        let state = table.held(path, self.widget.state_kind()).unwrap_or_default();
        match self.layer.opens {
            Opens::Pressed { .. } | Opens::Secondary { .. } | Opens::Hovered { .. } => self.widget.open(state),
            Opens::Rested { .. } => self.widget.tip(state) == Tip::Open,
        }
    }

    /// Opens the one at `path`, optionally anchoring it at cursor coordinate `at` in physical screen pixels.
    fn open_at(self, table: &mut Table, path: &KeyPath, at: Option<Vec2>) {
        self.change(table, path, |widget, state| widget.open_at(state, at));
    }

    /// Optional cursor coordinate in physical screen pixels that the open popup at `path` anchors against.
    pub fn anchor_at(self, table: &Table, path: &KeyPath) -> Option<Vec2> {
        let state = table.held(path, self.widget.state_kind()).unwrap_or_default();

        self.widget.anchor_at(state)
    }

    /// Where the one at `path` stands with the pointer, as `table` keeps its state: for one opened by the pointer
    /// resting.
    fn tip(self, table: &Table, path: &KeyPath) -> Tip {
        let state = table.held(path, self.widget.state_kind()).unwrap_or_default();

        self.widget.tip(state)
    }

    /// Keeps `tip` as where the one at `path` stands with the pointer, in its state as `table` keeps it.
    fn tip_to(self, table: &mut Table, path: &KeyPath, tip: Tip) {
        self.change(table, path, |widget, state| widget.tip_to(state, tip));
    }

    /// Shuts the one at `path`, as `table` keeps its state, and answers whether it was open: one opened by the pointer
    /// resting goes back to waiting for nothing.
    fn shut(self, table: &mut Table, path: &KeyPath) -> bool {
        let open = self.open(table, path);
        match self.layer.opens {
            Opens::Pressed { .. } | Opens::Secondary { .. } | Opens::Hovered { .. } => {
                self.change(table, path, |widget, state| widget.shut(state));
            }
            Opens::Rested { .. } => self.tip_to(table, path, Tip::Away),
        }

        open
    }

    /// Changes the state of the one at `path` with `change`, as `table` keeps it, or as it is first made when none of
    /// its kind is kept there, and keeps it in `table` when it changed.
    fn change(self, table: &mut Table, path: &KeyPath, change: impl FnOnce(&dyn Built, &mut Vec<u8>)) {
        let kind = self.widget.state_kind();
        let before = table.held(path, kind).map_or_else(|| self.widget.first_state(), <[u8]>::to_vec);
        let mut state = before.clone();
        change(self.widget, &mut state);
        if state != before {
            table.write(path, kind, state);
        }
    }

    /// Which side of its anchor its content is placed on.
    pub(super) const fn side(self) -> Side {
        self.layer.side
    }

    /// Whether it blocks the pointer from the rest of its screen while it is open.
    pub(super) const fn modal(self) -> bool {
        match self.layer.opens {
            Opens::Pressed { modal, .. } => modal,
            Opens::Secondary { .. } | Opens::Hovered { .. } | Opens::Rested { .. } => false,
        }
    }

    /// Optional full-viewport scrim tint drawn behind this modal popup's content.
    pub fn scrim(self) -> Option<Colour> {
        self.widget.scrim()
    }

    /// Whether this popup's first child (`Segment::Place(0)`) is an inline anchor rather than top-layer content.
    pub fn anchored(self) -> bool {
        self.widget.anchored()
    }

    /// Whether `child` is this popup's inline anchor child.
    pub fn is_anchor(self, popup: &KeyPath, child: &KeyPath) -> bool {
        self.anchored() && *child == anchor(popup)
    }

    /// Whether `path` is this popup's anchor or stands within it.
    pub fn anchors(self, popup: &KeyPath, path: &KeyPath) -> bool {
        self.anchored() && anchors(popup, path)
    }

    /// Whether `path` stands in this popup's top-layer content.
    pub fn contains(self, popup: &KeyPath, path: &KeyPath) -> bool {
        if self.anchored() {
            contains(popup, path)
        } else {
            popup.holds(path)
        }
    }

    /// Whether its own drawing and hit are listed over its anchor's: one opened by a primary press is its anchor's
    /// button, while secondary-click context menus, hover submenus, and tooltips leave the anchor free for primary
    /// clicks.
    pub(super) const fn over(self) -> bool {
        match self.layer.opens {
            Opens::Pressed { .. } => true,
            Opens::Secondary { .. } | Opens::Hovered { .. } | Opens::Rested { .. } => false,
        }
    }

    /// How its content is reached, standing within what is reached as `around` says: the content of one opened by the
    /// pointer resting is inert, as the pointer leaving its anchor for it would shut it.
    const fn touch(self, around: Touch) -> Touch {
        match self.layer.opens {
            Opens::Pressed { .. } | Opens::Secondary { .. } | Opens::Hovered { .. } => around,
            Opens::Rested { .. } => Touch::Inert,
        }
    }
}

/// Where each of `flat`, a tree's nodes in tree order, stands, with each popup's state as `table` keeps it: a popup's
/// anchor where the popup does, and its content in its layer while it is open and shown, and hidden otherwise.
pub(super) fn surfaces(flat: &[Flat<'_>], table: &Table) -> Vec<Surface> {
    let mut surfaces = vec![Surface { stands: Stands::Base, touch: Touch::Live }; flat.len()];
    for (at, node) in flat.iter().enumerate() {
        let here = surfaces[at];
        let Some(popper) = popper(node.node.widget()) else {
            for child in node.children {
                surfaces[*child] = here;
            }
            continue;
        };
        let open = popper.open(table, node.path);
        let shown = here.stands != Stands::Hidden;
        let content = if open && shown {
            Surface { stands: Stands::Top { popup: at }, touch: popper.touch(here.touch) }
        } else {
            Surface { stands: Stands::Hidden, touch: here.touch }
        };
        for child in node.children {
            let held = popper.is_anchor(node.path, flat[*child].path);
            surfaces[*child] = if held {
                here
            } else {
                content
            };
        }
    }

    surfaces
}

/// Hides the content of the open popup `node` among `flat`, `ends` the first place past each node's descendants, in
/// `surfaces`, as a shut popup's stands: the scrolls around it have cut its anchor wholly out of view, and content
/// placed against an anchor no one sees floats free of the scroll that hides it. It keeps its state, so its content
/// shows again once its anchor slides back into view.
fn conceal((node, flat): (&Flat<'_>, &[Flat<'_>]), ends: &[usize], surfaces: &mut [Surface]) {
    let anchored = node.node.widget().anchored();
    let first = anchor(node.path);
    for child in node.children.iter().filter(|child| !(anchored && *flat[**child].path == first)) {
        for surface in &mut surfaces[*child..ends[*child]] {
            surface.stands = Stands::Hidden;
        }
    }
}

/// The places among `flat` of the roots of the content of each open popup, `surfaces` where each stands: each child of
/// a popup laid out in its layer.
pub(super) fn tops(flat: &[Flat<'_>], surfaces: &[Surface]) -> Vec<usize> {
    let mut out = Vec::new();
    tops_into(flat, surfaces, &mut out);

    out
}

pub fn tops_into(flat: &[Flat<'_>], surfaces: &[Surface], tops: &mut Vec<usize>) {
    tops.clear();
    for (at, node) in flat.iter().enumerate() {
        for child in node.children {
            let rooted = surfaces[*child].stands == Stands::Top { popup: at };
            if rooted {
                tops.push(*child);
            }
        }
    }
}

/// Returns `focus_trap` only when its target node is mounted and reachable in `flat`.
fn active_trap<'a>(flat: &[Flat<'_>], surfaces: &[Surface], focus_trap: Option<&'a KeyPath>) -> Option<&'a KeyPath> {
    focus_trap.filter(|scope| flat.iter().zip(surfaces).any(|(node, surface)| surface.reaches() && node.path == *scope))
}

/// Which of `flat`'s popups are open and shown, `surfaces` where each stands and `table` keeping their states.
/// A mounted controlled `focus_trap` promotes openness to [`Open::Modal`].
pub fn open(flat: &[Flat<'_>], surfaces: &[Surface], table: &Table, focus_trap: Option<&KeyPath>) -> Open {
    if active_trap(flat, surfaces, focus_trap).is_some() {
        return Open::Modal;
    }
    let mut open = Open::Nothing;
    for (node, surface) in flat.iter().zip(surfaces) {
        let Some(popper) = popper(node.node.widget()) else {
            continue;
        };
        let modal = match popper.layer.opens {
            Opens::Pressed { modal, .. } => modal,
            Opens::Secondary { .. } | Opens::Hovered { .. } => false,
            Opens::Rested { .. } => continue,
        };
        let shown = surface.stands != Stands::Hidden;
        let opened = popper.open(table, node.path);
        let counts = shown && opened;
        if !counts {
            continue;
        }
        open = if modal {
            Open::Modal
        } else {
            open.with_popup()
        };
    }

    open
}

impl Open {
    /// It, with a popup that is not modal open beside what it says.
    const fn with_popup(self) -> Self {
        match self {
            Self::Nothing | Self::Popup => Self::Popup,
            Self::Modal => Self::Modal,
        }
    }
}

/// The place among `flat` of the topmost of the open popups opened by their own input that `wanted` takes by whether
/// each is modal, shown as `surfaces` say, and it: the last in tree order, whose layer draws over the others'.
fn topmost<'flat>(
    flat: &'flat [Flat<'_>],
    surfaces: &[Surface],
    table: &Table,
    wanted: impl Fn(bool) -> bool,
) -> Option<(usize, Popper<'flat>)> {
    let mut topmost = None;
    for (at, (node, surface)) in flat.iter().zip(surfaces).enumerate() {
        let Some(popper) = popper(node.node.widget()) else {
            continue;
        };
        let modal = match popper.layer.opens {
            Opens::Pressed { modal, .. } => modal,
            Opens::Secondary { .. } | Opens::Hovered { .. } => false,
            Opens::Rested { .. } => continue,
        };
        let shown = surface.stands != Stands::Hidden;
        let opened = popper.open(table, node.path);
        let takes = wanted(modal);
        let counts = shown && opened && takes;
        if counts {
            topmost = Some((at, popper));
        }
    }

    topmost
}

/// Which of `flat` Tab reaches, `surfaces` where each stands and `table` keeping the popups' states: each widget Tab
/// reaches shown and live, ringed inside the topmost modal popup if one is open, or inside `focus_trap` when set.
pub fn tabbable(flat: &[Flat<'_>], surfaces: &[Surface], table: &Table, focus_trap: Option<&KeyPath>) -> Vec<bool> {
    let modal = topmost(flat, surfaces, table, |modal| modal).map(|(at, popper)| (&flat[at].path, popper));
    let trap = active_trap(flat, surfaces, focus_trap);
    flat.iter()
        .zip(surfaces)
        .map(|(node, surface)| {
            let tabbable = node.node.widget().tabbable();
            let ringed = modal.map_or_else(
                || trap.is_none_or(|scope| scope == node.path || scope.holds(node.path)),
                |(modal_path, popper)| popper.contains(modal_path, node.path),
            );

            tabbable && surface.reaches() && ringed
        })
        .collect()
}

/// Which of `flat` are focusable items inside the topmost open popup's content (`None` when no popup is open).
pub fn topmost_items(flat: &[Flat<'_>], surfaces: &[Surface], table: &Table) -> Option<Vec<bool>> {
    let (popup_path, popper) = topmost(flat, surfaces, table, |_| true).map(|(at, popper)| (&flat[at].path, popper))?;
    Some(
        flat.iter()
            .zip(surfaces)
            .map(|(node, surface)| {
                let tabbable = node.node.widget().tabbable();
                let within = popper.contains(popup_path, node.path);

                tabbable && surface.reaches() && within
            })
            .collect(),
    )
}

/// The path of the popup among `flat` whose content `path` stands in, the innermost, if it stands in one: what the
/// widgets around it that hear keys end at, as a popup's content is a surface of its own.
pub(super) fn boundary<'tree>(flat: &[Flat<'tree>], path: &KeyPath) -> Option<&'tree KeyPath> {
    flat.iter()
        .filter_map(|node| popper(node.node.widget()).map(|popper| (node.path, popper)))
        .rfind(|(popup_path, popper)| popper.contains(popup_path, path))
        .map(|(popup_path, _)| popup_path)
}

/// The path and keys heard by the topmost open modal popup among `flat`, if any.
pub fn topmost_modal_keys(flat: &[Flat<'_>], surfaces: &[Surface], table: &Table) -> Option<(KeyPath, Hears)> {
    let (at, popper) = topmost(flat, surfaces, table, |modal| modal)?;

    Some((flat[at].path.clone(), popper.widget.modal_hears()))
}

/// Combined open popup state and topmost modal popup shortcut keys for key declaration.
pub fn open_keys(
    flat: &[Flat<'_>],
    surfaces: &[Surface],
    table: &Table,
    focus_trap: Option<&KeyPath>,
) -> (Open, Option<Hears>) {
    let open = open(flat, surfaces, table, focus_trap);
    let modal = topmost_modal_keys(flat, surfaces, table).map(|(_, listened)| listened);

    (open, modal)
}

/// Keeps a state in `table` for each of `flat`, a tree's nodes in tree order, shuts each popup whose anchor has gone,
/// and clears focus held by a widget that is hidden, inert, or behind an open modal; and answers where each node stands.
pub(super) fn stood(flat: &[Flat<'_>], table: &mut Table) -> Vec<Surface> {
    table.refresh(flat);
    unanchored(flat, table);
    let surfaces = surfaces(flat, table);
    let modal = topmost(flat, &surfaces, table, |modal| modal).map(|(at, popper)| (flat[at].path, popper));
    let reachable = match table.focus() {
        Focus::On(path) => {
            let live = flat.iter().zip(&surfaces).any(|(node, surface)| node.path == path && surface.reaches());
            let in_modal =
                modal.is_none_or(|(modal_path, popper)| path == modal_path || popper.contains(modal_path, path));
            live && in_modal
        }
        Focus::Nowhere => true,
    };
    if !reachable {
        table.focus_on(Focus::Nowhere);
    }

    surfaces
}

/// Shuts each popup among `flat` whose anchor has gone, as `table` keeps it, and sends each tooltip whose anchor has
/// gone away: what was open against it has nothing to stand against.
fn unanchored(flat: &[Flat<'_>], table: &mut Table) {
    for node in flat {
        let Some(popper) = popper(node.node.widget()) else {
            continue;
        };
        if !popper.anchored() {
            continue;
        }
        let first = anchor(node.path);
        let held = node.children.iter().any(|child| *flat[*child].path == first);
        if held {
            continue;
        }
        popper.shut(table, node.path);
    }
}

/// Whether the pointer reaches, as `reached` says, the tooltip at `tooltip`, or its anchor or a widget within it.
fn hovered(reached: &[KeyPath], tooltip: &KeyPath) -> bool {
    reached.iter().any(|hit| *hit == *tooltip || anchors(tooltip, hit))
}

/// Whether the pointer reaches, as `reached` says, the hover submenu at `popup`, its anchor, or its open content.
fn submenu_hovered(reached: &[KeyPath], popup: &KeyPath) -> bool {
    reached.iter().any(|hit| *hit == *popup || popup.holds(hit))
}

/// Where a press landed, as the popups it is outside shut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Pressing {
    /// On the hit over the widget at this path.
    At(KeyPath),
    /// On the backdrop behind the modal popup at this path.
    Behind(KeyPath),
    /// Outside every widget on this screen (e.g. transparent stage background beneath an overlay).
    Outside,
}

impl Pressing {
    /// Whether it landed within the popup at `popup`: on it or within it, and, behind a modal, within a popup the modal
    /// stands within.
    fn within(&self, popup: &KeyPath) -> bool {
        match self {
            Self::At(path) => *path == *popup || popup.holds(path),
            Self::Behind(modal) => popup.holds(modal),
            Self::Outside => false,
        }
    }

    /// Whether it landed within the content of `popup` (excluding its anchor).
    fn in_content(&self, popup: &KeyPath) -> bool {
        match self {
            Self::At(path) => contains(popup, path),
            Self::Behind(modal) => contains(popup, modal),
            Self::Outside => false,
        }
    }
}

/// Whether the pointer has come onto or left any hit of a screen since its last `Prepare` looked at its tooltips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub(super) enum Hover {
    Settled,
    Moved,
}

impl Screen {
    /// Shuts every currently open press-opened popup on this screen.
    pub fn shut_popups(&mut self) {
        let Last::Built(tree) = &self.unkept.last else {
            return;
        };
        let mut shape = Shape::default();
        let Ok(flattened) = tree.flat(&mut shape) else {
            return;
        };
        let mut shut_any = false;
        for node in &flattened.nodes {
            let Some(popper) = popper(node.node.widget()) else {
                continue;
            };
            if matches!(popper.layer.opens, Opens::Rested { .. }) {
                let current = popper.tip(&self.table, node.path);
                if current == Tip::Open {
                    shut_any = true;
                }
                let next = if hovered(&self.reached, node.path) {
                    Tip::Dismissed
                } else {
                    Tip::Away
                };
                if current != next {
                    popper.tip_to(&mut self.table, node.path, next);
                }
                continue;
            }
            if popper.shut(&mut self.table, node.path) {
                shut_any = true;
            }
        }
        self.unkept.hover_intent.clear_tracked();
        if shut_any {
            self.fresh = Fresh::Stale;
        }
    }

    /// Notes that the pointer came onto the hit over the widget at `path`, `entered`, or left it.
    pub(super) fn reach(&mut self, path: &KeyPath, entered: bool) {
        let had = self.reached.iter().any(|reached| reached == path);
        if had == entered {
            return;
        }
        self.reached.retain(|reached| reached != path);
        if entered {
            self.reached.push(path.clone());
        }
        self.hover = Hover::Moved;
        if self.hover_affects_draw(path) {
            self.fresh = Fresh::Stale;
        }
    }

    /// Looks at each tooltip and hover-triggered popup of the last tree built as the pointer stands at `now`: a
    /// tooltip whose anchor the pointer came onto begins to wait with a sleep of its delay, while hover-triggered
    /// popups honor seam bridges, diagonal safe-triangle aim corridors, and brief content exit grace.
    pub(super) fn hover(&mut self, orders: &mut Orders, now: Time) {
        self.hover = Hover::Settled;
        if self.reached.is_empty() && self.unkept.hover_intent.reached_bridges_empty() {
            self.unkept.hover_intent.clear_pointer();
        }
        let Worked { last: Last::Built(tree), hover_intent, .. } = &mut *self.unkept else {
            return;
        };
        let Ok(poppers) = tree.picked(pops) else {
            return;
        };

        let mut hover_poppers = Vec::new();
        for (path, node) in &poppers {
            let Some(popper) = popper(node.widget()) else {
                continue;
            };
            match popper.layer.opens {
                Opens::Rested { delay } => {
                    let on = hovered(&self.reached, path);
                    let tip = popper.tip(&self.table, path);
                    let next = match (tip, on) {
                        (Tip::Away, true) => {
                            self.hovers += 1;
                            orders.sleep(delay, Tipping::Tooltip { path: path.clone(), hover: self.hovers });
                            Tip::Waiting { hover: self.hovers }
                        }
                        (Tip::Waiting { .. } | Tip::Open | Tip::Dismissed, false) => Tip::Away,
                        (Tip::Away, false) | (Tip::Waiting { .. } | Tip::Open | Tip::Dismissed, true) => continue,
                    };
                    if tip == Tip::Open {
                        self.fresh = Fresh::Stale;
                    }
                    popper.tip_to(&mut self.table, path, next);
                }
                Opens::Hovered { .. } => hover_poppers.push((path, popper)),
                Opens::Pressed { .. } | Opens::Secondary { .. } => {}
            }
        }

        let mut kept_open = Vec::new();
        let mut suppressing_corridors = Vec::new();
        let mut next_tracked = Vec::new();

        // Evaluate currently open hover popups deepest-first so an active nested hover submenu keeps its enclosing
        // hover menu open cleanly.
        for &(path, popper) in hover_poppers.iter().rev() {
            if !popper.open(&self.table, path) {
                continue;
            }
            let hit_in_content = self.reached.iter().any(|hit| contains(path, hit));
            let bridge_in_content = hover_intent.reached_bridges().iter().any(|bridge| contains(path, bridge));
            let child_kept_open = kept_open.iter().any(|child| contains(path, child));
            let direct = if hit_in_content || bridge_in_content || child_kept_open {
                DirectHit::Content
            } else if hovered(&self.reached, path) {
                DirectHit::Anchor
            } else if hover_intent.reached_bridges().iter().any(|bridge| bridge == path) {
                DirectHit::Bridge
            } else if hover_poppers.iter().any(|&(other, _)| {
                let unrelated = other != path && !path.holds(other) && !other.holds(path);
                unrelated && hovered(&self.reached, other)
            }) {
                DirectHit::OtherTrigger
            } else {
                DirectHit::Outside
            };
            match hover_intent.evaluate_open(path, direct, now) {
                OpenDecision::Keep { phase, suppresses_siblings } => {
                    kept_open.push(path.clone());
                    if suppresses_siblings {
                        suppressing_corridors.push(path.clone());
                    }
                    next_tracked.push((path.clone(), phase));
                }
                OpenDecision::Shut => {
                    popper.shut(&mut self.table, path);
                    self.fresh = Fresh::Stale;
                }
            }
        }

        // Evaluate closed hover popups in tree order, suppressing unrelated siblings while an open popup holds an
        // active diagonal aim corridor.
        for &(path, popper) in &hover_poppers {
            if popper.open(&self.table, path) {
                continue;
            }
            if !submenu_hovered(&self.reached, path) {
                continue;
            }
            let suppressed = suppressing_corridors.iter().any(|holder| !holder.holds(path) && !path.holds(holder));
            if suppressed {
                continue;
            }
            popper.open_at(&mut self.table, path, None);
            self.fresh = Fresh::Stale;
            next_tracked.push((path.clone(), hover_intent.initial_phase()));
        }

        if let Some((delay, epoch)) = hover_intent.commit_pass(next_tracked, now) {
            orders.sleep(delay, Tipping::HoverIntent { epoch });
        }
    }

    /// A screen sleep ended at `Time::ZERO` (for tests that do not advance dormancy timestamps).
    pub fn slept(&mut self, answered: Answered<Slept>, tipping: Tipping) -> Orders {
        self.slept_at(answered, tipping, Time::ZERO)
    }

    /// A screen sleep ended at chassis timestamp `now`: opens a waiting tooltip, expires a hover-submenu intent hold,
    /// or sweeps expired dormant GPU layers.
    pub fn slept_at(&mut self, answered: Answered<Slept>, tipping: Tipping, now: Time) -> Orders {
        let (path, hover) = match tipping {
            Tipping::Tooltip { path, hover } => (path, hover),
            Tipping::DormantLayers { epoch } => return self.sweep_dormant(&answered, epoch, now),
            Tipping::HoverIntent { epoch } => {
                let mut orders = Orders::default();
                let Answered::Yes(Slept) = answered else {
                    return orders;
                };
                let Some(effective_now) = self.unkept.hover_intent.expire_timer(epoch, now) else {
                    return orders;
                };
                self.hover(&mut orders, effective_now);
                return orders;
            }
            Tipping::ActorTimer { .. } => return Orders::default(),
        };
        let mut orders = Orders::default();
        let Slept = match answered {
            Answered::Yes(slept) => slept,
            Answered::No(unanswered) => {
                orders.log(Level::Debug, format!("a tooltip's wait did not end in its time: {unanswered:?}"));
                return orders;
            }
        };
        let Last::Built(tree) = &self.unkept.last else {
            return orders;
        };
        let Some(popper) = tree.find(&path).and_then(|node| popper(node.widget())) else {
            return orders;
        };
        let waiting = popper.tip(&self.table, &path) == Tip::Waiting { hover };
        if waiting {
            popper.tip_to(&mut self.table, &path, Tip::Open);
            self.fresh = Fresh::Stale;
        }

        orders
    }

    /// Takes in a press `pressing` of any button: each open popup it landed outside of shuts (notifying controlled
    /// popups through `dismissed`), and each tooltip the pointer is on is dismissed.
    pub(super) fn pressed_in(&mut self, pressing: &Pressing, heard: &mut Heard) {
        let Worked { last: Last::Built(tree), .. } = &*self.unkept else {
            return;
        };
        let Ok(poppers) = tree.picked(pops) else {
            return;
        };
        let mut dismissed = Vec::new();
        for (path, node) in &poppers {
            let Some(popper) = popper(node.widget()) else {
                continue;
            };
            match popper.layer.opens {
                Opens::Pressed { .. } => {
                    let within = pressing.within(path);
                    if within {
                        continue;
                    }
                    let was_open = popper.shut(&mut self.table, path);
                    if was_open {
                        self.fresh = Fresh::Stale;
                        dismissed.push(path.clone());
                    }
                }
                Opens::Secondary { .. } | Opens::Hovered { .. } => {
                    if pressing.in_content(path) {
                        continue;
                    }
                    let was_open = popper.shut(&mut self.table, path);
                    if was_open {
                        self.fresh = Fresh::Stale;
                        dismissed.push(path.clone());
                    }
                }
                Opens::Rested { .. } => {
                    let on = hovered(&self.reached, path);
                    let current = popper.tip(&self.table, path);
                    if !on && current == Tip::Away {
                        continue;
                    }
                    if current == Tip::Open {
                        self.fresh = Fresh::Stale;
                    }
                    let next = if on {
                        Tip::Dismissed
                    } else {
                        Tip::Away
                    };
                    popper.tip_to(&mut self.table, path, next);
                }
            }
        }
        for path in dismissed {
            self.unkept.hover_intent.forget(&path);
            self.input(&path, heard, |widget, state, input| widget.dismissed(state, input));
        }
    }

    /// Opens the innermost secondary-click context menu whose anchor holds `path`, anchored at cursor coordinate `at`
    /// (in physical screen pixels).
    pub fn open_secondary(&mut self, path: &KeyPath, at: Vec2) {
        let Worked { last: Last::Built(tree), .. } = &*self.unkept else {
            return;
        };
        for candidate in iter::once(path.clone()).chain(path.ancestors()) {
            let Some(popper) = tree.find(&candidate).and_then(|node| popper(node.widget())) else {
                continue;
            };
            let Opens::Secondary { .. } = popper.layer.opens else {
                continue;
            };
            let on_anchor = candidate == *path || anchors(&candidate, path);
            if !on_anchor {
                continue;
            }
            popper.open_at(&mut self.table, &candidate, Some(at));
            self.fresh = Fresh::Stale;
            break;
        }
    }

    /// Takes in a click on the widget at `path` that raised an event, a choice made, once the widget has: each open
    /// popup around it whose content holds it and that closes on a choice shuts. A click that raised nothing, on a
    /// popup's own anchor to open a popup within, or on a panel's empty space, shuts none.
    pub(super) fn chosen(&mut self, path: &KeyPath) {
        let Worked { last: Last::Built(tree), hover_intent, .. } = &mut *self.unkept else {
            return;
        };
        for around in path.ancestors() {
            let Some(popper) = tree.find(&around).and_then(|node| popper(node.widget())) else {
                continue;
            };
            let inside = match popper.layer.opens {
                Opens::Pressed { inside, .. } | Opens::Secondary { inside } | Opens::Hovered { inside } => inside,
                Opens::Rested { .. } => continue,
            };
            let closes = inside == Inside::Closes;
            let within = popper.contains(&around, path);
            let shuts = closes && within;
            if !shuts {
                continue;
            }
            let was_open = popper.shut(&mut self.table, &around);
            if was_open {
                hover_intent.forget(&around);
                self.fresh = Fresh::Stale;
            }
        }
    }

    /// Takes in Escape as a popup's: the topmost open popup shuts, and focus within its content goes back to it. Passed
    /// when none is open.
    pub(super) fn shut_topmost(&mut self, heard: &mut Heard) -> Used {
        let Worked { last: Last::Built(tree), shape, .. } = &*self.unkept else {
            return Used::Passed;
        };
        let mut fresh = Shape::default();
        let Some(flat) = flat_of(tree, shape, &mut fresh) else {
            return Used::Passed;
        };
        let surfaces = surfaces(&flat, &self.table);
        let Some((at, popper)) = topmost(&flat, &surfaces, &self.table, |_| true) else {
            return Used::Passed;
        };
        let popup = flat[at].path.clone();
        let was_open = popper.shut(&mut self.table, &popup);
        let within = match self.table.focus() {
            Focus::On(path) => popper.contains(&popup, path),
            Focus::Nowhere => false,
        };
        self.unkept.hover_intent.forget(&popup);
        self.fresh = Fresh::Stale;
        if within {
            let back = if self.widget(&popup).is_some_and(Built::focusable) {
                Focus::On(popup.clone())
            } else {
                Focus::Nowhere
            };
            self.refocus(back, heard);
        }
        if was_open {
            self.input(&popup, heard, |widget, state, input| widget.dismissed(state, input));
        }

        Used::Used
    }

    /// The paths of the widgets the one at `path` stands within on its own surface, its parent's first: up to and not
    /// including the popup whose content it stands in, so the wheel, the keys around the focus, and Tab's bringing
    /// into view stay on the popup's content.
    pub(super) fn surfaced(&self, path: &KeyPath) -> Vec<KeyPath> {
        let Last::Built(tree) = &self.unkept.last else {
            return path.ancestors().collect();
        };
        let mut around = Vec::new();
        for at in path.ancestors() {
            let bounded =
                tree.find(&at).and_then(|node| popper(node.widget())).is_some_and(|popper| popper.contains(&at, path));
            if bounded {
                break;
            }
            around.push(at);
        }

        around
    }
}
