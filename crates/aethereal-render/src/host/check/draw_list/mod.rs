//! Host-side draw-list validation and walking (ADR-0031, ADR-0055).

#[cfg(test)]
mod tests;

use crate::draw_list::{Area, Clip, Entry, Pointer};
use crate::frame::Frame;
use crate::inspect::EntryDescriber;
use crate::pass::PassName;
use aethereal_actor::{Bytes, ProtocolRef};
use aethereal_data::{ActorId, ActorPath, PathSegment};
use aethereal_math::{Rect2, Vec2};
use aethereal_window::{Cursor, CursorUnfit, Hearer, Hearing, KeyHearer, KeysEntry, Reach};
use rustc_hash::{FxHashMap, FxHashSet};
use std::slice;
use std::vec;

/// The pixels of a target a draw is cut to, as a scissor holds them: none, or a rect from `x`, `y`, `width` by `height`
/// pixels, never empty.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    Nothing,
    Pixels { x: u32, y: u32, width: u32, height: u32 },
}

/// Where a list is drawn, in the window's pixels: where its `0, 0` lands, and what its drawing is cut to. The walk
/// carries one for each list, the root list's [`Within::WINDOW`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Within {
    pub origin: Vec2,
    pub clip: Clip,
}

impl Within {
    /// The window's own: its `0, 0` at the window's, cut to the whole surface.
    pub const WINDOW: Self = Self { origin: Vec2::ZERO, clip: Clip::Whole };

    /// Where a child called in `area` by a list drawn here is drawn: an inheriting child at this origin moved by its
    /// own, an absolute one at the window's; and either cut to its clip, in the coordinates its mode names, within
    /// this clip.
    pub fn called(self, area: Area) -> Self {
        let (origin, clip, from) = match area {
            Area::Inherit { origin, clip } => (self.origin + origin, clip, self.origin),
            Area::Absolute { clip } => (Vec2::ZERO, clip, Vec2::ZERO),
        };
        let clip = match clip {
            Clip::Whole => self.clip,
            Clip::To(rect) => Clip::To(self.clipped(rect.translate(from))),
        };

        Self { origin, clip }
    }

    /// `rect`, in this list's coordinates, in the window's pixels: moved by its origin, and cut to its clip.
    pub fn cut(self, rect: Rect2) -> Rect2 {
        self.clipped(rect.translate(self.origin))
    }

    /// `rect`, in the window's pixels, cut to its clip.
    fn clipped(self, rect: Rect2) -> Rect2 {
        match self.clip {
            Clip::Whole => rect,
            Clip::To(clip) => rect.intersection(clip),
        }
    }
}

impl Clip {
    /// The pixels of a target `size` pixels across and down that a draw cut to this, in surface pixels, covers, the
    /// target `scale` of the surface's size: each pixel whose middle is within it, so a clip at whole pixels cuts
    /// along them, kept within the target.
    pub(crate) fn pixels(self, scale: [f32; 2], [width, height]: [u32; 2]) -> Cut {
        let Self::To(rect) = self else {
            return Cut::Pixels { x: 0, y: 0, width, height };
        };
        // A target is far fewer pixels across than an `f32` counts exactly, and each bound is clamped within it, so
        // `as` takes its whole part, and a bound that is not a number is none.
        #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let bound = |at: f32, scale: f32, side: u32| at.mul_add(scale, -0.5).ceil().clamp(0.0, side as f32) as u32;
        let [left, right] = [rect.min.x, rect.max.x].map(|at| bound(at, scale[0], width));
        let [top, bottom] = [rect.min.y, rect.max.y].map(|at| bound(at, scale[1], height));
        let across = right.saturating_sub(left);
        let down = bottom.saturating_sub(top);
        let empty = across == 0 || down == 0;
        if empty {
            return Cut::Nothing;
        }

        Cut::Pixels { x: left, y: top, width: across, height: down }
    }
}

