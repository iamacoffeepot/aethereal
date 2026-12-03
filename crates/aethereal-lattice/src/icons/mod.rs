//! Icons every screen shares (ADR-0060, ADR-0061): small SVG documents of filled shapes beside this module, each an
//! [`Icon`] a screen draws as a mark, `Svg { source: Icon::Search.source(), .. }` or [`Icon::svg`], at any size and in
//! its style's colour.
//!
//! ```text
//! actions      Send  Pen  Arrow  Box  Pick  Clear  Inspect
//! navigation   ChevronUp  ChevronDown  ChevronLeft  ChevronRight  ArrowLeft  ArrowRight
//! common       Copy  Check  Plus  Minus  Search  Refresh  Settings  Trash  Pin  ExternalLink
//! status       Info  Warning  Error
//! ```
//!
//! Every document is drawn on a 24 by 24 `viewBox`, its bars about 2.4 units wide, centred on the box, so icons set side
//! by side read as one family. Each keeps to what a mark draws: filled `path`, `rect`, `circle`, `polygon`, and `g`
//! with `transform`, filled by the nonzero rule, every solid shape wound clockwise. A ring or a frame is one path whose
//! inner contour runs against its outer one, never a stroke.
//!
//! Each document is digested once, the first time any icon is asked for: an [`Icon::source`] after that is a shared
//! copy, a count, however often a view is built.

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use aethereal_ui::prelude::{Svg, SvgSource};
use std::sync::LazyLock;

/// How many icons there are.
const COUNT: usize = 26;

/// Every icon's document, in the order of [`Icon::ALL`].
const DOCUMENTS: [&str; COUNT] = [
    include_str!("send.svg"),
    include_str!("pen.svg"),
    include_str!("arrow.svg"),
    include_str!("box.svg"),
    include_str!("pick.svg"),
    include_str!("clear.svg"),
    include_str!("inspect.svg"),
    include_str!("chevron_up.svg"),
    include_str!("chevron_down.svg"),
    include_str!("chevron_left.svg"),
    include_str!("chevron_right.svg"),
    include_str!("arrow_left.svg"),
    include_str!("arrow_right.svg"),
    include_str!("copy.svg"),
    include_str!("check.svg"),
    include_str!("plus.svg"),
    include_str!("minus.svg"),
    include_str!("search.svg"),
    include_str!("refresh.svg"),
    include_str!("settings.svg"),
    include_str!("trash.svg"),
    include_str!("pin.svg"),
    include_str!("external_link.svg"),
    include_str!("info.svg"),
    include_str!("warning.svg"),
    include_str!("error.svg"),
];

/// Every icon's document as a screen shares it, each digested once.
static SOURCES: LazyLock<[SvgSource; COUNT]> = LazyLock::new(|| DOCUMENTS.map(SvgSource::new));

/// An icon of the design system's, drawn from its own SVG document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    /// Send: an arrow with a solid head, pointing right.
    Send,
    /// An ink pen, its nib to the lower left.
    Pen,
    /// An annotation arrow to the upper right.
    Arrow,
    /// An outlined square.
    Box,
    /// A reticle: a ring, four ticks, and a point, for picking a place.
    Pick,
    /// Clear or close: a diagonal cross.
    Clear,
    /// Inspect: angle brackets about a point.
    Inspect,
    /// An open angle pointing up.
    ChevronUp,
    /// An open angle pointing down.
    ChevronDown,
    /// An open angle pointing left.
    ChevronLeft,
    /// An open angle pointing right.
    ChevronRight,
    /// A shaft with an open head, pointing left.
    ArrowLeft,
    /// A shaft with an open head, pointing right.
    ArrowRight,
    /// Copy: a framed sheet before another.
    Copy,
    /// A tick.
    Check,
    /// An upright cross.
    Plus,
    /// A level bar.
    Minus,
    /// A magnifying glass.
    Search,
    /// A ring turning clockwise, open at its head.
    Refresh,
    /// An eight-toothed gear.
    Settings,
    /// A lidded bin.
    Trash,
    /// An upright pushpin.
    Pin,
    /// An arrow leaving a frame by its open corner.
    ExternalLink,
    /// A lower-case i within a ring.
    Info,
    /// An exclamation mark within a triangle.
    Warning,
    /// A cross within a ring.
    Error,
}

impl Icon {
    /// Every icon, in the order they are declared.
    pub const ALL: [Self; COUNT] = [
        Self::Send,
        Self::Pen,
        Self::Arrow,
        Self::Box,
        Self::Pick,
        Self::Clear,
        Self::Inspect,
        Self::ChevronUp,
        Self::ChevronDown,
        Self::ChevronLeft,
        Self::ChevronRight,
        Self::ArrowLeft,
        Self::ArrowRight,
        Self::Copy,
        Self::Check,
        Self::Plus,
        Self::Minus,
        Self::Search,
        Self::Refresh,
        Self::Settings,
        Self::Trash,
        Self::Pin,
        Self::ExternalLink,
        Self::Info,
        Self::Warning,
        Self::Error,
    ];

    /// Its name, in snake case, as its document beside this module is named.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Send => "send",
            Self::Pen => "pen",
            Self::Arrow => "arrow",
            Self::Box => "box",
            Self::Pick => "pick",
            Self::Clear => "clear",
            Self::Inspect => "inspect",
            Self::ChevronUp => "chevron_up",
            Self::ChevronDown => "chevron_down",
            Self::ChevronLeft => "chevron_left",
            Self::ChevronRight => "chevron_right",
            Self::ArrowLeft => "arrow_left",
            Self::ArrowRight => "arrow_right",
            Self::Copy => "copy",
            Self::Check => "check",
            Self::Plus => "plus",
            Self::Minus => "minus",
            Self::Search => "search",
            Self::Refresh => "refresh",
            Self::Settings => "settings",
            Self::Trash => "trash",
            Self::Pin => "pin",
            Self::ExternalLink => "external_link",
            Self::Info => "info",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }

    /// Its document's text.
    #[must_use]
    pub const fn text(self) -> &'static str {
        DOCUMENTS[self as usize]
    }

    /// Its document, shared: a count, once the first icon asked for has digested them all.
    #[must_use]
    pub fn source(self) -> SvgSource {
        SOURCES[self as usize].clone()
    }

    /// An [`Svg`] of it, shrunk to fit without enlarging and not turned, as [`Svg::new`] makes one.
    #[must_use]
    pub fn svg(self) -> Svg {
        Svg::new(self.source())
    }
}
