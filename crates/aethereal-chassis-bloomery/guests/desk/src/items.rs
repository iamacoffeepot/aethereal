//! View-model item types, attachment chip previews, and pure formatting helpers for [`Desk`](crate::Desk).

use crate::pins::HeldPin;
use aethereal_bloomery_desk_ui::review::DiffLineKind;
use aethereal_bloomery_desk_ui::tool_group::{ToolGroup, ToolStatus};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_llm::MediaRef;
use aethereal_bloomery_stage::{StageState, WorkerJob, WorkerPhase};
use aethereal_bloomery_tree::Tree;
use aethereal_bloomery_views::{PickPin, PinTarget, Stroke};
use aethereal_data::{Plain, Rope, Str, text};
use aethereal_lattice::icons::Icon;
use aethereal_render::text::{Colour, Run};
use aethereal_ui::markdown::Blocks;

/// Bit tag encoding a pin chip id inside [`AttachmentChipItem::id`].
pub const PIN_CHIP_TAG: u64 = 1 << 48;
/// Bit tag encoding a stroke chip index inside [`AttachmentChipItem::id`].
pub const STROKE_CHIP_TAG: u64 = 2 << 48;
/// Bit tag encoding a recorded frame sequence chip id inside [`AttachmentChipItem::id`].
pub const REC_CHIP_TAG: u64 = 3 << 48;
/// Mask extracting the payload value beneath a chip tag.
pub const CHIP_PAYLOAD_MASK: u64 = (1 << 48) - 1;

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
pub fn format_time_ago(sent_seconds: u64, now_seconds: u64) -> Str {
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
pub fn format_exact_utc(seconds: u64) -> Str {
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
pub fn stage_display_name(stage_id: &str, stages: &[StageState]) -> String {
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
pub fn clamp_chip_label(raw: &str, max_chars: usize) -> Str {
    if raw.chars().count() <= max_chars {
        return Str::copy_str(raw);
    }
    let mut clipped: String = raw.chars().take(max_chars.saturating_sub(1)).collect();
    clipped.push('…');
    Str::from_owned(clipped)
}

/// Removes `token` from `draft` cleanly while collapsing redundant spaces around the removed token.
pub fn strip_token_from_draft(draft: &str, token: &str) -> String {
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
pub const fn ink_name(ink: u8) -> &'static str {
    match ink {
        0 => "Sakura Rose",
        1 => "Hanko Plum",
        2 => "Garden Lichen",
        _ => "Forge Amber",
    }
}

/// Formats rich hover preview `(title, detail)` metadata for one spatial or element pin chip.
pub fn pin_chip_preview(held: &HeldPin) -> (Str, Str) {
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
pub fn stroke_chip_preview(index: usize, stroke: &Stroke) -> (Str, Str) {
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
pub fn recording_chip_preview(seq: &RecordedSequence) -> (Str, Str) {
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
pub fn build_demo_lens(id: u64, stage_id: &str, stage_title: &str) -> EphemeralDemoLens {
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

/// Concise worker lifecycle phase label.
pub const fn worker_phase_label(phase: WorkerPhase) -> &'static str {
    match phase {
        WorkerPhase::Editing => "Editing",
        WorkerPhase::Compiling => "Compiling",
        WorkerPhase::Verifying => "Verifying",
        WorkerPhase::Done => "Done",
        WorkerPhase::Failed => "Failed",
    }
}

/// Formats a compact queue activity count (`2w · 2r`, `1 work`, `2 ready`, or empty).
pub fn format_activity_counts(worker_count: usize, patch_count: usize) -> Str {
    match (worker_count, patch_count) {
        (0, 0) => Str::empty(),
        (workers, 0) => text!("{workers} work"),
        (0, patches) => text!("{patches} ready"),
        (workers, patches) => text!("{workers}w · {patches}r"),
    }
}

/// Formats stacked tool-step rows for one worker card using Bloomery's `ToolStatus` semantics.
pub fn worker_step_items(job: &WorkerJob) -> Vec<WorkerStepItem> {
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
pub fn tool_call_items(group: &ToolGroup) -> Vec<ToolCallItem> {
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