/// One entry of a list the renderer keeps: a placement of its sender's, by its id, drawn as the pointer reaches it, a
/// dispatch of its sender's, by its id, a child its sender calls, by the child's id, in the area it places it, or a
/// hit, hit as the pointer reaches it; a shift of the entries after it, to its origin and cut to its clip, or the
/// unshift that closes one; or the keys its sender hears in a window's main frame, as the window is sent them.
#[derive(Debug, Clone, PartialEq)]
pub enum Listed {
    Draw { placement: u64, entry: u32, picks: Picks },
    Run(u64),
    Call { child: ActorId, area: Area },
    Hit { frame: Frame, pass: PassName, rect: Rect2, entry: u32, picks: Picks },
    Shift { origin: Vec2, clip: Clip },
    Unshift,
    Keys { frame: Frame, entry: KeysEntry },
}

/// What the pointer reaches where an entry draws: nothing, or the entry of its list's sender, which blocks it or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Picks {
    Ignores,
    Reaches(Reaching),
}

/// The entry `entry` of the list `actor` sent, which the pointer reaches, and what of the pointer it hears: a [`Reach`]
/// once the walk places it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reaching {
    pub actor: ProtocolRef<Hearer>,
    pub entry: u32,
    pub hearing: Hearing,
}

impl Reaching {
    /// The entry as the window is told of it, drawn with its list's origin at `origin`, in surface pixels.
    pub fn at(&self, origin: Vec2) -> Reach {
        Reach { actor: self.actor, entry: self.entry, origin, hearing: self.hearing.clone() }
    }
}

/// Whether the pointer at the pixel `pixel` of the window reaches the hit `rect`: whether its middle is within it, as
/// a quad drawn over `rect` covers the pixel.
pub fn holds(rect: Rect2, [x, y]: [u32; 2]) -> bool {
    // A window is far fewer pixels across than an `f32` counts exactly.
    #[allow(clippy::cast_precision_loss)]
    let middle = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);

    rect.contains_point(middle)
}

/// Why a list was refused whole: the entry at `at`, counted from zero, was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ListRefused {
    pub at: u32,
    pub why: EntryRefused,
}

/// Why one entry of a list was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryRefused {
    /// No dispatch is kept under the id: never made, released, or run once already.
    Dispatch,
    /// Another actor made the placement or the dispatch, and only its maker lists it.
    NotOwner,
    /// An earlier entry of the list names the same placement or dispatch, or calls the same child.
    Twice,
    /// The entry closes a shift, and none is open.
    Unshifted,
    /// The entry shifts the list, and [`MOST_SHIFTS`] are open already.
    Deep,
    /// The entry shifts the list, and no entry after it closes the shift.
    Unclosed,
    /// The pointer reaches the entry, and the list's sender does not handle the pointer's events.
    Unheard,
    /// The entry declares keys, and the list's sender does not handle the keys.
    KeysUnheard,
    /// The entry's cursor is an image that cannot be shown, for this reason.
    Cursor(CursorUnfit),
}

/// How many shifts a list may have open at once: far more than the scrolls a screen holds one within another.
pub const MOST_SHIFTS: usize = 64;

/// Who made what a list names, as its check looks it up: none when nothing of the sort is kept under the id.
pub trait Listables {
    /// The maker of the placement `placement`, of a mesh or of a text.
    fn placement_maker(&self, placement: u64) -> Option<ActorId>;
    /// The maker of the dispatch `dispatch`.
    fn dispatch_maker(&self, dispatch: u64) -> Option<ActorId>;
}

/// How an entry's ownership check turns out against what the renderer keeps.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Checked {
    /// Keep the entry in the list.
    Keep,
    /// Skip the entry: its placement is not kept (released, or never made; ADR-0031).
    Skip,
}

/// What an entry names that a list names once at most: a placement, a dispatch, or a child called.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Named {
    Placement(u64),
    Dispatch(u64),
    Child(ActorId),
}

/// The lists the renderer keeps: one for each actor, its last that was let through, with the program's root list, the
/// roots a window's main frame is walked from.
/// Identity metadata cached for an actor that submitted a draw list, used by GPU pixel inspection (ADR-0055).
#[derive(Debug, Clone)]
pub struct ActorMeta {
    pub path: ActorPath,
    pub describer: Option<ProtocolRef<EntryDescriber>>,
}

#[derive(Debug)]
pub struct Lists {
    roots: Vec<ActorId>,
    kept: FxHashMap<ActorId, Vec<Listed>>,
    meta: FxHashMap<ActorId, ActorMeta>,
    generation: u64,
}

