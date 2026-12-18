//! [`Desk`]: Bloomery Studio v5 workbench. Pinned on `CorkBoard` at `PinLayer::Top`, Direct Mode coordinates a
//! decluttered Studio Sidebar (`368px` Chat Rail with 42px Rail Header placing `[Q]` on the far right seam, single-row
//! 36px Simulation Stage Deck, virtualized Markdown chat thread, Queued Next interrupt/send rows, and flush embedded
//! composer with Model/Effort chip) plus an outward-expanding `320px` Worker & Patch Queue Pane and full-width Stage
//! Well Code Review (`Diff | Live Preview`) & Ephemeral Project Demo Lenses, while Void renders a pure draggable
//! floating card over the live themed GPU Sumi/Washi Void with a quiet top-right Studio capsule.

#![forbid(unsafe_code)]

mod canvas;
mod live;
pub mod marks;
pub mod pins;
mod review;
mod state;
pub mod styles;
pub mod syntax;
mod thinking;
mod thread;
pub mod tool_group;
mod view;
mod xray;

pub use aethereal_bloomery_views::{DeskId, DeskRequested, PickPin, Stroke, format_attachment_badge};
pub use canvas::{DockAnchor, ToolMode};
pub use live::{
    DeskAppend, DeskArtifactRead, DeskHead, DeskLink, DeskQuery, DeskStageMedia, DeskToolCall, DeskWindowClose,
    DeskWindowMode,
};
pub use pins::HeldPin;
pub use state::{Activity, DeskState, Placement, Submission, Visibility};
pub use styles::WorkbenchTheme;
pub use thread::{ChatMessage, ChatRole, Moment, Thread};
pub use tool_group::{Reported, ToolGroup, ToolStatus};
pub use view::DeskNode;
use xray::{DeskDescribeEntry, DeskInspectPixel, XrayRuntime};

use aethereal_actor::{
    Answered, Anywhere, Beginning, Fault, Portability, Portable, TakeOverError, Tick, Turn, Upgrade, Upgrades, actor,
    path,
};
use aethereal_bloomery_acp::{AcpSessions, AcpStreamEvent};
use aethereal_bloomery_journal::{Advanced, Appended, ArtifactRead, Blob, HeadIs, Journal, Ref, Staged};
use aethereal_bloomery_llm::MediaRef;
use aethereal_bloomery_reactor::{Reactors, ViewQueried};
use aethereal_bloomery_stage::{
    MergeStatus, QueuedPatch, StageBus, StageBusCommand, StageHubSnapshot, StageRect, StageState, WorkerJob,
    WorkerPhase,
};
use aethereal_bloomery_tree::Tree;
use aethereal_bloomery_views::PinTarget;
use aethereal_data::{Bound, Ephemeral, Plain, text};
use aethereal_lattice::icons::Icon;
use aethereal_math::Vec2;
use aethereal_render::frame::Frame;
use aethereal_render::inspect::{EntryDescribed, Inspected};
use aethereal_render::pass::Interface;
use aethereal_render::text::{Colour, Run};
use aethereal_tools::{Called, Sheets, Tools};
use aethereal_ui::First;
use aethereal_ui::markdown::{Blocks, Document, Images, Prose};
use aethereal_ui::pixels::Pixels;
use aethereal_ui::prelude::*;
use aethereal_window::{
    CloseWindow, Closed, DragResize, DragWindow, Event as WindowEvent, MinimizeWindow, Mode, ModeSet, ResizeDirection,
    SetMode, Subscribe as WindowSubscribe, Window, WindowId, Windows,
};
use core::fmt::Write as _;
use core::mem;
use core::time::Duration;

/// Bit tag encoding a pin chip id inside [`AttachmentChipItem::id`].
const PIN_CHIP_TAG: u64 = 1 << 48;
/// Bit tag encoding a stroke chip index inside [`AttachmentChipItem::id`].
const STROKE_CHIP_TAG: u64 = 2 << 48;
/// Bit tag encoding a recorded frame sequence chip id inside [`AttachmentChipItem::id`].
const REC_CHIP_TAG: u64 = 3 << 48;
/// Mask extracting the payload value beneath a chip tag.
const CHIP_PAYLOAD_MASK: u64 = (1 << 48) - 1;

/// Which horizontal edge anchors the Studio Dock (and Play-mode edge pull-tab).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.rail_side")]
pub enum RailSide {
    /// Studio Dock anchored along the right edge (default).
    #[default]
    Right,
    /// Studio Dock anchored along the left edge.
    Left,
}

impl RailSide {
    /// Returns the opposite rail side.
    #[must_use]
    pub const fn flipped(self) -> Self {
        match self {
            Self::Right => Self::Left,
            Self::Left => Self::Right,
        }
    }
}

/// Reasoning effort level cycled by the inline Model / Effort chip in the composer toolbar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.desk.effort_level")]
pub enum EffortLevel {
    Low,
    Med,
    #[default]
    High,
}

impl EffortLevel {
    /// Advances to the next effort level (`Low -> Med -> High -> Low`).
    #[must_use]
    pub const fn cycled(self) -> Self {
        match self {
            Self::Low => Self::Med,
            Self::Med => Self::High,
            Self::High => Self::Low,
        }
    }

    /// Compact display label rendered inside the inline composer chip.
    #[must_use]
    pub const fn chip_label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Med => "Med",
            Self::High => "High",
        }
    }

    /// ACP `thought_level` config value sent when the user explicitly selects this effort level.
    #[must_use]
    pub const fn thought_level_value(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Med => "medium",
            Self::High => "high",
        }
    }
}

/// Active Stage Well lens: the live game (default), a full-width patch Code Review (`Diff | Live Preview`),
/// or an ephemeral project-attached Demo / Tool lens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.desk.stage_lens")]
pub enum StageLens {
    /// Live game / stage fills 100% of the Stage Well.
    #[default]
    Game,
    /// Full-width Stage Well Code Review for `patch_id`, toggled between `Diff` (`false`) and `Live Preview` (`true`).
    Review { patch_id: u64, live_preview: bool },
    /// Temporary project-attached interactive demo / tuner lens sharing Main's conversation.
    Demo { id: u64 },
}

/// One temporary demonstration or interactive tool lens attached to a specific project stage.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.ephemeral_demo_lens")]
pub struct EphemeralDemoLens {
    pub id: u64,
    pub stage: Str,
    pub title: Str,
    pub subtitle: Str,
    pub param_a_label: Str,
    pub param_a_value: i32,
    pub param_a_min: i32,
    pub param_a_max: i32,
    pub param_b_label: Str,
    pub param_b_value: i32,
    pub param_b_min: i32,
    pub param_b_max: i32,
}

/// Semantic kind of one unified diff line inside the full-width Stage Well Code Review surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLineKind {
    Context,
    Added,
    Removed,
    Hunk,
}

/// Active content tab inside the generalized right-side Studio Drawer (`:desk/queue_drawer:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.desk.drawer_tab")]
pub enum DrawerTab {
    /// Background workers & queued patches.
    #[default]
    Queue,
    /// Inline patch review with Sabi cost/attention metrics and unified diff.
    Review,
    /// Live workspace source tree & file viewer.
    Files,
}

/// One directory or file entry displayed inside the generalized Drawer File Viewer.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.file_entry")]
pub struct FileEntry {
    pub index: u64,
    pub name: Str,
    pub kind_label: Str,
    pub is_dir: bool,
    pub tree: Option<Ref<Tree>>,
    pub blob: Option<Ref<Blob>>,
}

/// View projection for one numbered line of an open file in the Drawer File Viewer.
#[derive(Debug, Clone, PartialEq)]
pub struct FileLineItem {
    pub number: u64,
    pub gutter: Str,
    pub text: Str,
    pub runs: Vec<Run>,
}

/// View projection for one monospace diff line inside the Stage Well Code Review viewer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLineItem {
    pub number: u64,
    pub gutter: Str,
    pub text: Str,
    pub kind: DiffLineKind,
}

/// View projection for one ephemeral demo lens tab inside the contextual 32px Lens Strip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DemoLensTabItem {
    pub id: u64,
    pub label: Str,
    pub active: bool,
}

/// View projection for one selectable stage row inside the compact auto-sized Stage Selector dropdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageMenuItem {
    pub index: u64,
    pub id: Str,
    pub title: Str,
    pub active: bool,
    pub has_activity: bool,
    pub meta: Str,
    pub has_meta: bool,
}

/// View projection for one stacked tool-call step row inside a Queue Pane worker card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerStepItem {
    pub place: u64,
    pub label: Str,
    pub status: ToolStatus,
    pub word: Str,
}

/// View projection for one in-flight background worker card inside the Queue Pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerItem {
    pub id: u64,
    pub stage: Str,
    pub intent: Str,
    pub phase: WorkerPhase,
    pub steps_title: Str,
    pub steps: Vec<WorkerStepItem>,
    pub stream_preview: Str,
    pub has_stream_preview: bool,
    pub elapsed_label: Str,
    pub expanded: bool,
}

/// View projection for one queued patch card inside the Queue Pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchItem {
    pub id: u64,
    pub stage: Str,
    pub title: Str,
    pub summary: Str,
    pub branch: Str,
    pub files_touched: Str,
    pub clean: bool,
    pub merge_label: Str,
    pub reviewing: bool,
    pub review_label: Str,
    pub expanded: bool,
}

/// One captured frame entry inside an interactive step-recording session.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.recorded_frame")]
pub struct RecordedFrame {
    pub frame_index: u32,
    pub tick: u64,
    pub stage: Str,
    pub trigger: Str,
    pub summary: Str,
    pub stroke_count: u32,
    pub pin_labels: Vec<Str>,
    pub media: Option<MediaRef>,
}

/// Active interactive step-recording session while `Rec` is toggled on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.recording_session")]
pub struct RecordingSession {
    pub active: bool,
    pub id: u64,
    pub stage: Str,
    pub frames: Vec<RecordedFrame>,
}

/// One completed step-recording sequence attached as a dismissible `Rec Nf [x]` chip on the composer.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.recorded_sequence")]
pub struct RecordedSequence {
    pub id: u64,
    pub stage: Str,
    pub frames: Vec<RecordedFrame>,
}

/// One individual dismissible attachment chip displayed above the composer with rich hover preview details.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentChipItem {
    pub id: u64,
    pub icon: Icon,
    pub label: Str,
    pub title: Str,
    pub detail: Str,
}

/// One outbound user prompt queued while an active agent turn is running.
#[derive(Debug, Clone, PartialEq, Plain)]
#[kind(name = "bloomery.desk.queued_message")]
pub struct QueuedMessage {
    pub id: u64,
    pub text: Str,
    pub attachments: Str,
    pub strokes: Vec<Stroke>,
    pub pins: Vec<PickPin>,
    pub media: Vec<MediaRef>,
}

/// View projection for one numbered outbound queued message row displayed directly below chat bubbles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedMessageItem {
    pub id: u64,
    pub ordinal: Str,
    pub body: Str,
}

/// One pulsing dot in the compact thinking row, with its opacity modulated by the elapsed clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThinkingDot {
    pub place: u64,
    pub colour: Colour,
}

/// One row of an open tool group: a human-readable label, its status, and the raw call + input for its tooltip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallItem {
    pub place: u64,
    pub label: Str,
    pub status: ToolStatus,
    pub word: Str,
    pub raw: Str,
    pub input: Str,
    pub has_input: bool,
}

/// View projection of one message in the chat scroll column.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::struct_excessive_bools, reason = "independent view-model flags for declarative markup")]
pub struct ChatItem {
    pub id: u64,
    pub is_user: bool,
    pub is_partner: bool,
    pub swirling: bool,
    pub text: Rope,
    pub blocks: Blocks,
    pub attachments: Str,
    pub has_attachments: bool,
    pub time_ago: Str,
    pub exact_time: Str,
    pub is_prose: bool,
    pub is_tools: bool,
    pub is_note: bool,
    pub tools_open: bool,
    pub tools_title: Str,
    pub calls: Vec<ToolCallItem>,
}

/// Formats a compact human-readable relative age (`just now`, `14s ago`, `3m ago`, `2h ago`, `1d ago`).
fn format_time_ago(sent_seconds: u64, now_seconds: u64) -> Str {
    if sent_seconds == 0 || now_seconds == 0 {
        return text!("just now");
    }
    let diff = now_seconds.saturating_sub(sent_seconds);
    if diff < 10 {
        text!("just now")
    } else if diff < 60 {
        text!("{diff}s ago")
    } else if diff < 3600 {
        text!("{}m ago", diff / 60)
    } else if diff < 86_400 {
        text!("{}h ago", diff / 3600)
    } else {
        text!("{}d ago", diff / 86_400)
    }
}

/// Formats a Unix timestamp in seconds as `YYYY-MM-DD HH:MM:SS UTC` using Howard Hinnant's civil-from-days algorithm.
#[allow(
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    reason = "civil calendar arithmetic on Unix timestamps in seconds"
)]
fn format_exact_utc(seconds: u64) -> Str {
    if seconds == 0 {
        return text!("Just now");
    }
    let days = (seconds / 86_400) as i64;
    let rem = seconds % 86_400;
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;

    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 {
        mp + 3
    } else {
        mp - 9
    };
    let year = y + i64::from(m <= 2);

    text!("{year:04}-{m:02}-{d:02} {hour:02}:{min:02}:{sec:02} UTC")
}

/// Short human-readable stage title for an id (`pong` -> `Pong`, `sandbox` -> `Particle Sandbox`).
fn stage_display_name(stage_id: &str, stages: &[StageState]) -> String {
    if let Some(found) = stages.iter().find(|item| item.id.as_str() == stage_id)
        && !found.title.is_empty()
    {
        return String::from(found.title.as_str());
    }
    match stage_id {
        "pong" => String::from("Pong"),
        "sandbox" => String::from("Particle Sandbox"),
        other => String::from(other),
    }
}

/// Truncates a label cleanly to `max_chars` with an ellipsis so chips never bulge past their slot.
fn clamp_chip_label(raw: &str, max_chars: usize) -> Str {
    if raw.chars().count() <= max_chars {
        return Str::copy_str(raw);
    }
    let mut clipped: String = raw.chars().take(max_chars.saturating_sub(1)).collect();
    clipped.push('…');
    Str::from_owned(clipped)
}

/// Removes `token` from `draft` cleanly while collapsing redundant spaces around the removed token.
fn strip_token_from_draft(draft: &str, token: &str) -> String {
    if token.is_empty() || !draft.contains(token) {
        return String::from(draft);
    }
    let replaced = draft.replace(token, "");
    let mut out = String::with_capacity(replaced.len());
    let mut prev_space = false;
    for ch in replaced.chars() {
        if ch == ' ' {
            if !prev_space && !out.is_empty() {
                out.push(' ');
            }
            prev_space = true;
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim_end_matches(' ').to_string()
}

/// Human-readable ink name matching [`canvas::INKS`].
const fn ink_name(ink: u8) -> &'static str {
    match ink {
        0 => "Sakura Rose",
        1 => "Hanko Plum",
        2 => "Garden Lichen",
        _ => "Forge Amber",
    }
}

/// Formats rich hover preview `(title, detail)` metadata for one spatial or element pin chip.
fn pin_chip_preview(held: &HeldPin) -> (Str, Str) {
    match &held.pin.target {
        PinTarget::Element(element) => {
            let title = text!("{} · {}", element.key, element.screen.actor);
            let detail = element.detail.clone();
            (title, detail)
        }
        PinTarget::Spot => {
            (held.pin.label.clone(), text!("Spatial pin at ({:.0}, {:.0})px", held.pin.at.x, held.pin.at.y))
        }
        PinTarget::Backdrop => {
            (held.pin.label.clone(), text!("Backdrop reference at ({:.0}, {:.0})px", held.pin.at.x, held.pin.at.y))
        }
    }
}

/// Formats rich hover preview `(title, detail)` metadata for one markup stroke chip.
fn stroke_chip_preview(index: usize, stroke: &Stroke) -> (Str, Str) {
    match stroke {
        Stroke::Pen { ink, points } => {
            let (mut min_x, mut min_y, mut max_x, mut max_y) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for pt in points {
                min_x = min_x.min(pt.x);
                min_y = min_y.min(pt.y);
                max_x = max_x.max(pt.x);
                max_y = max_y.max(pt.y);
            }
            let (w, h) = if points.is_empty() {
                (0.0, 0.0)
            } else {
                ((max_x - min_x).max(1.0), (max_y - min_y).max(1.0))
            };
            let title = text!("Pen #{} · {}", index + 1, ink_name(*ink));
            let detail = text!("{} pts · bounds {:.0}×{:.0}px", points.len(), w, h);
            (title, detail)
        }
        Stroke::Arrow { ink, start, end } => {
            let title = text!("Arrow #{} · {}", index + 1, ink_name(*ink));
            let detail = text!("({:.0}, {:.0}) -> ({:.0}, {:.0})px", start.x, start.y, end.x, end.y);
            (title, detail)
        }
        Stroke::Box { ink, start, end } => {
            let width = (end.x - start.x).abs().max(1.0);
            let height = (end.y - start.y).abs().max(1.0);
            let title = text!("Box #{} · {}", index + 1, ink_name(*ink));
            let detail =
                text!("{:.0}×{:.0}px at ({:.0}, {:.0})", width, height, start.x.min(end.x), start.y.min(end.y));
            (title, detail)
        }
    }
}

/// Formats rich hover preview `(title, detail)` metadata for one recorded step-sequence chip.
fn recording_chip_preview(seq: &RecordedSequence) -> (Str, Str) {
    let count = seq.frames.len();
    let first_tick = seq.frames.first().map_or(0, |frame| frame.tick);
    let last_tick = seq.frames.last().map_or(first_tick, |frame| frame.tick);
    let max_strokes = seq.frames.iter().map(|frame| frame.stroke_count).max().unwrap_or(0);
    let max_pins = seq.frames.iter().map(|frame| frame.pin_labels.len()).max().unwrap_or(0);
    let title = text!("Recording #{} · {}", seq.id, seq.stage);
    let detail = text!("{count} frames · T:{first_tick}..T:{last_tick} · {max_strokes} strokes, {max_pins} pins");
    (title, detail)
}

/// Builds a tailored ephemeral project demo lens for `stage_id` without creating a separate project stage.
fn build_demo_lens(id: u64, stage_id: &str, stage_title: &str) -> EphemeralDemoLens {
    match stage_id {
        "pong" => EphemeralDemoLens {
            id,
            stage: Str::from_static("pong"),
            title: Str::from_static("Ball Trail & Bounce Tuner"),
            subtitle: Str::from_static(
                "Ephemeral project lens attached to Pong — tune feel live, then apply parameters through Main.",
            ),
            param_a_label: Str::from_static("Trail Length (frames)"),
            param_a_value: 8,
            param_a_min: 2,
            param_a_max: 24,
            param_b_label: Str::from_static("Paddle Spin Boost (%)"),
            param_b_value: 14,
            param_b_min: 0,
            param_b_max: 40,
        },
        "sandbox" => EphemeralDemoLens {
            id,
            stage: Str::from_static("sandbox"),
            title: Str::from_static("Gravity Curve Preview"),
            subtitle: Str::from_static(
                "Ephemeral project lens attached to Particle Sandbox — test gravity & burst presets before applying.",
            ),
            param_a_label: Str::from_static("Gravity Scale (%)"),
            param_a_value: 100,
            param_a_min: 10,
            param_a_max: 220,
            param_b_label: Str::from_static("Burst Count"),
            param_b_value: 16,
            param_b_min: 4,
            param_b_max: 48,
        },
        other => EphemeralDemoLens {
            id,
            stage: Str::copy_str(other),
            title: Str::from_static("Interactive Tool Preview"),
            subtitle: text!(
                "Ephemeral project lens attached to {stage_title} — shares Main's conversation without creating a separate stage."
            ),
            param_a_label: Str::from_static("Preview Scale (%)"),
            param_a_value: 100,
            param_a_min: 50,
            param_a_max: 200,
            param_b_label: Str::from_static("Simulation Tempo (%)"),
            param_b_value: 100,
            param_b_min: 25,
            param_b_max: 200,
        },
    }
}

/// Classifies one unified diff line for restrained syntax tinting.
fn classify_diff_line(line: &str) -> DiffLineKind {
    if line.starts_with("@@") || line.starts_with("--- ") || line.starts_with("+++ ") {
        DiffLineKind::Hunk
    } else if line.starts_with('+') {
        DiffLineKind::Added
    } else if line.starts_with('-') {
        DiffLineKind::Removed
    } else {
        DiffLineKind::Context
    }
}

/// Concise worker lifecycle phase label.
const fn worker_phase_label(phase: WorkerPhase) -> &'static str {
    match phase {
        WorkerPhase::Editing => "Editing",
        WorkerPhase::Compiling => "Compiling",
        WorkerPhase::Verifying => "Verifying",
        WorkerPhase::Done => "Done",
        WorkerPhase::Failed => "Failed",
    }
}

