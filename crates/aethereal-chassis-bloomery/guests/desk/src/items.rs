//! View-model item types, attachment chip previews, and pure formatting helpers for [`Desk`](crate::Desk).

use crate::pins::HeldPin;
use aethereal_bloomery_desk_ui::code::CodeLineItem;
use aethereal_bloomery_desk_ui::styles::SabiTone;
use aethereal_bloomery_desk_ui::tool_group::{ActivityPill, PillTone, ToolGroup, ToolStatus};
use aethereal_bloomery_journal::{Blob, Ref};
use aethereal_bloomery_llm::MediaRef;
use aethereal_bloomery_stage::{AgentId, StageId, StageState, WorkerJob, WorkerPhase};
use aethereal_bloomery_tree::Tree;
use aethereal_bloomery_views::{PickPin, PinSource, PinTarget, PinViewer, Stroke};
use aethereal_data::{Plain, Rope, Str, text};
use aethereal_lattice::icons::Icon;
use aethereal_render::text::{Colour, Run};
use aethereal_ui::markdown::{Block, Blocks};
use aethereal_ui::prelude::SvgSource;

/// Bit tag encoding a pin chip id inside [`AttachmentChipItem::id`].
pub const PIN_CHIP_TAG: u64 = 1 << 48;
/// Bit tag encoding a stroke chip index inside [`AttachmentChipItem::id`].
pub const STROKE_CHIP_TAG: u64 = 2 << 48;
/// Bit tag encoding a recorded frame sequence chip id inside [`AttachmentChipItem::id`].
pub const REC_CHIP_TAG: u64 = 3 << 48;
/// Mask extracting the payload value beneath a chip tag.
pub const CHIP_PAYLOAD_MASK: u64 = (1 << 48) - 1;
/// High-bit tag identifying a local uninitialized `Draft` agent tab inside `AgentTabItem::key`.
pub const DRAFT_TAB_TAG: u64 = 1 << 62;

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

/// Active Center Well lens: Empty Workspace (0 tabs open) or a closable instanced App, Swarm, Review, Agent,
/// History, or File tab (Bloomery ADR-0008).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.desk.stage_lens")]
pub enum StageLens {
    /// No center tab is open: reveals Void's ocean on Void or the calm Empty Workspace surface on projects.
    #[default]
    Empty,
    /// Closable instanced runnable App tab showing the live Board-layer stage beneath its 42px contextual header bar.
    App,
    /// Interactive Center Stage Swarm Topology Map (`SwarmStage`).
    Swarm,
    /// Full-width Stage Well Code Review for `patch_id`, toggled between `Diff` (`false`) and `Live Preview` (`true`).
    Review { patch_id: u64, live_preview: bool },
    /// Full-width Stage Well Visual Review for a Swarm `TasteFork` or visual Stage Outcome (`DomainReviewCard`).
    SwarmReview,
    /// Full-width Stage Well Agent transcript view for `agent_id` while the dock snaps back to Main.
    Agent { agent_id: AgentId },
    /// Full-width Stage Well searchable `Recent` vs `Archived` agent history browser.
    History,
    /// Full-width Stage Well source and Markdown viewer for the active workspace file.
    File,
}

/// One custom stage action projected into the runnable [`AppStage`](crate::view::stage::AppStage) 42px header bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppActionItem {
    /// Zero-based index into the active stage's `actions` list.
    pub id: u64,
    /// Short human-readable label rendered inside the quiet hairline action button.
    pub label: Str,
}

/// Active content tab inside the generalized right-side Studio Drawer (`:desk/queue_drawer:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.desk.drawer_tab")]
pub enum DrawerTab {
    /// Multi-tab project agent chat.
    #[default]
    Chat,
    /// Multi-stage swarm graph inspector, Stage Outcomes, Board, and Advisor table.
    Swarm,
    /// Background workers & ready-to-review patches.
    Queue,
    /// Live workspace source tree & file viewer.
    Files,
    /// Per-project export targets (`.bloom` bundle, desktop/web/source targets).
    Export,
}

