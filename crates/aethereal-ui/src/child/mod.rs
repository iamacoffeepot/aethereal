//! A child actor a screen places (ADR-0056: Child actors): a panel with a life of its own, its own data source, rate of
//! change, or code, which the screen spawns and holds in Rust, and which its markup places in a slot of its tree. The
//! slot takes its place in layout as a widget does, sized by its style, and the library lists a call of the child at
//! the slot's content box, at the slot's place in draw order, in the area the markup names. Whenever the size of the
//! slot's content box, or the screen's frame or UI scale, changes, the library mails the child a [`Resize`], and a
//! child that is a screen lays out to it; moving the slot sends nothing. A press of the main button in the screen that
//! does not land in the child mails it an [`Unfocus`], and a child that is a screen clears its focus, so the screen and
//! its children never hold focus at once.
//!
//! ```text
//! child { actor: self.minimap, area: CallArea::Inherit, style: minimap_slot }
//!     ──> Node::call(Segment::Place(2), self.minimap.clone(), CallArea::Inherit, minimap_slot())
//!     ──> layout: a leaf, sized by its style ──> Entry::Call at its content box, in draw order
//!                                           └──> a size not told before? ──> Resize, mailed to the child
//! ```

use crate::screen::Viewport;
use crate::style::Style;
use crate::tree::{Node, Segment};
use crate::widget::{Arrange, Built, Draws, Laid, Stateless, Widget};
use aethereal_actor::{ActorRef, Child, ChildOf, Conforms, Covers, Listed, ProtocolRef};
use aethereal_data::{Bound, Plain};
use aethereal_math::Rect2;
use aethereal_render::draw_list::{Area, Callee, Clip};

/// What a screen mails each child it places when the child's size changes: the child's viewport, its own size the
/// slot's content box in pixels, and its frame and UI scale the screen's. A child that is a screen lays out to it, as
/// [`screen!`](crate::screen!) writes its handler, the way a root screen lays out to the window's size.
#[derive(Debug, Clone, Copy, PartialEq, Plain)]
#[kind(name = "aether.ui.resize")]
pub struct Resize {
    pub viewport: Viewport,
}

/// What a screen mails each shown child it places when a press of the main button lands in the screen outside that
/// child: in the screen itself, or in another child. A child that is a screen clears its focus, as
/// [`Screen::clear_focus`](crate::Screen::clear_focus) does, as [`screen!`](crate::screen!) writes its handler, so a
/// caret never blinks in two places of one window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "aether.ui.unfocus")]
pub struct Unfocus;

/// What a child a screen places is reached by: an actor that takes [`Resize`] and [`Unfocus`].
pub type Tells = (Resize, Unfocus);

/// A child actor a screen places in a slot of its tree, as its markup's `actor: self.minimap` reads it: where the
/// renderer finds the child beneath the screen, which a call names, and the reference its size, and that it lost
/// focus, are mailed through. The
/// screen makes it once, from the child it spawned, and keeps it in its state; the view copies it into the slot each
/// time it builds, so a tree whose children stand as they stood compares equal and is skipped.
///
/// ```
/// use aethereal_actor::{Beginning, Fault, actor, child};
/// use aethereal_data::{Bound, Plain};
/// use aethereal_render::frame::Frame;
/// use aethereal_render::pass::Interface;
/// use aethereal_ui::prelude::*;
/// # use aethereal_actor::Path;
/// # use aethereal_render::Renderer;
/// # use aethereal_render::frame::ShapeOf;
/// #
///
/// /// A minimap, a screen of its own: it lays out to the size the HUD mails it.
/// #[derive(Bound)]
/// #[kind(name = "aether.example.minimap")]
/// pub struct Minimap {
///     ui: Screen,
/// }
///
/// /// A HUD that places the minimap in a slot of its tree.
/// #[derive(Bound)]
/// #[kind(name = "aether.example.hud")]
/// pub struct Hud {
///     minimap: Called,
///     ui: Screen,
/// }
///
/// /// The HUD's minimap was not spawned, so the HUD does not begin.
/// #[derive(Plain)]
/// #[kind(name = "aether.example.no_minimap")]
/// pub struct NoMinimap;
///
/// aethereal_ui::style! {
///     pub minimap_slot { width: 120, height: 120 }
/// }
///
/// aethereal_ui::view! { Hud, ui,
///     Column {
///         child { actor: self.minimap, area: CallArea::Inherit, style: minimap_slot }
///     }
/// }
///
/// #[actor(with(aethereal_ui::screen), spawns(Minimap))]
/// impl Hud {
///     fn begin(frame: Frame, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
///         let Ok(spawned) = turn.spawn::<Minimap>(&(), frame) else {
///             return Err(Fault::new(&NoMinimap)?);
///         };
///         let minimap = Called::new(child::<Minimap>(()), spawned);
///         let ui = Screen::begin(Target::of::<Interface>(frame), Viewport::window(1, 1, 1.0), turn)?;
///
///         Ok(Self { minimap, ui })
///     }
/// }
///
/// // The minimap stands beneath the HUD, which spawns it.
/// #[actor(parent = Hud, with(aethereal_ui::screen))]
/// impl Minimap {
///     fn begin(frame: Frame, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
///         let ui = Screen::begin(Target::of::<Interface>(frame), Viewport::window(1, 1, 1.0), turn)?;
///
///         Ok(Self { ui })
///     }
/// }
/// #
/// # aethereal_ui::view! { Minimap, ui, Stack {} }
/// #
/// # impl Controls for Hud {
/// # }
/// #
/// # impl Controls for Minimap {
/// # }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Bound)]
pub struct Called {
    callee: Callee,
    told: ProtocolRef<Tells>,
}