/// Formats a compact queue activity count (`2w · 2r`, `1 work`, `2 ready`, or empty).
fn format_activity_counts(worker_count: usize, patch_count: usize) -> Str {
    match (worker_count, patch_count) {
        (0, 0) => Str::empty(),
        (workers, 0) => text!("{workers} work"),
        (0, patches) => text!("{patches} ready"),
        (workers, patches) => text!("{workers}w · {patches}r"),
    }
}

/// Formats stacked tool-step rows for one worker card using Bloomery's `ToolStatus` semantics.
fn worker_step_items(job: &WorkerJob) -> Vec<WorkerStepItem> {
    let source_steps: Vec<Str> = if job.recent_steps.is_empty() && !job.detail.is_empty() {
        vec![job.detail.clone()]
    } else {
        job.recent_steps.clone()
    };
    let last_index = source_steps.len().saturating_sub(1);
    source_steps
        .into_iter()
        .enumerate()
        .map(|(index, label)| {
            let status = if index < last_index {
                ToolStatus::Done
            } else {
                match job.phase {
                    WorkerPhase::Done => ToolStatus::Done,
                    WorkerPhase::Failed => ToolStatus::Failed,
                    WorkerPhase::Editing | WorkerPhase::Compiling | WorkerPhase::Verifying => ToolStatus::Running,
                }
            };
            WorkerStepItem { place: index as u64, label, status, word: Str::from_static(status.word()) }
        })
        .collect()
}

/// The rows of an open tool group's calls; `tool_name` clips them pixel-accurately with `Flow::MiddleEllipsis`.
fn tool_call_items(group: &ToolGroup) -> Vec<ToolCallItem> {
    (0..)
        .zip(group.calls())
        .map(|(place, call)| {
            let word = call.status().word();
            ToolCallItem {
                place,
                label: call.label(),
                status: call.status(),
                word: Str::from_static(word),
                raw: text!("{} · {word}", call.raw()),
                input: call.input().clone(),
                has_input: !call.input().is_empty(),
            }
        })
        .collect()
}

/// Fast, unobtrusive tooltip hover delay.
const TIP_DELAY_MILLIS: Duration = Duration::from_millis(320);

/// Cached derived view payloads for the Files and Review drawer tabs so continuous resize frames never re-parse
/// Markdown documents, re-run syntax highlighting, or re-parse patch diffs.
#[derive(Debug, Default)]
struct DrawerViewCache {
    file_markdown_blocks: Blocks,
    file_line_items: Vec<FileLineItem>,
    review_markdown_blocks: Blocks,
    review_collapsible_rows: Vec<review::ReviewDiffRow>,
}

/// Ephemeral in-flight guard that coalesces bursts of `Journal::Advanced` notifications into at most one
/// concurrent `GenesisView` query so heavy tool/build bursts do not flood synchronous view runners.
#[derive(Debug, Default)]
struct RuntimeSync {
    genesis_in_flight: bool,
    genesis_dirty: bool,
}

/// Bloomery Studio v5 workbench actor.
#[derive(Bound, Portability)]
#[kind(name = "bloomery.desk")]
#[allow(clippy::struct_excessive_bools, reason = "independent workspace toggle flags on the Desk actor")]
pub struct Desk {
    pub ui: Screen,
    pub theme: WorkbenchTheme,
    pub rail_side: RailSide,
    pub stage_menu_open: bool,
    pub prefs_menu_open: bool,
    effort_menu_open: bool,
    add_project_menu_open: bool,
    add_lens_menu_open: bool,
    pub queue_open: bool,
    pub drawer_tab: DrawerTab,
    pub drawer_expanded: bool,
    drawer_width: f32,
    sidebar_width: f32,
    pub ui_scale_percent: u16,
    collapsed_review_files: Vec<Str>,
    pending_step_frames: u32,
    pending_step_stage: Option<Str>,
    file_branch: Str,
    file_dir_stack: Vec<(Str, Ref<Tree>)>,
    file_entries: Vec<FileEntry>,
    file_open_path: Option<Str>,
    file_open_lines: Vec<Str>,
    file_markdown_rendered: bool,
    file_status: Str,
    pub effort: EffortLevel,
    pub anchor: DockAnchor,
    open_review_patch_id: Option<u64>,
    pub open_demo_lenses: Vec<EphemeralDemoLens>,
    closed_demo_lenses: Vec<EphemeralDemoLens>,
    next_demo_lens_id: u64,
    pub active_lens: StageLens,
    pub expanded_worker_id: Option<u64>,
    expanded_patch_id: Option<u64>,
    stage_rect_synced: bool,
    last_stage_rect: Option<StageRect>,
    pub state: DeskState,
    pub now_nanos: u64,
    wall_now_secs: u64,
    pub tool: ToolMode,
    ink: u8,
    strokes: Vec<Stroke>,
    undone_strokes: Vec<Stroke>,
    preview: Option<Stroke>,
    pub pins: Vec<HeldPin>,
    pub recording: RecordingSession,
    recordings: Vec<RecordedSequence>,
    next_recording_id: u64,
    pinned_as: Option<Str>,
    next_pin: u32,
    pub sent_attachments: Str,
    markdown_raw: bool,
    pub thread: Thread,
    draft_doc: Document,
    chat_open: bool,
    drag_pos: Option<Vec2>,
    drag_target: Option<DockAnchor>,
    drawer_cache: Ephemeral<DrawerViewCache>,
    runtime_sync: Ephemeral<RuntimeSync>,
    xray: Ephemeral<XrayRuntime>,
    void_drawer_pos: Option<Vec2>,
    void_drawer_drag_offset: Option<Vec2>,
    pub window: Option<WindowId>,
    window_mode: Mode,
    window_focused: bool,
    pub id: DeskId,
    link: DeskLink,
    pub stage_hub: StageHubSnapshot,
    pub queued_messages: Vec<QueuedMessage>,
    next_queued_message_id: u64,
}

impl Desk {
    /// What it shows and holds.
    #[must_use]
    pub const fn state(&self) -> &DeskState {
        &self.state
    }

    /// Active opaque chrome palette (`Sumi` Dark or `Washi` Light).
    #[must_use]
    pub const fn theme(&self) -> WorkbenchTheme {
        self.theme
    }

    /// Active Studio Dock anchor edge (`Right` or `Left`).
    #[must_use]
    pub const fn rail_side(&self) -> RailSide {
        self.rail_side
    }

    /// Active reasoning effort level shown on the inline composer chip.
    #[must_use]
    pub const fn effort(&self) -> EffortLevel {
        self.effort
    }

    /// Active Void floating card snap anchor.
    #[must_use]
    pub const fn anchor(&self) -> DockAnchor {
        self.anchor
    }

    /// Active Stage Well lens (`Game`, `Review`, or `Demo`).
    #[must_use]
    pub const fn active_lens(&self) -> StageLens {
        self.active_lens
    }

    /// Ephemeral project demo lenses currently open across stages.
    #[must_use]
    pub fn open_demo_lenses(&self) -> &[EphemeralDemoLens] {
        &self.open_demo_lenses
    }

    /// Whether the anchored Stage Selector dropdown is open.
    #[must_use]
    pub const fn stage_menu_open(&self) -> bool {
        self.stage_menu_open
    }

    /// Whether the Workspace Preferences popover (`Theme` + `Dock Side`) is open.
    #[must_use]
    pub const fn prefs_menu_open(&self) -> bool {
        self.prefs_menu_open
    }

    /// Whether any click-outside-dismissable popover is open.
    #[must_use]
    pub const fn any_popover_open(&self) -> bool {
        self.stage_menu_open
            || self.prefs_menu_open
            || self.effort_menu_open
            || self.add_project_menu_open
            || self.add_lens_menu_open
    }

    /// Whether the horizontally expanded Worker & Patch Queue side pane is open.
    #[must_use]
    pub fn queue_open(&self) -> bool {
        self.queue_open && self.state.visibility() == Visibility::Open
    }

    /// Latest multi-stage and worker/patch queue snapshot received from [`StageBus`].
    #[must_use]
    pub const fn stage_hub(&self) -> &StageHubSnapshot {
        &self.stage_hub
    }

    /// Whether an agent turn is currently running.
    #[must_use]
    pub const fn is_waiting(&self) -> bool {
        self.state.waits()
    }

    /// Whether an interactive Start/Stop step-recording session is currently active.
    #[must_use]
    pub const fn is_recording(&self) -> bool {
        self.recording.active
    }

    /// Number of step/annotation frames captured so far in the active recording session.
    #[must_use]
    pub fn recording_frame_count(&self) -> usize {
        self.recording.frames.len()
    }

    /// Completed interactive step-recording sequences currently attached as `Rec Nf` chips.
    #[must_use]
    pub fn recorded_sequences(&self) -> &[RecordedSequence] {
        &self.recordings
    }

    /// Outbound user messages queued to auto-dispatch once the current turn settles.
    #[must_use]
    pub fn queued_messages(&self) -> &[QueuedMessage] {
        &self.queued_messages
    }

    /// Active horizontal width of the docked Studio Chat Rail (minimum `SIDEBAR_WIDTH_PIXELS`).
    #[must_use]
    pub fn sidebar_width_pixels(&self) -> f32 {
        let drawer_w = if self.queue_open() {
            self.desired_drawer_width_pixels()
        } else {
            0.0
        };
        let max_rail = (self.viewport_width_pixels() - drawer_w - 240.0).max(styles::SIDEBAR_WIDTH_PIXELS);
        self.sidebar_width.clamp(styles::SIDEBAR_WIDTH_PIXELS, max_rail)
    }

    fn desired_drawer_width_pixels(&self) -> f32 {
        self.drawer_width.max(260.0)
    }

    /// Active UI scale percentage (`100`, `115`, or `130`).
    #[must_use]
    pub const fn ui_scale_percent(&self) -> u16 {
        self.ui_scale_percent
    }

    /// Combined logical width of the Studio Dock (`sidebar_width` plus the generalized Drawer when open).
    #[must_use]
    pub fn dock_width_pixels(&self) -> f32 {
        let rail = self.sidebar_width_pixels();
        if self.queue_open() {
            let max_allowed = (self.viewport_width_pixels() - 240.0).max(rail);
            (rail + self.desired_drawer_width_pixels()).min(max_allowed)
        } else {
            rail
        }
    }

    /// Logical width allocated to the outward-expanding generalized Studio Drawer (resizable, default `320px`).
    #[must_use]
    pub fn queue_pane_width_pixels(&self) -> f32 {
        if self.is_on_void() {
            let max_void = (self.viewport_width_pixels() - 28.0).max(styles::QUEUE_PANE_WIDTH_PIXELS);
            self.desired_drawer_width_pixels().min(max_void)
        } else {
            let rail = self.sidebar_width_pixels();
            (self.dock_width_pixels() - rail).max(200.0)
        }
    }

    /// Always-on 32px Manila Folder Stage Lens Strip on every project stage (hidden only on Void).
    #[must_use]
    pub fn show_stage_lens_strip(&self) -> bool {
        !self.is_on_void()
    }

    /// Logical pixel height of the unified Studio Titlebar (`36px` windowed/maximized, `0px` fullscreen).
    #[must_use]
    pub const fn titlebar_height_pixels(&self) -> f32 {
        if matches!(self.window_mode, Mode::Fullscreen) {
            0.0
        } else {
            styles::TITLEBAR_HEIGHT_PIXELS
        }
    }

    /// Whether the custom Studio Titlebar is visible (hidden in Fullscreen mode).
    #[must_use]
    pub const fn show_titlebar(&self) -> bool {
        !matches!(self.window_mode, Mode::Fullscreen)
    }

    /// Whether the invisible borderless outer resize hit strips and crisp 1px rim are active.
    #[must_use]
    pub const fn show_window_resize_edges(&self) -> bool {
        matches!(self.window_mode, Mode::Windowed)
    }

    /// Computes the stage well rect in Desk UI logical pixels (used by Desk's own overlays and lens strip).
    #[must_use]
    pub fn stage_well_rect_ui(&self) -> Option<StageRect> {
        if self.is_on_void() {
            return None;
        }
        let viewport_width = self.viewport_width_pixels();
        let viewport_height = self.viewport_height_pixels();
        let titlebar_h = self.titlebar_height_pixels();
        if self.state.visibility() == Visibility::Minimized {
            if titlebar_h > 0.0 {
                return Some(StageRect {
                    x: 0.0,
                    y: titlebar_h,
                    width: viewport_width,
                    height: (viewport_height - titlebar_h).max(200.0),
                });
            }
            return None;
        }
        let pad = styles::STAGE_WELL_PADDING;
        let top = titlebar_h
            + if self.show_stage_lens_strip() {
                styles::STAGE_LENS_STRIP_HEIGHT_PIXELS
            } else {
                pad
            };
        let dock_width = self.dock_width_pixels();
        let stage_width = pad.mul_add(-2.0, viewport_width - dock_width).max(200.0);
        let stage_height = (viewport_height - top - pad).max(200.0);
        let x = match self.rail_side {
            RailSide::Right => pad,
            RailSide::Left => dock_width + pad,
        };
        Some(StageRect { x, y: top, width: stage_width, height: stage_height })
    }

    /// Computes the window-logical [`StageRect`] to send to [`StageBus`] (scaling by `ui_scale` so the embedded game
    /// aligns seamlessly against the scaled Desk chrome).
    #[must_use]
    pub fn computed_stage_rect(&self) -> Option<StageRect> {
        let rect = self.stage_well_rect_ui()?;
        let ui_scale = self.ui.ui_scale();
        Some(StageRect {
            x: rect.x * ui_scale,
            y: rect.y * ui_scale,
            width: rect.width * ui_scale,
            height: rect.height * ui_scale,
        })
    }

    fn viewport_width_pixels(&self) -> f32 {
        let width = self.ui.logical_size().x;
        if width > 100.0 {
            width
        } else {
            1280.0
        }
    }

    fn viewport_height_pixels(&self) -> f32 {
        let height = self.ui.logical_size().y;
        if height > 100.0 {
            height
        } else {
            720.0
        }
    }

    fn is_left_rail(&self) -> bool {
        self.rail_side == RailSide::Left
    }

    fn is_right_rail(&self) -> bool {
        self.rail_side == RailSide::Right
    }

    fn is_sumi(&self) -> bool {
        self.theme == WorkbenchTheme::Sumi
    }

    fn is_obsidian(&self) -> bool {
        self.theme == WorkbenchTheme::Obsidian
    }

    fn is_kuro(&self) -> bool {
        self.theme == WorkbenchTheme::Kuro
    }

    fn is_washi(&self) -> bool {
        self.theme == WorkbenchTheme::Washi
    }

    fn is_ui_scale_100(&self) -> bool {
        self.ui_scale_percent == 100
    }

    fn is_ui_scale_115(&self) -> bool {
        self.ui_scale_percent == 115
    }

    fn is_ui_scale_130(&self) -> bool {
        self.ui_scale_percent == 130
    }

    fn show_left_rail_rim(&self) -> bool {
        !self.is_on_void() && self.rail_side == RailSide::Right
    }

    fn show_right_rail_rim(&self) -> bool {
        !self.is_on_void() && self.rail_side == RailSide::Left
    }

    fn queue_pane_top_pixels(&self) -> f32 {
        if self.is_on_void() {
            let max_top = (self.viewport_height_pixels() - self.void_drawer_height_pixels() - 48.0).max(12.0);
            self.void_drawer_pos.map_or(12.0, |pos| pos.y.clamp(8.0, max_top))
        } else {
            0.0
        }
    }

