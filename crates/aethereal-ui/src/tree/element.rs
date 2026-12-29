//! What an element of markup builds where it stands (ADR-0056: Your own widgets): a primitive, its own node; a
//! composite, the tree its `widget!` writes from its params. A screen's `view!` writes every element through it, so it
//! never needs to know which kind a type is, and rewriting a composite as a primitive changes no screen that places it.
//!
//! An element given `items` asks its type whether it windows them, builds only the items its screen says can show, as
//! [`Widget::WINDOWS`] declares, so a program's own scrolling primitive is windowed as `Scroll` is:
//!
//! ```text
//! Scroll { .., items: self.wares as ware key ware.id, … }
//!     ──> let widget = Scroll { ..Default::default() };
//!         if windows(&widget) { (widget.window(lines), the items the screen says can show) }   // folded: Scroll windows
//!         else { (widget, every item) }
//! ```

use super::{KeyPath, Node, Segment, SourceSpan};
use crate::input::{CarryTag, Erased, Raised};
use crate::screen::Screen;
use crate::style::Style;
use crate::widget::{Axis, Keeps, Lines, Widget};
use core::fmt;

/// An element of a view's markup: a widget, or a composite that builds its own tree.
pub trait Element {
    /// Whether it windows the items markup's `items` gives it, building only those its screen says it shows: a
    /// primitive's [`Widget::WINDOWS`]. A composite never does, as it builds every item it is given.
    const WINDOWS: bool = false;

    /// The axis along which this element's `items:` can be lazily sliced with spacers inside a matching-axis ancestor
    /// `Scroll`: a primitive's [`Widget::SECTION_AXIS`]. A composite never does.
    const SECTION_AXIS: Option<Axis> = None;

    /// Whether this element builds a windowed subtree from its own fields using the enclosing [`Screen`] and
    /// [`KeyPath`] when placed inside a screen's `view!`.
    const SCREEN_WINDOWED: bool = false;

    /// Its node at `segment`, styled as its own markup styles it, the default style for a primitive, over `children`.
    fn node(self, segment: Segment, children: Vec<Node>) -> Node;

    /// Its node at `segment`, styled `style`, over `children`: a composite's root styled where it is placed.
    fn styled(self, segment: Segment, style: Style, children: Vec<Node>) -> Node;

    /// Builds this element with access to the enclosing [`Screen`] and its [`KeyPath`] when [`Self::SCREEN_WINDOWED`]
    /// is `true`. Types that do not override this fall back to [`Self::styled`] or [`Self::node`].
    fn node_in_screen(
        self,
        segment: Segment,
        style: Option<Style>,
        children: Vec<Node>,
        screen: &Screen,
        path: &KeyPath,
    ) -> Node
    where
        Self: Sized,
    {
        let _ = (screen, path);
        match style {
            Some(style) => self.styled(segment, style, children),
            None => self.node(segment, children),
        }
    }

    /// Where it keeps to as what it holds grows or shrinks, which its screen reads to choose the items it builds before
    /// it was laid out: a primitive's [`Widget::keeps`]. A composite, which never windows, keeps the item at its view's start.
    fn keeps(&self) -> Keeps {
        Keeps::Offset
    }

    /// It, its children the items of a list at `lines`, as its screen answered the window: a primitive's
    /// [`Widget::window`]. A composite, which never windows, is unchanged.
    #[must_use]
    fn window(self, lines: Lines) -> Self
    where
        Self: Sized,
    {
        let _ = lines;

        self
    }

    /// Builds this element while wrapping ONLY its own [`CarryTag`]-bearing widgets with `map`, never walking or
    /// wrapping caller-supplied `children`. Primitives inherit the O(1) root-only default; `widget!` composites
    /// override this to splice caller `children` after relaying their own template.
    #[doc(hidden)]
    fn build_relayed<Out, E, V, F>(
        self,
        segment: Segment,
        style: Option<Style>,
        children: Vec<Node>,
        events: &E,
        values: &V,
        map: F,
    ) -> Node
    where
        Self: Sized,
        Out: 'static,
        E: fmt::Debug + PartialEq + Clone + Send + 'static,
        V: fmt::Debug + PartialEq + Clone + Send + 'static,
        F: Fn(&E, &V, Raised<CarryTag>) -> Raised<Erased> + Copy + Send + 'static,
    {
        let node = match style {
            Some(style) => self.styled(segment, style, children),
            None => self.node(segment, children),
        };

        node.relay_self::<Out, E, V, F>(events, values, map)
    }
}

/// A primitive is its own node, and windows its items as it declares.
impl<W: Widget> Element for W {
    const WINDOWS: bool = <W as Widget>::WINDOWS;
    const SECTION_AXIS: Option<Axis> = <W as Widget>::SECTION_AXIS;

