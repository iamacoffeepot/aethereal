//! A screen's runtime (ADR-0056: A screen is an actor): what the library keeps in the screen's actor, and what it does
//! in each of the screen's turns that is the library's.
//!
//! In the first `Prepare` (ADR-0020) after anything it reads may have changed, the screen's view builds its tree whole
//! and hands it to [`Screen::prepare_at`], which compares it with the last:
//!
//! - **Identical, and nothing outside the tree changed since:** nothing more. No layout, no mail, and the renderer keeps
//!   the last list (ADR-0031).
//! - **Different:** the tree is laid out; a widget that would draw what it drew lists it again, the rest are drawn and
//!   their draws compared with the last by key, and only what changed is sent; the draw list is sent when it changed.
//!
//! What a view reads may have changed after any turn of its actor but a `Prepare`, which [`Turned`] tells the screen of,
//! and after a `Prepare` that laid out, looked at the tooltips, or settled an animation ([`Screen::wants_view`]): no
//! handler marks what it changed, so nothing can be forgotten. In any other `Prepare` the last tree stands
//! ([`Screen::prepare_last_at`]).
//!
//! What changes outside the tree goes through the library, so
//! the library knows to lay out at the next `Prepare` though the tree is the same: a font's metrics coming, the
//! screen's size, frame, or UI scale changing ([`Screen::resize`]), and input changing a widget's state or the screen's
//! focus ([`Screen::pointed`], [`Screen::keyed`]).
//!
//! What a layout lists, in tree order, is each widget's draws, then a hit over its box when the pointer reaches it,
//! after the keys the screen declares; and the library keeps what each entry of the list it sent is, so input through
//! an entry reaches the widget that listed it (ADR-0056: Widget state is kept by key; Focus and keys). What a scroll
//! holds is listed within a shift that slides it by the offset its state keeps, clamped to what it can scroll as it is
//! laid out, and cuts it to its content box; a list in a scroll builds only the items that can show, as
//! [`Screen::rows`] says. The content of each
//! open popup is listed after everything else, in its own layer of the screen's top layer, in tree order: placed against
//! its anchor and cut by nothing around it, behind a hit that blocks the rest of the screen when it is modal. A child
//! actor the screen places in a slot is called where the slot's content box is, at the slot's place in the list, and is
//! mailed its size whenever it changed; a hit that hears presses alone is listed over it, so a press into the child
//! clears the screen's focus and shuts its popups as a press elsewhere in the screen does. A widget that drags, or that
//! takes drops, is listed with a hit though it says nothing of the pointer, so a press reaches the one and a release is
//! over the other; once its drag begins, a source's hit declares the drag's cursor, and the target a drag of the
//! screen's own is over draws lit.
//!
//! Each turn returns [`Orders`], the mail the library sends, which the screen's handler sends through its turn
//! ([`Orders::send`]); a turn of input returns [`Heard`], which the screen's handler takes in as
//! [`take_in`](crate::take_in) says. The handlers themselves are written by [`screen!`](crate::screen!).
//!
//! It is the library an actor block takes in, `#[actor(with(aethereal_ui::screen))]` (ADR-0059): the block's `Handles`
//! is [`handles!`] of the kinds its own handlers take, and its `Depends` is [`depends!`] of the types it depends on,
//! each the library's list with the block's; the screen's markup, [`view!`](crate::view!), writes the library's
//! handlers through [`screen!`](crate::screen!), beside the block.

#[cfg(test)]
mod again;
mod animate;
#[cfg(test)]
mod animate_tests;
mod around;
mod children;
mod clipboard;
mod drags;
mod input;
mod inspect;
mod keys;
mod layers;
mod listings;
#[cfg(test)]
mod micro_tests;
mod orders;
mod pictures;
mod popups;
mod program;
mod scratch;
mod scrolls;
mod selection;
mod shown;
#[cfg(test)]
mod streaming;
mod targeted;
#[cfg(test)]
mod tests;
mod turned;

pub use crate::marks::Marking;
pub use crate::{depends, handles};
pub use animate::{AnimChannel, Animator, NodeTargets, SETTLE_EPSILON, SampledNode};
pub use clipboard::{Clipping, Copying, Pasting};
pub use drags::Landing;
pub use input::{Heard, ImeAsked};
pub use inspect::{
    AuditLevel, DEFAULT_LAYOUT_SHIFT_TOLERANCE_PIXELS, InspectScreen, InspectedNode, LayoutFinding, LayoutFindingKind,
    LayoutSeverity, LayoutShift, LayoutShiftKind, NodeVisibility, PopupDismiss, SandboxAction, SandboxInput,
    SandboxInputApplied, Sandboxable, ScreenDriver, ScreenInspected, UiInvariantError, assert_disabled_inert,
    assert_focus_shown, assert_interactive_hover, assert_lands, assert_no_layout_shift, assert_popup_dismisses,
    assert_screen_clean, check_disabled_inert, check_focus_shown, check_interactive_hover, check_lands,
    check_no_layout_shift, check_popup_dismisses, check_screen_clean,
};
pub use layers::{DORMANT_TTL, DrawKey, Instancing, MAX_DORMANT_LAYERS, Placing, TextPlacing, Texting};
pub use orders::{Ordering, Orders};
pub use pictures::{Picturing, Texturing};
pub use popups::Tipping;
pub use program::{Meshing, MetricsAsked, Programming, Shaping, Uniforming, Whitening};
pub use scrolls::{RowPlaces, Rows};
pub use turned::{HoldsScreen, Turned};

use crate::Jump;
use crate::child::{self, calling};
use crate::draw::{Content, layered_with_opacity};
use crate::fonts::{Asker, Fonts, Measuring, Texts};
use crate::layout::{Boxed, Laidout, Layouts, Placement};
use crate::marks::Marks;
use crate::style::{Border, Edges, Motion, MotionPolicy, Shadow, Style};
use crate::table::{Focus, Table};
use crate::tree::{
    ByPath, Composite, Difference, Flat, Flattened, KeyPath, Look, Memos, Node, Segment, Shape, Tree, TreeRefused,
};
use crate::widget::{
    Arrange, Draws, Focused, Hovered, Laid, Lit, Piece, Quad, Sample, Selected, ShadowDraw, VisualTransform, anchor,
};
use aethereal_actor::{Answer, Beginning, DependsOn, Fault, Level, On, Prepare, Receives, Time, path};
use aethereal_data::{Bound, Ephemeral, Plain, Str};
use aethereal_math::{Rect2, Vec2};
use aethereal_render::Release;
use aethereal_render::Renderer;
use aethereal_render::draw_list::{Area, Callee, Clip, Entry, Pointer};
use aethereal_render::font::Metrics;
use aethereal_render::frame::Shaped;
use aethereal_render::frame::{Frame, ShapeOf};
use aethereal_render::inspect::{DescribedElement, ElementKind, EntryDescribed, InspectProperty, SourceLocation};
use aethereal_render::pass::{Pass, PassName};
use aethereal_render::text::{Colour, Face};
#[cfg(test)]
use aethereal_render::texture::TextureId;
use aethereal_window::Cursor;
use around::{Around, Holding, Slid, Stood};
use children::Told;
use core::mem::{self, discriminant};
use core::time::Duration;
use drags::Grip;
use input::{Hold, PendingFocus, Presses, Typed};
use keys::{Declared, Ime, Modifiers, Role, Taking};
use layers::{DormantSweep, Layer};
use listings::{Listed as Listing, Listings, Reading, Visual};
use pictures::Pictures;
use popups::{
    Hover, HoverIntent, Layers, POPUP_ENTER_MOTION, Pending, Popper, PopupCorridorGeometry, PopupExits, Stands, Touch,
    lift, past_anchor, popper, spans_into,
};
use program::Program;
use scratch::LayoutScratch;
use scrolls::{Sections, Window, Windowing};
use selection::Building;
use shown::Shown;

/// Where a screen draws: the pass of the frame each of its draws joins, a window's interface pass for a screen over
/// what the program drew.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
pub struct Target {
    pub frame: Frame,
    pub pass: PassName,
}

impl Target {
    /// The pass `P` of `frame`.
    #[must_use]
    pub const fn of<P: Pass>(frame: Frame) -> Self {
        Self { frame, pass: PassName::of::<P>() }
    }
}

/// How big a screen is and what it draws into: its own size, which its root lays out to, in pixels; the size of the
/// frame it draws in, in pixels; and its UI scale, the pixels of one logical pixel.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
pub struct Viewport {
    pub size: Vec2,
    pub frame_width: u32,
    pub frame_height: u32,
    pub scale: f32,
}

impl Viewport {
    /// A screen that fills a window `width` by `height` pixels at a UI scale of `scale`.
    #[must_use]
    pub fn window(width: u32, height: u32, scale: f32) -> Self {
        // A window's sides are far fewer pixels than an f32 counts exactly.
        #[allow(clippy::cast_precision_loss)]
        let size = Vec2::new(width as f32, height as f32);

        Self { size, frame_width: width, frame_height: height, scale }
    }

    /// Its own box, in its own pixels.
    fn rect(self) -> Rect2 {
        Rect2 { min: Vec2::ZERO, max: self.size }
    }
}

/// The lowest multiplier [`Screen::set_ui_scale`] accepts, keeping layout sizes well above zero.
const MIN_UI_SCALE: f32 = 0.25;

/// The highest multiplier [`Screen::set_ui_scale`] accepts, keeping glyph and quad sizes bounded.
const MAX_UI_SCALE: f32 = 4.0;

/// What the library keeps of a screen: where it draws, how big it is, the program it draws quads with, its widget
/// table, what it has drawn by key, what it drew that the list it last sent may still name, and what it lists in what
/// order, whether it takes every key, the list it last sent and what each entry of it is, what each entry a press reached was when it reached it,
/// while a button is down on it, whether what it last laid out is current, the modifiers held, where the text the last
/// key typed goes, what it last asked of its window's input method, the focus it waits to give a widget its next tree
/// builds, what its tooltips wait on: the hits the pointer
/// reaches, the number of the last hover, and whether the pointer moved since its tooltips were looked at; the size it
/// last told each child it places; where it stands with a drag; its last press, which the next may follow in a row; and
/// whether its view is being built to copy its selection.
#[derive(Debug, Bound)]
pub struct Screen {
    target: Target,
    viewport: Viewport,
    ui_scale: f32,
    program: Program,
    table: Table,
    /// What each draw is, and what the renderer made of it, by key.
    layers: Vec<Layer>,
    /// How many of `layers` are active and still being made, so no list may be sent: counted afresh by each layout's
    /// draw, and counted down as an answer places one or lets one go.
    in_making: u32,
    /// Whether a timer is currently armed to sweep expired dormant layers from `layers`.
    dormant_sweep: DormantSweep,
    /// The draws no longer drawn, or made anew, that the list last sent may still name: released as the next list is
    /// sent.
    retired: Vec<Layer>,
    /// What the last layout lists of its widgets, in tree order.
    order: Vec<Slot>,
    /// The keys the last layout declares, listed before the widgets.
    keys: Vec<Declared>,
    /// Whether it takes every key whatever has its focus, as its `Controls` last said.
    taking: Taking,
    /// The entries of the list last sent.
    listed: Vec<Entry>,
    /// What each entry of the list last sent is, which input through it reaches.
    listing: Vec<Listed>,
    /// How far each entry of the list last sent is drawn from the screen's own coordinates, by the shifts of the
    /// scrolls around it: what input through it is told of the pointer is moved back by it.
    moved: Vec<Vec2>,
    /// The entries of its list a press reached that the window's capture still sends input through, each as it was
    /// when the press reached it: none while no button is down on any.
    held: Vec<Hold>,
    /// The number of the next draw made: an answer for an older one of the same key is let go.
    serial: u64,
    fresh: Fresh,
    modifiers: Modifiers,
    /// Whether the person last steered it by the pointer or by keys, which decides whether its focus ring shows.
    steering: Steering,
    /// Where the text the last key typed goes, as it follows its key.
    typed: Typed,
    ime: Ime,
    pending: PendingFocus,
    /// Optional controlled focus-trap subtree for custom modal overlays that do not use `Popup::modal()`.
    focus_trap: FocusTrap,
    /// The paths of the widgets whose hits the pointer reaches, as the window said it came onto and left each.
    reached: Vec<KeyPath>,
    /// The number of the last hover of a tooltip's anchor: a tooltip's sleep for any other opens nothing.
    hovers: u64,
    hover: Hover,
    /// The size the last layout told each child it places, or found it was told before.
    told: Vec<Told>,
    pictures: Pictures,
    marks: Marks,
    grip: Grip,
    /// The last press of the main button, which the next may follow in a row.
    presses: Presses,
    building: Building,
    /// Whether the list last sent may no longer be the one to send: its order, its keys, or a draw in it changed since.
    sent: Sent,
    unkept: Ephemeral<Worked>,
}

