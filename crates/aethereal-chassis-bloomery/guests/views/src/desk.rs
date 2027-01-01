//! Typed desk markup and request events shared between `Desk`, [`GenesisView`](crate::GenesisView), and `DeskReactor`.

use aethereal_bloomery_llm::{IdError, MediaRef, SessionId};
use aethereal_data::{ActorPath, KindName, Migrate, Plain, Str, text};
use aethereal_math::{Rect2, Vec2};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

/// Which `Desk` a desk session belongs to: the name of the screen the desk is pinned as, unique among the board's live
/// screens, so desks pinned side by side each keep sessions of their own.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Plain)]
#[kind(name = "bloomery.desk_id")]
pub struct DeskId(pub Str);

/// One session of a desk: the desk's `generation`th, counted from 1. The desk chooses it before it asks for the session,
/// so it can subscribe to the session's stream before the session opens, and [`Self::id`] writes it as the session's
/// [`SessionId`] one way: nothing reads a desk or a generation back out of a [`SessionId`].
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk_session")]
pub struct DeskSession {
    pub desk: DeskId,
    pub generation: u64,
}

impl DeskSession {
    /// The desk `desk`'s first session.
    #[must_use]
    pub const fn first(desk: DeskId) -> Self {
        Self { desk, generation: 1 }
    }

    /// The session the desk opens after this one.
    #[must_use]
    pub fn next(&self) -> Self {
        Self { desk: self.desk.clone(), generation: self.generation.saturating_add(1) }
    }

    /// Whether this session comes after `other`, which it does only as a later session of the same desk.
    #[must_use]
    pub fn follows(&self, other: &Self) -> bool {
        self.desk == other.desk && self.generation > other.generation
    }

    /// The session's identifier, `bloomery-<desk>-<generation>`: refused when it runs past what a [`SessionId`] holds.
    ///
    /// # Errors
    ///
    /// [`IdError`] when the desk's name is too long for the identifier.
    pub fn id(&self) -> Result<SessionId, IdError> {
        SessionId::from_text(text!("bloomery-{}-{}", self.desk.0, self.generation))
    }
}

/// What [`GenesisView`](crate::GenesisView) knows of a desk's sessions: its latest, `last`, and whether that one still
/// runs.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk_sessions")]
pub struct DeskSessions {
    pub last: DeskSession,
    pub life: DeskLife,
}

impl DeskSessions {
    /// The session the desk's next request goes to: its latest while that runs, the one after once it has ended.
    #[must_use]
    pub fn next_request(&self) -> DeskSession {
        match self.life {
            DeskLife::Live => self.last.clone(),
            DeskLife::Ended => self.last.next(),
        }
    }
}

/// Whether a desk's latest session still takes prompts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk_life")]
pub enum DeskLife {
    /// Asked for, or opened and running.
    Live,
    /// Faulted or cancelled: the desk's next request opens the session after it.
    Ended,
}

/// Slot name carrying the editable workspace Merkle tree through a desk session.
pub const WORKSPACE_SLOT: &str = "workspace";

/// Slot name carrying the baseline Merkle tree the session opened on, for `diff_trees`.
pub const BASELINE_SLOT: &str = "baseline";

/// Human-readable ink names corresponding to `Desk`'s four annotation ink indices (`0..4`).
const INK_NAMES: [&str; 4] = ["Sakura Rose", "Hanko Plum", "Garden Lichen", "Forge Amber"];

/// One committed markup stroke drawn over the viewport (logical coordinates).
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.stroke")]
pub enum Stroke {
    Pen { ink: u8, points: Vec<Vec2> },
    Arrow { ink: u8, start: Vec2, end: Vec2 },
    Box { ink: u8, start: Vec2, end: Vec2 },
}

/// One spatial pin or X-ray inspected element reference attached to a desk request: the short token the person sees
/// in the composer, where it was dropped, and what it was dropped on, as the desk read it at that moment.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.pick_pin")]
pub struct PickPin {
    pub id: u32,
    /// The token the composer shows for it, `:pin_1:` or `:desk/msg_43:`, and the prompt's prose names it by.
    pub label: Str,
    /// Where it was dropped, in the viewport's logical pixels.
    pub at: Vec2,
    /// What it was dropped on.
    pub target: PinTarget,
}

