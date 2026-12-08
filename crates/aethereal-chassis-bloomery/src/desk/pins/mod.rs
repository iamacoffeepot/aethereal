//! Pins on [`Desk`]'s composer (ADR-0056): each a short token in the prompt (`:pin_1:`, `:desk/msg_43:`) and, beside
//! it, what the token was dropped on, read as it was dropped, which the submitted prompt expands
//! ([`format_desk_prompt`](aethereal_bloomery_views::format_desk_prompt)).
//!
//! ```text
//! Pick  click ──> PickPin { target: Spot }                  ──> `:pin_N:` marker on the canvas
//! Inspect click ─> PickPin { target: Element { screen, key, role, detail, bounds } } + Anchor
//!                                                             ──> TargetHighlight over the anchor's live bounds
//! ```
//!
//! An inspected element's pin keeps an [`Anchor`]: where the desk lays the element out, found again each time the view
//! is built, so its highlight follows the element as the conversation scrolls or the window resizes, and is not drawn
//! while the element shows nowhere (scrolled away, folded, or gone). A pin is held while its token stands in the
//! composer's draft: deleting the token lets the pin go, and sending the draft takes its highlight down at once.

mod highlight;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub use highlight::TargetHighlight;

use super::{ChatRole, Desk, DeskNode, InspectTarget};
use aethereal_actor::Turn;
use aethereal_bloomery_views::{InspectedElement, PickPin, PinTarget, ScreenOf};
use aethereal_data::{Kind, Plain, Str, text};
use aethereal_math::{Rect2, Vec2};
use aethereal_ui::{ItemKey, KeyPath, Laid, Segment};

/// Where an inspected element's pin finds the element again: what the desk lays it out at, while it shows.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.anchor")]
pub enum Anchor {
    /// Nothing laid out to follow: a spatial pin, or the backdrop beyond every element.
    Loose,
    /// One of the desk's own controls, at its key path.
    Node(KeyPath),
    /// A message's bubble, in whichever conversation column shows it.
    Bubble { message: u64 },
    /// A partner message's emblem beside its bubble.
    Emblem { message: u64 },
    /// A tool-call group's sheet in its chat row.
    ToolGroup { message: u64 },
}

/// A pin the composer holds: what goes with the request, and where its element is found again.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.desk.held_pin")]
pub struct HeldPin {
    pub pin: PickPin,
    pub anchor: Anchor,
}

/// The part of `laid` the screen shows: its border box cut to what clips it, none when nothing of it shows.
pub(super) fn shown(laid: Laid) -> Option<Rect2> {
    let visible = laid.rect.intersection(laid.clip);

    (!visible.is_empty()).then_some(visible)
}

impl Desk {
    /// The key path `anchor` names in the view as it stands: none for a loose pin.
    fn anchor_path(&self, anchor: &Anchor) -> Option<KeyPath> {
        let column = if self.anchor.chat_below() {
            DeskNode::ChatColBelow.path()
        } else {
            DeskNode::ChatCol.path()
        };
        let row = |message: u64| column.child(Segment::Item(ItemKey::new(message)));

        match anchor {
            Anchor::Loose => None,
            Anchor::Node(path) => Some(path.clone()),
            Anchor::Bubble { message } => Some(row(*message).child(Segment::Place(1))),
            Anchor::Emblem { message } => Some(row(*message).child(Segment::Place(0))),
            Anchor::ToolGroup { message } => Some(row(*message).child(Segment::Place(2)).child(Segment::Place(0))),
        }
    }

    /// The part of the element `anchor` names that the screen showed as it was last laid out, in the screen's pixels:
    /// none when it is loose, or laid out nowhere or wholly cut away.
    pub(super) fn anchor_bounds(&self, anchor: &Anchor) -> Option<Rect2> {
        self.anchor_path(anchor).and_then(|path| self.ui.laid(&path)).and_then(shown)
    }