/// How the person last steered a screen, which decides whether its focused widget shows its focus ring, as a browser's
/// `:focus-visible` does: a press of any pointer button steers it by the pointer, so a click on a button leaves no ring
/// behind; a key that is not a modifier alone steers it by keys, so Tab, and any key after a click, shows the ring
/// where focus stands. It starts steered by keys, so a widget the screen focuses of its own accord before any input
/// shows where focus is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Steering {
    Pointer,
    Keys,
}

/// Controlled focus-trap scope for custom modal overlays rendered outside `Popup::modal()`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Plain)]
enum FocusTrap {
    /// No controlled focus trap; `Tab` traverses the screen (or the topmost modal `Popup` if one is open).
    #[default]
    None,
    /// Restricts `Tab`/`Shift+Tab` traversal strictly to focusable descendants of this path.
    Within(KeyPath),
}

impl FocusTrap {
    /// The trapped scope path, if one is active.
    const fn scope(&self) -> Option<&KeyPath> {
        match self {
            Self::Within(scope) => Some(scope),
            Self::None => None,
        }
    }
}

/// Whether the list a screen last sent still stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Sent {
    /// Nothing it is made from changed since it was made.
    Current,
    /// Its order, its keys, or a draw in it changed: it is made again once nothing in it is still being made.
    Stale,
}

/// One place in what a screen lists of its widgets, in tree order.
#[derive(Debug, Clone, PartialEq, Bound)]
enum Slot {
    /// A layer of a widget's draws.
    Draw(DrawKey),
    /// A hit over the box of the widget at `path`, `rect` in the screen's pixels, reached as `pointer` says.
    Hit { path: KeyPath, rect: Rect2, pointer: Pointer },
    /// Invisible pass-through seam-bridge hit spanning the gap between an open hover popup's anchor and content.
    HoverBridge { path: KeyPath, rect: Rect2 },
    /// A hit over `rect`, the whole screen, behind the modal popup at `path`, blocking the pointer from the rest.
    Backdrop { path: KeyPath, rect: Rect2 },
    /// Full-viewport pass-through press hit placed beneath all screen widgets while any non-modal popup is open,
    /// so clicking transparent stage space beneath an overlay screen still shuts its popups.
    Dismiss { rect: Rect2 },
    /// A call of `callee`, the child placed in the slot at `path`, in `area`.
    Call { path: KeyPath, callee: Callee, area: Area },
    /// A hit over `rect`, what the child placed in the slot at `path` is cut to, which hears presses into the child
    /// alone.
    Child { path: KeyPath, rect: Rect2 },
    /// The slots after it, up to the `Unshift` that closes it, what a scroll holds: listed in the scroll's content's
    /// coordinates, where its offset is not counted, and drawn moved to `origin`, its offset back, cut to `clip`, its
    /// content box, both in the coordinates the scroll is listed in.
    Shift { origin: Vec2, clip: Rect2 },
    /// Closes the last `Shift` still open.
    Unshift,
}

impl Slot {
    /// The key of the layer of draws it lists, if it lists one.
    fn draws(&self) -> Option<&DrawKey> {
        match self {
            Self::Draw(key) => Some(key),
            Self::Hit { .. }
            | Self::HoverBridge { .. }
            | Self::Backdrop { .. }
            | Self::Dismiss { .. }
            | Self::Call { .. }
            | Self::Child { .. }
            | Self::Shift { .. }
            | Self::Unshift => None,
        }
    }
}

/// What an entry of the list a screen sent is.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
enum Listed {
    /// Keys the screen declares, as `Role` says.
    Keys(Role),
    /// A layer of a widget's draws, which the pointer does not reach.
    Draw(DrawKey),
    /// A hit over the widget at this path.
    Hit(KeyPath),
    /// A pass-through seam-bridge hit for the open hover popup at this path.
    HoverBridge(KeyPath),
    /// The hit behind the modal popup at this path.
    Backdrop(KeyPath),
    /// Full-viewport pass-through press hit that shuts open non-modal popups when clicking outside the screen.
    Dismiss,
    /// A call of the child placed in the slot at this path, which the pointer reaches through the child's own list.
    Call(KeyPath),
    /// The hit over the child placed in the slot at this path, which a press into the child reaches, and nothing else.
    Child(KeyPath),
    /// A shift of what a scroll holds, or the unshift that closes one, which the pointer does not reach.
    Shift,
    Unshift,
}

/// Whether the last tree's layout holds until the tree changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
enum Fresh {
    /// It was laid out and drawn, or refused, as things stand.
    Current,
    /// It is waiting for something outside it, the program or a font's metrics, whose coming makes it stale.
    Waiting,
    /// Something outside it changed since: a font's metrics came, the screen was resized, or the program was made.
    Stale,
}

/// What a screen works out again rather than keep: the tree it last built, the fonts it knows and what it measured of
/// its texts, what its layouts keep for the next, what each widget last listed, where its last layout put each widget,
/// by key path, in tree order, and what it found of each scroll, in tree order.
/// Cumulative text-layer lifecycle and measurement telemetry recorded by a [`Screen`] for catching text churn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TextStats {
    pub created: u64,
    pub released: u64,
    pub rewritten: u64,
    pub rewrapped: u64,
    pub updated: u64,
    pub moved: u64,
    pub measure_hits: u64,
    pub measure_shaped_hits: u64,
    pub measure_misses: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct TextOrderStats {
    created: u64,
    released: u64,
    rewritten: u64,
    rewrapped: u64,
    updated: u64,
    moved: u64,
}

impl TextOrderStats {
    fn record(&mut self, orders: &Orders) {
        for order in orders.orders() {
            match order {
                orders::Order::Text(..) => self.created += 1,
                orders::Order::Release(Release::Text(_)) => self.released += 1,
                orders::Order::WriteText(_) => self.rewritten += 1,
                orders::Order::RewrapText(_) => self.rewrapped += 1,
                orders::Order::UpdateText(_) => self.updated += 1,
                orders::Order::MoveText(_) => self.moved += 1,
                _ => {}
            }
        }
    }
}

#[derive(Debug, Default)]
struct Worked {
    last: Last,
    /// Whether the view would build the last tree again. Kept here, so a screen that moved onto new code builds its
    /// view with it.
    viewed: Viewed,
    /// How many times the view was built for a `Prepare`.
    views: u64,
    /// The number of the last tree built, counted from one, and of the last build that laid out otherwise than the
    /// tree before it.
    builds: u64,
    relaid: u64,
    /// How the last tree built differed from the one before it.
    difference: Difference,
    /// What each composite marked `memo` in the last tree was built from, by its key path.
    memos: Memos,
    /// The last tree's last flattening, kept for the next.
    shape: Shape,
    fonts: Fonts,
    texts: Texts,
    text_orders: TextOrderStats,
    layouts: Layouts,
    listings: Listings,
    /// What one widget draws is gathered in, empty between widgets: kept from one layout to the next, so a widget that
    /// draws hundreds of quads grows nothing to gather them.
    pieces: Vec<Piece>,
    placed: Vec<(KeyPath, Laid)>,
    windows: Vec<Window>,
    /// Spacer-windowed flex list sections (`Column` / `Row` with `items:`) nested inside scrolls.
    sections: Sections,
    /// Set during `lay_out` when a cold-probed flex section needs one follow-up `Prepare` to emit spacers or build whole.
    sections_stale: bool,
    /// The culling window in content coordinates kept for each scroll, so scrolling within its half-view margin keeps
    /// the listed entries unchanged and updates only the scroll's `Shift`.
    culls: ByPath<Rect2>,
    /// In-screen fallback clipboard used when the host OS clipboard reports `Unavailable`, keeping copy/cut/paste
    /// working between selectable text and inputs within the same screen.
    local_clipboard: Option<Str>,
    /// Entries currently hovered by the window, keeping what each entry number named when `PointerEntered` arrived so a
    /// later `PointerLeft` still reaches the same widget after intermediate redraws renumber the draw list.
    hovered: Vec<(u32, Listed, Vec2)>,
    /// Ephemeral declarative animator holding active interpolation tracks, settled baselines, and [`MotionPolicy`].
    animator: Animator,
    /// Ephemeral visual-only popup and tooltip exit fade snapshots (zero hit/focus blocking on close).
    popup_exits: PopupExits,
    /// Ephemeral hover-intent corridor, seam bridge, and exit-grace tracker for `Opens::Hovered` popups.
    hover_intent: HoverIntent,
    /// Cumulative number of targeted `O(dirty)` animation-only repaint fast-path hits.
    targeted_repaints: u64,
    /// Reusable per-frame layout and listing scratch buffers with post-spike shrink hysteresis.
    scratch: LayoutScratch,
    /// Deferred scroll jumps queued before the target scroll exists in the built tree.
    pending_jumps: Vec<(KeyPath, Jump)>,
    /// Deferred scroll reveals queued before the target node has been laid out.
    pending_reveals: Vec<KeyPath>,
}

impl Worked {
    /// Takes in `tree`, the tree the screen's view built, merged with the last: each node stamped with the build it
    /// last laid out and drew otherwise at, and what its texts keep told what of it lays out or draws otherwise
    /// ([`Relaid`](crate::tree::Relaid)). How it differs from the last. While the screen stands still, the last tree
    /// built the same as the one before it, a tree is first compared with it whole, which stops at the first node that
    /// differs: one equal is let go, and the last stands with its stamps, at the cost of a comparison alone.
    fn built(&mut self, mut tree: Tree) -> Difference {
        let still = self.difference == Difference::Same;
        let unchanged = still && matches!(&self.last, Last::Built(last) if **last == tree);
        if unchanged {
            return Difference::Same;
        }
        self.builds += 1;
        let build = self.builds;
        let Self { last, memos, texts, .. } = self;
        let difference = match last {
            Last::Built(last) => last.merge(&mut tree, texts, memos, build),
            Last::Unbuilt => tree.first(memos, build),
        };
        let relaid = difference == Difference::Layout;
        if relaid {
            self.relaid = build;
        }
        self.difference = difference;
        let Self { last, .. } = self;
        match last {
            Last::Built(kept) => **kept = tree,
            Last::Unbuilt => *last = Last::Built(Box::new(tree)),
        }

        difference
    }
}

/// Whether what a screen's view reads is as it was when the view was last built for a `Prepare`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Viewed {
    /// It may have changed, or the view was not built yet: the next `Prepare` builds it.
    #[default]
    Stale,
    /// It is as it was, so the view would build an equal tree.
    Current,
}

/// The tree a screen last built.
#[derive(Debug, Default)]
enum Last {
    /// None since the screen began, or since it moved.
    #[default]
    Unbuilt,
    Built(Box<Tree>),
}

/// What a `Prepare` did, beside the mail it sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The tree was the last one, and nothing outside it changed: nothing was laid out or drawn, and only a tooltip's
    /// sleep may be sent.
    Unchanged,
    /// The tree was laid out, and what changed of its draws was sent.
    Laid,
    /// The tree was not laid out yet: the program is still being made, or a font's metrics are asked for and the
    /// next `Prepare` after they come lays it out.
    Waiting,
    /// The tree was refused, and logged: it is too deep, or two siblings share a key. The last list stands.
    Refused,
}

/// What [`Screen::prepare`] did, and the mail it sends.
#[derive(Debug)]
pub struct Prepared {
    pub outcome: Outcome,
    pub orders: Orders,
}

