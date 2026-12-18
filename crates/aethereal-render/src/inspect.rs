//! Universal GPU pixel inspection and draw-list entry description (ADR-0055).
//!
//! [`InspectPixel`] queries the renderer for the ordered stack of draw-list entries covering a window pixel across all
//! picked draw passes — including draws that ignore pointer input (`Pointer::Ignores`) — while staying completely
//! unaffected by post-processing [`Does::Effect`](crate::frame::Does::Effect) passes (such as motion blur, bloom, or
//! tone mapping) and draw passes marked [`PassPicking::Skipped`](crate::frame::PassPicking::Skipped).
//!
//! Each [`InspectHit`] names the owning actor's [`ActorPath`], zero-based draw-list `entry`, pass name/label, origin,
//! hit kind, and an optional [`ProtocolRef<EntryDescriber>`] capability. Every `aethereal-ui` `Screen` implements
//! [`EntryDescriber`] automatically, and any 2D/3D game or scene actor may optionally implement it to provide
//! human-readable labels and bounds for its draw-list entries.

use crate::pass::PassName;
use aethereal_actor::{ProtocolRef, protocol};
use aethereal_data::{ActorPath, Bound, Plain, Str};
use aethereal_math::{Rect2, Vec2};
use aethereal_window::WindowId;

/// Asks the renderer what drew at `(x, y)` (window surface pixels) of `window` in the next rendered frame, across all
/// picked draw passes (including `Pointer::Ignores` draws), unaffected by post-processing `Does::Effect` passes such
/// as motion blur or bloom (ADR-0055). Answered with [`Inspected`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.inspect_pixel")]
pub struct InspectPixel {
    pub window: WindowId,
    pub x: u32,
    pub y: u32,
}

/// What the renderer answered [`InspectPixel`] with.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "aether.render.inspected")]
pub enum Inspected {
    /// Ordered stack of draw-list entries covering the inspected pixel, topmost first (later passes above earlier
    /// passes; nearest depth first inside depth-tested passes; later calls above earlier calls at equal depth or
    /// without depth).
    Hits(Vec<InspectHit>),
    /// The window was closed, hidden, unknown, or its readback could not be mapped.
    Unshown,
}

/// One draw-list entry covering an inspected pixel, tracing it back to its owning actor and draw list.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "aether.render.inspect_hit")]
pub struct InspectHit {
    /// Full structural path of the actor whose draw list contained this entry.
    pub actor: ActorPath,
    /// Capability to ask this actor [`DescribeEntry`] when it implements [`EntryDescriber`].
    pub describer: Option<ProtocolRef<EntryDescriber>>,
    /// Zero-based index of this entry in `actor`'s last [`DrawList`](crate::draw_list::DrawList).
    pub entry: u32,
    /// The pass that issued this entry (e.g. `Main` or `Interface`).
    pub pass: PassName,
    /// Human-readable kind label of `pass` (e.g. `"aether.render.main"`, `"aether.render.interface"`).
    pub pass_label: Str,
    /// Screen-space origin where `actor`'s own draw list was entered by its caller (excluding internal `Shift`s
    /// opened inside `actor`'s list), in window pixels.
    pub origin: Vec2,
    /// Whether this entry was a `Draw` placement or a `Hit` rectangle.
    pub kind: InspectHitKind,
    /// Whether this entry accepts pointer events (`Pointer != Pointer::Ignores`).
    pub interactive: bool,
}

/// Whether an [`InspectHit`] came from a rendered placement or a hit rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.inspect_hit_kind")]
pub enum InspectHitKind {
    Draw,
    Hit,
}

/// Asks a drawing actor to describe one zero-based entry of its last [`DrawList`](crate::draw_list::DrawList), as
/// returned by [`InspectPixel`]. Answered with [`EntryDescribed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.describe_entry")]
pub struct DescribeEntry {
    pub entry: u32,
}

/// What a drawing actor reports about one of its draw-list entries.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.render.entry_described")]
pub enum EntryDescribed {
    /// A UI widget or named sub-element within this actor's draw list.
    Element(DescribedElement),
    /// A child-actor call slot (`Entry::Call` / child hit) in this actor's draw list.
    Child {
        /// Structural path of the slot inside the parent actor.
        path: Str,
        /// Slot bounds in the parent actor's coordinates.
        rect: Rect2,
    },
    /// The entry does not map to a known element (stale draw list, shift/keys entry, or out of range).
    Unknown,
}

/// Structured description of one element inside a drawing actor's draw list.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "aether.render.described_element")]
pub struct DescribedElement {
    /// Structural identity within the actor (e.g. a UI `KeyPath` or an entity/part path).
    pub path: Str,
    /// Optional author-declared name (e.g. `as SendBtn` in `view!`, or `"left_paddle"` in a scene actor).
    pub name: Option<Str>,
    /// Compact readable text content (such as a caption or label), empty when none.
    pub text: Str,
    /// Full unclipped bounding box in the actor's coordinates, when known.
    pub rect: Option<Rect2>,
    /// Visible clipped bounding box in the actor's coordinates, when known.
    pub visible: Option<Rect2>,
    /// Whether this element handles pointer events (`Pointer != Pointer::Ignores`).
    pub interactive: bool,
}

/// Protocol spoken by any drawing actor that can describe its draw-list entries on demand.
#[protocol(DescribeEntry(answers = EntryDescribed))]
pub struct EntryDescriber;
