//! Typed desk markup and request events shared between `Desk`, [`GenesisView`](crate::GenesisView), and `DeskReactor`.

use aethereal_data::{Plain, Str, text};
use aethereal_math::Vec2;
use aethereal_mobius_llm::MediaRef;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write as _;

/// Prefix shared by every Bloomery desk session identifier (`bloomery-desk-1`, `bloomery-desk-2`, …).
pub const DESK_SESSION_PREFIX: &str = "bloomery-desk-";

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

/// One spatial pin or X-ray inspected element reference attached to a desk request.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.pick_pin")]
pub struct PickPin {
    pub id: u32,
    pub label: Str,
    pub at: Vec2,
}

/// One request submitted by a person from Bloomery's `Desk`, recorded in `Journal`.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.desk_requested")]
pub struct DeskRequested {
    /// The prompt prose the person typed into the desk.
    pub text: Str,
    /// Visual markup strokes drawn over the viewport for this request.
    pub strokes: Vec<Stroke>,
    /// Spatial pins and inspected UI references dropped onto the viewport for this request.
    pub pins: Vec<PickPin>,
    /// Binary media attachments (e.g. screenshots / images) staged in the journal for this request.
    pub media: Vec<MediaRef>,
}

/// Formats a compact human-readable badge summarizing attached strokes, pins, and media for the desk UI.
#[must_use]
pub fn format_attachment_badge(strokes: usize, pins: usize, media: usize) -> Str {
    let mut parts = Vec::new();
    if strokes == 1 {
        parts.push(String::from("1 stroke"));
    } else if strokes > 1 {
        parts.push(format!("{strokes} strokes"));
    }
    if pins == 1 {
        parts.push(String::from("1 ref"));
    } else if pins > 1 {
        parts.push(format!("{pins} refs"));
    }
    if media == 1 {
        parts.push(String::from("1 image"));
    } else if media > 1 {
        parts.push(format!("{media} images"));
    }

    Str::from_owned(parts.join(" · "))
}

/// Formats `requested` into the text prompt handed to the coding agent, appending a compact `[Viewport markup]`
/// summary whenever `pins` or `strokes` are present.
#[must_use]
pub fn format_desk_prompt(requested: &DeskRequested) -> Str {
    if requested.pins.is_empty() && requested.strokes.is_empty() {
        return requested.text.clone();
    }

    let mut out = String::from(requested.text.as_str());
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str("[Viewport markup]");

    for pin in &requested.pins {
        let _ = write!(out, "\n- Pin {} at ({:.0}, {:.0})", pin.label.as_str(), pin.at.x, pin.at.y);
    }
    for stroke in &requested.strokes {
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

/// Human-readable name for a stroke ink swatch index.
fn ink_name(ink: u8) -> &'static str {
    INK_NAMES.get(usize::from(ink)).copied().unwrap_or("Ink")
}