    fn node(self, segment: Segment, children: Vec<Node>) -> Node {
        Node::new(segment, self, Style::default(), children)
    }

    fn styled(self, segment: Segment, style: Style, children: Vec<Node>) -> Node {
        Node::new(segment, self, style, children)
    }

    fn keeps(&self) -> Keeps {
        Widget::keeps(self)
    }

    fn window(self, lines: Lines) -> Self {
        Widget::window(self, lines)
    }
}

/// Whether `element`'s type windows the items markup gives it: what a screen's `view!` asks of an element with
/// `items`, by its value, as markup names a generic widget's type without its parameters. It is the type's constant, so
/// the compiler folds the branch it chooses.
#[must_use]
pub const fn windows<T: Element>(_: &T) -> bool {
    T::WINDOWS
}

/// The flex axis along which `element`'s `items:` can be lazily sliced with spacers when inside a matching-axis
/// ancestor `Scroll`, folded at compile time from [`Element::SECTION_AXIS`].
#[must_use]
pub const fn section_axis<T: Element>(_: &T) -> Option<Axis> {
    T::SECTION_AXIS
}

/// Builds an unstyled `element` in `screen`, dispatching to [`Element::node_in_screen`] only when
/// [`Element::SCREEN_WINDOWED`] is `true` so callers avoid extra stack locals or path construction for normal widgets.
#[inline]
#[must_use]
pub fn node_in_screen<T: Element>(
    element: T,
    segment: Segment,
    children: Vec<Node>,
    screen: &Screen,
    path: impl FnOnce() -> KeyPath,
) -> Node {
    if T::SCREEN_WINDOWED {
        let key_path = path();
        element.node_in_screen(segment, None, children, screen, &key_path)
    } else {
        element.node(segment, children)
    }
}

/// Builds a styled `element` in `screen`, dispatching to [`Element::node_in_screen`] only when
/// [`Element::SCREEN_WINDOWED`] is `true` so callers avoid extra stack locals or path construction for normal widgets.
#[inline]
#[must_use]
pub fn styled_in_screen<T: Element>(
    element: T,
    segment: Segment,
    style: Style,
    children: Vec<Node>,
    screen: &Screen,
    path: impl FnOnce() -> KeyPath,
) -> Node {
    if T::SCREEN_WINDOWED {
        let key_path = path();
        element.node_in_screen(segment, Some(style), children, screen, &key_path)
    } else {
        element.styled(segment, style, children)
    }
}

/// `element`, whose items a composite's markup builds whole: refused as the composite is built for a screen when its
/// type windows its items, as a composite has no screen to ask which rows it shows.
#[must_use]
pub const fn whole<T: Element>(element: T) -> T {
    const {
        assert!(
            !T::WINDOWS,
            "a composite's list cannot be windowed: it has no screen to ask which rows it shows; place the list in \
             the screen's view, or build it whole in a `Column`"
        );
    }

    element
}

/// Builds an unstyled `element` and attaches compile-time `source` without introducing an extra caller stack slot.
#[doc(hidden)]
#[inline]
#[must_use]
pub fn node_sourced<T: Element>(
    element: T,
    segment: Segment,
    children: Vec<Node>,
    source: &'static SourceSpan,
) -> Node {
    element.node(segment, children).with_source(source)
}

/// Builds a styled `element` and attaches compile-time `source` without introducing an extra caller stack slot.
#[doc(hidden)]
#[inline]
#[must_use]
pub fn styled_sourced<T: Element>(
    element: T,
    segment: Segment,
    style: Style,
    children: Vec<Node>,
    source: &'static SourceSpan,
) -> Node {
    element.styled(segment, style, children).with_source(source)
}

/// Builds an unstyled `element` in `screen` with compile-time `source`, avoiding extra caller stack locals.
#[doc(hidden)]
#[inline]
#[must_use]
pub fn node_in_screen_sourced<T: Element>(
    element: T,
    segment: Segment,
    children: Vec<Node>,
    screen: &Screen,
    path: impl FnOnce() -> KeyPath,
    source: &'static SourceSpan,
) -> Node {
    node_in_screen(element, segment, children, screen, path).with_source(source)
}

/// Builds a styled `element` in `screen` with compile-time `source`, avoiding extra caller stack locals.
#[doc(hidden)]
#[inline]
#[must_use]
pub fn styled_in_screen_sourced<T: Element>(
    element: T,
    segment: Segment,
    style: Style,
    children: Vec<Node>,
    screen: &Screen,
    path: impl FnOnce() -> KeyPath,
    source: &'static SourceSpan,
) -> Node {
    styled_in_screen(element, segment, style, children, screen, path).with_source(source)
}