    /// The live bounds of every inspected element whose pin's token stands in the draft, in the screen's pixels, for
    /// [`TargetHighlight`]: one that shows nowhere now is left out, and drawn again once it shows.
    pub(super) fn pin_highlights(&self) -> Vec<Rect2> {
        let draft = self.state.draft();

        self.pins
            .iter()
            .filter(|held| draft.contains(held.pin.label.as_str()))
            .filter_map(|held| self.anchor_bounds(&held.anchor))
            .collect()
    }

    /// The pins traveling with a request: what each was dropped on, without where the desk finds it again.
    pub(super) fn picked_pins(&self) -> Vec<PickPin> {
        self.pins.iter().map(|held| held.pin.clone()).collect()
    }

    /// Lets go of every pin whose token the draft no longer holds, as a person deleting a token means.
    pub(super) fn release_unnamed_pins(&mut self) {
        let draft = self.state.draft();
        self.pins.retain(|held| draft.contains(held.pin.label.as_str()));
    }

    /// Drops a spatial pin at `at`, in logical pixels, and types its token into the draft.
    pub(super) fn drop_spot(&mut self, at: Vec2) {
        let id = self.take_pin_id();
        let pin = PickPin { id, label: text!(":pin_{id}:"), at, target: PinTarget::Spot };
        self.hold(HeldPin { pin, anchor: Anchor::Loose });
    }

    /// Drops an X-ray reference to `key` picked at `at`, in logical pixels: the inspected element the desk laid out
    /// under the pointer by that key, read as it stands now, or the backdrop when none of the desk's is under it.
    pub(super) fn drop_reference(&mut self, at: Vec2, key: &str, turn: &Turn<'_, Self>) {
        let scale = self.ui.scale().max(f32::EPSILON);
        let pointed = at * scale;
        let picked =
            self.inspect_targets().into_iter().find(|target| target.id == key && target.rect.contains_point(pointed));
        let id = self.take_pin_id();
        let label = text!(":{key}:");
        let held = match picked {
            Some(target) => {
                let element = self.inspected(&target, scale, turn);
                let pin = PickPin { id, label, at, target: PinTarget::Element(element) };
                HeldPin { pin, anchor: target.anchor }
            }
            None => HeldPin { pin: PickPin { id, label, at, target: PinTarget::Backdrop }, anchor: Anchor::Loose },
        };
        self.hold(held);
    }

    /// What the inspector read of `target`, in logical pixels: the screen it is in, this desk, named as the board and
    /// the engine name it.
    fn inspected(&self, target: &InspectTarget, scale: f32, turn: &Turn<'_, Self>) -> InspectedElement {
        let screen = ScreenOf { name: self.pinned_as.clone(), kind: <Self as Kind>::NAME, actor: turn.path().clone() };
        let bounds = Rect2 { min: target.rect.min / scale, max: target.rect.max / scale };

        InspectedElement {
            screen,
            key: Str::copy_str(&target.id),
            role: Str::copy_str(&target.kind),
            detail: Str::copy_str(&target.detail),
            bounds,
        }
    }

    /// The next pin's number, counted on from the last.
    fn take_pin_id(&mut self) -> u32 {
        let id = self.next_pin.max(1);
        self.next_pin = id.saturating_add(1);

        id
    }

    /// Holds `held`, types its token at the end of the draft, and puts the person back on the line to go on writing.
    fn hold(&mut self, held: HeldPin) {
        let mut next = String::from(self.state.draft());
        if !next.is_empty() && !next.ends_with(' ') && !next.ends_with('\n') {
            next.push(' ');
        }
        next.push_str(&held.pin.label);
        next.push(' ');
        self.pins.push(held);
        self.state.type_line(next);
        self.tool = super::ToolMode::None;
        self.markdown_raw = true;
        self.focus_line();
    }
}

/// The role a message's bubble plays to the inspector, and the word its detail names its author by: none for a row
/// that is not a bubble.
pub(super) const fn bubble_role(role: &ChatRole) -> Option<(&'static str, &'static str)> {
    match role {
        ChatRole::User => Some(("UserBubble", "User")),
        ChatRole::Partner => Some(("PartnerBubble", "Partner")),
        ChatRole::Tools(_) | ChatRole::Note => None,
    }
}