/// Scope filter inside the Queue drawer (`All Projects` vs. active project only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Plain)]
#[kind(name = "bloomery.desk.queue_filter")]
pub enum QueueFilter {
    All,
    #[default]
    CurrentProject,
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

/// View projection for one selectable branch inside the Files branch picker popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileBranchItem {
    pub index: u64,
    pub name: Str,
    pub active: bool,
}

/// View projection for one row in the Files tree with precomputed glyph, tint, and open-file highlight.
#[derive(Debug, Clone)]
pub struct FileEntryRow {
    pub index: u64,
    pub name: Str,
    pub is_dir: bool,
    pub active: bool,
    pub icon: SvgSource,
    pub icon_colour: Colour,
}

/// View projection for one instanced closable file tab inside the scrollable Center Stage lens strip.
#[derive(Debug, Clone)]
pub struct OpenFileTabItem {
    pub id: u64,
    pub label: Str,
    pub active: bool,
    pub icon: SvgSource,
    pub icon_colour: Colour,
}

/// First-class runnable app or typed asset bundle action recognized for one `Files` tree row (Bloomery ADR-0008).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FileTreeRowAction {
    #[default]
    None,
    /// Directory containing `bloom.toml` or a `bloom.toml` manifest itself (`Run`).
    RunApp,
    /// Directory containing `asset.json` (`Open`).
    OpenBundle,
}

impl FileTreeRowAction {
    /// Compact label displayed inside the quiet 1px neutral hairline inline row button.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::None => "",
            Self::RunApp => "Run",
            Self::OpenBundle => "Open",
        }
    }
}

/// View projection for one collapsible tree or filename-filtered row inside the Files `Tree` mode.
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools, reason = "flat declarative view! projection item")]
pub struct FileTreeRow {
    pub index: u64,
    pub label: Str,
    pub indent_pixels: f32,
    pub is_dir: bool,
    pub expanded: bool,
    pub show_file_spacer: bool,
    pub active: bool,
    pub icon: SvgSource,
    pub icon_colour: Colour,
    pub show_inline_action: bool,
    pub inline_action_label: Str,
}

/// View projection for one grouped file header or clickable match row inside the Files `Search` mode.
#[derive(Debug, Clone)]
pub struct ProjectSearchResultRow {
    pub key: u64,
    pub is_file_header: bool,
    pub file_label: Str,
    pub match_count_label: Str,
    pub icon: SvgSource,
    pub icon_colour: Colour,
    pub line_label: Str,
    pub snippet: Str,
    pub active: bool,
}

/// View projection for one mounted cross-branch link row in the Files pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileLinkRow {
    pub index: u64,
    pub label: Str,
    pub status_text: Str,
    pub needs_update: bool,
    pub follow: bool,
    pub follow_label: Str,
}

/// View projection for one numbered line of an open file in the Main-Stage File Viewer.
#[derive(Debug, Clone, PartialEq)]
pub struct FileLineItem {
    pub number: u64,
    pub gutter: Str,
    pub text: Str,
    pub runs: Vec<Run>,
    pub matched: bool,
    pub active_match: bool,
}

/// View projection for one clickable open-file search match preview row in the Files drawer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileSearchMatchItem {
    pub index: u64,
    pub line_number: u64,
    pub line_label: Str,
    pub snippet: Str,
    pub active: bool,
}

/// View projection for one nested workspace row underneath an expanded project in the left Projects Sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSubtabItem {
    pub key: u64,
    pub label: Str,
    pub active: bool,
}