impl Screen {
    /// A screen drawing into `target`, `viewport` big, that has drawn nothing: it subscribes to `Prepare` and asks for
    /// the shape of its pass, to make its program against, in its actor's `begin`.
    ///
    /// # Errors
    ///
    /// A fault when the ask was not written.
    pub fn begin<A, R>(target: Target, viewport: Viewport, turn: &mut Beginning<'_, A>) -> Result<Self, Fault>
    where
        A: Receives<On<Prepare>> + Receives<Answer<Shaped, Shaping>> + DependsOn<Renderer, R>,
    {
        turn.subscribe::<Prepare>();
        let shape = ShapeOf { frame: target.frame, pass: target.pass };
        turn.to(path::<Renderer>(())).ask(&shape, &Shaping)?;

        Ok(Self::new(target, viewport))
    }

    /// A screen drawing into `target`, `viewport` big, whose program is being made.
    #[must_use]
    pub(crate) fn new(target: Target, viewport: Viewport) -> Self {
        let policy = if target.frame.offscreen_id().is_some() {
            MotionPolicy::Instant
        } else {
            MotionPolicy::Full
        };
        let worked = Worked { animator: Animator::with_policy(policy), ..Worked::default() };

        Self {
            target,
            viewport,
            ui_scale: 1.0,
            program: Program::Making,
            table: Table::default(),
            layers: Vec::new(),
            in_making: 0,
            dormant_sweep: DormantSweep::Idle,
            retired: Vec::new(),
            order: Vec::new(),
            keys: Vec::new(),
            taking: Taking::Declared,
            listed: Vec::new(),
            listing: Vec::new(),
            moved: Vec::new(),
            held: Vec::new(),
            serial: 0,
            fresh: Fresh::Stale,
            modifiers: Modifiers::default(),
            steering: Steering::Keys,
            typed: Typed::Focus,
            ime: Ime::Stopped,
            pending: PendingFocus::None,
            focus_trap: FocusTrap::None,
            reached: Vec::new(),
            hovers: 0,
            hover: Hover::Settled,
            told: Vec::new(),
            pictures: Pictures::default(),
            marks: Marks::default(),
            grip: Grip::Loose,
            presses: Presses::Unpressed,
            building: Building::Shown,
            sent: Sent::Stale,
            unkept: Ephemeral::new(worked),
        }
    }

    /// Traps `Tab`/`Shift+Tab` focus traversal strictly within descendants of `scope` (for controlled modal overlays).
    pub fn trap_focus_within(&mut self, scope: KeyPath) {
        let next = FocusTrap::Within(scope);
        if self.focus_trap != next {
            self.focus_trap = next;
            self.fresh = Fresh::Stale;
        }
    }

    /// Clears any controlled modal focus trap set by [`Self::trap_focus_within`].
    pub fn clear_focus_trap(&mut self) {
        if self.focus_trap != FocusTrap::None {
            self.focus_trap = FocusTrap::None;
            self.fresh = Fresh::Stale;
        }
    }

    /// The active controlled focus-trap scope, if one is set.
    #[must_use]
    pub const fn focus_trap(&self) -> Option<&KeyPath> {
        self.focus_trap.scope()
    }

    /// Its widget table.
    #[must_use]
    pub const fn table(&self) -> &Table {
        &self.table
    }

    /// The keyboard modifiers currently held down on this screen's window.
    #[must_use]
    pub fn held(&self) -> crate::Held {
        self.modifiers.held()
    }

    /// The node of the composite `build` makes at `path`, which `view!` writes for an element marked `memo`, styled
    /// as `look` says: the composite the last tree built at `path`, taken whole, while it is of the same type, was
    /// styled alike, and is `same` as the composite this view would build, its every input compared; otherwise built.
    #[doc(hidden)]
    pub fn memo<T: Composite + Send + 'static>(
        &self,
        path: &[Segment],
        look: Look,
        build: impl Fn() -> T,
        same: impl FnOnce(&T) -> bool,
    ) -> Node {
        self.unkept.memos.node(path, look, build, same)
    }

    /// Its viewport, as last set.
    #[must_use]
    pub const fn viewport(&self) -> Viewport {
        self.viewport
    }

    /// Its per-screen UI scale multiplier (`1.0` by default).
    #[must_use]
    pub const fn ui_scale(&self) -> f32 {
        self.ui_scale
    }

    /// The effective scale this screen lays out and draws at: `viewport.scale * ui_scale`.
    #[must_use]
    pub fn scale(&self) -> f32 {
        self.viewport.scale * self.ui_scale
    }

    /// The screen's size in its own logical pixels (`viewport.size / scale()`).
    pub fn logical_size(&self) -> Vec2 {
        self.viewport.size / self.scale().max(f32::MIN_POSITIVE)
    }

    /// Whether any declarative animation track, continuous cycle, or popup exit fade is currently active on this screen.
    #[must_use]
    pub fn has_active_animations(&self) -> bool {
        self.unkept.animator.has_active() || self.unkept.popup_exits.has_active()
    }

    /// Active [`MotionPolicy`] governing transitions and springs on this screen.
    #[must_use]
    pub fn motion_policy(&self) -> MotionPolicy {
        self.unkept.animator.policy()
    }

    /// Sets this screen's [`MotionPolicy`], immediately settling any tracks disallowed by the new policy.
    pub fn set_motion_policy(&mut self, policy: MotionPolicy) {
        let changed = self.unkept.animator.set_policy(policy);
        let cleared_exits = if policy == MotionPolicy::Instant {
            self.unkept.popup_exits.clear()
        } else {
            false
        };
        if changed && policy == MotionPolicy::Full {
            self.unkept.listings.end(true);
        }
        if changed || cleared_exits {
            self.fresh = Fresh::Stale;
        }
    }

    /// Immediately snaps all active animation tracks and ephemeral popup exit fades to their settled state.
    pub fn settle_animations(&mut self) {
        let settled = self.unkept.animator.settle_all();
        let cleared_exits = self.unkept.popup_exits.clear();
        if settled || cleared_exits {
            self.fresh = Fresh::Stale;
        }
    }

    /// Explicitly seeds a scalar animation baseline for `(path, channel)` so the next mount targeting another value
    /// runs an enter animation from `value`.
    pub fn seed_animation_scalar(&mut self, path: KeyPath, channel: AnimChannel, value: f32) {
        self.unkept.animator.seed_scalar(path, channel, value);
        self.fresh = Fresh::Stale;
    }

    /// Explicitly seeds a colour animation baseline for `(path, channel)` so the next mount targeting another colour
    /// runs an enter animation from `value`.
    pub fn seed_animation_colour(&mut self, path: KeyPath, channel: AnimChannel, value: Colour) {
        self.unkept.animator.seed_colour(path, channel, value);
        self.fresh = Fresh::Stale;
    }

    /// Advances deterministic animation time by `millis` on the screen's most recently prepared tree without
    /// rebuilding the tree, returning the resulting [`Prepared`] frame.
    pub fn advance_time_millis(&mut self, millis: u64) -> Prepared {
        let next = self.unkept.animator.last_time() + Duration::from_millis(millis);

        self.prepare_last_at(&[], next)
    }

    /// Cumulative number of Taffy layout passes executed by this screen (excludes cached layout fast-path hits).
    #[must_use]
    pub fn layout_runs(&self) -> u64 {
        self.unkept.layouts.runs()
    }

    /// Cumulative number of times the screen's view was built for a `Prepare`: a `Prepare` of a screen nothing happened
    /// to since the last builds none.
    #[must_use]
    pub fn views_built(&self) -> u64 {
        self.unkept.views
    }

    /// Cumulative number of animation ticks handled by the targeted `O(dirty)` repaint fast path without running full
    /// `lay_out`.
    #[must_use]
    pub fn targeted_animation_repaints(&self) -> u64 {
        self.unkept.targeted_repaints
    }

    /// Cumulative text lifecycle and measurement cache telemetry recorded since construction or the last
    /// [`reset_text_stats`](Self::reset_text_stats).
    #[must_use]
    pub fn text_stats(&self) -> TextStats {
        let (measure_hits, measure_shaped_hits, measure_misses) = self.unkept.texts.counts();
        let o = self.unkept.text_orders;
        TextStats {
            created: o.created,
            released: o.released,
            rewritten: o.rewritten,
            rewrapped: o.rewrapped,
            updated: o.updated,
            moved: o.moved,
            measure_hits,
            measure_shaped_hits,
            measure_misses,
        }
    }

    /// Resets cumulative text lifecycle and measurement cache telemetry counters to zero.
    pub fn reset_text_stats(&mut self) {
        self.unkept.text_orders = TextOrderStats::default();
        self.unkept.texts.reset_counts();
    }

    pub(super) fn record_text_orders(&mut self, orders: &Orders) {
        self.unkept.text_orders.record(orders);
    }

    /// Sets this screen's UI scale multiplier, clamped to `[0.25, 4.0]` (non-finite values are ignored): a change
    /// lays it out at the next `Prepare` though its tree is the same.
    pub fn set_ui_scale(&mut self, scale: f32) {
        if !scale.is_finite() {
            return;
        }
        let clamped = scale.clamp(MIN_UI_SCALE, MAX_UI_SCALE);
        if clamped == self.ui_scale {
            return;
        }
        self.ui_scale = clamped;
        self.fresh = Fresh::Stale;
    }

    /// Where its last layout put the widget at `path`: its box, content box, and clip in the screen's pixels, and the
    /// UI scale it was laid out at. What a screen sizes from its layout rather than its window, as a chart cut into as
    /// many columns as its box holds, reads it here, a layout behind: a view builds its tree before that tree is laid
    /// out, so what it reads is the box the tree before it was given. `None` for a path the last layout laid nothing
    /// at: before the first, for a widget not shown, and after the screen moved onto new code, until it lays out again.
    #[must_use]
    pub fn laid(&self, path: &KeyPath) -> Option<Laid> {
        self.unkept.placed.iter().find(|(placed, _)| placed == path).map(|(_, laid)| *laid)
    }

    /// Describes the widget or child slot that emitted draw-list entry `entry` (as returned by GPU
    /// [`InspectPixel`](aethereal_render::inspect::InspectPixel) picking), in O(1) listing lookup + O(depth) tree
    /// lookup, with zero full-tree walks and zero `type_name` reflection.
    #[must_use]
    pub fn describe_entry(&self, entry: u32) -> EntryDescribed {
        let Some(listed) = self.listing.get(entry as usize) else {
            return EntryDescribed::Unknown;
        };
        let path = match listed {
            Listed::Draw(draw) => &draw.path,
            Listed::Hit(path) | Listed::Backdrop(path) => path,
            Listed::Call(path) | Listed::Child(path) => {
                let rect = self.laid(path).map_or(Rect2 { min: Vec2::ZERO, max: Vec2::ZERO }, |laid| laid.rect);
                return EntryDescribed::Child { path: path.format_str(), rect };
            }
            Listed::Keys(_) | Listed::Shift | Listed::Unshift | Listed::Dismiss | Listed::HoverBridge(_) => {
                return EntryDescribed::Unknown;
            }
        };
        let Last::Built(tree) = &self.unkept.last else {
            return EntryDescribed::Unknown;
        };
        let Some(node) = tree.find(path) else {
            return EntryDescribed::Unknown;
        };
        let laid = self.laid(path);
        let state = self.table.held(path, node.widget().state_kind()).unwrap_or_default();
        let interactive = node.widget().pointer(state) != Pointer::Ignores;
        let raw = node.widget().read();
        let trimmed = raw.trim();
        let text = if !trimmed.is_empty() {
            Str::copy_str(trimmed)
        } else if !node.children().is_empty() {
            collect_descendant_text(node, 96)
        } else {
            Str::empty()
        };

        let kind = if interactive {
            ElementKind::Control
        } else if !trimmed.is_empty() {
            ElementKind::Text
        } else if !node.children().is_empty() {
            ElementKind::Container
        } else {
            ElementKind::Widget
        };
        let mut properties = Vec::new();
        if let Some(placed) = laid {
            properties.push(InspectProperty::vec2("size", placed.rect.size()));
        }
        properties.push(InspectProperty::bool("interactive", interactive));

        let radius = laid.map_or(0.0, |placed| node.style().radius * placed.scale);
        let source = resolve_node_source(tree, path, node);
        EntryDescribed::Element(DescribedElement {
            kind,
            path: path.format_str(),
            name: node.name().map(Str::from_static),
            text,
            rect: laid.map(|laid| laid.rect),
            visible: laid.map(|laid| laid.rect.intersection(laid.clip)),
            radius,
            interactive,
            properties,
            source,
        })
    }

    /// The scaled corner radius (in surface pixels) of the laid-out widget at `path`, or `0.0` when absent or square.
    #[must_use]
    pub fn style_radius(&self, path: &KeyPath) -> f32 {
        let Last::Built(tree) = &self.unkept.last else {
            return 0.0;
        };
        let (Some(node), Some(laid)) = (tree.find(path), self.laid(path)) else {
            return 0.0;
        };
        node.style().radius * laid.scale
    }

    /// The number of the entry in the draw list last sent that is the hit over the widget at `path`, if any.
    #[must_use]
    pub fn hit_entry(&self, path: &KeyPath) -> Option<u32> {
        let listed = Listed::Hit(path.clone());
        self.listing.iter().position(|entry| *entry == listed).and_then(|at| u32::try_from(at).ok())
    }

    /// The number of the entry in the draw list last sent that is the hover bridge for the popup at `path`, if any.
    #[must_use]
    pub fn bridge_entry(&self, path: &KeyPath) -> Option<u32> {
        let listed = Listed::HoverBridge(path.clone());
        self.listing.iter().position(|entry| *entry == listed).and_then(|at| u32::try_from(at).ok())
    }

    /// Creates a pre-initialized offscreen [`Screen`] at `width` by `height` logical pixels (scale 1.0) with its
    /// draw program ready, for deterministic widget tests inside this crate.
    #[cfg(test)]
    #[must_use]
    pub fn new_for_test(width: u32, height: u32) -> Self {
        use aethereal_render::pass::Interface;

        let mut screen =
            Self::new(Target::of::<Interface>(Frame::Main(tests::id(0))), Viewport::window(width, height, 1.0));
        let made = program::Made {
            mesh: tests::id(1),
            program: tests::id(2),
            fills: tests::id(5),
            marks: tests::id(6),
            uniforms: tests::id(3),
            white: tests::id(4),
        };
        screen.program = Program::Made(made);

        screen
    }

