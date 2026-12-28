//! Icons every screen shares (ADR-0060, ADR-0061): small SVG documents of filled shapes beside this module, each an
//! [`Icon`] a screen draws as a mark, `Svg { source: Icon::Search.source(), .. }` or [`Icon::svg`], at any size and in
//! its style's colour.
//!
//! ```text
//! actions      Send  Pen  Arrow  Box  Pick  Clear  Inspect
//! navigation   ChevronUp  ChevronDown  ChevronLeft  ChevronRight  ArrowLeft  ArrowRight
//! common       Copy  Check  Plus  Minus  Search  Refresh  Settings  Trash  Pin  ExternalLink
//! status       Info  Warning  Error  Spinner
//! ```
//!
//! Every document is drawn on a 24 by 24 `viewBox`, its bars about 2.4 units wide, centred on the box, so icons set side
//! by side read as one family. Each keeps to what a mark draws: filled `path`, `rect`, `circle`, `polygon`, and `g`
//! with `transform`, filled by the nonzero rule, every solid shape wound clockwise. A ring or a frame is one path whose
//! inner contour runs against its outer one, never a stroke.
//!
//! Each document is digested once, the first time its icon is asked for: an [`Icon::source`] after that is a shared
//! copy, a count, however often a view is built.

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

use aethereal_ui::prelude::{Svg, SvgSource};
use std::sync::LazyLock;

/// How many icons there are.
const COUNT: usize = 27;

/// The send icon's document as a screen shares it, digested once.
static SEND: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Send.text()));
/// The pen icon's document as a screen shares it, digested once.
static PEN: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Pen.text()));
/// The arrow icon's document as a screen shares it, digested once.
static ARROW: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Arrow.text()));
/// The box icon's document as a screen shares it, digested once.
static BOX: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Box.text()));
/// The pick icon's document as a screen shares it, digested once.
static PICK: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Pick.text()));
/// The clear icon's document as a screen shares it, digested once.
static CLEAR: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Clear.text()));
/// The inspect icon's document as a screen shares it, digested once.
static INSPECT: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Inspect.text()));
/// The chevron up icon's document as a screen shares it, digested once.
static CHEVRON_UP: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::ChevronUp.text()));
/// The chevron down icon's document as a screen shares it, digested once.
static CHEVRON_DOWN: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::ChevronDown.text()));
/// The chevron left icon's document as a screen shares it, digested once.
static CHEVRON_LEFT: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::ChevronLeft.text()));
/// The chevron right icon's document as a screen shares it, digested once.
static CHEVRON_RIGHT: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::ChevronRight.text()));
/// The arrow left icon's document as a screen shares it, digested once.
static ARROW_LEFT: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::ArrowLeft.text()));
/// The arrow right icon's document as a screen shares it, digested once.
static ARROW_RIGHT: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::ArrowRight.text()));
/// The copy icon's document as a screen shares it, digested once.
static COPY: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Copy.text()));
/// The check icon's document as a screen shares it, digested once.
static CHECK: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Check.text()));
/// The plus icon's document as a screen shares it, digested once.
static PLUS: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Plus.text()));
/// The minus icon's document as a screen shares it, digested once.
static MINUS: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Minus.text()));
/// The search icon's document as a screen shares it, digested once.
static SEARCH: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Search.text()));
/// The refresh icon's document as a screen shares it, digested once.
static REFRESH: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Refresh.text()));
/// The settings icon's document as a screen shares it, digested once.
static SETTINGS: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Settings.text()));
/// The trash icon's document as a screen shares it, digested once.
static TRASH: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Trash.text()));
/// The pin icon's document as a screen shares it, digested once.
static PIN: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Pin.text()));
/// The external link icon's document as a screen shares it, digested once.
static EXTERNAL_LINK: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::ExternalLink.text()));
/// The info icon's document as a screen shares it, digested once.
static INFO: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Info.text()));
/// The warning icon's document as a screen shares it, digested once.
static WARNING: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Warning.text()));
/// The error icon's document as a screen shares it, digested once.
static ERROR: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Error.text()));
/// The spinner icon's document as a screen shares it, digested once.
static SPINNER: LazyLock<SvgSource> = LazyLock::new(|| SvgSource::new(Icon::Spinner.text()));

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
    /// A 270-degree circular loading arc.
    Spinner,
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
        Self::Spinner,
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
            Self::Spinner => "spinner",
        }
    }

    /// Its document's text.
    #[must_use]
    pub const fn text(self) -> &'static str {
        match self {
            Self::Send => include_str!("send.svg"),
            Self::Pen => include_str!("pen.svg"),
            Self::Arrow => include_str!("arrow.svg"),
            Self::Box => include_str!("box.svg"),
            Self::Pick => include_str!("pick.svg"),
            Self::Clear => include_str!("clear.svg"),
            Self::Inspect => include_str!("inspect.svg"),
            Self::ChevronUp => include_str!("chevron_up.svg"),
            Self::ChevronDown => include_str!("chevron_down.svg"),
            Self::ChevronLeft => include_str!("chevron_left.svg"),
            Self::ChevronRight => include_str!("chevron_right.svg"),
            Self::ArrowLeft => include_str!("arrow_left.svg"),
            Self::ArrowRight => include_str!("arrow_right.svg"),
            Self::Copy => include_str!("copy.svg"),
            Self::Check => include_str!("check.svg"),
            Self::Plus => include_str!("plus.svg"),
            Self::Minus => include_str!("minus.svg"),
            Self::Search => include_str!("search.svg"),
            Self::Refresh => include_str!("refresh.svg"),
            Self::Settings => include_str!("settings.svg"),
            Self::Trash => include_str!("trash.svg"),
            Self::Pin => include_str!("pin.svg"),
            Self::ExternalLink => include_str!("external_link.svg"),
            Self::Info => include_str!("info.svg"),
            Self::Warning => include_str!("warning.svg"),
            Self::Error => include_str!("error.svg"),
            Self::Spinner => include_str!("spinner.svg"),
        }
    }

    /// Its document, shared: a count, once it has been digested the first time it was asked for.
    #[must_use]
    pub fn source(self) -> SvgSource {
        let source: &LazyLock<SvgSource> = match self {
            Self::Send => &SEND,
            Self::Pen => &PEN,
            Self::Arrow => &ARROW,
            Self::Box => &BOX,
            Self::Pick => &PICK,
            Self::Clear => &CLEAR,
            Self::Inspect => &INSPECT,
            Self::ChevronUp => &CHEVRON_UP,
            Self::ChevronDown => &CHEVRON_DOWN,
            Self::ChevronLeft => &CHEVRON_LEFT,
            Self::ChevronRight => &CHEVRON_RIGHT,
            Self::ArrowLeft => &ARROW_LEFT,
            Self::ArrowRight => &ARROW_RIGHT,
            Self::Copy => &COPY,
            Self::Check => &CHECK,
            Self::Plus => &PLUS,
            Self::Minus => &MINUS,
            Self::Search => &SEARCH,
            Self::Refresh => &REFRESH,
            Self::Settings => &SETTINGS,
            Self::Trash => &TRASH,
            Self::Pin => &PIN,
            Self::ExternalLink => &EXTERNAL_LINK,
            Self::Info => &INFO,
            Self::Warning => &WARNING,
            Self::Error => &ERROR,
            Self::Spinner => &SPINNER,
        };

        SvgSource::clone(source)
    }

    /// An [`Svg`] of it, shrunk to fit without enlarging and not turned, as [`Svg::new`] makes one.
    #[must_use]
    pub fn svg(self) -> Svg {
        Svg::new(self.source())
    }
}