/// View projection for one active project row inside the left Projects Sidebar.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::struct_excessive_bools, reason = "flat declarative view! projection item")]
pub struct ProjectSidebarItem {
    pub index: u64,
    pub id: StageId,
    pub title: Str,
    pub active: bool,
    pub disabled: bool,
    pub expanded: bool,
    pub renaming: bool,
    pub show_divider_after: bool,
    pub can_archive: bool,
    pub dot_colour: Colour,
    pub meta: Str,
    pub has_meta: bool,
    pub swarm_badge: Str,
    pub has_swarm_badge: bool,
    pub subtabs: Vec<ProjectSubtabItem>,
    pub agents: Vec<SidebarAgentItem>,
}

/// One open tab inside the pure Chat Agent Tab Bar.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::struct_excessive_bools, reason = "flat view-model flags read directly by view! markup")]
pub struct AgentTabItem {
    pub key: u64,
    pub agent_id: u64,
    pub is_draft: bool,
    pub is_main: bool,
    pub active: bool,
    pub can_close: bool,
    pub is_archived: bool,
    pub show_more_btn: bool,
    pub can_manage_live: bool,
    pub can_rename: bool,
    pub close_menu_label: Str,
    pub title: Str,
    pub branch_label: Str,
    pub dot_colour: Colour,
}

/// One selectable model row inside the composer Model picker with precomputed `(model, effort)` submenu keys.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools, reason = "flat view-model flags read directly by view! markup")]
pub struct ModelSubmenuItem {
    pub id: u64,
    pub label: Str,
    pub active: bool,
    pub effort_high_active: bool,
    pub effort_med_active: bool,
    pub effort_low_active: bool,
    pub high_key: u64,
    pub med_key: u64,
    pub low_key: u64,
}

/// One past or hibernated agent row inside the lightweight `⏱` Chat History popover.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryPopoverItem {
    pub id: u64,
    pub title: Str,
    pub status_label: Str,
    pub dot_colour: Colour,
    pub archived: bool,
}

/// View projection for one archived project row inside the collapsible Archived footer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchivedProjectItem {
    pub index: u64,
    pub id: StageId,
    pub title: Str,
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
    pub stage_label: Str,
    pub intent: Str,
    pub phase: WorkerPhase,
    pub failed: bool,
    pub steps_title: Str,
    pub steps: Vec<WorkerStepItem>,
    pub stream_preview: Str,
    pub has_stream_preview: bool,
    pub elapsed_label: Str,
    pub expanded: bool,
}

/// View projection for one queued patch card inside the Queue Pane.
#[allow(clippy::struct_excessive_bools, reason = "independent view-model flags for declarative markup")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchItem {
    pub id: u64,
    pub stage_label: Str,
    pub title: Str,
    pub files_touched: Str,
    pub clean: bool,
    pub merge_label: Str,
    pub added_label: Str,
    pub removed_label: Str,
    pub has_diff_stats: bool,
    pub has_override_alert: bool,
    pub override_label: Str,
    pub has_sabi_meta: bool,
    pub has_sabi_row: bool,
    pub sabi_meta: Str,
    pub reviewing: bool,
    pub previewing: bool,
}

/// View projection for one `sabi-cost` function bound row inside the Review Cost Ledger card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewCostRow {
    pub id: u64,
    pub fn_id: Str,
    pub bounds: Str,
    pub tier_label: Str,
    pub cert_prefix: Str,
    pub has_cert: bool,
    pub tone: SabiTone,
}

/// View projection for one `sabi-attention` audit item inside the Review Attention card.
#[allow(clippy::struct_excessive_bools, reason = "independent view-model flags for declarative markup")]
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewAttentionRow {
    pub id: u64,
    pub role_label: Str,
    pub role_tone: SabiTone,
    pub resolution_label: Str,
    pub resolution_tone: SabiTone,
    pub location: Str,
    pub has_location: bool,
    pub score_label: Str,
    pub summary: Str,
    pub summary_blocks: Blocks,
    pub override_reason: Str,
    pub override_blocks: Blocks,
    pub has_override_reason: bool,
    pub detail_trail: Str,
    pub detail_blocks: Blocks,
    pub has_detail_trail: bool,
    pub verdict_helpful: bool,
    pub verdict_noise: bool,
    pub verdict_taste: bool,
}