    /// Answers pending draw-list and picture orders with synthetic renderer ids so the screen commits its hits, keys,
    /// and texture releases, returning `(pictures_requested, textures_released)`.
    #[cfg(test)]
    pub fn answer_test_orders(&mut self, orders: &Orders, next_texture_id: &mut u64) -> (usize, Vec<TextureId>) {
        use aethereal_actor::Answered;
        use aethereal_render::texture::Textured;

        let every = tests::answered(self, orders, false);
        let mut requested = 0;
        let mut released = Vec::new();
        for order in &every {
            match order {
                orders::Order::Picture(context, _) => {
                    *next_texture_id += 1;
                    let id = tests::id(*next_texture_id);
                    let _ = self.pictured(Answered::Yes(Textured::Made(id)), *context);
                    requested += 1;
                }
                orders::Order::Release(Release::Texture(texture)) => {
                    released.push(*texture);
                }
                _ => {}
            }
        }

        (requested, released)
    }

    /// Whether a full-viewport modal scrim draw layer is currently listed for the popup at `path`.
    #[must_use]
    pub fn has_modal_scrim(&self, path: &KeyPath) -> bool {
        self.listing.iter().any(|item| matches!(item, Listed::Draw(key) if key.path == *path && key.layer == u32::MAX))
    }

    /// Whether a modal backdrop hit entry is currently listed for the popup at `path`.
    #[must_use]
    pub fn has_modal_backdrop(&self, path: &KeyPath) -> bool {
        self.listing.iter().any(|item| *item == Listed::Backdrop(path.clone()))
    }

    /// The draw-list entry index of the modal backdrop for `path`, if listed.
    #[cfg(test)]
    #[must_use]
    pub fn backdrop_entry(&self, path: &KeyPath) -> Option<u32> {
        let listed = Listed::Backdrop(path.clone());
        self.listing.iter().position(|entry| *entry == listed).and_then(|at| u32::try_from(at).ok())
    }

    /// Pointer behavior of the listed modal backdrop hit entry for `path`, if any.
    #[cfg(test)]
    #[must_use]
    pub fn backdrop_pointer(&self, path: &KeyPath) -> Option<Pointer> {
        let index = self.listing.iter().position(|item| *item == Listed::Backdrop(path.clone()))?;
        match self.listed.get(index) {
            Some(Entry::Hit { pointer, .. }) => Some(pointer.clone()),
            _ => None,
        }
    }

    /// Whether the popup at `path` is currently open.
    #[must_use]
    pub fn popup_open(&self, path: &KeyPath) -> bool {
        let Some(widget) = self.widget(path) else {
            return false;
        };
        let Some(popper) = popper(widget) else {
            return false;
        };
        popper.open(&self.table, path)
    }

    /// Whether entering or leaving `path` can affect the drawn fill or hover shading of `path` or any ancestor.
    fn hover_affects_draw(&self, path: &KeyPath) -> bool {
        let Last::Built(tree) = &self.unkept.last else {
            return false;
        };
        let segments = path.segments();
        for len in 0..=segments.len() {
            let ancestor = KeyPath::of(&segments[..len]);
            let Some(node) = tree.find(&ancestor) else {
                continue;
            };
            if !node.widget().disabled() && (node.style().has_hover_style() || node.widget().draws_hover()) {
                return true;
            }
        }
        false
    }

    /// Synchronously reconciles hover state, layout rects, and hit/key listings against the last built tree so
    /// standalone [`Screen`] verification checks observe open/closed popups and hit entries without an actor loop.
    fn settle_for_verify(&mut self) {
        let mut orders = Orders::default();
        let now = self.unkept.animator.last_time();
        if self.hover == Hover::Moved || self.unkept.hover_intent.has_expired(now) {
            self.hover(&mut orders, now);
        }
        self.settle_animations();
        let saved_policy = self.motion_policy();
        let _ = self.unkept.animator.set_policy(MotionPolicy::Instant);
        if self.fresh == Fresh::Stale {
            let outcome = self.lay_out(&mut orders, &[], (Time::ZERO, true));
            if outcome == Outcome::Laid {
                self.fresh = Fresh::Current;
            }
            if self.sent == Sent::Stale {
                self.listed_now(&mut orders);
                self.sent = Sent::Current;
            }
        }
        let _ = self.unkept.animator.set_policy(saved_policy);
    }

    /// Sets how big the screen is and what it draws into: a change lays it out at the next `Prepare` though its tree
    /// is the same, and a frame of another size is written to the program's uniform.
    pub fn resize(&mut self, viewport: Viewport) -> Orders {
        let mut orders = Orders::default();
        if viewport == self.viewport {
            return orders;
        }
        let framed =
            (viewport.frame_width, viewport.frame_height) != (self.viewport.frame_width, self.viewport.frame_height);
        self.viewport = viewport;
        self.fresh = Fresh::Stale;
        if framed {
            self.program.write_frame(viewport, &mut orders);
        }

        orders
    }

