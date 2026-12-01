//! Draw lists: what an actor draws, in the order it lists it, kept until it sends another (ADR-0031). A list holds its
//! sender's own placements and dispatches and calls of its direct children, and the renderer walks the lists from the
//! program's root list, entering each child where it is called, so the order of every draw and dispatch is declared,
//! and one no list walked names is not issued (ADR-0055). Each list is checked whole as it is handled, and what it
//! found is kept, so drawing it looks nothing up and refuses nothing.
//!
//! What a list draws is also what the pointer reaches: each draw says whether it blocks the pointer, lets it through,
//! hears its presses alone, or is not there to it, and a hit is a place in the sequence that draws nothing but is
//! reached as a draw is. The window delivers each pointer event, top-down, to the sender of each entry drawn under it,
//! until one blocks (ADR-0055). Each entry the pointer reaches also declares, as part of how it is reached, the cursor
//! the window shows while it is the topmost entry the pointer reaches, or the one a press reached while its button is
//! held; one that hears presses alone, or that the pointer ignores, declares none.
//!
//! A call places its child, and says which coordinates the child draws in: its caller's, moved to an origin, or the
//! window's pixels, wherever its caller sits; and what the child's drawing is cut to, never past its caller's clip.
//! The walk carries where each list is drawn, its origin and clip in the window's pixels, so each entry is drawn moved
//! by its list's origin, after its program places it, and cut to its list's clip; and the pointer reaches it there,
//! as it was drawn (ADR-0055).
//!
//! A shift places the sender's own entries after it, up to the unshift that closes it, as a call places a child that
//! inherits its caller's coordinates: moved to its origin and cut to its clip within the list's. What moves together,
//! as what a scroll holds, is listed once in its own coordinates and moved by one entry, and nothing within it is
//! written again as it moves.
//!
//! The keys follow the same sequence: an entry declares the keys its sender hears in a window, and the renderer sends
//! each window the declarations its main frame's walk holds, the last called first, whenever they change. The window
//! delivers each key, top-down, to the sender of each declaration whose keys hold it, until one blocks (ADR-0055).

use crate::dispatch::DispatchId;
use crate::frame::Frame;
use crate::pass::{Pass, PassName};
use crate::placement::PlacementId;
use aethereal_actor::records::Naming;
use aethereal_actor::{Child, ChildOf};
use aethereal_data::{ActorKey, Bound, KindName, PathSegment, Plain};
use aethereal_math::{Rect2, Vec2};
use aethereal_window::{Cursor, KeySet};

/// What its sender draws, in order: its own placements and dispatches, and the direct children it calls, each drawn
/// where it is called, in place of the sender's last list from the next `Render`. A placement draws in each pass one of
/// its joins names, and a dispatch runs in the compute pass it names, so one list orders the sender's drawing in every
/// pass of every frame (ADR-0055). It has no answer: a list refused is logged, and the last stands.
///
/// A sender with an entry the pointer reaches handles [`Pointed`](aethereal_window::Pointed): it is sent each pointer
/// event that reaches the entry, numbered as it is from 0 in the list. A sender with an entry that declares keys handles
/// [`Keyed`](aethereal_window::Keyed), which each key that reaches the entry is sent as. A list from one that does not
/// handle what its entries would send it is refused, and so is one with a cursor whose image cannot be shown.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "aether.render.draw_list")]
pub struct DrawList {
    pub entries: Vec<Entry>,
}

/// One entry of a draw list.
#[derive(Debug, Clone, PartialEq, Bound)]
#[kind(name = "aether.render.entry")]
pub enum Entry {
    /// A placement of the sender's, of a mesh or a text, drawn in each pass it joins, reached by the pointer where it
    /// draws as `pointer` says, and showing the cursor `pointer` names while it is the top of what the pointer reaches
    /// there.
    Draw { placement: PlacementId, pointer: Pointer },
    /// A dispatch of the sender's, run here in the compute pass it joins: in each cycle that draws its frame, or in the
    /// first alone, when it runs once.
    Run(DispatchId),
    /// What a direct child of the sender draws, drawn here, in the coordinates `area` says, and cut to its clip within
    /// the sender's.
    Call { child: Callee, area: Area },
    /// A place in the pass `pass` of `frame` that draws nothing, reached by the pointer within `rect`, in the sender's
    /// coordinates, and within the sender's clip, as `pointer` says, and showing the cursor it names as a draw does: a
    /// modal's backdrop, an invisible handle, or the world's catch-all. A frame that ends on a texture has no pointer,
    /// and nothing there is reached or shows a cursor.
    Hit { frame: Frame, pass: PassName, rect: Rect2, pointer: Pointer },
    /// The entries after it, up to the [`Entry::Unshift`] that closes it, drawn in the sender's coordinates moved to
    /// `origin` and cut to `clip`, in the sender's coordinates, within what the sender is cut to: placed as a call
    /// places a child that inherits its caller's coordinates, and reached by the pointer there, each entry told of the
    /// pointer from the shift's origin. Shifts nest, each from where the last still open moved the list.
    Shift { origin: Vec2, clip: Clip },
    /// Closes the last [`Entry::Shift`] still open: the entries after it are drawn where those before that shift were.
    Unshift,
    /// The keys the sender hears in the window whose main frame is `frame`, at this place in the sequence: each key
    /// `keys` holds reaches it, after the declarations called after this one, and, when it `blocks`, none called
    /// before it. Focus is a declaration: a screen that takes the keys lists every key, blocking, while it wants them.
    /// A frame that ends on a texture has no keys, and nothing there hears any.
    Keys { frame: Frame, keys: KeySet, blocks: bool },
}