/// One captured frame entry inside an interactive step-recording session.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.recorded_frame")]
pub struct RecordedFrame {
    pub frame_index: u32,
    pub tick: u64,
    pub stage: StageId,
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
    pub stage: StageId,
    pub frames: Vec<RecordedFrame>,
}

/// One completed step-recording sequence attached as a dismissible `Rec Nf [x]` chip on the composer.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.recorded_sequence")]
pub struct RecordedSequence {
    pub id: u64,
    pub stage: StageId,
    pub frames: Vec<RecordedFrame>,
}

/// One individual dismissible attachment chip displayed above the composer with rich hover preview details.
#[derive(Debug, Clone, PartialEq)]
pub struct AttachmentChipItem {
    pub id: u64,
    pub icon: Icon,
    pub show_icon: bool,
    pub has_dot: bool,
    pub dot_colour: Colour,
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
    pub pin_sources: Vec<PinSource>,
    pub pin_viewers: Vec<PinViewer>,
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
/// One interleaved segment inside a chat message bubble containing at least one oversized fenced code block.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatSegmentItem {
    pub key: u64,
    pub prose_block: Option<Block>,
    pub is_code: bool,
    pub code_key: u64,
    pub language_label: Str,
    pub stats_label: Str,
    pub expanded: bool,
    pub toggle_label: Str,
    pub copy_label: Str,
    pub code_lines: Vec<CodeLineItem>,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::struct_excessive_bools, reason = "independent view-model flags for declarative markup")]