    fn void_drawer_height_pixels(&self) -> f32 {
        let max_h = (self.viewport_height_pixels() - 84.0).clamp(220.0, 600.0);
        if self.is_drawer_queue() && !self.has_active_workers() && !self.has_ready_patches() {
            220.0_f32.min(max_h)
        } else {
            540.0_f32.min(max_h)
        }
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn reload_icon(&self) -> SvgSource {
        marks::reload()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    const fn close_hover_bg(&self) -> Colour {
        // Deep crimson (#941b22 in sRGB, converted to linear RGB) so the white × keeps crisp contrast on hover.
        Colour::opaque(0.296, 0.011, 0.016)
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    const fn close_press_bg(&self) -> Colour {
        // Darker pressed crimson (#76141a in sRGB, converted to linear RGB).
        Colour::opaque(0.181, 0.007, 0.010)
    }

    const fn effort_menu_open(&self) -> bool {
        self.effort_menu_open
    }

    const fn add_project_menu_open(&self) -> bool {
        self.add_project_menu_open
    }

    const fn add_lens_menu_open(&self) -> bool {
        self.add_lens_menu_open
    }

    fn effort_is_high(&self) -> bool {
        self.effort == EffortLevel::High
    }

    fn effort_is_med(&self) -> bool {
        self.effort == EffortLevel::Med
    }

    fn effort_is_low(&self) -> bool {
        self.effort == EffortLevel::Low
    }

    fn effort_popover_left_pixels(&self) -> f32 {
        self.ui.laid(&DeskNode::EffortBtn.path()).map_or_else(
            || (self.viewport_width_pixels() - 240.0).max(10.0),
            |laid| {
                let max_left = (self.viewport_width_pixels() - 220.0).max(10.0);
                (laid.rect.min.x / laid.scale.max(0.001)).clamp(10.0, max_left)
            },
        )
    }

    fn effort_popover_top_pixels(&self) -> f32 {
        let popover_height = self
            .ui
            .laid(&DeskNode::EffortPopover.path())
            .map(|laid| laid.rect.height() / laid.scale.max(0.001))
            .filter(|height| *height > 40.0)
            .unwrap_or(132.0);
        self.ui.laid(&DeskNode::EffortBtn.path()).map_or_else(
            || (self.viewport_height_pixels() - popover_height - 46.0).max(42.0),
            |laid| ((laid.rect.min.y / laid.scale.max(0.001)) - popover_height - 6.0).max(42.0),
        )
    }

    fn add_project_dropdown_left_pixels(&self) -> f32 {
        self.ui.laid(&DeskNode::TitlebarNewStageBtn.path()).map_or(160.0, |laid| {
            let max_left = (self.viewport_width_pixels() - 250.0).max(10.0);
            (laid.rect.min.x / laid.scale.max(0.001)).clamp(10.0, max_left)
        })
    }

    fn add_lens_dropdown_left_pixels(&self) -> f32 {
        self.ui.laid(&DeskNode::LensNewDemoBtn.path()).map_or(120.0, |laid| {
            let max_left = (self.viewport_width_pixels() - 250.0).max(10.0);
            (laid.rect.min.x / laid.scale.max(0.001)).clamp(10.0, max_left)
        })
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn add_lens_dropdown_top_pixels(&self) -> f32 {
        styles::TITLEBAR_HEIGHT_PIXELS + styles::STAGE_LENS_STRIP_HEIGHT_PIXELS + 4.0
    }

    fn closed_project_menu_items(&self) -> Vec<StageMenuItem> {
        let active = self.active_stage_id();
        self.stage_menu_items().into_iter().filter(|item| active != Some(item.id.as_str())).collect()
    }

    fn has_closed_project_menu_items(&self) -> bool {
        !self.closed_project_menu_items().is_empty()
    }

    fn closed_lens_menu_items(&self) -> Vec<DemoLensTabItem> {
        self.closed_demo_lenses
            .iter()
            .map(|lens| DemoLensTabItem { id: lens.id, label: text!("Demo: {}", lens.title), active: false })
            .collect()
    }

    fn has_closed_lens_menu_items(&self) -> bool {
        !self.closed_demo_lenses.is_empty()
    }

    fn file_is_markdown(&self) -> bool {
        self.file_open_path.as_deref().is_some_and(|path| {
            path.to_ascii_lowercase().ends_with(".md") || path.to_ascii_lowercase().ends_with(".markdown")
        })
    }

    fn show_inline_undo_btn(&self) -> bool {
        self.can_undo_stroke()
    }

    fn show_inline_clear_btn(&self) -> bool {
        self.has_attachments()
    }

    fn show_composer_step_buttons(&self) -> bool {
        !self.paint_open() || self.sidebar_width_pixels() >= 460.0
    }

    fn show_file_markdown_toggle(&self) -> bool {
        self.file_has_open_file() && self.file_is_markdown()
    }

    fn show_file_markdown_rendered(&self) -> bool {
        self.file_has_open_file() && self.file_is_markdown() && self.file_markdown_rendered
    }

    fn show_file_plain_lines(&self) -> bool {
        self.file_has_open_file() && !(self.file_is_markdown() && self.file_markdown_rendered)
    }

    fn file_markdown_toggle_label(&self) -> &'static str {
        if self.file_markdown_rendered {
            "Plain"
        } else {
            "Rendered"
        }
    }

    fn file_markdown_blocks(&self) -> Blocks {
        self.drawer_cache.file_markdown_blocks.clone()
    }

    /// Recomputes cached Files-tab syntax-highlighted lines and Markdown blocks whenever the open file or theme changes.
    pub(crate) fn refresh_file_view_cache(&mut self) {
        let lang = self.file_open_path.as_deref().map_or(syntax::Language::Plain, syntax::Language::from_path);
        self.drawer_cache.file_line_items = self
            .file_open_lines
            .iter()
            .enumerate()
            .map(|(idx, line)| FileLineItem {
                number: (idx + 1) as u64,
                gutter: text!("{:>3}", idx + 1),
                text: line.clone(),
                runs: syntax::highlight_line(line.as_str(), lang, self.theme),
            })
            .collect();
        self.drawer_cache.file_markdown_blocks = if self.file_is_markdown() {
            let joined = self.file_open_lines.iter().map(Str::as_str).collect::<Vec<_>>().join("\n");
            Document::new(&joined).blocks()
        } else {
            Blocks::default()
        };
    }

    /// Recomputes cached Review-tab summary Markdown blocks and collapsible diff rows whenever the active patch,
    /// collapsed file set, or stage hub snapshot changes.
    pub(crate) fn refresh_review_view_cache(&mut self) {
        let md = self.open_review_patch().map_or_else(Str::empty, review::build_review_markdown_summary);
        self.drawer_cache.review_markdown_blocks = if md.is_empty() {
            Blocks::default()
        } else {
            Document::new(md.as_str()).blocks()
        };
        self.drawer_cache.review_collapsible_rows = self
            .open_review_patch()
            .map_or_else(Vec::new, |patch| review::build_collapsible_diff_rows(patch, &self.collapsed_review_files));
    }

    fn handle_void_drawer_drag(&mut self, rest: &str) {
        if rest == "reset" {
            self.void_drawer_pos = None;
            self.void_drawer_drag_offset = None;
            return;
        }
        let Some((phase, coords)) = rest.split_once(':') else {
            return;
        };
        let Some((xs, ys)) = coords.split_once(',') else {
            return;
        };
        let (Ok(x), Ok(y)) = (xs.parse::<f32>(), ys.parse::<f32>()) else {
            return;
        };
        match phase {
            "d" => {
                let cur_x = self.queue_pane_left_pixels();
                let cur_y = self.queue_pane_top_pixels();
                self.void_drawer_drag_offset = Some(Vec2::new(x - cur_x, y - cur_y));
            }
            "m" | "u" => {
                if let Some(off) = self.void_drawer_drag_offset {
                    let max_x = (self.viewport_width_pixels() - self.queue_pane_width_pixels() - 12.0).max(12.0);
                    let max_y = (self.viewport_height_pixels() - self.void_drawer_height_pixels() - 48.0).max(8.0);
                    self.void_drawer_pos =
                        Some(Vec2::new((x - off.x).clamp(12.0, max_x).round(), (y - off.y).clamp(8.0, max_y).round()));
                }
                if phase == "u" {
                    self.void_drawer_drag_offset = None;
                }
            }
            _ => {}
        }
    }

    fn show_queue_left_rim(&self) -> bool {
        self.is_on_void() || self.rail_side == RailSide::Right
    }

    fn show_queue_right_rim(&self) -> bool {
        !self.is_on_void() && self.rail_side == RailSide::Left
    }

    fn void_has_chat(&self) -> bool {
        self.is_on_void() && !self.thread.is_empty()
    }

    fn show_void_hero(&self) -> bool {
        self.is_on_void() && self.thread.is_empty() && self.state.placement() == Placement::Centered
    }

    fn has_stage_well_overlay(&self) -> bool {
        self.show_review_diff_surface() || self.show_demo_lens_surface()
    }

    fn listen_stage_click(&self) -> bool {
        self.state.visibility() == Visibility::Open && !self.is_on_void() && !self.has_stage_well_overlay()
    }

    fn stage_well_left_pixels(&self) -> f32 {
        match self.rail_side {
            RailSide::Right => 0.0,
            RailSide::Left => self.dock_width_pixels(),
        }
    }

    fn stage_well_width_pixels(&self) -> f32 {
        (self.viewport_width_pixels() - self.dock_width_pixels()).max(200.0)
    }

    fn stage_well_overlay_height_pixels(&self) -> f32 {
        (self.viewport_height_pixels() - self.titlebar_height_pixels() - styles::STAGE_LENS_STRIP_HEIGHT_PIXELS)
            .max(200.0)
    }

    /// Logical left edge of the 368px Chat Rail: stays flush next to the Stage Well even when Queue Pane expands
    /// outward (`[Stage] | [Chat 368] | [Queue 320]` on Right; `[Queue 320] | [Chat 368] | [Stage]` on Left).
    fn rail_left_pixels(&self) -> f32 {
        if self.is_on_void() {
            return 0.0;
        }
        match self.rail_side {
            RailSide::Right => (self.viewport_width_pixels() - self.dock_width_pixels()).max(0.0),
            RailSide::Left => {
                if self.queue_open {
                    self.queue_pane_width_pixels()
                } else {
                    0.0
                }
            }
        }
    }

    /// Logical left edge of the outward-expanding generalized Studio Drawer.
    fn queue_pane_left_pixels(&self) -> f32 {
        let viewport_width = self.viewport_width_pixels();
        if self.is_on_void() {
            let max_left = (viewport_width - self.queue_pane_width_pixels() - 14.0).max(14.0);
            return self.void_drawer_pos.map_or(max_left, |pos| pos.x.clamp(12.0, max_left));
        }
        match self.rail_side {
            RailSide::Right => self.rail_left_pixels() + self.sidebar_width_pixels(),
            RailSide::Left => 0.0,
        }
    }

    fn node_anchor_rect(&self, node: DeskNode) -> Option<(f32, f32, f32, f32)> {
        let laid = self.ui.laid(&node.path())?;
        let scale = laid.scale.max(0.001);
        Some((laid.rect.min.x / scale, laid.rect.max.x / scale, laid.rect.min.y / scale, laid.rect.max.y / scale))
    }

    fn estimated_dropdown_height_pixels(&self) -> f32 {
        #[allow(clippy::cast_precision_loss)]
        let stage_rows = (self.stage_menu_items().len() + 1) as f32;
        let action_rows = if self.is_on_void() {
            1.0
        } else {
            2.0
        };
        (stage_rows + action_rows).mul_add(31.0, 48.0)
    }

    fn stage_dropdown_left_pixels(&self) -> f32 {
        let viewport_width = self.viewport_width_pixels();
        let max_left = (viewport_width - styles::STAGE_DROPDOWN_WIDTH_PIXELS - 12.0).max(8.0);
        if let Some((min_x, _, _, _)) = self.node_anchor_rect(DeskNode::StagePickerBtn) {
            return min_x.clamp(8.0, max_left);
        }
        40.0_f32.clamp(8.0, max_left)
    }

    fn stage_dropdown_top_pixels(&self) -> f32 {
        let viewport_height = self.viewport_height_pixels();
        let est_height = self.estimated_dropdown_height_pixels();
        if let Some((_, _, top_y, bottom_y)) = self.node_anchor_rect(DeskNode::StagePickerBtn) {
            if bottom_y + 6.0 + est_height <= viewport_height - 8.0 {
                return (bottom_y + 6.0).max(8.0);
            }
            return (top_y - est_height - 6.0).max(8.0);
        }
        self.titlebar_height_pixels() + 4.0
    }

    fn prefs_popover_left_pixels(&self) -> f32 {
        let viewport_width = self.viewport_width_pixels();
        let max_left = (viewport_width - styles::PREFS_POPOVER_WIDTH_PIXELS - 12.0).max(8.0);
        if let Some((_, max_x, _, _)) = self.node_anchor_rect(DeskNode::PrefsBtn) {
            return (max_x - styles::PREFS_POPOVER_WIDTH_PIXELS).clamp(8.0, max_left);
        }
        max_left
    }

    fn prefs_popover_top_pixels(&self) -> f32 {
        if let Some((_, _, _, bottom_y)) = self.node_anchor_rect(DeskNode::PrefsBtn) {
            return (bottom_y + 6.0).max(8.0);
        }
        self.titlebar_height_pixels() + 4.0
    }

    fn titlebar_status_label(&self) -> String {
        if self.recording.active {
            return format!("REC {}f · {}", self.recording.frames.len(), self.active_stage_title());
        }
        if self.state.waits() {
            return format!("Working · {}", self.active_stage_title());
        }
        if self.is_on_void() {
            format!("Void · {}", self.file_branch.as_str())
        } else {
            format!("{} · {}", self.active_stage_title(), self.file_branch.as_str())
        }
    }

    fn titlebar_status_dot_visible(&self) -> bool {
        self.recording.active || self.state.waits()
    }

    fn titlebar_status_dot_colour(&self) -> Colour {
        if self.recording.active {
            styles::HANKO_VERMILION
        } else {
            styles::chrome(self.theme).dot_working
        }
    }

    fn show_titlebar_collapse_btn(&self) -> bool {
        !self.is_on_void()
    }

    fn titlebar_collapse_icon(&self) -> SvgSource {
        if self.state.visibility() == Visibility::Minimized {
            self.edge_handle_chevron()
        } else {
            self.collapse_rail_icon()
        }
    }

    fn titlebar_collapse_tooltip(&self) -> &'static str {
        if self.state.visibility() == Visibility::Minimized {
            "Open Studio dock (F1)"
        } else {
            "Minimize dock to Play mode (F1)"
        }
    }

    fn window_max_icon(&self) -> SvgSource {
        if matches!(self.window_mode, Mode::Maximized) {
            self.icon(Icon::Copy)
        } else {
            self.icon(Icon::Box)
        }
    }

    fn window_max_tooltip(&self) -> &'static str {
        if matches!(self.window_mode, Mode::Maximized) {
            "Restore window"
        } else {
            "Maximize window"
        }
    }

    fn titlebar_close_icon_colour(&self) -> Colour {
        self.titlebar_win_icon_colour()
    }

    fn titlebar_win_icon_colour(&self) -> Colour {
        if self.window_focused {
            styles::chrome(self.theme).ink_secondary
        } else {
            styles::chrome(self.theme).ink_muted
        }
    }

    /// Quantized clock (`125 ms` steps, ~8 Hz) for subtle pulse/swirl indicators so active turns do not force
    /// 60 FPS full-tree layout and `DrawList` rebuilds inside WebAssembly while tools run.
    const fn animation_nanos(&self) -> u64 {
        const ANIMATION_QUANTUM_NANOS: u64 = 125_000_000;
        self.now_nanos - (self.now_nanos % ANIMATION_QUANTUM_NANOS)
    }

    /// Whether [`Desk`] currently needs `Tick` updates (active turn, recording pulse, or animated step playback).
    fn needs_tick(&self) -> bool {
        self.state.waits() || self.pending_step_frames > 0 || self.recording.active
    }

    /// Swirl phase `[0.0, 1.0)` for the cherry blossom stamp while Bloomery works on a request.
    fn sakura_swirl(&self) -> f32 {
        const SWIRL_CYCLE_NANOS: u64 = 2_800_000_000;
        if !self.state.waits() {
            return 0.0;
        }
        #[allow(clippy::cast_precision_loss)]
        let phase = (self.animation_nanos() % SWIRL_CYCLE_NANOS) as f32 / SWIRL_CYCLE_NANOS as f32;

        phase
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn tip_delay(&self) -> Duration {
        TIP_DELAY_MILLIS
    }

    fn sidebar_rim(&self) -> Colour {
        styles::chrome(self.theme).sidebar_rim
    }

    fn header_rim(&self) -> Colour {
        styles::chrome(self.theme).header_rim
    }

    fn deck_rim(&self) -> Colour {
        styles::chrome(self.theme).deck_rim
    }

    fn composer_rim(&self) -> Colour {
        styles::chrome(self.theme).composer_rim
    }

    fn banner_rim(&self) -> Colour {
        styles::chrome(self.theme).banner_border
    }

    fn stamp_heart_colour(&self) -> Colour {
        styles::chrome(self.theme).stamp_heart
    }

    fn grip_colour(&self) -> Colour {
        styles::chrome(self.theme).grip_idle
    }

    fn grip_hover_colour(&self) -> Colour {
        styles::chrome(self.theme).grip_hover
    }

    fn accent_ink_colour(&self) -> Colour {
        styles::chrome(self.theme).accent_ink
    }

    fn working_dot_colour(&self) -> Colour {
        styles::chrome(self.theme).dot_working
    }

    fn rec_dot_colour(&self) -> Colour {
        let base = styles::chrome(self.theme).dot_danger;
        if !self.is_recording() {
            return base;
        }
        let pulse = thinking::strength(0, self.animation_nanos()).clamp(0.45, 1.0);
        Colour { alpha: pulse, ..base }
    }

    fn queue_dot_colour(&self) -> Colour {
        let palette = styles::chrome(self.theme);
        if self.has_active_workers() {
            palette.dot_working
        } else {
            palette.dot_ready
        }
    }

    fn void_dot_colour(&self) -> Colour {
        let palette = styles::chrome(self.theme);
        if self.is_on_void() {
            palette.dot_active
        } else {
            palette.sidebar_rim
        }
    }

    fn stage_item_dot_colour(&self, active: bool, has_activity: bool) -> Colour {
        let palette = styles::chrome(self.theme);
        if active {
            palette.dot_active
        } else if has_activity {
            palette.dot_working
        } else {
            palette.sidebar_rim
        }
    }

    fn submit_colour(&self) -> Colour {
        let palette = styles::chrome(self.theme);
        if self.ready_to_send() {
            palette.send_ready_ink
        } else {
            palette.send_idle_ink
        }
    }

    fn tool_icon_colour(&self, active: bool) -> Colour {
        let palette = styles::chrome(self.theme);
        if active {
            palette.tool_active_ink
        } else {
            palette.ink_secondary
        }
    }

    fn pen_colour(&self) -> Colour {
        self.tool_icon_colour(self.tool == ToolMode::Pen)
    }

    fn arrow_colour(&self) -> Colour {
        self.tool_icon_colour(self.tool == ToolMode::Arrow)
    }

    fn box_colour(&self) -> Colour {
        self.tool_icon_colour(self.tool == ToolMode::Box)
    }

    fn pick_colour(&self) -> Colour {
        self.tool_icon_colour(self.tool == ToolMode::Pick)
    }

    fn inspect_colour(&self) -> Colour {
        self.tool_icon_colour(self.is_inspect())
    }

    fn clear_icon_colour(&self) -> Colour {
        styles::chrome(self.theme).ink_secondary
    }

    fn chevron_colour(&self) -> Colour {
        styles::chrome(self.theme).ink_secondary
    }

    fn muted_chevron_colour(&self) -> Colour {
        styles::chrome(self.theme).ink_muted
    }

    fn play_pause_icon(&self) -> SvgSource {
        if self.active_stage_paused() {
            marks::play()
        } else {
            marks::pause()
        }
    }

    fn play_pause_icon_colour(&self) -> Colour {
        let palette = styles::chrome(self.theme);
        if self.active_stage_paused() {
            palette.accent_ink
        } else {
            palette.ink_primary
        }
    }

    fn collapse_rail_icon(&self) -> SvgSource {
        marks::panel_collapse(self.is_left_rail())
    }

    fn edge_handle_chevron(&self) -> SvgSource {
        if self.is_left_rail() {
            Icon::ChevronRight.source()
        } else {
            Icon::ChevronLeft.source()
        }
    }

    pub(crate) fn active_stage_id(&self) -> Option<&str> {
        self.stage_hub.active_stage.as_deref()
    }

    fn active_stage_state(&self) -> Option<&StageState> {
        let active = self.active_stage_id()?;
        self.stage_hub.stages.iter().find(|item| item.id.as_str() == active)
    }

    #[must_use]
    pub fn active_stage_tick(&self) -> u64 {
        self.active_stage_state().map_or(0, |state| state.tick)
    }

    fn active_stage_summary(&self) -> &str {
        self.active_stage_state().map_or("", |state| state.summary.as_str())
    }

    #[must_use]
    pub fn active_stage_is_blank(&self) -> bool {
        self.active_stage_state().is_some_and(|state| state.is_blank)
    }

    fn show_blank_stage_hint(&self) -> bool {
        self.active_stage_is_blank() && !self.has_stage_well_overlay()
    }

    fn blank_stage_hint_text(&self) -> String {
        format!("{} · Empty stage — ask Main to build here", self.active_stage_title())
    }

    fn is_on_playable_stage(&self) -> bool {
        self.stage_hub.active_stage.is_some() && !self.active_stage_is_blank()
    }

    #[must_use]
    pub fn is_on_void(&self) -> bool {
        self.stage_hub.active_stage.is_none()
    }

    fn blank_stage_rect(&self) -> StageRect {
        self.stage_well_rect_ui().unwrap_or_else(|| StageRect {
            x: 0.0,
            y: 0.0,
            width: self.viewport_width_pixels(),
            height: self.viewport_height_pixels(),
        })
    }

    fn blank_stage_left_pixels(&self) -> f32 {
        self.blank_stage_rect().x
    }

    fn blank_stage_top_pixels(&self) -> f32 {
        self.blank_stage_rect().y
    }

    fn blank_stage_width_pixels(&self) -> f32 {
        self.blank_stage_rect().width
    }

    fn blank_stage_height_pixels(&self) -> f32 {
        self.blank_stage_rect().height
    }

    #[must_use]
    pub fn inspect_stage_id(&self) -> Str {
        self.stage_hub.active_stage.clone().unwrap_or_else(|| Str::from_static("void"))
    }

    #[must_use]
    pub fn active_stage_paused(&self) -> bool {
        self.active_stage_state().is_some_and(|state| state.paused)
    }

    fn pause_tooltip(&self) -> &'static str {
        if self.active_stage_paused() {
            "Resume live simulation"
        } else {
            "Pause simulation"
        }
    }

    fn rec_tooltip(&self) -> &'static str {
        if self.is_recording() {
            "Stop step-recording and attach frame sequence chip"
        } else {
            "Start step-recording (captures each step, stroke, and pin)"
        }
    }