/// How the pointer reaches an entry where it draws, and, when it does, the cursor the window shows while the entry is
/// the top of what the pointer reaches there. An entry the window never chooses the cursor from declares none, as none
/// would be read.
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
#[kind(name = "aether.render.pointer")]
pub enum Pointer {
    /// It is reached, showing this cursor, and what is beneath it is not.
    Blocks(Cursor),
    /// It is reached, showing this cursor, and so is what is beneath it.
    Passes(Cursor),
    /// It is reached by a press alone, which goes on to what is beneath it: no move, release, wheel, or hover reaches
    /// it, no capture holds it, and the window chooses the cursor as if it were not drawn. A parent lists it over a child
    /// it calls, so a press into the child reaches the parent as well.
    Presses,
    /// It is not reached: the pointer goes to what is beneath it, as if it were not drawn.
    Ignores,
}

/// Where a call places its child: which coordinates it draws in, and the clip its drawing is cut to. Whatever the
/// mode, the clip is cut to its caller's, so a child never draws outside its caller's box. A root list's actors draw
/// in the window's pixels, cut to the whole surface.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.render.area")]
pub enum Area {
    /// The child draws in its caller's coordinates moved to `origin`, so it moves with its caller: a list that
    /// scrolls, a panel dragged, a widget animated. `clip` is in the caller's coordinates.
    Inherit { origin: Vec2, clip: Clip },
    /// The child draws in the window's pixels wherever its caller sits, so it knows where it is on screen: a scene, a
    /// tooltip at the pointer. `clip` is in the window's pixels.
    Absolute { clip: Clip },
}

/// What a call's child's drawing is cut to, in the coordinates its area's mode names.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.render.area_clip")]
pub enum Clip {
    /// Nothing more than the caller is cut to.
    Whole,
    /// What falls within this rect, and within what the caller is cut to.
    To(Rect2),
}

impl Area {
    /// The child in the window's pixels, cut to nothing more than its caller is: a scene that fills its window.
    pub const WINDOW: Self = Self::Absolute { clip: Clip::Whole };

    /// The child in its caller's coordinates as they are, cut to nothing more than its caller is.
    pub const CALLER: Self = Self::Inherit { origin: Vec2::ZERO, clip: Clip::Whole };

    /// The child in its caller's coordinates, placed at `rect` of them: its `0, 0` at the rect's least corner, and cut
    /// to the rect.
    #[must_use]
    pub const fn inherit(rect: Rect2) -> Self {
        Self::Inherit { origin: rect.min, clip: Clip::To(rect) }
    }

    /// The child in the window's pixels, cut to `rect` of them.
    #[must_use]
    pub const fn absolute(rect: Rect2) -> Self {
        Self::Absolute { clip: Clip::To(rect) }
    }
}

/// A direct child of a list's sender, by its segment beneath the sender: what [`Entry::call`] names.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "aether.render.callee")]
pub struct Callee {
    pub(crate) child: Naming,
}

impl Callee {
    /// `child`, a child of the list's sender, as [`child`](aethereal_actor::child) names it: a place deeper than a
    /// child does not build. It holds only the child's segment, so one held by a list's sender, as a screen holds the
    /// child it places, is called wherever the sender lists it.
    #[must_use]
    pub fn of<C: ChildOf>(child: Child<C>) -> Self {
        Self { child: Naming::of(&child.into_segment()) }
    }

    /// A direct child of the list's sender named at runtime by its kind `kind` and key `key`, as a parent that spawns
    /// guests published after it was built holds them without naming their Rust type (ADR-0055, ADR-0059:
    /// `turn.spawn_named`). The renderer resolves it one segment beneath the list's sender, as it resolves
    /// [`Callee::of`].
    #[must_use]
    pub fn named(kind: &KindName, key: &impl ActorKey) -> Self {
        Self { child: Naming::of(&PathSegment::new(kind.clone(), key)) }
    }
}

impl Entry {
    /// A call of `child`, a child of the list's sender, as [`child`](aethereal_actor::child) names it, placed as
    /// `area` says: a place deeper than a child does not build. The call holds only the child's
    /// segment, and the renderer finds the child one segment beneath whoever sends the list, so a call names only its
    /// sender's own direct child.
    #[must_use]
    pub fn call<C: ChildOf>(child: Child<C>, area: Area) -> Self {
        Self::Call { child: Callee::of(child), area }
    }

    /// A call of a direct child of the list's sender named at runtime by its kind `kind` and key `key`, placed as
    /// `area` says (ADR-0055, ADR-0059: `turn.spawn_named`).
    #[must_use]
    pub fn call_named(kind: &KindName, key: &impl ActorKey, area: Area) -> Self {
        Self::Call { child: Callee::named(kind, key), area }
    }

    /// A place in the pass `P` of `frame` that draws nothing, reached by the pointer within `rect` as `pointer` says,
    /// showing the cursor it names: the pass named by its type, as a join names it.
    #[must_use]
    pub const fn hit<P: Pass>(frame: Frame, rect: Rect2, pointer: Pointer) -> Self {
        Self::Hit { frame, pass: PassName::of::<P>(), rect, pointer }
    }
}