impl Called {
    /// The child `reference` refers to, which stands at `child` beneath the screen, as [`child`](aethereal_actor::child)
    /// names it with the key the screen spawned it under: it builds only for a child of the screen's own that takes
    /// [`Resize`] and [`Unfocus`].
    #[must_use]
    pub fn new<C>(child: Child<C>, reference: ActorRef<C>) -> Self
    where
        C: ChildOf + Conforms<Tells>,
    {
        Self { callee: Callee::of(child), told: reference.protocol() }
    }

    /// The child `reference` refers to, named by `callee`, as [`Callee::named`] names a child spawned by name
    /// (ADR-0059: `turn.spawn_named`): it builds only for a protocol `P` whose kinds cover [`Resize`] and [`Unfocus`].
    #[must_use]
    pub fn named<P, Is>(callee: Callee, reference: ProtocolRef<P>) -> Self
    where
        P: Listed,
        P::Kinds: Covers<Tells, Is>,
    {
        Self { callee, told: reference.narrow() }
    }
}

/// The coordinates a child placed in a slot draws in, as the markup's `area` names them (ADR-0055).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CallArea {
    /// The screen's, moved to the slot's content box, its `0, 0` at the box's top left: the child moves with the screen
    /// and every scroll around the slot, and a move sends it nothing.
    #[default]
    Inherit,
    /// The window's pixels, for a child that draws where it is in the window, as a scene does: the slot's box is taken
    /// to be in the window's pixels, as a screen's are when it is a root or is itself called in the window's pixels, and
    /// the child is told its size, never where the slot is.
    Absolute,
}

impl Node {
    /// The slot at `segment` among its siblings, styled `style`, where the child `called` is placed in the area `area`
    /// names: what the markup's `child` compiles into. It has no children, and is sized by its style alone.
    #[must_use]
    pub fn call(segment: Segment, called: Called, area: CallArea, style: Style) -> Self {
        Self::new(segment, Calling { called, area }, style, Vec::new())
    }
}

/// The widget of a child's slot: the child, and the area it is placed in. It draws nothing of its own, and is reached
/// by the pointer only where its style fills its box, as a panel is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Calling {
    called: Called,
    area: CallArea,
}

impl Widget for Calling {
    type State = Stateless;

    fn arrange(&self) -> Arrange {
        Arrange::Leaf
    }

    fn draw(&self, _: &Stateless, _: &Style, _: &Laid, _: &mut Draws<'_, '_>) {}
}

impl Calling {
    /// The child it places.
    pub const fn callee(&self) -> &Callee {
        &self.called.callee
    }

    /// The reference its child is told its size, and that it lost focus, through.
    pub const fn told(&self) -> ProtocolRef<Tells> {
        self.called.told
    }

    /// Where its child is placed, the slot laid at `listed` in the coordinates its screen lists it in, and at `placed`
    /// in the screen's own: at its content box, cut to the box within what the slot is cut to, so the child is cut by
    /// every scroll around the slot; a child in the window's pixels is cut where the slot stands in the screen's.
    pub fn area(&self, listed: &Laid, placed: &Laid) -> Area {
        match self.area {
            CallArea::Inherit => Area::Inherit { origin: listed.content.min, clip: Clip::To(cut(listed)) },
            CallArea::Absolute => Area::Absolute { clip: Clip::To(cut(placed)) },
        }
    }
}

/// What the child placed in a slot laid at `laid` is cut to, in the screen's pixels: the slot's content box, within
/// what the slot is cut to.
pub fn cut(laid: &Laid) -> Rect2 {
    laid.content.intersection(laid.clip)
}

/// `widget` as a child's slot, if it is one.
pub fn calling(widget: &dyn Built) -> Option<&Calling> {
    widget.as_any().downcast_ref::<Calling>()
}