/// What a pin was dropped on.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.pin_target")]
pub enum PinTarget {
    /// A spatial `:pin_N:` dropped at a point of the viewport, with nothing inspected beneath it.
    Spot,
    /// An X-ray reference to the window's backdrop, beyond every element the desk lays out: `:void/sky:`.
    Backdrop,
    /// An X-ray reference to an element a screen lays out.
    Element(InspectedElement),
}

/// Semantic context captured by a file viewer actor (`ProbePin`) when `:pin_N:` is dropped on it (ADR-0007).
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.viewer_pin")]
pub struct ViewerPin {
    /// Viewer actor kind that answered `ProbePin` (for example `ichor.viewer.character`).
    pub viewer_kind: KindName,
    /// Relative file or bundle path inspected by the viewer (for example `assets/wren`).
    pub path: Str,
    /// Short human-readable summary shown in the pin tooltip (for example `"head · Glass (10) · wren.head"`).
    pub summary: Str,
    /// Key-value semantic facts forwarded to the agent alongside pin coordinates.
    pub fields: Vec<(Str, Str)>,
}

/// Associates a [`PickPin::id`] with its semantic [`ViewerPin`] context on [`DeskRequested`].
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.pin_viewer")]
pub struct PinViewer {
    /// Identifier of the matching [`PickPin`].
    pub pin_id: u32,
    /// Semantic context returned by the active viewer actor.
    pub viewer: ViewerPin,
}

/// Compile-time source location (`file`, 1-indexed `line`, and optional `style` symbol) attached to an X-ray pin.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.element_source")]
pub struct ElementSource {
    /// Source file path recorded by `file!()`.
    pub file: Str,
    /// 1-indexed source line number recorded by `line!()`.
    pub line: u32,
    /// Optional style function symbol applied to this element in `view!`.
    pub style: Option<Str>,
}

/// Associates a [`PickPin::id`] with its compile-time [`ElementSource`] on [`DeskRequested`].
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.pin_source")]
pub struct PinSource {
    /// Identifier of the matching [`PickPin`].
    pub pin_id: u32,
    /// Compile-time source location recorded by `view!`.
    pub source: ElementSource,
}

/// An element the X-ray inspector picked, as its screen laid it out when it was picked.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.inspected_element")]
pub struct InspectedElement {
    /// The screen that lays the element out.
    pub screen: ScreenOf,
    /// The element's key within its screen, the pin's token without its colons: `desk/msg_43`.
    pub key: Str,
    /// The widget the element is, or the part it plays: `UserBubble`, `Button`, `TextInput`.
    pub role: Str,
    /// What the element shows or does, as the inspector describes it.
    pub detail: Str,
    /// The part of the element on screen, in the viewport's logical pixels.
    pub bounds: Rect2,
}

/// A screen pinned on the board, named as the board and the engine name it.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.screen_of")]
pub struct ScreenOf {
    /// Its name on the board (`desk`), when the screen was told it.
    pub name: Option<Str>,
    /// Its actor's kind (`bloomery.desk`).
    pub kind: KindName,
    /// Where its actor stands, as the engine resolves it.
    pub actor: ActorPath,
}

/// One request submitted by a person from Bloomery's `Desk`, recorded in `Journal`.
#[derive(Debug, Clone, PartialEq, Plain, Migrate)]
#[kind(name = "bloomery.desk_requested")]
pub struct DeskRequested {
    /// The desk session the request goes to, which the desk chose and subscribed to before asking.
    pub session: DeskSession,
    /// The prompt prose the person typed into the desk.
    pub text: Str,
    /// The viewport's size in logical pixels, which every coordinate of the markup is in.
    pub viewport: Vec2,
    /// Visual markup strokes drawn over the viewport for this request.
    pub strokes: Vec<Stroke>,
    /// Spatial pins and inspected UI references dropped onto the viewport for this request.
    pub pins: Vec<PickPin>,
    /// Binary media attachments (e.g. screenshots / images) staged in the journal for this request.
    pub media: Vec<MediaRef>,
    /// Optional compile-time source spans keyed by `PickPin::id` for Turn-1 X-ray snippet injection.
    #[migrate(default)]
    pub pin_sources: Vec<PinSource>,
    /// Optional semantic viewer contexts keyed by `PickPin::id` returned by `ProbePin` (ADR-0007).
    #[migrate(default)]
    pub pin_viewers: Vec<PinViewer>,
}