impl Lists {
    /// No list kept, with the program's root list `roots`, fixed for the program's life (ADR-0055).
    pub fn new(roots: Vec<ActorId>) -> Self {
        Self { roots, kept: FxHashMap::default(), meta: FxHashMap::default(), generation: 0 }
    }

    /// Records `actor`'s path and optional [`EntryDescriber`] capability for GPU pixel inspection.
    pub fn set_meta(&mut self, actor: ActorId, path: ActorPath, describer: Option<ProtocolRef<EntryDescriber>>) {
        self.meta.insert(actor, ActorMeta { path, describer });
    }

    /// Returns the cached inspection metadata for `actor`, when known.
    #[must_use]
    pub fn meta(&self, actor: ActorId) -> Option<&ActorMeta> {
        self.meta.get(&actor)
    }

    /// Monotonic counter incremented whenever any actor's list is replaced, edited, or dropped.
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// The program's root list: the roots a window's main frame is walked from, in draw order.
    pub fn roots(&self) -> &[ActorId] {
        &self.roots
    }

    /// Checks `list` whole, sent by `by`, against what `kept` keeps, and keeps it in place of `by`'s last list: each
    /// placement and dispatch is one `by` made, each dispatch is kept, and no placement, dispatch, or child is named
    /// twice. A placement id with no kept placement (released, or never made) is skipped, leaving the rest in order
    /// (ADR-0031). One that fails is refused, and `by`'s last list stands.
    pub fn check(&mut self, list: Vec<Listed>, by: ActorId, kept: &impl Listables) -> Result<(), ListRefused> {
        let mut seen = FxHashSet::default();
        let mut open: Vec<u32> = Vec::new();
        let mut kept_list = Vec::with_capacity(list.len());
        for (entry, at) in list.into_iter().zip(0..) {
            let refused = |why| ListRefused { at, why };
            if entry.made_by(by, kept).map_err(refused)? == Checked::Skip {
                continue;
            }
            match entry {
                Listed::Shift { .. } if open.len() == MOST_SHIFTS => return Err(refused(EntryRefused::Deep)),
                Listed::Shift { .. } => open.push(at),
                Listed::Unshift => {
                    let closed = open.pop().is_some();
                    if !closed {
                        return Err(refused(EntryRefused::Unshifted));
                    }
                }
                Listed::Draw { .. }
                | Listed::Run(_)
                | Listed::Call { .. }
                | Listed::Hit { .. }
                | Listed::Keys { .. } => {}
            }
            if let Some(named) = entry.named()
                && !seen.insert(named)
            {
                return Err(refused(EntryRefused::Twice));
            }
            kept_list.push(entry);
        }
        if let Some(at) = open.pop() {
            return Err(ListRefused { at, why: EntryRefused::Unclosed });
        }
        self.kept.insert(by, kept_list);
        self.generation += 1;

        Ok(())
    }

    /// Takes the placement or dispatch `id`, which its maker `by` released, out of `by`'s list, keeping the rest in
    /// order.
    pub fn released(&mut self, id: u64, by: ActorId) {
        let Some(list) = self.kept.get_mut(&by) else {
            return;
        };
        // A list names a placement or dispatch once at most (`check` refuses one named twice), so the search stops at
        // the first entry naming it.
        let named = list.iter().position(|entry| entry.names(id));
        if let Some(at) = named {
            list.remove(at);
            self.generation += 1;
        }
    }

    /// Drops the list of `actor`, which ended. A list that calls it keeps the call: an actor made again where it stood
    /// is drawn there once it sends a list.
    pub fn ended(&mut self, actor: ActorId) {
        self.meta.remove(&actor);
        if self.kept.remove(&actor).is_some() {
            self.generation += 1;
        }
    }

    /// Every placement every list kept draws, in no order.
    pub fn all(&self) -> impl Iterator<Item = u64> {
        self.kept.values().flatten().filter_map(|entry| match entry {
            Listed::Draw { placement, .. } => Some(*placement),
            Listed::Run(_)
            | Listed::Call { .. }
            | Listed::Hit { .. }
            | Listed::Shift { .. }
            | Listed::Unshift
            | Listed::Keys { .. } => None,
        })
    }