    /// Prepares what the screen draws from `tree`, the tree its view built this `Prepare`: nothing when it is the
    /// last tree and nothing outside it changed; otherwise it is laid out and what changed of its draws is sent, with
    /// the keys it declares: `hotkeys`, the screen's own, by their places on the keyboard, and the focus keys. When the
    /// tree changed or the pointer moved onto or off a hit, its tooltips are looked at first: one newly hovered sleeps
    /// for its delay, and one left shuts. Focus the screen waits to give a widget it did not hold is given in it now.
    pub fn prepare(&mut self, tree: Tree, hotkeys: &[&'static str]) -> Prepared {
        self.prepare_at(tree, hotkeys, Time::ZERO)
    }

    /// Prepares what the screen draws from `tree` at chassis timestamp `now` (used to age dormant off-screen GPU
    /// layers toward eviction).
    pub fn prepare_at(&mut self, tree: Tree, hotkeys: &[&'static str], now: Time) -> Prepared {
        self.unkept.views += 1;
        let difference = self.unkept.built(tree);

        self.prepare_built(difference, hotkeys, now)
    }

    /// Prepares what the screen draws at chassis timestamp `now` from the tree its view last built, as
    /// [`Self::prepare_at`] does handed an equal one: what the screen does when it does not
    /// [want its view](Self::wants_view).
    pub fn prepare_last_at(&mut self, hotkeys: &[&'static str], now: Time) -> Prepared {
        if matches!(self.unkept.last, Last::Unbuilt) {
            return Prepared { outcome: Outcome::Unchanged, orders: Orders::default() };
        }

        self.prepare_built(Difference::Same, hotkeys, now)
    }

    /// Whether this `Prepare` needs the screen's view built: what the view reads may have changed since it last was.
    ///
    /// A view reads its actor alone, so it builds an equal tree again until a turn of the actor runs or a `Prepare`
    /// changes what the screen answers it: a layout, a look at the tooltips, or an animation that settled.
    #[must_use]
    pub fn wants_view(&self) -> bool {
        self.unkept.viewed == Viewed::Stale || self.fresh == Fresh::Stale
    }

    /// Notes that a turn of the screen's actor other than its `Prepare` is about to run, so the next `Prepare` builds
    /// its view.
    pub fn turned(&mut self) {
        self.unkept.viewed = Viewed::Stale;
    }

    /// Prepares what the screen draws from the last tree built, which differs from the one before it as `difference`
    /// says.
    fn prepare_built(&mut self, difference: Difference, hotkeys: &[&'static str], now: Time) -> Prepared {
        let mut orders = Orders::default();
        let animated = self.unkept.animator.advance(now) | self.unkept.popup_exits.advance(now);
        let same = difference == Difference::Same;
        self.settle_focus();
        self.settle_jumps();
        // A changed tree can change a tooltip's state only while the pointer is on some hit: on none, every tooltip
        // is already away, as the pointer leaving its last hit moved the hover and the look then put each away.
        let moved = self.hover == Hover::Moved;
        let changed = !same;
        let pointed = !self.reached.is_empty() || !self.unkept.hover_intent.reached_bridges_empty();
        let expired = self.unkept.hover_intent.has_expired(now);
        let looks = moved || expired || (changed && pointed);
        if looks {
            self.hover(&mut orders, now);
        }
        self.follow_drag();
        let stale = self.fresh == Fresh::Stale;
        let settled = animated && !self.has_active_animations();
        self.unkept.viewed = if looks || settled {
            Viewed::Stale
        } else {
            Viewed::Current
        };
        let unchanged = same && !stale && !animated;
        if unchanged {
            return Prepared { outcome: Outcome::Unchanged, orders };
        }
        let repainted = if same && !stale {
            targeted::try_repaint(self, &mut orders, now)
        } else {
            None
        };
        let outcome = repainted.unwrap_or_else(|| {
            // The view reads where the last layout put things, so a layout has it built again.
            self.unkept.viewed = Viewed::Stale;
            self.lay_out(&mut orders, hotkeys, (now, !same || stale))
        });
        let revealed = matches!(outcome, Outcome::Laid) && self.settle_reveals();
        let sections_stale = mem::take(&mut self.unkept.sections_stale);
        self.fresh = match outcome {
            Outcome::Laid if sections_stale || revealed => Fresh::Stale,
            Outcome::Laid | Outcome::Refused | Outcome::Unchanged => Fresh::Current,
            Outcome::Waiting => Fresh::Waiting,
        };
        self.redrag();

        Prepared { outcome, orders }
    }

    /// Lays out the last tree built, unless the program is still being made, and sends what changed of its draws,
    /// with a hit over each widget the pointer reaches and the keys it declares, `hotkeys` its own; the fonts it met and
    /// has not asked for are asked for, and a layout that met a font whose metrics have not come draws nothing. Focus
    /// on a widget that has gone, or is hidden in a shut popup, is cleared, and the window's input method stopped with
    /// it. Each scroll is settled where it stands among what it holds, what is within it slid there and cut to its
    /// content box; an item whose key a sibling before it has is left out, and logged. A popup whose anchor has gone
    /// shuts; the content of each open one is listed in its own layer over the rest, placed against the part of its
    /// anchor in view and cut by nothing around it, or hidden while the scrolls around it cut its anchor wholly out of
    /// view; and a popup's own draws and hit are listed over its anchor's. A child placed in a slot shown is called
    /// there, and told its size when it changed. The source of a drag under way lists its hit with the drag's cursor,
    /// and the target the drag is over draws lit.
    fn lay_out(&mut self, orders: &mut Orders, hotkeys: &[&'static str], (now, prune): (Time, bool)) -> Outcome {
        if self.program.made().is_none() {
            return Outcome::Waiting;
        }
        let (scale, lit, builds) = (self.scale(), self.lit(), (self.unkept.builds, self.unkept.relaid));
        let worked = &mut *self.unkept;
        let Last::Built(tree) = &worked.last else {
            return Outcome::Waiting;
        };
        let (shape, fonts, texts, layouts, listings) =
            (&mut worked.shape, &mut worked.fonts, &mut worked.texts, &mut worked.layouts, &mut worked.listings);
        let (pieces, placed, windows, sections, sections_stale) = (
            &mut worked.pieces,
            &mut worked.placed,
            &mut worked.windows,
            &mut worked.sections,
            &mut worked.sections_stale,
        );
        let (culls, hovered, animator, popup_exits, scratch) = (
            &mut worked.culls,
            &mut worked.hovered,
            &mut worked.animator,
            &mut worked.popup_exits,
            &mut worked.scratch,
        );
        let Ok(flattened) = flattened(tree, shape, orders) else {
            return Outcome::Refused;
        };
        let flat = flattened.nodes.as_slice();
        let mut surfaces = popups::stood(flat, &mut self.table);
        let shown = Shown::ask((&mut self.pictures, &mut self.marks), flat, &surfaces, &mut self.serial, orders);
        prune_reached(&mut self.reached, hovered, &mut self.hover, flat, &surfaces);
        let viewport = Viewport { scale, ..self.viewport };
        scratch.begin_pass(flat.len(), viewport.rect());

        let focus = self.table.focus().clone();
        selection::parts_into(flat, self.table.selection(), &mut scratch.selected);
        popups::tops_into(flat, &surfaces, &mut scratch.tops);
        texts.begin(viewport.scale);
        let mut measuring = fonts.measuring_with_marks(texts, &self.marks, viewport.scale);
        let laidout =
            layouts.lay_out(&flattened, &scratch.tops, &mut measuring, (viewport.size, viewport.scale), builds);
        settle_scrolls(
            &mut self.table,
            flat,
            laidout,
            (scratch, windows, sections),
            &mut measuring,
            viewport.scale,
            orders,
        );

        let mut kept = KeptLayers { layers: &self.layers, next: 0 };
        let screen_ctx = (&self.table, &focus, self.steering, lit.as_ref(), &self.grip, self.reached.as_slice());
        walk_and_list_nodes(
            (&flattened, &mut surfaces, culls, popup_exits),
            screen_ctx,
            (viewport, builds.0, now),
            (&mut measuring, pieces, listings, &mut kept, animator, placed, scratch),
        );

        let open = popups::open_keys(flat, &surfaces, &self.table, self.focus_trap.scope());
        let typing = keys::typing(flat, &focus);
        declare(&mut self.keys, &mut self.sent, keys::declared(flat, &focus, hotkeys, open, self.taking));

        let (waited, unmet, policy) = (measuring.waited() || shown.waits(), measuring.into_unmet(), animator.policy());
        let pass_ctx = (fonts, texts, listings, culls, &mut scratch.next_culls, sections_stale, sections, animator);
        finish_layout_pass(
            (waited, unmet, prune, flattened.generation),
            pass_ctx,
            (flat, &scratch.parents, &scratch.boxes, viewport.scale),
            orders,
        );
        collect_live_tops_into(scratch.out.layers.tops(), flat, &mut scratch.live_tops);
        for allow in self.typing(typing) {
            orders.allow_ime(allow);
        }
        if waited {
            return Outcome::Waiting;
        }
        let worked = &mut *self.unkept;
        worked.hover_intent.update_corridors(&worked.scratch.out.hover_corridors);
        shown.unshow(&mut self.pictures, &mut self.marks);
        self.commit_layout_draws(policy, now, orders);

        Outcome::Laid
    }

    /// Reconciles ephemeral popup exit fades, submits draw layers, captures live popup slot layouts, and tells children.
    fn commit_layout_draws(&mut self, policy: MotionPolicy, now: Time, orders: &mut Orders) {
        let mut scratch = mem::take(&mut self.unkept.scratch);
        scratch.open_paths.extend(scratch.live_tops.iter().map(|(path, _)| path.clone()));
        let exiting_slots = self.unkept.popup_exits.reconcile_and_emit(
            policy,
            now,
            &scratch.open_paths,
            &scratch.concealed_popups,
            &mut scratch.out.active_draws,
            &mut scratch.out.drawn,
            &self.layers,
            &self.marks,
            &self.pictures,
        );
        scratch.out.layers.write_order_with_exiting(exiting_slots, &mut scratch.order);
        self.draw(
            &mut scratch.out.drawn,
            &mut scratch.order,
            &mut scratch.out.active_draws,
            &mut scratch.out.dormant_paths,
            now,
            orders,
        );
        self.unkept.popup_exits.capture_open(policy, &scratch.live_tops);
        self.tell(&mut scratch.out.told, orders);
        self.unkept.scratch = scratch;
    }

    /// Keeps `face`'s metrics, its own and its fallbacks', as the renderer answered them: the next `Prepare` lays the
    /// screen out with them, though its tree is the same.
    pub(crate) fn metrics_read(&mut self, face: Face, own: Metrics, fallbacks: Vec<Metrics>) {
        self.unkept.fonts.read(face, own, fallbacks);
        self.fresh = Fresh::Stale;
    }

    /// Notes that `face`'s metrics will not come: text set in it measures nothing and draws nothing from the next
    /// `Prepare`.
    pub(crate) fn metrics_refused(&mut self, face: Face) {
        self.unkept.fonts.refused(face);
        self.fresh = Fresh::Stale;
    }

    /// The list the screen draws by, once nothing it draws is still being made: the keys it declares, then each draw
    /// the renderer made and each hit, in tree order, sent when it is not the list last sent; and then what was retired
    /// is released, as the list the renderer draws by no longer names it.
    fn settle(&mut self, orders: &mut Orders) {
        debug_assert_eq!(self.in_making, layers::in_making(&self.layers), "the count of layers in making drifted");
        if self.in_making > 0 {
            return;
        }
        let stale = self.sent == Sent::Stale;
        if stale {
            self.listed_now(orders);
            self.sent = Sent::Current;
        }
        for retired in self.retired.drain(..) {
            retired.release(orders);
        }
        self.pictures.release(orders);
        for texture in self.marks.drain_releasing() {
            orders.release(Release::Texture(texture));
        }
        self.shrink_oversized_buffers();
    }

    /// Reclaims peak-water-mark backing capacities after transient large-tree spikes settle down, using hysteresis so
    /// steady-state layouts never thrash.
    fn shrink_oversized_buffers(&mut self) {
        shrink_if_oversized(&mut self.layers);
        shrink_if_oversized(&mut self.retired);
        shrink_if_oversized(&mut self.order);
        shrink_if_oversized(&mut self.listed);
        shrink_if_oversized(&mut self.listing);
        shrink_if_oversized(&mut self.moved);
        shrink_if_oversized(&mut self.unkept.placed);
        shrink_if_oversized(&mut self.unkept.pieces);
        shrink_if_oversized(&mut self.unkept.hovered);
    }

    /// Sends the list the screen draws by when it is not the list last sent: the keys it declares, then each draw the
    /// renderer made and each hit, in tree order.
    fn listed_now(&mut self, orders: &mut Orders) {
        let Target { frame, pass } = self.target;
        let room = self.keys.len() + self.order.len();
        let (mut entries, mut listing) = (Vec::with_capacity(room), Vec::with_capacity(room));
        let mut kept = KeptLayers { layers: &self.layers, next: 0 };
        for declared in &self.keys {
            entries.push(Entry::Keys { frame, keys: declared.keys.clone(), blocks: declared.blocks });
            listing.push(Listed::Keys(declared.role));
        }
        let mut moved = vec![Vec2::ZERO; listing.len()];
        let mut shifted = Shifted { at: Vec2::ZERO, before: Vec::new() };
        for slot in &self.order {
            match slot {
                Slot::Draw(key) => {
                    if let Some(entry) = kept.find(key).and_then(Layer::entry) {
                        entries.push(entry);
                        listing.push(Listed::Draw(key.clone()));
                    }
                }
                Slot::Hit { path, rect, pointer } => {
                    entries.push(Entry::Hit { frame, pass, rect: *rect, pointer: pointer.clone() });
                    listing.push(Listed::Hit(path.clone()));
                }
                Slot::HoverBridge { path, rect } => {
                    entries.push(Entry::Hit { frame, pass, rect: *rect, pointer: Pointer::Passes(Cursor::Default) });
                    listing.push(Listed::HoverBridge(path.clone()));
                }
                Slot::Backdrop { path, rect } => {
                    entries.push(Entry::Hit { frame, pass, rect: *rect, pointer: Pointer::Blocks(Cursor::Default) });
                    listing.push(Listed::Backdrop(path.clone()));
                }
                Slot::Dismiss { rect } => {
                    entries.push(Entry::Hit { frame, pass, rect: *rect, pointer: Pointer::Presses });
                    listing.push(Listed::Dismiss);
                }
                Slot::Call { path, callee, area } => {
                    entries.push(Entry::Call { child: callee.clone(), area: *area });
                    listing.push(Listed::Call(path.clone()));
                }
                Slot::Child { path, rect } => {
                    entries.push(Entry::Hit { frame, pass, rect: *rect, pointer: Pointer::Presses });
                    listing.push(Listed::Child(path.clone()));
                }
                Slot::Shift { origin, clip } => {
                    entries.push(Entry::Shift { origin: *origin, clip: Clip::To(*clip) });
                    listing.push(Listed::Shift);
                }
                Slot::Unshift => {
                    entries.push(Entry::Unshift);
                    listing.push(Listed::Unshift);
                }
            }
            moved.resize(listing.len(), shifted.slot(slot));
        }
        if entries == self.listed {
            return;
        }
        orders.list(entries.clone());
        self.listed = entries;
        self.listing = listing;
        self.moved = moved;
        let reached = self.reached.len();
        self.reached.retain(|path| self.listing.contains(&Listed::Hit(path.clone())));
        let bridge_dropped =
            self.unkept.hover_intent.retain_bridges(|path| self.listing.contains(&Listed::HoverBridge(path.clone())));
        self.unkept.hovered.retain(|(_, listed, _)| match listed {
            Listed::Hit(path) => self.reached.contains(path),
            Listed::HoverBridge(path) => self.listing.contains(&Listed::HoverBridge(path.clone())),
            other => self.listing.contains(other),
        });
        // A hit gone from the list is one the pointer has left, as surely as if it had told the screen so: the next
        // `Prepare` looks at the tooltips, since a tree that changed no more no longer would.
        if self.reached.len() < reached || bridge_dropped {
            self.hover = Hover::Moved;
        }
    }
}

/// Pairs each open popup layer with its flattened widget [`KeyPath`] in `out`, reusing its allocation.
fn collect_live_tops_into(tops: &[(usize, Vec<Slot>)], flat: &[Flat<'_>], out: &mut Vec<(KeyPath, Vec<Slot>)>) {
    out.clear();
    out.extend(tops.iter().map(|(popup_at, slots)| (flat[*popup_at].path.clone(), slots.clone())));
}

/// Lifts `node`'s open popup layer if `node` is an open popup, returning whether it opened.
fn lift_if_open(
    (out, surfaces, around, animator, concealed): (
        &mut ListedOut,
        &mut [popups::Surface],
        &mut Around,
        &mut Animator,
        &mut Vec<KeyPath>,
    ),
    (table, flat, boxes, ends, popup_exits): (&Table, &[Flat<'_>], &[Boxed], &[usize], &PopupExits),
    (at, node, laid, screen, now): (usize, &Flat<'_>, &Laid, Rect2, Time),
) -> bool {
    let Some(popper) = popper(node.node.widget()) else {
        return false;
    };
    if !popper.open(table, node.path) {
        animator.clear_custom_slot(node.path, popups::SCRIM_OPACITY_SLOT);
        return false;
    }
    let anchor_at = popper.anchor_at(table, node.path);
    let already_open = popup_exits.was_open(node.path);
    let lifted = lift(
        (out, surfaces, around, animator),
        (table, flat, boxes, ends),
        (at, popper, laid, anchor_at, screen, already_open, now),
    );
    if !lifted {
        concealed.push(node.path.clone());
    }

    true
}

/// Emits a GPU `Slot::Shift` / `Slot::Unshift` pair when `translate_px` is non-zero, then lists `node`.
fn list_translated_node<'a>(
    (at, node, flattened, ends): (usize, &'a Flat<'a>, &Flattened<'_>, &[usize]),
    (reading, laid, viewport, build, stands, holding, translate_px, now): (
        Reading<'_>,
        &Laid,
        Viewport,
        u64,
        Stands,
        Holding,
        Vec2,
        Time,
    ),
    context: (&Around, &mut Measuring<'a>, &mut Vec<Piece>, &mut Listings, &mut KeptLayers<'_>, &mut Animator),
    out: &mut ListedOut,
) -> bool {
    let translates = translate_px.x.abs() > 1e-4 || translate_px.y.abs() > 1e-4;
    if translates {
        out.layers.list(stands, [Slot::Shift { origin: translate_px, clip: reading.visual.outer_clip }]);
        out.pending.push(Pending { until: ends[at], stands, slots: vec![Slot::Unshift] });
    }

    list_node((at, node, flattened, ends), (reading, laid, viewport, build, stands, holding, now), context, out)
}

/// Propagates pointer cover, interaction hover/press, and visual opacity/scale from `node` to its children.
fn propagate_node(
    around: &mut Around,
    (node, at): (&Flat<'_>, usize),
    flat: &[Flat<'_>],
    reading: Reading<'_>,
    blocks: bool,
    open: bool,
) {
    around.cover((node, at), flat, blocks, open);
    around.propagate_interaction((node, at), flat, reading.state, reading.standing, open);
    around.propagate_visual((node, at), flat, reading.visual.opacity, reading.visual.transform, open);
}

/// Finalizes font metrics, listing caches, scroll sections, and animator pruning after walking `flat`.
#[allow(clippy::type_complexity, reason = "grouped pass state tuple keeps lay_out readable")]
fn finish_layout_pass(
    (waited, unmet, prune_animator, shape_generation): (bool, Vec<Face>, bool, u64),
    (fonts, texts, listings, culls, next_culls, sections_stale, sections, animator): (
        &mut Fonts,
        &mut Texts,
        &mut Listings,
        &mut ByPath<Rect2>,
        &mut ByPath<Rect2>,
        &mut bool,
        &mut Sections,
        &mut Animator,
    ),
    (flat, parents, boxes, scale): (&[Flat<'_>], &[usize], &[Boxed], f32),
    orders: &mut Orders,
) {
    ask_unmet_metrics(unmet, fonts, orders);
    texts.sweep();
    listings.end(waited);
    if !waited {
        mem::swap(culls, next_culls);
        *sections_stale = scrolls::update_sections(flat, parents, boxes, culls, scale, sections);
        if prune_animator {
            animator.prune_unseen();
        }
        animator.sweep_cycles();
        animator.set_shape_generation(shape_generation);
        animator.finish_frame();
    }
}

/// The place in tree order of the parent of each of `flat`, the root its own.
fn parents(flat: &[Flat<'_>]) -> Vec<usize> {
    let mut out = Vec::with_capacity(flat.len());
    parents_into(flat, &mut out);

    out
}

/// Fills `parents` with the tree-order index of each node's parent in `flat` (the root its own), reusing its buffer.
fn parents_into(flat: &[Flat<'_>], parents: &mut Vec<usize>) {
    parents.clear();
    parents.resize(flat.len(), 0);
    for (at, node) in flat.iter().enumerate() {
        for child in node.children {
            parents[*child] = at;
        }
    }
}

/// Walks the flattened tree in order, lifting open popups, listing visible nodes into `scratch.out`, and populating
/// `placed`.
#[allow(clippy::type_complexity, reason = "grouped pass context tuples keep lay_out modular")]
fn walk_and_list_nodes<'flat>(
    (flattened, surfaces, culls, popup_exits): (
        &'flat Flattened<'flat>,
        &mut [popups::Surface],
        &ByPath<Rect2>,
        &PopupExits,
    ),
    (table, focus, steering, lit, grip, reached): (&Table, &Focus, Steering, Option<&KeyPath>, &Grip, &[KeyPath]),
    (viewport, build, now): (Viewport, u64, Time),
    (measuring, pieces, listings, kept, animator, placed, scratch): (
        &mut Measuring<'flat>,
        &mut Vec<Piece>,
        &mut Listings,
        &mut KeptLayers<'_>,
        &mut Animator,
        &mut Vec<(KeyPath, Laid)>,
        &mut LayoutScratch,
    ),
) {
    let flat = flattened.nodes.as_slice();
    placed.clear();
    placed.reserve(flat.len());
    listings.begin(flattened);
    animator.begin_layout_pass();
    for (at, (node, boxed)) in flat.iter().zip(&scratch.boxes).enumerate() {
        scratch.out.layers.settle(&mut scratch.out.pending, at);
        let surface = surfaces[at];
        let Stood { laid, drawing, holding } = scratch.around.stand(
            node,
            at,
            boxed,
            (scratch.slids[at], viewport.scale),
            (culls, &mut scratch.next_culls),
        );
        if surface.stands == Stands::Hidden {
            continue;
        }
        let open = lift_if_open(
            (&mut scratch.out, surfaces, &mut scratch.around, animator, &mut scratch.concealed_popups),
            (table, flat, &scratch.boxes, &scratch.ends, popup_exits),
            (at, node, &laid, viewport.rect(), now),
        );
        let state_ctx = (table, focus, steering, scratch.selected[at], lit, grip, reached);
        let (reading, translate_px) = reading_of(
            (at, node, surface, drawing, &scratch.around, elevated_of(surface, at, &scratch.parents)),
            state_ctx,
            animator,
            now,
        );
        let list_ctx = (&scratch.around, &mut *measuring, &mut *pieces, &mut *listings, &mut *kept, &mut *animator);
        let blocks = list_translated_node(
            (at, node, flattened, &scratch.ends),
            (reading, &laid, viewport, build, surface.stands, holding, translate_px, now),
            list_ctx,
            &mut scratch.out,
        );
        propagate_node(&mut scratch.around, (node, at), flat, reading, blocks, open);
        placed.push((node.path.clone(), laid));
    }
    scratch.out.layers.settle(&mut scratch.out.pending, usize::MAX);
}

/// Computes node spans, parent indices, scroll windows, section anchor compensation, and settled scroll boxes in place.
#[allow(clippy::too_many_arguments, reason = "grouped pass state keeps lay_out readable and concise")]
fn settle_scrolls<'flat>(
    table: &mut Table,
    flat: &'flat [Flat<'flat>],
    laidout: &Laidout,
    (scratch, windows, sections): (&mut LayoutScratch, &mut Vec<Window>, &mut Sections),
    measuring: &mut Measuring<'flat>,
    scale: f32,
    orders: &mut Orders,
) {
    spans_into(flat, &mut scratch.ends);
    parents_into(flat, &mut scratch.parents);
    let found = scrolls::windows(flat, &laidout.boxes, (&scratch.ends, &scratch.parents), measuring, scale);
    scrolls::compensate_anchors(table, flat, &scratch.parents, &laidout.boxes, sections);
    scratch.boxes.extend_from_slice(&laidout.boxes);
    scrolled(
        table,
        (flat, &laidout.placements),
        found,
        (&mut scratch.boxes, &mut scratch.slids, &mut scratch.scroll_stack, windows),
        orders,
    );
}

/// Settles each scroll of `flat`, placed in their parents as `placements` says, in `table` as `found`, what the layout
/// found of each by its place, says, `windows` what the layout before found, which `found` then takes the place of;
/// logging into `orders` each that starts to build every item, updating `boxes` and `slids` in place.
#[allow(clippy::type_complexity, reason = "grouped scratch tuple keeps scrolled call sites readable")]
fn scrolled(
    table: &mut Table,
    (flat, placements): (&[Flat<'_>], &[Placement]),
    mut found: Vec<(usize, Window)>,
    (boxes, slids, stack, windows): (
        &mut [Boxed],
        &mut Vec<Slid>,
        &mut Vec<(usize, Placement, Vec2)>,
        &mut Vec<Window>,
    ),
    orders: &mut Orders,
) {
    slids.clear();
    slids.resize(flat.len(), Slid::NONE);
    for (at, window) in &mut found {
        let mut was = windows.iter_mut().find(|kept| kept.path() == window.path());
        window.measure(was.as_deref_mut());
        slids[*at] = settle(table, &flat[*at], window, was.as_deref());
        warn(window, was.as_deref().map(Window::windowing), orders);
        placed(flat, *at, window, placements, boxes, stack);
    }
    windows.clear();
    windows.extend(found.into_iter().map(|(_, window)| window));
}

/// Settles the scroll of `node` in `table` as `window`, what its layout found of it, says, `was` what the layout
/// before found: where its first child built stands in its content, kept in `window`; where it stands, kept by its
/// key; and how far it slides what it holds and where its bar shows its view.
fn settle(table: &mut Table, node: &Flat<'_>, window: &mut Window, was: Option<&Window>) -> Slid {
    let widget = node.node.widget();
    let existing = table.bytes(node.path);
    let stood = existing.map_or_else(|| widget.stand(&widget.first_state()), |bytes| widget.stand(bytes));
    window.rebase(was, stood);
    let (stand, offset) = window.settle(stood, widget.keeps());
    if stand != stood {
        let mut state = existing.map_or_else(|| widget.first_state(), <[u8]>::to_vec);
        widget.stand_at(&mut state, stand);
        let changed = existing.map_or_else(|| state != widget.first_state(), |kept| state.as_slice() != kept);
        if changed {
            table.write(node.path, widget.state_kind(), state);
        }
    }

    Slid { offset: window.slid(offset), bar: window.bar(offset) }
}

/// Places in `boxes` what the scroll at `at` among `flat` holds in its flow where `window` keeps each child it built in
/// what it holds, each node placed in its parent as `placements` says, worked out as the layout works a box out, so a
/// child that stands where it stood has the boxes it had to the bit: a popup's content, laid out on its own, is left
/// where it is.
fn placed(
    flat: &[Flat<'_>],
    at: usize,
    window: &Window,
    placements: &[Placement],
    boxes: &mut [Boxed],
    stack: &mut Vec<(usize, Placement, Vec2)>,
) {
    let origin = boxes[at].rect.min;
    stack.clear();
    for (child, place) in flat[at].children.iter().zip(window.placed()) {
        stack.push((*child, placements[*child].along(window.axis(), place, &placements[at]), origin));
    }
    while let Some((node, placement, parent)) = stack.pop() {
        let (rect, content) = placement.boxes(parent);
        boxes[node].rect = rect;
        boxes[node].content = content;
        let children = flat[node].children;
        let flowing = match flat[node].node.widget().arrange() {
            Arrange::Popup(_) => {
                if flat[node].node.widget().anchored() {
                    let anchor = anchor(flat[node].path);
                    children
                        .iter()
                        .position(|child| *flat[*child].path == anchor)
                        .map_or(&[][..], |at| &children[at..=at])
                } else {
                    &[][..]
                }
            }
            Arrange::Flex(_) | Arrange::Grid | Arrange::Stack | Arrange::Scroll(_) | Arrange::Leaf => children,
        };
        stack.extend(flowing.iter().map(|child| (*child, placements[*child], rect.min)));
    }
}

/// Logs into `orders`, as it starts to, a scroll that builds every item of a list it holds, as `window` says, where
/// `was` is how the layout before found it: one whose list fails a condition of windowing, and one whose list is held
/// by a plain child, which only the scroll's own `items` window.
fn warn(window: &Window, was: Option<Windowing>, orders: &mut Orders) {
    let same = was.is_some_and(|was| discriminant(&was) == discriminant(&window.windowing()));
    if same {
        return;
    }
    let path = window.path();
    let why = match window.windowing() {
        Windowing::Wraps => format!(
            "the scroll at {path:?} holds a list within a plain child, so it builds every item: give the scroll the \
             list's `items` to build only those that can show"
        ),
        Windowing::Every(failed) => {
            format!(
                "the scroll at {path:?} builds every item of its list, as it fails a condition of windowing: {failed:?}"
            )
        }
        Windowing::Whole | Windowing::Unmeasured | Windowing::Bounded { .. } => return,
    };
    orders.log(Level::Warn, why);
}

/// Records and asks the renderer for any font faces whose metrics were missing during layout.
fn ask_unmet_metrics(unmet: Vec<Face>, fonts: &mut Fonts, orders: &mut Orders) {
    for face in unmet {
        fonts.asked(face);
        orders.ask_metrics(face);
    }
}

/// Keeps `keys` as the keys a screen declares, in place of `kept`: its list is made again, as `sent` says, when they
/// changed.
fn declare(kept: &mut Vec<Declared>, sent: &mut Sent, keys: Vec<Declared>) {
    let rekeyed = keys != *kept;
    if rekeyed {
        *kept = keys;
        *sent = Sent::Stale;
    }
}

/// `tree`'s nodes in tree order, for input to look through between layouts: read beside `kept`, the screen's last
/// flattening, while the tree stands as it did, as it does from one layout to the next; or else flattened afresh into
/// `fresh`, so `kept`, and its number, stand for the next layout. Nothing for a tree refused.
fn flat_of<'tree>(tree: &'tree Tree, kept: &'tree Shape, fresh: &'tree mut Shape) -> Option<Vec<Flat<'tree>>> {
    tree.flat_kept(kept).or_else(|| tree.flat(fresh).ok().map(|flattened| flattened.nodes))
}

/// `tree`'s nodes in tree order, flattened from `shape`, which keeps this flattening for the next; each item left out
/// as a sibling before it has its key is logged into `orders`, and a tree refused is logged there and answered.
fn flattened<'tree>(
    tree: &'tree Tree,
    shape: &'tree mut Shape,
    orders: &mut Orders,
) -> Result<Flattened<'tree>, TreeRefused> {
    let flattened = tree.flat(shape).inspect_err(|refused| {
        orders.log(Level::Error, format!("the screen's tree was refused: {refused:?}"));
    })?;
    for twice in &flattened.twice {
        orders.log(Level::Error, format!("an item's key is another's before it, so it is left out: {twice:?}"));
    }

    Ok(flattened)
}

/// Where the entries of a list being made are drawn from the screen's own coordinates, as the shifts open before each
/// move them, and where they were before each shift still open, the last opened on top.
#[derive(Debug)]
struct Shifted {
    at: Vec2,
    before: Vec<Vec2>,
}

impl Shifted {
    /// How far the entries `slot` lists are drawn from the screen's own coordinates, taking in the shift it opens or
    /// closes: a shift and its unshift stand where the list around them does.
    fn slot(&mut self, slot: &Slot) -> Vec2 {
        let here = self.at;
        match slot {
            Slot::Shift { origin, .. } => {
                self.before.push(here);
                self.at = here + *origin;
            }
            Slot::Unshift => {
                self.at = self.before.pop().unwrap_or(Vec2::ZERO);
                return self.at;
            }
            Slot::Draw(_)
            | Slot::Hit { .. }
            | Slot::HoverBridge { .. }
            | Slot::Backdrop { .. }
            | Slot::Dismiss { .. }
            | Slot::Call { .. }
            | Slot::Child { .. } => {}
        }

        here
    }
}

/// How a widget being listed stands with its screen's input: whether it has focus; what part of its text its screen's
/// selection holds; whether a drag of the screen's that it takes is over it; whether it is the source of the drag under
/// way; whether the pointer is over it or any descendant; and whether a widget it is within blocks the pointer.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Standing {
    focused: Focused,
    selected: Selected,
    lit: Lit,
    dragged: Dragged,
    hovered: Hovered,
    pressed: bool,
    covered: bool,
    backdrop: Colour,
    elevated: Elevated,
}

/// Whether a widget is the root floating surface of an open popup or tooltip layer, which receives an automatic
/// elevation drop shadow unless its style explicitly specifies `shadow`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Elevated {
    None,
    Popup,
    Tooltip,
}

impl Standing {
    /// How the widget of `node` stands, its screen's focus `focus`, steered to as `steering` says, and the part of its
    /// text its selection holds `selected`, the target a drag of its own is over `lit`, where it stands with a drag
    /// `grip`, the currently reached hit paths `reached`, within a widget that blocks the pointer or not, `covered`,
    /// and its popup elevation surface kind `elevated`.
    fn of(
        node: &Flat<'_>,
        state: &[u8],
        (focus, steering, selected): (&Focus, Steering, Selected),
        lit: Option<&KeyPath>,
        (grip, reached): (&Grip, &[KeyPath]),
        (covered, backdrop, (parent_hovered, parent_pressed)): (bool, Colour, (bool, bool)),
        elevated: Elevated,
    ) -> Self {
        let focused = match (focus, steering) {
            (Focus::On(path), Steering::Keys) if path == node.path => Focused::Visible,
            (Focus::On(path), Steering::Pointer) if path == node.path => Focused::Quiet,
            (Focus::On(_) | Focus::Nowhere, _) => Focused::No,
        };
        let lit = match lit {
            Some(path) if path == node.path => Lit::Yes,
            Some(_) | None => Lit::No,
        };
        let dragged = match grip {
            Grip::Dragging { path, .. } if path == node.path => {
                node.node.drag().map_or(Dragged::Not, |_| Dragged::Source)
            }
            Grip::Dragging { .. } | Grip::Pressed { .. } | Grip::Loose => Dragged::Not,
        };
        let widget = node.node.widget();
        let popped = popper(widget);
        let passive = widget.pointer(state) == Pointer::Ignores;
        let on_self = reached.iter().any(|hit| {
            *hit == *node.path || popped.map_or_else(|| node.path.holds(hit), |popper| popper.anchors(node.path, hit))
        });
        let on = on_self || (passive && parent_hovered);
        let hovered = if on {
            Hovered::Yes
        } else {
            Hovered::No
        };
        let pressed = !widget.disabled() && (widget.pressed(state) || (passive && parent_pressed));

        Self { focused, selected, lit, dragged, hovered, pressed, covered, backdrop, elevated }
    }
}

/// Whether a widget being listed is the source of a drag under way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dragged {
    Not,
    /// It is, and drags as its markup's `drag` says: its hit declares the drag's cursor.
    Source,
}

/// What the widget of `node` lists, laid, stated, and standing as `reading` finds it, laid at `placed` in the screen's
/// own coordinates, its draws gathered in `pieces`, empty, and written by key into `drawn`: the background and border its style fills beneath it, then its own drawing, measured with `measuring`; and
/// a hit over its box when the pointer reaches it there and its surface is live, then the call of the child it places,
/// when it is a child's slot, so the child draws over the slot's background and is reached before it, and over the
/// call, where the child shows, a hit that hears presses alone. A popup's own drawing and hit are listed over its
/// anchor, as it is the anchor's button.
fn listed<'flat>(
    at: usize,
    node: &'flat Flat<'flat>,
    reading: Reading<'_>,
    placed: &Laid,
    (measuring, pieces, animator, now): (&mut Measuring<'flat>, &mut Vec<Piece>, &mut Animator, Time),
    drawn: &mut Vec<(DrawKey, Content)>,
) -> Listing {
    let Reading { laid, state, standing, live, visual, .. } = reading;
    let Standing { focused, selected, lit, hovered, backdrop, .. } = standing;
    measuring.at(node.path, Asker::Drawing);
    let widget = node.node.widget();
    let style = node.node.style();
    let over = popper(widget).is_some_and(Popper::over);
    let disabled = widget.disabled();
    let active_press = !disabled && standing.pressed;
    let active_hover = !disabled && hovered == Hovered::Yes;
    let mut surface_draws = Draws::new(pieces, measuring, focused, lit)
        .with_opacity(visual.opacity)
        .with_visual_transform(visual.transform.scale, visual.transform.offset, visual.outer_clip);
    draw_box_surface(style, &laid, (active_hover, active_press, standing.elevated), &visual, &mut surface_draws);
    let colour = visual.foreground;
    let tinted = (colour != style.colour).then(|| Style { colour, ..style.clone() });
    let drawn_style = tinted.as_ref().unwrap_or(style);
    let beneath = pieces.len();
    let mut widget_draws = Draws::new(pieces, measuring, focused, lit)
        .selecting(selected)
        .hovering(hovered)
        .with_backdrop(backdrop)
        .with_opacity(visual.opacity)
        .with_visual_transform(visual.transform.scale, visual.transform.offset, visual.outer_clip)
        .with_animator(animator, node.path, at, now);
    widget.draw(state, drawn_style, &laid, &mut widget_draws);
    animator.sweep_untouched_custom(node.path);
    let mut above = if over {
        pieces.split_off(beneath)
    } else {
        Vec::new()
    };

    let mut now = Vec::new();
    let mut later = Vec::new();
    let mut number = 0;
    for (pieces, into) in [(pieces, &mut now), (&mut above, &mut later)] {
        for content in layered_with_opacity(pieces, visual.opacity) {
            let key = DrawKey { path: node.path.clone(), layer: number };
            number += 1;
            drawn.push((key.clone(), content));
            into.push(Slot::Draw(key));
        }
    }
    let pointer = reach(node.node, state, standing);
    let blocks = matches!(pointer, Pointer::Blocks(_));
    let reached = pointer != Pointer::Ignores;
    let rect = laid.rect.intersection(laid.clip);
    let shown = !rect.is_empty();
    let hits = reached && shown && live;
    if hits {
        let into = if over {
            &mut later
        } else {
            &mut now
        };
        into.push(Slot::Hit { path: node.path.clone(), rect, pointer });
    }
    if let Some(slot) = calling(widget) {
        let area = slot.area(&laid, placed);
        now.push(Slot::Call { path: node.path.clone(), callee: slot.callee().clone(), area });
        let cut = child::cut(&laid);
        let visible = !cut.is_empty();
        if visible {
            now.push(Slot::Child { path: node.path.clone(), rect: cut });
        }
    }

    Listing { now, later, blocks }
}

/// Resolves the effective declarative motion curve for a node, applying `POPUP_ENTER_MOTION` to elevated popup and
/// tooltip root surfaces when the caller did not specify an explicit `style.transition`.
#[must_use]
pub const fn effective_transition(style: &Style, elevated: Elevated) -> Motion {
    if !style.transition.is_instant() {
        style.transition
    } else if !matches!(elevated, Elevated::None) {
        POPUP_ENTER_MOTION
    } else {
        Motion::Instant
    }
}

/// Resolves the settled animation targets for a node from its `style`, `standing`, and `disabled` flag.
fn resolve_node_targets(style: &Style, standing: Standing, disabled: bool) -> NodeTargets {
    let active_press = !disabled && standing.pressed;
    let active_hover = !disabled && standing.hovered == Hovered::Yes;

    let background = if active_press {
        style.press_background.or(style.hover_background).unwrap_or(style.background)
    } else if active_hover {
        style.hover_background.unwrap_or(style.background)
    } else {
        style.background
    };
    let border_override = if active_press {
        style.press_border.or(style.hover_border)
    } else if active_hover {
        style.hover_border
    } else {
        None
    };
    let borders = border_override.map_or_else(|| style.border_edges(), Edges::all);
    let uniform_border = borders.left == borders.right && borders.left == borders.top && borders.left == borders.bottom;
    let border_colour = (uniform_border && borders.left.width > 0.0).then_some(borders.left.colour);
    let foreground = if active_press {
        style.press_colour.or(style.hover_colour).unwrap_or(style.colour)
    } else if active_hover {
        style.hover_colour.unwrap_or(style.colour)
    } else {
        style.colour
    };
    let opacity = if style.opacity.is_finite() {
        style.opacity.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let base_scale = if style.scale.is_finite() {
        style.scale.max(0.0)
    } else {
        1.0
    };
    let scale = if active_press {
        match style.press_scale {
            Some(press) if press.is_finite() => base_scale * press.max(0.0),
            _ => base_scale,
        }
    } else {
        base_scale
    };

    NodeTargets {
        background,
        border_colour,
        foreground,
        opacity,
        translate_x: style.translate.x,
        translate_y: style.translate.y,
        scale,
    }
}

/// Builds the listing [`Reading`] and physical pixel translation for `node` at `at` on `surface`.
fn reading_of<'state>(
    (at, node, surface, laid, around, elevated): (usize, &Flat<'_>, popups::Surface, Laid, &Around, Elevated),
    (table, focus, steering, selected, lit, grip, reached): (
        &'state Table,
        &Focus,
        Steering,
        Selected,
        Option<&KeyPath>,
        &Grip,
        &[KeyPath],
    ),
    animator: &mut Animator,
    now: Time,
) -> (Reading<'state>, Vec2) {
    let state = table.bytes_at(at, node.path).unwrap_or_default();
    let context = (around.covered(at), around.backdrop(at), around.parent_interaction(at));
    let standing = Standing::of(node, state, (focus, steering, selected), lit, (grip, reached), context, elevated);
    let style = node.node.style();
    let disabled = node.node.widget().disabled();
    let targets = resolve_node_targets(style, standing, disabled);
    let motion = effective_transition(style, standing.elevated);
    let sampled = animator.sample_node(node.path, at, targets, motion, now);
    let local_opacity = sampled.opacity.clamp(0.0, 1.0);
    let local_scale = sampled.scale.max(0.0);

    let parent_opacity = around.opacity(at);
    let parent_transform = around.transform(at);
    let opacity = (parent_opacity * local_opacity).clamp(0.0, 1.0);
    let local_transform = if (local_scale - 1.0).abs() > 1e-5 {
        let size = laid.rect.size();
        let origin = laid.rect.min + Vec2::new(size.x * style.transform_origin.x, size.y * style.transform_origin.y);
        VisualTransform::around(local_scale, origin)
    } else {
        VisualTransform::IDENTITY
    };
    let transform = parent_transform.compose(local_transform);
    let outer_clip = around.cut(at);
    let translate_px = Vec2::new(sampled.translate_x, sampled.translate_y) * laid.scale;
    let has_translate_shift = translate_px.x.abs() > 1e-4 || translate_px.y.abs() > 1e-4;

    let visual = Visual {
        background: sampled.background,
        border_colour: sampled.border_colour,
        foreground: sampled.foreground,
        opacity,
        transform,
        outer_clip,
        custom_animating: sampled.custom_animating,
    };
    let reading = Reading {
        laid,
        state,
        standing,
        live: surface.touch == Touch::Live,
        visual,
        parent_opacity,
        parent_transform,
        has_translate_shift,
    };

    (reading, translate_px)
}

/// Minimum vector capacity above which post-spike hysteresis shrinking engages.
const SHRINK_MIN_CAPACITY: usize = 256;

/// Shrinks `vec` to `max(len * 2, SHRINK_MIN_CAPACITY / 2)` when its capacity exceeds both `SHRINK_MIN_CAPACITY`
/// and `4 * len`, reclaiming transient peak allocations without thrashing in steady state.
fn shrink_if_oversized<T>(vec: &mut Vec<T>) {
    let cap = vec.capacity();
    if cap > SHRINK_MIN_CAPACITY && cap > vec.len().saturating_mul(4) {
        vec.shrink_to(vec.len().saturating_mul(2).max(SHRINK_MIN_CAPACITY / 2));
    }
}

/// Drops any previously reached hit paths and stale hovered-entry bindings whose widget is no longer in a live
/// surface of `flat`, marking `hover` moved whenever a hit leaves so the next `Prepare` settles any waiting tooltip or
/// hover submenu.
fn prune_reached(
    reached: &mut Vec<KeyPath>,
    hovered: &mut Vec<(u32, Listed, Vec2)>,
    hover: &mut Hover,
    flat: &[Flat<'_>],
    surfaces: &[popups::Surface],
) {
    if !reached.is_empty() {
        let before = reached.len();
        reached.retain(|hit| flat.iter().enumerate().any(|(at, node)| *node.path == *hit && surfaces[at].reaches()));
        if reached.len() < before {
            *hover = Hover::Moved;
        }
    }
    if !hovered.is_empty() {
        hovered.retain(|(_, listed, _)| match listed {
            Listed::Hit(path) => reached.contains(path),
            _ => true,
        });
    }
}

/// Draws a widget's resolved shadow, background fill, and uniform or per-side borders beneath its own content.
fn draw_box_surface(
    style: &Style,
    laid: &Laid,
    (active_hover, active_press, elevated): (bool, bool, Elevated),
    visual: &Visual,
    draws: &mut Draws<'_, '_>,
) {
    let background = visual.background;
    let border_override = if active_press {
        style.press_border.or(style.hover_border)
    } else if active_hover {
        style.hover_border
    } else {
        None
    };
    let borders = border_override.map_or_else(|| style.border_edges(), Edges::all);
    let any_border =
        borders.left.width > 0.0 || borders.right.width > 0.0 || borders.top.width > 0.0 || borders.bottom.width > 0.0;
    let has_box = background.alpha > 0.0 || any_border;
    if let Some(draw) = shadow_draw_of(style, laid, elevated, has_box) {
        draws.shadow(draw);
    }
    if !has_box {
        return;
    }
    let uniform = borders.left == borders.right && borders.left == borders.top && borders.left == borders.bottom;
    if uniform {
        let border_colour = visual.border_colour.unwrap_or(borders.left.colour);
        draws.quad(Quad {
            rect: laid.rect,
            clip: laid.clip,
            colour: background,
            border_width: borders.left.width * laid.scale,
            border_colour,
            radius: style.radius * laid.scale,
            sample: Sample::Solid,
        });
    } else {
        if background.alpha > 0.0 {
            draws.quad(Quad {
                rect: laid.rect,
                clip: laid.clip,
                colour: background,
                border_width: 0.0,
                border_colour: Colour::CLEAR,
                radius: style.radius * laid.scale,
                sample: Sample::Solid,
            });
        }
        draw_border_edges(draws, laid.rect, laid.clip, borders, laid.scale);
    }
}

/// Draws non-uniform per-side border strips inside `rect`, avoiding corner double-blending between horizontal and
/// vertical edges.
fn draw_border_edges(draws: &mut Draws<'_, '_>, rect: Rect2, clip: Rect2, borders: Edges<Border>, scale: f32) {
    let top_width = (borders.top.width * scale).max(0.0);
    let bottom_width = (borders.bottom.width * scale).max(0.0);
    let left_width = (borders.left.width * scale).max(0.0);
    let right_width = (borders.right.width * scale).max(0.0);
    let mut strip = |area: Rect2, colour: Colour| {
        if area.is_empty() || colour.alpha <= 0.0 {
            return;
        }
        draws.quad(Quad {
            rect: area,
            clip,
            colour,
            border_width: 0.0,
            border_colour: colour,
            radius: 0.0,
            sample: Sample::Solid,
        });
    };
    if top_width > 0.0 {
        let max_y = (rect.min.y + top_width).min(rect.max.y);
        strip(Rect2 { min: rect.min, max: Vec2::new(rect.max.x, max_y) }, borders.top.colour);
    }
    if bottom_width > 0.0 {
        let min_y = (rect.max.y - bottom_width).max(rect.min.y);
        strip(Rect2 { min: Vec2::new(rect.min.x, min_y), max: rect.max }, borders.bottom.colour);
    }
    let inner_top = (rect.min.y + top_width).min(rect.max.y);
    let inner_bottom = (rect.max.y - bottom_width).max(inner_top);
    if left_width > 0.0 {
        let max_x = (rect.min.x + left_width).min(rect.max.x);
        let area = Rect2 { min: Vec2::new(rect.min.x, inner_top), max: Vec2::new(max_x, inner_bottom) };
        strip(area, borders.left.colour);
    }
    if right_width > 0.0 {
        let min_x = (rect.max.x - right_width).max(rect.min.x);
        let area = Rect2 { min: Vec2::new(min_x, inner_top), max: Vec2::new(rect.max.x, inner_bottom) };
        strip(area, borders.right.colour);
    }
}

/// Whether `style` fills its box: a background or a border, drawn beneath its widget.
fn fills(style: &Style) -> bool {
    style.background.alpha > 0.0 || style.has_border()
}

/// How the pointer reaches the widget of `node`, its state `state`, standing as `standing` says: as it says; or, when it
/// says nothing, blocked with the open hand when it drags, so a press reaches it, blocked with the default cursor where
/// its style fills its box, so a panel is solid to what is beneath it, unless a widget it is within blocks the pointer
/// already, as a button's label is part of the button, and passed on with the default cursor when it takes drops, so a
/// release is over it. The source of a drag under way declares the drag's cursor in place of its own.
fn reach(node: &Node, state: &[u8], standing: Standing) -> Pointer {
    let pointer = node.widget().pointer(state);
    let drags = node.drag().is_some();
    let solid = (fills(node.style()) || node.style().has_hover_style()) && !standing.covered;
    let takes = node.drop_target().is_some();
    let reached = match pointer {
        Pointer::Ignores if drags => Pointer::Blocks(Cursor::Grab),
        Pointer::Ignores if solid => Pointer::Blocks(Cursor::Default),
        Pointer::Ignores if takes => Pointer::Passes(Cursor::Default),
        pointer => pointer,
    };
    let (Dragged::Source, Some(source)) = (standing.dragged, node.drag()) else {
        return reached;
    };
    match reached {
        Pointer::Blocks(_) => Pointer::Blocks(source.cursor().clone()),
        Pointer::Passes(_) => Pointer::Passes(source.cursor().clone()),
        Pointer::Presses | Pointer::Ignores => reached,
    }
}

/// Outputs accumulated while walking the flattened tree to list widgets for a frame.
#[derive(Debug, Default)]
struct ListedOut {
    drawn: Vec<(DrawKey, Content)>,
    active_draws: Vec<DrawKey>,
    dormant_paths: Vec<KeyPath>,
    layers: Layers,
    pending: Vec<Pending>,
    told: Vec<Told>,
    hover_corridors: Vec<(KeyPath, PopupCorridorGeometry)>,
}

impl ListedOut {
    /// Clears all per-frame output lists while retaining their heap capacities.
    fn clear(&mut self) {
        self.drawn.clear();
        self.active_draws.clear();
        self.dormant_paths.clear();
        self.layers.clear();
        self.pending.clear();
        self.told.clear();
        self.hover_corridors.clear();
    }

    /// Shrinks retained output buffers toward `min_capacity`.
    fn shrink_to(&mut self, min_capacity: usize) {
        self.drawn.clear();
        self.drawn.shrink_to(min_capacity);
        self.active_draws.clear();
        self.active_draws.shrink_to(min_capacity);
        self.dormant_paths.clear();
        self.dormant_paths.shrink_to(min_capacity);
        self.layers.shrink_to(min_capacity);
        self.pending.clear();
        self.pending.shrink_to(16);
        self.told.clear();
        self.told.shrink_to(16);
        self.hover_corridors.clear();
        self.hover_corridors.shrink_to(8);
    }
}

/// The screen's layers, kept sorted by [`DrawKey`], as one walk over the tree or its list asks after them: the walk
/// asks in tree order, which is key order for markup places and ascending item keys, so the layer after the last one
/// found is tried first, and its neighbour, before a search of them all.
struct KeptLayers<'a> {
    layers: &'a [Layer],
    next: usize,
}

impl<'a> KeptLayers<'a> {
    /// Whether a layer is kept under `key`.
    fn holds(&mut self, key: &DrawKey) -> bool {
        self.find(key).is_some()
    }

    /// The layer kept under `key`, if any.
    fn find(&mut self, key: &DrawKey) -> Option<&'a Layer> {
        let ahead = self.layers.get(self.next..).unwrap_or_default();
        let near = ahead.iter().take(2).position(|layer| layer.key() == key);
        let found = match near {
            Some(step) => Ok(self.next + step),
            None => self.layers.binary_search_by(|layer| layer.key().cmp(key)),
        };
        let at = found.ok()?;
        self.next = at + 1;

        Some(&self.layers[at])
    }
}

/// Lists one node inside its culling margin, or skips drawing and GPU resource creation for off-screen nodes while
/// recording their paths in `out.dormant_paths` (so already-allocated layers transition to dormant rather than being
/// immediately freed, and never-seen off-screen nodes stay unallocated). Always keeps child actor `Slot::Call` and
/// scroll `Shift`/`Unshift` intact, and returns whether the node blocks pointer reach beneath it.
fn list_node<'a>(
    (at, node, flattened, ends): (usize, &'a Flat<'a>, &Flattened<'_>, &[usize]),
    (reading, laid, viewport, build, stands, holding, now): (Reading<'_>, &Laid, Viewport, u64, Stands, Holding, Time),
    (around, measuring, pieces, listings, kept, animator): (
        &Around,
        &mut Measuring<'a>,
        &mut Vec<Piece>,
        &mut Listings,
        &mut KeptLayers<'_>,
        &mut Animator,
    ),
    out: &mut ListedOut,
) -> bool {
    let in_margin = around.lists_in(at, reading.laid.rect);
    let blocks = if let Some(slot) = calling(node.node.widget()) {
        out.told.push(Told::of(slot, laid, viewport));
        if in_margin {
            let called =
                listed(at, node, reading, laid, (&mut *measuring, &mut *pieces, animator, now), &mut out.drawn);
            let listing = called.listing();
            out.active_draws.extend(listing.now.iter().filter_map(Slot::draws).cloned());
            out.active_draws.extend(listing.later.iter().filter_map(Slot::draws).cloned());
            out.layers.list(stands, listing.now.iter().cloned());
            if !listing.later.is_empty() {
                let until = past_anchor(node, flattened.nodes.as_slice(), ends, at);
                out.pending.push(Pending { until, stands, slots: listing.later.to_vec() });
            }
            listing.blocks
        } else {
            let area = slot.area(&reading.laid, laid);
            out.layers.list(stands, [Slot::Call { path: node.path.clone(), callee: slot.callee().clone(), area }]);
            out.dormant_paths.push(node.path.clone());
            matches!(reach(node.node, reading.state, reading.standing), Pointer::Blocks(_))
        }
    } else if in_margin {
        let anew = || listed(at, node, reading, laid, (&mut *measuring, &mut *pieces, animator, now), &mut out.drawn);
        let has_layers = |listing: listings::Listing<'_>| {
            listing.now.iter().chain(listing.later).filter_map(Slot::draws).all(|key| kept.holds(key))
        };
        let listing = listings.list((at, flattened.was[at], node.node.stamps()), reading, build, has_layers, anew);
        out.active_draws.extend(listing.now.iter().filter_map(Slot::draws).cloned());
        out.active_draws.extend(listing.later.iter().filter_map(Slot::draws).cloned());
        out.layers.list(stands, listing.now.iter().cloned());
        if !listing.later.is_empty() {
            let until = past_anchor(node, flattened.nodes.as_slice(), ends, at);
            out.pending.push(Pending { until, stands, slots: listing.later.to_vec() });
        }
        listing.blocks
    } else {
        listings.carry(at, flattened.was[at]);
        out.dormant_paths.push(node.path.clone());
        matches!(reach(node.node, reading.state, reading.standing), Pointer::Blocks(_))
    };

    if let Holding::Slides { slide, cut } = holding {
        out.layers.list(stands, [around.shift(at, slide, cut)]);
        out.pending.push(Pending { until: ends[at], stands, slots: vec![Slot::Unshift] });
    }

    blocks
}

/// Aggregates readable text from `node`'s descendants up to `max_chars` Unicode scalar values into a [`Str`].
fn collect_descendant_text(node: &Node, max_chars: usize) -> Str {
    let mut out = String::new();
    let mut count = 0_usize;
    let mut truncated = false;
    let mut stack: Vec<&Node> = node.children().iter().rev().collect();
    while let Some(cur) = stack.pop() {
        let piece = cur.widget().read();
        let trimmed = piece.trim();
        if !trimmed.is_empty() {
            if !out.is_empty() {
                if count >= max_chars {
                    truncated = true;
                    break;
                }
                out.push(' ');
                count += 1;
            }
            for ch in trimmed.chars() {
                if count >= max_chars {
                    truncated = true;
                    break;
                }
                out.push(ch);
                count += 1;
            }
            if truncated {
                break;
            }
        }
        for child in cur.children().iter().rev() {
            stack.push(child);
        }
    }
    if out.is_empty() {
        return Str::empty();
    }
    if truncated {
        out.push('…');
    }
    Str::from_owned(out)
}

/// Whether the node at `at` is the root floating surface of an open popup or tooltip layer.
fn elevated_of(surface: popups::Surface, at: usize, parents: &[usize]) -> Elevated {
    match surface.stands {
        Stands::Top { popup } if parents[at] == popup => match surface.touch {
            Touch::Live => Elevated::Popup,
            Touch::Inert => Elevated::Tooltip,
        },
        Stands::Top { .. } | Stands::Base | Stands::Hidden => Elevated::None,
    }
}

/// Resolves the drop shadow draw for a widget with `style` laid out at `laid` on an `elevated` surface.
fn shadow_draw_of(style: &Style, laid: &Laid, elevated: Elevated, has_box: bool) -> Option<ShadowDraw> {
    let resolved = match style.shadow {
        Some(shadow) => shadow,
        None if has_box => match elevated {
            Elevated::None => Shadow::NONE,
            Elevated::Popup => Shadow::POPUP,
            Elevated::Tooltip => Shadow::TOOLTIP,
        },
        None => Shadow::NONE,
    };
    if !resolved.is_visible() {
        return None;
    }
    let spread = resolved.spread * laid.scale;
    let offset = resolved.offset * laid.scale;
    let rect =
        Rect2 { min: laid.rect.min + offset - Vec2::splat(spread), max: laid.rect.max + offset + Vec2::splat(spread) };
    let base_radius = style.radius * laid.scale;
    let radius = if base_radius > 0.0 {
        (base_radius + spread).max(0.0)
    } else {
        0.0
    };

    Some(ShadowDraw {
        rect,
        clip: laid.clip,
        colour: resolved.colour,
        radius,
        blur: (resolved.blur * laid.scale).max(0.0),
    })
}

/// Resolves a node's compile-time [`SourceLocation`], falling back to the nearest ancestor carrying a [`SourceSpan`](crate::SourceSpan).
pub fn resolve_node_source(tree: &Tree, path: &KeyPath, node: &Node) -> Option<SourceLocation> {
    let span =
        node.source().or_else(|| path.ancestors().find_map(|ancestor| tree.find(&ancestor).and_then(Node::source)))?;

    Some(SourceLocation { file: Str::from_static(span.file), line: span.line, style: span.style.map(Str::from_static) })
}