fn count_badge_part(count: usize, singular: &'static str, plural: &'static str) -> Str {
    match count {
        0 => Str::empty(),
        1 => Str::from_static(singular),
        n => text!("{n} {plural}"),
    }
}

/// Formats a compact human-readable badge summarizing attached strokes, pins, and media for the desk UI.
#[must_use]
pub fn format_attachment_badge(strokes: usize, pins: usize, media: usize) -> Str {
    Str::join_non_empty(
        [
            count_badge_part(strokes, "1 stroke", "strokes"),
            count_badge_part(pins, "1 ref", "refs"),
            count_badge_part(media, "1 image", "images"),
        ],
        " · ",
    )
}

/// Formats `requested` into the text prompt handed to the coding agent, appending a compact `[Viewport markup]`
/// summary whenever `pins` or `strokes` are present.
///
/// The prose keeps each pin's short token as the person typed it; the summary expands each token into what it was
/// dropped on: an inspected element's actor path, screen, key, role, and bounds, all in the viewport's logical pixels,
/// which the attached screenshot shows.
#[must_use]
pub fn format_desk_prompt(requested: &DeskRequested) -> Str {
    format_desk_prompt_with_snippets(requested, &[])
}

/// Formats `requested` with optional resolved source snippets keyed by `PickPin::id`.
#[must_use]
pub fn format_desk_prompt_with_snippets(requested: &DeskRequested, snippets: &[(u32, Str)]) -> Str {
    format_markup_prompt(
        &requested.text,
        requested.viewport,
        &requested.strokes,
        &requested.pins,
        &requested.pin_sources,
        &requested.pin_viewers,
        snippets,
    )
}

/// Formats `prose` followed by a `[Viewport markup]` section whenever `pins` or `strokes` are non-empty.
#[must_use]
pub fn format_markup_prompt(
    prose: &Str,
    viewport: Vec2,
    strokes: &[Stroke],
    pins: &[PickPin],
    pin_sources: &[PinSource],
    pin_viewers: &[PinViewer],
    snippets: &[(u32, Str)],
) -> Str {
    if pins.is_empty() && strokes.is_empty() {
        return prose.clone();
    }

    let mut out = String::from(prose.as_str());
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    let _ = write!(out, "[Viewport markup] (logical pixels of a {:.0}x{:.0} viewport)", viewport.x, viewport.y);

    for pin in pins {
        let source = pin_sources.iter().find(|entry| entry.pin_id == pin.id).map(|entry| &entry.source);
        let viewer = pin_viewers.iter().find(|entry| entry.pin_id == pin.id).map(|entry| &entry.viewer);
        let snippet = snippets.iter().find(|(id, _)| *id == pin.id).map(|(_, text)| text.as_str());
        write_pin(&mut out, pin, source, viewer, snippet);
    }
    for stroke in strokes {
        match stroke {
            Stroke::Pen { ink, points } => {
                if let (Some(first), Some(last)) = (points.first(), points.last()) {
                    let (mut min_x, mut min_y, mut max_x, mut max_y) = (first.x, first.y, first.x, first.y);
                    for point in points {
                        min_x = min_x.min(point.x);
                        min_y = min_y.min(point.y);
                        max_x = max_x.max(point.x);
                        max_y = max_y.max(point.y);
                    }
                    let _ = write!(
                        out,
                        "\n- Pen ({}) from ({:.0}, {:.0}) to ({:.0}, {:.0}) bounds ({:.0}, {:.0})..({:.0}, {:.0})",
                        ink_name(*ink),
                        first.x,
                        first.y,
                        last.x,
                        last.y,
                        min_x,
                        min_y,
                        max_x,
                        max_y,
                    );
                }
            }
            Stroke::Arrow { ink, start, end } => {
                let _ = write!(
                    out,
                    "\n- Arrow ({}) from ({:.0}, {:.0}) to ({:.0}, {:.0})",
                    ink_name(*ink),
                    start.x,
                    start.y,
                    end.x,
                    end.y,
                );
            }
            Stroke::Box { ink, start, end } => {
                let min_x = start.x.min(end.x);
                let min_y = start.y.min(end.y);
                let max_x = start.x.max(end.x);
                let max_y = start.y.max(end.y);
                let _ = write!(
                    out,
                    "\n- Box ({}) bounds ({:.0}, {:.0})..({:.0}, {:.0})",
                    ink_name(*ink),
                    min_x,
                    min_y,
                    max_x,
                    max_y,
                );
            }
        }
    }

    text!("{out}")
}