    /// The draws, dispatches, hits, and keys listed from `roots`, in the order of the walk, each where its list is
    /// drawn: each root's list in turn, [`Within::WINDOW`], each child entered where it is called, placed as its
    /// call's area says within its caller, so a list's calls draw between its own entries as it lists them
    /// (ADR-0055). An actor no list from `roots` calls is not drawn.
    pub fn walk(&self, roots: Vec<ActorId>) -> Walked<'_> {
        Walked { kept: &self.kept, roots: roots.into_iter(), entered: Vec::new() }
    }
}

/// The walk of the lists from a set of roots, as [`Lists::walk`] answers it.
pub struct Walked<'a> {
    kept: &'a FxHashMap<ActorId, Vec<Listed>>,
    roots: vec::IntoIter<ActorId>,
    /// The lists being drawn, the one called last on top: a stack, so the walk's depth costs no frames.
    entered: Vec<Entered<'a>>,
}

/// A list being drawn: what is left of it, where its entries are drawn now, and where they were drawn before each
/// shift still open, the last opened on top.
struct Entered<'a> {
    owner: ActorId,
    list: slice::Iter<'a, Listed>,
    actor_origin: Vec2,
    within: Within,
    shifted: Vec<Within>,
}

/// One entry the walk reaches, drawn `within` where its list is, owned by `owner`, whose own draw list was entered at
/// `actor_origin` (excluding shifts opened inside `owner`'s own list).
#[derive(Debug, Clone, Copy)]
pub struct Walking<'a> {
    pub owner: ActorId,
    pub entry: &'a Listed,
    pub within: Within,
    pub actor_origin: Vec2,
}

impl Walked<'_> {
    /// Enters the list of `actor`, drawn `within`, when it has one. No actor stands deeper than a path's most
    /// segments, so a call that would go deeper, which only two ids that collide could write, is not entered.
    fn enter(&mut self, actor: ActorId, within: Within) {
        let Some(list) = self.kept.get(&actor) else {
            return;
        };
        let shallow = self.entered.len() < ActorPath::MAX_DEPTH;
        if shallow {
            self.entered.push(Entered {
                owner: actor,
                list: list.iter(),
                actor_origin: within.origin,
                within,
                shifted: Vec::new(),
            });
        }
    }
}

impl<'a> Iterator for Walked<'a> {
    type Item = Walking<'a>;

    /// The next entry that draws, runs, is hit, or declares keys: each call entered, and each shift and unshift taken
    /// in where it stands, moving where the entries after it are drawn.
    fn next(&mut self) -> Option<Walking<'a>> {
        loop {
            let Some(Entered { owner, list, actor_origin, within, shifted }) = self.entered.last_mut() else {
                let root = self.roots.next()?;
                self.enter(root, Within::WINDOW);
                continue;
            };
            let owner = *owner;
            let actor_origin = *actor_origin;
            let caller = *within;
            match list.next() {
                Some(Listed::Call { child, area }) => self.enter(*child, caller.called(*area)),
                Some(Listed::Shift { origin, clip }) => {
                    shifted.push(caller);
                    *within = caller.called(Area::Inherit { origin: *origin, clip: *clip });
                }
                Some(Listed::Unshift) => {
                    if let Some(before) = shifted.pop() {
                        *within = before;
                    }
                }
                Some(entry @ (Listed::Draw { .. } | Listed::Run(_) | Listed::Hit { .. } | Listed::Keys { .. })) => {
                    return Some(Walking { owner, entry, within: caller, actor_origin });
                }
                None => {
                    self.entered.pop();
                }
            }
        }
    }
}

impl Listed {
    /// Whether it draws or runs what is kept under `id`: a placement or a dispatch.
    fn names(&self, id: u64) -> bool {
        match *self {
            Self::Draw { placement, .. } => placement == id,
            Self::Run(dispatch) => dispatch == id,
            Self::Call { .. } | Self::Hit { .. } | Self::Shift { .. } | Self::Unshift | Self::Keys { .. } => false,
        }
    }