pub struct ChatItem {
    pub id: u64,
    pub is_user: bool,
    pub is_partner: bool,
    pub swirling: bool,
    pub text: Rope,
    pub blocks: Blocks,
    pub has_oversized_code: bool,
    pub segments: Vec<ChatSegmentItem>,
    pub attachments: Str,
    pub has_attachments: bool,
    pub time_ago: Str,
    pub exact_time: Str,
    pub is_prose: bool,
    pub is_tools: bool,
    pub is_note: bool,
    pub tools_open: bool,
    pub tools_title: Str,
    pub tools_tone: PillTone,
    pub tools_outcome: Str,
    pub tools_has_outcome: bool,
    pub tools_outcome_tone: PillTone,
    pub tools_pills: Vec<ActivityPill>,
    pub calls: Vec<ToolCallItem>,
    pub queued_patch_id: u64,
    pub has_queued_patch: bool,
    pub queued_patch_previewing: bool,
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

/// Short human-readable stage title from live [`StageState`], falling back to the project's deterministic codename.
#[must_use]
pub fn stage_display_name(stage: StageId, stages: &[StageState]) -> Str {
    if let Some(found) = stages.iter().find(|item| item.id == stage) {
        if !found.title.is_empty() {
            return found.title.clone();
        }
    }
    match stage {
        StageId::Void => Str::from_static("Void"),
        StageId::Project(project) => project.codename(),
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

/// Collapses duplicate inline spaces after token removal while preserving explicit line breaks.
fn collapse_spaces_after_strip(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.chars() {
        if ch == ' ' {
            if !prev_space && !out.is_empty() && !out.ends_with('\n') {
                out.push(' ');
            }
            prev_space = true;
        } else {
            if ch == '\n' && out.ends_with(' ') {
                out.pop();
            }
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim_end_matches(' ').to_string()
}

/// Removes every occurrence of `token` from `draft` cleanly while collapsing redundant spaces around it.
pub fn strip_token_from_draft(draft: &str, token: &str) -> String {
    if token.is_empty() || !draft.contains(token) {
        return String::from(draft);
    }
    let replaced = draft.replace(token, "");
    collapse_spaces_after_strip(&replaced)
}

/// Removes one occurrence of `token` from `draft` cleanly (used when duplicate pin labels still remain).
pub fn strip_one_token_from_draft(draft: &str, token: &str) -> String {
    if token.is_empty() || !draft.contains(token) {
        return String::from(draft);
    }
    let replaced = draft.replacen(token, "", 1);
    collapse_spaces_after_strip(&replaced)
}

/// Human-readable ink name matching [`canvas::INKS`].
pub const fn ink_name(ink: u8) -> &'static str {
    match ink {
        0 => "Sakura Rose",
        1 => "Iris Violet",
        2 => "Jade Mint",
        _ => "Warm Gold",
    }
}

/// Formats rich hover preview `(title, detail)` metadata for one spatial or element pin chip.
pub fn pin_chip_preview(held: &HeldPin) -> (Str, Str) {
    match &held.pin.target {
        PinTarget::Element(element) => {
            let raw_title = text!("{} · {}", element.key, element.screen.actor);
            let title = clamp_chip_label(raw_title.as_str(), 44);
            let detail = element.detail.clone();
            (title, detail)
        }
        PinTarget::Spot => {
            if let Some(viewer) = &held.viewer {
                let raw_title = if viewer.summary.is_empty() {
                    viewer.path.as_str()
                } else {
                    viewer.summary.as_str()
                };
                let title = clamp_chip_label(raw_title, 44);
                let detail = text!("{} · ({:.0}, {:.0})px", viewer.path.as_str(), held.pin.at.x, held.pin.at.y);
                (title, detail)
            } else {
                held.source.as_ref().map_or_else(
                    || (held.pin.label.clone(), text!("Spatial pin at ({:.0}, {:.0})px", held.pin.at.x, held.pin.at.y)),
                    |source| {
                        let raw_title = text!("{}:{}", source.file.as_str(), source.line);
                        let title = clamp_chip_label(raw_title.as_str(), 44);
                        let detail = held.snippet.clone().unwrap_or_else(|| held.pin.label.clone());
                        (title, detail)
                    },
                )
            }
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
    let frames_word = if count == 1 {
        "frame"
    } else {
        "frames"
    };
    let strokes_word = if max_strokes == 1 {
        "stroke"
    } else {
        "strokes"
    };
    let pins_word = if max_pins == 1 {
        "pin"
    } else {
        "pins"
    };
    let title = text!("Recording #{} · {}", seq.id, seq.stage);
    let detail = text!(
        "{count} {frames_word} · T:{first_tick}..T:{last_tick} · {max_strokes} {strokes_word}, {max_pins} {pins_word}"
    );
    (title, detail)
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

/// Formats a compact queue activity count (`2w · 2r`, `1 working`, `2 ready`, or empty).
pub fn format_activity_counts(worker_count: usize, patch_count: usize) -> Str {
    match (worker_count, patch_count) {
        (0, 0) => Str::empty(),
        (workers, 0) => text!("{workers} working"),
        (0, patches) => text!("{patches} ready"),
        (workers, patches) => text!("{workers}w · {patches}r"),
    }
}

/// Formats a nested search file path filename-first with a middle-truncated directory context so the filename is never
/// clipped off the right edge of the Files panel.
#[must_use]
pub fn format_search_file_path(path: &str) -> Str {
    let Some((dir, file_name)) = path.rsplit_once('/') else {
        return Str::copy_str(path);
    };

    let dir_chars = dir.chars().count();
    let max_dir_chars = 26_usize;
    if dir_chars <= max_dir_chars {
        return text!("{file_name} — {dir}");
    }

    let head: String = dir.chars().take(10).collect();
    let tail_skip = dir_chars.saturating_sub(14);
    let tail: String = dir.chars().skip(tail_skip).collect();
    text!("{file_name} — {head}…{tail}")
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

/// View projection for one agent entry inside the right chat switcher dropdown.
#[derive(Debug, Clone, PartialEq)]
pub struct AgentSwitcherItem {
    pub id: u64,
    pub title: Str,
    pub meta: Str,
    pub has_meta: bool,
    pub dot_colour: Colour,
    pub active: bool,
    pub pinned: bool,
}

/// View projection for one agent row in the left sidebar (under a project or under General/History).
#[derive(Debug, Clone, PartialEq)]
pub struct SidebarAgentItem {
    pub id: u64,
    pub title: Str,
    pub meta: Str,
    pub has_meta: bool,
    pub dot_colour: Colour,
    pub active: bool,
    pub archived: bool,
}

/// View projection for one compact clickable background agent card inside Main's chat dock.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveAgentCardItem {
    pub id: u64,
    pub title: Str,
    pub meta: Str,
    pub dot_colour: Colour,
}

/// View projection for one append-only timeline entry inside full-stage `StageLens::Agent`.
#[derive(Debug, Clone, PartialEq, Eq, Plain)]
#[kind(name = "bloomery.desk.agent_stage_timeline_item")]
pub struct AgentStageTimelineItem {
    pub id: u64,
    pub kind_label: Str,
    pub body: Str,
    pub is_divider: bool,
    pub is_error: bool,
}

/// One dynamic provider or model option inside the composer config popover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigOptionItem {
    pub id: u64,
    pub label: Str,
    pub active: bool,
}

/// One provider choice row inside the composer provider popover, pairing an original monochrome geometric mark
/// with its friendly provider name and optional muted vendor subtitle.
#[derive(Debug, Clone, PartialEq)]
pub struct ProviderOptionItem {
    pub id: u64,
    pub label: Str,
    pub subtitle: Str,
    pub has_subtitle: bool,
    pub icon: SvgSource,
    pub active: bool,
}

/// One searchable agent entry inside full-stage `StageLens::History`.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryAgentItem {
    pub id: u64,
    pub title: Str,
    pub meta: Str,
    pub branch: Str,
    pub detail: Str,
    pub bucket_label: Str,
    pub archived: bool,
    pub dot_colour: Colour,
}

#[cfg(test)]
mod stage_display_name_tests {
    use super::stage_display_name;
    use aethereal_bloomery_stage::{ProjectId, StageId, StageState};
    use aethereal_data::Str;

    #[test]
    fn stage_display_name_never_hardcodes_pong_or_sandbox_for_project_ids() {
        // Catches ProjectId(1) / ProjectId(2) ever showing hardcoded "Pong" / "Particle Sandbox" instead of
        // the live StageState title or deterministic codename.
        let custom = StageState {
            id: StageId::Project(ProjectId::new(1)),
            title: Str::from_static("LLM Sales Deck"),
            ..StageState::default()
        };
        assert_eq!(stage_display_name(StageId::Project(ProjectId::new(1)), &[custom]).as_str(), "LLM Sales Deck");
        assert_eq!(stage_display_name(StageId::Project(ProjectId::new(1)), &[]).as_str(), "Bubble Shiba");
        assert_eq!(stage_display_name(StageId::Project(ProjectId::new(2)), &[]).as_str(), "Amber Kitsune");
        assert_eq!(stage_display_name(StageId::Void, &[]).as_str(), "Void");
    }

    #[test]
    fn search_file_path_keeps_filename_first_and_middle_truncates_deep_directories() {
        // Catches deep repository paths clipping the filename off the right edge of the Files panel.
        assert_eq!(super::format_search_file_path("Cargo.toml").as_str(), "Cargo.toml");
        let deep = super::format_search_file_path(
            "crates/aethereal-chassis-bloomery/guests/desk/src/view/right_panel/files.rs",
        );
        assert!(deep.as_str().starts_with("files.rs — "), "filename must come first: {deep}");
        assert!(deep.as_str().contains('…'), "deep parent directory must middle-truncate: {deep}");
    }
}