/// Writes `pin` as one item of the markup summary: a spot or the backdrop on one line, an inspected element with
/// what the inspector read of it on the lines beneath.
fn write_pin(
    out: &mut String,
    pin: &PickPin,
    source: Option<&ElementSource>,
    viewer: Option<&ViewerPin>,
    snippet: Option<&str>,
) {
    let label = pin.label.as_str();
    let (x, y) = (pin.at.x, pin.at.y);
    match &pin.target {
        PinTarget::Spot => {
            if let Some(viewer) = viewer {
                let _ = write!(
                    out,
                    "\n- Viewer {label} on {} ({}) at ({x:.0}, {y:.0}): {}",
                    viewer.path.as_str(),
                    viewer.viewer_kind.as_str(),
                    viewer.summary.as_str(),
                );
                for (key, value) in &viewer.fields {
                    let _ = write!(out, "\n  {}: {}", key.as_str(), value.as_str());
                }
            } else {
                let _ = write!(out, "\n- Pin {label} at ({x:.0}, {y:.0})");
            }
        }
        PinTarget::Backdrop => {
            let _ = write!(out, "\n- Backdrop {label} at ({x:.0}, {y:.0}), beyond every laid-out element");
        }
        PinTarget::Element(element) => {
            let ScreenOf { name, kind, actor } = &element.screen;
            let bounds = element.bounds;
            let _ = write!(out, "\n- Element {label}\n  actor: {actor}\n  screen: ");
            if let Some(name) = name {
                let _ = write!(out, "{} ", name.as_str());
            }
            let _ = write!(
                out,
                "({kind})\n  key: {}\n  role: {}\n  detail: {}\n  bounds: ({:.0}, {:.0})..({:.0}, {:.0}), {:.0}x{:.0}\n  \
                 picked at: ({x:.0}, {y:.0})",
                element.key.as_str(),
                element.role.as_str(),
                element.detail.as_str(),
                bounds.min.x,
                bounds.min.y,
                bounds.max.x,
                bounds.max.y,
                bounds.width(),
                bounds.height(),
            );
            if let Some(source) = source {
                let _ = write!(out, "\n  source: {}:{}", source.file.as_str(), source.line);
                if let Some(style) = &source.style {
                    let _ = write!(out, " (style: {})", style.as_str());
                }
            }
            if let Some(code) = snippet {
                let _ = write!(out, "\n{code}");
            }
        }
    }
}

/// Human-readable name for a stroke ink swatch index.
fn ink_name(ink: u8) -> &'static str {
    INK_NAMES.get(usize::from(ink)).copied().unwrap_or("Ink")
}

/// Requests that `DeskReactor` open `session` eagerly on boot so its ACP subprocess can pre-warm before the first turn.
#[derive(Debug, Clone, PartialEq, Eq, Plain, Migrate)]
#[kind(name = "bloomery.desk_prewarm")]
pub struct DeskPrewarm {
    pub session: DeskSession,
}