    /// What it names that a list names once at most: none for a hit or a declaration of keys.
    const fn named(&self) -> Option<Named> {
        match *self {
            Self::Draw { placement, .. } => Some(Named::Placement(placement)),
            Self::Run(dispatch) => Some(Named::Dispatch(dispatch)),
            Self::Call { child, .. } => Some(Named::Child(child)),
            Self::Hit { .. } | Self::Shift { .. } | Self::Unshift | Self::Keys { .. } => None,
        }
    }

    /// Checks that `by` made the placement or dispatch it names, as `kept` finds it kept: skips a placement with none
    /// kept (released, or never made; ADR-0031), refuses an unkept dispatch, and refuses one another actor made.
    fn made_by(&self, by: ActorId, kept: &impl Listables) -> Result<Checked, EntryRefused> {
        match *self {
            Self::Draw { placement, .. } => match kept.placement_maker(placement) {
                Some(maker) if maker == by => Ok(Checked::Keep),
                Some(_) => Err(EntryRefused::NotOwner),
                None => Ok(Checked::Skip),
            },
            Self::Run(dispatch) => match kept.dispatch_maker(dispatch) {
                Some(maker) if maker == by => Ok(Checked::Keep),
                Some(_) => Err(EntryRefused::NotOwner),
                None => Err(EntryRefused::Dispatch),
            },
            Self::Call { .. } | Self::Hit { .. } | Self::Shift { .. } | Self::Unshift | Self::Keys { .. } => {
                Ok(Checked::Keep)
            }
        }
    }
}

impl Entry {
    /// What the renderer keeps of it, the entry numbered `at` of its list: a placement or a dispatch by its id, a call
    /// by its child's, which `child_id` answers for the child's segment beneath the list's sender, and a hit as it is,
    /// each the pointer reaches with the entry of `hearer`, the list's sender, when its sender handles the pointer's
    /// events, showing its cursor, whose image's pixels are as long as `length` reads; and a declaration of keys as the
    /// entry of `key_hearer`, the list's sender, when it handles the keys. Refused when the pointer reaches it or it
    /// declares keys, and its sender handles none, and when its cursor's image cannot be shown.
    pub(crate) fn listed(
        &self,
        at: u32,
        (hearer, key_hearer): (Option<ProtocolRef<Hearer>>, Option<ProtocolRef<KeyHearer>>),
        (child_id, length): (impl Fn(&PathSegment) -> ActorId, impl Fn(&Bytes) -> usize),
    ) -> Result<Listed, EntryRefused> {
        let picks = |pointer: &Pointer| -> Result<Picks, EntryRefused> {
            let hearing = match pointer {
                Pointer::Ignores => return Ok(Picks::Ignores),
                Pointer::Blocks(cursor) => Hearing::Everything { blocks: true, cursor: cursor.clone() },
                Pointer::Passes(cursor) => Hearing::Everything { blocks: false, cursor: cursor.clone() },
                Pointer::Presses => Hearing::Presses,
            };
            if let Hearing::Everything { cursor: Cursor::Image(image), .. } = &hearing {
                image.check(length(&image.pixels)).map_err(EntryRefused::Cursor)?;
            }
            let actor = hearer.ok_or(EntryRefused::Unheard)?;

            Ok(Picks::Reaches(Reaching { actor, entry: at, hearing }))
        };
        let listed = match self {
            Self::Draw { placement, pointer } => {
                Listed::Draw { placement: placement.id, entry: at, picks: picks(pointer)? }
            }
            Self::Run(dispatch) => Listed::Run(dispatch.id),
            Self::Call { child, area } => Listed::Call { child: child_id(&child.child.segment()), area: *area },
            Self::Hit { frame, pass, rect, pointer } => {
                Listed::Hit { frame: *frame, pass: *pass, rect: *rect, entry: at, picks: picks(pointer)? }
            }
            Self::Shift { origin, clip } => Listed::Shift { origin: *origin, clip: *clip },
            Self::Unshift => Listed::Unshift,
            Self::Keys { frame, keys, blocks } => {
                let actor = key_hearer.ok_or(EntryRefused::KeysUnheard)?;
                Listed::Keys {
                    frame: *frame,
                    entry: KeysEntry { actor, entry: at, keys: keys.clone(), blocks: *blocks },
                }
            }
        };

        Ok(listed)
    }
}