    fn queued_send_tooltip(&self) -> &'static str {
        if self.is_waiting() {
            "Interrupt active turn and send now"
        } else {
            "Send queued message now"
        }
    }

    fn effort_label(&self) -> &'static str {
        self.effort.chip_label()
    }

    fn is_drawer_queue(&self) -> bool {
        self.drawer_tab == DrawerTab::Queue
    }

    fn is_drawer_review(&self) -> bool {
        self.drawer_tab == DrawerTab::Review
    }

    fn is_drawer_files(&self) -> bool {
        self.drawer_tab == DrawerTab::Files
    }

    fn show_queue_demo_lens_btn(&self) -> bool {
        !self.is_on_void() && self.is_drawer_queue()
    }

    fn show_demo_queue_btn(&self) -> bool {
        self.is_queue_empty() && self.is_drawer_queue()
    }

    fn review_is_previewing(&self) -> bool {
        self.open_review_patch().is_some_and(|patch| patch.previewing)
    }

    fn review_is_diff_mode(&self) -> bool {
        !self.review_is_previewing()
    }

    fn file_has_open_file(&self) -> bool {
        self.file_open_path.is_some()
    }

    fn file_can_go_up(&self) -> bool {
        self.file_dir_stack.len() > 1 && self.file_open_path.is_none()
    }

    fn file_breadcrumb_label(&self) -> String {
        if let Some(open) = &self.file_open_path {
            return String::from(open.as_str());
        }
        if self.file_dir_stack.is_empty() {
            return String::from("Workspace");
        }
        let mut parts = Vec::with_capacity(self.file_dir_stack.len());
        for (idx, (label, _)) in self.file_dir_stack.iter().enumerate() {
            if idx == 0 {
                parts.push(self.file_branch.as_str());
            } else {
                parts.push(label.as_str());
            }
        }
        parts.join(" / ")
    }

    fn file_status_label(&self) -> String {
        String::from(self.file_status.as_str())
    }

    fn file_entries_view(&self) -> Vec<FileEntry> {
        self.file_entries.clone()
    }

    fn file_line_items(&self) -> Vec<FileLineItem> {
        self.drawer_cache.file_line_items.clone()
    }

    fn resize_handle_colour(&self) -> Colour {
        styles::chrome(self.theme).sidebar_rim
    }

    fn resize_handle_hover_colour(&self) -> Colour {
        styles::chrome(self.theme).accent_border
    }

    #[must_use]
    pub fn active_stage_title(&self) -> String {
        self.active_stage_id().map_or_else(|| String::from("Void"), |id| stage_display_name(id, &self.stage_hub.stages))
    }

    fn game_lens_tab_label(&self) -> String {
        format!("Game: {}", self.active_stage_title())
    }

    fn is_game_lens_active(&self) -> bool {
        self.active_lens == StageLens::Game
    }

    fn open_review_patch(&self) -> Option<&QueuedPatch> {
        let patch_id = self.open_review_patch_id?;
        self.stage_hub.patches.iter().find(|patch| patch.id == patch_id)
    }

    fn has_open_review_tab(&self) -> bool {
        self.open_review_patch().is_some()
    }

    fn is_review_lens_active(&self) -> bool {
        matches!(self.active_lens, StageLens::Review { patch_id, .. } if self.open_review_patch_id == Some(patch_id))
    }

    fn is_review_diff_mode(&self) -> bool {
        matches!(self.active_lens, StageLens::Review { patch_id, live_preview: false } if self.open_review_patch_id == Some(patch_id))
    }

    fn is_review_live_mode(&self) -> bool {
        matches!(self.active_lens, StageLens::Review { patch_id, live_preview: true } if self.open_review_patch_id == Some(patch_id))
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn show_review_diff_surface(&self) -> bool {
        false
    }

    fn review_tab_label(&self) -> String {
        let Some(patch) = self.open_review_patch() else {
            return String::new();
        };
        let mode = if self.is_review_live_mode() {
            "Live"
        } else {
            "Diff"
        };
        format!("Review: {} ({mode})", clamp_chip_label(patch.title.as_str(), 22))
    }

    fn review_patch_title(&self) -> String {
        self.open_review_patch().map_or_else(String::new, |patch| String::from(patch.title.as_str()))
    }

    fn review_patch_stage(&self) -> String {
        self.open_review_patch().map_or_else(String::new, |patch| String::from(patch.stage.as_str()))
    }

    fn review_patch_clean(&self) -> bool {
        self.open_review_patch().is_some_and(|patch| patch.merge_status == MergeStatus::Clean)
    }

    fn review_patch_merge_label(&self) -> &'static str {
        if self.review_patch_clean() {
            "Clean"
        } else {
            "Overlaps"
        }
    }

    fn review_patch_sabi_cost(&self) -> String {
        self.open_review_patch().map_or_else(String::new, |patch| {
            if patch.sabi_cost.is_empty() {
                String::from("1 crate · verified")
            } else {
                String::from(patch.sabi_cost.as_str())
            }
        })
    }

    fn review_patch_sabi_attention(&self) -> String {
        self.open_review_patch().map_or_else(String::new, |patch| {
            if patch.sabi_attention.is_empty() {
                String::from(patch.summary.as_str())
            } else {
                String::from(patch.sabi_attention.as_str())
            }
        })
    }

    fn review_patch_files(&self) -> String {
        self.open_review_patch().map_or_else(String::new, |patch| String::from(patch.files_touched.as_str()))
    }

    fn review_patch_branch(&self) -> String {
        self.open_review_patch().map_or_else(String::new, |patch| String::from(patch.branch.as_str()))
    }

    fn review_patch_summary(&self) -> String {
        self.open_review_patch().map_or_else(String::new, |patch| String::from(patch.summary.as_str()))
    }

    fn review_diff_lines(&self) -> Vec<DiffLineItem> {
        let Some(patch) = self.open_review_patch() else {
            return Vec::new();
        };
        patch
            .diff_lines
            .iter()
            .enumerate()
            .map(|(index, line)| {
                let kind = classify_diff_line(line.as_str());
                let gutter = if kind == DiffLineKind::Hunk {
                    Str::from_static("··")
                } else {
                    text!("{:>2}", index + 1)
                };
                DiffLineItem { number: index as u64, gutter, text: line.clone(), kind }
            })
            .collect()
    }

    fn active_stage_demo_lenses(&self) -> Vec<&EphemeralDemoLens> {
        let Some(active) = self.active_stage_id() else {
            return Vec::new();
        };
        self.open_demo_lenses.iter().filter(|lens| lens.stage.as_str() == active).collect()
    }

    fn demo_lens_tabs(&self) -> Vec<DemoLensTabItem> {
        self.active_stage_demo_lenses()
            .into_iter()
            .map(|lens| DemoLensTabItem {
                id: lens.id,
                label: text!("Demo: {}", clamp_chip_label(lens.title.as_str(), 22)),
                active: self.active_lens == StageLens::Demo { id: lens.id },
            })
            .collect()
    }

    fn active_demo_lens(&self) -> Option<&EphemeralDemoLens> {
        let StageLens::Demo { id } = self.active_lens else {
            return None;
        };
        let active = self.active_stage_id()?;
        self.open_demo_lenses.iter().find(|lens| lens.id == id && lens.stage.as_str() == active)
    }

    fn show_demo_lens_surface(&self) -> bool {
        !self.is_on_void() && self.active_demo_lens().is_some()
    }

    fn demo_lens_title(&self) -> String {
        self.active_demo_lens().map_or_else(String::new, |lens| String::from(lens.title.as_str()))
    }

    fn demo_lens_subtitle(&self) -> String {
        self.active_demo_lens().map_or_else(String::new, |lens| String::from(lens.subtitle.as_str()))
    }

    fn demo_param_a_label(&self) -> String {
        self.active_demo_lens().map_or_else(String::new, |lens| String::from(lens.param_a_label.as_str()))
    }

    fn demo_param_a_value_text(&self) -> String {
        self.active_demo_lens().map_or_else(String::new, |lens| format!("{}", lens.param_a_value))
    }

    fn demo_param_a_fill_pixels(&self) -> f32 {
        self.active_demo_lens().map_or(0.0, |lens| {
            let span = (lens.param_a_max - lens.param_a_min).max(1);
            #[allow(clippy::cast_precision_loss)]
            let ratio = ((lens.param_a_value - lens.param_a_min) as f32 / span as f32).clamp(0.0, 1.0);
            (ratio * 116.0).max(4.0)
        })
    }

    fn demo_param_b_label(&self) -> String {
        self.active_demo_lens().map_or_else(String::new, |lens| String::from(lens.param_b_label.as_str()))
    }

    fn demo_param_b_value_text(&self) -> String {
        self.active_demo_lens().map_or_else(String::new, |lens| format!("{}", lens.param_b_value))
    }

    fn demo_param_b_fill_pixels(&self) -> f32 {
        self.active_demo_lens().map_or(0.0, |lens| {
            let span = (lens.param_b_max - lens.param_b_min).max(1);
            #[allow(clippy::cast_precision_loss)]
            let ratio = ((lens.param_b_value - lens.param_b_min) as f32 / span as f32).clamp(0.0, 1.0);
            (ratio * 116.0).max(4.0)
        })
    }

    fn prompt_placeholder(&self) -> String {
        if self.is_on_void() {
            String::from("Begin...")
        } else {
            format!("Ask Main (on {})...", self.active_stage_title())
        }
    }

    fn other_stage_has_activity(&self) -> bool {
        let current = self.active_stage_id();
        self.stage_hub.workers.iter().any(|job| Some(job.stage.as_str()) != current)
            || self.stage_hub.patches.iter().any(|patch| Some(patch.stage.as_str()) != current)
    }

    fn show_preview_banner(&self) -> bool {
        !self.is_on_void() && self.has_previewing_patch()
    }

    fn show_docked_empty_state(&self) -> bool {
        !self.is_on_void() && self.thread.is_empty()
    }

    fn show_queue_dot(&self) -> bool {
        self.has_active_workers() || self.has_ready_patches()
    }

    fn stage_menu_items(&self) -> Vec<StageMenuItem> {
        let active_id = self.active_stage_id();
        let mut entries: Vec<(Str, Str, bool)> = Vec::new();

        for (builtin_id, fallback_title) in [("pong", "Pong"), ("sandbox", "Particle Sandbox")] {
            if let Some(found) = self.stage_hub.stages.iter().find(|item| item.id.as_str() == builtin_id) {
                let title = if found.title.is_empty() {
                    Str::from_static(fallback_title)
                } else {
                    found.title.clone()
                };
                entries.push((found.id.clone(), title, found.is_blank));
            } else {
                entries.push((Str::from_static(builtin_id), Str::from_static(fallback_title), false));
            }
        }

        for state in &self.stage_hub.stages {
            if state.id.as_str() == "pong" || state.id.as_str() == "sandbox" {
                continue;
            }
            entries.push((state.id.clone(), state.title.clone(), state.is_blank));
        }

        entries
            .into_iter()
            .enumerate()
            .map(|(index, (id, title, is_blank))| {
                let active = active_id == Some(id.as_str());
                let badge = self.stage_activity_badge(id.as_str());
                let has_activity = !badge.is_empty();
                let meta = if has_activity {
                    badge
                } else if is_blank {
                    Str::from_static("Blank")
                } else {
                    Str::empty()
                };
                let has_meta = !meta.is_empty();
                StageMenuItem { index: index as u64, id, title, active, has_activity, meta, has_meta }
            })
            .collect()
    }

    fn has_ready_patches(&self) -> bool {
        !self.stage_hub.patches.is_empty()
    }

    fn has_active_workers(&self) -> bool {
        !self.stage_hub.workers.is_empty()
    }

    fn is_queue_empty(&self) -> bool {
        self.stage_hub.workers.is_empty() && self.stage_hub.patches.is_empty()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn drawer_panel_icon(&self) -> SvgSource {
        marks::drawer_panel()
    }

    #[must_use]
    pub fn show_queue_count_badge(&self) -> bool {
        !self.stage_hub.workers.is_empty() || !self.stage_hub.patches.is_empty()
    }

    #[must_use]
    pub fn queue_count_badge_text(&self) -> Str {
        let total = self.stage_hub.workers.len() + self.stage_hub.patches.len();
        text!("{total}")
    }

    fn review_markdown_blocks(&self) -> Blocks {
        self.drawer_cache.review_markdown_blocks.clone()
    }

    #[must_use]
    pub fn review_collapsible_rows(&self) -> Vec<review::ReviewDiffRow> {
        self.drawer_cache.review_collapsible_rows.clone()
    }

    fn review_sabi_cost_report(&self) -> Option<review::SabiCostReport> {
        self.open_review_patch().map(review::build_sabi_cost_report)
    }

    fn review_sabi_cost_headline(&self) -> Str {
        self.review_sabi_cost_report().map_or_else(Str::empty, |r| r.headline)
    }

    #[must_use]
    pub fn review_sabi_cost_functions(&self) -> Vec<review::SabiCostFnRow> {
        self.review_sabi_cost_report().map_or_else(Vec::new, |r| r.functions)
    }

    fn review_sabi_attention_report(&self) -> Option<review::SabiAttentionReport> {
        self.open_review_patch().map(review::build_sabi_attention_report)
    }

    fn review_sabi_attention_headline(&self) -> Str {
        self.review_sabi_attention_report().map_or_else(Str::empty, |r| r.headline)
    }

    #[must_use]
    pub fn review_sabi_attention_frames(&self) -> Vec<review::SabiAttentionFrameRow> {
        self.review_sabi_attention_report().map_or_else(Vec::new, |r| r.frames)
    }

    fn review_frame_badge_colour(&self, is_defect: bool) -> Colour {
        let p = styles::chrome(self.theme);
        if is_defect {
            p.dot_danger
        } else {
            p.dot_working
        }
    }

    fn review_merge_badge_colour(&self) -> Colour {
        let p = styles::chrome(self.theme);
        if self.review_patch_clean() {
            p.dot_ready
        } else {
            p.dot_danger
        }
    }

    fn review_merge_badge_label(&self) -> Str {
        if self.review_patch_clean() {
            Str::from_static("CLEAN")
        } else {
            Str::from_static("OVERLAPS")
        }
    }

    fn previewing_patch(&self) -> Option<&QueuedPatch> {
        self.stage_hub.patches.iter().find(|patch| patch.previewing)
    }

    #[must_use]
    pub fn has_previewing_patch(&self) -> bool {
        self.previewing_patch().is_some()
    }

    fn preview_banner_text(&self) -> String {
        self.previewing_patch().map_or_else(String::new, |patch| format!("PREVIEWING · {}", patch.title.as_str()))
    }

    fn worker_section_title(&self) -> String {
        format!("WORKING · {}", self.stage_hub.workers.len())
    }

    fn patch_section_title(&self) -> String {
        format!("PATCH QUEUE · {}", self.stage_hub.patches.len())
    }

    fn worker_items(&self) -> Vec<WorkerItem> {
        self.stage_hub
            .workers
            .iter()
            .map(|job: &WorkerJob| {
                let steps = worker_step_items(job);
                let step_count = steps.len();
                let phase = worker_phase_label(job.phase);
                let noun = if step_count == 1 {
                    "step"
                } else {
                    "steps"
                };
                let steps_title = text!("{step_count} {noun} · {phase}");
                let stream_preview = if job.stream_preview.is_empty() {
                    job.detail.clone()
                } else {
                    job.stream_preview.clone()
                };
                let has_stream_preview = !stream_preview.is_empty();
                WorkerItem {
                    id: job.id,
                    stage: job.stage.clone(),
                    intent: job.intent.clone(),
                    phase: job.phase,
                    steps_title,
                    steps,
                    stream_preview,
                    has_stream_preview,
                    elapsed_label: text!("{}s", job.elapsed_seconds),
                    expanded: self.expanded_worker_id == Some(job.id),
                }
            })
            .collect()
    }

    fn patch_items(&self) -> Vec<PatchItem> {
        self.stage_hub
            .patches
            .iter()
            .map(|patch: &QueuedPatch| {
                let clean = patch.merge_status == MergeStatus::Clean;
                let reviewing = self.open_review_patch_id == Some(patch.id);
                PatchItem {
                    id: patch.id,
                    stage: patch.stage.clone(),
                    title: patch.title.clone(),
                    summary: patch.summary.clone(),
                    branch: patch.branch.clone(),
                    files_touched: patch.files_touched.clone(),
                    clean,
                    merge_label: Str::from_static(if clean {
                        "Clean"
                    } else {
                        "Overlaps"
                    }),
                    reviewing,
                    review_label: Str::from_static(if reviewing {
                        "Reviewing"
                    } else {
                        "Review"
                    }),
                    expanded: self.expanded_patch_id == Some(patch.id),
                }
            })
            .collect()
    }

    fn stage_activity_badge(&self, stage_id: &str) -> Str {
        let workers = self.stage_hub.workers.iter().filter(|job| job.stage.as_str() == stage_id).count();
        let patches = self.stage_hub.patches.iter().filter(|patch| patch.stage.as_str() == stage_id).count();
        format_activity_counts(workers, patches)
    }

    #[must_use]
    pub fn card_width(&self) -> f32 {
        if self.is_on_void() {
            styles::VOID_CARD_WIDTH_PIXELS
        } else {
            self.sidebar_width_pixels()
        }
    }

    fn void_chat_max_height(&self) -> f32 {
        (self.viewport_height_pixels() * 0.50).clamp(180.0, 440.0)
    }

    fn ready_to_send(&self) -> bool {
        self.state.has_draft() || self.has_attachments()
    }

    #[must_use]
    pub fn show_stop_button(&self) -> bool {
        self.state.waits() && !self.ready_to_send()
    }

    fn show_send_icon(&self) -> bool {
        !self.show_stop_button()
    }

    #[must_use]
    pub fn submit_tooltip(&self) -> &'static str {
        if self.show_stop_button() {
            "Stop active agent turn (Enter)"
        } else if self.is_waiting() {
            "Queue message for next turn (Enter)"
        } else {
            "Send with attached markup (Enter)"
        }
    }

    fn has_queued_messages(&self) -> bool {
        !self.queued_messages.is_empty()
    }

    #[must_use]
    pub fn queued_message_items(&self) -> Vec<QueuedMessageItem> {
        self.queued_messages
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let body = if item.attachments.is_empty() {
                    item.text.clone()
                } else {
                    text!("{} ({})", item.text, item.attachments)
                };
                QueuedMessageItem { id: item.id, ordinal: text!("{}.", index + 1), body }
            })
            .collect()
    }

    fn has_attachments(&self) -> bool {
        !self.strokes.is_empty() || !self.pins.is_empty() || !self.recordings.is_empty()
    }

    fn show_markup_chips_divider(&self) -> bool {
        self.has_attachments() && !self.is_on_void()
    }

    fn can_undo_stroke(&self) -> bool {
        !self.strokes.is_empty()
    }

    #[must_use]
    pub fn attachment_chips(&self) -> Vec<AttachmentChipItem> {
        let mut chips = Vec::with_capacity(self.pins.len() + self.strokes.len() + self.recordings.len());
        for held in &self.pins {
            let (title, detail) = pin_chip_preview(held);
            let icon = match &held.pin.target {
                PinTarget::Element(_) | PinTarget::Backdrop => Icon::Inspect,
                PinTarget::Spot => Icon::Pin,
            };
            let summary = held.pin.label.as_str().trim_matches(':');
            chips.push(AttachmentChipItem {
                id: PIN_CHIP_TAG | u64::from(held.pin.id),
                icon,
                label: clamp_chip_label(summary, 20),
                title,
                detail,
            });
        }
        for (index, stroke) in self.strokes.iter().enumerate() {
            let (kind, icon) = match stroke {
                Stroke::Pen { .. } => ("Pen", Icon::Pen),
                Stroke::Arrow { .. } => ("Arrow", Icon::Arrow),
                Stroke::Box { .. } => ("Box", Icon::Box),
            };
            let (title, detail) = stroke_chip_preview(index, stroke);
            chips.push(AttachmentChipItem {
                id: STROKE_CHIP_TAG | (index as u64),
                icon,
                label: text!("{kind} {}", index + 1),
                title,
                detail,
            });
        }
        for seq in &self.recordings {
            let (title, detail) = recording_chip_preview(seq);
            chips.push(AttachmentChipItem {
                id: REC_CHIP_TAG | (seq.id & CHIP_PAYLOAD_MASK),
                icon: Icon::Inspect,
                label: text!("Rec {}f", seq.frames.len()),
                title,
                detail,
            });
        }
        chips
    }

    pub(crate) fn attach_media_to_recorded_frame(&mut self, session_id: u64, frame_index: u32, media: MediaRef) {
        if self.recording.id == session_id
            && let Some(frame) = self.recording.frames.iter_mut().find(|item| item.frame_index == frame_index)
        {
            frame.media = Some(media);
            return;
        }
        if let Some(sequence) = self.recordings.iter_mut().find(|seq| seq.id == session_id)
            && let Some(frame) = sequence.frames.iter_mut().find(|item| item.frame_index == frame_index)
        {
            frame.media = Some(media);
        }
    }

    fn record_step_frame(&mut self, trigger: Str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.recording.active {
            return Ok(());
        }
        let frame_index = u32::try_from(self.recording.frames.len() + 1).unwrap_or(u32::MAX);
        let stage = self.stage_hub.active_stage.clone().unwrap_or_else(|| Str::from_static("stage"));
        let tick = self.active_stage_tick();
        let summary = Str::copy_str(self.active_stage_summary());
        let stroke_count = u32::try_from(self.strokes.len()).unwrap_or(u32::MAX);
        let pin_labels = self.pins.iter().map(|held| held.pin.label.clone()).collect();
        let session_id = self.recording.id;

        self.recording.frames.push(RecordedFrame {
            frame_index,
            tick,
            stage,
            trigger,
            summary,
            stroke_count,
            pin_labels,
            media: None,
        });
        self.capture_recording_frame(session_id, frame_index, turn)
    }

    fn collect_recording_media(&self) -> Vec<MediaRef> {
        self.recordings.iter().flat_map(|seq| seq.frames.iter()).filter_map(|frame| frame.media).collect()
    }

    fn paint_open(&self) -> bool {
        self.tool.is_paint()
    }

    fn is_pen(&self) -> bool {
        self.tool == ToolMode::Pen
    }

    fn is_arrow(&self) -> bool {
        self.tool == ToolMode::Arrow
    }

    fn is_box(&self) -> bool {
        self.tool == ToolMode::Box
    }

    fn is_pick(&self) -> bool {
        self.tool == ToolMode::Pick
    }

    /// Active tool taking momentary Hold-`Alt` inspection into account (including over open popovers).
    fn effective_tool(&self) -> ToolMode {
        if self.ui.held().alt {
            ToolMode::Inspect
        } else {
            self.tool
        }
    }

    #[must_use]
    pub fn is_inspect(&self) -> bool {
        self.effective_tool() == ToolMode::Inspect
    }

    fn ink_is_0(&self) -> bool {
        self.ink == 0
    }

    fn ink_is_1(&self) -> bool {
        self.ink == 1
    }

    fn ink_is_2(&self) -> bool {
        self.ink == 2
    }

    fn ink_is_3(&self) -> bool {
        self.ink == 3
    }

    fn msg_swirl(&self, active: bool) -> f32 {
        if active {
            self.sakura_swirl()
        } else {
            0.0
        }
    }

    /// Synchronizes the cached incremental Markdown [`Document`] when the composer's rendered preview is active.
    fn sync_draft_doc(&mut self) {
        if !self.markdown_raw {
            self.draft_doc.set(self.state.draft());
        }
    }

    /// Whether the thinking row shows: a request is worked on and nothing has come back for it yet.
    #[must_use]
    pub fn shows_thinking(&self) -> bool {
        self.state.waits() && self.thread.awaits_reply()
    }

    /// The thinking row's pulsing dots.
    fn thinking_dots(&self) -> Vec<ThinkingDot> {
        (0..thinking::DOTS)
            .map(|place| {
                let colour =
                    Colour { alpha: thinking::strength(place, self.animation_nanos()), ..styles::THINKING_DOT };

                ThinkingDot { place, colour }
            })
            .collect()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn fold_chevron(&self, open: bool) -> SvgSource {
        let chevron = if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        chevron.source()
    }

    fn chat_items(&self) -> Vec<ChatItem> {
        if self.thread.is_empty() || !self.chat_open {
            return Vec::new();
        }
        let reply = self.thread.reply().map(|msg| msg.id);
        self.thread.messages().iter().map(|msg| self.chat_item(msg, reply)).collect()
    }

    fn chat_item(&self, msg: &ChatMessage, reply: Option<u64>) -> ChatItem {
        let is_user = msg.role == ChatRole::User;
        let is_partner = msg.role == ChatRole::Partner;
        let swirling = is_partner && self.state.waits() && Some(msg.id) == reply;
        let (tools_open, tools_title, calls) = match &msg.role {
            ChatRole::Tools(group) => {
                let expanded = group.is_expanded();
                let calls = if expanded {
                    tool_call_items(group)
                } else {
                    Vec::new()
                };
                (expanded, group.title(self.now_nanos), calls)
            }
            ChatRole::User | ChatRole::Partner | ChatRole::Note => (false, Str::empty(), Vec::new()),
        };
        ChatItem {
            id: msg.id,
            is_user,
            is_partner,
            swirling,
            blocks: msg.text.blocks(),
            text: msg.text.rope(),
            attachments: msg.attachments.clone(),
            has_attachments: !msg.attachments.is_empty(),
            time_ago: format_time_ago(msg.sent_wall_secs, self.wall_now_secs),
            exact_time: format_exact_utc(msg.sent_wall_secs),
            is_prose: is_user || is_partner,
            is_tools: matches!(msg.role, ChatRole::Tools(_)),
            is_note: msg.role == ChatRole::Note,
            tools_open,
            tools_title,
            calls,
        }
    }

    #[must_use]
    pub fn is_markdown_raw(&self) -> bool {
        self.markdown_raw
    }

    #[must_use]
    pub fn is_markdown_rendered(&self) -> bool {
        !self.markdown_raw
    }

    #[must_use]
    pub fn draft_blocks(&self) -> Blocks {
        self.draft_doc.blocks()
    }

    fn prose_style(&self) -> Prose {
        styles::bloom_prose(self.theme)
    }

    #[must_use]
    pub fn bloom_angle(&self) -> f32 {
        marks::bloom_turn(self.sakura_swirl())
    }

    #[must_use]
    pub fn heart_angle(&self) -> f32 {
        -self.bloom_angle()
    }

    fn msg_bloom_angle(&self, swirling: bool) -> f32 {
        marks::bloom_turn(self.msg_swirl(swirling))
    }

    fn msg_heart_angle(&self, swirling: bool) -> f32 {
        -self.msg_bloom_angle(swirling)
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn hero_seal(&self) -> SvgSource {
        marks::seal(true)
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn mini_seal(&self) -> SvgSource {
        marks::seal(false)
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn blossom(&self) -> SvgSource {
        marks::blossom()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn stamens(&self) -> SvgSource {
        marks::stamens()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn icon(&self, icon: Icon) -> SvgSource {
        icon.source()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn empty_images(&self) -> Images {
        Images::default()
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn brush_pixels(&self) -> Pixels {
        canvas::brush_disc()
    }

    fn undo_stroke(&mut self) {
        if self.preview.take().is_some() {
            return;
        }
        if let Some(last) = self.strokes.pop() {
            self.undone_strokes.push(last);
        }
    }

    fn redo_stroke(&mut self) {
        if let Some(stroke) = self.undone_strokes.pop() {
            self.strokes.push(stroke);
        }
    }

    fn focus_line(&mut self) {
        self.ui.focus(&DeskNode::Prompt.path());
    }

    fn close_popovers(&mut self) {
        self.stage_menu_open = false;
        self.prefs_menu_open = false;
        self.effort_menu_open = false;
        self.add_project_menu_open = false;
        self.add_lens_menu_open = false;
    }

    fn select_stage(&mut self, target: Option<Str>, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        let target_changed = self.stage_hub.active_stage != target;
        self.stage_hub.active_stage.clone_from(&target);
        for state in &mut self.stage_hub.stages {
            state.active = target.as_ref().is_some_and(|id| id == &state.id);
        }
        if target_changed {
            self.active_lens = StageLens::Game;
            if let Some(patch_id) = self.open_review_patch_id
                && !self
                    .stage_hub
                    .patches
                    .iter()
                    .any(|patch| patch.id == patch_id && Some(&patch.stage) == target.as_ref())
            {
                self.open_review_patch_id = None;
            }
            self.refresh_review_view_cache();
        }
        Self::send_stage_command(&StageBusCommand::SelectStage(target), turn)?;
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    /// Switches into full-screen Play Mode (`SetStageRect(None)`, unpaused, prompt unfocused).
    fn enter_play_mode(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        self.minimize();
        let _ = self.ui.clear_focus();
        self.sync_stage_rect(turn)?;
        if self.is_on_playable_stage() {
            self.set_stage_paused(false, turn)?;
        }
        Ok(())
    }

    /// Switches into Direct Mode (full-height docked Studio Dock beside stage, paused by default, prompt focused).
    fn enter_direct_mode(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.restore();
        self.sync_stage_rect(turn)?;
        if self.is_on_playable_stage() {
            self.set_stage_paused(true, turn)?;
        }
        Ok(())
    }

    /// Clears active markup strokes, pins, recorded sequences, and drag preview once submitted or captured.
    pub(crate) fn clear_submitted_markup(&mut self) {
        self.strokes.clear();
        self.pins.clear();
        self.recordings.clear();
        self.undone_strokes.clear();
        self.preview = None;
    }

    /// Formats a concise attachment summary for strokes, pins, and recorded step sequences traveling with a request.
    fn format_attachments(&self) -> Str {
        let recorded_frames: usize = self.recordings.iter().map(|seq| seq.frames.len()).sum();
        format_attachment_badge(self.strokes.len(), self.pins.len(), recorded_frames)
    }

    /// Builds final outbound prompt text, expanding clean per-frame tick & annotation metadata for any `Rec Nf` chip.
    fn compose_outbound_text(&self) -> Str {
        let base = self.state.draft().trim();
        let mut out = if !base.is_empty() {
            String::from(base)
        } else if !self.recordings.is_empty() {
            String::from("(attached recording)")
        } else {
            String::from("(attached markup)")
        };
        for seq in &self.recordings {
            let _ = write!(
                out,
                "\n[Recorded sequence #{} on {} ({} frames):",
                seq.id,
                seq.stage.as_str(),
                seq.frames.len()
            );
            for frame in &seq.frames {
                let pins_label = if frame.pin_labels.is_empty() {
                    String::from("none")
                } else {
                    frame.pin_labels.iter().map(Str::as_str).collect::<Vec<_>>().join(", ")
                };
                let _ = write!(
                    out,
                    "\n  - Frame {} (tick {}, {}): {} strokes, pins: {}",
                    frame.frame_index,
                    frame.tick,
                    frame.trigger.as_str(),
                    frame.stroke_count,
                    pins_label
                );
                if !frame.summary.is_empty() {
                    let _ = write!(out, " · {}", frame.summary.as_str());
                }
            }
            out.push(']');
        }
        Str::from_owned(out)
    }

    /// Handles lightweight local slash commands (`/rename`, `/state`, `/action`) directly from Main's prompt.
    fn try_local_slash_command(&mut self, turn: &mut Turn<'_, Self>) -> Result<bool, Fault> {
        let trimmed = self.state.draft().trim();
        if let Some(rest) = trimmed.strip_prefix("/rename ") {
            let new_title = rest.trim();
            if !new_title.is_empty()
                && let Some(active_id) = self.stage_hub.active_stage.clone()
            {
                let title = Str::copy_str(new_title);
                if let Some(state) = self.stage_hub.stages.iter_mut().find(|item| item.id == active_id) {
                    state.title = title.clone();
                }
                Self::send_stage_command(&StageBusCommand::RenameStage { id: active_id, title: title.clone() }, turn)?;
                self.state.type_line(String::new());
                self.draft_doc = Document::default();
                let now_secs = turn.wall_time().secs();
                self.wall_now_secs = now_secs;
                self.thread.notice(text!("Renamed stage to **{title}**."), now_secs);
                return Ok(true);
            }
        }
        let action_arg = trimmed.strip_prefix("/state ").or_else(|| trimmed.strip_prefix("/action "));
        if let Some(rest) = action_arg {
            let query = rest.trim();
            if !query.is_empty()
                && let Some(active_id) = self.stage_hub.active_stage.clone()
            {
                let matched = self.active_stage_state().and_then(|state| {
                    state.actions.iter().find(|item| {
                        item.id.as_str().eq_ignore_ascii_case(query) || item.label.as_str().eq_ignore_ascii_case(query)
                    })
                });
                let (action_id, display_label) = matched.map_or_else(
                    || (Str::copy_str(query), Str::copy_str(query)),
                    |item| (item.id.clone(), item.label.clone()),
                );
                Self::send_stage_command(
                    &StageBusCommand::TriggerAction { stage: active_id, action: action_id },
                    turn,
                )?;
                self.state.type_line(String::new());
                self.draft_doc = Document::default();
                let now_secs = turn.wall_time().secs();
                self.wall_now_secs = now_secs;
                self.thread.notice(text!("Triggered stage action **{display_label}**."), now_secs);
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Pops and dispatches the front queued outbound message once an active turn settles naturally.
    pub(crate) fn dispatch_next_queued(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.queued_messages.is_empty() {
            return Ok(());
        }
        let next = self.queued_messages.remove(0);
        self.dispatch_queued_message(next, turn)
    }

    /// Dispatches one [`QueuedMessage`] immediately as the active turn.
    fn dispatch_queued_message(&mut self, next: QueuedMessage, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let now_secs = turn.wall_time().secs();
        self.wall_now_secs = now_secs;
        self.state.begin_waiting(next.text.clone());
        let _ = self.thread.asked(next.text.clone(), next.attachments.clone(), now_secs);
        let session = match self.request_session(turn)? {
            Ok(session) => session,
            Err(refused) => {
                self.thread.notice(text!("**This desk cannot open a session:** {refused}"), now_secs);
                self.state.settle();
                return Ok(());
            }
        };
        let requested = DeskRequested {
            session,
            text: next.text,
            viewport: self.ui.logical_size(),
            strokes: next.strokes,
            pins: next.pins,
            media: next.media,
        };
        self.chat_open = true;
        self.sent_attachments = next.attachments;
        turn.subscribe::<Tick>();
        self.enqueue_request(requested, turn)
    }

    fn handle_grip_event(&mut self, rest: &str) {
        if rest == "reset" {
            self.anchor = DockAnchor::BottomCenter;
            self.drag_pos = None;
            self.drag_target = None;
            return;
        }
        let Some((phase, coords)) = rest.split_once(':') else {
            return;
        };
        let Some((xs, ys)) = coords.split_once(',') else {
            return;
        };
        let (Ok(x), Ok(y)) = (xs.parse::<f32>(), ys.parse::<f32>()) else {
            return;
        };
        let pt = Vec2::new(x, y);
        let size = self.ui.logical_size();
        let nearest = DockAnchor::nearest(pt, size.x.max(100.0), size.y.max(100.0));
        match phase {
            "d" | "m" => {
                self.drag_pos = Some(pt);
                self.drag_target = Some(nearest);
            }
            "u" => {
                self.anchor = nearest;
                self.drag_pos = None;
                self.drag_target = None;
                if self.state.placement() == Placement::Centered {
                    self.state.dock_idle();
                }
            }
            _ => {}
        }
    }

    fn handle_resize_event(&mut self, rest: &str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if rest == "reset" {
            self.sidebar_width = styles::SIDEBAR_WIDTH_PIXELS;
            return self.sync_stage_rect(turn);
        }
        let Some((phase, xs)) = rest.split_once(':') else {
            return Ok(());
        };
        if !matches!(phase, "d" | "m" | "u") {
            return Ok(());
        }
        let Ok(x) = xs.parse::<f32>() else {
            return Ok(());
        };
        let vw = self.viewport_width_pixels();
        let drawer_w = if self.queue_open() {
            self.desired_drawer_width_pixels()
        } else {
            0.0
        };
        let raw_width = match self.rail_side {
            RailSide::Right => (vw - drawer_w) - x,
            RailSide::Left => x - drawer_w,
        };
        let max_rail = (vw - drawer_w - 240.0).max(styles::SIDEBAR_WIDTH_PIXELS);
        let clamped_w = raw_width.clamp(styles::SIDEBAR_WIDTH_PIXELS, max_rail).round();
        if (self.sidebar_width - clamped_w).abs() < 0.5 {
            return Ok(());
        }
        self.sidebar_width = clamped_w;
        self.sync_stage_rect(turn)
    }

    fn handle_drawer_resize_event(&mut self, rest: &str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if rest == "reset" {
            self.drawer_expanded = false;
            self.drawer_width = styles::QUEUE_PANE_WIDTH_PIXELS;
            return self.sync_stage_rect(turn);
        }
        let Some((phase, xs)) = rest.split_once(':') else {
            return Ok(());
        };
        if !matches!(phase, "d" | "m" | "u") {
            return Ok(());
        }
        let Ok(x) = xs.parse::<f32>() else {
            return Ok(());
        };
        let vw = self.viewport_width_pixels();
        let rail = self.sidebar_width_pixels();
        let raw_width = if self.is_on_void() {
            let right_edge = self.queue_pane_left_pixels() + self.queue_pane_width_pixels();
            right_edge - x
        } else {
            match self.rail_side {
                RailSide::Right => vw - x,
                RailSide::Left => x,
            }
        };
        let max_drawer = if self.is_on_void() {
            (vw - 28.0).max(styles::QUEUE_PANE_WIDTH_PIXELS)
        } else {
            (vw - rail - 240.0).max(styles::QUEUE_PANE_WIDTH_PIXELS)
        };
        let clamped_w = raw_width.clamp(260.0, max_drawer).round();
        if (self.drawer_width - clamped_w).abs() < 0.5 {
            return Ok(());
        }
        if self.is_on_void()
            && let Some(pos) = self.void_drawer_pos
        {
            let old_right = pos.x + self.drawer_width;
            self.void_drawer_pos = Some(Vec2::new((old_right - clamped_w).max(12.0), pos.y));
        }
        self.drawer_width = clamped_w;
        self.drawer_expanded = self.drawer_width >= 480.0;
        self.sync_stage_rect(turn)
    }
    fn handle_window_chrome_event(&mut self, rest: &str, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if rest == "drag" {
            return self.window_drag(turn);
        }
        if rest == "max" {
            return self.window_toggle_maximize(turn);
        }
        if let Some(dir_code) = rest.strip_prefix("rs:") {
            let dir = match dir_code {
                "n" => ResizeDirection::North,
                "s" => ResizeDirection::South,
                "e" => ResizeDirection::East,
                "w" => ResizeDirection::West,
                "ne" => ResizeDirection::NorthEast,
                "nw" => ResizeDirection::NorthWest,
                "se" => ResizeDirection::SouthEast,
                "sw" => ResizeDirection::SouthWest,
                _ => return Ok(()),
            };
            return self.window_drag_resize(dir, turn);
        }
        Ok(())
    }

    fn window_drag(&self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(window) = self.window {
            turn.to(path::<Windows>(())).send(&DragWindow { window })?;
        }
        Ok(())
    }

    fn window_drag_resize(&self, direction: ResizeDirection, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(window) = self.window {
            turn.to(path::<Windows>(())).send(&DragResize { window, direction })?;
        }
        Ok(())
    }

    fn window_minimize(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(window) = self.window {
            turn.to(path::<Windows>(())).send(&MinimizeWindow { window })?;
        }
        Ok(())
    }

    fn window_toggle_maximize(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let next = if matches!(self.window_mode, Mode::Maximized) {
            Mode::Windowed
        } else {
            Mode::Maximized
        };
        self.window_mode = next;
        if let Some(window) = self.window {
            turn.to(path::<Windows>(())).ask(&SetMode { window, mode: next }, &DeskWindowMode)?;
        }
        self.sync_stage_rect(turn)
    }

    fn window_close(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(window) = self.window {
            turn.to(path::<Windows>(())).ask(&CloseWindow { window }, &DeskWindowClose)?;
        }
        Ok(())
    }
}

#[cfg(all(feature = "bundled", not(target_arch = "wasm32")))]
impl aethereal_ui::DefaultPin for Desk {
    const PIN: PinName = PinName::new("desk");
    const LAYER: aethereal_ui::PinLayer = aethereal_ui::PinLayer::Top;
    const WASM: &'static [u8] = include_bytes!(env!("AETHEREAL_BLOOMERY_DESK_WASM"));
}

impl Controls for Desk {
    const HOTKEYS: &'static [&'static str] = &["F1", "AltLeft", "AltRight", "Backquote"];
    const FIRST: &'static [First] =
        &[First::Key("F1"), First::Alt("Backquote"), First::Key("AltLeft"), First::Key("AltRight")];

    fn takes_every_key(&self) -> bool {
        self.tool.captures() || self.any_popover_open()
    }

    fn key(&mut self, turn: &mut Turn<'_, Self>, key: Key) -> Result<(), Fault> {
        if key.code == "F1" || (key.code == "Backquote" && key.held.alt) {
            self.preview = None;
            if self.any_popover_open() {
                self.close_popovers();
                self.settle_focus();
            } else if self.tool.captures() {
                self.tool = ToolMode::None;
                self.focus_line();
            } else if self.state.visibility() == Visibility::Open {
                self.enter_play_mode(turn)?;
            } else {
                self.enter_direct_mode(turn)?;
            }
            return Ok(());
        }
        if self.any_popover_open() && key.code == "Escape" {
            self.close_popovers();
            self.settle_focus();
            return Ok(());
        }
        if key.held.command() {
            match key.code.as_str() {
                "KeyZ" if key.held.shift => self.redo_stroke(),
                "KeyZ" => self.undo_stroke(),
                "KeyY" => self.redo_stroke(),
                _ => {}
            }
        }

        Ok(())
    }

    fn resized(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.sync_stage_rect(turn)
    }
}

#[aethereal_ui::events]
impl Desk {
    fn toggle_play_direct(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.state.visibility() == Visibility::Open {
            self.enter_play_mode(turn)
        } else {
            self.enter_direct_mode(turn)
        }
    }

    fn toggle_stage_paused(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.stage_hub.active_stage.is_none() {
            return Ok(());
        }
        self.pending_step_frames = 0;
        self.pending_step_stage = None;
        let next = !self.active_stage_paused();
        self.set_stage_paused(next, turn)
    }

    fn step_stage_once(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.pending_step_frames = 0;
        self.pending_step_stage = None;
        self.step_stage_frames(1, turn)
    }

    fn step_stage_five(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.enqueue_animated_step(5, turn)
    }

    fn step_stage_thirty(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.enqueue_animated_step(30, turn)
    }

    fn toggle_step_recording(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if !self.is_on_playable_stage() {
            return Ok(());
        }
        if !self.recording.active {
            let id = self.next_recording_id;
            self.next_recording_id = self.next_recording_id.saturating_add(1);
            let stage = self.stage_hub.active_stage.clone().unwrap_or_else(|| Str::from_static("stage"));
            self.recording = RecordingSession { active: true, id, stage, frames: Vec::new() };
            turn.subscribe::<Tick>();
            return Ok(());
        }
        if self.recording.frames.is_empty() {
            self.record_step_frame(Str::from_static("snapshot"), turn)?;
        }
        let completed = mem::take(&mut self.recording);
        self.recordings.push(RecordedSequence { id: completed.id, stage: completed.stage, frames: completed.frames });
        self.settle_focus();
        Ok(())
    }

    fn toggle_stage_menu(&mut self) {
        if self.stage_menu_open {
            self.close_popovers();
            self.settle_focus();
        } else {
            self.prefs_menu_open = false;
            self.stage_menu_open = true;
            self.tool = ToolMode::None;
            self.preview = None;
            let _ = self.ui.clear_focus();
        }
    }

    fn toggle_prefs_menu(&mut self) {
        if self.prefs_menu_open {
            self.close_popovers();
            self.settle_focus();
        } else {
            self.stage_menu_open = false;
            self.prefs_menu_open = true;
            self.tool = ToolMode::None;
            self.preview = None;
            let _ = self.ui.clear_focus();
        }
    }

    fn dismiss_popovers(&mut self) {
        self.close_popovers();
        self.settle_focus();
    }

    fn set_theme_sumi(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.theme = WorkbenchTheme::Sumi;
        self.refresh_file_view_cache();
        self.sync_theme_to_stage_bus(turn)
    }

    fn set_theme_obsidian(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.theme = WorkbenchTheme::Obsidian;
        self.refresh_file_view_cache();
        self.sync_theme_to_stage_bus(turn)
    }

    fn set_theme_kuro(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.theme = WorkbenchTheme::Kuro;
        self.refresh_file_view_cache();
        self.sync_theme_to_stage_bus(turn)
    }

    fn set_theme_washi(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.theme = WorkbenchTheme::Washi;
        self.refresh_file_view_cache();
        self.sync_theme_to_stage_bus(turn)
    }

    fn set_ui_scale_percent(&mut self, percent: u16, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.ui_scale_percent = percent.clamp(85, 160);
        self.ui.set_ui_scale(f32::from(self.ui_scale_percent) / 100.0);
        self.sync_stage_rect(turn)
    }

    fn set_ui_scale_100(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.set_ui_scale_percent(100, turn)
    }

    fn set_ui_scale_115(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.set_ui_scale_percent(115, turn)
    }

    fn set_ui_scale_130(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.set_ui_scale_percent(130, turn)
    }

    fn toggle_review_file_section(&mut self, file_index: usize) {
        let Some(patch) = self.open_review_patch() else {
            return;
        };
        let files = review::parse_patch_files(patch);
        let Some(file) = files.get(file_index) else {
            return;
        };
        if let Some(pos) = self.collapsed_review_files.iter().position(|p| p == &file.path) {
            self.collapsed_review_files.remove(pos);
        } else {
            self.collapsed_review_files.push(file.path.clone());
        }
        self.refresh_review_view_cache();
    }

    fn set_dock_left(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.rail_side = RailSide::Left;
        self.sync_stage_rect(turn)
    }

    fn set_dock_right(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.rail_side = RailSide::Right;
        self.sync_stage_rect(turn)
    }

    fn toggle_effort_menu(&mut self) {
        let next = !self.effort_menu_open;
        self.close_popovers();
        self.effort_menu_open = next;
        self.settle_focus();
    }

    fn set_effort_high(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.effort = EffortLevel::High;
        self.effort_menu_open = false;
        self.push_effort_level(turn)?;
        self.settle_focus();
        Ok(())
    }

    fn set_effort_med(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.effort = EffortLevel::Med;
        self.effort_menu_open = false;
        self.push_effort_level(turn)?;
        self.settle_focus();
        Ok(())
    }

    fn set_effort_low(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.effort = EffortLevel::Low;
        self.effort_menu_open = false;
        self.push_effort_level(turn)?;
        self.settle_focus();
        Ok(())
    }

    fn toggle_add_project_menu(&mut self) {
        let next = !self.add_project_menu_open;
        self.close_popovers();
        self.add_project_menu_open = next;
        self.settle_focus();
    }

    fn toggle_add_lens_menu(&mut self) {
        let next = !self.add_lens_menu_open;
        self.close_popovers();
        self.add_lens_menu_open = next;
        self.settle_focus();
    }

    fn reopen_demo_lens(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        self.close_popovers();
        if let Some(pos) = self.closed_demo_lenses.iter().position(|lens| lens.id == id) {
            let lens = self.closed_demo_lenses.remove(pos);
            let lens_id = lens.id;
            self.open_demo_lenses.push(lens);
            self.active_lens = StageLens::Demo { id: lens_id };
            return self.sync_stage_rect(turn);
        }
        Ok(())
    }

    fn toggle_file_markdown_mode(&mut self) {
        self.file_markdown_rendered = !self.file_markdown_rendered;
    }

    fn switch_to_void(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.select_stage(None, turn)
    }

    fn select_stage_by_index(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Some(stage_id) = self.stage_menu_items().into_iter().find(|item| item.index == index).map(|item| item.id)
        else {
            return Ok(());
        };
        self.select_stage(Some(stage_id), turn)
    }

    fn create_blank_stage(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        self.active_lens = StageLens::Game;
        self.open_review_patch_id = None;
        self.refresh_review_view_cache();
        Self::send_stage_command(&StageBusCommand::CreateBlankStage { title: Str::empty() }, turn)?;
        self.settle_focus();
        Ok(())
    }

    fn create_demo_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        let Some(active_id) = self.stage_hub.active_stage.clone() else {
            return Ok(());
        };
        let stage_title = self.active_stage_title();
        let id = self.next_demo_lens_id;
        self.next_demo_lens_id = self.next_demo_lens_id.saturating_add(1);
        let lens = build_demo_lens(id, active_id.as_str(), &stage_title);
        self.open_demo_lenses.push(lens);
        self.active_lens = StageLens::Demo { id };
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    fn select_game_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.active_lens = StageLens::Game;
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    fn select_review_lens(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(patch_id) = self.open_review_patch_id else {
            return Ok(());
        };
        let live_preview = matches!(self.active_lens, StageLens::Review { patch_id: current, live_preview: true } if current == patch_id);
        self.active_lens = StageLens::Review { patch_id, live_preview };
        self.sync_stage_rect(turn)?;
        self.settle_focus();
        Ok(())
    }

    fn open_patch_review(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        let Some(patch) = self.stage_hub.patches.iter().find(|item| item.id == id).cloned() else {
            return Ok(());
        };
        if self.active_stage_id() != Some(patch.stage.as_str()) {
            self.select_stage(Some(patch.stage), turn)?;
        }
        self.open_review_patch_id = Some(id);
        self.refresh_review_view_cache();
        self.queue_open = true;
        self.drawer_tab = DrawerTab::Review;
        self.drawer_expanded = true;
        self.drawer_width = self.drawer_width.max(styles::QUEUE_PANE_EXPANDED_WIDTH_PIXELS);
        self.active_lens = StageLens::Game;
        self.sync_stage_rect(turn)
    }

    fn set_review_mode_diff(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(patch_id) = self.open_review_patch_id else {
            return Ok(());
        };
        if self.stage_hub.patches.iter().any(|item| item.id == patch_id && item.previewing) {
            Self::send_stage_command(&StageBusCommand::TogglePreviewPatch(patch_id), turn)?;
        }
        self.queue_open = true;
        self.drawer_tab = DrawerTab::Review;
        self.active_lens = StageLens::Game;
        self.sync_stage_rect(turn)
    }

    fn set_review_mode_live(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(patch_id) = self.open_review_patch_id else {
            return Ok(());
        };
        self.active_lens = StageLens::Review { patch_id, live_preview: true };
        if let Some(patch) = self.stage_hub.patches.iter().find(|item| item.id == patch_id)
            && !patch.previewing
        {
            Self::send_stage_command(&StageBusCommand::TogglePreviewPatch(patch_id), turn)?;
        }
        self.sync_stage_rect(turn)
    }

    fn select_drawer_queue(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_tab = DrawerTab::Queue;
        self.sync_stage_rect(turn)
    }

    fn select_drawer_review(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_tab = DrawerTab::Review;
        if self.open_review_patch_id.is_none()
            && let Some(first) = self.stage_hub.patches.first()
        {
            self.open_review_patch_id = Some(first.id);
            self.refresh_review_view_cache();
        }
        self.drawer_expanded = true;
        self.drawer_width = self.drawer_width.max(styles::QUEUE_PANE_EXPANDED_WIDTH_PIXELS);
        self.sync_stage_rect(turn)
    }

    fn select_drawer_files(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.drawer_tab = DrawerTab::Files;
        self.drawer_expanded = true;
        self.drawer_width = self.drawer_width.max(styles::QUEUE_PANE_EXPANDED_WIDTH_PIXELS);
        if self.file_dir_stack.is_empty() {
            self.request_file_browser_root(turn)?;
        }
        self.sync_stage_rect(turn)
    }

    fn file_browser_refresh(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.request_file_browser_root(turn)
    }

    fn file_browser_up(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.file_dir_stack.len() <= 1 {
            return Ok(());
        }
        self.file_dir_stack.pop();
        if let Some((label, tree)) = self.file_dir_stack.last().cloned() {
            self.request_tree_artifact(label, tree, false, turn)?;
        }
        Ok(())
    }

    fn file_browser_back(&mut self) {
        self.file_open_path = None;
        self.file_open_lines.clear();
        self.refresh_file_view_cache();
        self.file_status = text!("{} items", self.file_entries.len());
    }

    fn file_browser_open(&mut self, turn: &mut Turn<'_, Self>, index: u64) -> Result<(), Fault> {
        let Some(entry) = self.file_entries.iter().find(|item| item.index == index).cloned() else {
            return Ok(());
        };
        if let Some(tree) = entry.tree {
            return self.request_tree_artifact(entry.name, tree, true, turn);
        }
        if let Some(blob) = entry.blob {
            let mut full_path = String::new();
            for (idx, (seg, _)) in self.file_dir_stack.iter().enumerate() {
                if idx > 0 {
                    if !full_path.is_empty() {
                        full_path.push('/');
                    }
                    full_path.push_str(seg.as_str());
                }
            }
            if !full_path.is_empty() {
                full_path.push('/');
            }
            full_path.push_str(entry.name.as_str());
            self.drawer_expanded = true;
            self.sync_stage_rect(turn)?;
            return self.request_file_artifact(Str::from_owned(full_path), blob, turn);
        }
        Ok(())
    }

    fn close_patch_review(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(patch_id) = self.open_review_patch_id.take() {
            self.refresh_review_view_cache();
            if self.stage_hub.patches.iter().any(|item| item.id == patch_id && item.previewing) {
                Self::send_stage_command(&StageBusCommand::TogglePreviewPatch(patch_id), turn)?;
            }
            if matches!(self.active_lens, StageLens::Review { .. }) {
                self.active_lens = StageLens::Game;
            }
        }
        self.sync_stage_rect(turn)
    }

    fn merge_open_review_patch(&mut self) {
        if let Some(patch_id) = self.open_review_patch_id {
            self.ask_main_to_merge_patch(patch_id);
        }
    }

    fn discard_open_review_patch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(patch_id) = self.open_review_patch_id else {
            return Ok(());
        };
        self.discard_patch(turn, patch_id)
    }

    fn select_demo_lens(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        if self.open_demo_lenses.iter().any(|lens| lens.id == id) {
            self.active_lens = StageLens::Demo { id };
            self.sync_stage_rect(turn)?;
        }
        Ok(())
    }

    fn close_demo_lens(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        if let Some(pos) = self.open_demo_lenses.iter().position(|lens| lens.id == id) {
            let removed = self.open_demo_lenses.remove(pos);
            if !self.closed_demo_lenses.iter().any(|l| l.id == removed.id) {
                self.closed_demo_lenses.push(removed);
            }
        }
        if matches!(self.active_lens, StageLens::Demo { id: active } if active == id) {
            self.active_lens = StageLens::Game;
        }
        self.sync_stage_rect(turn)
    }

    fn dec_demo_param_a(&mut self) {
        self.adjust_active_demo_lens(-2, 0);
    }

    fn inc_demo_param_a(&mut self) {
        self.adjust_active_demo_lens(2, 0);
    }

    fn dec_demo_param_b(&mut self) {
        self.adjust_active_demo_lens(0, -2);
    }

    fn inc_demo_param_b(&mut self) {
        self.adjust_active_demo_lens(0, 2);
    }

    fn send_demo_to_main(&mut self) {
        let Some(lens) = self.active_demo_lens().cloned() else {
            return;
        };
        let stage = stage_display_name(lens.stage.as_str(), &self.stage_hub.stages);
        self.state.type_line(format!(
            "Apply {} values to {}: {} = {}, {} = {}.",
            lens.title.as_str(),
            stage,
            lens.param_a_label.as_str(),
            lens.param_a_value,
            lens.param_b_label.as_str(),
            lens.param_b_value,
        ));
        self.sync_draft_doc();
        self.focus_line();
    }

    fn send_queued_message_now(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        let Some(pos) = self.queued_messages.iter().position(|item| item.id == id) else {
            return Ok(());
        };
        let queued = self.queued_messages.remove(pos);
        if self.is_waiting() {
            self.interrupt_active_turn(turn)?;
        }
        self.dispatch_queued_message(queued, turn)?;
        self.focus_line();
        Ok(())
    }

    fn remove_queued_message(&mut self, id: u64) {
        self.queued_messages.retain(|item| item.id != id);
        self.focus_line();
    }

    fn remove_attachment_chip(&mut self, encoded_id: u64) {
        let tag = encoded_id & !CHIP_PAYLOAD_MASK;
        let payload = encoded_id & CHIP_PAYLOAD_MASK;
        if tag == PIN_CHIP_TAG {
            if let Ok(pin_id) = u32::try_from(payload)
                && let Some(pos) = self.pins.iter().position(|held| held.pin.id == pin_id)
            {
                let removed = self.pins.remove(pos);
                let cleaned = strip_token_from_draft(self.state.draft(), removed.pin.label.as_str());
                self.state.type_line(cleaned);
                self.sync_draft_doc();
            }
        } else if tag == STROKE_CHIP_TAG {
            if let Ok(index) = usize::try_from(payload)
                && index < self.strokes.len()
            {
                let _ = self.strokes.remove(index);
            }
        } else if tag == REC_CHIP_TAG {
            self.recordings.retain(|seq| (seq.id & CHIP_PAYLOAD_MASK) != payload);
        }
        self.settle_focus();
    }

    fn toggle_queue_drawer(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.close_popovers();
        if self.state.visibility() == Visibility::Minimized {
            self.queue_open = true;
            return self.enter_direct_mode(turn);
        }
        self.queue_open = !self.queue_open;
        self.sync_stage_rect(turn)
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn seed_demo_queue(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        Self::send_stage_command(&StageBusCommand::SeedDemoQueue, turn)
    }

    fn toggle_worker_expand(&mut self, id: u64) {
        self.expanded_worker_id = if self.expanded_worker_id == Some(id) {
            None
        } else {
            Some(id)
        };
    }

    fn toggle_patch_expand(&mut self, id: u64) {
        self.expanded_patch_id = if self.expanded_patch_id == Some(id) {
            None
        } else {
            Some(id)
        };
    }

    fn cancel_worker(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        if self.expanded_worker_id == Some(id) {
            self.expanded_worker_id = None;
        }
        Self::send_stage_command(&StageBusCommand::CancelWorker(id), turn)
    }

    fn ask_main_about_worker(&mut self, id: u64) {
        let Some(job) = self.stage_hub.workers.iter().find(|item| item.id == id) else {
            return;
        };
        let stage = stage_display_name(job.stage.as_str(), &self.stage_hub.stages);
        self.state.type_line(format!("Adjust worker #{} on {} ({}): ", job.id, stage, job.intent.as_str()));
        self.sync_draft_doc();
        self.focus_line();
    }

    fn stop_preview_patch(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(id) = self.previewing_patch().map(|patch| patch.id) else {
            return Ok(());
        };
        if matches!(self.active_lens, StageLens::Review { patch_id, live_preview: true } if patch_id == id) {
            self.active_lens = StageLens::Review { patch_id: id, live_preview: false };
        }
        Self::send_stage_command(&StageBusCommand::TogglePreviewPatch(id), turn)?;
        self.sync_stage_rect(turn)
    }

    fn ask_main_to_merge_patch(&mut self, id: u64) {
        let Some(patch) = self.stage_hub.patches.iter().find(|item| item.id == id) else {
            return;
        };
        let stage = stage_display_name(patch.stage.as_str(), &self.stage_hub.stages);
        let note = match patch.merge_status {
            MergeStatus::Clean => "it is marked clean",
            MergeStatus::Overlaps => "resolve any overlapping hunks carefully before applying",
        };
        self.state.type_line(format!(
            "Review, merge, and apply queued patch '{}' from {} onto {} ({}).",
            patch.title.as_str(),
            patch.branch.as_str(),
            stage,
            note,
        ));
        self.sync_draft_doc();
        self.focus_line();
    }

    fn discard_patch(&mut self, turn: &mut Turn<'_, Self>, id: u64) -> Result<(), Fault> {
        if self.expanded_patch_id == Some(id) {
            self.expanded_patch_id = None;
        }
        if self.open_review_patch_id == Some(id) {
            self.open_review_patch_id = None;
            if matches!(self.active_lens, StageLens::Review { .. }) {
                self.active_lens = StageLens::Game;
            }
            self.refresh_review_view_cache();
        }
        Self::send_stage_command(&StageBusCommand::DiscardPatch(id), turn)?;
        self.sync_stage_rect(turn)
    }

    fn typed(&mut self, text: String) {
        self.state.type_line(text);
        self.release_unnamed_pins();
        self.sync_draft_doc();
    }

    fn submitted(&mut self, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if self.state.waits() {
            if !self.ready_to_send() {
                self.stop_active_turn(turn)?;
                return Ok(());
            }
            let attachments = self.format_attachments();
            let text = self.compose_outbound_text();
            let strokes = mem::take(&mut self.strokes);
            let pins = self.picked_pins();
            let media = self.collect_recording_media();
            let id = self.next_queued_message_id;
            self.next_queued_message_id = self.next_queued_message_id.saturating_add(1);
            self.queued_messages.push(QueuedMessage { id, text, attachments, strokes, pins, media });
            self.state.type_line(String::new());
            self.draft_doc = Document::default();
            self.clear_submitted_markup();
            self.tool = ToolMode::None;
            return Ok(());
        }

        if self.try_local_slash_command(turn)? {
            return Ok(());
        }

        let attachments = self.format_attachments();
        let recording_media = self.collect_recording_media();
        if (!self.state.has_draft() && self.has_attachments()) || !self.recordings.is_empty() {
            self.state.type_line(String::from(self.compose_outbound_text().as_str()));
        }
        let sent_text = Str::copy_str(self.state.draft().trim());
        if self.state.submit() == Submission::Asked {
            let now_secs = turn.wall_time().secs();
            self.wall_now_secs = now_secs;
            self.draft_doc = Document::default();
            let user_id = self.thread.asked(sent_text.clone(), attachments.clone(), now_secs);
            let session = match self.request_session(turn)? {
                Ok(session) => session,
                Err(refused) => {
                    self.thread.notice(text!("**This desk cannot open a session:** {refused}"), now_secs);
                    self.state.settle();
                    return Ok(());
                }
            };
            let requested = DeskRequested {
                session,
                text: sent_text,
                viewport: self.ui.logical_size(),
                strokes: self.strokes.clone(),
                pins: self.picked_pins(),
                media: recording_media,
            };
            self.chat_open = true;
            self.sent_attachments = attachments;
            self.tool = ToolMode::None;
            self.preview = None;
            turn.subscribe::<Tick>();
            self.submit_or_capture(user_id, requested, self.window, turn)?;
        }

        Ok(())
    }

    fn settle_focus(&mut self) {
        if self.tool.captures() || !self.markdown_raw || self.any_popover_open() {
            let _ = self.ui.clear_focus();
        } else {
            self.focus_line();
        }
    }

    fn toggle_paint(&mut self) {
        self.preview = None;
        self.tool = if self.tool.is_paint() {
            ToolMode::None
        } else {
            ToolMode::Pen
        };
        self.settle_focus();
    }

    fn select_pen(&mut self) {
        self.preview = None;
        self.tool = if self.tool == ToolMode::Pen {
            ToolMode::None
        } else {
            ToolMode::Pen
        };
        self.settle_focus();
    }

    fn select_arrow(&mut self) {
        self.preview = None;
        self.tool = if self.tool == ToolMode::Arrow {
            ToolMode::None
        } else {
            ToolMode::Arrow
        };
        self.settle_focus();
    }

    fn select_box(&mut self) {
        self.preview = None;
        self.tool = if self.tool == ToolMode::Box {
            ToolMode::None
        } else {
            ToolMode::Box
        };
        self.settle_focus();
    }

    fn toggle_pick(&mut self) {
        self.preview = None;
        self.tool = if self.tool == ToolMode::Pick {
            ToolMode::None
        } else {
            ToolMode::Pick
        };
        self.settle_focus();
    }

    fn toggle_inspect(&mut self) {
        self.preview = None;
        if self.tool == ToolMode::Inspect {
            self.tool = ToolMode::None;
            self.xray_leave();
        } else {
            self.tool = ToolMode::Inspect;
        }
        self.settle_focus();
    }

    fn toggle_markdown(&mut self) {
        self.markdown_raw = !self.markdown_raw;
        self.sync_draft_doc();
        self.settle_focus();
    }

    #[allow(clippy::unused_self, reason = "called via self.method() from view! markup")]
    fn link_clicked(&mut self, _: String) {}

    fn edit_markdown(&mut self) {
        self.markdown_raw = true;
        self.focus_line();
    }

    fn pick_ink_0(&mut self) {
        self.ink = 0;
        self.settle_focus();
    }

    fn pick_ink_1(&mut self) {
        self.ink = 1;
        self.settle_focus();
    }

    fn pick_ink_2(&mut self) {
        self.ink = 2;
        self.settle_focus();
    }

    fn pick_ink_3(&mut self) {
        self.ink = 3;
        self.settle_focus();
    }

    fn undo_last_stroke(&mut self) {
        self.undo_stroke();
        self.settle_focus();
    }

    fn clear_markup(&mut self) {
        self.strokes.clear();
        self.undone_strokes.clear();
        self.preview = None;
        self.pins.clear();
        self.recordings.clear();
        self.settle_focus();
    }

    fn toggle_tools(&mut self, id: u64) {
        self.thread.toggle_tools(id);
    }

    /// Handles pointer events raised by `MarkupCanvas`, `GripHandle`, and `InspectOverlay`.
    #[allow(clippy::needless_pass_by_value, reason = "aethereal_ui::events passes owned String payload")]
    fn on_canvas(&mut self, turn: &mut Turn<'_, Self>, payload: String) -> Result<(), Fault> {
        if payload == "stage_click" {
            self.close_popovers();
            let _ = self.ui.clear_focus();
            if self.is_on_playable_stage() && self.active_stage_paused() {
                self.set_stage_paused(false, turn)?;
            }
            return Ok(());
        }

        let Some((kind, rest)) = payload.split_once(':') else {
            return Ok(());
        };

        if kind == "g" {
            self.handle_grip_event(rest);
            return Ok(());
        }

        if kind == "r" {
            return self.handle_resize_event(rest, turn);
        }

        if kind == "q" {
            return self.handle_drawer_resize_event(rest, turn);
        }

        if kind == "v" {
            self.handle_void_drawer_drag(rest);
            return Ok(());
        }

        if kind == "w" {
            return self.handle_window_chrome_event(rest, turn);
        }

        if kind == "ix" {
            self.xray_leave();
            return Ok(());
        }

        if kind == "ih" || kind == "ip" {
            let Some((xs, ys)) = rest.split_once(',') else {
                return Ok(());
            };
            let (Ok(x), Ok(y)) = (xs.parse::<f32>(), ys.parse::<f32>()) else {
                return Ok(());
            };
            let pt = Vec2::new(x, y);
            if kind == "ih" {
                return self.xray_hover(pt, turn);
            }
            return self.xray_pick(pt, turn);
        }

        let Some((xs, ys)) = rest.split_once(',') else {
            return Ok(());
        };
        let (Ok(x), Ok(y)) = (xs.parse::<f32>(), ys.parse::<f32>()) else {
            return Ok(());
        };
        let pt = Vec2::new(x, y);

        match kind {
            "p" => {
                self.drop_spot(pt);
                if self.recording.active {
                    let label = self.pins.last().map_or_else(|| Str::from_static("pin"), |h| h.pin.label.clone());
                    self.record_step_frame(text!("pin {label}"), turn)?;
                }
            }
            "d" => {
                self.preview = match self.tool {
                    ToolMode::Pen => Some(Stroke::Pen { ink: self.ink, points: vec![pt] }),
                    ToolMode::Arrow => Some(Stroke::Arrow { ink: self.ink, start: pt, end: pt }),
                    ToolMode::Box => Some(Stroke::Box { ink: self.ink, start: pt, end: pt }),
                    ToolMode::None | ToolMode::Pick | ToolMode::Inspect => None,
                };
            }
            "m" => match &mut self.preview {
                Some(Stroke::Pen { points, .. }) => points.push(pt),
                Some(Stroke::Arrow { end, .. } | Stroke::Box { end, .. }) => *end = pt,
                None => {}
            },
            "u" => {
                if let Some(mut done) = self.preview.take() {
                    let stroke_kind = match &mut done {
                        Stroke::Pen { points, .. } => {
                            points.push(pt);
                            "Pen"
                        }
                        Stroke::Arrow { end, .. } => {
                            *end = pt;
                            "Arrow"
                        }
                        Stroke::Box { end, .. } => {
                            *end = pt;
                            "Box"
                        }
                    };
                    self.strokes.push(done);
                    self.undone_strokes.clear();
                    if self.recording.active {
                        self.record_step_frame(text!("markup {stroke_kind}"), turn)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn minimize(&mut self) {
        self.tool = ToolMode::None;
        self.preview = None;
        self.state.minimize();
    }

    fn restore(&mut self) {
        self.state.restore();
        self.focus_line();
    }
}

impl Desk {
    fn adjust_active_demo_lens(&mut self, delta_a: i32, delta_b: i32) {
        let StageLens::Demo { id } = self.active_lens else {
            return;
        };
        if let Some(lens) = self.open_demo_lenses.iter_mut().find(|item| item.id == id) {
            lens.param_a_value = (lens.param_a_value + delta_a).clamp(lens.param_a_min, lens.param_a_max);
            lens.param_b_value = (lens.param_b_value + delta_b).clamp(lens.param_b_min, lens.param_b_max);
        }
    }

    fn enqueue_animated_step(&mut self, count: u32, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(active) = self.stage_hub.active_stage.clone() else {
            return Ok(());
        };
        self.set_stage_paused(true, turn)?;
        if let Some(state) = self.stage_hub.stages.iter_mut().find(|item| item.id == active) {
            state.tick = state.tick.saturating_add(1);
        }
        Self::send_stage_command(&StageBusCommand::StepFrames(1), turn)?;
        let remaining = count.saturating_sub(1);
        if remaining > 0 {
            if self.pending_step_stage.as_ref() == Some(&active) {
                self.pending_step_frames = self.pending_step_frames.saturating_add(remaining);
            } else {
                self.pending_step_stage = Some(active);
                self.pending_step_frames = remaining;
            }
            turn.subscribe::<Tick>();
        } else if self.recording.active {
            self.record_step_frame(text!("step +{count}"), turn)?;
        }
        Ok(())
    }

    fn step_stage_frames(&mut self, count: u32, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        let Some(active) = self.stage_hub.active_stage.clone() else {
            return Ok(());
        };
        self.set_stage_paused(true, turn)?;
        if let Some(state) = self.stage_hub.stages.iter_mut().find(|item| item.id == active) {
            state.tick = state.tick.saturating_add(u64::from(count));
        }
        Self::send_stage_command(&StageBusCommand::StepFrames(count), turn)?;
        if self.recording.active {
            self.record_step_frame(text!("step +{count}"), turn)?;
        }
        Ok(())
    }
}

#[actor(
    parent = Anywhere,
    key = u64,
    depends(Journal, Reactors, AcpSessions, Tools, StageBus),
    with(aethereal_ui::screen)
)]
impl Desk {
    fn begin(config: PinConfig, turn: &mut Beginning<'_, Self>) -> Result<Self, Fault> {
        let window = match config.frame {
            Frame::Main(window) => Some(window),
            Frame::Texture(_) | Frame::Compute(_) => None,
        };
        let target = Target::of::<Interface>(config.frame);
        let ui = Screen::begin(target, config.viewport, turn)?;
        let initial_stage_hub =
            StageHubSnapshot { active_stage: Some(Str::from_static("pong")), ..StageHubSnapshot::default() };
        let theme = WorkbenchTheme::default();
        let mut desk = Self {
            ui,
            theme,
            rail_side: RailSide::default(),
            stage_menu_open: false,
            prefs_menu_open: false,
            effort_menu_open: false,
            add_project_menu_open: false,
            add_lens_menu_open: false,
            queue_open: false,
            drawer_tab: DrawerTab::Queue,
            drawer_expanded: false,
            drawer_width: styles::QUEUE_PANE_WIDTH_PIXELS,
            sidebar_width: styles::SIDEBAR_WIDTH_PIXELS,
            ui_scale_percent: 100,
            collapsed_review_files: Vec::new(),
            pending_step_frames: 0,
            pending_step_stage: None,
            file_branch: Str::from_static("engine/deployed"),
            file_dir_stack: Vec::new(),
            file_entries: Vec::new(),
            file_open_path: None,
            file_open_lines: Vec::new(),
            file_markdown_rendered: true,
            file_status: Str::from_static("Ready"),
            effort: EffortLevel::default(),
            anchor: DockAnchor::default(),
            open_review_patch_id: None,
            open_demo_lenses: Vec::new(),
            closed_demo_lenses: Vec::new(),
            next_demo_lens_id: 1,
            active_lens: StageLens::Game,
            expanded_worker_id: None,
            expanded_patch_id: None,
            stage_rect_synced: false,
            last_stage_rect: None,
            state: DeskState::default(),
            now_nanos: 0,
            wall_now_secs: turn.wall_time().secs(),
            tool: ToolMode::None,
            ink: 0,
            strokes: Vec::new(),
            undone_strokes: Vec::new(),
            preview: None,
            pins: Vec::new(),
            recording: RecordingSession::default(),
            recordings: Vec::new(),
            next_recording_id: 1,
            pinned_as: Some(text!("{}", config.name)),
            next_pin: 1,
            sent_attachments: Str::empty(),
            markdown_raw: true,
            thread: Thread::default(),
            draft_doc: Document::default(),
            chat_open: true,
            drag_pos: None,
            drag_target: None,
            drawer_cache: Ephemeral::default(),
            runtime_sync: Ephemeral::default(),
            xray: Ephemeral::default(),
            void_drawer_pos: None,
            void_drawer_drag_offset: None,
            window,
            window_mode: Mode::Windowed,
            window_focused: true,
            id: DeskId(text!("{}", config.name)),
            link: DeskLink::default(),
            stage_hub: initial_stage_hub,
            queued_messages: Vec::new(),
            next_queued_message_id: 1,
        };
        let initial_rect = desk.computed_stage_rect();
        desk.stage_rect_synced = true;
        desk.last_stage_rect = initial_rect;
        desk.focus_line();
        if let Some(window_id) = window {
            turn.to(path::<Window>(window_id)).send(&WindowSubscribe)?;
        }
        Self::connect_runtime(&desk.id, initial_rect, theme.is_dark(), turn)?;
        desk.runtime_sync.genesis_in_flight = true;

        Ok(desk)
    }

    #[on]
    fn tick(&mut self, tick: Tick, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.now_nanos = tick.elapsed_nanos;
        let secs = turn.wall_time().secs();
        if secs != 0 {
            self.wall_now_secs = secs;
        }
        if !self.needs_tick() {
            turn.unsubscribe::<Tick>();
            return Ok(());
        }
        if self.pending_step_frames > 0 {
            let still_same = self.pending_step_stage.is_some()
                && self.stage_hub.active_stage == self.pending_step_stage
                && self.active_stage_paused();
            if still_same {
                if let Some(active) = self.stage_hub.active_stage.clone()
                    && let Some(state) = self.stage_hub.stages.iter_mut().find(|item| item.id == active)
                {
                    state.tick = state.tick.saturating_add(1);
                }
                Self::send_stage_command(&StageBusCommand::StepFrames(1), turn)?;
                self.pending_step_frames = self.pending_step_frames.saturating_sub(1);
                if self.pending_step_frames == 0 {
                    self.pending_step_stage = None;
                    if self.recording.active {
                        self.record_step_frame(Str::from_static("animated step"), turn)?;
                    }
                }
            } else {
                self.pending_step_frames = 0;
                self.pending_step_stage = None;
            }
        }

        Ok(())
    }

    #[tell]
    fn stage_hub_snapshot(&mut self, snapshot: StageHubSnapshot, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        if let Some(worker_id) = self.expanded_worker_id
            && !snapshot.workers.iter().any(|job| job.id == worker_id)
        {
            self.expanded_worker_id = None;
        }
        if let Some(patch_id) = self.expanded_patch_id
            && !snapshot.patches.iter().any(|patch| patch.id == patch_id)
        {
            self.expanded_patch_id = None;
        }
        if let Some(review_id) = self.open_review_patch_id
            && !snapshot.patches.iter().any(|patch| patch.id == review_id)
        {
            self.open_review_patch_id = None;
            if matches!(self.active_lens, StageLens::Review { .. }) {
                self.active_lens = StageLens::Game;
            }
        }
        self.stage_hub = snapshot;
        self.refresh_review_view_cache();
        self.sync_stage_rect(turn)
    }

    #[tell]
    fn unpin(&mut self, _: Unpin, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        turn.close();

        Ok(())
    }

    #[tell]
    fn journal_advanced(&mut self, _: Advanced, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_journal_advanced(turn)
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor handler signature returns Result")]
    fn stream_event(&mut self, event: AcpStreamEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_stream_event(event, turn);

        Ok(())
    }

    #[answer]
    fn head_is(&mut self, (answered, _): (Answered<HeadIs>, DeskHead), turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_head_is(&answered, turn)
    }

    #[answer]
    fn appended(
        &mut self,
        (answered, _): (Answered<Appended>, DeskAppend),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_appended(&answered, turn)
    }

    #[tell]
    #[allow(clippy::unnecessary_wraps, reason = "actor handler signature returns Result")]
    fn tools_sheets(&mut self, sheets: Sheets, _: &mut Turn<'_, Self>) -> Result<(), Fault> {
        self.on_tools_sheets(&sheets);

        Ok(())
    }

    #[answer]
    fn tool_called(
        &mut self,
        (answered, kind): (Answered<Called>, DeskToolCall),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match kind {
            DeskToolCall::Capture => self.on_capture_called(answered, turn),
            DeskToolCall::RecordFrame { session_id, frame_index } => {
                Self::on_record_frame_called(session_id, frame_index, answered, turn)
            }
        }
    }

    #[answer]
    fn media_staged(
        &mut self,
        (answered, kind): (Answered<Staged>, DeskStageMedia),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        match kind {
            DeskStageMedia::Prompt => self.on_media_staged(&answered, turn),
            DeskStageMedia::RecordFrame { session_id, frame_index } => {
                self.on_record_frame_staged(session_id, frame_index, &answered);
                Ok(())
            }
        }
    }

    #[answer]
    fn view_queried(
        &mut self,
        (answered, context): (Answered<ViewQueried>, DeskQuery),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_view_queried(answered, context, turn)
    }

    #[answer]
    #[allow(clippy::unnecessary_wraps, reason = "actor answer handler returns Result")]
    fn artifact_read(
        &mut self,
        (answered, reading): (Answered<ArtifactRead>, DeskArtifactRead),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.on_artifact_read(answered, reading, turn);
        Ok(())
    }

    #[tell]
    fn window_event(&mut self, event: WindowEvent, turn: &mut Turn<'_, Self>) -> Result<(), Fault> {
        match event {
            WindowEvent::Moded(mode) => {
                if self.window_mode != mode {
                    self.window_mode = mode;
                    self.sync_stage_rect(turn)?;
                }
            }
            WindowEvent::FocusGained => self.window_focused = true,
            WindowEvent::FocusLost => self.window_focused = false,
            _ => {}
        }
        Ok(())
    }

    #[answer]
    #[allow(clippy::unnecessary_wraps, reason = "actor answer handler returns Result")]
    fn window_mode_set(
        &mut self,
        _: (Answered<ModeSet>, DeskWindowMode),
        _turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        Ok(())
    }

    #[answer]
    #[allow(clippy::unnecessary_wraps, reason = "actor answer handler returns Result")]
    fn window_closed(
        &mut self,
        _: (Answered<Closed>, DeskWindowClose),
        _turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        Ok(())
    }

    #[answer]
    fn inspected_pixel(
        &mut self,
        (answered, ctx): (Answered<Inspected>, DeskInspectPixel),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_inspected_pixel(&answered, ctx, turn)
    }

    #[answer]
    fn described_entry(
        &mut self,
        (answered, ctx): (Answered<EntryDescribed>, DeskDescribeEntry),
        turn: &mut Turn<'_, Self>,
    ) -> Result<(), Fault> {
        self.handle_described_entry(&answered, &ctx, turn)
    }
}

impl Upgrades for Desk {
    fn upgrade(&self) -> Upgrade {
        Upgrade::Now
    }

    fn take_over(old: Portable<Self>) -> Result<Self, TakeOverError> {
        let state: DeskState = old.form.state.ok().flatten().unwrap_or_default();
        let draft_doc = old.form.draft_doc.ok().flatten().unwrap_or_else(|| Document::new(state.draft()));
        let thread = old.form.thread.ok().flatten().unwrap_or_default();

        let mut desk = Self {
            ui: old.form.ui?.ok_or_else(|| TakeOverError::missing("ui"))?,
            theme: old.form.theme.ok().flatten().unwrap_or_default(),
            rail_side: old.form.rail_side.ok().flatten().unwrap_or_default(),
            stage_menu_open: old.form.stage_menu_open.ok().flatten().unwrap_or(false),
            prefs_menu_open: old.form.prefs_menu_open.ok().flatten().unwrap_or(false),
            effort_menu_open: false,
            add_project_menu_open: false,
            add_lens_menu_open: false,
            queue_open: old.form.queue_open.ok().flatten().unwrap_or(false),
            drawer_tab: old.form.drawer_tab.ok().flatten().unwrap_or_default(),
            drawer_expanded: old.form.drawer_expanded.ok().flatten().unwrap_or(false),
            drawer_width: old.form.drawer_width.ok().flatten().unwrap_or(styles::QUEUE_PANE_WIDTH_PIXELS).max(260.0),
            sidebar_width: old
                .form
                .sidebar_width
                .ok()
                .flatten()
                .unwrap_or(styles::SIDEBAR_WIDTH_PIXELS)
                .max(styles::SIDEBAR_WIDTH_PIXELS),
            ui_scale_percent: old.form.ui_scale_percent.ok().flatten().unwrap_or(100),
            collapsed_review_files: old.form.collapsed_review_files.ok().flatten().unwrap_or_default(),
            pending_step_frames: 0,
            pending_step_stage: None,
            file_branch: old.form.file_branch.ok().flatten().unwrap_or_else(|| Str::from_static("engine/deployed")),
            file_dir_stack: old.form.file_dir_stack.ok().flatten().unwrap_or_default(),
            file_entries: old.form.file_entries.ok().flatten().unwrap_or_default(),
            file_open_path: old.form.file_open_path.ok().flatten().flatten(),
            file_open_lines: old.form.file_open_lines.ok().flatten().unwrap_or_default(),
            file_markdown_rendered: old.form.file_markdown_rendered.ok().flatten().unwrap_or(true),
            file_status: old.form.file_status.ok().flatten().unwrap_or_else(|| Str::from_static("Ready")),
            effort: old.form.effort.ok().flatten().unwrap_or_default(),
            anchor: old.form.anchor.ok().flatten().unwrap_or_default(),
            open_review_patch_id: old.form.open_review_patch_id.ok().flatten().flatten(),
            open_demo_lenses: old.form.open_demo_lenses.ok().flatten().unwrap_or_default(),
            closed_demo_lenses: old.form.closed_demo_lenses.ok().flatten().unwrap_or_default(),
            next_demo_lens_id: old.form.next_demo_lens_id.ok().flatten().unwrap_or(1),
            active_lens: old.form.active_lens.ok().flatten().unwrap_or_default(),
            expanded_worker_id: old.form.expanded_worker_id.ok().flatten().flatten(),
            expanded_patch_id: old.form.expanded_patch_id.ok().flatten().flatten(),
            stage_rect_synced: false,
            last_stage_rect: None,
            state,
            now_nanos: old.form.now_nanos.ok().flatten().unwrap_or(0),
            wall_now_secs: old.form.wall_now_secs.ok().flatten().unwrap_or(0),
            tool: old.form.tool.ok().flatten().unwrap_or_default(),
            ink: old.form.ink.ok().flatten().unwrap_or(0),
            strokes: old.form.strokes.ok().flatten().unwrap_or_default(),
            undone_strokes: old.form.undone_strokes.ok().flatten().unwrap_or_default(),
            preview: None,
            pins: old.form.pins.ok().flatten().unwrap_or_default(),
            recording: old.form.recording.ok().flatten().unwrap_or_default(),
            recordings: old.form.recordings.ok().flatten().unwrap_or_default(),
            next_recording_id: old.form.next_recording_id.ok().flatten().unwrap_or(1),
            pinned_as: old.form.pinned_as.ok().flatten().flatten(),
            next_pin: old.form.next_pin.ok().flatten().unwrap_or(1),
            sent_attachments: old.form.sent_attachments.ok().flatten().unwrap_or_default(),
            markdown_raw: old.form.markdown_raw.ok().flatten().unwrap_or(true),
            thread,
            draft_doc,
            chat_open: old.form.chat_open.ok().flatten().unwrap_or(true),
            drag_pos: None,
            drag_target: None,
            drawer_cache: Ephemeral::default(),
            runtime_sync: Ephemeral::default(),
            xray: Ephemeral::default(),
            void_drawer_pos: old.form.void_drawer_pos.ok().flatten().flatten(),
            void_drawer_drag_offset: None,
            window: old.form.window.ok().flatten().flatten(),
            window_mode: old.form.window_mode.ok().flatten().unwrap_or(Mode::Windowed),
            window_focused: old.form.window_focused.ok().flatten().unwrap_or(true),
            id: old.form.id.ok().flatten().unwrap_or_else(|| DeskId(text!("desk"))),
            link: old.form.link.ok().flatten().unwrap_or_default(),
            stage_hub: old.form.stage_hub.ok().flatten().unwrap_or_default(),
            queued_messages: old.form.queued_messages.ok().flatten().unwrap_or_default(),
            next_queued_message_id: old.form.next_queued_message_id.ok().flatten().unwrap_or(1),
        };
        desk.refresh_file_view_cache();
        desk.refresh_review_view_cache();
        Ok(desk)
    }
}

#[cfg(aethereal_guest)]
aethereal_actor::guest!(Desk);
